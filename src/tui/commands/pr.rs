//! PR flow side-effect commands (creation is agent-driven via the
//! `/wrap-up` skill).

use crate::models::TaskId;

/// Side-effect commands for the PR flow.
///
/// Wrapped by [`crate::tui::types::Command::Pr`] for runtime dispatch.
#[derive(Debug, Clone)]
pub enum PrCommand {
    /// Poll the PR status of a review task (`pr-workflow.allium: PollPrStatus`).
    CheckStatus { id: TaskId, url: String },
    /// The poll gave up on this task's PR: tell the store, which marks the task
    /// `pr_unreachable` (`pr-workflow.allium: ReportPrUnreadable`).
    ReportUnreadable { id: TaskId, reason: String },
}
