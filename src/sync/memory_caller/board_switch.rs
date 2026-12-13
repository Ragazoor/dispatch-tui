//! Mirrors `spacetime/module/src/board_switch.rs`: the board orchestrator's
//! switch, its restart once more and its resolve of the keeps-dying item.

use anyhow::Result;

use super::super::writes::ReducerOutcome;
use super::{MemoryReducerCaller, Tables};
use dispatch_spacetime_module as module;

impl MemoryReducerCaller {
    pub(super) fn apply_board_switch_orchestrator_on(
        &self,
        epic_id: i64,
        host: String,
        reason: String,
        limit_full: bool,
    ) -> Result<ReducerOutcome> {
        let mut tables = self.lock();
        if let Err(why) = self.acting_for(&tables, &host) {
            return Ok(ReducerOutcome::Refused(why));
        }
        match module::check_board_switch_on(&*tables, epic_id, &host, &reason, limit_full) {
            Ok(write) => {
                self.write_board_switch(&mut tables, write);
                Ok(ReducerOutcome::Applied(vec![]))
            }
            Err(why) => Ok(ReducerOutcome::Refused(why)),
        }
    }

    pub(super) fn apply_board_switch_orchestrator_off(
        &self,
        epic_id: i64,
        host: String,
        restructure: bool,
        reason: String,
    ) -> Result<ReducerOutcome> {
        let mut tables = self.lock();
        if let Err(why) = self.acting_for(&tables, &host) {
            return Ok(ReducerOutcome::Refused(why));
        }
        match module::check_board_switch_off(&*tables, epic_id, &host, restructure, &reason) {
            Ok(write) => {
                self.write_board_switch(&mut tables, write);
                Ok(ReducerOutcome::Applied(vec![]))
            }
            Err(why) => Ok(ReducerOutcome::Refused(why)),
        }
    }

    pub(super) fn apply_board_restart_orchestrator(
        &self,
        id: i64,
        host: String,
    ) -> Result<ReducerOutcome> {
        let mut tables = self.lock();
        if let Err(why) = self.acting_for(&tables, &host) {
            return Ok(ReducerOutcome::Refused(why));
        }
        match module::check_board_restart_orchestrator(&*tables, id, &host) {
            Ok((row, entry)) => {
                self.write_orchestrator(&mut tables, row);
                self.insert_board_log(&mut tables, entry);
                Ok(ReducerOutcome::Applied(vec![]))
            }
            Err(why) => Ok(ReducerOutcome::Refused(why)),
        }
    }

    pub(super) fn apply_board_resolve_down_item(
        &self,
        id: i64,
        host: String,
    ) -> Result<ReducerOutcome> {
        let mut tables = self.lock();
        if let Err(why) = self.acting_for(&tables, &host) {
            return Ok(ReducerOutcome::Refused(why));
        }
        match module::check_board_resolve_down_item(&*tables, id, &host) {
            Ok((item, row)) => {
                let resolved_at = self.now();
                self.write_waiting_item(
                    &mut tables,
                    module::WaitingItem {
                        resolved_at,
                        ..item
                    },
                );
                self.write_orchestrator(&mut tables, row);
                Ok(ReducerOutcome::Applied(vec![]))
            }
            Err(why) => Ok(ReducerOutcome::Refused(why)),
        }
    }

    fn write_board_switch(&self, tables: &mut Tables, write: module::BoardSwitchWrite) {
        match write {
            module::BoardSwitchWrite::On(row, entry) => {
                self.write_switch(tables, module::SwitchWrite::Insert(row));
                self.insert_board_log(tables, entry);
            }
            module::BoardSwitchWrite::Off(row, entry) => {
                self.write_switch(tables, module::SwitchWrite::Delete(row));
                self.insert_board_log(tables, entry);
            }
            module::BoardSwitchWrite::Raise(item, entry) => {
                let stamp = self.now();
                let id = Self::assign_id(0, &mut tables.next_waiting_item_id);
                self.write_waiting_item(
                    tables,
                    module::WaitingItem {
                        id,
                        raised_at: stamp.clone(),
                        notified_at: stamp,
                        ..item
                    },
                );
                self.insert_board_log(
                    tables,
                    module::BoardLogEntry {
                        item_id: id,
                        ..entry
                    },
                );
            }
            module::BoardSwitchWrite::AlreadyWaiting => {}
        }
    }
}
