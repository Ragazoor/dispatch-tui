//! Budget-indicator messages.

use crate::models::budget::BudgetSnapshot;
use crate::tui::types::Command;
use crate::tui::App;

/// Wrapped by [`crate::tui::types::Message::Budget`] for dispatch.
#[derive(Debug, Clone)]
pub enum BudgetMessage {
    /// Result of a snapshot read: `Ok(None)` when there is no file, `Err`
    /// naming the file when it cannot be read or parsed.
    Updated(
        Result<Option<BudgetSnapshot>, String>,
        crate::models::budget::CodexBudget,
    ),
}

impl BudgetMessage {
    pub(in crate::tui) fn route(self, app: &mut App) -> Vec<Command> {
        match self {
            BudgetMessage::Updated(snapshot, codex) => {
                if app.codex_budget != codex {
                    app.codex_budget = codex;
                    app.dirty = true;
                }
                app.handle_budget_updated(snapshot)
            }
        }
    }
}
