//! [`BoardEvent`] — the change notifications the board runtime consumes.
//!
//! A leaf module so every emitter depends on it downward: the MCP server
//! (`src/mcp/`) and the feed runner (`src/feed/`) both send these, and the
//! runtime (`src/runtime/`) drains them. See "MCP Notification Flow" in
//! `docs/mcp.md`.

use crate::models::{EpicId, TaskId};

/// Events sent from the MCP server and the feed runner to the TUI runtime.
#[derive(Debug)]
pub enum BoardEvent {
    /// A queued Codex message could not be confirmed as user input.
    MessageUnconfirmed(String),
    /// Catch-all "I don't know what changed" — full reload of tasks, epics, and usage.
    /// Prefer the targeted variants below when the changed entity is known.
    Refresh,
    /// A single task changed — reload just that row.
    TaskChanged(TaskId),
    /// A single epic changed — reload just that row (and the epic's task list,
    /// since feed-sync changes appear here as a batch update for the epic).
    EpicChanged(EpicId),
    /// Resume a detached task's agent with its previous conversation
    /// (`mcp-task-tools.allium: ResumeTaskViaMcp`). The runtime hands it to
    /// the same handler the Space key reaches (`dispatch.allium: ResumeTask`).
    ResumeTask {
        id: TaskId,
        /// Delivered as the resumed session's first input.
        message: Option<String>,
        /// Who asked for the resume (`tasks.allium: ActorOfAClientWrite`).
        actor: crate::models::ChangeActor,
    },
}
