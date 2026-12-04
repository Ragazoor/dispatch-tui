//! Selection state and batch operation handlers.

use crate::models::{EpicId, TaskId, TaskStatus};

use super::super::types::*;
use super::super::App;

impl App {
    /// Fold or unfold the section the cursor is in
    /// (`docs/specs/tasks.allium`: ToggleSectionCollapse).
    ///
    /// Writes the *recorded* set, so a section a live search query is holding
    /// open still toggles — the change then shows when the query clears. The
    /// cursor target is chosen here and written before reconciling, never left
    /// to `sync_board_selection`'s anchor search: after a fold the anchor names
    /// a card that is no longer rendered, that search fails, and the fallback
    /// clamp leaves an in-bounds row *numerically unchanged* — which for a card
    /// anywhere but first in its section is a card in the next section.
    pub(in crate::tui) fn handle_toggle_section_collapse(&mut self) -> Vec<Command> {
        let Some(section) = self.cursor_section() else {
            // No section under the cursor: an unsectioned column, an empty
            // column, or the select-all row. Nothing to fold.
            return vec![];
        };
        let col = self.selection().column();
        let Some(status) = TaskStatus::from_column_index(col.wrapping_sub(1)) else {
            return vec![];
        };

        self.folds.toggle(status, section);

        // Where the cursor goes: onto the section's own header when folding,
        // onto its first card when unfolding. Either way it stays in the
        // section the user acted on. Resolved before the write so the anchor
        // lookup and `selection_mut()` do not overlap.
        let target = if self.folds.is_collapsed(status, section) {
            Some(ColumnAnchor::Section(SectionRef::new(status, section)))
        } else {
            // `None` here means the section holds nothing, so unfolding
            // revealed no card to land on — leave the cursor to the clamp.
            self.first_card_anchor_in_section(status, section)
        };
        if let Some(target) = target {
            self.selection_mut().anchor = Some(target);
        }
        self.sync_board_selection();
        self.persist_section_folds()
    }

    /// The section the cursor is in — the section of the card under it, or the
    /// section a folded header under it names. `None` anywhere else.
    fn cursor_section(&self) -> Option<crate::models::ColumnSection> {
        let item = self.selected_column_item()?;
        match item {
            // A folded section names its own; every card is asked.
            ColumnItem::FoldedSection(header) => Some(header.at.section),
            _ => {
                // An epic card's section is read off its column, so the
                // column the cursor is in is part of the question.
                let status = TaskStatus::from_column_index(self.selection().column() - 1)?;
                let cached = self.view().cached_placements();
                self.item_section(&item, status, cached.as_deref())
            }
        }
    }

    /// The anchor of the first card in `section`, or `None` when it holds
    /// none.
    ///
    /// Asks each card its own section rather than watching for the section's
    /// header and taking whatever follows: the answer then does not depend on
    /// the builder emitting a header immediately before its cards.
    fn first_card_anchor_in_section(
        &mut self,
        status: TaskStatus,
        section: crate::models::ColumnSection,
    ) -> Option<ColumnAnchor> {
        let cached = self.view().cached_placements();
        let placements = match cached {
            Some(ref p) => std::sync::Arc::clone(p),
            None => std::sync::Arc::new(self.view().compute_epic_placements()),
        };
        self.view()
            .column_items_for_status_with_placements(status, Some(&placements))
            .into_iter()
            .find(|item| self.item_section(item, status, Some(&placements)) == Some(section))
            .and_then(|item| item.anchor())
    }

    /// The section a card renders under, or `None` for anything that is not a
    /// card. One resolver for tasks and epics alike, so the two cannot answer
    /// the same question differently.
    fn item_section(
        &self,
        item: &ColumnItem<'_>,
        status: TaskStatus,
        placements: Option<&EpicPlacementMap>,
    ) -> Option<crate::models::ColumnSection> {
        match item {
            ColumnItem::Task(t) => crate::models::ColumnSection::for_task(t),
            ColumnItem::Epic(e) => self.view().epic_column_section(e, status, placements),
            ColumnItem::WorkPackage(_)
            | ColumnItem::Orchestrator(_)
            | ColumnItem::FoldedSection(_)
            | ColumnItem::FoldedEpic(_)
            | ColumnItem::SubstatusLabel(_)
            | ColumnItem::EpicHeader(_)
            | ColumnItem::OrphanSeparator => None,
        }
    }

    fn persist_section_folds(&self) -> Vec<Command> {
        Self::persist_setting(crate::tui::COLLAPSED_SECTIONS_KEY, self.folds.serialise())
    }

    /// Fold or unfold the flattened epic group the cursor is in
    /// (`docs/specs/tasks.allium`: ToggleEpicFold). Same shape as
    /// `handle_toggle_section_collapse`, over an epic group instead of a
    /// substatus section.
    pub(in crate::tui) fn handle_toggle_epic_fold(&mut self) -> Vec<Command> {
        let Some(fold_ref) = self.cursor_epic_fold_ref() else {
            // Nowhere else is an epic group to fold: a card with no epic, an
            // unflattened column, a flattened column with no header for the
            // group at all, and the select-all cursor position all leave the
            // key doing nothing.
            return vec![];
        };

        self.epic_folds.toggle(fold_ref);

        let target = if self.epic_folds.is_folded(fold_ref) {
            Some(ColumnAnchor::EpicFold(fold_ref))
        } else {
            self.first_card_anchor_in_epic_group(fold_ref)
        };
        if let Some(target) = target {
            self.selection_mut().anchor = Some(target);
        }
        self.sync_board_selection();
        self.persist_epic_folds()
    }

    /// The flattened epic group the cursor is in — the epic and section of the
    /// card under it, or the ones a folded header under it names. `None` anywhere else,
    /// including a card in a column that is not being flattened: there is no
    /// epic-header row there to fold (board-layout.allium, "Epic Folding").
    fn cursor_epic_fold_ref(&self) -> Option<EpicFoldRef> {
        match self.selected_column_item()? {
            ColumnItem::FoldedEpic(header) => Some(header.at),
            ColumnItem::Task(t) => {
                let epic_id = t.epic_id?;
                let status = TaskStatus::from_column_index(self.selection().column() - 1)?;
                if !self.view().is_flattened_for_status(status) {
                    return None;
                }
                // The column builder draws epic headers only inside a section
                // run, keyed on this same `ColumnSection::for_task`
                // (`BoardView::flattened_column_items`), so a card with no
                // section (the flattened Done column, the searching Backlog)
                // has no group to fold (board-layout.allium:
                // `BoardView.epic_groups_fold`).
                let section = crate::models::ColumnSection::for_task(t)?;
                self.board.epics.iter().find(|e| e.id == epic_id)?;
                Some(EpicFoldRef::new(status, section, epic_id))
            }
            _ => None,
        }
    }

    /// The anchor of the first selectable item under the epic's open header
    /// in the group's own section — its own first card, or with none of its
    /// own, the first in its subtree (board-layout.allium: "Epic Folding") —
    /// or `None` when the group holds nothing.
    fn first_card_anchor_in_epic_group(&mut self, group: EpicFoldRef) -> Option<ColumnAnchor> {
        let cached = self.view().cached_placements();
        let placements = self.view().placements_or_compute(cached.as_deref());
        let items = self
            .view()
            .column_items_for_status_with_placements(group.at.status, Some(&placements));
        // The epic's header can open a group in more than one section; only
        // the one in the group's section counts. Each candidate's first
        // selectable item is asked its own section, as
        // `first_card_anchor_in_section` does, so the answer does not depend
        // on where the builder puts section labels. A header no deeper than
        // this one ends the subtree.
        let in_group_section = |item: &ColumnItem<'_>| match item {
            ColumnItem::Task(t) => {
                crate::models::ColumnSection::for_task(t) == Some(group.at.section)
            }
            ColumnItem::FoldedEpic(h) => h.at.at == group.at,
            _ => false,
        };
        let within = |item: &ColumnItem<'_>, depth: usize| match item {
            ColumnItem::EpicHeader(h) => h.depth > depth,
            ColumnItem::FoldedEpic(h) => h.depth > depth,
            ColumnItem::Task(_) => true,
            _ => false,
        };
        items
            .iter()
            .enumerate()
            .filter_map(|(at, item)| match item {
                ColumnItem::EpicHeader(h) if h.epic.id == group.epic => Some((at, h.depth)),
                _ => None,
            })
            .find_map(|(at, depth)| {
                items[at + 1..]
                    .iter()
                    .take_while(|item| within(item, depth))
                    .find(|item| item.is_selectable())
                    .filter(|item| in_group_section(item))
                    .and_then(ColumnItem::anchor)
            })
    }

    /// Move each fold whose epic the compact tree no longer draws onto the
    /// epics that now head what it hid, and save the set when one moved
    /// (`tasks.allium`: FoldMovesToDrawnDescendant). Judged on the column
    /// unfiltered — every task it holds on the main board, with no search,
    /// lens, hide or repo filter — so a passing filter never moves a fold.
    pub(in crate::tui) fn move_skipped_epic_folds(&mut self) -> Vec<Command> {
        let columns = [TaskStatus::Running, TaskStatus::Review];
        // The common case: no fold recorded, nothing to move.
        if columns.iter().all(|&s| !self.epic_folds.any_in(s)) {
            return vec![];
        }
        let tree = crate::tui::types::EpicTree::build(&self.board.epics, None);
        let lookup = crate::models::epic_id_lookup(&self.board.epics);
        let mut moved = false;
        for status in columns {
            let folded = self.epic_folds.folded_in(status);
            if folded.is_empty() {
                continue;
            }
            // Each folded section's groups, as full paths in the board's tree.
            // A section with no fold has nothing to move and is not laid out.
            let mut sections: std::collections::BTreeMap<_, (Vec<EpicId>, Vec<Vec<EpicId>>)> =
                std::collections::BTreeMap::new();
            for task in self.board.tasks.iter().filter(|t| t.status == status) {
                let Some(eid) = task.epic_id.filter(|e| lookup.contains_key(e)) else {
                    continue;
                };
                let Some(section) = crate::models::ColumnSection::for_task(task)
                    .filter(|&s| folded.iter().any(|g| g.at.section == s))
                else {
                    continue;
                };
                let (seen, groups) = sections.entry(section).or_default();
                if !seen.contains(&eid) {
                    seen.push(eid);
                    groups.push(tree.full_path(eid));
                }
            }
            let laid_out: std::collections::BTreeMap<_, _> = sections
                .into_iter()
                .map(|(section, (_, groups))| {
                    // The same sibling order the column draws, so the fold
                    // moves to the epic the column shows.
                    let compact = crate::epic_tree::CompactTree::build(&groups, |e| tree.rank(e));
                    (section, (groups, compact))
                })
                .collect();
            // Each fold is judged on its own section's tree only: a section
            // with no task in it leaves its folds inert.
            for group in folded {
                let Some((groups, compact)) = laid_out.get(&group.at.section) else {
                    continue;
                };
                if compact.draws(group.epic) {
                    continue;
                }
                let takers = compact.takers(groups, group.epic);
                if !takers.is_empty() {
                    self.epic_folds.move_down(group, &takers);
                    moved = true;
                }
            }
        }
        if !moved {
            return vec![];
        }
        self.invalidate_layout_cache();
        self.persist_epic_folds()
    }

    fn persist_epic_folds(&self) -> Vec<Command> {
        Self::persist_setting(crate::tui::COLLAPSED_EPICS_KEY, self.epic_folds.serialise())
    }

    /// Wrap a serialised setting as the settings-write command the fold and
    /// board-filter handlers return.
    pub(in crate::tui) fn persist_setting(key: &str, value: String) -> Vec<Command> {
        vec![Command::Settings(
            crate::tui::commands::SettingsCommand::PersistStringSetting {
                key: key.to_string(),
                value,
            },
        )]
    }

    pub(in crate::tui) fn handle_select_all_column(&mut self) -> Vec<Command> {
        let col = self.selection().column();
        let Some(status) = TaskStatus::from_column_index(col - 1) else {
            return vec![];
        };
        let placements = self.view().compute_epic_placements();
        let items = self
            .view()
            .column_items_for_status_with_placements(status, Some(&placements));
        let mut task_ids = Vec::new();
        let mut epic_ids = Vec::new();
        for item in &items {
            match item {
                ColumnItem::Task(t) => task_ids.push(t.id),
                ColumnItem::Epic(e) => epic_ids.push(e.id),
                // Not selectable for batch actions: a package is not a card
                // any batch action applies to.
                ColumnItem::WorkPackage(_)
                | ColumnItem::Orchestrator(_)
                | ColumnItem::FoldedSection(_)
                | ColumnItem::FoldedEpic(_)
                | ColumnItem::EpicHeader(_)
                | ColumnItem::SubstatusLabel(_)
                | ColumnItem::OrphanSeparator => {}
            }
        }
        self.select.toggle_all(&task_ids, &epic_ids);
        vec![]
    }

    /// `tasks.allium: BatchDelete` — permanently deletes the selected tasks
    /// and epics in one operation, or nothing at all. Every task must be
    /// `done`, and every epic's whole subtree must be done (an empty subtree
    /// qualifies); one failing item refuses the whole batch, and the status
    /// bar names it ("No partial batches" in the spec's guidance).
    pub(in crate::tui) fn handle_batch_delete(&mut self) -> Vec<Command> {
        let task_ids: Vec<TaskId> = self.select.tasks.iter().copied().collect();
        let epic_ids: Vec<EpicId> = self.select.epics.iter().copied().collect();

        let bad_task = task_ids.iter().copied().find(|id| {
            self.board
                .find_task(*id)
                .is_some_and(|t| t.status != TaskStatus::Done)
        });
        if let Some(id) = bad_task {
            let title = self
                .board
                .find_task(id)
                .map(|t| crate::tui::truncate_title(&t.title, crate::tui::TITLE_DISPLAY_LENGTH))
                .unwrap_or_default();
            self.status
                .set(format!("Cannot delete: {title} is not done"));
            return vec![];
        }
        let bad_epic = epic_ids
            .iter()
            .copied()
            .find(|id| !self.board.epic_subtree_all_done(*id));
        if let Some(id) = bad_epic {
            let title = self
                .board
                .epics
                .iter()
                .find(|e| e.id == id)
                .map(|e| crate::tui::truncate_title(&e.title, crate::tui::TITLE_DISPLAY_LENGTH))
                .unwrap_or_default();
            self.status
                .set(format!("Cannot delete: epic {title} has unfinished work"));
            return vec![];
        }

        // The runtime makes the batch's atomic delete first and starts the
        // teardowns only after it (tasks.allium: BatchDelete), so they carry no
        // guard of their own. The selection stays until the delete goes through, so
        // a refusal leaves it to be narrowed (`TaskMessage::BatchDeleted`).
        let mut cleanups = Vec::new();
        let mut cmds = Vec::new();
        let mut collect = |found: Vec<Command>| {
            let (rest, targets) = super::epics::split_teardowns(found);
            cmds.extend(rest);
            cleanups.extend(targets);
        };
        for &id in &epic_ids {
            collect(self.teardown_epic_subtree(id, None));
        }
        let mut surviving_task_ids = Vec::new();
        for id in task_ids {
            // A task inside a deleted epic's subtree is already gone — the
            // epic teardown above dropped it from the board.
            if self.board.find_task(id).is_some() {
                collect(self.teardown_task_for_batch(id));
                surviving_task_ids.push(id);
            }
        }
        // One atomic call for the whole batch — `tasks.allium: BatchDelete`'s
        // "one operation, or nothing at all" — rather than a
        // `Delete`/`EpicCommand::Delete` issued once per item.
        cmds.push(Command::Task(
            crate::tui::commands::TaskCommand::BatchDelete {
                task_ids: surviving_task_ids,
                epic_ids,
                teardowns: cleanups,
            },
        ));
        cmds
    }

    /// The selected tasks `keep` admits, in id order, and how many selected
    /// tasks it turned away.
    pub(in crate::tui) fn selected_tasks_where(
        &self,
        keep: impl Fn(&crate::models::Task) -> bool,
    ) -> (Vec<TaskId>, usize) {
        let mut eligible: Vec<TaskId> = self
            .board
            .tasks
            .iter()
            .filter(|t| self.select.tasks.contains(&t.id) && keep(t))
            .map(|t| t.id)
            .collect();
        eligible.sort_by_key(|id| id.0);
        let skipped = self.select.tasks.len() - eligible.len();
        (eligible, skipped)
    }

    pub(in crate::tui) fn handle_batch_move_tasks(
        &mut self,
        ids: Vec<TaskId>,
        direction: MoveDirection,
    ) -> Vec<Command> {
        if matches!(direction, MoveDirection::Forward) {
            // Review is the only status whose forward step lands on Done —
            // next() saturates, so Done.next() is Done and a literal status
            // check is what keeps already-Done tasks out of the prompt.
            let review_ids: Vec<TaskId> = ids
                .iter()
                .copied()
                .filter(|id| {
                    self.board
                        .find_task(*id)
                        .is_some_and(|t| t.status == TaskStatus::Review)
                })
                .collect();

            if !review_ids.is_empty() {
                // Move non-Review tasks immediately
                let mut cmds = Vec::new();
                for id in &ids {
                    if !review_ids.contains(id) {
                        cmds.extend(self.handle_move_task(*id, direction));
                    }
                }
                // Enter confirmation for Review→Done tasks
                self.prompt_move_to_done(review_ids);
                return cmds;
            }
        }

        let mut cmds = Vec::new();
        for id in ids {
            cmds.extend(self.handle_move_task(id, direction));
        }
        self.select.clear();
        cmds
    }
}

/// The status line of a batch mark: "<verb> N tasks", and how many selected
/// tasks were skipped and why.
pub(in crate::tui) fn batch_outcome(verb: &str, done: usize, skipped: usize, why: &str) -> String {
    let noun = if done == 1 { "task" } else { "tasks" };
    if skipped == 0 {
        format!("{verb} {done} {noun}")
    } else {
        format!("{verb} {done} {noun}, {skipped} skipped ({why})")
    }
}

/// Move the ids `keep` rejects from `from` into `to`.
fn shift<T: Copy + Eq + std::hash::Hash>(
    from: &mut std::collections::HashSet<T>,
    to: &mut std::collections::HashSet<T>,
    keep: impl Fn(&T) -> bool,
) {
    let moved: Vec<T> = from.iter().filter(|id| !keep(id)).copied().collect();
    for id in moved {
        from.remove(&id);
        to.insert(id);
    }
}

impl App {
    /// Under flat_active, move the selected cards the lens hides out of the
    /// selection into the parked sets, and parked cards it shows back in;
    /// under any other lens, every parked card goes back
    /// (`board-layout.allium`, "Board Lens").
    pub(in crate::tui) fn park_hidden_selection(&mut self) {
        use std::collections::HashSet;
        let sel = &mut self.select;
        if !self.filter.lens.only_active() {
            sel.tasks.extend(sel.parked_tasks.drain());
            sel.epics.extend(sel.parked_epics.drain());
            return;
        }
        if !sel.has_selection() && sel.parked_tasks.is_empty() && sel.parked_epics.is_empty() {
            return;
        }
        let sel = &self.select;
        let shown_tasks: HashSet<TaskId> = sel
            .tasks
            .iter()
            .chain(&sel.parked_tasks)
            .copied()
            .filter(|id| {
                self.board
                    .find_task(*id)
                    .is_some_and(|t| self.filter.task_matches(t))
            })
            .collect();
        let view = self.view();
        let shown_epics: HashSet<EpicId> = sel
            .epics
            .iter()
            .chain(&sel.parked_epics)
            .copied()
            .filter(|id| view.epic_matches(*id))
            .collect();
        let sel = &mut self.select;
        shift(&mut sel.tasks, &mut sel.parked_tasks, |id| {
            shown_tasks.contains(id)
        });
        shift(&mut sel.parked_tasks, &mut sel.tasks, |id| {
            !shown_tasks.contains(id)
        });
        shift(&mut sel.epics, &mut sel.parked_epics, |id| {
            shown_epics.contains(id)
        });
        shift(&mut sel.parked_epics, &mut sel.epics, |id| {
            !shown_epics.contains(id)
        });
    }
}
