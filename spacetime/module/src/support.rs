//! Shared helpers: timestamps, the status vocabulary and epic status derivation.

use super::*;

// Timestamps

/// SQLite's timestamp spelling, which both stores write.
pub(crate) const SQLITE_TIMESTAMP: &str = "%Y-%m-%d %H:%M:%S%.3f";

/// Format an instant the way the SQLite side does.
///
/// Takes micros rather than a [`Timestamp`] so it is testable without a store;
/// [`now`] is the one-line adapter the reducers use.
///
/// An instant outside chrono's representable range formats as the empty string
/// — the module's spelling of absent. It cannot happen with a real store clock,
/// and the alternative is a panic inside a reducer, which aborts the whole
/// transaction over a timestamp.
pub(crate) fn format_timestamp_micros(micros: i64) -> String {
    match chrono::DateTime::from_timestamp_micros(micros) {
        Some(dt) => dt.format(SQLITE_TIMESTAMP).to_string(),
        None => String::new(),
    }
}

/// The store's clock, in the store's timestamp format.
///
/// `ctx.timestamp` rather than any host clock: it is the same instant for every
/// row a reducer writes, which is what makes a multi-row mutation carry one
/// consistent `updated_at` instead of several that happen to be close.
pub(crate) fn now(ctx: &ReducerContext) -> String {
    format_timestamp_micros(ctx.timestamp.to_micros_since_unix_epoch())
}

/// The calling client's identity, in the spelling `Host.owner`,
/// `DispatchRequest.requested_by` and a creation's `created_by` hold — the one
/// a board's own-creations subscription (`WHERE created_by = {identity}`)
/// matches.
pub(crate) fn caller_identity(ctx: &ReducerContext) -> String {
    ctx.sender().to_hex().to_string()
}

// Epic status derivation

/// The statuses an epic or a task can hold, in the store's spelling.
///
/// Listed rather than parsed loosely, so an unrecognised one is a REFUSAL
/// rather than a value that falls through to a plausible branch. See
/// `derive_epic_status`'s unknown-status arm for why that matters here in
/// particular. There is no `archived` status: a finished epic either stays in
/// `done` or is deleted.
pub(crate) const DONE: &str = "done";

pub(crate) const BACKLOG: &str = "backlog";

pub(crate) const KNOWN_STATUSES: [&str; 4] = [BACKLOG, RUNNING, REVIEW, DONE];

/// Refuse a task or epic row whose status is not one of [`KNOWN_STATUSES`].
///
/// `spacetime-seed.allium: StoreRefusesUnknownStatus`. Called on the RESULTING
/// row of every write, so a patch that moves a legacy row to a known status
/// succeeds and one that leaves it unknown is refused. Deleting is not a write
/// and is not checked. `kind` is "task" or "epic".
pub fn validate_status(kind: &str, id: u128, status: &str) -> Result<(), String> {
    if KNOWN_STATUSES.contains(&status) {
        Ok(())
    } else {
        Err(format!(
            "{kind} {}: unknown status {status:?}; expected one of {KNOWN_STATUSES:?}",
            spacetimedb::Uuid::from_u128(id)
        ))
    }
}

/// Only ephemeral epics can finish automatically. An empty epic is
/// never born done, and a status we cannot read leaves the row alone.
pub fn derive_epic_status(current: &str, ephemeral: bool, children: &[String]) -> Option<&'static str> {
    if children.iter().any(|s| !KNOWN_STATUSES.contains(&s.as_str())) {
        return None;
    }
    let open = children.iter().any(|s| s != DONE);
    match current {
        DONE if open => Some(BACKLOG),
        DONE => None,
        _ if ephemeral && !children.is_empty() && !open => Some(DONE),
        RUNNING | REVIEW if !ephemeral && !open => Some(BACKLOG),
        _ => None,
    }
}

pub fn recalculated_status(r: &impl StoreReads, epic: &Epic) -> Option<&'static str> {
    if epic.ephemeral {
        let children = r.tasks_in_epic(epic.id).into_iter().map(|t| t.status)
            .chain(r.epics_under(epic.id).into_iter().map(|e| e.status))
            .collect::<Vec<_>>();
        return derive_epic_status(&epic.status, true, &children);
    }
    // An ordinary sub-epic stays in backlog when idle, so look through
    // it for open tasks. A parent already in backlog cannot change.
    if epic.status == BACKLOG {
        return None;
    }
    let tasks = std::iter::once(epic.id)
        .chain(crate::orchestration::descendant_epic_ids(r, epic.id))
        .flat_map(|id| r.tasks_in_epic(id))
        .map(|task| task.status)
        .collect::<Vec<_>>();
    derive_epic_status(&epic.status, false, &tasks)
}

pub fn recalculated_row(epic: &Epic, target: &str, stamp: String) -> Epic {
    let mut updated = Epic {
        status: target.into(),
        updated_at: stamp,
        ..epic.clone()
    };
    if stamps_completion(&epic.status, target) {
        updated.completed_at.clone_from(&updated.updated_at);
    }
    updated
}

/// Whether moving from `prior` to `next` stamps a fresh completion.
///
/// The module's copy of `models::completed_at_for_status_transition`, on the
/// same two rules: only the transition INTO done stamps one, and a regression
/// out of done leaves the old stamp standing because `completed_at` records the
/// last completion rather than the current state.
pub fn stamps_completion(prior: &str, next: &str) -> bool {
    prior != DONE && next == DONE
}

// -- Agent session state (Phase 6b) ------------------------------------------

/// The statuses/sub-statuses this section's reducers read or write, in the
/// store's spelling. Named for the same reason `DONE`/`BACKLOG` above are:
/// every other status/sub-status is passed in by the caller
/// (`sub_status` in `record_pre_tool_use`, `status` inside a full row), so
/// only the values these reducers themselves decide need a name here.
pub(crate) const RUNNING: &str = "running";

pub(crate) const REVIEW: &str = "review";

pub(crate) const ACTIVE: &str = "active";

pub(crate) const AWAITING_REVIEW: &str = "awaiting_review";

pub(crate) const NEEDS_INPUT: &str = "needs_input";
