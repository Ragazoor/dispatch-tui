//! An orchestrated epic's orchestrator on one machine. Mirrors the module's
//! `orchestrator.rs`, whose checks it calls.

use super::convert::Mirror;
use anyhow::Result;

use dispatch_spacetime_module as module;

use crate::models::EpicId;

use super::super::writes::ReducerOutcome;
use super::{MemoryReducerCaller, Tables};

impl MemoryReducerCaller {
    pub(super) fn apply_ensure_orchestrator(&self, epic: EpicId) -> Result<ReducerOutcome> {
        let mut tables = self.lock();
        let seed = self.clock.now().timestamp_micros() as u64;
        match module::check_ensure_orchestrator(&*tables, epic.0, seed) {
            Ok(Some(row)) => {
                let id = Self::assign_id(0, &mut tables.next_orchestrator_id);
                self.write_orchestrator(&mut tables, module::Orchestrator { id, ..row });
                Ok(ReducerOutcome::Applied(vec![]))
            }
            Ok(None) => Ok(ReducerOutcome::Applied(vec![])),
            Err(why) => Ok(ReducerOutcome::Refused(why)),
        }
    }

    pub(super) fn apply_start_orchestrator_session(
        &self,
        id: i64,
        resumed: bool,
    ) -> Result<ReducerOutcome> {
        let mut tables = self.lock();
        match module::check_start_orchestrator_session(&*tables, id) {
            Ok(row) => {
                let dispatch_session_id =
                    module::conversation_id(row.dispatch_session_id, resumed, || {
                        Ok(uuid::Uuid::now_v7().as_u128())
                    })
                    .map_err(super::super::writes::StoreRefusal)?;
                self.insert_log_entry(
                    &mut tables,
                    module::session_entry(&row, module::start_entry_text(resumed)),
                );
                let row = module::Orchestrator {
                    dispatch_session_id: Some(dispatch_session_id),
                    started_at: self.now(),
                    ..row
                };
                self.write_orchestrator(&mut tables, row);
                Ok(ReducerOutcome::Applied(vec![]))
            }
            Err(why) => Ok(ReducerOutcome::Refused(why)),
        }
    }

    pub(super) fn apply_end_orchestrator_session(
        &self,
        id: i64,
        died: bool,
        closing_request: &str,
    ) -> Result<ReducerOutcome> {
        let mut tables = self.lock();
        match module::check_end_orchestrator_session(&*tables, id, died) {
            Ok(row) => {
                if let Some(switch) = module::consume_close(&*tables, row.epic_id, closing_request)
                {
                    self.write_switch(&mut tables, module::SwitchWrite::Update(switch));
                }
                self.insert_log_entry(
                    &mut tables,
                    module::session_entry(&row, module::end_entry_text(died)),
                );
                self.write_orchestrator(&mut tables, row);
                Ok(ReducerOutcome::Applied(vec![]))
            }
            Err(why) => Ok(ReducerOutcome::Refused(why)),
        }
    }

    pub(super) fn apply_orchestrator_turn_completed(&self, name: String) -> Result<ReducerOutcome> {
        let mut tables = self.lock();
        let row = match module::orchestrator_of_turn(&*tables, &name) {
            Ok(module::TurnHolder::Epic(row)) => row,
            Ok(module::TurnHolder::Board(row)) => {
                return self.complete_board_turn(&mut tables, row)
            }
            Err(why) => return Ok(ReducerOutcome::Refused(why)),
        };
        let row = match module::check_orchestrator_turn(row) {
            Ok(row) => row,
            Err(why) => return Ok(ReducerOutcome::Refused(why)),
        };
        let row = module::Orchestrator {
            last_turn_at: self.now(),
            ..row
        };
        self.write_orchestrator(&mut tables, row);
        Ok(ReducerOutcome::Applied(vec![]))
    }

    pub(super) fn apply_restart_orchestrator(&self, id: i64) -> Result<ReducerOutcome> {
        let mut tables = self.lock();
        match module::check_restart_orchestrator(&*tables, id) {
            Ok(row) => {
                self.write_orchestrator(&mut tables, row);
                Ok(ReducerOutcome::Applied(vec![]))
            }
            Err(why) => Ok(ReducerOutcome::Refused(why)),
        }
    }

    pub(super) fn apply_ask_orchestrator_restart(&self, id: i64) -> Result<ReducerOutcome> {
        let mut tables = self.lock();
        match module::check_ask_orchestrator_restart(&*tables, id) {
            Ok(Some(row)) => {
                self.insert_log_entry(
                    &mut tables,
                    module::session_entry(&row, module::RESTART_ASKED),
                );
                let row = module::Orchestrator {
                    restart_asked_at: self.now(),
                    ..row
                };
                self.write_orchestrator(&mut tables, row);
                Ok(ReducerOutcome::Applied(vec![]))
            }
            Ok(None) => Ok(ReducerOutcome::Applied(vec![])),
            Err(why) => Ok(ReducerOutcome::Refused(why)),
        }
    }

    pub(super) fn write_orchestrator(&self, tables: &mut Tables, row: module::Orchestrator) {
        tables.orchestrators.insert(row.id, row.clone());
        self.rows.upsert_orchestrator(&row.mirror());
    }

    /// Mirrors the module's `delete_orchestrators_of`, called with the
    /// switch's delete.
    pub(super) fn delete_orchestrators_of(&self, tables: &mut Tables, epic_id: u128) {
        let ids: Vec<i64> = tables
            .orchestrators
            .values()
            .filter(|o| o.epic_id == epic_id)
            .map(|o| o.id)
            .collect();
        for id in ids {
            tables.orchestrators.remove(&id);
            self.rows.remove_orchestrator(id);
        }
    }
}
