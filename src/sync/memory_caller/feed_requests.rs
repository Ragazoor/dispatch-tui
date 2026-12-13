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
    /// Put an open feed request row of `kind` for `epic` in the store, as an
    /// older module left one: a fixture's way to give the store a row no
    /// reducer writes now. Returns its id.
    #[cfg(any(test, feature = "test-support"))]
    pub fn seed_feed_request(&self, epic: EpicId, kind: &str, worktree: &str) -> FeedRequestId {
        let mut tables = self.lock();
        let row = module::FeedRequest {
            kind: kind.to_string(),
            epic_id: epic.0,
            repo_path: "/repo".into(),
            worktree: worktree.to_string(),
            requested_by: self.sender.clone(),
            state: module::FEED_REQUESTED.into(),
            requested_at: self.now(),
            ..module::blank_feed_request()
        };
        FeedRequestId(self.write_feed_request(&mut tables, row))
    }

    fn write_feed_request(&self, tables: &mut Tables, mut row: module::FeedRequest) -> i64 {
        let id = Self::assign_id(row.id, &mut tables.next_feed_request_id);
        row.id = id;
        tables.feed_requests.insert(id, row.clone());
        self.rows.upsert_feed_request(&row.mirror());
        id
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
