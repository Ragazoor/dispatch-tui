//! Feed requests: the in-memory twin of `spacetime/module/src/feed_request.rs`.
//!
//! Every decision is the module's own pure function, called directly; what is
//! reimplemented here is only the row storage and the order the module's
//! reducers apply them in.

use super::convert::Mirror;
use anyhow::Result;

use dispatch_spacetime_module as module;

use crate::models::{EpicId, FeedRequestId};

use super::super::writes::ReducerOutcome;
use super::{MemoryReducerCaller, Tables};

fn outcome(result: Result<(), String>) -> Result<ReducerOutcome> {
    Ok(match result {
        Ok(()) => ReducerOutcome::Applied(vec![]),
        Err(why) => ReducerOutcome::Refused(why),
    })
}

/// Mirrors the module's `find_feed_request`.
fn find_feed(tables: &Tables, id: i64) -> Result<module::FeedRequest, String> {
    tables
        .feed_requests
        .get(&id)
        .cloned()
        .ok_or_else(|| format!("feed request {id} does not exist"))
}

impl MemoryReducerCaller {
    /// Stamp `host` on every feed request row of `epic`, as an old row
    /// holds: a fixture's way to give the store a row that names a host, which
    /// no reducer writes now.
    #[cfg(any(test, feature = "test-support"))]
    pub fn stamp_feed_request_host(&self, epic: EpicId, host: &str) {
        let mut tables = self.lock();
        let rows: Vec<_> = tables
            .feed_requests
            .values()
            .filter(|r| r.epic_id == epic.0)
            .cloned()
            .collect();
        for row in rows {
            self.write_feed_request(
                &mut tables,
                module::FeedRequest {
                    host: host.to_string(),
                    ..row
                },
            );
        }
    }

    fn write_feed_request(&self, tables: &mut Tables, mut row: module::FeedRequest) -> i64 {
        let id = Self::assign_id(row.id, &mut tables.next_feed_request_id);
        row.id = id;
        tables.feed_requests.insert(id, row.clone());
        self.rows.upsert_feed_request(&row.mirror());
        id
    }

    /// Mirrors the module's `prune_feed_requests` (`FeedRequestRowsArePruned`).
    fn prune_feed_requests(&self, tables: &mut Tables) {
        let micros = self.clock.now().timestamp_micros();
        let rows: Vec<module::FeedRequest> = tables.feed_requests.values().cloned().collect();
        for id in module::prunable_feed_requests(
            &module::request_retention_cutoff(micros),
            &module::stale_refresh_cutoff(micros),
            &rows,
        ) {
            tables.feed_requests.remove(&id);
            self.rows.remove_feed_request(id);
        }
    }

    pub(super) fn apply_request_feed_refresh(&self, epic: EpicId) -> Result<ReducerOutcome> {
        outcome(self.request_feed_refresh_body(epic.0))
    }

    fn request_feed_refresh_body(&self, epic_id: i64) -> Result<(), String> {
        let mut tables = self.lock();
        let epic = tables.epics.get(&epic_id).cloned();
        let requested_for_epic = tables
            .feed_requests
            .values()
            .any(|r| module::is_requested_refresh_of(r, epic_id));
        let decision = module::decide_feed_refresh(epic.as_ref(), requested_for_epic)?;
        if decision == module::RefreshDecision::Write {
            self.prune_feed_requests(&mut tables);
            let row = module::new_refresh_request(epic_id, &self.sender, &self.now());
            self.write_feed_request(&mut tables, row);
        }
        Ok(())
    }

    pub(super) fn apply_claim_feed_request(&self, id: FeedRequestId) -> Result<ReducerOutcome> {
        outcome((|| {
            let mut tables = self.lock();
            let row = find_feed(&tables, id.0)?;
            module::validate_feed_request_claim(
                &row,
                &module::reclaim_running_cutoff(self.clock.now().timestamp_micros()),
            )?;
            self.write_feed_request(
                &mut tables,
                module::claim_feed_request_row(row, &self.now()),
            );
            Ok(())
        })())
    }

    pub(super) fn apply_report_feed_request_done(
        &self,
        id: FeedRequestId,
    ) -> Result<ReducerOutcome> {
        outcome((|| {
            let mut tables = self.lock();
            let row = find_feed(&tables, id.0)?;
            module::validate_feed_request_report(&row)?;
            self.write_feed_request(&mut tables, module::done_feed_request_row(row, &self.now()));
            Ok(())
        })())
    }

    pub(super) fn apply_report_feed_request_failed(
        &self,
        id: FeedRequestId,
        reason: String,
    ) -> Result<ReducerOutcome> {
        outcome((|| {
            let mut tables = self.lock();
            let row = find_feed(&tables, id.0)?;
            module::validate_feed_request_report(&row)?;
            self.write_feed_request(
                &mut tables,
                module::failed_feed_request_row(row, &reason, &self.now()),
            );
            Ok(())
        })())
    }
}
