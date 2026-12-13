//! The board orchestrator of one machine. Mirrors the module's
//! `board_orchestrator.rs`, whose checks it calls.

use super::convert::Mirror;
use anyhow::Result;

use dispatch_spacetime_module as module;

use super::super::writes::ReducerOutcome;
use super::{MemoryReducerCaller, Tables};

impl MemoryReducerCaller {
    pub(super) fn apply_ensure_board_orchestrator(&self, host: String) -> Result<ReducerOutcome> {
        let mut tables = self.lock();
        if let Err(why) = self.acting_for(&tables, &host) {
            return Ok(ReducerOutcome::Refused(why));
        }
        let seed = self.clock.now().timestamp_micros() as u64;
        match module::check_ensure_board_orchestrator(&*tables, &host, seed) {
            Ok(Some(row)) => {
                let id = Self::assign_id(0, &mut tables.next_board_orchestrator_id);
                self.write_board_orchestrator(&mut tables, module::BoardOrchestrator { id, ..row });
                Ok(ReducerOutcome::Applied(vec![]))
            }
            Ok(None) => Ok(ReducerOutcome::Applied(vec![])),
            Err(why) => Ok(ReducerOutcome::Refused(why)),
        }
    }

    pub(super) fn apply_start_board_orchestrator_session(
        &self,
        host: String,
        resumed: bool,
    ) -> Result<ReducerOutcome> {
        let mut tables = self.lock();
        if let Err(why) = self.acting_for(&tables, &host) {
            return Ok(ReducerOutcome::Refused(why));
        }
        match module::check_start_board_orchestrator_session(&*tables, &host) {
            Ok(row) => {
                self.insert_board_log(
                    &mut tables,
                    session_line(&host, module::start_entry_text(resumed)),
                );
                let row = module::BoardOrchestrator {
                    started_at: self.now(),
                    ..row
                };
                self.write_board_orchestrator(&mut tables, row);
                Ok(ReducerOutcome::Applied(vec![]))
            }
            Err(why) => Ok(ReducerOutcome::Refused(why)),
        }
    }

    pub(super) fn apply_end_board_orchestrator_session(
        &self,
        host: String,
        died: bool,
    ) -> Result<ReducerOutcome> {
        let mut tables = self.lock();
        if let Err(why) = self.acting_for(&tables, &host) {
            return Ok(ReducerOutcome::Refused(why));
        }
        match module::check_end_board_orchestrator_session(&*tables, &host, died) {
            Ok(row) => {
                self.insert_board_log(
                    &mut tables,
                    session_line(&host, module::end_entry_text(died)),
                );
                self.write_board_orchestrator(&mut tables, row);
                Ok(ReducerOutcome::Applied(vec![]))
            }
            Err(why) => Ok(ReducerOutcome::Refused(why)),
        }
    }

    pub(super) fn apply_open_board_orchestrator(&self, host: String) -> Result<ReducerOutcome> {
        let mut tables = self.lock();
        if let Err(why) = self.acting_for(&tables, &host) {
            return Ok(ReducerOutcome::Refused(why));
        }
        match module::check_open_board_orchestrator(&*tables, &host) {
            Ok(row) => {
                self.write_board_orchestrator(&mut tables, row);
                Ok(ReducerOutcome::Applied(vec![]))
            }
            Err(why) => Ok(ReducerOutcome::Refused(why)),
        }
    }

    pub(super) fn apply_board_orchestrator_turn_completed(
        &self,
        name: String,
    ) -> Result<ReducerOutcome> {
        let mut tables = self.lock();
        let row = match module::board_orchestrator_of_turn(&*tables, &name) {
            Ok(row) => row,
            Err(why) => return Ok(ReducerOutcome::Refused(why)),
        };
        if let Err(why) = self.acting_for(&tables, &row.host) {
            return Ok(ReducerOutcome::Refused(why));
        }
        let (row, down) = match module::check_board_orchestrator_turn(&*tables, row) {
            Ok(checked) => checked,
            Err(why) => return Ok(ReducerOutcome::Refused(why)),
        };
        let stamp = self.now();
        if let Some(item) = down {
            self.write_waiting_item(
                &mut tables,
                module::WaitingItem {
                    resolved_at: stamp.clone(),
                    ..item
                },
            );
        }
        self.write_board_orchestrator(
            &mut tables,
            module::BoardOrchestrator {
                last_turn_at: stamp,
                ..row
            },
        );
        Ok(ReducerOutcome::Applied(vec![]))
    }

    pub(super) fn apply_raise_board_orchestrator_down_item(
        &self,
        host: String,
    ) -> Result<ReducerOutcome> {
        let mut tables = self.lock();
        if let Err(why) = self.acting_for(&tables, &host) {
            return Ok(ReducerOutcome::Refused(why));
        }
        match module::check_board_orchestrator_down_item(&*tables, &host) {
            Ok(Some((item, entry))) => {
                let stamp = self.now();
                let id = Self::assign_id(0, &mut tables.next_waiting_item_id);
                self.write_waiting_item(
                    &mut tables,
                    module::WaitingItem {
                        id,
                        raised_at: stamp.clone(),
                        notified_at: stamp,
                        ..item
                    },
                );
                self.insert_board_log(
                    &mut tables,
                    module::BoardLogEntry {
                        item_id: id,
                        ..entry
                    },
                );
                Ok(ReducerOutcome::Applied(vec![]))
            }
            Ok(None) => Ok(ReducerOutcome::Applied(vec![])),
            Err(why) => Ok(ReducerOutcome::Refused(why)),
        }
    }

    pub(super) fn apply_raise_board_orchestrator_item(
        &self,
        host: String,
        about: String,
        tried: String,
        options: Vec<crate::models::ItemOption>,
    ) -> Result<ReducerOutcome> {
        let options: Vec<module::WaitingItemOption> = options.into_iter().map(Into::into).collect();
        let mut tables = self.lock();
        if let Err(why) = self.acting_for(&tables, &host) {
            return Ok(ReducerOutcome::Refused(why));
        }
        match module::check_raise_board_item(&*tables, &host, &about, &tried, &options) {
            Ok((item, entry)) => {
                let stamp = self.now();
                let id = Self::assign_id(0, &mut tables.next_waiting_item_id);
                self.write_waiting_item(
                    &mut tables,
                    module::WaitingItem {
                        id,
                        raised_at: stamp.clone(),
                        notified_at: stamp,
                        ..item
                    },
                );
                self.insert_board_log(
                    &mut tables,
                    module::BoardLogEntry {
                        item_id: id,
                        ..entry
                    },
                );
                Ok(ReducerOutcome::Applied(vec![id]))
            }
            Err(why) => Ok(ReducerOutcome::Refused(why)),
        }
    }

    pub(super) fn apply_pass_on_waiting_item(
        &self,
        id: i64,
        host: String,
        reason: String,
    ) -> Result<ReducerOutcome> {
        let mut tables = self.lock();
        if let Err(why) = self.acting_for(&tables, &host) {
            return Ok(ReducerOutcome::Refused(why));
        }
        match module::check_pass_on_waiting_item(&*tables, id, &reason) {
            Ok((item, entry, notifies)) => {
                if notifies {
                    let notified_at = self.now();
                    self.write_waiting_item(
                        &mut tables,
                        module::WaitingItem {
                            notified_at,
                            ..item
                        },
                    );
                }
                self.insert_board_log(&mut tables, entry);
                Ok(ReducerOutcome::Applied(vec![]))
            }
            Err(why) => Ok(ReducerOutcome::Refused(why)),
        }
    }

    pub(super) fn apply_board_orchestrator_resolve_item(
        &self,
        id: i64,
        host: String,
    ) -> Result<ReducerOutcome> {
        let mut tables = self.lock();
        if let Err(why) = self.acting_for(&tables, &host) {
            return Ok(ReducerOutcome::Refused(why));
        }
        match module::check_board_resolve_item(&*tables, id) {
            Ok(item) => {
                let resolved_at = self.now();
                self.write_waiting_item(
                    &mut tables,
                    module::WaitingItem {
                        resolved_at,
                        ..item
                    },
                );
                Ok(ReducerOutcome::Applied(vec![]))
            }
            Err(why) => Ok(ReducerOutcome::Refused(why)),
        }
    }

    pub(super) fn apply_triage_wait_ran_out(
        &self,
        id: i64,
        host: String,
    ) -> Result<ReducerOutcome> {
        let mut tables = self.lock();
        if let Err(why) = self.acting_for(&tables, &host) {
            return Ok(ReducerOutcome::Refused(why));
        }
        match module::check_triage_wait_ran_out(&*tables, id) {
            Ok(Some(item)) => {
                let notified_at = self.now();
                self.write_waiting_item(
                    &mut tables,
                    module::WaitingItem {
                        notified_at,
                        ..item
                    },
                );
                Ok(ReducerOutcome::Applied(vec![]))
            }
            Ok(None) => Ok(ReducerOutcome::Applied(vec![])),
            Err(why) => Ok(ReducerOutcome::Refused(why)),
        }
    }

    fn write_board_orchestrator(&self, tables: &mut Tables, row: module::BoardOrchestrator) {
        tables.board_orchestrators.insert(row.id, row.clone());
        self.rows.upsert_board_orchestrator(&row.mirror());
    }

    /// Mirrors the module's `insert_board_log`.
    pub(super) fn insert_board_log(&self, tables: &mut Tables, entry: module::BoardLogEntry) {
        let id = Self::assign_id(0, &mut tables.next_board_log_entry_id);
        let row = module::BoardLogEntry {
            id,
            at: self.now(),
            ..entry
        };
        tables.board_log.insert(id, row.clone());
        self.rows.upsert_board_log_entry(&row.mirror());
    }
}

fn session_line(host: &str, text: &str) -> module::BoardLogEntry {
    module::board_log_entry(host, module::BOARD_LOG_SESSION, 0, 0, text)
}
