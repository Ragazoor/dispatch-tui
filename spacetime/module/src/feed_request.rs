//! Feed requests: work one host asks another host to do for a feed epic.
//!
//! Spec: `docs/specs/store-split.allium`: `FeedRequest`,
//! `HostClaimsFeedRequest`, `HostReportsFeedRequestDone` and
//! `HostReportsFeedRequestFailed`.
//!
//! No reducer writes a row any more: a `refresh` row asked a feed epic's poll
//! owner for one cycle until rules version 107 removed poll claims, and a
//! `teardown` row asked for a removed feed task's worktree until 101. The board
//! still claims and serves an open teardown row an older module left. Every
//! decision is a pure function over rows; the reducers only read the rows, call
//! those and write what they return.

use super::*;

// -- Table --------------------------------------------------------------------

/// One request for a host to do feed work (`store-split.allium: FeedRequest`),
/// open while `requested` or `running`, kept as history once `done` or `failed`.
///
/// Every optional column is `""` for absent and a row reference is `0`, never an
/// `Option` (see "Absence is a sentinel, not a null" in `lib.rs`). Every
/// timestamp is the module clock, in the store's spelling.
#[spacetimedb::table(accessor = feed_requests)]
#[derive(Clone, Debug)]
pub struct FeedRequest {
    #[primary_key]
    #[auto_inc]
    pub id: i64,
    /// `refresh` or `teardown`, on a row an older module wrote (header).
    pub kind: String,
    /// Kept column: old rows hold a host id, new rows `""`. Written, never
    /// compared. Indexed: the views read every row through this index.
    #[index(btree)]
    pub host: String,
    /// On a refresh row: the feed epic to run. `0` on a teardown row.
    pub epic_id: u128,
    /// On a teardown row: the id of the removed task, for logs; the row is gone.
    /// `0` on a refresh row.
    pub task_id: u128,
    /// Teardown snapshots, taken from the task row before it was deleted.
    /// Written on no new row (`kind`).
    pub repo_path: String,
    pub worktree: String,
    pub tmux_window: String,
    /// The identity whose call wrote the request, stamped by the module from
    /// `ctx.sender()`, never sent by the client. Nothing compares it (D11).
    pub requested_by: String,
    /// `requested`, `running`, `done` or `failed`.
    pub state: String,
    pub requested_at: String,
    pub claimed_at: String,
    pub finished_at: String,
    pub reason: String,
}

// -- Vocabulary ---------------------------------------------------------------

pub const FEED_REQUEST_REFRESH: &str = "refresh";
pub const FEED_REQUEST_TEARDOWN: &str = "teardown";

pub const FEED_REQUESTED: &str = "requested";
pub const FEED_RUNNING: &str = "running";
pub const FEED_DONE: &str = "done";
pub const FEED_FAILED: &str = "failed";

/// How long a `running` feed request must have been running before the same
/// host may claim it again. A board that died mid-serve left the row running;
/// a second board on the same host id must not serve it while the first still
/// does. A feed command is capped at two minutes and a teardown takes seconds,
/// so ten minutes is past any live serve.
pub const RECLAIM_RUNNING_FEED_REQUEST_SECS: i64 = 10 * 60;

// -- Pure rules ---------------------------------------------------------------

/// `FeedRequest.is_open`.
pub fn feed_request_is_open(state: &str) -> bool {
    state == FEED_REQUESTED || state == FEED_RUNNING
}

/// The one blank feed request row: every optional column absent.
pub fn blank_feed_request() -> FeedRequest {
    FeedRequest {
        id: 0,
        kind: String::new(),
        host: String::new(),
        epic_id: 0,
        task_id: 0,
        repo_path: String::new(),
        worktree: String::new(),
        tmux_window: String::new(),
        requested_by: String::new(),
        state: String::new(),
        requested_at: String::new(),
        claimed_at: String::new(),
        finished_at: String::new(),
        reason: String::new(),
    }
}

/// `HostClaimsFeedRequest`'s `requires`: a row that is `requested`, or
/// `running` and claimed before `reclaim_cutoff`: left by a board that died
/// mid-serve (the work is idempotent, so it is served again). A `running` row
/// claimed since the cutoff is most likely still being served, and is refused.
pub fn validate_feed_request_claim(row: &FeedRequest, reclaim_cutoff: &str) -> Result<(), String> {
    let id = row.id;
    if !feed_request_is_open(&row.state) {
        return Err(format!(
            "feed request {id} is {}, so it cannot be claimed",
            row.state
        ));
    }
    if row.state == FEED_RUNNING && row.claimed_at.as_str() >= reclaim_cutoff {
        return Err(format!(
            "feed request {id} is running since {}, so it cannot be claimed again yet",
            row.claimed_at
        ));
    }
    Ok(())
}

/// The cutoff before which a `running` feed request may be claimed again.
pub fn reclaim_running_cutoff(now_micros: i64) -> String {
    format_timestamp_micros(now_micros - RECLAIM_RUNNING_FEED_REQUEST_SECS * MICROS_PER_SEC)
}

/// `HostClaimsFeedRequest`'s writes.
pub fn claim_feed_request_row(row: FeedRequest, now: &str) -> FeedRequest {
    FeedRequest {
        state: FEED_RUNNING.into(),
        claimed_at: now.into(),
        ..row
    }
}

/// The `requires` both host reports share: a row that is running.
pub fn validate_feed_request_report(row: &FeedRequest) -> Result<(), String> {
    let id = row.id;
    if row.state != FEED_RUNNING {
        return Err(format!(
            "feed request {id} is {} rather than running, so the report is refused",
            row.state
        ));
    }
    Ok(())
}

/// `HostReportsFeedRequestDone`'s writes.
pub fn done_feed_request_row(row: FeedRequest, now: &str) -> FeedRequest {
    FeedRequest {
        state: FEED_DONE.into(),
        finished_at: now.into(),
        ..row
    }
}

/// `HostReportsFeedRequestFailed`'s writes.
pub fn failed_feed_request_row(row: FeedRequest, reason: &str, now: &str) -> FeedRequest {
    FeedRequest {
        state: FEED_FAILED.into(),
        finished_at: now.into(),
        reason: reason.into(),
        ..row
    }
}

// -- Reducers -----------------------------------------------------------------

fn find_feed_request(ctx: &ReducerContext, id: i64) -> Result<FeedRequest, String> {
    ctx.db
        .feed_requests()
        .id()
        .find(id)
        .ok_or_else(|| format!("feed request {id} does not exist"))
}

/// `HostClaimsFeedRequest`.
#[spacetimedb::reducer]
pub fn claim_feed_request(ctx: &ReducerContext, request_id: i64) -> Result<(), String> {
    let row = find_feed_request(ctx, request_id)?;
    validate_feed_request_claim(
        &row,
        &reclaim_running_cutoff(ctx.timestamp.to_micros_since_unix_epoch()),
    )?;
    ctx.db
        .feed_requests()
        .id()
        .update(claim_feed_request_row(row, &now(ctx)));
    Ok(())
}

/// `HostReportsFeedRequestDone`.
#[spacetimedb::reducer]
pub fn report_feed_request_done(ctx: &ReducerContext, request_id: i64) -> Result<(), String> {
    let row = find_feed_request(ctx, request_id)?;
    validate_feed_request_report(&row)?;
    ctx.db
        .feed_requests()
        .id()
        .update(done_feed_request_row(row, &now(ctx)));
    Ok(())
}

/// `HostReportsFeedRequestFailed`.
#[spacetimedb::reducer]
pub fn report_feed_request_failed(
    ctx: &ReducerContext,
    request_id: i64,
    reason: String,
) -> Result<(), String> {
    let row = find_feed_request(ctx, request_id)?;
    validate_feed_request_report(&row)?;
    ctx.db
        .feed_requests()
        .id()
        .update(failed_feed_request_row(row, &reason, &now(ctx)));
    Ok(())
}
