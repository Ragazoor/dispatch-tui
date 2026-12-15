//! Pushing one message into a running agent session (`mcp-task-tools.allium:
//! MessageReachesAClaudeSessionThroughItsInbox`,
//! `MessageReachesACodexSessionThroughItsQueue`).

use std::fs::File;
use std::io::{Seek, SeekFrom};
use std::time::Duration;

use anyhow::{bail, Context};

use super::TaskService;
use crate::models::MessageDestination;
use crate::process::ProcessRunner;
use crate::service::ServiceError;

/// How long `codex queue` may run before the push counts as failed.
const CODEX_QUEUE_TIMEOUT: Duration = Duration::from_secs(30);

impl TaskService {
    /// Push `line` into the session `to` names. The error says why it was
    /// not delivered.
    pub async fn deliver_message(
        &self,
        to: MessageDestination,
        line: String,
    ) -> Result<Option<File>, ServiceError> {
        let runner = self.runner.clone();
        tokio::task::spawn_blocking(move || push_message(runner.as_ref(), &to, &line))
            .await
            .map_err(|e| ServiceError::Internal(e.into()))?
            .map_err(ServiceError::Internal)
    }
}

pub(crate) fn push_message(
    runner: &dyn ProcessRunner,
    to: &MessageDestination,
    line: &str,
) -> anyhow::Result<Option<File>> {
    match to {
        MessageDestination::ClaudeSession {
            sessions,
            name,
            conversation,
        } => {
            crate::claude_inbox::send_bound(sessions, name, conversation, line)?;
            Ok(None)
        }
        MessageDestination::CodexWorktree {
            worktree,
            conversation,
        } => {
            let home = runner
                .codex_home()
                .context("Codex's home directory is unknown on this machine")?;
            let (path, thread) =
                crate::dispatch::bound_codex_thread(&home, worktree, conversation)?;
            // Start before queueing so a fast idle handoff cannot race the reader.
            let mut rollout = File::open(path).context("cannot watch Codex rollout")?;
            rollout.seek(SeekFrom::End(0))?;
            let codex = runner.agent_binaries().codex;
            let out = runner.run_with_timeout(
                &codex,
                &["queue", "--thread", &thread, "--message", line],
                CODEX_QUEUE_TIMEOUT,
            )?;
            if !out.status.success() {
                bail!(
                    "codex queue failed: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                );
            }
            Ok(Some(rollout))
        }
    }
}
