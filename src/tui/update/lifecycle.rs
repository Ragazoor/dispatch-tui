//! Task lifecycle handlers: move, dispatch, create, delete, detail, flatten, done.

use crate::models::{DispatchMode, EpicId, SubStatus, Task, TaskId, TaskStatus, TmuxWindow};

use super::super::commands::CleanupFollowUp;
use super::super::messages::TrustFlow;
use super::super::types::*;
use super::super::{truncate_title, App, TITLE_DISPLAY_LENGTH};

impl App {
    pub(in crate::tui) fn handle_move_task(
        &mut self,
        id: TaskId,
        direction: MoveDirection,
    ) -> Vec<Command> {
        if let Some(task) = self.find_task_mut(id) {
            let new_status = match direction {
                MoveDirection::Forward => task.status.next(),
                MoveDirection::Backward => task.status.prev(),
            };
            if new_status == task.status {
                return vec![];
            }

            // Confirm before moving to Done
            if new_status == TaskStatus::Done {
                self.prompt_move_to_done(vec![id]);
                return vec![];
            }

            // Kill tmux window when moving backward, but keep worktree for resume
            let detach = if matches!(direction, MoveDirection::Backward) {
                Self::take_detach(task)
            } else {
                None
            };

            Self::set_local_status(task, new_status);

            // Seed last_pre_tool_use_at on any transition into Running so the
            // next ClassifyAgentActivity tick does not render "stale · 0m"
            // before the first PreToolUse hook fires. SeedActivity bypasses
            // the generic Persist so a later hook write is not clobbered by
            // an in-memory snapshot. Only a task with a worktree has a current
            // agent to hold the stamp; the store refuses it on a task that
            // never ran (agent-health.allium: ClassifyAgentActivity).
            let seed_at =
                (new_status == TaskStatus::Running && task.worktree.is_some()).then(|| {
                    let at = chrono::Utc::now();
                    task.last_pre_tool_use_at = Some(at);
                    at
                });

            let mut fields = crate::tui::commands::PersistFields::from_task(
                task,
                crate::models::ChangeActor::Operator,
            );
            if detach.is_some() {
                fields = fields.releasing_tmux_window();
            }
            self.clear_agent_tracking(id);
            self.sync_board_selection();

            let mut cmds = Vec::new();
            if let Some(c) = detach {
                cmds.push(c);
            }
            cmds.push(Command::Task(crate::tui::commands::TaskCommand::Persist(
                fields,
            )));
            if let Some(at) = seed_at {
                cmds.push(Command::Task(
                    crate::tui::commands::TaskCommand::SeedActivity { id, at },
                ));
            }
            cmds
        } else {
            vec![]
        }
    }

    /// Open the "move to Done" confirmation for `ids`.
    ///
    /// The pending ids live in `select.pending_done` — the single source of
    /// truth that `handle_confirm_done` drains — so `InputMode::ConfirmDone`
    /// needs no payload. Shared by the single-task and batch paths. A no-op on
    /// an empty list: there is nothing to confirm, and entering the mode would
    /// strand the user in a prompt whose `y` does nothing.
    pub(in crate::tui) fn prompt_move_to_done(&mut self, ids: Vec<TaskId>) {
        if ids.is_empty() {
            return;
        }
        let keys = self.yes_no(crate::keybindings::KeyNamespace::BoardConfirmDone);
        let status = match ids.as_slice() {
            [single] => {
                let title = self
                    .board
                    .find_task(*single)
                    .map(|t| truncate_title(&t.title, TITLE_DISPLAY_LENGTH))
                    .unwrap_or_default();
                format!("Move {title} to Done? {keys}")
            }
            _ => format!("Move {} tasks to Done? {keys}", ids.len()),
        };
        self.select.pending_done = ids
            .iter()
            .filter_map(|id| self.board.find_task(*id))
            .map(|t| PendingDone {
                id: t.id,
                status: t.status,
                window: t.tmux_window.clone(),
            })
            .collect();
        self.input.mode = InputMode::ConfirmDone;
        self.status.set(status);
    }

    pub(in crate::tui) fn handle_confirm_done(&mut self) -> Vec<Command> {
        let pending = std::mem::take(&mut self.select.pending_done);
        if pending.is_empty() {
            return vec![];
        }
        self.input.mode = InputMode::Normal;
        self.status.clear();

        let mut cmds = Vec::new();
        let mut changed = Vec::new();
        for named in pending {
            let id = named.id;
            if let Some(task) = self.find_task_mut(id) {
                if task.status == TaskStatus::Done {
                    continue;
                }
                if task.status != named.status || task.tmux_window != named.window {
                    changed.push(task.label());
                    continue;
                }
                let detach = Self::take_detach(task);
                Self::set_local_status(task, TaskStatus::Done);
                let mut fields = crate::tui::commands::PersistFields::from_task(
                    task,
                    crate::models::ChangeActor::Operator,
                );
                if detach.is_some() {
                    fields = fields.releasing_tmux_window();
                }
                self.clear_agent_tracking(id);
                if let Some(c) = detach {
                    cmds.push(c);
                }
                cmds.push(Command::Task(crate::tui::commands::TaskCommand::Persist(
                    fields,
                )));
                cmds.extend(self.maybe_respawn_split_pane(id));
            }
        }
        if !changed.is_empty() {
            self.status.set(format!(
                "Not moved to Done, changed since the prompt: {}",
                changed.join(", ")
            ));
        }
        self.select.clear();
        self.sync_board_selection();
        cmds
    }

    pub(in crate::tui) fn handle_cancel_done(&mut self) -> Vec<Command> {
        self.input.mode = InputMode::Normal;
        self.status.clear();
        self.select.pending_done.clear();
        vec![]
    }

    pub(in crate::tui) fn handle_toggle_notifications(&mut self) -> Vec<Command> {
        self.notifications_enabled = !self.notifications_enabled;
        let label = if self.notifications_enabled {
            "Notifications enabled"
        } else {
            "Notifications disabled"
        };
        self.status.set(label.to_string());
        vec![Command::Settings(
            crate::tui::commands::SettingsCommand::PersistSetting {
                key: "notifications_enabled".to_string(),
                value: self.notifications_enabled,
            },
        )]
    }

    /// Start a dispatch from the board.
    ///
    /// The Backlog filter here is optimism, not the guard: it reads the board's
    /// snapshot, which an MCP or orchestrator `task_dispatch` can have invalidated
    /// already. The real guard is the atomic claim
    /// `TuiRuntime::exec_dispatch_agent` takes before provisioning
    /// (`DispatchClaimExclusive` in `docs/specs/dispatch.allium`) — this check
    /// just avoids queueing a command that is already known to be pointless, and
    /// keeps a Running card from sprouting a spinner on a keypress.
    pub(in crate::tui) fn handle_dispatch_task(
        &mut self,
        id: TaskId,
        mode: DispatchMode,
    ) -> Vec<Command> {
        let Some(task) = self.claim_for_dispatch(id) else {
            return vec![];
        };
        vec![Command::Task(
            crate::tui::commands::TaskCommand::DispatchAgent {
                id: task.id,
                mode: Some(mode),
            },
        )]
    }

    pub(in crate::tui) fn handle_trust_and_dispatch(
        &mut self,
        id: TaskId,
        mode: DispatchMode,
    ) -> Vec<Command> {
        let Some(task) = self.claim_for_dispatch(id) else {
            return vec![];
        };
        vec![Command::Task(
            crate::tui::commands::TaskCommand::TrustAndDispatch { task, mode },
        )]
    }

    /// The guard shared by [`Self::handle_dispatch_task`] and
    /// [`Self::handle_trust_and_dispatch`]: a Backlog task not already
    /// dispatching is marked dispatching and returned; anything else is `None`.
    fn claim_for_dispatch(&mut self, id: TaskId) -> Option<Box<Task>> {
        // A member already has an ask pending or an open request; the module
        // would refuse a second one (`OneOpenDispatchRequestPerTask`).
        if self.is_dispatching(id) {
            return None;
        }
        let task = self
            .board
            .find_task(id)
            .filter(|t| t.status == TaskStatus::Backlog)
            .map(|t| Box::new(t.clone()))?;
        self.mark_dispatching(id);
        Some(task)
    }

    /// Result of `CheckTrustAndDispatch` finding the repo untrusted: enter the
    /// trust-confirmation prompt. Guarded like [`Self::handle_dispatch_task`]
    /// against the async gap between the check starting and its result
    /// arriving (task dispatched/deleted/moved in the meantime).
    pub(in crate::tui) fn handle_trust_check_untrusted(
        &mut self,
        task_id: TaskId,
        mode: DispatchMode,
        repo_path: String,
    ) -> Vec<Command> {
        if self.is_dispatching(task_id)
            || self
                .board
                .find_task(task_id)
                .is_none_or(|t| t.status != TaskStatus::Backlog)
        {
            return vec![];
        }
        let expanded = match crate::models::expand_tilde(&repo_path, self.home.as_deref()) {
            Ok(path) => path,
            Err(e) => {
                self.status.set(e);
                return vec![];
            }
        };
        self.input.mode = InputMode::ConfirmTrustRepo { task_id, mode };
        let keys = self.yes_no(crate::keybindings::KeyNamespace::BoardConfirmTrustRepo);
        self.status.set(format!(
            "Repo '{expanded}' not trusted by Claude Code — trust it? {keys}"
        ));
        vec![]
    }

    /// Result of `QuickDispatch`'s trust check finding the repo untrusted:
    /// enter the quick-dispatch trust-confirmation prompt. Mirrors
    /// `handle_trust_check_untrusted`, but keyed on the pending `TaskDraft`
    /// since no task exists yet.
    pub(in crate::tui) fn handle_trust_check_untrusted_for_quick_dispatch(
        &mut self,
        draft: TaskDraft,
        epic_id: Option<EpicId>,
    ) -> Vec<Command> {
        let expanded = match crate::models::expand_tilde(&draft.repo_path, self.home.as_deref()) {
            Ok(path) => path,
            Err(e) => {
                self.status.set(e);
                return vec![];
            }
        };
        let keys =
            self.yes_no(crate::keybindings::KeyNamespace::BoardConfirmTrustRepoQuickDispatch);
        self.status.set(format!(
            "Repo '{expanded}' not trusted by Claude Code — trust it? {keys}"
        ));
        self.input.mode = InputMode::ConfirmTrustRepoQuickDispatch { draft, epic_id };
        vec![]
    }

    /// A background trust check finished. Takes the branch the check used to
    /// take inline: resume, ask, or report.
    pub(in crate::tui) fn handle_trust_checked(
        &mut self,
        flow: TrustFlow,
        result: Result<bool, String>,
    ) -> Vec<Command> {
        match (flow, result) {
            (TrustFlow::Dispatch { id, mode, .. }, Ok(true)) => self.handle_dispatch_task(id, mode),
            (
                TrustFlow::Dispatch {
                    id,
                    mode,
                    repo_path,
                },
                Ok(false),
            ) => self.handle_trust_check_untrusted(id, mode, repo_path),
            (TrustFlow::QuickDispatch { draft, epic_id }, Ok(true)) => {
                vec![Command::Task(
                    crate::tui::commands::TaskCommand::QuickDispatchTrusted { draft, epic_id },
                )]
            }
            (TrustFlow::QuickDispatch { draft, epic_id }, Ok(false)) => {
                self.handle_trust_check_untrusted_for_quick_dispatch(draft, epic_id)
            }
            (_, Err(e)) => self.handle_status_info(format!("Trust check failed: {e}")),
        }
    }

    /// A background trust grant finished. A board dispatch had already claimed
    /// its task (`TrustAndDispatch` marks it dispatching), so a failure
    /// abandons that claim; the grant runs upstream of the request, so there is
    /// no request of ours to release.
    pub(in crate::tui) fn handle_trust_granted(
        &mut self,
        flow: TrustFlow,
        result: Result<(), String>,
    ) -> Vec<Command> {
        match (flow, result) {
            (TrustFlow::Dispatch { id, mode, .. }, Ok(())) => {
                vec![Command::Task(
                    crate::tui::commands::TaskCommand::DispatchAgent {
                        id,
                        mode: Some(mode),
                    },
                )]
            }
            (TrustFlow::QuickDispatch { draft, epic_id }, Ok(())) => {
                vec![Command::Task(
                    crate::tui::commands::TaskCommand::QuickDispatchTrusted { draft, epic_id },
                )]
            }
            (flow, Err(e)) => {
                if let TrustFlow::Dispatch { id, .. } = flow {
                    self.unmark_dispatching(id);
                }
                self.handle_error(format!("Failed to trust repo: {e}"))
            }
        }
    }

    /// This host's reactor provisioned a dispatch request and the module
    /// recorded it (`store-split.allium: HostReportsDispatched`). The worktree,
    /// window and host are already written — by the module, not here — so this
    /// only brings the board's copy up to date ahead of the next reload, drains
    /// any pending entry, jumps to the agent for quick dispatch, and refreshes
    /// the repository's drift measurement.
    pub(in crate::tui) fn handle_dispatched(
        &mut self,
        id: TaskId,
        worktree: String,
        tmux_window: TmuxWindow,
        switch_focus: bool,
    ) -> Vec<Command> {
        self.unmark_dispatching(id);
        let local_host_id = self.local_host_id().map(str::to_string);
        if let Some(task) = self.find_task_mut(id) {
            task.worktree = Some(worktree);
            task.tmux_window = Some(tmux_window.clone());
            // The module wrote `host` with the worktree (core/Task's
            // `HostTracksWorktree`); the board's copy follows. `None` only for
            // an `App` built directly, as tests do.
            if let Some(local_host_id) = local_host_id {
                task.host = Some(local_host_id);
            }
            task.status = TaskStatus::Running;
            task.sub_status = SubStatus::default_for(TaskStatus::Running);
            // The board's copy only: the claim already wrote the stamp to the
            // store, and re-writing it would clobber a real hook stamp.
            task.last_pre_tool_use_at = Some(chrono::Utc::now());
            self.sync_board_selection();
            let mut cmds = Vec::new();
            if switch_focus {
                cmds.push(Command::Task(
                    crate::tui::commands::TaskCommand::JumpToTmux {
                        window: tmux_window,
                    },
                ));
            }
            cmds
        } else {
            vec![]
        }
    }

    pub(in crate::tui) fn handle_task_created(&mut self, task: Task) -> Vec<Command> {
        self.board.upsert_task(task, true);
        self.sync_board_selection();
        vec![]
    }

    /// Permanent removal, GATED on the teardown: when the task owns live resources
    /// the row delete is the cleanup's follow-up, not a sibling command, so a
    /// failed `git worktree remove` leaves the row in place — still Done,
    /// still pointing at what is on disk, and retryable by deleting again
    /// (`WorktreeReleaseIsGated` in docs/specs/tasks.allium). A window-only task
    /// goes through the cleanup too and is still deleted whatever the kill
    /// reported — the gate keys on the worktree, and there is none. Only a task
    /// owning neither resource is deleted immediately, with no teardown.
    ///
    /// The card leaves the board either way; a failed cleanup pulls it back with
    /// a `RefreshFromDb` (see `handle_cleanup_failed`).
    ///
    /// `split-pane.allium: SplitPaneRespawnOnWindowCleared` names `DeleteTask`
    /// as one of its triggers — a deleted task that was pinned in the split
    /// pane must not leave the pane pointing at a row that no longer exists.
    pub(in crate::tui) fn handle_delete_task(&mut self, id: TaskId) -> Vec<Command> {
        let (cleanup, respawn) = self.teardown_task(
            id,
            CleanupFollowUp::DeleteRow,
            Some(crate::tui::commands::DeleteGuard::Task(id)),
        );
        let mut cmds = match cleanup {
            // The cleanup owns the delete — see the doc comment above.
            Some(c) => vec![c],
            None => vec![Command::Task(crate::tui::commands::TaskCommand::Delete(id))],
        };
        cmds.extend(respawn);
        cmds
    }

    /// Board-mutation and best-effort, fire-and-forget teardown for `id`,
    /// shared by `handle_batch_delete`'s atomic path
    /// (`docs/specs/tasks.allium: BatchDelete`). Unlike [`Self::handle_delete_task`],
    /// this is exempt from `WorktreeReleaseIsGated`'s retry-on-failure
    /// pointer, the same way `DeleteEpic`'s subtask teardown already is:
    /// bundling every row delete in the batch into one atomic call means there
    /// is no single surviving row left to hold a retry pointer if this task's
    /// own teardown fails.
    pub(in crate::tui) fn teardown_task_for_batch(&mut self, id: TaskId) -> Vec<Command> {
        let (cleanup, respawn) = self.teardown_task(id, CleanupFollowUp::Nothing, None);
        let mut cmds: Vec<Command> = cleanup.into_iter().collect();
        cmds.extend(respawn);
        cmds
    }

    /// Shared board-mutation steps of [`Self::handle_delete_task`] and
    /// [`Self::teardown_task_for_batch`]: take the task's pending cleanup (if
    /// any, stamped with `follow_up`), clear its agent tracking, drop its row
    /// from the board, sync selection, and collect any split-pane respawn.
    /// The two callers differ only in `follow_up` and in what happens when
    /// there is no cleanup to run — both decide that for themselves from the
    /// returned `Option<Command>`.
    fn teardown_task(
        &mut self,
        id: TaskId,
        follow_up: CleanupFollowUp,
        guard: Option<crate::tui::commands::DeleteGuard>,
    ) -> (Option<Command>, Vec<Command>) {
        let cleanup = self
            .find_task_mut(id)
            .and_then(|t| Self::take_cleanup(t, follow_up, guard));
        self.clear_agent_tracking(id);
        self.deleted_here.tasks.insert(id);
        self.board.tasks.retain(|t| t.id != id);
        let mut respawn = self.move_skipped_epic_folds();
        self.sync_board_selection();
        respawn.extend(self.maybe_respawn_split_pane(id));
        (cleanup, respawn)
    }

    /// The teardown released the worktree, so its follow-up is now safe to
    /// apply. This is the only path that clears the column or drops the row for
    /// a task that owned a worktree.
    pub(in crate::tui) fn handle_cleanup_succeeded(
        &mut self,
        id: TaskId,
        follow_up: CleanupFollowUp,
    ) -> Vec<Command> {
        match follow_up {
            CleanupFollowUp::ClearPointerAndRedispatch => {
                // The board already cleared these optimistically; keeping it in
                // step matters for the paths that did not (a cleanup issued for
                // a task the board has since refreshed).
                if let Some(task) = self.find_task_mut(id) {
                    task.worktree = None;
                    task.tmux_window = None;
                }
                // The removal is over, so the re-dispatch may now meet the
                // path. No mode: the module derives it (store-split.allium D3),
                // so a research task without a plan goes back to research.
                vec![
                    Command::Task(crate::tui::commands::TaskCommand::ClearWorktreePointer(id)),
                    Command::Task(crate::tui::commands::TaskCommand::DispatchAgent {
                        id,
                        mode: None,
                    }),
                ]
            }
            CleanupFollowUp::DeleteRow => {
                vec![Command::Task(crate::tui::commands::TaskCommand::Delete(id))]
            }
            // The row went with the epic that owned it — writing to it now would
            // only produce a spurious "not found" error.
            CleanupFollowUp::Nothing => vec![],
        }
    }

    /// The teardown could not release the worktree. Nothing is cleared and
    /// nothing is deleted: the row still names the directory and the branch that
    /// are still on disk, which is what makes the failure retryable rather than
    /// an invisible orphan. The board is pulled back in step with that row,
    /// since it dropped the card (or its pointers) optimistically.
    pub(in crate::tui) fn handle_cleanup_failed(
        &mut self,
        id: TaskId,
        worktree: String,
        error: String,
        follow_up: CleanupFollowUp,
    ) -> Vec<Command> {
        let label = self.board.task_label(id);
        let message = if follow_up == CleanupFollowUp::ClearPointerAndRedispatch {
            // The re-dispatch did not run: the old directory is still there.
            self.unmark_dispatching(id);
            format!(
                "Retry failed for {label}: {worktree} was left on disk ({error}). \
                 The task is back in Backlog; remove the directory, then dispatch it."
            )
        } else if follow_up == CleanupFollowUp::Nothing {
            // A batch or epic delete removed the row first: there is nothing
            // left to delete again.
            format!(
                "Cleanup failed after the delete: {worktree} was left on disk ({error}). \
                 Its task is gone, so remove it by hand."
            )
        } else {
            format!(
                "Cleanup failed for {label}: {worktree} was left on disk ({error}). \
                 Delete the task again to retry."
            )
        };
        let mut cmds = self.handle_error(message);
        cmds.push(Command::Task(
            crate::tui::commands::TaskCommand::RefreshFromDb,
        ));
        cmds
    }

    /// The teardown could not close a window-only task's window. Its follow-up
    /// went ahead; the window is left for the operator to close.
    pub(in crate::tui) fn handle_window_kill_failed(
        &mut self,
        id: TaskId,
        window: &crate::models::TmuxWindow,
        error: &str,
    ) -> Vec<Command> {
        let label = self.board.task_label(id);
        self.handle_error(format!(
            "Could not close window {window} of {label} ({error}). Close it by hand."
        ))
    }

    /// A delete's pre-check refused (`DeleteTask` pre-check, tasks.allium):
    /// nothing was touched, but the board dropped the card(s) optimistically.
    pub(in crate::tui) fn handle_delete_refused(&mut self, error: String) -> Vec<Command> {
        let mut cmds = self.handle_error(error);
        cmds.push(Command::Task(
            crate::tui::commands::TaskCommand::RefreshFromDb,
        ));
        cmds
    }

    pub(in crate::tui) fn handle_open_task_detail(&mut self, task_id: TaskId) -> Vec<Command> {
        let previous = Box::new(self.board.view_mode.clone());
        self.board.view_mode = ViewMode::TaskDetail {
            task_id,
            scroll: 0,
            zoomed: false,
            max_scroll: 0,
            previous,
        };
        vec![]
    }

    pub(in crate::tui) fn handle_close_task_detail(&mut self) -> Vec<Command> {
        if let ViewMode::TaskDetail { previous, .. } = std::mem::take(&mut self.board.view_mode) {
            self.board.view_mode = *previous;
        }
        vec![]
    }

    /// Step the board lens one place (`board-layout.allium`: CycleLensForward,
    /// CycleLensBackward).
    pub(in crate::tui) fn handle_cycle_lens(&mut self, direction: MoveDirection) -> Vec<Command> {
        self.filter.lens = match direction {
            MoveDirection::Forward => self.filter.lens.next(),
            MoveDirection::Backward => self.filter.lens.previous(),
        };
        if self.filter.lens == Lens::Inbox {
            self.refresh_inbox();
        }
        // Column item counts change with the lens (epics hidden / shown, tasks
        // from the subtree merged in / split out, idle tasks dropped), so
        // selection row indices may be out of bounds. Sync to follow the anchor.
        self.after_filter_change()
    }
}
