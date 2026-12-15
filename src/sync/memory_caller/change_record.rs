//! Mirrors the module's `change_record.rs`: every task write records its
//! changes with the actor that made them (`tasks.allium:
//! TaskWriteRecordsItsChange`, `TaskChangesGoWithTheTask`) and keeps only
//! the newest (`core.allium: TaskChangesKeepTheNewest`).

use super::convert::Mirror;
use dispatch_spacetime_module as module;

use super::{MemoryReducerCaller, Tables};

impl MemoryReducerCaller {
    pub(super) fn record_task_changes(
        &self,
        tables: &mut Tables,
        prior: Option<&module::Task>,
        next: &module::Task,
        actor: &str,
    ) {
        for row in module::task_change_rows(prior, next, actor, &self.now()) {
            self.insert_task_change(tables, row);
        }
        self.trim_task_changes(tables, next.id);
    }

    pub(super) fn record_ready_change(
        &self,
        tables: &mut Tables,
        task_id: u128,
        set: bool,
        actor: &str,
    ) {
        let row = module::ready_change_row(task_id, set, actor, &self.now());
        self.insert_task_change(tables, row);
        self.trim_task_changes(tables, task_id);
    }

    fn trim_task_changes(&self, tables: &mut Tables, task_id: u128) {
        let doomed = module::task_changes_past_the_cap(
            tables
                .task_changes
                .values()
                .filter(|c| c.task_id == task_id),
        );
        for id in doomed {
            tables.task_changes.remove(&id);
            self.rows.remove_task_change(id);
        }
    }

    fn insert_task_change(&self, tables: &mut Tables, mut row: module::TaskChange) {
        row.id = Self::assign_id(0, &mut tables.next_task_change_id);
        tables.task_changes.insert(row.id, row.clone());
        self.rows.upsert_task_change(&row.mirror());
    }

    pub(super) fn delete_task_changes(&self, tables: &mut Tables, task_id: u128) {
        let ids: Vec<i64> = tables
            .task_changes
            .values()
            .filter(|c| c.task_id == task_id)
            .map(|c| c.id)
            .collect();
        for id in ids {
            tables.task_changes.remove(&id);
            self.rows.remove_task_change(id);
        }
    }

    /// The module's `hook_actor` for `task_id`.
    pub(super) fn hook_actor(&self, tables: &mut Tables, task_id: u128) -> String {
        module::hook_actor(module::current_agent(&self.agent_store(tables), task_id).as_ref())
    }
}
