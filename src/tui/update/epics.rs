//! Epic-related message handlers: lifecycle, batch ops, creation flow.

use std::collections::HashSet;

use crate::models::{descendant_epic_ids, Epic, EpicId, TaskId, TaskStatus};

use super::super::commands::TaskCommand;
use super::super::types::*;
use super::super::{truncate_title, App, TITLE_DISPLAY_LENGTH};

impl App {
    // -----------------------------------------------------------------------
    // Epic handlers
    // -----------------------------------------------------------------------

    pub(in crate::tui) fn handle_enter_epic(&mut self, epic_id: EpicId) -> Vec<Command> {
        self.push_view(|selection, parent| ViewMode::Epic {
            epic_id,
            selection,
            parent,
        })
    }

    /// `tasks.allium: SeeTaskByLandingOnIt`: the task card under the cursor
    /// stops being unseen. Called after every key (`handle_key`), so every
    /// way a key brings a card under the cursor (a move, an epic opening, a
    /// view left) counts — but only when the key leaves the plain board
    /// showing: a key in an overlay, a prompt or another screen sees nothing.
    /// Never called after a data refresh (`update`), because the operator may
    /// not be looking (task #99089).
    /// Dropped locally at once so the mark does not outlive the frame, and
    /// sent to the store, which clears it for this person everywhere. An epic
    /// card under the cursor clears nothing: its mark is derived.
    pub(in crate::tui) fn see_selected_task(&mut self) -> Vec<Command> {
        if self.board.unseen_tasks.is_empty()
            || self.key_namespace() != crate::keybindings::KeyNamespace::BoardNormal
        {
            return vec![];
        }
        let Some(ColumnAnchor::Task(id)) = self.anchor_under_cursor() else {
            return vec![];
        };
        if !self.board.unseen_tasks.remove(&id) {
            return vec![];
        }
        self.dirty = true;
        vec![Command::Task(TaskCommand::MarkSeen(id))]
    }

    pub(in crate::tui) fn handle_unseen_refreshed(&mut self, ids: Vec<TaskId>) -> Vec<Command> {
        self.board.unseen_tasks = ids.into_iter().collect();
        self.dirty = true;
        vec![]
    }

    pub(in crate::tui) fn handle_bookmarks_refreshed(&mut self, ids: Vec<TaskId>) -> Vec<Command> {
        let ids: std::collections::HashSet<TaskId> = ids.into_iter().collect();
        if ids != self.board.bookmarked_tasks {
            self.board.bookmarked_tasks = ids;
            self.dirty = true;
        }
        vec![]
    }

    /// `tasks.allium: ToggleBookmarkFromBoard`: `b` on the task card under the
    /// cursor. A Done task cannot be bookmarked, so setting one is refused in
    /// the status bar without a store call; removing is always allowed. The
    /// board flips its own copy at once and the store write follows.
    pub(in crate::tui) fn handle_toggle_bookmark(&mut self) -> Vec<Command> {
        if self.select.has_selection() {
            return self.handle_batch_toggle_bookmark();
        }
        let Some(ColumnAnchor::Task(id)) = self.anchor_under_cursor() else {
            return vec![];
        };
        let bookmarked = !self.board.bookmarked_tasks.contains(&id);
        let done = self
            .board
            .find_task(id)
            .is_some_and(|t| t.status == crate::models::TaskStatus::Done);
        if bookmarked && done {
            let label = self.board.task_label(id);
            self.status
                .set(format!("{label} is done and cannot be bookmarked"));
            return vec![];
        }
        if bookmarked {
            self.board.bookmarked_tasks.insert(id);
            self.status
                .set(format!("Bookmarked {}", self.board.task_label(id)));
        } else {
            self.board.bookmarked_tasks.remove(&id);
            self.status.set(format!(
                "Bookmark removed from {}",
                self.board.task_label(id)
            ));
        }
        self.dirty = true;
        vec![Command::Task(TaskCommand::SetBookmark { id, bookmarked })]
    }

    /// `tasks.allium: BatchToggleBookmark`: the bookmark key on a
    /// multi-selection.
    fn handle_batch_toggle_bookmark(&mut self) -> Vec<Command> {
        let (eligible, skipped) =
            self.selected_tasks_where(|t| t.status != crate::models::TaskStatus::Done);
        if eligible.is_empty() {
            let why = if self.select.tasks.is_empty() {
                "Only a task can be bookmarked"
            } else {
                "A done task cannot be bookmarked"
            };
            self.status.set(why.to_string());
            return vec![];
        }
        let marks = &mut self.board.bookmarked_tasks;
        let bookmarked = !eligible.iter().all(|id| marks.contains(id));
        let changed: Vec<TaskId> = eligible
            .iter()
            .copied()
            .filter(|id| marks.contains(id) != bookmarked)
            .collect();
        for id in &changed {
            if bookmarked {
                marks.insert(*id);
            } else {
                marks.remove(id);
            }
        }
        let verb = if bookmarked {
            "Bookmarked"
        } else {
            "Bookmark removed from"
        };
        self.status.set(super::selection::batch_outcome(
            verb,
            eligible.len(),
            skipped,
            "done",
        ));
        self.select.clear();
        self.dirty = true;
        changed
            .into_iter()
            .map(|id| Command::Task(TaskCommand::SetBookmark { id, bookmarked }))
            .collect()
    }

    /// Open a nested view (an epic or a work package) over the current one,
    /// with a fresh cursor and the current view kept as its parent, so q
    /// restores it.
    pub(in crate::tui) fn push_view(
        &mut self,
        view: impl FnOnce(BoardSelection, Box<ViewMode>) -> ViewMode,
    ) -> Vec<Command> {
        let parent = Box::new(self.board.view_mode.clone());
        self.board.view_mode = view(BoardSelection::new_for_epic(), parent);
        self.invalidate_layout_cache();
        self.dirty = true;
        vec![]
    }

    /// Leave one level: an epic view, or a package view
    /// (`work-packages.allium: ExitPackage`). Anything else is left as it is.
    pub(in crate::tui) fn handle_exit_epic(&mut self) -> Vec<Command> {
        match std::mem::take(&mut self.board.view_mode) {
            ViewMode::Epic { parent, .. } | ViewMode::Package { parent, .. } => {
                self.board.view_mode = *parent;
                self.invalidate_layout_cache();
                self.dirty = true;
            }
            other => self.board.view_mode = other,
        }
        vec![]
    }

    /// Back to the main board from any depth of epic and package views.
    pub(in crate::tui) fn handle_exit_all_epics(&mut self) -> Vec<Command> {
        while matches!(
            self.board.view_mode,
            ViewMode::Epic { .. } | ViewMode::Package { .. }
        ) {
            self.handle_exit_epic();
        }
        vec![]
    }

    /// Open `target`'s epic view, entering each epic between the current view
    /// and `target` so that `q` climbs back one level at a time.
    pub(in crate::tui) fn handle_jump_to_epic(&mut self, target: EpicId) -> Vec<Command> {
        self.jump_to_epic_from(target, None);
        vec![]
    }

    /// [`Self::handle_jump_to_epic`], with the linked epic that was pressed
    /// named when the jump starts from one. A package view holds linked epics
    /// from anywhere in the tree, so a jump from one never starts its trail at
    /// the tree's root: it starts at the linked epic pressed
    /// (`work-packages.allium: EnterEpicFromPackage`), or for a task card at
    /// the outermost linked epic on `target`'s path, else at `target` itself
    /// (`PackageViewCards`).
    fn jump_to_epic_from(&mut self, target: EpicId, pressed: Option<EpicId>) {
        let path = crate::models::epic_path(target, &self.board.epics);
        let position = |e: EpicId| path.iter().position(|&p| p == e);
        let start = match (self.current_epic_id(), &self.board.view_mode) {
            (Some(cur), _) => position(cur).map_or(0, |i| i + 1),
            (None, ViewMode::Package { package_id, .. }) => {
                let (_, linked) = self.view().package_item_ids(*package_id);
                pressed
                    .and_then(position)
                    .or_else(|| path.iter().position(|e| linked.contains(e)))
                    .unwrap_or(path.len().saturating_sub(1))
            }
            (None, _) => 0,
        };
        // Every level is entered so `q` climbs back one at a time.
        for &id in &path[start..] {
            self.handle_enter_epic(id);
        }
    }

    pub(in crate::tui) fn handle_jump_to_deepest_epic(
        &mut self,
        epic: EpicId,
        status: TaskStatus,
    ) -> Vec<Command> {
        let target =
            crate::models::deepest_epic_with(epic, status, &self.board.epics, &self.board.tasks);
        self.jump_to_epic_from(target, Some(epic));
        vec![]
    }

    pub(in crate::tui) fn handle_refresh_epics(&mut self, epics: Vec<Epic>) -> Vec<Command> {
        self.board.epics = epics;
        let valid_ids: HashSet<EpicId> = self.board.epics.iter().map(|e| e.id).collect();
        self.deleted_here.epics.retain(|id| !valid_ids.contains(id));
        if self.rows_complete {
            self.select.epics.retain(|id| valid_ids.contains(id));
            self.select.parked_epics.retain(|id| valid_ids.contains(id));
        }
        self.invalidate_layout_cache();
        self.move_skipped_epic_folds()
    }

    /// Splice a single fresh epic into the in-memory list, replacing the row
    /// with a matching id or appending if it's newly-created.
    pub(in crate::tui) fn handle_epic_updated(&mut self, epic: Epic) -> Vec<Command> {
        let add = !self.deleted_here.epics.contains(&epic.id);
        self.board.upsert_epic(epic, add);
        self.invalidate_layout_cache();
        self.move_skipped_epic_folds()
    }

    pub(in crate::tui) fn handle_epic_created(&mut self, epic: Epic) -> Vec<Command> {
        self.board.upsert_epic(epic, true);
        self.invalidate_layout_cache();
        vec![]
    }

    pub(in crate::tui) fn handle_edit_epic(&mut self, id: EpicId) -> Vec<Command> {
        if let Some(epic) = self.board.epics.iter().find(|e| e.id == id) {
            let switch = self
                .board
                .orchestration
                .orchestration_of(id)
                .cloned()
                .map(Box::new);
            vec![Command::Editor(
                crate::tui::commands::EditorCommand::PopOut(EditKind::EpicEdit(
                    Box::new(epic.clone()),
                    switch,
                )),
            )]
        } else {
            vec![]
        }
    }

    pub(in crate::tui) fn handle_epic_edited(
        &mut self,
        edit: crate::tui::EpicEdit,
    ) -> Vec<Command> {
        // Only the fields the save sent; the rest stay as the board holds
        // them now (epics.allium: EditEpic).
        if let Some(e) = self.board.epics.iter_mut().find(|e| e.id == edit.id) {
            if let Some(title) = edit.title {
                e.title = title;
            }
            if let Some(description) = edit.description {
                e.description = description;
            }
            if let Some(command) = edit.feed_command {
                e.feed_command = command;
            }
            if let Some(interval) = edit.feed_interval_secs {
                e.feed_interval_secs = interval;
            }
            if let Some(model) = edit.orchestrator_model {
                e.orchestrator_model = model;
            }
            if let Some(model) = edit.default_task_model {
                e.default_task_model = model;
            }
        }
        // An edit can reparent the epic, which reshapes the compact tree.
        self.move_skipped_epic_folds()
    }

    pub(in crate::tui) fn handle_delete_epic(&mut self, id: EpicId) -> Vec<Command> {
        // The runtime deletes first and tears down after
        // (epics.allium: DeleteEpic), so the teardowns carry no guard of their
        // own and ride on the delete command.
        let (mut cmds, teardowns) = split_teardowns(self.teardown_epic_subtree(id, None));
        cmds.push(Command::Epic(crate::tui::commands::EpicCommand::Delete {
            id,
            teardowns,
        }));
        cmds
    }

    /// Board-mutation and best-effort teardown for `id`'s whole subtree,
    /// shared by [`Self::handle_delete_epic`] (single-epic `x`, which carries the
    /// teardowns on its own `EpicCommand::Delete`) and
    /// `handle_batch_delete`'s atomic path (which bundles every epic's
    /// subtree into ONE `TaskCommand::BatchDelete` call instead — see
    /// `docs/specs/tasks.allium: BatchDelete`).
    pub(in crate::tui) fn teardown_epic_subtree(
        &mut self,
        id: EpicId,
        guard: Option<crate::tui::commands::DeleteGuard>,
    ) -> Vec<Command> {
        let mut cmds = Vec::new();
        // The DB delete drops the whole subtree (`delete_epic_recursive` walks
        // parent_epic_id depth-first), so cleanup must cover the same subtree —
        // covering only direct children would delete a nested subtask's row
        // while leaving its worktree and tmux window with nothing referencing
        // them. See DeleteEpic in docs/specs/epics.allium.
        let subtree = descendant_epic_ids(id, &self.board.epics);
        let in_subtree =
            |t: &crate::models::Task| t.epic_id.is_some_and(|eid| subtree.contains(&eid));
        let subtask_ids: Vec<TaskId> = self
            .board
            .tasks
            .iter()
            .filter(|t| in_subtree(t))
            .map(|t| t.id)
            .collect();
        self.deleted_here.tasks.extend(subtask_ids.iter().copied());
        for task_id in subtask_ids {
            if let Some(task) = self.find_task_mut(task_id) {
                // DeleteEpic is exempt from the pointer gate: the epic delete
                // drops every subtask row in one operation, so there is nothing
                // left that could hold a retryable pointer — and nothing to
                // write back on success either. The failure is still reported
                // and logged. See WorktreeReleaseIsGated in
                // docs/specs/tasks.allium.
                let cleanup = Self::take_cleanup(
                    task,
                    crate::tui::commands::CleanupFollowUp::Nothing,
                    guard.clone(),
                );
                if let Some(c) = cleanup {
                    cmds.push(c);
                }
                self.clear_agent_tracking(task_id);
            }
            // split-pane.allium: SplitPaneRespawnOnWindowCleared lists DeleteTask
            // as a trigger, and a subtask going with its epic is no different —
            // a pinned task inside the deleted subtree must not leave the pane
            // pointing at a row that no longer exists.
            cmds.extend(self.maybe_respawn_split_pane(task_id));
        }
        self.deleted_here.epics.extend(subtree.iter().copied());
        self.board.epics.retain(|e| !subtree.contains(&e.id));
        self.board.tasks.retain(|t| !in_subtree(t));
        cmds.extend(self.move_skipped_epic_folds());
        // If we were viewing this epic, exit
        if matches!(&self.board.view_mode, ViewMode::Epic { epic_id, .. } if *epic_id == id) {
            self.handle_exit_epic();
        }
        self.sync_board_selection();
        cmds
    }

    pub(in crate::tui) fn handle_confirm_delete_epic(&mut self) -> Vec<Command> {
        if let Some(ColumnItem::Epic(epic) | ColumnItem::Orchestrator(epic)) =
            self.selected_column_item()
        {
            let id = epic.id;
            let title = truncate_title(&epic.title, TITLE_DISPLAY_LENGTH);
            let what = match self.board.epic_subtree_task_counts(id) {
                (0, _) => String::new(),
                (all, 0) => format!(" and its {all} task(s)"),
                (all, not_done) => format!(" and its {all} task(s) ({not_done} not done)"),
            };
            self.input.mode = InputMode::ConfirmDeleteEpic(id);
            let keys = self.yes_no(crate::keybindings::KeyNamespace::BoardConfirmDeleteEpic);
            self.status
                .set(format!("Delete epic {title}{what}? {keys}"));
        }
        vec![]
    }

    pub(in crate::tui) fn handle_move_epic_status(
        &mut self,
        id: EpicId,
        direction: MoveDirection,
    ) -> Vec<Command> {
        if direction == MoveDirection::Forward
            && self
                .board
                .epics
                .iter()
                .any(|e| e.id == id && e.status != TaskStatus::Done)
            && self
                .board
                .tasks
                .iter()
                .any(|t| t.epic_id == Some(id) && t.tmux_window.is_some())
        {
            self.input.mode = InputMode::ConfirmCloseEpic(id);
            let keys = self.yes_no(crate::keybindings::KeyNamespace::BoardConfirmCloseEpic);
            self.status.set(format!(
                "Stop direct subtask agents and close epic {id}? {keys}"
            ));
            return vec![];
        }
        self.move_epic_card(id, direction)
    }

    pub(in crate::tui) fn move_epic_card(
        &mut self,
        id: EpicId,
        direction: MoveDirection,
    ) -> Vec<Command> {
        let Some(epic) = self.board.epics.iter_mut().find(|e| e.id == id) else {
            return vec![];
        };
        let new_status = match (direction, epic.status) {
            (MoveDirection::Backward, TaskStatus::Done) => TaskStatus::Backlog,
            (MoveDirection::Forward, status) if status != TaskStatus::Done => TaskStatus::Done,
            _ => return vec![],
        };
        epic.status = new_status;
        let mut cmds = vec![Command::Epic(crate::tui::commands::EpicCommand::Persist {
            id,
            status: Some(new_status),
            sort_order: None,
            completed_at: None,
        })];

        // Moving to Done cleans up all subtask tmux windows
        if new_status == TaskStatus::Done {
            cmds.extend(self.release_subtask_windows(id));
        }
        self.sync_board_selection();
        cmds
    }

    /// Take every direct subtask's tmux window, returning the commands that
    /// kill each window and persist its task without it.
    fn release_subtask_windows(&mut self, id: EpicId) -> Vec<Command> {
        let subtask_ids: Vec<TaskId> = self
            .board
            .tasks
            .iter()
            .filter(|t| t.epic_id == Some(id) && t.tmux_window.is_some())
            .map(|t| t.id)
            .collect();
        let mut cmds = Vec::new();
        for task_id in subtask_ids {
            let Some(task) = self.find_task_mut(task_id) else {
                continue;
            };
            let Some(window) = task.tmux_window.take() else {
                continue;
            };
            cmds.push(Command::Task(
                crate::tui::commands::TaskCommand::KillTmuxWindow { window },
            ));
            cmds.push(Command::Task(crate::tui::commands::TaskCommand::Persist(
                crate::tui::commands::PersistFields::from_task(
                    task,
                    crate::models::ChangeActor::Operator,
                )
                .detaching(false),
            )));
        }
        cmds
    }
}

/// Split the teardown commands out of `found` into `TeardownTarget`s, for a
/// delete command that carries them itself; every other command is returned
/// as is.
pub(in crate::tui) fn split_teardowns(
    found: Vec<Command>,
) -> (Vec<Command>, Vec<crate::tui::commands::TeardownTarget>) {
    let mut cmds = Vec::new();
    let mut teardowns = Vec::new();
    for c in found {
        match c {
            Command::Task(crate::tui::commands::TaskCommand::Cleanup {
                id,
                repo_path,
                worktree,
                tmux_window,
                ..
            }) => teardowns.push(crate::tui::commands::TeardownTarget {
                id,
                repo_path,
                worktree,
                tmux_window,
            }),
            other => cmds.push(other),
        }
    }
    (cmds, teardowns)
}
