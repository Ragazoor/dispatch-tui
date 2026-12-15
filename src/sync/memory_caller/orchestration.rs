//! The orchestrator switch and the ready mark. Mirrors the module's
//! `orchestration.rs`, whose checks it calls.

use super::convert::Mirror;
use anyhow::Result;

use dispatch_spacetime_module as module;

use crate::models::{EpicId, TaskId};

use super::super::writes::ReducerOutcome;
use super::{MemoryReducerCaller, Tables};

impl MemoryReducerCaller {
    pub(super) fn apply_switch_orchestrator_on(
        &self,
        epic: EpicId,
        start_rule: Option<String>,
        max_parallel: Option<i64>,
    ) -> Result<ReducerOutcome> {
        let mut tables = self.lock();
        let row = match module::check_switch_orchestrator_on(
            &*tables,
            epic.0,
            start_rule.as_deref(),
            max_parallel,
        ) {
            Ok(row) => row,
            Err(why) => return Ok(ReducerOutcome::Refused(why)),
        };
        self.write_switch(&mut tables, module::SwitchWrite::Insert(row));
        Ok(ReducerOutcome::Applied(vec![]))
    }

    pub(super) fn apply_change_orchestrator_settings(
        &self,
        epic: EpicId,
        start_rule: Option<String>,
        max_parallel: Option<i64>,
    ) -> Result<ReducerOutcome> {
        let mut tables = self.lock();
        let row = match module::check_change_orchestrator_settings(
            &*tables,
            epic.0,
            start_rule.as_deref(),
            max_parallel,
        ) {
            Ok(row) => row,
            Err(why) => return Ok(ReducerOutcome::Refused(why)),
        };
        self.write_switch(&mut tables, module::SwitchWrite::Update(row));
        Ok(ReducerOutcome::Applied(vec![]))
    }

    pub(super) fn apply_switch_orchestrator_off(&self, epic: EpicId) -> Result<ReducerOutcome> {
        let mut tables = self.lock();
        let row = match module::check_switch_orchestrator_off(&*tables, epic.0) {
            Ok(row) => row,
            Err(why) => return Ok(ReducerOutcome::Refused(why)),
        };
        self.write_switch(&mut tables, module::SwitchWrite::Delete(row));
        Ok(ReducerOutcome::Applied(vec![]))
    }

    /// The module's `write_switch`.
    pub(super) fn write_switch(&self, tables: &mut Tables, write: module::SwitchWrite) {
        match write {
            module::SwitchWrite::Insert(row) => {
                let id = Self::assign_id(row.id, &mut tables.next_host_orchestration_id);
                let row = module::HostOrchestration {
                    id,
                    switched_on_at: self.now(),
                    ..row
                };
                self.write_orchestration(tables, row);
            }
            module::SwitchWrite::Update(row) => self.write_orchestration(tables, row),
            module::SwitchWrite::Delete(row) => self.delete_orchestration(tables, &row),
        }
    }

    pub(super) fn apply_mark_task_ready(
        &self,
        task: TaskId,
        marked_by: String,
        agent_name: String,
    ) -> Result<ReducerOutcome> {
        let mut tables = self.lock();
        let row = match module::check_mark_task_ready(&*tables, task.0, &marked_by, &agent_name) {
            Ok(row) => row,
            Err(why) => return Ok(ReducerOutcome::Refused(why)),
        };
        if let Some(row) = row {
            let actor = {
                use module::StoreReads;
                module::ready_mark_actor(
                    &row.marked_by,
                    &row.agent_name,
                    tables.orchestrator_named(&row.agent_name).is_some(),
                )
            };
            let row = module::ReadyMark {
                marked_at: self.now(),
                ..row
            };
            self.write_ready_mark(&mut tables, row);
            self.record_ready_change(&mut tables, task.0, true, &actor);
        }
        Ok(ReducerOutcome::Applied(vec![]))
    }

    pub(super) fn apply_clear_ready_mark(
        &self,
        task: TaskId,
        actor: String,
    ) -> Result<ReducerOutcome> {
        if let Err(why) = self.check_actor(&actor) {
            return Ok(ReducerOutcome::Refused(why));
        }
        let mut tables = self.lock();
        if let Err(why) = module::check_clear_ready_mark(&*tables, task.0) {
            return Ok(ReducerOutcome::Refused(why));
        }
        if tables.ready_marks.contains_key(&task.0) {
            self.delete_ready_mark(&mut tables, task.0);
            self.record_ready_change(&mut tables, task.0, false, &actor);
        }
        Ok(ReducerOutcome::Applied(vec![]))
    }

    /// Stamp `host` on `epic`'s switch row, as an old row holds: a fixture's
    /// way to give the store a row that names a host, which no reducer writes
    /// now.
    #[cfg(any(test, feature = "test-support"))]
    pub fn stamp_switch_host(&self, epic: EpicId, host: &str) {
        let mut tables = self.lock();
        let rows: Vec<_> = tables
            .epic_orchestrations
            .values()
            .filter(|r| r.epic_id == epic.0)
            .cloned()
            .collect();
        for row in rows {
            self.write_orchestration(
                &mut tables,
                module::HostOrchestration {
                    host: host.to_string(),
                    ..row
                },
            );
        }
    }

    fn write_orchestration(&self, tables: &mut Tables, row: module::HostOrchestration) {
        tables.epic_orchestrations.insert(row.id, row.clone());
        self.rows.upsert_epic_orchestration(&row.mirror());
    }

    fn write_ready_mark(&self, tables: &mut Tables, row: module::ReadyMark) {
        tables.ready_marks.insert(row.task_id, row.clone());
        self.rows.upsert_ready_mark(&row.mirror());
    }

    /// Mirrors the module's `delete_orchestration`.
    pub(super) fn delete_orchestration(
        &self,
        tables: &mut Tables,
        switch: &module::HostOrchestration,
    ) {
        self.resolve_items_of_epic(tables, switch.epic_id);
        let rows = {
            use module::StoreReads;
            tables.orchestrations_of_epic(switch.epic_id)
        };
        for row in rows {
            if tables.epic_orchestrations.remove(&row.id).is_some() {
                self.rows.remove_epic_orchestration(row.id);
            }
        }
        self.delete_orchestrators_of(tables, switch.epic_id);
    }

    /// Mirrors the module's `delete_orchestrations_of_epic`.
    pub(super) fn delete_orchestrations_of_epic(&self, tables: &mut Tables, epic_id: u128) {
        let switch = {
            use module::StoreReads;
            tables.orchestration_of(epic_id)
        };
        if let Some(switch) = switch {
            self.delete_orchestration(tables, &switch);
        }
    }

    pub(super) fn delete_ready_mark(&self, tables: &mut Tables, task_id: u128) {
        if tables.ready_marks.remove(&task_id).is_some() {
            self.rows.remove_ready_mark(TaskId(task_id));
        }
    }

    /// Mirrors the module's `drop_ready_mark_on_leaving_backlog`.
    pub(super) fn drop_ready_mark_on_leaving_backlog(
        &self,
        tables: &mut Tables,
        prior: &module::Task,
        next: &module::Task,
    ) {
        if module::leaves_backlog(&prior.status, &next.status) {
            self.delete_ready_mark(tables, next.id);
        }
    }

    /// Mirrors the module's `switch_off_on_reparent`.
    pub(super) fn switch_off_on_reparent(
        &self,
        tables: &mut Tables,
        epic_id: u128,
        new_parent: u128,
    ) -> Result<(), String> {
        for switch in module::switches_off_on_reparent(&*tables, epic_id, new_parent)? {
            self.delete_orchestration(tables, &switch);
        }
        Ok(())
    }
}
