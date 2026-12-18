//! The board orchestrator of one machine. Mirrors the module's
//! `board_orchestrator.rs`, whose checks it calls.

use super::convert::Mirror;
use anyhow::Result;

use dispatch_spacetime_module as module;

use super::super::writes::ReducerOutcome;
use super::{MemoryReducerCaller, Tables};

impl MemoryReducerCaller {
    pub(super) fn apply_ensure_board_orchestrator(&self) -> Result<ReducerOutcome> {
        let mut tables = self.lock();
        let seed = self.clock.now().timestamp_micros() as u64;
        match module::check_ensure_board_orchestrator(&*tables, seed) {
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
        resumed: bool,
    ) -> Result<ReducerOutcome> {
        let mut tables = self.lock();
        match module::check_start_board_orchestrator_session(&*tables) {
            Ok(row) => {
                let dispatch_session_id =
                    module::conversation_id(row.dispatch_session_id, resumed, || {
                        Ok(uuid::Uuid::now_v7().as_u128())
                    })
                    .map_err(super::super::writes::StoreRefusal)?;
                self.insert_board_log(&mut tables, session_line(module::start_entry_text(resumed)));
                let row = module::BoardOrchestrator {
                    dispatch_session_id: Some(dispatch_session_id),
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
        died: bool,
    ) -> Result<ReducerOutcome> {
        let mut tables = self.lock();
        match module::check_end_board_orchestrator_session(&*tables, died) {
            Ok(row) => {
                self.insert_board_log(&mut tables, session_line(module::end_entry_text(died)));
                self.write_board_orchestrator(&mut tables, row);
                Ok(ReducerOutcome::Applied(vec![]))
            }
            Err(why) => Ok(ReducerOutcome::Refused(why)),
        }
    }

    pub(super) fn apply_ask_board_orchestrator_restart(&self) -> Result<ReducerOutcome> {
        let mut tables = self.lock();
        match module::check_ask_board_orchestrator_restart(&*tables) {
            Ok(Some(row)) => {
                self.insert_board_log(&mut tables, session_line(module::RESTART_ASKED));
                self.write_board_orchestrator(
                    &mut tables,
                    module::BoardOrchestrator {
                        restart_asked_at: self.now(),
                        ..row
                    },
                );
                Ok(ReducerOutcome::Applied(vec![]))
            }
            Ok(None) => Ok(ReducerOutcome::Applied(vec![])),
            Err(why) => Ok(ReducerOutcome::Refused(why)),
        }
    }

    pub(super) fn apply_open_board_orchestrator(&self) -> Result<ReducerOutcome> {
        let mut tables = self.lock();
        match module::check_open_board_orchestrator(&*tables) {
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
        self.complete_board_turn(&mut tables, row)
    }

    pub(super) fn complete_board_turn(
        &self,
        tables: &mut Tables,
        row: module::BoardOrchestrator,
    ) -> Result<ReducerOutcome> {
        let (row, down) = match module::check_board_orchestrator_turn(tables, row) {
            Ok(checked) => checked,
            Err(why) => return Ok(ReducerOutcome::Refused(why)),
        };
        let stamp = self.now();
        if let Some(item) = down {
            self.write_waiting_item(
                tables,
                module::WaitingItem {
                    resolved_at: stamp.clone(),
                    ..item
                },
            );
        }
        self.write_board_orchestrator(
            tables,
            module::BoardOrchestrator {
                last_turn_at: stamp,
                ..row
            },
        );
        Ok(ReducerOutcome::Applied(vec![]))
    }

    pub(super) fn apply_raise_board_orchestrator_down_item(&self) -> Result<ReducerOutcome> {
        let mut tables = self.lock();
        match module::check_board_orchestrator_down_item(&*tables) {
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
        about: String,
        tried: String,
        options: Vec<crate::models::ItemOption>,
    ) -> Result<ReducerOutcome> {
        let options: Vec<module::WaitingItemOption> = options.into_iter().map(Into::into).collect();
        let mut tables = self.lock();
        match module::check_raise_board_item(&*tables, &about, &tried, &options) {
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
        reason: String,
    ) -> Result<ReducerOutcome> {
        let mut tables = self.lock();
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

    pub(super) fn apply_board_orchestrator_resolve_item(&self, id: i64) -> Result<ReducerOutcome> {
        let mut tables = self.lock();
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

    pub(super) fn apply_triage_wait_ran_out(&self, id: i64) -> Result<ReducerOutcome> {
        let mut tables = self.lock();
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

fn session_line(text: &str) -> module::BoardLogEntry {
    module::board_log_entry(module::BOARD_LOG_SESSION, 0, 0, text)
}
