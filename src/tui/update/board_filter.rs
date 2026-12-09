//! Board-filter overlay handlers: the repo filter, the epic and work package
//! hide-lists, and the overlay's tabs (`board-layout.allium`, "Board Filter
//! Overlay Layout").

use std::collections::{HashMap, HashSet};

use super::super::types::*;
use super::super::{fuzzy_matches_lower, App};
use crate::models::{EpicId, TaskStatus, WorkPackageId};

impl App {
    pub(in crate::tui) fn handle_start_board_filter(&mut self) -> Vec<Command> {
        self.input.mode = InputMode::BoardFilter;
        self.input.repo_cursor = 0;
        self.filter_overlay = FilterOverlayState {
            hidden_epics_at_open: self.filter.hidden_epics.clone(),
            ..FilterOverlayState::default()
        };
        vec![]
    }

    /// The Epics tab's rows: the epic tree in board order, children indented
    /// under their parent. An epic is listed when it qualifies — not done, or
    /// on the hide-list, or every epic once `d` is on; and matching the title
    /// query — or when some descendant qualifies, so a listed epic is never
    /// shown out of its place in the tree.
    pub(in crate::tui) fn filter_epic_rows(&self) -> Vec<FilterEpicRow> {
        let epics = &self.board.epics;
        let overlay = &self.filter_overlay;
        let query = overlay.epic_query.to_lowercase();
        let hidden = &self.filter.hidden_epics;
        let known: HashSet<EpicId> = epics.iter().map(|e| e.id).collect();
        let mut children: HashMap<Option<EpicId>, Vec<usize>> = HashMap::new();
        for (i, e) in epics.iter().enumerate() {
            // A parent the board does not hold re-roots the child.
            let parent = e.parent_epic_id.filter(|p| known.contains(p));
            children.entry(parent).or_default().push(i);
        }
        let qualifies = |i: usize| {
            let e = &epics[i];
            (overlay.show_done_epics || e.status != TaskStatus::Done || hidden.contains(&e.id))
                && fuzzy_matches_lower(&e.title, &query)
        };

        // A standing query shows every match, so folds are set aside.
        let mut walk = SubtreeWalk {
            children: &children,
            epics,
            hidden,
            open: query.is_empty().then_some(&overlay.open_epics),
            qualifies: &qualifies,
            out: vec![],
        };
        walk.walk(None, 0, false);
        walk.out
    }

    /// The number of rows on `tab`'s list.
    pub(in crate::tui) fn filter_tab_len(&self, tab: FilterTab) -> usize {
        match tab {
            FilterTab::Repos => self.board.repo_paths.len(),
            FilterTab::Epics => self.filter_epic_rows().len(),
            FilterTab::Packages => self.board.work_packages.len(),
        }
    }

    pub(in crate::tui) fn handle_move_filter_cursor(&mut self, delta: isize) -> Vec<Command> {
        let tab = self.filter_overlay.tab;
        let count = self.filter_tab_len(tab);
        if count == 0 {
            return vec![];
        }
        let cursor = match tab {
            FilterTab::Repos => &mut self.input.repo_cursor,
            FilterTab::Epics => &mut self.filter_overlay.epic_cursor,
            FilterTab::Packages => &mut self.filter_overlay.package_cursor,
        };
        *cursor = (*cursor as isize + delta).rem_euclid(count as isize) as usize;
        self.dirty = true;
        vec![]
    }

    pub(in crate::tui) fn handle_switch_filter_tab(
        &mut self,
        direction: MoveDirection,
    ) -> Vec<Command> {
        let tab = self.filter_overlay.tab;
        self.filter_overlay.tab = match direction {
            MoveDirection::Forward => tab.next(),
            MoveDirection::Backward => tab.previous(),
        };
        self.dirty = true;
        vec![]
    }

    /// Space on an epic row (`ToggleHiddenEpic`): an epic on the list, or
    /// partly hidden, shows its whole subtree, clearing every sub-epic's own
    /// hide; a shown one, or one hidden only by its parent, goes on the list.
    pub(in crate::tui) fn handle_toggle_hidden_epic(&mut self, id: EpicId) -> Vec<Command> {
        // The row's own mark, so Space does what the row shows. The id
        // comes from the cursor row, so it is listed.
        let mark = self
            .filter_epic_rows()
            .into_iter()
            .find(|r| r.id == id)
            .map(|r| r.mark);
        let hidden = &mut self.filter.hidden_epics;
        // The epic's own hide comes first: a `[-]` mark must not mask it.
        let own_hide = hidden.contains(&id);
        if own_hide || matches!(mark, Some(FilterEpicMark::PartlyHidden)) {
            // Inclusive of `id` itself.
            let subtree = crate::models::descendant_epic_ids(id, &self.board.epics);
            hidden.retain(|e| !subtree.contains(e));
        } else {
            hidden.insert(id);
        }
        self.filter_overlay.epic_hides_toggled = true;
        // Showing a hidden done epic again drops its row unless `d` is on.
        self.clamp_epic_cursor();
        self.after_filter_change()
    }

    pub(in crate::tui) fn handle_toggle_hidden_package(
        &mut self,
        id: WorkPackageId,
    ) -> Vec<Command> {
        if !self.filter.hidden_packages.remove(&id) {
            self.filter.hidden_packages.insert(id);
        }
        self.after_filter_change()
    }

    pub(in crate::tui) fn handle_toggle_show_done_epics(&mut self) -> Vec<Command> {
        self.filter_overlay.show_done_epics = !self.filter_overlay.show_done_epics;
        self.clamp_epic_cursor();
        self.dirty = true;
        vec![]
    }

    /// The epic `z` folds or unfolds: the Epics-tab row under the cursor,
    /// when it has children. `None` means `z` does nothing (and records
    /// nothing).
    pub(in crate::tui) fn filter_fold_target(&self) -> Option<EpicId> {
        self.filter_epic_rows()
            .get(self.filter_overlay.epic_cursor)
            .filter(|row| row.has_children)
            .map(|row| row.id)
    }

    /// Whether `Z` has anything to fold or unfold: no standing query (it sets
    /// folds aside) and at least one listed epic with children.
    pub(in crate::tui) fn filter_fold_all_applies(&self) -> bool {
        self.filter_overlay.epic_query.is_empty()
            && self.filter_epic_rows().iter().any(|r| r.has_children)
    }

    pub(in crate::tui) fn handle_toggle_filter_epic_fold(&mut self) -> Vec<Command> {
        let Some(id) = self.filter_fold_target() else {
            return vec![];
        };
        let open = &mut self.filter_overlay.open_epics;
        if !open.remove(&id) {
            open.insert(id);
        }
        self.clamp_epic_cursor();
        self.dirty = true;
        vec![]
    }

    pub(in crate::tui) fn handle_toggle_all_filter_epic_folds(&mut self) -> Vec<Command> {
        if !self.filter_fold_all_applies() {
            return vec![];
        }
        let kept = self
            .filter_epic_rows()
            .get(self.filter_overlay.epic_cursor)
            .map(|r| r.id);
        // A folded parent hides any folded descendant, so a visible fold is
        // enough to tell whether anything is folded.
        if self.filter_epic_rows().iter().any(|r| r.folded) {
            // A leaf in the set is harmless: only a row with children folds.
            let all = self.board.epics.iter().map(|e| e.id);
            self.filter_overlay.open_epics.extend(all);
        } else {
            self.filter_overlay.open_epics.clear();
        }
        // Rows appear and vanish under the cursor: follow the epic, not the index.
        if let Some(index) =
            kept.and_then(|id| self.filter_epic_rows().iter().position(|r| r.id == id))
        {
            self.filter_overlay.epic_cursor = index;
        }
        self.clamp_epic_cursor();
        self.dirty = true;
        vec![]
    }

    pub(in crate::tui) fn handle_start_epic_search(&mut self) -> Vec<Command> {
        self.input.mode = InputMode::BoardFilterSearch;
        self.dirty = true;
        vec![]
    }

    /// Append `Some(c)` to the epic query, or drop its last character on `None`.
    pub(in crate::tui) fn handle_epic_query_edit(&mut self, c: Option<char>) -> Vec<Command> {
        match c {
            Some(c) => self.filter_overlay.epic_query.push(c),
            None => {
                self.filter_overlay.epic_query.pop();
            }
        }
        self.clamp_epic_cursor();
        self.dirty = true;
        vec![]
    }

    pub(in crate::tui) fn handle_end_epic_search(&mut self, keep: bool) -> Vec<Command> {
        if !keep {
            self.filter_overlay.epic_query.clear();
        }
        self.input.mode = InputMode::BoardFilter;
        self.clamp_epic_cursor();
        self.dirty = true;
        vec![]
    }

    /// Esc on the list: a standing epic query is cleared first; with none, the
    /// overlay closes.
    pub(in crate::tui) fn handle_board_filter_back(&mut self) -> Vec<Command> {
        if self.filter_overlay.tab == FilterTab::Epics && !self.filter_overlay.epic_query.is_empty()
        {
            return self.handle_end_epic_search(false);
        }
        self.handle_close_board_filter()
    }

    /// Climb out of every epic or package view the user has just hidden, so
    /// the board never sits inside work it no longer shows.
    fn leave_hidden_views(&mut self) {
        let hidden =
            crate::models::hidden_epic_closure(&self.filter.hidden_epics, &self.board.epics);
        loop {
            let inside_hidden = match &self.board.view_mode {
                ViewMode::Epic { epic_id, .. } => hidden.contains(epic_id),
                ViewMode::Package { package_id, .. } => {
                    self.view().package_is_off_board(*package_id, &hidden)
                }
                _ => false,
            };
            if !inside_hidden {
                break;
            }
            self.handle_exit_epic();
        }
    }

    fn clamp_epic_cursor(&mut self) {
        let len = self.filter_epic_rows().len();
        let cursor = &mut self.filter_overlay.epic_cursor;
        *cursor = (*cursor).min(len.saturating_sub(1));
    }

    /// What every board-filter or lens change does to the board behind it.
    pub(in crate::tui) fn after_filter_change(&mut self) -> Vec<Command> {
        self.sync_board_selection();
        self.reset_column_scroll();
        self.dirty = true;
        vec![]
    }

    pub(in crate::tui) fn handle_move_repo_cursor(&mut self, delta: isize) -> Vec<Command> {
        let count = self
            .picker_row_count()
            .unwrap_or(self.board.repo_paths.len());
        if count == 0 {
            return vec![];
        }
        self.input.repo_cursor =
            (self.input.repo_cursor as isize + delta).rem_euclid(count as isize) as usize;
        self.dirty = true;
        vec![]
    }

    pub(in crate::tui) fn handle_close_board_filter(&mut self) -> Vec<Command> {
        self.input.mode = InputMode::Normal;
        self.leave_hidden_views();
        self.sync_board_selection();
        self.reset_column_scroll();
        let mut paths: Vec<_> = self.filter.repos.iter().cloned().collect();
        paths.sort();
        let save_hide_list = self.filter_overlay.epic_hides_toggled;
        let hide_list = save_hide_list.then(|| {
            (
                crate::tui::HIDDEN_EPICS_KEY,
                sorted_ids_json(self.filter.hidden_epics.iter().map(|e| e.0)),
            )
        });
        let settings = [
            (
                crate::tui::HIDDEN_PACKAGES_KEY,
                sorted_ids_json(self.filter.hidden_packages.iter().map(|p| p.0)),
            ),
            (
                crate::models::REPO_FILTER_KEY,
                serde_json::Value::from(paths).to_string(),
            ),
            (
                crate::models::REPO_FILTER_MODE_KEY,
                self.filter.mode.as_str().to_string(),
            ),
        ];
        let cmds = hide_list
            .into_iter()
            .chain(settings)
            .flat_map(|(key, value)| Self::persist_setting(key, value))
            .collect();
        if save_hide_list {
            self.filter.hide_list_unreadable = false;
        }
        self.ask_to_detach_newly_hidden_agents();
        cmds
    }

    /// `board-layout.allium: AskToDetachNewlyHiddenAgents`. The hide pauses
    /// this machine's orchestrators under it whatever the answer, so the
    /// prompt only names them; with no agent to detach the status line does.
    fn ask_to_detach_newly_hidden_agents(&mut self) {
        let epics = &self.board.epics;
        let now = crate::models::hidden_epic_closure(&self.filter.hidden_epics, epics);
        let before =
            crate::models::hidden_epic_closure(&self.filter_overlay.hidden_epics_at_open, epics);
        let newly: HashSet<EpicId> = now.difference(&before).copied().collect();
        if newly.is_empty() {
            return;
        }
        let local = self.local_host_id();
        let detachable: Vec<_> = self
            .board
            .tasks
            .iter()
            .filter(|t| crate::models::task_hidden_by_epics(&newly, t) && t.detachable_here(local))
            .map(|t| t.id)
            .collect();
        let paused = self
            .board
            .orchestration
            .orchestrators
            .iter()
            .filter(|o| Some(o.host.as_str()) == local && o.is_live() && newly.contains(&o.epic_id))
            .count();
        let orchestrators = |n: usize| format!("{n} orchestrator{}", if n == 1 { "" } else { "s" });
        if detachable.is_empty() {
            if paused > 0 {
                self.status.set(format!("Paused {}", orchestrators(paused)));
            }
            return;
        }
        let n = detachable.len();
        let pauses = if paused > 0 {
            format!(" and pauses {}", orchestrators(paused))
        } else {
            String::new()
        };
        let keys = self.yes_no(crate::keybindings::KeyNamespace::BoardConfirmDetachTmux);
        self.status.set(format!(
            "Hiding detaches {n} agent{}{pauses}. {keys}",
            if n == 1 { "" } else { "s" }
        ));
        self.input.mode = InputMode::ConfirmDetachTmux {
            ids: detachable,
            spends_selection: false,
        };
    }

    pub(in crate::tui) fn handle_toggle_repo_filter(&mut self, path: String) -> Vec<Command> {
        if self.filter.repos.contains(&path) {
            self.filter.repos.remove(&path);
        } else {
            self.filter.repos.insert(path);
        }
        self.after_filter_change()
    }

    pub(in crate::tui) fn handle_toggle_repo_filter_mode(&mut self) -> Vec<Command> {
        self.filter.mode = match self.filter.mode {
            RepoFilterMode::Include => RepoFilterMode::Exclude,
            RepoFilterMode::Exclude => RepoFilterMode::Include,
        };
        self.after_filter_change()
    }

    pub(in crate::tui) fn handle_start_delete_repo_path(&mut self) -> Vec<Command> {
        let Some(path) = self.board.repo_paths.get(self.input.repo_cursor).cloned() else {
            return vec![];
        };
        self.input.mode = InputMode::ConfirmDeleteRepoPath(path);
        vec![]
    }

    pub(in crate::tui) fn handle_delete_repo_path(&mut self, path: String) -> Vec<Command> {
        self.filter.repos.remove(&path);
        self.input.mode = InputMode::BoardFilter;
        self.status.set("Deleted repo path".to_string());
        vec![Command::RepoFilter(
            crate::tui::commands::RepoFilterCommand::DeleteRepoPath(path),
        )]
    }
}

/// A hide-list as its saved setting: a JSON array, sorted so an unchanged set
/// always saves the same string.
fn sorted_ids_json(ids: impl Iterator<Item = i64>) -> String {
    let mut ids: Vec<i64> = ids.collect();
    ids.sort_unstable();
    serde_json::Value::from(ids).to_string()
}

/// One walk of the epic tree for the filter overlay: the inputs that stay the
/// same at every level of the recursion, and the rows it appends to.
struct SubtreeWalk<'a> {
    children: &'a HashMap<Option<EpicId>, Vec<usize>>,
    epics: &'a [crate::models::Epic],
    hidden: &'a HashSet<EpicId>,
    /// The unfolded epics; `None` while a query stands and folds are ignored.
    open: Option<&'a HashSet<EpicId>>,
    qualifies: &'a dyn Fn(usize) -> bool,
    out: Vec<FilterEpicRow>,
}

impl SubtreeWalk<'_> {
    /// Append the listed epics under `node` to `out`, depth-first in board
    /// order. A child is listed when it qualifies or some descendant does
    /// (post-order decision, pre-order output). `depth` past the epic count
    /// means a parent cycle; the walk stops rather than hang the overlay.
    ///
    /// Returns whether any epic under `node` is on the hide-list. Every node
    /// is visited, folded and unlisted ones too, so a folded parent is still
    /// marked partly hidden.
    fn walk(&mut self, node: Option<EpicId>, depth: usize, parent_hidden: bool) -> bool {
        let Some(kids) = self.children.get(&node) else {
            return false;
        };
        if depth > self.epics.len() {
            return false;
        }
        let mut any_hidden = false;
        for &i in kids {
            let e = &self.epics[i];
            let own_hidden = self.hidden.contains(&e.id);
            let at = self.out.len();
            let hidden_below = self.walk(Some(e.id), depth + 1, parent_hidden || own_hidden);
            any_hidden |= own_hidden || hidden_below;
            let mark = if parent_hidden {
                FilterEpicMark::HiddenByParent
            } else if own_hidden {
                FilterEpicMark::Hidden
            } else if hidden_below {
                FilterEpicMark::PartlyHidden
            } else {
                FilterEpicMark::Shown
            };
            let has_children = self.out.len() > at;
            let is_folded = has_children && self.open.is_some_and(|o| !o.contains(&e.id));
            if is_folded {
                self.out.truncate(at);
            }
            if (self.qualifies)(i) || has_children {
                self.out.insert(
                    at,
                    FilterEpicRow {
                        id: e.id,
                        depth,
                        title: e.title.clone(),
                        mark,
                        has_children,
                        folded: is_folded,
                    },
                );
            }
        }
        any_hidden
    }
}
