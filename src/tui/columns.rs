//! Column layout: which cards each column shows, and the layout cache.

use std::sync::Arc;

use super::*;

/// A read-only look at the board's layout: the six sub-states a column
/// computation reads, and nothing it could write. Built by [`App::view`].
///
/// Everything here is a pure function of those six, so a query that needs only
/// them cannot reach the rest of `App` (input, status, agents, the runtime
/// handles).
#[derive(Clone, Copy)]
pub(in crate::tui) struct BoardView<'a> {
    pub(in crate::tui) board: &'a BoardState,
    pub(in crate::tui) filter: &'a FilterState,
    pub(in crate::tui) search: &'a SearchState,
    pub(in crate::tui) folds: &'a SectionFoldState,
    pub(in crate::tui) epic_folds: &'a EpicFoldState,
    pub(in crate::tui) layout: &'a LayoutCache,
    /// This machine's host id, which the orchestrator view's cards are for.
    pub(in crate::tui) local_host: Option<&'a str>,
}

impl App {
    /// The read-only layout view; see [`BoardView`].
    pub(in crate::tui) fn view(&self) -> BoardView<'_> {
        BoardView {
            board: &self.board,
            filter: &self.filter,
            search: &self.search,
            folds: &self.folds,
            epic_folds: &self.epic_folds,
            layout: &self.layout,
            local_host: self.local_host_id.as_deref(),
        }
    }
}

impl<'a> BoardView<'a> {
    /// Whether `status`'s column is flattened (`BoardView.flattens`). Every
    /// lens flattens; the columns exempt while no search is active live on
    /// [`TaskStatus::UNFLATTENED`], and nothing here restates which those are.
    pub(in crate::tui) fn is_flattened_for_status(self, status: TaskStatus) -> bool {
        Self::flattens_without_search(status) || self.search_active()
    }

    /// Whether `status`'s column is flattened whatever the query
    /// (`BoardView.flattens_without_search`).
    pub(in crate::tui) fn flattens_without_search(status: TaskStatus) -> bool {
        !status.is_unflattened()
    }

    /// Whether `status`'s column draws epic cards (`BoardView.renders_epics`).
    fn renders_epics(self, status: TaskStatus) -> bool {
        !self.is_flattened_for_status(status) || status == TaskStatus::Done
    }

    /// Whether `status`'s column draws epic-header rows
    /// (`BoardView.draws_epic_headers`).
    fn draws_epic_headers(self, status: TaskStatus) -> bool {
        self.is_flattened_for_status(status) && !self.renders_epics(status)
    }

    /// The orchestrators lens on the main board (`BoardView.orchestrator_view`).
    /// Inside an epic or package view that lens reads as flat.
    pub(in crate::tui) fn orchestrator_view(self) -> bool {
        self.filter.lens == crate::tui::types::Lens::Orchestrators
            && matches!(self.effective_view_mode(), BoardViewMode::Board(_))
    }

    /// The inbox lens on the main board (`BoardView.inbox_view`). Inside an
    /// epic or package view that lens reads as flat.
    pub(in crate::tui) fn inbox_view(self) -> bool {
        self.filter.lens == crate::tui::types::Lens::Inbox
            && matches!(self.effective_view_mode(), BoardViewMode::Board(_))
    }

    /// A view that draws no task or epic cards, where a key that acts on a
    /// card or the selection does nothing: the orchestrator view and the inbox.
    pub(in crate::tui) fn cardless_view(self) -> bool {
        self.orchestrator_view() || self.inbox_view()
    }

    /// The orchestrator view's cards, each with its column, in the epics'
    /// card order (`BoardView.orchestrator_cards`). Empty outside that view.
    /// Read it through [`EpicSearchPass::orchestrator_cards`], which builds
    /// it once per pass.
    pub(in crate::tui) fn compute_orchestrator_cards(
        self,
        pass: &EpicSearchPass<'a>,
    ) -> Vec<(&'a Epic, TaskStatus)> {
        if !self.orchestrator_view() {
            return vec![];
        }
        let board = &self.board.orchestration;
        let host = self.local_host.unwrap_or_default();
        let hidden = pass.hidden_epics(self);
        let index = (!self.search.query.is_empty()).then(|| self.epic_search_index());
        let children = crate::models::build_children_map(&self.board.epics);
        let mut by_epic: HashMap<EpicId, Vec<&'a Task>> = HashMap::new();
        for t in &self.board.tasks {
            if let Some(e) = t.epic_id {
                by_epic.entry(e).or_default().push(t);
            }
        }
        let mut cards: Vec<(&'a Epic, TaskStatus)> = self
            .board
            .epics
            .iter()
            .filter(|e| board.orchestration_of(e.id).is_some())
            .filter(|e| !hidden.contains(&e.id) && self.epic_repo_matches(e.id))
            .filter(|e| index.as_ref().is_none_or(|i| i.own_match(e)))
            .map(|e| {
                let subtree: Vec<&Task> =
                    crate::models::descendant_epic_ids_with_map(e.id, &children)
                        .iter()
                        .filter_map(|id| by_epic.get(id))
                        .flatten()
                        .copied()
                        .collect();
                let column = crate::models::orchestrator_column(
                    board.has_waiting_items(e.id),
                    &subtree,
                    host,
                );
                (e, column)
            })
            .collect();
        cards.sort_by_key(|(e, _)| (e.sort_key(), e.id.0));
        cards
    }

    /// Whether the main board shows `task` as a card of its own, rather than
    /// folded inside its epic's card. The one owner of that rule: the board
    /// view filter admits exactly these, and callers that need to reach a
    /// hidden task (by entering its epic) negate it.
    pub(in crate::tui) fn shown_on_main_board(self, task: &Task) -> bool {
        self.is_flattened_for_status(task.status) || task.epic_id.is_none()
    }

    /// The warm placement map, or `None` when the cache is cold **or stale**.
    ///
    /// `cached_epic_stats()` populates it, but that takes `&mut self` and most
    /// readers here have only `self`, so a miss falls back to computing rather
    /// than filling the cache. In practice the render pass warms it at the top
    /// of every frame, so the fallback is the exception.
    ///
    /// The fingerprint check is not optional here, which is why this is not a
    /// bare field read. `cached_epic_stats()` is where the cache normally
    /// self-heals, and a `self` reader cannot call it — so without this check a
    /// caller would be served a map built before the last board or filter
    /// change. Stale *stats* only misorder a column; stale *placement* decides
    /// which columns a card appears in at all, so it makes cards vanish.
    pub(in crate::tui) fn cached_placements(self) -> Option<Arc<EpicPlacementMap>> {
        if self.layout.layout_cache_fingerprint != Some(self.compute_layout_fingerprint()) {
            return None;
        }
        self.layout.epic_placements_cache.clone()
    }

    /// Borrow the caller's map, or compute one. The `Cow` is what lets the two
    /// cases share a single expression: a caller that has the map pays nothing,
    /// and one that does not still gets an answer rather than silently
    /// disagreeing with the board about where a card is.
    pub(in crate::tui) fn placements_or_compute<'m>(
        self,
        placements: Option<&'m EpicPlacementMap>,
    ) -> std::borrow::Cow<'m, EpicPlacementMap> {
        match placements {
            Some(p) => std::borrow::Cow::Borrowed(p),
            None => std::borrow::Cow::Owned(self.compute_epic_placements()),
        }
    }

    /// The board-wide filters, resolved against the current query and filter
    /// state. Build one per pass and share it; see [`BoardFilters`].
    pub(in crate::tui) fn board_filters(self) -> BoardFilters<'a> {
        BoardFilters::new(self.filter, &self.search.query, &self.board.epics)
    }

    /// Return tasks visible in the current view.
    /// Board view: standalone tasks only (epic_id is None).
    /// Epic view: only subtasks of the active epic.
    pub fn tasks_for_current_view(self) -> Vec<&'a Task> {
        // Built once per call, not per task: this is the render hot path.
        if self.cardless_view() {
            return vec![];
        }
        let filters = self.board_filters();
        match self.effective_view_mode() {
            BoardViewMode::Board(_) => self
                .board
                .tasks
                .iter()
                .filter(|t| self.shown_on_main_board(t))
                .filter(|t| filters.admits(t))
                .collect(),
            BoardViewMode::Epic { epic_id, .. } => {
                let current = epic_id;
                // A flattened column reaches past the epic's own tasks.
                let subtree = crate::models::descendant_task_ids(
                    current,
                    &self.board.epics,
                    &self.board.tasks,
                );
                self.board
                    .tasks
                    .iter()
                    .filter(|t| {
                        if self.is_flattened_for_status(t.status) {
                            subtree.contains(&t.id)
                        } else {
                            t.epic_id == Some(current)
                        }
                    })
                    .filter(|t| filters.admits(t))
                    .collect()
            }
            BoardViewMode::Package { package_id, .. } => {
                // The linked tasks, wherever they live in the epic tree, and
                // in a flattened column every task under a linked epic too
                // (`work-packages.allium: PackageViewCards`).
                let (linked, linked_epics) = self.package_item_ids(package_id);
                // As in the Epic arm, a flattened column reaches past the
                // linked items.
                let subtree = self.package_subtree_epics(linked_epics);
                self.board
                    .tasks
                    .iter()
                    .filter(|t| {
                        linked.contains(&t.id)
                            || (self.is_flattened_for_status(t.status)
                                && t.epic_id.is_some_and(|e| subtree.contains(&e)))
                    })
                    .filter(|t| filters.admits(t))
                    .collect()
            }
        }
    }

    /// Where every epic's card is drawn, keyed by epic id.
    ///
    /// An epic card sits in Done when every *visible* task in its subtree is
    /// done, and in Backlog otherwise (`board-layout.allium`, "Epic Card
    /// Placement"). Visible means the task
    /// survives the same four predicates `tasks_for_current_view` applies —
    /// the repo filter, the epic hide-list, the only-active filter and the
    /// search query. A task
    /// the board is hiding cannot place its ancestor's card: entering it
    /// would be a dead end.
    ///
    /// Walks `board.tasks` once and credits each admitted task to every epic on
    /// its ancestor chain, so the cost is O(tasks × depth) rather than
    /// O(epics × tasks).
    ///
    /// Cached alongside the rest of the layout cache — see
    /// `Self::cached_epic_stats`. Placement moves with the search query and
    /// the filters as well as with the board, which is why
    /// `compute_layout_fingerprint` folds those in.
    pub(in crate::tui) fn compute_epic_placements(self) -> EpicPlacementMap {
        let filters = self.board_filters();
        let parent_of: HashMap<EpicId, Option<EpicId>> = self
            .board
            .epics
            .iter()
            .map(|e| (e.id, e.parent_epic_id))
            .collect();

        let mut placements: EpicPlacementMap = self
            .board
            .epics
            .iter()
            .map(|e| (e.id, EpicPlacement::default()))
            .collect();

        // A malformed parent chain (a cycle written by a bad reparent) must not
        // hang the render thread, so the walk is bounded: no chain can pass
        // through more epics than the board holds without revisiting one.
        let max_depth = self.board.epics.len();

        for task in &self.board.tasks {
            if !filters.admits(task) {
                continue;
            }
            // Credit the owning epic and every ancestor: a parent whose work
            // all sits one level down still earns a card in that column.
            let mut next = task.epic_id;
            for _ in 0..max_depth {
                let Some(id) = next else { break };
                match placements.get_mut(&id) {
                    Some(p) => p.record(task),
                    // An epic_id pointing at no board epic (an orphan task):
                    // nothing to credit, and no chain to keep walking.
                    None => break,
                }
                next = parent_of.get(&id).copied().flatten();
            }
        }

        // One pass to settle each epic's columns, so every placement names its
        // own outright rather than each reader re-deriving them
        // (`board-layout.allium`, "Epic Card Placement").
        for epic in &self.board.epics {
            let Some(placement) = placements.get_mut(&epic.id) else {
                continue;
            };
            placement.settle();
        }

        placements
    }

    /// Return tasks for a given status in the current view.
    #[cfg(test)]
    pub fn tasks_by_status(self, status: TaskStatus) -> Vec<&'a Task> {
        self.tasks_for_current_view()
            .into_iter()
            .filter(|t| t.status == status)
            .collect()
    }

    /// Pre-compute subtask stats for all epics using a pre-built children map.
    /// The `children_map` argument avoids rebuilding the adjacency map per epic.
    pub(in crate::tui) fn compute_epic_stats_with_map(
        self,
        children_map: &HashMap<EpicId, Vec<EpicId>>,
    ) -> EpicStatsMap {
        self.board
            .epics
            .iter()
            .map(|e| {
                (
                    e.id,
                    SubtaskStats::for_epic(e, &self.board.tasks, children_map),
                )
            })
            .collect()
    }

    /// Fingerprint of the board state feeding `epic_stats_cache`,
    /// `children_map_cache`, `column_anchor_cache`, and `epic_filter_cache`:
    /// from `board.tasks`/`board.epics`, each task/epic id, status, epic
    /// membership (`epic_id`/`parent_epic_id`) and `sort_order`; plus the
    /// folded-section set, which decides which cards a column renders at all.
    /// A change to any of those forces a rebuild regardless of whether
    /// `invalidate_layout_cache()` was called.
    ///
    /// **A partial guarantee, not a total one.** The repo filter, the
    /// only-active filter and the search query also feed those caches, through
    /// `tasks_for_current_view`, and none of them is fingerprinted — they rely
    /// on their handlers calling `sync_board_selection()`, which every one of
    /// them does. Do not read this as "any input change self-heals": only the
    /// listed ones do.
    ///
    /// The folded set is fingerprinted rather than left to its handler because
    /// a fold also arrives from the startup restore, which runs nowhere near
    /// the selection machinery.
    ///
    /// Deliberately cheaper than a full rebuild (no allocation, no sorting,
    /// no `HashMap`s, and no cryptographic hashing — a plain FNV-1a fold is
    /// plenty for a non-adversarial in-memory fingerprint) so
    /// `cached_epic_stats()` can call it unconditionally on every
    /// invocation, including the cache-hit fast path.
    pub(in crate::tui) fn compute_layout_fingerprint(self) -> u64 {
        let mut acc = fnv_seed();
        acc = fnv_fold(acc, self.board.tasks.len() as u64);
        for t in &self.board.tasks {
            acc = fnv_fold(acc, t.id.0 as u64);
            acc = fnv_fold(acc, t.status as u64);
            acc = fnv_fold(acc, t.epic_id.map_or(u64::MAX, |e| e.0 as u64));
            acc = fnv_fold(acc, t.sort_order.map_or(u64::MAX, |s| s as u64));
            // The Done column's ordering key, and the input
            // `EpicPlacement::newest_completion` is folded from — so a
            // completion the cache has not seen must read as a change.
            acc = fnv_fold(
                acc,
                t.completed_at
                    .map_or(u64::MAX, |at| at.timestamp_millis() as u64),
            );
        }
        acc = fnv_fold(acc, self.board.epics.len() as u64);
        for e in &self.board.epics {
            acc = fnv_fold(acc, e.id.0 as u64);
            acc = fnv_fold(acc, e.status as u64);
            acc = fnv_fold(acc, e.parent_epic_id.map_or(u64::MAX, |p| p.0 as u64));
            acc = fnv_fold(acc, e.sort_order.map_or(u64::MAX, |s| s as u64));
            // An epic's own completion outranks the derived subtask key in
            // Done (`EpicPlacement::sort_key`), so it moves the card too.
            acc = fnv_fold(
                acc,
                e.completed_at
                    .map_or(u64::MAX, |at| at.timestamp_millis() as u64),
            );
        }
        // Folded sections and folded epic groups are cached-view inputs that
        // are not board data. Without them the "same fingerprint means same
        // derived view" guarantee would stop holding the moment either folds.
        let acc = self.folds.fold_into_fingerprint(acc);
        let acc = self.epic_folds.fold_into_fingerprint(acc);

        // The board-wide filters (see `BoardFilters`), the lens and both
        // hide-lists. `epic_filter_cache`
        // and `epic_placements_cache` are both derived through them, so a
        // fingerprint blind to them would let a filter change serve a stale
        // board — the one hazard this fingerprint exists to catch.
        let mut acc = fnv_fold(acc, self.filter.lens as u64);
        acc = fnv_fold(acc, self.filter.mode as u64);
        acc = fnv_fold(acc, self.filter.repos.len() as u64);
        // Each repo is hashed on its own and the results combined with XOR, not
        // folded in sequence: `repos` is a `HashSet`, so a set rebuilt with the
        // same contents can iterate in a different order. A sequential fold
        // would read that as a change and throw the cache away for nothing.
        let mut repos = 0u64;
        for repo in &self.filter.repos {
            repos ^= fnv_bytes(repo.as_bytes());
        }
        acc = fnv_fold(acc, repos);
        // Hide-lists are sets too, so they are combined order-free like repos.
        // Tagged so hiding epic 7 and hiding package 7 read differently.
        let mut hidden = 0u64;
        for e in &self.filter.hidden_epics {
            hidden ^= fnv_fold(fnv_fold(fnv_seed(), 1), e.0 as u64);
        }
        for p in &self.filter.hidden_packages {
            hidden ^= fnv_fold(fnv_fold(fnv_seed(), 2), p.0 as u64);
        }
        acc = fnv_fold(acc, hidden);
        // The orchestrator view's cards are placed by inputs this fingerprint
        // does not otherwise see: the orchestration rows, task hosts and
        // whether an agent is detached.
        if self.filter.lens == crate::tui::types::Lens::Orchestrators {
            let o = &self.board.orchestration;
            for t in &self.board.tasks {
                acc = fnv_fold(acc, fnv_bytes(t.host.as_deref().unwrap_or("").as_bytes()));
                acc = fnv_fold(acc, u64::from(t.is_detached()));
            }
            for s in &o.orchestrations {
                acc = fnv_fold(acc, s.epic_id.0 as u64);
            }
            for r in &o.orchestrators {
                acc = fnv_fold(acc, r.epic_id.0 as u64);
                acc = fnv_fold(acc, fnv_bytes(r.host.as_bytes()));
            }
            for i in &o.open_items {
                acc = fnv_fold(
                    fnv_fold(acc, i.id as u64),
                    i.epic_id.map_or(0, |e| e.0) as u64,
                );
                acc = fnv_fold(acc, u64::from(i.answer.is_some()));
            }
        }
        fnv_fold(acc, fnv_bytes(self.search.query.as_bytes()))
    }

    /// Fingerprint of `board.tasks` id/position only, used to self-heal
    /// `task_index` in `find_task_mut`. Cheaper than
    /// `compute_layout_fingerprint()` (no epics, no status/sort_order) since
    /// `task_index` only maps id → Vec position and doesn't care about
    /// anything else. Catches the case a plain length check misses: a
    /// same-length wholesale replacement of `board.tasks` with a different
    /// id set (a length-only check would wrongly consider the old index
    /// still valid).
    pub(in crate::tui) fn compute_task_ids_fingerprint(self) -> u64 {
        let mut acc = fnv_seed();
        acc = fnv_fold(acc, self.board.tasks.len() as u64);
        for t in &self.board.tasks {
            acc = fnv_fold(acc, t.id.0 as u64);
        }
        acc
    }

    /// Build a list of items (tasks + epics) for a column in the current view.
    /// In board view, epics are included (positioned by derived status).
    /// In epic view, only subtasks are included (no epic cards).
    ///
    /// Passes `stats = None`: in non-flat mode with epics, epic sort order is derived
    /// by cloning all subtasks per epic. Prefer
    /// [`Self::column_items_for_status_with_placements`] with a pre-computed map
    /// whenever `compute_epic_placements()` can be called at the same site.
    #[cfg(test)]
    pub(crate) fn column_items_for_status(self, status: TaskStatus) -> Vec<ColumnItem<'a>> {
        self.column_items_for_status_with_placements(status, None)
    }

    /// Like `column_items_for_status` but uses a pre-computed placement map.
    ///
    /// This is the board's only column builder. A *task* card's column is its
    /// `TaskStatus` and nothing else (see `board-layout.allium`, "Board
    /// Columns"); an *epic* card's column comes from its subtree's visible
    /// work, which is what the placement map answers ("Epic Card Placement").
    /// The orchestrator view's cards come from [`Self::compute_orchestrator_cards`]. Sub-status groups cards into sections *within* the column,
    /// which [`Self::column_items_for_status_with_view_tasks`] emits as headers.
    pub fn column_items_for_status_with_placements(
        self,
        status: TaskStatus,
        placements: Option<&EpicPlacementMap>,
    ) -> Vec<ColumnItem<'a>> {
        let view_tasks = self.tasks_for_current_view();
        let pass = self.epic_search_pass();
        self.column_items_for_status_with_view_tasks(status, placements, &view_tasks, &pass)
    }

    /// Like `column_items_for_status_with_placements` but accepts a pre-computed view-task
    /// list and search pass, allowing `tasks_for_current_view()` and
    /// `epic_search_pass()` to be called once and reused across all columns (e.g. in
    /// `ColumnLayout::build`).
    pub(in crate::tui) fn column_items_for_status_with_view_tasks(
        self,
        status: TaskStatus,
        placements: Option<&EpicPlacementMap>,
        view_tasks: &[&'a Task],
        pass: &EpicSearchPass<'a>,
    ) -> Vec<ColumnItem<'a>> {
        if self.inbox_view() {
            return vec![];
        }
        if self.orchestrator_view() {
            return pass
                .orchestrator_cards(self)
                .iter()
                .filter(|(_, column)| *column == status)
                .map(|&(e, _)| ColumnItem::Orchestrator(e))
                .collect();
        }
        let tasks: Vec<&'a Task> = view_tasks
            .iter()
            .filter(|t| t.status == status)
            .copied()
            .collect();

        let items = if self.is_flattened_for_status(status) {
            let items = self.flattened_column_items(status, tasks, pass.epic_tree(self));
            self.with_finished_epic_cards(status, items, placements, pass)
        } else {
            self.hierarchical_column_items(status, tasks, placements, pass)
        };
        // Package cards lead the column, ahead of any section header
        // (`work-packages.allium: PackageCardPlacement`).
        let placements = pass.package_placements(self);
        if placements.is_empty() {
            return items;
        }
        self.package_cards_for_status(status, placements)
            .map(ColumnItem::WorkPackage)
            .chain(items)
            .collect()
    }

    /// A flattened column's task cards with each finished epic's card merged
    /// in at its own completion time (`BoardView.done_sort_key`): just ahead
    /// of the first task group whose key is not newer. Only Done holds such a
    /// card (`EpicPlacement::settle`), and Done has no sections and no
    /// headers, so `items` holds task cards only wherever one is merged.
    fn with_finished_epic_cards(
        self,
        status: TaskStatus,
        items: Vec<ColumnItem<'a>>,
        placements: Option<&EpicPlacementMap>,
        pass: &EpicSearchPass<'a>,
    ) -> Vec<ColumnItem<'a>> {
        if !self.renders_epics(status) {
            return items;
        }
        let placements = self.placements_or_compute(placements);
        if !placements.values().any(|p| p.appears_in(status)) {
            return items;
        }
        let mut epics: Vec<(CardOrderKey, &'a Epic)> = self
            .visible_epics_for_effective_view(pass)
            .filter_map(|e| {
                let p = placements.get(&e.id)?;
                p.appears_in(status)
                    .then(|| (CardOrderKey::completion(p.done_completion(e)), e))
            })
            .collect();
        if epics.is_empty() {
            return items;
        }
        epics.sort_by_key(|(key, e)| (*key, e.id.0));
        let tasks: Vec<&'a Task> = items
            .iter()
            .filter_map(|i| match i {
                ColumnItem::Task(t) => Some(*t),
                _ => None,
            })
            .collect();
        let lookup = crate::models::epic_id_lookup(&self.board.epics);
        let keys = self.flattened_group_keys(status, &tasks, &lookup);
        let tree = pass.epic_tree(self);
        let mut out = Vec::with_capacity(items.len() + epics.len());
        let mut pending = epics.into_iter().peekable();
        for item in items {
            if let ColumnItem::Task(t) = item {
                let key = keys.key_for(t, &lookup, tree);
                // An undated epic waits for the end of the column.
                while pending
                    .peek()
                    .is_some_and(|(at, _)| *at != CardOrderKey::Undated && *at <= key)
                {
                    if let Some((_, e)) = pending.next() {
                        out.push(ColumnItem::Epic(e));
                    }
                }
            }
            out.push(item);
        }
        out.extend(pending.map(|(_, e)| ColumnItem::Epic(e)));
        out
    }

    /// Flattened column: cards sorted by section, then epic group, then card
    /// key, with section and epic headers interleaved.
    pub(in crate::tui) fn flattened_column_items(
        self,
        status: TaskStatus,
        tasks: Vec<&'a Task>,
        tree: &crate::tui::types::EpicTree,
    ) -> Vec<ColumnItem<'a>> {
        let epic_lookup = crate::models::epic_id_lookup(&self.board.epics);

        // Sort: (section_priority, epic_sort_key, task_sort_key, task_id).
        // Orphan tasks (epic not in board) sort last within each section.
        // The section and the epic key are resolved once per card and
        // carried through, since `sort_by_key` calls its key function once
        // per *comparison* — and the chunking below needs the same section
        // answer the sort used.
        let group_keys = self.flattened_group_keys(status, &tasks, &epic_lookup);
        let mut sorted_tasks: Vec<FlatCard<'a>> = tasks
            .into_iter()
            .map(|t| {
                (
                    ColumnSection::for_task(t),
                    group_keys.key_for(t, &epic_lookup, tree),
                    CardOrderKey::for_task(t, status),
                    t,
                )
            })
            .collect();

        // The card's own key is hoisted for the same reason the section and
        // the group key are: `sort_by_key` calls its key function once per
        // COMPARISON, so anything built inside the closure is paid
        // O(n log n) times instead of n.
        sorted_tasks.sort_by_key(|&(section, epic_sk, card_sk, t)| {
            (section_sort_priority(section), epic_sk, card_sk, t.id.0)
        });

        // One pass over contiguous section runs: emit the section's header,
        // then — unless the section is folded — its epic headers, orphan
        // separator and cards. A folded section contributes its header and
        // nothing else; the epic header and the separator are decoration on
        // cards that are not being drawn.
        let mut items: Vec<ColumnItem<'a>> = Vec::with_capacity(sorted_tasks.len());
        for run in sorted_tasks.chunk_by(|(a, _, _, _), (b, _, _, _)| a == b) {
            let Some(section) = run[0].0 else {
                // A column with no sections: no section header and nothing to
                // fold, but it may still draw its epic tree.
                if self.draws_epic_headers(status) {
                    self.push_epic_groups(None, run, &epic_lookup, tree, &mut items);
                } else {
                    items.extend(run.iter().map(|&(_, _, _, t)| ColumnItem::Task(t)));
                }
                continue;
            };
            let at = SectionRef::new(status, section);
            if self.section_renders_collapsed(status, section) {
                items.push(ColumnItem::FoldedSection(FoldedHeader {
                    at,
                    hidden: run.len(),
                }));
                continue;
            }
            items.push(ColumnItem::SubstatusLabel(at));

            // One pass over contiguous epic-id runs within the section:
            // groups are already adjacent because `group_keys` sorted by
            // epic key before card key. A folded group contributes its
            // header alone; an open one contributes the epic header (when
            // the epic resolves) followed by its cards, and an orphan
            // separator when the run transitions away from an epic group.
            self.push_epic_groups(Some(at), run, &epic_lookup, tree, &mut items);
        }

        items
    }

    /// Emit the epic headers, orphan separator and cards of one open section
    /// run of a flattened column, laid out as the epic tree
    /// (board-layout.allium: "Flattened Mode", `EpicGroupTree`; "Epic Folding").
    /// `at` is `None` for a column with no sections, whose groups never fold
    /// (`BoardView.epic_groups_fold`).
    pub(in crate::tui) fn push_epic_groups(
        self,
        at: Option<SectionRef>,
        run: &[FlatCard<'a>],
        epic_lookup: &HashMap<EpicId, &'a Epic>,
        tree: &crate::tui::types::EpicTree,
        items: &mut Vec<ColumnItem<'a>>,
    ) {
        // Groups are already adjacent, because `group_keys` ranked them by
        // their epic's place in the tree before the card key. A task naming
        // an epic the board does not hold has no group to join: it is an
        // orphan, sorted with them (`FlattenedGroupKeys::key_for`), so it
        // goes below the separator like one.
        let mut groups: Vec<(EpicId, &[FlatCard<'a>])> = Vec::new();
        let mut orphans: Vec<&'a Task> = Vec::new();
        for group in run.chunk_by(|(_, _, _, a), (_, _, _, b)| a.epic_id == b.epic_id) {
            match group[0]
                .3
                .epic_id
                .filter(|eid| epic_lookup.contains_key(eid))
            {
                Some(eid) => groups.push((eid, group)),
                None => orphans.extend(group.iter().map(|&(_, _, _, t)| t)),
            }
        }
        // The section's compact tree (board-layout.allium: `EpicGroupTree`):
        // headers only where an epic owns a group here or branches meet, in
        // that tree's order, siblings by their place in the board's tree.
        let full: Vec<Vec<EpicId>> = groups.iter().map(|&(eid, _)| tree.full_path(eid)).collect();
        let compact = crate::epic_tree::CompactTree::build(&full, |e| tree.rank(e));

        // `open` is the path of headers the last group sat under, top first,
        // each with the index of its item when it drew folded: a group shares
        // the headers of the prefix it has in common with it, and draws the
        // rest. Under a folded header nothing more is drawn; the group's
        // cards join that header's hidden count.
        let mut open: Vec<(EpicId, Option<usize>)> = Vec::new();
        for &i in &compact.order {
            let group = groups[i].1;
            let path = compact.paths[i].as_slice();
            let shared = open
                .iter()
                .zip(path)
                .take_while(|((open_id, _), id)| open_id == *id)
                .count();
            open.truncate(shared);
            // Already under a folded header: count the cards there.
            if let Some(&(_, Some(at))) = open.iter().find(|(_, folded)| folded.is_some()) {
                if let Some(ColumnItem::FoldedEpic(header)) = items.get_mut(at) {
                    header.hidden += group.len();
                }
                continue;
            }
            let mut folded_at = None;
            for (depth, id) in path.iter().enumerate().skip(shared) {
                let Some(&epic) = epic_lookup.get(id) else {
                    continue;
                };
                let folded = at
                    .map(|at| EpicFoldRef { at, epic: epic.id })
                    .filter(|r| self.epic_group_renders_folded(*r));
                if let Some(fold_ref) = folded {
                    folded_at = Some(items.len());
                    items.push(ColumnItem::FoldedEpic(FoldedEpicHeader {
                        at: fold_ref,
                        epic,
                        hidden: group.len(),
                        depth,
                    }));
                    open.push((epic.id, folded_at));
                    break;
                }
                items.push(ColumnItem::EpicHeader(EpicHeaderRow { epic, depth }));
                open.push((epic.id, None));
            }
            if folded_at.is_none() {
                items.extend(group.iter().map(|&(_, _, _, t)| ColumnItem::Task(t)));
            }
        }
        if !orphans.is_empty() {
            if !groups.is_empty() {
                items.push(ColumnItem::OrphanSeparator);
            }
            items.extend(orphans.into_iter().map(ColumnItem::Task));
        }
    }

    /// Hierarchical column: tasks and epic cards sorted together by section,
    /// with a header per section run.
    pub(in crate::tui) fn hierarchical_column_items(
        self,
        status: TaskStatus,
        tasks: Vec<&'a Task>,
        placements: Option<&EpicPlacementMap>,
        pass: &EpicSearchPass<'a>,
    ) -> Vec<ColumnItem<'a>> {
        //
        // Decorate, sort, chunk. Each card's section AND ordering key are
        // resolved exactly once, up front, and carried through the sort:
        // `sort_by_key` calls its key function once per *comparison*, and
        // resolving an epic's section can mean a scan of `board.tasks`, so
        // computing it inside the comparator would pay for it O(n log n) times
        // and then again when grouping. The epic key is hoisted for the same
        // reason — and because the placement it needs is already in hand at the
        // push site below.
        let mut cards: Vec<(Option<ColumnSection>, CardOrderKey, ColumnItem<'a>)> = tasks
            .into_iter()
            .map(|t| {
                (
                    ColumnSection::for_task(t),
                    CardOrderKey::for_task(t, status),
                    ColumnItem::Task(t),
                )
            })
            .collect();

        // An epic card is not placed by epic.status but by its subtree's
        // visible work (board-layout.allium, "Epic Card Placement").
        let placements = &self.placements_or_compute(placements);
        for epic in self.visible_epics_for_effective_view(pass) {
            let Some(placement) = placements.get(&epic.id) else {
                continue;
            };
            if placement.appears_in(status) {
                cards.push((
                    self.epic_column_section(epic, status, Some(placements)),
                    CardOrderKey::Generic(epic.sort_key()),
                    ColumnItem::Epic(epic),
                ));
            }
        }

        cards.sort_by_key(|(section, key, item)| {
            let tie_break = match item {
                ColumnItem::Task(t) => t.id.0,
                ColumnItem::Epic(e) => e.id.0,
                ColumnItem::WorkPackage(_)
                | ColumnItem::Orchestrator(_)
                | ColumnItem::FoldedSection(_)
                | ColumnItem::FoldedEpic(_)
                | ColumnItem::EpicHeader(_)
                | ColumnItem::SubstatusLabel(_)
                | ColumnItem::OrphanSeparator => {
                    unreachable!("only Task and Epic items are built here")
                }
            };
            (section_sort_priority(*section), *key, tie_break)
        });

        // Same shape as the flattened path: a header per section run, and a
        // folded section contributes its header alone.
        let mut items: Vec<ColumnItem<'a>> = Vec::with_capacity(cards.len());
        for run in cards.chunk_by(|(a, _, _), (b, _, _)| a == b) {
            let Some(section) = run[0].0 else {
                items.extend(run.iter().map(|&(_, _, item)| item));
                continue;
            };
            let at = SectionRef::new(status, section);
            if self.section_renders_collapsed(status, section) {
                items.push(ColumnItem::FoldedSection(FoldedHeader {
                    at,
                    hidden: run.len(),
                }));
                continue;
            }
            items.push(ColumnItem::SubstatusLabel(at));
            items.extend(run.iter().map(|&(_, _, item)| item));
        }

        items
    }

    /// The per-group ordering keys a flattened column sorts its cards by.
    ///
    /// Outside Done a task's group is its epic, keyed by the epic's own
    /// `sort_key()`. In Done the group is keyed by the newest completion inside
    /// it — on the DIRECT epic, never the subtree that
    /// `EpicPlacement::sort_key` walks, because a sub-epic's tasks are a
    /// separate group with a key of their own, and never the epic's own
    /// `completed_at` either, for the same reason. The reasoning for all of it
    /// is in "Done Column Ordering" in `docs/specs/board-layout.allium`.
    pub(in crate::tui) fn flattened_group_keys(
        self,
        status: TaskStatus,
        tasks: &[&Task],
        epic_lookup: &HashMap<EpicId, &Epic>,
    ) -> FlattenedGroupKeys {
        if status != TaskStatus::Done {
            return FlattenedGroupKeys::default();
        }
        // One pass, and only over epics the board actually holds: an entry for
        // an epic_id naming no board epic could never be read, because such a
        // task takes the orphan path.
        let mut done: HashMap<EpicId, chrono::DateTime<chrono::Utc>> =
            HashMap::with_capacity(epic_lookup.len());
        for t in tasks.iter().copied() {
            let Some(eid) = t.epic_id.filter(|eid| epic_lookup.contains_key(eid)) else {
                continue;
            };
            if let Some(at) = crate::models::fold_newest_completion(done.get(&eid).copied(), t) {
                done.insert(eid, at);
            }
        }
        FlattenedGroupKeys { done: Some(done) }
    }

    /// The section an epic card renders under in the `status` column. `None`
    /// in a column with no sections.
    ///
    /// The answer is per column: it comes off that column's own slice of the
    /// subtree, not the epic's board-wide substatus (board-layout.allium,
    /// "Epic Card Placement"). Every caller of this question must go through
    /// here.
    ///
    /// `placements` is the per-frame map when the caller has it; without one
    /// this recomputes, because a caller that answered `None` instead would
    /// report "no section" for a card the board draws under a header.
    pub(in crate::tui) fn epic_column_section(
        self,
        epic: &Epic,
        status: TaskStatus,
        placements: Option<&EpicPlacementMap>,
    ) -> Option<ColumnSection> {
        let placements = self.placements_or_compute(placements);
        placements
            .get(&epic.id)
            .map(|p| p.substatus_in(epic, status))
            .unwrap_or(crate::models::EpicSubstatus::Unplanned)
            .column_section()
    }

    /// Whether `section` in the `status` column draws folded *right now*, as
    /// opposed to being recorded folded.
    ///
    /// A live search query forces every folded section open. That is the whole
    /// override: a section the query leaves empty renders no header either way,
    /// so "expand a folded section holding a match" and "ignore folds while a
    /// query is live" are the same rule (board-layout.allium: "Collapsed Sections").
    pub(in crate::tui) fn section_renders_collapsed(
        self,
        status: TaskStatus,
        section: ColumnSection,
    ) -> bool {
        self.column_has_rendered_fold(status) && self.folds.is_collapsed(status, section)
    }

    /// Whether `ref_` draws folded *right now*, on the same terms as
    /// `section_renders_collapsed` (board-layout.allium: "Epic Folding").
    pub(in crate::tui) fn epic_group_renders_folded(self, ref_: EpicFoldRef) -> bool {
        self.column_has_rendered_fold(ref_.at.status) && self.epic_folds.is_folded(ref_)
    }

    /// Count the column items that can hold the cursor, for a status. Use this
    /// wherever only a count is needed — navigation bounds, clamp guards —
    /// rather than calling `column_items_for_status(s).len()`, which also counts
    /// the decorators (`EpicHeader`, an expanded `SubstatusLabel`,
    /// `OrphanSeparator`).
    ///
    /// Answers analytically — no sort, no item list — while the column has no
    /// folded section, which is the overwhelmingly common case and the reason
    /// this exists. With a fold active the arithmetic no longer holds (hidden
    /// cards drop out, folded headers join in), so it falls back to counting
    /// the built list.
    ///
    /// Derives the view tasks and the search pass itself, so it suits a caller
    /// with a single status in hand (`handle_navigate_row`). A caller that needs
    /// several statuses in one action should use [`Self::column_item_counts`],
    /// which derives both once for all of them.
    pub(in crate::tui) fn column_item_count(self, status: TaskStatus) -> usize {
        let view_tasks = self.tasks_for_current_view();
        let cached = self.cached_placements();
        let placements = self.placements_or_compute(cached.as_deref());
        self.column_item_count_with(status, &view_tasks, &self.epic_search_pass(), &placements)
    }

    /// [`Self::column_item_count`] against pre-computed view tasks and search
    /// pass, so counting every column in one action scans the board once and
    /// builds one index rather than one of each per column.
    pub(in crate::tui) fn column_item_count_with(
        self,
        status: TaskStatus,
        view_tasks: &[&'a Task],
        pass: &EpicSearchPass<'a>,
        placements: &EpicPlacementMap,
    ) -> usize {
        if self.inbox_view() {
            return 0;
        }
        if self.orchestrator_view() {
            return pass
                .orchestrator_cards(self)
                .iter()
                .filter(|(_, column)| *column == status)
                .count();
        }
        if self.column_has_rendered_fold(status) {
            return self
                .column_items_for_status_with_view_tasks(status, Some(placements), view_tasks, pass)
                .iter()
                .filter(|i| i.is_selectable())
                .count();
        }
        let task_count = view_tasks.iter().filter(|t| t.status == status).count()
            + pass
                .package_placements(self)
                .values()
                .filter(|p| p.appears_in(status))
                .count();

        // Epic cards are placed by their visible work, so this counts the ones
        // this column draws rather than the ones whose recorded status matches it.
        if !self.renders_epics(status) {
            return task_count;
        }
        let epic_count = self
            .visible_epics_for_effective_view(pass)
            .filter(|e| placements.get(&e.id).is_some_and(|p| p.appears_in(status)))
            .count();
        task_count + epic_count
    }

    /// Selectable item counts for every board column, in `TaskStatus::ALL`
    /// order, from one board scan and one search pass. Used by
    /// `Self::clamp_selection`, which needs all four counts in one action and
    /// interleaves `selection_mut()` writes — so it takes the counts up front
    /// rather than holding a board borrow across the writes.
    pub(in crate::tui) fn column_item_counts(self) -> [usize; TaskStatus::COLUMN_COUNT] {
        let view_tasks = self.tasks_for_current_view();
        let pass = self.epic_search_pass();
        let cached = self.cached_placements();
        let placements = self.placements_or_compute(cached.as_deref());
        std::array::from_fn(|i| {
            self.column_item_count_with(TaskStatus::ALL[i], &view_tasks, &pass, &placements)
        })
    }

    /// When in an overlay (TaskDetail), returns the board mode
    /// beneath (Board or Epic) by peeling away `previous` links. Returns
    /// [`BoardViewMode`] rather than `&ViewMode` so callers get an exhaustive
    /// 2-variant match with no `unreachable!` fallback for the overlay variants.
    pub(in crate::tui) fn effective_view_mode(self) -> BoardViewMode<'a> {
        let mut current = &self.board.view_mode;
        loop {
            match current {
                ViewMode::Board(sel) => return BoardViewMode::Board(sel),
                ViewMode::Epic {
                    epic_id, selection, ..
                } => {
                    return BoardViewMode::Epic {
                        epic_id: *epic_id,
                        selection,
                    }
                }
                ViewMode::Package {
                    package_id,
                    selection,
                    ..
                } => {
                    return BoardViewMode::Package {
                        package_id: *package_id,
                        selection,
                    }
                }
                ViewMode::TaskDetail { previous, .. } => current = previous,
            }
        }
    }

    /// Returns whether the given epic should be shown under the current repo filter.
    /// An epic matches if:
    /// - No repo filter is active, OR
    /// - The epic has no subtasks (always show empty epics), OR
    /// - At least one subtask's repo_path matches the filter.
    ///
    /// Tasks under a hidden sub-epic do not count: hidden work cannot keep an
    /// ancestor's card alive (see [`Self::unhidden_subtree`]).
    pub(in crate::tui) fn epic_repo_matches(self, epic_id: EpicId) -> bool {
        if let Some(ref cache) = self.layout.epic_filter_cache {
            if let Some(&(repo_matches, _)) = cache.get(&epic_id) {
                return repo_matches;
            }
        }
        if self.filter.repos.is_empty() {
            return true;
        }
        epic_repo_matches_for_ids(
            &self.board.tasks,
            self.filter,
            &self.unhidden_subtree(epic_id),
        )
    }

    /// `epic_id` and its descendants, less every epic the hide-list hides —
    /// the epics whose tasks may vouch for `epic_id`'s card.
    pub(in crate::tui) fn unhidden_subtree(self, epic_id: EpicId) -> HashSet<EpicId> {
        let hidden =
            crate::models::hidden_epic_closure(&self.filter.hidden_epics, &self.board.epics);
        let mut ids = crate::models::descendant_epic_ids(epic_id, &self.board.epics);
        ids.retain(|id| !hidden.contains(id));
        ids
    }

    pub(in crate::tui) fn epic_matches(self, epic_id: EpicId) -> bool {
        if let Some(ref cache) = self.layout.epic_filter_cache {
            if let Some(&(_, active_matches)) = cache.get(&epic_id) {
                return active_matches;
            }
        }
        if !self.filter.lens.only_active() {
            return true;
        }
        epic_active_matches_for_ids(&self.board.tasks, &self.unhidden_subtree(epic_id))
    }

    /// Build the per-pass search index for the current board and query. Doing
    /// this is only worthwhile behind a `search_active()` check — it always
    /// pays the O(tasks + epics) build cost.
    pub(in crate::tui) fn epic_search_index(self) -> EpicSearchIndex<'a> {
        #[cfg(test)]
        EPIC_SEARCH_INDEX_BUILDS.with(|c| c.set(c.get() + 1));
        // The query is lowercased and parsed once per pass inside
        // `board_filters`, not per epic: this is the render hot path.
        let filters = self.board_filters();
        EpicSearchIndex {
            task_owners: epic_ids_owning_matching_task(&self.board.tasks, &filters),
            by_id: crate::models::epic_id_lookup(&self.board.epics),
            children: crate::models::build_children_map(&self.board.epics),
            query_lower: filters.query_lower,
            id_digits: filters.id_digits,
            hidden_epics: filters.hidden_epics,
        }
    }

    /// Whether the epic should be shown under the active board-search query,
    /// answered from a prebuilt [`EpicSearchIndex`].
    ///
    /// `E`'s own title/id match needs no extra gating: callers (see
    /// [`Self::visible_epics_for_effective_view`]) already require
    /// `epic_matches(E) && epic_repo_matches(E)` before this predicate runs.
    /// A descendant sub-epic or descendant task only counts toward `E`'s
    /// match when it would itself be visible under the repo and only-active
    /// filters — a descendant the board hides cannot keep `E`'s card alive,
    /// since the card would then be a dead end. See board_search_filter in
    /// `docs/specs/board-layout.allium`.
    ///
    /// Deliberately uncached across renders, unlike [`Self::epic_matches`] and
    /// [`Self::epic_repo_matches`]: see the note on [`EpicSearchIndex`].
    pub(in crate::tui) fn epic_search_matches_indexed(
        self,
        index: &EpicSearchIndex<'_>,
        epic_id: EpicId,
    ) -> bool {
        if index.own_match_by_id(epic_id) {
            return true;
        }

        let epic_ids = crate::models::descendant_epic_ids_with_map(epic_id, &index.children);

        let sub_epic_matches = epic_ids.iter().any(|&id| {
            id != epic_id
                && !index.hidden_epics.contains(&id)
                && index.own_match_by_id(id)
                && self.epic_matches(id)
                && self.epic_repo_matches(id)
        });
        if sub_epic_matches {
            return true;
        }

        epic_ids.iter().any(|id| index.task_owners.contains(id))
    }

    /// Whether the epic should be shown under the active board-search query.
    ///
    /// Single-epic convenience: builds a one-shot [`EpicSearchIndex`] and
    /// delegates to [`Self::epic_search_matches_indexed`]. The empty-query fast
    /// path keeps a non-searching caller free.
    ///
    /// Test-only. Every production caller filters many epics in one pass and so
    /// builds the index once — see [`Self::visible_epics_for_effective_view`];
    /// building a fresh index per epic is exactly the O(epics x tasks) shape
    /// that pass exists to avoid. It survives for the per-epic assertions in
    /// `src/tui/tests/search.rs`, which
    /// `visible_epic_cards_agree_with_the_single_epic_predicate` ties back to
    /// the view pass so the two paths cannot drift.
    #[cfg(test)]
    pub(in crate::tui) fn epic_search_matches(&self, epic_id: EpicId) -> bool {
        if !self.search_active() {
            return true;
        }
        self.epic_search_matches_indexed(&self.epic_search_index(), epic_id)
    }

    /// An empty [`EpicSearchPass`] for one pass over the board. Build this once
    /// per frame / per action, next to `tasks_for_current_view()`, and thread it
    /// into every column build in that pass.
    pub(in crate::tui) fn epic_search_pass(self) -> EpicSearchPass<'a> {
        EpicSearchPass::default()
    }

    /// Epics visible in the current board/epic view, filtered by the active
    /// repo / only-active filters and the board-search query: root epics (no
    /// parent) in `Board` mode, direct children of the current epic in `Epic`
    /// mode. Shared by `column_items_for_status_with_view_tasks`,
    /// and `column_item_count_with` so an epic-visibility rule change is made
    /// in one place instead of two.
    ///
    /// This answers *which* epics have a card at all. *Where* each one's cards
    /// land is a separate question, answered by `compute_epic_placements`.
    ///
    /// `pass` carries the search index for the whole pass (see
    /// [`Self::epic_search_pass`]), shared across every column in it — which is
    /// what keeps a frame at one O(tasks) scan rather than one per epic *and*
    /// one per column.
    ///
    /// `'p` is the borrow of the pass, kept separate from `'a` (the board borrow
    /// the yielded epics carry) so a caller can drop the pass while the items it
    /// produced live on.
    pub(in crate::tui) fn visible_epics_for_effective_view<'p>(
        self,
        pass: &'p EpicSearchPass<'a>,
    ) -> impl Iterator<Item = &'a Epic> + 'p {
        // Root epics on the main board, direct children in an epic view, and
        // the linked epics, at any depth, in a package view.
        enum Scope {
            Children(Option<EpicId>),
            Linked(HashSet<EpicId>),
        }
        let scope = match self.effective_view_mode() {
            BoardViewMode::Board(_) => Scope::Children(None),
            BoardViewMode::Epic { epic_id, .. } => Scope::Children(Some(epic_id)),
            BoardViewMode::Package { package_id, .. } => {
                Scope::Linked(self.package_item_ids(package_id).1)
            }
        };
        // Hidden epics draw no card anywhere, a hidden ancestor hiding its
        // whole subtree (`board-layout.allium`, "Hidden Epics and Work
        // Packages"). Built once per pass, free when nothing is hidden.
        let hidden = pass.hidden_epics(self);
        self.board
            .epics
            .iter()
            .filter(move |e| match &scope {
                Scope::Children(parent) => e.parent_epic_id == *parent,
                Scope::Linked(ids) => ids.contains(&e.id),
            })
            .filter(move |e| !hidden.contains(&e.id))
            .filter(move |e| {
                self.epic_matches(e.id) && self.epic_repo_matches(e.id) && pass.admits(self, e.id)
            })
    }

    /// Epics eligible as reparent targets for `target`.
    ///
    /// Hidden epics stay eligible here and in [`Self::move_task_target_epics`]:
    /// the hide-list narrows what the board shows, and moving work into a
    /// hidden epic is an explicit choice the picker should not refuse.
    ///
    /// Excludes the target epic and its descendants (cycle prevention), epics
    /// in `Done` status, and epics filtered out by the active repo /
    /// only-active filters (using the same predicates the board uses to decide
    /// epic visibility).
    pub(in crate::tui) fn reparent_target_epics(self, target: EpicId) -> Vec<&'a Epic> {
        let excluded = crate::models::descendant_epic_ids(target, &self.board.epics);
        self.board
            .epics
            .iter()
            .filter(|e| {
                !excluded.contains(&e.id)
                    && e.status != TaskStatus::Done
                    && self.epic_matches(e.id)
                    && self.epic_repo_matches(e.id)
            })
            .collect()
    }

    /// Epics eligible as move-to-epic targets for a task.
    ///
    /// Unlike [`Self::reparent_target_epics`], there is no descendant exclusion
    /// (a task can never be an ancestor of an epic, so no cycle is possible).
    /// Excludes epics in `Done` status and epics hidden by the active repo /
    /// only-active filters, using the same visibility predicates the board
    /// uses.
    pub(in crate::tui) fn move_task_target_epics(self) -> Vec<&'a Epic> {
        self.board
            .epics
            .iter()
            .filter(|e| {
                e.status != TaskStatus::Done
                    && self.epic_matches(e.id)
                    && self.epic_repo_matches(e.id)
            })
            .collect()
    }

    /// True when a board-search query is active (non-empty).
    pub(in crate::tui) fn search_active(self) -> bool {
        !self.search.query.is_empty()
    }

    /// Whether any fold — a section fold or an epic fold — actually takes
    /// effect in this column right now.
    ///
    /// Not just "a fold is recorded here": a live search query overrides every
    /// fold, so during one this is false and the column renders as if nothing
    /// were folded. The override is stated here and read by both the render
    /// path and the item count, so the two cannot disagree about it.
    pub(in crate::tui) fn column_has_rendered_fold(self, status: TaskStatus) -> bool {
        !self.search_active() && (self.folds.any_in(status) || self.epic_folds.any_in(status))
    }
}

impl App {
    /// Return an `Arc`-wrapped `EpicStatsMap`, computing and caching on first call.
    ///
    /// Cloning the returned `Arc` is O(1) (atomic ref-count); the underlying
    /// `HashMap` is not copied.  Also populates `children_map_cache`,
    /// `column_anchor_cache`, and `epic_filter_cache` on first call so that
    /// rendering and navigation handlers can do O(1) lookups without re-scanning.
    ///
    /// Call `invalidate_layout_cache()` whenever `board.tasks` or `board.epics`
    /// are mutated to force a fresh computation on the next call. This is an
    /// optimization, not a correctness requirement: this method compares a
    /// fingerprint of the current board against the one captured when the
    /// cache was last populated, and self-heals (rebuilds) on mismatch even
    /// if invalidation was never called. See `compute_layout_fingerprint()`.
    pub(in crate::tui) fn cached_epic_stats(&mut self) -> Arc<EpicStatsMap> {
        let fingerprint = self.view().compute_layout_fingerprint();
        if self.layout.epic_stats_cache.is_some()
            && self.layout.layout_cache_fingerprint != Some(fingerprint)
        {
            self.invalidate_layout_cache();
        }
        if let Some(arc) = &self.layout.epic_stats_cache {
            return Arc::clone(arc);
        }
        // Build the children map once; store it so callers can reuse it.
        let children_map = crate::models::build_children_map(&self.board.epics);
        let stats = Arc::new(self.view().compute_epic_stats_with_map(&children_map));

        // Build epic_filter_cache: (epic_repo_matches, epic_matches) per epic,
        // using the already-built children_map so descendant traversal is O(1) per epic.
        // Computed before children_map is moved into children_map_cache.
        let filter_cache: HashMap<EpicId, (bool, bool)> = {
            let tasks = &self.board.tasks;
            let filter = &self.filter;
            // Hidden work cannot vouch for an ancestor (`unhidden_subtree`).
            let hidden =
                crate::models::hidden_epic_closure(&filter.hidden_epics, &self.board.epics);
            self.board
                .epics
                .iter()
                .map(|e| {
                    let mut epic_ids =
                        crate::models::descendant_epic_ids_with_map(e.id, &children_map);
                    epic_ids.retain(|id| !hidden.contains(id));
                    let repo_matches = epic_repo_matches_for_ids(tasks, filter, &epic_ids);
                    let active_matches = if !filter.lens.only_active() {
                        true
                    } else {
                        epic_active_matches_for_ids(tasks, &epic_ids)
                    };
                    (e.id, (repo_matches, active_matches))
                })
                .collect()
        };
        self.layout.epic_filter_cache = Some(filter_cache);
        self.layout.children_map_cache = Some(children_map);

        // Build column_anchor_cache: sorted selectable items per status.
        // Hoist tasks_for_current_view() and the search pass out of the loop
        // so each is computed once, not once per status.
        let view_tasks = self.view().tasks_for_current_view();
        let pass = self.view().epic_search_pass();
        let placements = self.view().compute_epic_placements();
        let mut anchor_cache: HashMap<TaskStatus, Vec<ColumnAnchor>> = HashMap::new();
        for &status in TaskStatus::ALL.iter() {
            let anchors: Vec<ColumnAnchor> = self
                .view()
                .column_items_for_status_with_view_tasks(
                    status,
                    Some(&placements),
                    &view_tasks,
                    &pass,
                )
                .into_iter()
                .filter_map(|item| item.anchor())
                .collect();
            anchor_cache.insert(status, anchors);
        }
        self.layout.column_anchor_cache = Some(anchor_cache);

        self.layout.epic_placements_cache = Some(Arc::new(placements));
        self.layout.epic_stats_cache = Some(Arc::clone(&stats));
        self.layout.layout_cache_fingerprint = Some(fingerprint);
        stats
    }

    /// Discard all layout caches so the next `cached_epic_stats()` call
    /// recomputes from the current board state. Handlers that mutate
    /// `board.tasks`/`board.epics` should still call this (directly or via
    /// `sync_board_selection`) as a perf optimization — it forces an
    /// immediate rebuild rather than waiting for the next
    /// `cached_epic_stats()` call to detect the fingerprint mismatch — but it
    /// is no longer required for correctness.
    pub(in crate::tui) fn invalidate_layout_cache(&mut self) {
        self.layout.invalidate();
    }
}
