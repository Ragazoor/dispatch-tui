//! Confirmation dialog handlers (delete, retry, done, etc).

use crate::models::{DispatchMode, EpicId, TaskId};

use super::super::types::*;
use super::super::App;
use super::key_event;

impl App {
    /// Every confirmation dialog records both outcomes as an
    /// `<action>_yes` / `<action>_no` pair. Dismissing is as much a use of the
    /// dialog as confirming is — a prompt that is nearly always declined is
    /// one worth removing, and only the pair makes that visible.
    ///
    /// Which outcome a key is comes from the table: the dispatcher looks the
    /// key up in the dialog's namespace and passes whether the row it found is
    /// the dialog's `_yes` row (`yes`).
    pub(in crate::tui) fn confirm_dialog(
        &mut self,
        label: &str,
        yes: bool,
        action: &str,
        on_confirm: impl FnOnce(&mut Self) -> Vec<Command>,
    ) -> Vec<Command> {
        self.input.mode = InputMode::Normal;
        self.status.clear();
        if yes {
            let mut cmds = on_confirm(self);
            cmds.push(key_event(&format!("{action}_yes"), label));
            cmds
        } else {
            vec![key_event(&format!("{action}_no"), label)]
        }
    }

    pub(in crate::tui) fn handle_key_confirm_quit(
        &mut self,
        label: &str,
        yes: bool,
    ) -> Vec<Command> {
        self.confirm_dialog(label, yes, "confirm_quit", |s| s.request_quit())
    }

    /// `tasks.allium: DeleteTask` via `ConfirmDeleteTask` — the id was
    /// captured when 'x' was pressed, so a cursor drift before 'y' cannot
    /// redirect the delete to a different card.
    pub(in crate::tui) fn handle_key_confirm_delete_task(
        &mut self,
        label: &str,
        yes: bool,
        id: TaskId,
    ) -> Vec<Command> {
        self.confirm_dialog(label, yes, "confirm_delete", |s| s.handle_delete_task(id))
    }

    /// `action` is the row's action id: `confirm_retry_resume`,
    /// `confirm_retry_fresh` or `confirm_retry_no`.
    pub(in crate::tui) fn handle_key_confirm_retry(
        &mut self,
        label: &str,
        action: &str,
        id: TaskId,
    ) -> Vec<Command> {
        let msg = match action {
            "confirm_retry_resume" => {
                Message::Task(crate::tui::messages::TaskMessage::RetryResume(id))
            }
            "confirm_retry_fresh" => {
                Message::Task(crate::tui::messages::TaskMessage::RetryFresh(id))
            }
            _ => Message::Input(crate::tui::messages::InputMessage::CancelRetry),
        };
        // The recorded detail is the key pressed, like every other dialog.
        let action = match action {
            "confirm_retry_resume" => "confirm_retry_resume",
            "confirm_retry_fresh" => "confirm_retry_fresh",
            _ => "confirm_retry_no",
        };
        self.dispatch_keyed(msg, action, label)
    }

    /// `tasks.allium: BatchDelete` — reads the current multi-selection at
    /// confirm time (the variant carries no payload).
    pub(in crate::tui) fn handle_key_confirm_batch_delete(
        &mut self,
        label: &str,
        yes: bool,
    ) -> Vec<Command> {
        self.confirm_dialog(label, yes, "confirm_delete", |s| s.handle_batch_delete())
    }

    pub(in crate::tui) fn handle_key_confirm_done(
        &mut self,
        label: &str,
        yes: bool,
    ) -> Vec<Command> {
        if yes {
            self.dispatch_keyed(
                Message::Input(crate::tui::messages::InputMessage::ConfirmDone),
                "confirm_done_yes",
                label,
            )
        } else {
            self.dispatch_keyed(
                Message::Input(crate::tui::messages::InputMessage::CancelDone),
                "confirm_done_no",
                label,
            )
        }
    }

    /// `epics.allium: ConfirmDeleteEpic` — the id was captured when 'x' was
    /// pressed, and the subtree guard is checked again here, against the
    /// board as it is now.
    pub(in crate::tui) fn handle_key_confirm_delete_epic(
        &mut self,
        label: &str,
        yes: bool,
        id: EpicId,
    ) -> Vec<Command> {
        self.confirm_dialog(label, yes, "confirm_delete_epic", |s| {
            if !s.board.epics.iter().any(|e| e.id == id) {
                s.status
                    .set("Cannot delete the epic: it is no longer on the board".to_string());
                return vec![];
            }
            if !s.board.epic_subtree_all_done(id) {
                let title = s.board.epic_label(id);
                s.status.set(format!(
                    "Cannot delete epic {title}: unfinished work in its subtree"
                ));
                return vec![];
            }
            s.update(Message::Epic(crate::tui::messages::EpicMessage::Delete(id)))
        })
    }

    pub(in crate::tui) fn handle_key_confirm_detach_tmux(
        &mut self,
        label: &str,
        yes: bool,
    ) -> Vec<Command> {
        let ids = match &self.input.mode {
            InputMode::ConfirmDetachTmux(ids) => ids.clone(),
            _ => return vec![],
        };
        self.confirm_dialog(label, yes, "confirm_detach_tmux", |s| {
            s.detach_tmux_panels(ids)
        })
    }

    /// `epics.allium: EditEpic`'s take-over prompt. `feeds.allium:
    /// OverrideFeedOwner`. Declining leaves ownership untouched — the `feed_command`
    /// edit itself already applied before this prompt ever showed.
    pub(in crate::tui) fn handle_key_confirm_override_feed_owner(
        &mut self,
        label: &str,
        yes: bool,
    ) -> Vec<Command> {
        let epic_id = match &self.input.mode {
            InputMode::ConfirmOverrideFeedOwner { epic_id, .. } => *epic_id,
            _ => return vec![],
        };
        self.confirm_dialog(label, yes, "confirm_override_feed_owner", |_| {
            vec![Command::Epic(
                crate::tui::commands::EpicCommand::OverrideFeedOwner(epic_id),
            )]
        })
    }

    pub(in crate::tui) fn handle_key_confirm_trust_repo(
        &mut self,
        label: &str,
        yes: bool,
        task_id: TaskId,
        mode: DispatchMode,
    ) -> Vec<Command> {
        self.input.mode = InputMode::Normal;
        self.status.clear();
        if yes {
            self.dispatch_keyed(
                Message::Task(crate::tui::messages::TaskMessage::TrustAndDispatch {
                    id: task_id,
                    mode,
                }),
                "confirm_trust_repo_yes",
                label,
            )
        } else {
            vec![key_event("confirm_trust_repo_no", label)]
        }
    }

    pub(in crate::tui) fn handle_key_confirm_trust_repo_quick_dispatch(
        &mut self,
        label: &str,
        yes: bool,
        draft: TaskDraft,
        epic_id: Option<EpicId>,
    ) -> Vec<Command> {
        self.input.mode = InputMode::Normal;
        self.status.clear();
        if yes {
            vec![
                Command::Task(crate::tui::commands::TaskCommand::TrustAndQuickDispatch {
                    draft,
                    epic_id,
                }),
                key_event("confirm_trust_repo_quick_dispatch_yes", label),
            ]
        } else {
            vec![key_event("confirm_trust_repo_quick_dispatch_no", label)]
        }
    }
}
