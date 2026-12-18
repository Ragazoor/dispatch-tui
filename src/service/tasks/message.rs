//! Pushing one message into a running agent session (`mcp-task-tools.allium:
//! MessageReachesAClaudeSessionThroughItsInbox`,
//! `MessageReachesACodexSessionThroughItsQueue`).

use std::fs::File;
use std::io::{Seek, SeekFrom};

use anyhow::Context;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, BufReader};

use super::TaskService;
use crate::codex_server::{self, CodexSession};
use crate::models::{DispatchSessionId, MessageDestination};
use crate::process::ProcessRunner;
use crate::service::ServiceError;
use crate::store::TaskReadStore;

#[derive(Debug, thiserror::Error)]
#[error("agent exited")]
pub(crate) struct AgentExited;

/// A message a busy Codex session has not taken yet.
pub struct WaitingMessage {
    /// The session's rollout, read from before the message was sent.
    rollout: File,
    session: CodexSession,
    line: String,
}

impl WaitingMessage {
    /// Watch the rollout until the message starts a turn. An interrupted turn
    /// pauses the queue, so the board then starts it on every check until a
    /// turn runs (`mcp-task-tools.allium: WaitingMessageSurvivesAnInterrupt`).
    pub(crate) async fn arrive<L>(self, live: impl Fn() -> L) -> anyhow::Result<()>
    where
        L: std::future::Future<Output = bool> + Send,
    {
        const CHECK_INTERVAL: std::time::Duration = std::time::Duration::from_secs(1);
        let mut reader = BufReader::new(tokio::fs::File::from_std(self.rollout));
        // A write can split a line, even in the middle of a UTF-8 character.
        let mut record = Vec::new();
        let mut interrupted = false;
        let mut was_empty = false;
        loop {
            while reader.read_until(b'\n', &mut record).await? != 0 {
                if !record.ends_with(b"\n") {
                    break;
                }
                let event: Value = serde_json::from_slice(&record)?;
                record.clear();
                let payload = &event["payload"];
                if event["type"] == "event_msg" {
                    match payload["type"].as_str() {
                        Some("turn_aborted") => interrupted = true,
                        Some("task_started") => interrupted = false,
                        _ => {}
                    }
                }
                if event["type"] == "response_item"
                    && payload["role"] == "user"
                    && payload["content"].as_array().is_some_and(|parts| {
                        parts.iter().any(|part| {
                            part["type"] == "input_text" && part["text"] == self.line.as_str()
                        })
                    })
                {
                    return Ok(());
                }
            }
            anyhow::ensure!(live().await, AgentExited);
            if interrupted {
                let session = self.session.clone();
                let empty =
                    !tokio::task::spawn_blocking(move || codex_server::start_queue(&session))
                        .await??;
                // A message just started leaves the queue before its turn
                // shows in the rollout, so one empty check is not enough.
                anyhow::ensure!(!(empty && was_empty), "it left the queue without a turn");
                was_empty = empty;
            }
            tokio::time::sleep(CHECK_INTERVAL).await;
        }
    }
}

/// Whether an epic orchestrator still runs the session `id`.
pub(crate) async fn orchestrator_is_live(db: &dyn TaskReadStore, id: DispatchSessionId) -> bool {
    db.list_orchestrators()
        .await
        .iter()
        .any(|o| o.is_live() && o.dispatch_session_id == Some(id))
}

impl TaskService {
    /// Push `line` into the session `to` names. `None` means delivered. The
    /// error says why it was not.
    pub async fn deliver_message(
        &self,
        to: MessageDestination,
        line: String,
    ) -> Result<Option<WaitingMessage>, ServiceError> {
        let runner = self.runner.clone();
        tokio::task::spawn_blocking(move || push_message(runner.as_ref(), to, &line))
            .await
            .map_err(|e| ServiceError::Internal(e.into()))?
            .map_err(ServiceError::Internal)
    }
}

pub(crate) fn push_message(
    runner: &dyn ProcessRunner,
    to: MessageDestination,
    line: &str,
) -> anyhow::Result<Option<WaitingMessage>> {
    match to {
        MessageDestination::ClaudeSession {
            sessions,
            name,
            conversation,
            task_window,
        } => {
            crate::claude_inbox::send_bound(
                &sessions,
                &name,
                &conversation,
                line,
                task_window.as_ref().map(|window| (window, runner)),
            )?;
            Ok(None)
        }
        MessageDestination::CodexWorktree { worktree, session } => {
            let home = runner
                .codex_home()
                .context("Codex's home directory is unknown on this machine")?;
            let (path, _) = crate::dispatch::bound_codex_thread(&home, &worktree, &session.thread)?;
            // Opened before the send, so the watch misses nothing after it.
            let mut rollout = File::open(path).context("cannot watch Codex rollout")?;
            rollout.seek(SeekFrom::End(0))?;
            Ok(match codex_server::send(&session, line)? {
                codex_server::Sent::Delivered => None,
                codex_server::Sent::Waiting => Some(WaitingMessage {
                    rollout,
                    session,
                    line: line.to_owned(),
                }),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Write;

    #[tokio::test]
    async fn only_user_input_confirms_arrival_after_turn_completion() {
        for role in ["assistant", "user"] {
            let mut rollout = tempfile::tempfile().unwrap();
            for event in [
                json!({"type":"event_msg","payload":{"type":"task_complete"}}),
                json!({"type":"response_item","payload":{"role":role,"content":[{"type":"input_text","text":"ping"}]}}),
            ] {
                writeln!(rollout, "{event}").unwrap();
            }
            rollout.rewind().unwrap();
            let waiting = WaitingMessage {
                rollout,
                session: CodexSession {
                    socket: "/nowhere".into(),
                    thread: "t".into(),
                },
                line: "ping".into(),
            };
            let result = waiting.arrive(|| async { false }).await;
            if role == "user" {
                result.unwrap();
            } else {
                assert_eq!(result.unwrap_err().to_string(), "agent exited");
            }
        }
    }
}
