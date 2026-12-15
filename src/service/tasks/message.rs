//! Pushing one message into a running agent session (`mcp-task-tools.allium:
//! MessageReachesAClaudeSessionThroughItsInbox`,
//! `MessageReachesACodexSessionThroughItsQueue`).

use std::fs::File;
use std::io::{Seek, SeekFrom};

use anyhow::Context;

use super::TaskService;
use crate::codex_server::{self, CodexSession};
use crate::models::MessageDestination;
use crate::process::ProcessRunner;
use crate::service::ServiceError;

/// A message a busy Codex session has not taken yet.
pub struct WaitingMessage {
    /// The session's rollout, read from before the message was sent.
    pub(crate) rollout: File,
    pub(crate) session: CodexSession,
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
        } => {
            crate::claude_inbox::send_bound(&sessions, &name, &conversation, line)?;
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
                codex_server::Sent::Waiting => Some(WaitingMessage { rollout, session }),
            })
        }
    }
}
