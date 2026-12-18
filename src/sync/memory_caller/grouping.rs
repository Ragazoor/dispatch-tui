//! Repo grouping, mirroring `spacetime/module/src/grouping.rs`: the routing of
//! a grouped epic's tasks into per-repo `repo-group` sub-epics, and the two
//! reducers that migrate a whole epic.

use anyhow::Result;

use super::bindings;
use super::convert::Mirror;

use dispatch_spacetime_module as module;

use crate::models::EpicId;

use super::super::writes::ReducerOutcome;
use super::{MemoryReducerCaller, Tables};

impl MemoryReducerCaller {
    pub(super) fn auto_groups(epic: &module::Epic) -> bool {
        module::can_auto_group(epic.group_by_repo, &epic.feed_command)
    }

    /// Mirrors `route_to_repo_group`: where a task of `repo_path` assigned to
    /// `epic_id` lives. `0` stays `0`; a grouped non-feed epic answers its
    /// per-repo sub-epic (created when absent); anything else is unchanged.
    pub(super) fn route_to_repo_group(
        &self,
        tables: &mut Tables,
        epic_id: u128,
        repo_path: &str,
    ) -> Result<u128, String> {
        if epic_id == 0 {
            return Ok(0);
        }
        match tables.epics.get(&epic_id) {
            Some(root) if Self::auto_groups(root) => {
                let title = module::repo_name_from_path(repo_path);
                self.find_or_create_repo_group(tables, epic_id, &title, self.sender.clone())
            }
            _ => Ok(epic_id),
        }
    }

    /// Mirrors the module's `find_or_create_repo_group`, shared by manual
    /// routing and feed ingestion as the module shares it.
    pub(super) fn find_or_create_repo_group(
        &self,
        tables: &mut Tables,
        root: u128,
        title: &str,
        created_by: String,
    ) -> Result<u128, String> {
        let existing = tables
            .epics
            .values()
            .find(|e| {
                e.parent_epic_id == root
                    && e.title == title
                    && e.origin == module::REPO_GROUP_ORIGIN
            })
            .map(|e| e.id);
        if let Some(id) = existing {
            return Ok(id);
        }
        let now = self.now();
        self.write_epic(
            tables,
            module::Epic {
                title: title.to_string(),
                parent_epic_id: root,
                origin: module::REPO_GROUP_ORIGIN.to_string(),
                ephemeral: true,
                created_by,
                created_at: now.clone(),
                updated_at: now,
                ..module::blank_epic()
            },
        )
    }

    fn grouping_root_of(tables: &Tables, epic_id: u128) -> Option<u128> {
        let epic = tables.epics.get(&epic_id)?;
        if Self::auto_groups(epic) {
            return Some(epic.id);
        }
        if epic.origin == module::REPO_GROUP_ORIGIN {
            let parent = tables.epics.get(&epic.parent_epic_id)?;
            if Self::auto_groups(parent) {
                return Some(parent.id);
            }
        }
        None
    }

    fn delete_if_empty_repo_group(&self, tables: &mut Tables, epic_id: u128) -> Result<(), String> {
        let Some(epic) = tables.epics.get(&epic_id).cloned() else {
            return Ok(());
        };
        if epic.origin != module::REPO_GROUP_ORIGIN {
            return Ok(());
        }
        let has_tasks = tables.tasks.values().any(|t| t.epic_id == epic_id);
        let has_children = tables.epics.values().any(|e| e.parent_epic_id == epic_id);
        if has_tasks || has_children {
            self.recalculate_epic_chain(tables, epic_id);
            return Ok(());
        }
        let doomed = Self::collect_epic_subtree_ids(tables, epic_id);
        self.rescope_learnings_of_deleted_epics(tables, &doomed, epic.parent_epic_id);
        self.delete_epic_subtree_with_feed_cleanup(tables, epic_id, &doomed)
    }

    /// Mirrors the module's `relink_task`: the write, no recalculation.
    fn relink_task(
        &self,
        tables: &mut Tables,
        task: module::Task,
        target: u128,
    ) -> std::result::Result<(), String> {
        let id = task.id;
        let row = module::Task {
            epic_id: target,
            owner: String::new(),
            updated_at: self.now(),
            ..task
        };
        self.write_task(tables, row, &module::system_actor(module::SYSTEM_ROUTING))?;
        self.clear_unseen_for_task(tables, id);
        Ok(())
    }

    /// Mirrors `reroute_on_repo_change`.
    pub(super) fn reroute_on_repo_change(
        &self,
        tables: &mut Tables,
        task_id: u128,
    ) -> std::result::Result<(), String> {
        let Some(task) = tables.tasks.get(&task_id).cloned() else {
            return Ok(());
        };
        let Some(root) = Self::grouping_root_of(tables, task.epic_id) else {
            return Ok(());
        };
        let current = task.epic_id;
        let target = self.route_to_repo_group(tables, root, &task.repo_path)?;
        if target == current {
            return Ok(());
        }
        self.relink_task(tables, task, target)?;
        if current != root {
            self.delete_if_empty_repo_group(tables, current)?;
        }
        self.recalculate_epic_chain(tables, target);
        Ok(())
    }

    /// Mirrors `regroup_epic`.
    pub(super) fn apply_regroup_epic(&self, root: EpicId) -> Result<ReducerOutcome> {
        let mut tables = self.lock();
        if !tables.epics.contains_key(&root.0) {
            return Ok(ReducerOutcome::Applied(vec![]));
        }
        Ok(match self.regroup_epic_rows(&mut tables, root.0) {
            Ok(()) => ReducerOutcome::Applied(vec![]),
            Err(why) => ReducerOutcome::Refused(why),
        })
    }

    /// The body of `regroup_epic`, shared with `set_epic_group_by_repo`.
    pub(super) fn regroup_epic_rows(&self, tables: &mut Tables, root: u128) -> Result<(), String> {
        let tasks: Vec<module::Task> = tables
            .tasks
            .values()
            .filter(|t| t.epic_id == root)
            .cloned()
            .collect();
        let mut joined = std::collections::BTreeSet::new();
        for task in tasks {
            let target = self.route_to_repo_group(tables, root, &task.repo_path)?;
            if target != root {
                self.relink_task(tables, task, target)?;
                joined.insert(target);
            }
        }
        for sub in joined {
            if let Some(epic) = tables.epics.get(&sub).cloned() {
                self.recalculate_one(tables, &epic);
            }
        }
        self.recalculate_epic_chain(tables, root);
        Ok(())
    }

    /// The flag and the move commit together, also when part of edit_epic.
    pub(super) fn apply_set_epic_group_by_repo(
        &self,
        id: EpicId,
        group_by_repo: bool,
    ) -> Result<ReducerOutcome> {
        Ok(self.whole_or_nothing(&mut self.lock(), |caller, tables| {
            caller.group_by_repo_rows(tables, id, group_by_repo)
        }))
    }

    fn group_by_repo_rows(
        &self,
        tables: &mut Tables,
        id: EpicId,
        group_by_repo: bool,
    ) -> Result<(), String> {
        self.patch_epic_row(
            tables,
            id,
            module::EpicPatch {
                group_by_repo: Some(group_by_repo),
                ..Default::default()
            },
        )?;
        if !tables.require_epic(id.0)?.feed_command.is_empty() {
            return Ok(());
        }
        if group_by_repo {
            self.regroup_epic_rows(tables, id.0)
        } else {
            self.flatten_epic_rows(tables, id.0)
        }
    }

    /// Mirror edit_epic in order. Settings must see the closing run that
    /// enabling ephemeral can start, and any switch removed by a move.
    pub(super) fn apply_edit_epic(
        &self,
        id: EpicId,
        patch: bindings::EpicPatch,
        group_by_repo: Option<bool>,
        switch: Option<bindings::SwitchChange>,
    ) -> Result<ReducerOutcome> {
        let patch = patch.mirror();
        let switch = switch.map(Mirror::mirror);
        Ok(self.whole_or_nothing(&mut self.lock(), |caller, tables| {
            tables.require_epic(id.0)?;
            if !patch.is_empty() {
                caller.patch_epic_row(tables, id, patch.clone())?;
            }
            if let Some(grouped) = group_by_repo {
                caller.group_by_repo_rows(tables, id, grouped)?;
            }
            if let Some(change) = &switch {
                let write = module::check_switch_change(tables, id.0, change)?;
                caller.write_switch(tables, write);
            }
            Ok(())
        }))
    }

    /// Mirrors `flatten_epic`.
    pub(super) fn apply_flatten_epic(&self, root: EpicId) -> Result<ReducerOutcome> {
        let mut tables = self.lock();
        if !tables.epics.contains_key(&root.0) {
            return Ok(ReducerOutcome::Applied(vec![]));
        }
        Ok(match self.flatten_epic_rows(&mut tables, root.0) {
            Ok(()) => ReducerOutcome::Applied(vec![]),
            Err(why) => ReducerOutcome::Refused(why),
        })
    }

    /// The body of `flatten_epic`, shared with `ingest_feed`'s flat path.
    pub(super) fn flatten_epic_rows(&self, tables: &mut Tables, root: u128) -> Result<(), String> {
        let subs: Vec<u128> = tables
            .epics
            .values()
            .filter(|e| e.parent_epic_id == root && e.origin == module::REPO_GROUP_ORIGIN)
            .map(|e| e.id)
            .collect();
        for sub in subs {
            let tasks: Vec<module::Task> = tables
                .tasks
                .values()
                .filter(|t| t.epic_id == sub)
                .cloned()
                .collect();
            for task in tasks {
                self.relink_task(tables, task, root)?;
            }
            self.delete_if_empty_repo_group(tables, sub)?;
        }
        self.recalculate_epic_chain(tables, root);
        Ok(())
    }
}
