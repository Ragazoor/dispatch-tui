//! Feed requests: work one host asks another host to do for a feed epic.
//!
//! Spec: `docs/specs/store-split.allium`: `FeedRequest`, `RequestFeedRefresh`,
//! `HostClaimsFeedRequest`, `HostReportsFeedRequestDone`,
//! `HostReportsFeedRequestFailed`, `StaleDeleteRequestsTeardownOnTheHoldingHost`
//! and `FeedRequestRowsArePruned`; `docs/specs/feeds.allium`: `SerialisedFeedCycle`
//! (scope across hosts).
//!
//! Two kinds share one table. A `refresh` row asks the epic's poll owner to run
//! one feed cycle (a manual "r" pressed on another host). A `teardown` row asks
//! the host that dispatched a feed task to release its worktree and window after
//! the stale delete removed the task's row.
//!
//! Neither kind has a deadline or a backstop timer: a teardown must outlive its
//! host being offline. Every decision is a pure function over rows; the reducers
//! only read the rows, call those and write what they return.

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
    /// `refresh`, or `teardown` on a row an older module wrote: no reducer
    /// writes a teardown row since rules version 101, and a board still
    /// serves an open one.
    pub kind: String,
    /// The machine the row was written for. Written, never compared on the
    /// read path. Indexed: the views read every row through this index.
    #[index(btree)]
    pub host: String,
    /// On a refresh row: the feed epic to run. `0` on a teardown row.
    pub epic_id: i64,
    /// On a teardown row: the id of the removed task, for logs; the row is gone.
    /// `0` on a refresh row.
    pub task_id: i64,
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

/// How long a `requested` refresh row waits before it is stale: a refresh the
/// owner never served in this long is no longer what its requester wants.
pub const STALE_REFRESH_REQUEST_SECS: i64 = 60 * 60;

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

/// `RequestFeedRefresh`'s row.
pub fn new_refresh_request(
    epic_id: i64,
    owner_host: &str,
    requested_by: &str,
    now: &str,
) -> FeedRequest {
    FeedRequest {
        kind: FEED_REQUEST_REFRESH.into(),
        host: owner_host.into(),
        epic_id,
        requested_by: requested_by.into(),
        state: FEED_REQUESTED.into(),
        requested_at: now.into(),
        ..blank_feed_request()
    }
}

/// What `RequestFeedRefresh` does once its `requires` hold.
#[derive(Debug, PartialEq, Eq)]
pub enum RefreshDecision {
    /// Write a new request for the owner.
    Write,
    /// A request for the epic still waits to be claimed: the owner will read
    /// the feed after this ask, so nothing to write.
    Coalesced,
}

/// `RequestFeedRefresh`'s `requires`, in the order a caller is best told about
/// them. `requested_for_epic` is whether a refresh row for the epic is still
/// `requested`: only that one coalesces an ask. A `running` row's board has
/// already read the feed, so an ask that arrives after the claim needs a cycle
/// of its own.
pub fn decide_feed_refresh(
    epic: Option<&Epic>,
    requested_for_epic: bool,
) -> Result<RefreshDecision, String> {
    let Some(epic) = epic else {
        return Err("epic does not exist".to_string());
    };
    if epic.feed_command.is_empty() {
        return Err(format!("epic {} has no feed command", epic.id));
    }
    Ok(if requested_for_epic {
        RefreshDecision::Coalesced
    } else {
        RefreshDecision::Write
    })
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

/// `FeedRequestRowsArePruned`: a terminal row finished before
/// `cutoff`, and a `requested` refresh row requested before `stale_cutoff`. An
/// open teardown row is never selected: an offline host must still find it.
pub fn prunable_feed_requests(cutoff: &str, stale_cutoff: &str, rows: &[FeedRequest]) -> Vec<i64> {
    rows.iter()
        .filter(|r| {
            if feed_request_is_open(&r.state) {
                r.kind == FEED_REQUEST_REFRESH
                    && r.state == FEED_REQUESTED
                    && r.requested_at.as_str() < stale_cutoff
            } else {
                let at = if r.finished_at.is_empty() {
                    r.requested_at.as_str()
                } else {
                    r.finished_at.as_str()
                };
                at < cutoff
            }
        })
        .map(|r| r.id)
        .collect()
}

/// The cutoff before which a `requested` refresh row is stale.
pub fn stale_refresh_cutoff(now_micros: i64) -> String {
    format_timestamp_micros(now_micros - STALE_REFRESH_REQUEST_SECS * MICROS_PER_SEC)
}

// -- Reducers -----------------------------------------------------------------

fn find_feed_request(ctx: &ReducerContext, id: i64) -> Result<FeedRequest, String> {
    ctx.db
        .feed_requests()
        .id()
        .find(id)
        .ok_or_else(|| format!("feed request {id} does not exist"))
}

/// Delete the rows [`prunable_feed_requests`] selects. Called before a request
/// is written.
pub(crate) fn prune_feed_requests(ctx: &ReducerContext) {
    let micros = ctx.timestamp.to_micros_since_unix_epoch();
    let rows: Vec<FeedRequest> = ctx.db.feed_requests().iter().collect();
    for id in prunable_feed_requests(
        &request_retention_cutoff(micros),
        &stale_refresh_cutoff(micros),
        &rows,
    ) {
        ctx.db.feed_requests().id().delete(id);
    }
}

/// A refresh of `epic_id` still waiting for its board
/// (`OneRequestedRefreshRequestPerEpic`).
pub fn is_requested_refresh_of(row: &FeedRequest, epic_id: i64) -> bool {
    row.kind == FEED_REQUEST_REFRESH && row.epic_id == epic_id && row.state == FEED_REQUESTED
}

/// `RequestFeedRefresh`: ask for one feed cycle of the epic. The row is for the
/// epic's poll owner when it has one, else for the asking host.
#[spacetimedb::reducer]
pub fn request_feed_refresh(
    ctx: &ReducerContext,
    epic_id: i64,
    host: String,
) -> Result<(), String> {
    require_named_host(&host)?;
    let epic = ctx.db.epics().id().find(epic_id);
    let owner_row = ctx
        .db
        .poll_owners()
        .scope_id()
        .filter(&epic_id)
        .find(|p| p.scope == POLL_SCOPE_EPIC);
    let requested_for_epic = ctx
        .db
        .feed_requests()
        .iter()
        .any(|r| is_requested_refresh_of(&r, epic_id));
    let decision = decide_feed_refresh(epic.as_ref(), requested_for_epic)?;
    if decision == RefreshDecision::Write {
        prune_feed_requests(ctx);
        let for_host = owner_row.map_or(host, |p| p.host);
        ctx.db.feed_requests().insert(new_refresh_request(
            epic_id,
            &for_host,
            &caller_identity(ctx),
            &now(ctx),
        ));
    }
    Ok(())
}

/// `HostClaimsFeedRequest`.
#[spacetimedb::reducer]
pub fn claim_feed_request(
    ctx: &ReducerContext,
    request_id: i64,
    host: String,
) -> Result<(), String> {
    require_named_host(&host)?;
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
pub fn report_feed_request_done(
    ctx: &ReducerContext,
    request_id: i64,
    reporter: String,
) -> Result<(), String> {
    require_named_host(&reporter)?;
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
    reporter: String,
    reason: String,
) -> Result<(), String> {
    require_named_host(&reporter)?;
    let row = find_feed_request(ctx, request_id)?;
    validate_feed_request_report(&row)?;
    ctx.db
        .feed_requests()
        .id()
        .update(failed_feed_request_row(row, &reason, &now(ctx)));
    Ok(())
}
