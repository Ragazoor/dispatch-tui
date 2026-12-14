//! Where `message_send` pushes one message (`mcp-task-tools.allium:
//! MessageRecipient`).

use std::path::PathBuf;

/// A running session a message can be pushed into.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MessageDestination {
    /// A Claude Code session, by the name it registered under in `sessions`
    /// (`<claude dir>/sessions`).
    ClaudeSession { sessions: PathBuf, name: String },
    /// The newest Codex session that ran in a task's worktree.
    CodexWorktree { worktree: PathBuf },
}
