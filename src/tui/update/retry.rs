//! Retry, kill-and-retry handlers.

use crate::models::{SubStatus, TaskId, TaskStatus};

use super::super::commands::CleanupFollowUp;
use super::super::types::*;
use super::super::App;

impl App {
    pub(in crate::tui) fn handle_kill_and_retry(&mut self, id: TaskId) -> Vec<Command> {
        self.input.mode = InputMode::ConfirmRetry(id);
        let task = self.board.find_task(id);

        // An unprovisioned task has no worktree to resume into, so [r] would
        // dead-end on "Cannot resume: task has no worktree". Offer only the
        // fresh start, and name the state it is actually in — it is neither
        // stale nor crashed. See RetryReachableInPlace in
        // docs/specs/dispatch.allium.
        if task.is_some_and(|t| t.is_unprovisioned()) {
            let keys = crate::tui::ui::retry_keys(self.key_table, false);
            self.status.set(format!("Agent never started - {keys}"));
            return vec![];
        }

        let state = if task.is_some_and(|t| t.sub_status == SubStatus::Crashed) {
            "crashed"
        } else {
            "stale"
        };
        let keys = crate::tui::ui::retry_keys(self.key_table, true);
        self.status.set(format!("Agent {state} - {keys}"));
        vec![]
    }

    pub(in crate::tui) fn handle_retry_resume(&mut self, id: TaskId) -> Vec<Command> {
        self.input.mode = InputMode::Normal;
        self.status.clear();
        let Some(task) = self.board.find_task(id) else {
            return vec![];
        };
        if task.status != TaskStatus::Running {
            return vec![];
        }
        if task.worktree.is_none() {
            self.status
                .set("Cannot resume: task has no worktree".to_string());
            return vec![];
        }
        let std::collections::hash_map::Entry::Vacant(entry) = self.resuming.entry(id) else {
            return vec![];
        };
        entry.insert((ResumeFollowUp::Retry, crate::models::ChangeActor::Operator));
        // The worker verifies ownership before replacing the old window.
        // Leave the card and split alone until we receive Resumed.
        vec![Command::Task(crate::tui::commands::TaskCommand::Resume {
            id,
            worktree: task.worktree.clone(),
            retry_window: task.tmux_window.clone(),
            message: None,
        })]
    }

    pub(in crate::tui) fn handle_retry_fresh(&mut self, id: TaskId) -> Vec<Command> {
        self.input.mode = InputMode::Normal;
        self.status.clear();
        self.clear_agent_tracking(id);

        if let Some(task) = self.find_task_mut(id) {
            if task.status != TaskStatus::Running {
                return vec![];
            }
            // RetryFresh is exempt from the pointer gate (see
            // WorktreeReleaseIsGated in docs/specs/tasks.allium): the Persist
            // below clears the column eagerly, and the re-dispatch that follows
            // derives the same worktree path either way, so retaining the
            // pointer would change nothing observable. The failure is still
            // reported and logged.
            // The re-dispatch must not meet the worktree while it is being
            // removed, and the drain must not wait for git: with a teardown to
            // run, the re-dispatch rides on its completion message
            // (CleanupFollowUp::ClearPointerAndRedispatch).
            let cleanup =
                Self::take_cleanup(task, CleanupFollowUp::ClearPointerAndRedispatch, None);
            // Retry-fresh is the likeliest leaving-Running board write to carry
            // a deferred Stop: a crashed task is still Running.
            Self::set_local_status(task, TaskStatus::Backlog);
            // The one board write that releases the worktree.
            let fields = crate::tui::commands::PersistFields::from_task(
                task,
                crate::models::ChangeActor::Operator,
            )
            .releasing_worktree();
            self.sync_board_selection();

            let mut cmds = Vec::new();
            let has_cleanup = cleanup.is_some();
            if let Some(c) = cleanup {
                cmds.push(c);
            }
            cmds.push(Command::Task(crate::tui::commands::TaskCommand::Persist(
                fields,
            )));
            self.mark_dispatching(id);
            // Nothing to tear down: the re-dispatch goes now. No mode: the
            // module derives it (store-split.allium D3), so a research task
            // without a plan goes back to research (DispatchResearchTask) and
            // every other one to DispatchTask — the same agent the task would
            // get from a fresh dispatch.
            if !has_cleanup {
                cmds.push(Command::Task(
                    crate::tui::commands::TaskCommand::DispatchAgent { id, mode: None },
                ));
            }
            cmds
        } else {
            vec![]
        }
    }
}
