//! Pushing one message into a running agent session (`mcp-task-tools.allium:
//! MessageReachesAClaudeSessionThroughItsInbox`,
//! `MessageReachesACodexSessionThroughItsQueue`).

use std::fs::File;
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::sync::{Arc, Mutex, Weak};

use crate::unpoisoned::Unpoisoned;
use anyhow::Context;
use serde_json::Value;

use super::TaskService;
use crate::codex_server::{self, CodexSession, QueueCheck};
use crate::models::{DispatchSessionId, MessageDestination, TaskId};
use crate::process::ProcessRunner;
use crate::service::ServiceError;
use crate::store::TaskReadStore;

#[derive(Debug, thiserror::Error)]
#[error("agent exited")]
pub(crate) struct AgentExited;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum RecipientState {
    Incomplete,
    Live,
    Exited,
}

/// A cleared subscription cannot prove that the original session ended.
pub(crate) async fn recipient_state(
    db: &dyn TaskReadStore,
    task: Option<TaskId>,
    id: DispatchSessionId,
) -> RecipientState {
    let (live, complete) = crate::store::read_whole(db, async {
        match task {
            Some(task) => db
                .current_agent(task)
                .await
                .is_some_and(|agent| agent.is_live() && agent.dispatch_session_id == Some(id)),
            None => db
                .list_orchestrators()
                .await
                .iter()
                .any(|o| o.is_live() && o.dispatch_session_id == Some(id)),
        }
    })
    .await;
    if !complete {
        RecipientState::Incomplete
    } else if live {
        RecipientState::Live
    } else {
        RecipientState::Exited
    }
}

struct Submission {
    id: String,
    line: String,
    /// Earlier records may still be unread when this send joins a watch.
    after: u64,
}

/// Both wake and MCP sends share one cursor per session. A rollout has
/// text but no queue ids, so consume each input once, in submission order.
struct SessionWatch {
    session: CodexSession,
    rollout: Mutex<Rollout>,
}

struct Rollout {
    reader: BufReader<File>,
    // A write can split a line, even in the middle of a UTF-8 character.
    record: Vec<u8>,
    interrupted: bool,
    pending: Vec<Weak<Submission>>,
}

impl SessionWatch {
    fn open(session: CodexSession, mut file: File) -> anyhow::Result<Arc<Self>> {
        // Only outstanding sends own a watch. Never keep a session or its
        // messages alive after the last waiter goes away.
        static WATCHES: Mutex<Vec<Weak<SessionWatch>>> = Mutex::new(Vec::new());
        file.seek(SeekFrom::End(0))?;
        let mut watches = WATCHES.lock_unpoisoned();
        watches.retain(|w| w.strong_count() > 0);
        if let Some(watch) = watches
            .iter()
            .filter_map(Weak::upgrade)
            .find(|w| w.session == session)
        {
            return Ok(watch);
        }
        let watch = Arc::new(Self {
            session,
            rollout: Mutex::new(Rollout {
                reader: BufReader::new(file),
                record: Vec::new(),
                interrupted: false,
                pending: Vec::new(),
            }),
        });
        watches.push(Arc::downgrade(&watch));
        Ok(watch)
    }

    fn send(self: &Arc<Self>, line: &str) -> anyhow::Result<Option<WaitingMessage>> {
        // Serialize add and registration with other sends and cursor reads.
        let mut rollout = self.rollout.lock_unpoisoned();
        let after = rollout.reader.get_ref().metadata()?.len();
        let codex_server::Sent::Waiting(id) = codex_server::send(&self.session, line)? else {
            return Ok(None);
        };
        let submission = Arc::new(Submission {
            id,
            line: line.to_owned(),
            after,
        });
        rollout.pending.push(Arc::downgrade(&submission));
        Ok(Some(WaitingMessage {
            watch: self.clone(),
            submission,
            was_absent: false,
        }))
    }
}

impl Rollout {
    fn read(&mut self) -> anyhow::Result<Vec<(u64, String)>> {
        let mut inputs = Vec::new();
        self.pending.retain(|s| s.strong_count() > 0);
        while self.reader.read_until(b'\n', &mut self.record)? != 0 {
            if !self.record.ends_with(b"\n") {
                break;
            }
            let event: Value = serde_json::from_slice(&self.record)?;
            self.record.clear();
            let payload = &event["payload"];
            if event["type"] == "event_msg" {
                match payload["type"].as_str() {
                    Some("turn_aborted") => self.interrupted = true,
                    Some("task_started") => self.interrupted = false,
                    _ => {}
                }
            }
            if event["type"] == "response_item" && payload["role"] == "user" {
                let end = self.reader.stream_position()?;
                for part in payload["content"].as_array().into_iter().flatten() {
                    if part["type"] != "input_text" {
                        continue;
                    }
                    if let Some(text) = part["text"].as_str() {
                        inputs.push((end, text.to_owned()));
                    }
                }
            }
        }
        Ok(inputs)
    }

    fn acknowledge(&mut self, inputs: Vec<(u64, String)>, queue: Option<&QueueCheck<'_>>) {
        for (end, text) in inputs {
            if let Some(index) = self.pending.iter().position(|s| {
                s.upgrade().is_some_and(|s| {
                    end > s.after && text == s.line && !queue.is_some_and(|q| q.contains(&s.id))
                })
            }) {
                self.pending.remove(index);
            }
        }
    }
}

/// A message a busy Codex session has not taken yet.
pub struct WaitingMessage {
    watch: Arc<SessionWatch>,
    submission: Arc<Submission>,
    was_absent: bool,
}

impl WaitingMessage {
    pub(crate) fn check(&mut self, state: RecipientState) -> anyhow::Result<bool> {
        if state == RecipientState::Incomplete {
            self.was_absent = false;
            return Ok(false);
        }
        let mut rollout = self.watch.rollout.lock_unpoisoned();
        let pending = |rollout: &Rollout| {
            rollout
                .pending
                .iter()
                .filter_map(Weak::upgrade)
                .any(|s| s.id == self.submission.id)
        };
        // A different watcher may already have consumed our input.
        if !pending(&rollout) {
            return Ok(true);
        }
        let inputs = rollout.read()?;
        // List after reading. An id still queued cannot have produced
        // any of those inputs, even if the text is identical.
        let queue = (state == RecipientState::Live)
            .then(|| QueueCheck::read(&self.watch.session))
            .transpose()?;
        rollout.acknowledge(inputs, queue.as_ref());
        if !pending(&rollout) {
            return Ok(true);
        }
        let interrupted = rollout.interrupted;
        drop(rollout);
        let absent = queue
            .ok_or(AgentExited)?
            .absent_and_idle(&self.submission.id, interrupted)?;
        anyhow::ensure!(
            !(absent && self.was_absent),
            "it left the queue without a turn"
        );
        self.was_absent = absent;
        Ok(false)
    }

    pub(crate) async fn arrive<L>(mut self, live: impl Fn() -> L) -> anyhow::Result<()>
    where
        L: std::future::Future<Output = RecipientState> + Send,
    {
        const CHECK_INTERVAL: std::time::Duration = std::time::Duration::from_secs(1);
        loop {
            let state = live().await;
            let (waiting, arrived) = tokio::task::spawn_blocking(move || {
                let result = self.check(state);
                (self, result)
            })
            .await?;
            if arrived? {
                return Ok(());
            }
            self = waiting;
            tokio::time::sleep(CHECK_INTERVAL).await;
        }
    }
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
            let rollout = File::open(path).context("cannot watch Codex rollout")?;
            SessionWatch::open(session, rollout)?.send(line)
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
            let submission = Arc::new(Submission {
                id: "q".into(),
                line: "ping".into(),
                after: 0,
            });
            let watch = Arc::new(SessionWatch {
                session: CodexSession {
                    socket: "/nowhere".into(),
                    thread: "t".into(),
                },
                rollout: Mutex::new(Rollout {
                    reader: BufReader::new(rollout),
                    record: vec![],
                    interrupted: false,
                    pending: vec![Arc::downgrade(&submission)],
                }),
            });
            let waiting = WaitingMessage {
                watch,
                submission,
                was_absent: false,
            };
            let result = waiting.arrive(|| async { RecipientState::Exited }).await;
            if role == "user" {
                result.unwrap();
            } else {
                assert_eq!(result.unwrap_err().to_string(), "agent exited");
            }
        }
    }
}
