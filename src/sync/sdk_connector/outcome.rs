//! Folding raw reducer answers into outcomes and generated ids, and matching
//! the rows a create just sent.

use anyhow::anyhow;

use crate::models::TaskStatus;
use crate::spacetime::bindings;
use crate::spacetime::bindings::{
    CoveredTasksTableAccess as _, OwnTasksTableAccess as _, VisibleAgentsTableAccess as _,
};
use crate::sync::writes::{DrainReadBack, ReducerOutcome, StoreRefusal};
use spacetimedb_sdk::Table as _;

/// `live_subagents` of the task's current agent, `0` when it has none (agents
/// A4: the count is the agent's, not the task row's).
pub(super) fn current_live_subagents(ctx: &bindings::ReducerEventContext, task_id: i64) -> i64 {
    ctx.db
        .visible_agents()
        .iter()
        .find(|a| a.task_id == task_id && a.state == "current")
        .map_or(0, |a| a.live_subagents)
}

/// The task `id`, if the board holds it: one of the caller's own or one it
/// covers. The views have no primary key in the bindings, so this is a scan of
/// the two caches.
pub(super) fn held_task(db: &bindings::RemoteTables, id: i64) -> Option<bindings::Task> {
    db.own_tasks()
        .iter()
        .chain(db.covered_tasks().iter())
        .find(|t| t.id == id)
}

/// `[live, task_is_now_in_review]` off the task the drain acted on, shared by
/// every reducer whose answer is that shape (`subagent_stop`/`subagent_clear`).
/// `live` is the current agent's `live_subagents`; giving both the identical
/// slot layout is what lets one function serve them rather than two
/// near-duplicates.
pub(super) fn subagent_drain_read_back(
    ctx: &bindings::ReducerEventContext,
    task_id: i64,
) -> DrainReadBack {
    match held_task(&ctx.db, task_id) {
        Some(t) => DrainReadBack {
            live: current_live_subagents(ctx, task_id),
            is_review: is_review(&t.status),
        },
        None => DrainReadBack::default(),
    }
}

/// Whether a task row's `status` parses as [`TaskStatus::Review`]. One
/// predicate for the two read-backs that need it.
pub(super) fn is_review(status: &str) -> bool {
    TaskStatus::parse(status) == Some(TaskStatus::Review)
}

/// Fold a raw reducer answer that has NO application-level refusal into its
/// read-back value, or a genuine error. Unlike [`outcome_of`], an
/// `Err(InternalError)` here is a real anomaly rather than an ordinary "the
/// store said no" — none of the methods this serves has anything to fold it
/// into, since SQL never refuses them either.
pub(super) fn value_or_bail<T>(
    result: std::result::Result<
        std::result::Result<(), String>,
        spacetimedb_sdk::__codegen::InternalError,
    >,
    what: &str,
    value: impl FnOnce() -> T,
) -> anyhow::Result<T> {
    match result {
        Ok(Ok(())) => Ok(value()),
        Ok(Err(why)) => Err(anyhow!(
            "the shared store refused {what}, which should never happen: {why}"
        )),
        Err(why) => Err(anyhow!("the shared store could not answer {what}: {why}")),
    }
}

/// Fold a raw reducer answer into `Some`/`None` — `None` for the ordinary
/// refusal `try_record_stop` uses as its `NoOp`. An `InternalError` (a
/// reducer that trapped) is not a refusal and is an error, as in
/// [`value_or_bail`].
pub(super) fn flag_or_refused<T>(
    result: std::result::Result<
        std::result::Result<(), String>,
        spacetimedb_sdk::__codegen::InternalError,
    >,
    what: &str,
    value: impl FnOnce() -> T,
) -> anyhow::Result<Option<T>> {
    match result {
        Ok(Ok(())) => Ok(Some(value())),
        Ok(Err(_)) => Ok(None),
        Err(why) => {
            // allow-warn-head: what is a fixed phrase each call site passes
            tracing::warn!("the shared store could not answer {what}: {why}");
            Err(anyhow!("the shared store could not answer {what}: {why}"))
        }
    }
}

/// A create's answer: the ids the callback found, or the store's refusal.
///
/// The two refusal arms are [`outcome_of`]'s rather than a third copy. They are
/// the arms no CI test reaches — they need a live store — so a fourth create
/// written by copy-paste with a dropped `Ok(Err(why))` arm would look correct
/// and silently turn a refusal into "created, but outside this board's
/// subscriptions".
///
/// `ids` is a closure so the scan only happens on the arm that uses it.
pub(super) fn outcome_with_ids(
    result: std::result::Result<
        std::result::Result<(), String>,
        spacetimedb_sdk::__codegen::InternalError,
    >,
    ids: impl FnOnce() -> Vec<i64>,
) -> ReducerOutcome {
    match outcome_of(result) {
        ReducerOutcome::Applied(_) => ReducerOutcome::Applied(ids()),
        refused => refused,
    }
}

/// The answer of a call whose only answer is "did it work?".
pub(super) fn outcome_of(
    result: std::result::Result<
        std::result::Result<(), String>,
        spacetimedb_sdk::__codegen::InternalError,
    >,
) -> ReducerOutcome {
    match result {
        Ok(Ok(())) => ReducerOutcome::Applied(Vec::new()),
        Ok(Err(why)) => ReducerOutcome::Refused(why),
        Err(why) => ReducerOutcome::Refused(why.to_string()),
    }
}

/// Pull the generated id out of a create's answer.
///
/// # Why this can work at all
///
/// The view the callback reads is the client's subscription cache, so a
/// created row is findable only where a subscription already covers it
/// (`subscription_queries` above is the list). Task #4911 is the reason the
/// `own_tasks` and `own_epics` views are on that list unconditionally, for
/// exactly this: a brand-new epic nobody follows yet, or a task landing in an
/// epic this board does not follow, is still this identity's own creation, and
/// the store serves it through those views (`SubscribeOnceIdentityIsSettled`
/// subscribes to them the moment identity settles, before any create this
/// board makes could exist). The view's update reaches the client cache before
/// the reducer's reply does, which the memory caller conformance scenario
/// checks against a live store.
///
/// An applied create with NO matching row is a real anomaly — the own views
/// cover every create this identity can see — and the message still says what
/// it would mean: the store made the row, and this board's subscriptions do
/// not cover where it landed.
pub(super) fn generated_id(answer: ReducerOutcome, what: &str) -> anyhow::Result<i64> {
    match answer {
        ReducerOutcome::Applied(ids) => ids.into_iter().max().ok_or_else(|| {
            anyhow!(
                "the shared store created the {what} but it is outside this board's \
                 subscriptions, so its id could not be read back"
            )
        }),
        ReducerOutcome::Refused(why) => Err(StoreRefusal(why).into()),
    }
}

/// Whether `candidate` is a row this board's epic create could have produced.
///
/// `created_by` narrows to this identity's own epics — the field
/// `own_epics` serves by — which a coincidence with a colleague's epic
/// of the same title, parent and millisecond cannot satisfy.
pub(super) fn matches_created_epic(candidate: &bindings::Epic, sent: &bindings::Epic) -> bool {
    candidate.title == sent.title
        && candidate.parent_epic_id == sent.parent_epic_id
        && candidate.created_at == sent.created_at
        && candidate.created_by == sent.created_by
}

/// Whether `candidate` is a row this board's work package create could have
/// produced: the twin of [`matches_created_epic`]. The title is compared
/// trimmed, because the store trims it on the way in.
pub(super) fn matches_created_work_package(
    candidate: &bindings::WorkPackage,
    sent: &bindings::WorkPackage,
) -> bool {
    candidate.title == sent.title.trim()
        && candidate.created_at == sent.created_at
        && candidate.created_by == sent.created_by
}

/// Whether `candidate` is a row this board's create could have produced.
///
/// Every field here is one the CLIENT chose, so a match cannot be a coincidence
/// with somebody else's work. `owner` is blank for every task in an epic, so it
/// narrows nothing there; `created_by` is what actually pins a match to THIS
/// identity's own task when the candidate set includes an epic's other tasks
/// (from the `epic_id`-followed subscription) or nothing at all epic-scoped
/// (from `own_tasks`).
///
/// **`epic_id` is deliberately NOT compared.** The store routes a task created
/// in a `group_by_repo` epic into that epic's per-repo sub-epic
/// (`epics.allium`'s routing note), so the row that comes back
/// can carry a different epic from the one sent. The creator and the creation
/// instant, which are ours, are what identify the row.
pub(super) fn matches_create(candidate: &bindings::Task, sent: &bindings::Task) -> bool {
    candidate.title == sent.title
        && candidate.repo_path == sent.repo_path
        && candidate.owner == sent.owner
        && candidate.created_at == sent.created_at
        && candidate.created_by == sent.created_by
}

/// Whether `candidate` is a row this board's learning create could have
/// produced.
///
/// Every field here is one the CLIENT chose. Unlike `matches_create`, there
/// is no identity field to pin the match to THIS board's own call —
/// `docs/specs/learnings.allium` allows genuine duplicates (same kind,
/// summary, scope and scope_ref recorded twice), so two boards creating an
/// identical learning in the same millisecond tie benignly: both rows are
/// real, both are somebody's, and returning either returns a learning that call made.
pub(super) fn matches_created_learning(
    candidate: &bindings::Learning,
    sent: &bindings::Learning,
) -> bool {
    candidate.kind == sent.kind
        && candidate.summary == sent.summary
        && candidate.scope == sent.scope
        && candidate.scope_ref == sent.scope_ref
        && candidate.source_task_id == sent.source_task_id
        && candidate.created_at == sent.created_at
}
