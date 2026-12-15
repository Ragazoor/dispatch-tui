//! The views (`docs/architecture.md`: "Read enforcement: views").
//!
//! Each view answers one question the board asks, and is a
//! thin shell over a function here that is generic over [`StoreReads`]. The
//! module runs it over a [`ViewContext`], the reducers run the predicates it is
//! built from over a [`ReducerContext`], and the in-memory store runs the same
//! function over its own rows (`src/sync/memory_caller/views.rs`), so the
//! module and its double cannot disagree about who sees what.
//!
//! One person uses the store (ADR 0007), so every view serves every row but
//! `own_unseen_tasks` and `own_bookmarks`, which serve the caller's own
//! (`sync.allium: SubscribeOnceIdentityIsSettled`). The `own_` and
//! `visible_` names are kept from the multi-user store.
//!
//! The tasks, epics, packages, agents, requests, learnings, settings and board
//! orchestrator rows are full reads (`EVERY_KEY`); the rows about an epic or
//! a task are point reads per epic or task. A view handle has no `.iter()`,
//! and a range read counts as a full scan, so it re-runs the view on every
//! write to that table. A full read needs a non-unique string btree index: a
//! unique column offers `find` only, and SpacetimeDB makes an explicit index
//! on a unique column unique too.
//!
//! The operator (the publisher identity) is not served by views: it reads the
//! tables directly.

use super::*;
use spacetimedb::ViewContext;
use std::collections::BTreeMap;

/// A view handle has no `.iter()`; this unbounded range over a live string
/// index reads every row.
const EVERY_KEY: (std::ops::Bound<&str>, std::ops::Bound<&str>) = (
    std::ops::Bound::Unbounded,
    std::ops::Bound::Unbounded,
);

/// Indexed reads of the store, as a view or a reducer makes them. One
/// implementation per context (below) and one for the in-memory store.
pub trait StoreReads {
    fn epic(&self, id: u128) -> Option<Epic>;
    fn task(&self, id: u128) -> Option<Task>;
    fn package(&self, id: i64) -> Option<WorkPackage>;
    fn epics_under(&self, parent: u128) -> Vec<Epic>;
    fn all_epics(&self) -> Vec<Epic>;
    fn tasks_in_epic(&self, epic_id: u128) -> Vec<Task>;
    fn all_tasks(&self) -> Vec<Task>;
    fn all_packages(&self) -> Vec<WorkPackage>;
    fn links_of_package(&self, package_id: i64) -> Vec<WorkPackageLink>;
    fn agents_of(&self, task_id: u128) -> Vec<Agent>;
    fn dispatch_requests_of(&self, task_id: u128) -> Vec<DispatchRequest>;
    fn all_agents(&self) -> Vec<Agent>;
    fn all_dispatch_requests(&self) -> Vec<DispatchRequest>;
    fn all_session_requests(&self) -> Vec<SessionRequest>;
    fn all_feed_requests(&self) -> Vec<FeedRequest>;
    fn unseen_of(&self, subscriber: &str) -> Vec<UnseenTask>;
    fn bookmarks_of(&self, subscriber: &str) -> Vec<Bookmark>;
    /// The epic's switch (`orchestrators.allium: orchestration_of`): the
    /// lowest id when a store holds more than one.
    fn orchestration_of(&self, epic_id: u128) -> Option<HostOrchestration> {
        self.orchestrations_of_epic(epic_id)
            .into_iter()
            .min_by_key(|o| o.id)
    }
    /// Every switch row of the epic.
    fn orchestrations_of_epic(&self, epic_id: u128) -> Vec<HostOrchestration>;
    fn ready_mark_of(&self, task_id: u128) -> Option<ReadyMark>;
    fn changes_of_task(&self, task_id: u128) -> Vec<TaskChange>;
    fn orchestrator(&self, id: i64) -> Option<Orchestrator>;
    fn orchestrator_named(&self, name: &str) -> Option<Orchestrator>;
    fn orchestrators_of_epic(&self, epic_id: u128) -> Vec<Orchestrator>;
    fn log_of_epic(&self, epic_id: u128) -> Vec<OrchestratorLogEntry>;
    /// The board orchestrator: the lowest id should the store hold more
    /// than one (`ExactlyOneBoardOrchestrator`).
    fn board_orchestrator(&self) -> Option<BoardOrchestrator>;
    fn board_orchestrator_named(&self, name: &str) -> Option<BoardOrchestrator>;
    fn board_log_entries(&self) -> Vec<BoardLogEntry>;
    fn note(&self, id: i64) -> Option<EpicNote>;
    fn notes_of_epic(&self, epic_id: u128) -> Vec<EpicNote>;
    fn waiting_item(&self, id: i64) -> Option<WaitingItem>;
    fn items_of_epic(&self, epic_id: u128) -> Vec<WaitingItem>;
    fn items_of_task(&self, task_id: u128) -> Vec<WaitingItem>;
    fn agent_named(&self, name: &str) -> bool;
    fn subagents_of(&self, task_id: u128) -> Vec<TaskSubagent>;
    /// Rows naming the task as the watcher or as the target.
    fn watchers_of(&self, task_id: u128) -> Vec<TaskWatcher>;
    fn retrievals_of(&self, task_id: u128) -> Vec<LearningRetrieval>;
    fn verdicts_of(&self, task_id: u128) -> Vec<LearningVerdict>;
    fn poll_owners_of(&self, scope_id: u128) -> Vec<PollOwner>;
    /// Every learning: `visible_learnings` serves them all.
    fn all_learnings(&self) -> Vec<Learning>;
    /// Every setting: `own_settings` serves them all.
    fn all_settings(&self) -> Vec<Setting>;
    fn usage_events_recorded_by(&self, who: &str) -> Vec<UsageEvent>;
    fn archived_task(&self, id: u128) -> Option<ArchivedTask>;
    /// Every record: the archive listing reads the whole table.
    fn all_archived_tasks(&self) -> Vec<ArchivedTask>;
}

/// `StoreReads` over a context whose `db` is a table set: the reducers' and the
/// views' handles spell every read the same way.
macro_rules! impl_store_reads {
    ($ctx:ty, $all_archived:expr) => {
        impl StoreReads for $ctx {
            fn epic(&self, id: u128) -> Option<Epic> {
                self.db.epics().id().find(id)
            }
            fn task(&self, id: u128) -> Option<Task> {
                self.db.tasks().id().find(id)
            }
            fn package(&self, id: i64) -> Option<WorkPackage> {
                self.db.work_packages().id().find(id)
            }
            fn epics_under(&self, parent: u128) -> Vec<Epic> {
                self.db.epics().parent_epic_id().filter(&parent).collect()
            }
            fn all_epics(&self) -> Vec<Epic> {
                self.db.epics().created_by().filter(EVERY_KEY).collect()
            }
            fn tasks_in_epic(&self, epic_id: u128) -> Vec<Task> {
                self.db.tasks().epic_id().filter(&epic_id).collect()
            }
            fn all_tasks(&self) -> Vec<Task> {
                self.db.tasks().created_by().filter(EVERY_KEY).collect()
            }
            fn all_packages(&self) -> Vec<WorkPackage> {
                self.db
                    .work_packages()
                    .created_by()
                    .filter(EVERY_KEY)
                    .collect()
            }
            fn links_of_package(&self, package_id: i64) -> Vec<WorkPackageLink> {
                self.db
                    .work_package_links()
                    .work_package_id()
                    .filter(&package_id)
                    .collect()
            }
            fn agents_of(&self, task_id: u128) -> Vec<Agent> {
                self.db.agents().task_id().filter(&task_id).collect()
            }
            fn dispatch_requests_of(&self, task_id: u128) -> Vec<DispatchRequest> {
                self.db
                    .dispatch_requests()
                    .task_id()
                    .filter(&task_id)
                    .collect()
            }
            fn all_agents(&self) -> Vec<Agent> {
                self.db.agents().host().filter(EVERY_KEY).collect()
            }
            fn all_dispatch_requests(&self) -> Vec<DispatchRequest> {
                self.db.dispatch_requests().host().filter(EVERY_KEY).collect()
            }
            fn all_session_requests(&self) -> Vec<SessionRequest> {
                self.db.session_requests().host().filter(EVERY_KEY).collect()
            }
            fn all_feed_requests(&self) -> Vec<FeedRequest> {
                self.db.feed_requests().host().filter(EVERY_KEY).collect()
            }
            fn unseen_of(&self, subscriber: &str) -> Vec<UnseenTask> {
                self.db
                    .unseen_tasks()
                    .subscriber()
                    .filter(&subscriber.to_string())
                    .collect()
            }
            fn bookmarks_of(&self, subscriber: &str) -> Vec<Bookmark> {
                self.db
                    .bookmarks()
                    .subscriber()
                    .filter(&subscriber.to_string())
                    .collect()
            }
            fn orchestrations_of_epic(&self, epic_id: u128) -> Vec<HostOrchestration> {
                self.db.host_orchestrations().epic_id().filter(epic_id).collect()
            }
            fn ready_mark_of(&self, task_id: u128) -> Option<ReadyMark> {
                self.db.ready_marks().task_id().find(task_id)
            }
            fn changes_of_task(&self, task_id: u128) -> Vec<TaskChange> {
                self.db.task_changes().task_id().filter(&task_id).collect()
            }
            fn orchestrator(&self, id: i64) -> Option<Orchestrator> {
                self.db.orchestrators().id().find(id)
            }
            fn orchestrator_named(&self, name: &str) -> Option<Orchestrator> {
                self.db.orchestrators().name().find(&name.to_string())
            }
            fn orchestrators_of_epic(&self, epic_id: u128) -> Vec<Orchestrator> {
                self.db.orchestrators().epic_id().filter(epic_id).collect()
            }
            fn log_of_epic(&self, epic_id: u128) -> Vec<OrchestratorLogEntry> {
                self.db.orchestrator_log().epic_id().filter(epic_id).collect()
            }
            fn board_orchestrator(&self) -> Option<BoardOrchestrator> {
                self.db
                    .board_orchestrators()
                    .every_board_orchestrator()
                    .filter(EVERY_KEY)
                    .min_by_key(|b| b.id)
            }
            fn board_orchestrator_named(&self, name: &str) -> Option<BoardOrchestrator> {
                self.db.board_orchestrators().name().find(&name.to_string())
            }
            fn board_log_entries(&self) -> Vec<BoardLogEntry> {
                self.db.board_log().host().filter(EVERY_KEY).collect()
            }
            fn note(&self, id: i64) -> Option<EpicNote> {
                self.db.epic_notes().id().find(id)
            }
            fn notes_of_epic(&self, epic_id: u128) -> Vec<EpicNote> {
                self.db.epic_notes().epic_id().filter(epic_id).collect()
            }
            fn waiting_item(&self, id: i64) -> Option<WaitingItem> {
                self.db.waiting_items().id().find(id)
            }
            fn items_of_epic(&self, epic_id: u128) -> Vec<WaitingItem> {
                self.db.waiting_items().epic_id().filter(epic_id).collect()
            }
            fn items_of_task(&self, task_id: u128) -> Vec<WaitingItem> {
                self.db.waiting_items().task_id().filter(task_id).collect()
            }
            fn agent_named(&self, name: &str) -> bool {
                self.db.agents().name().find(&name.to_string()).is_some()
            }
            fn subagents_of(&self, task_id: u128) -> Vec<TaskSubagent> {
                self.db
                    .task_subagents()
                    .task_id()
                    .filter(&task_id)
                    .collect()
            }
            fn watchers_of(&self, task_id: u128) -> Vec<TaskWatcher> {
                let mut rows: Vec<TaskWatcher> = self
                    .db
                    .task_watchers()
                    .watcher_task_id()
                    .filter(&task_id)
                    .collect();
                rows.extend(
                    self.db
                        .task_watchers()
                        .target_task_id()
                        .filter(&task_id)
                        .filter(|w| w.watcher_task_id != task_id),
                );
                rows
            }
            fn retrievals_of(&self, task_id: u128) -> Vec<LearningRetrieval> {
                self.db
                    .learning_retrievals()
                    .task_id()
                    .filter(&task_id)
                    .collect()
            }
            fn verdicts_of(&self, task_id: u128) -> Vec<LearningVerdict> {
                self.db
                    .learning_verdicts()
                    .task_id()
                    .filter(&task_id)
                    .collect()
            }
            fn poll_owners_of(&self, scope_id: u128) -> Vec<PollOwner> {
                self.db.poll_owners().scope_id().filter(&scope_id).collect()
            }
            fn all_learnings(&self) -> Vec<Learning> {
                self.db.learnings().author().filter(EVERY_KEY).collect()
            }
            fn all_settings(&self) -> Vec<Setting> {
                self.db.settings().host().filter(EVERY_KEY).collect()
            }
            fn usage_events_recorded_by(&self, who: &str) -> Vec<UsageEvent> {
                self.db
                    .usage_events()
                    .recorded_by()
                    .filter(&who.to_string())
                    .collect()
            }
            fn archived_task(&self, id: u128) -> Option<ArchivedTask> {
                self.db.archived_tasks().id().find(id)
            }
            fn all_archived_tasks(&self) -> Vec<ArchivedTask> {
                ($all_archived)(self)
            }
        }
    };
}

// A view handle has no `.iter()`, and no view serves the archive (only the
// procedures call `all_archived_tasks`), so the view answers empty.
impl_store_reads!(ReducerContext, |s: &ReducerContext| s
    .db
    .archived_tasks()
    .iter()
    .collect());
impl_store_reads!(ViewContext, |_: &ViewContext| Vec::new());
impl_store_reads!(spacetimedb::TxContext, |s: &spacetimedb::TxContext| s
    .db
    .archived_tasks()
    .iter()
    .collect());

// -- The view bodies ----------------------------------------------------------

/// Rows keyed and ordered by `key`, the first of any duplicates kept.
fn dedup_by<T, K: Ord>(rows: impl IntoIterator<Item = T>, key: impl Fn(&T) -> K) -> Vec<T> {
    rows.into_iter()
        .map(|r| (key(&r), r))
        .collect::<BTreeMap<K, T>>()
        .into_values()
        .collect()
}

/// `own_epics`: every epic.
pub fn epics_served(r: &impl StoreReads) -> Vec<Epic> {
    let mut rows = r.all_epics();
    rows.sort_by_key(|e| e.id);
    rows
}

/// `own_tasks`: every task.
pub fn tasks_served(r: &impl StoreReads) -> Vec<Task> {
    let mut rows = r.all_tasks();
    rows.sort_by_key(|t| t.id);
    rows
}

/// `own_packages`: every work package.
pub fn packages_served(r: &impl StoreReads) -> Vec<WorkPackage> {
    let mut rows = r.all_packages();
    rows.sort_by_key(|p| p.id);
    rows
}

/// Rows about a task, one read per task, ordered by `key`.
fn rows_about_every_task<T, K: Ord>(
    r: &impl StoreReads,
    rows_of: impl Fn(u128) -> Vec<T>,
    key: impl Fn(&T) -> K,
) -> Vec<T> {
    dedup_by(r.all_tasks().iter().flat_map(|t| rows_of(t.id)), key)
}

/// Rows about an epic, one read per epic, ordered by `key`.
pub(crate) fn rows_about_every_epic<T, K: Ord>(
    r: &impl StoreReads,
    rows_of: impl Fn(u128) -> Vec<T>,
    key: impl Fn(&T) -> K,
) -> Vec<T> {
    dedup_by(r.all_epics().iter().flat_map(|e| rows_of(e.id)), key)
}

/// Every agent, whatever host it names.
pub fn agents_served(r: &impl StoreReads) -> Vec<Agent> {
    r.all_agents()
}

/// Every dispatch request, whatever host it names.
pub fn dispatch_requests_served(r: &impl StoreReads) -> Vec<DispatchRequest> {
    r.all_dispatch_requests()
}

/// Every session request, whatever host it names.
pub fn session_requests_served(r: &impl StoreReads) -> Vec<SessionRequest> {
    r.all_session_requests()
}

/// Every feed request, whatever host it names.
pub fn feed_requests_served(r: &impl StoreReads) -> Vec<FeedRequest> {
    r.all_feed_requests()
}

pub fn subagents_served(r: &impl StoreReads) -> Vec<TaskSubagent> {
    // No primary key: a row is the (task, agent, session) it names.
    rows_about_every_task(
        r,
        |t| r.subagents_of(t),
        |s| (s.task_id, s.agent_id.clone(), s.session_id.clone()),
    )
}

pub fn watchers_served(r: &impl StoreReads) -> Vec<TaskWatcher> {
    rows_about_every_task(r, |t| r.watchers_of(t), |w| w.id)
}

pub fn retrievals_served(r: &impl StoreReads) -> Vec<LearningRetrieval> {
    rows_about_every_task(r, |t| r.retrievals_of(t), |l| l.id)
}

pub fn verdicts_served(r: &impl StoreReads) -> Vec<LearningVerdict> {
    rows_about_every_task(r, |t| r.verdicts_of(t), |l| l.id)
}

pub fn task_changes_served(r: &impl StoreReads) -> Vec<TaskChange> {
    rows_about_every_task(r, |t| r.changes_of_task(t), |c| c.id)
}

pub fn ready_marks_served(r: &impl StoreReads) -> Vec<ReadyMark> {
    rows_about_every_task(r, |t| r.ready_mark_of(t).into_iter().collect(), |m| m.task_id)
}

/// `own_bookmarks`: the caller's own bookmarks, on tasks that still exist
/// (`core.allium: Bookmark`).
pub fn own_bookmarks_of(r: &impl StoreReads, who: &str) -> Vec<Bookmark> {
    dedup_by(
        r.bookmarks_of(who)
            .into_iter()
            .filter(|b| r.task(b.task_id).is_some()),
        |b| b.id.clone(),
    )
}

/// `own_unseen_tasks`: the caller's own marks, on tasks that still exist.
/// A mark is keyed by its identity, and the store writes one for every
/// profile, the spacetime CLI's included.
pub fn own_unseen_of(r: &impl StoreReads, who: &str) -> Vec<UnseenTask> {
    dedup_by(
        r.unseen_of(who)
            .into_iter()
            .filter(|u| r.task(u.task_id).is_some()),
        |u| u.id.clone(),
    )
}

/// `visible_poll_owners`: every claim whose scope still exists, an
/// epic-scoped row by its epic and a task-scoped one by its task.
pub fn poll_owners_served(r: &impl StoreReads) -> Vec<PollOwner> {
    let epic_rows = r
        .all_epics()
        .into_iter()
        .flat_map(|e| r.poll_owners_of(e.id))
        .filter(|p| p.scope == POLL_SCOPE_EPIC);
    let task_rows = r
        .all_tasks()
        .into_iter()
        .flat_map(|t| r.poll_owners_of(t.id))
        .filter(|p| p.scope == POLL_SCOPE_TASK);
    dedup_by(epic_rows.chain(task_rows), |p| p.id)
}

/// `visible_work_package_links`: the links of every package.
pub fn links_served(r: &impl StoreReads) -> Vec<WorkPackageLink> {
    dedup_by(
        r.all_packages()
            .iter()
            .flat_map(|p| r.links_of_package(p.id)),
        |l| l.id.clone(),
    )
}

/// `visible_learnings`: every learning.
pub fn learnings_served(r: &impl StoreReads) -> Vec<Learning> {
    r.all_learnings()
}

/// `own_settings`: every setting (`settings.allium: SettingsAreStoredByKey`).
pub fn settings_served(r: &impl StoreReads) -> Vec<Setting> {
    r.all_settings()
}

/// What `own_usage_summary` asks of the caller's events.
#[derive(Clone, Debug, Default)]
pub struct UsageFilter {
    pub category: Option<String>,
    pub actor: Option<String>,
    /// Inclusive lower bound, in the store's fixed-width `recorded_at` text,
    /// which sorts the same as the instants it spells.
    pub since: Option<String>,
    pub limit: i64,
}

/// One group of the caller's usage events: what `own_usage_summary` returns.
#[derive(spacetimedb::SpacetimeType, Clone, Debug, PartialEq)]
pub struct UsageSummaryRow {
    pub category: String,
    pub action: String,
    pub detail: Option<String>,
    pub actor: String,
    pub count: i64,
    pub last_used: String,
}

/// `own_usage_summary`: the events the caller recorded, grouped by
/// category, action, detail and actor, rarest first. The caller sees the
/// events they recorded.
///
/// Served on demand, never as a view: a view over usage is recomputed whole on
/// every recorded event (`docs/architecture.md`, "Read enforcement: views").
pub fn usage_summary_for(
    r: &impl StoreReads,
    who: &str,
    filter: &UsageFilter,
) -> Vec<UsageSummaryRow> {
    type Key = (String, String, Option<String>, String);
    let mut groups: std::collections::HashMap<Key, (i64, String)> =
        std::collections::HashMap::new();
    // One index read: each row once.
    for e in r.usage_events_recorded_by(who) {
        if filter.category.as_ref().is_some_and(|c| *c != e.category)
            || filter.actor.as_ref().is_some_and(|a| *a != e.actor)
            || filter.since.as_ref().is_some_and(|s| e.recorded_at < *s)
        {
            continue;
        }
        let entry = groups
            .entry((e.category, e.action, e.detail, e.actor))
            .or_insert((0, String::new()));
        entry.0 += 1;
        if e.recorded_at > entry.1 {
            entry.1 = e.recorded_at;
        }
    }
    let mut out: Vec<UsageSummaryRow> = groups
        .into_iter()
        .map(
            |((category, action, detail, actor), (count, last_used))| UsageSummaryRow {
                category,
                action,
                detail,
                actor,
                count,
                last_used,
            },
        )
        .collect();
    // Rarest first; the key breaks ties so the order is the same every call.
    out.sort_by(|a, b| {
        (a.count, &a.category, &a.action, &a.detail, &a.actor).cmp(&(
            b.count,
            &b.category,
            &b.action,
            &b.detail,
            &b.actor,
        ))
    });
    out.truncate(filter.limit.clamp(1, 500) as usize);
    out
}

/// One task that stops a delete: what `check_deletable` returns per blocker.
#[derive(spacetimedb::SpacetimeType, Clone, Debug, PartialEq)]
pub struct DeleteBlocker {
    /// Always 0: only a task asked to be deleted on its own can block, as an
    /// epic delete has no status guard (`epics.allium: DeleteEpic`). Kept so
    /// the procedure's return type does not change.
    pub epic_id: u128,
    pub task_id: u128,
    pub title: String,
    pub status: String,
}

/// The answer of `check_deletable`: why a delete would be refused, read from
/// the store's true rows. Empty means the reducers would not refuse it.
#[derive(spacetimedb::SpacetimeType, Clone, Debug, PartialEq, Default)]
pub struct DeleteCheck {
    /// Each requested task that is not done and is not inside a requested
    /// epic's subtree.
    pub blockers: Vec<DeleteBlocker>,
    /// A refusal that names no task: a subtree nested too deep to delete.
    pub refusal: Option<String>,
}

/// `delete_task`, `delete_epic` and `batch_delete`'s validation pass, read-only
/// and over one snapshot: the rules those reducers apply before they delete
/// anything. A row that is gone is skipped, as in the reducers (the delete is then a no-op). Mirrored by
/// `MemoryReducerCaller::apply_check_deletable`.
pub fn delete_check_for(r: &impl StoreReads, task_ids: &[u128], epic_ids: &[u128]) -> DeleteCheck {
    let mut check = DeleteCheck::default();
    let mut doomed = std::collections::HashSet::new();
    for &id in epic_ids {
        if r.epic(id).is_none() {
            continue;
        }
        if crate::rules::subtree_exceeds_depth(
            id,
            |epic| r.epics_under(epic).into_iter().map(|e| e.id).collect(),
            crate::tasks_epics::MAX_EPIC_DEPTH,
        ) {
            check.refusal = Some(format!(
                "epic {id}: cannot delete a subtree nested more than {} levels deep",
                crate::tasks_epics::MAX_EPIC_DEPTH
            ));
            return check;
        }
        let mut stack = vec![id];
        while let Some(next) = stack.pop() {
            if doomed.insert(next) {
                stack.extend(r.epics_under(next).into_iter().map(|e| e.id));
            }
        }
    }
    for &id in task_ids {
        let Some(task) = r.task(id) else { continue };
        if task.status != DONE && !doomed.contains(&task.epic_id) {
            check.blockers.push(DeleteBlocker {
                epic_id: 0,
                task_id: task.id,
                title: task.title,
                status: task.status,
            });
        }
    }
    check
}

// -- The views ----------------------------------------------------------------

fn sender(ctx: &ViewContext) -> String {
    ctx.sender().to_hex().to_string()
}

#[spacetimedb::view(accessor = own_epics, public)]
fn own_epics(ctx: &ViewContext) -> Vec<Epic> {
    epics_served(ctx)
}

#[spacetimedb::view(accessor = own_tasks, public)]
fn own_tasks(ctx: &ViewContext) -> Vec<Task> {
    tasks_served(ctx)
}

#[spacetimedb::view(accessor = own_packages, public)]
fn own_packages(ctx: &ViewContext) -> Vec<WorkPackage> {
    packages_served(ctx)
}

#[spacetimedb::view(accessor = visible_host_orchestrations, public)]
fn visible_host_orchestrations(ctx: &ViewContext) -> Vec<HostOrchestration> {
    orchestrations_served(ctx)
}

#[spacetimedb::view(accessor = visible_orchestrators, public)]
fn visible_orchestrators(ctx: &ViewContext) -> Vec<Orchestrator> {
    orchestrators_served(ctx)
}

#[spacetimedb::view(accessor = visible_orchestrator_log, public)]
fn visible_orchestrator_log(ctx: &ViewContext) -> Vec<OrchestratorLogEntry> {
    orchestrator_log_served(ctx)
}

#[spacetimedb::view(accessor = visible_board_orchestrators, public)]
fn visible_board_orchestrators(ctx: &ViewContext) -> Vec<BoardOrchestrator> {
    visible_board_orchestrators_of(ctx)
}

#[spacetimedb::view(accessor = visible_board_log, public)]
fn visible_board_log(ctx: &ViewContext) -> Vec<BoardLogEntry> {
    ctx.board_log_entries()
}

#[spacetimedb::view(accessor = visible_epic_notes, public)]
fn visible_epic_notes(ctx: &ViewContext) -> Vec<EpicNote> {
    epic_notes_served(ctx)
}

#[spacetimedb::view(accessor = visible_waiting_items, public)]
fn visible_waiting_items(ctx: &ViewContext) -> Vec<WaitingItem> {
    waiting_items_served(ctx)
}

#[spacetimedb::view(accessor = visible_ready_marks, public)]
fn visible_ready_marks(ctx: &ViewContext) -> Vec<ReadyMark> {
    ready_marks_served(ctx)
}

#[spacetimedb::view(accessor = visible_task_changes, public)]
fn visible_task_changes(ctx: &ViewContext) -> Vec<TaskChange> {
    task_changes_served(ctx)
}

#[spacetimedb::view(accessor = visible_agents, public)]
fn visible_agents(ctx: &ViewContext) -> Vec<Agent> {
    agents_served(ctx)
}

#[spacetimedb::view(accessor = visible_dispatch_requests, public)]
fn visible_dispatch_requests(ctx: &ViewContext) -> Vec<DispatchRequest> {
    dispatch_requests_served(ctx)
}

#[spacetimedb::view(accessor = visible_session_requests, public)]
fn visible_session_requests(ctx: &ViewContext) -> Vec<SessionRequest> {
    session_requests_served(ctx)
}

#[spacetimedb::view(accessor = visible_feed_requests, public)]
fn visible_feed_requests(ctx: &ViewContext) -> Vec<FeedRequest> {
    feed_requests_served(ctx)
}

#[spacetimedb::view(accessor = own_unseen_tasks, public)]
fn own_unseen_tasks(ctx: &ViewContext) -> Vec<UnseenTask> {
    own_unseen_of(ctx, &sender(ctx))
}

#[spacetimedb::view(accessor = own_bookmarks, public)]
fn own_bookmarks(ctx: &ViewContext) -> Vec<Bookmark> {
    own_bookmarks_of(ctx, &sender(ctx))
}

#[spacetimedb::view(accessor = visible_task_subagents, public)]
fn visible_task_subagents(ctx: &ViewContext) -> Vec<TaskSubagent> {
    subagents_served(ctx)
}

#[spacetimedb::view(accessor = visible_task_watchers, public)]
fn visible_task_watchers(ctx: &ViewContext) -> Vec<TaskWatcher> {
    watchers_served(ctx)
}

#[spacetimedb::view(accessor = visible_learning_retrievals, public)]
fn visible_learning_retrievals(ctx: &ViewContext) -> Vec<LearningRetrieval> {
    retrievals_served(ctx)
}

#[spacetimedb::view(accessor = visible_learning_verdicts, public)]
fn visible_learning_verdicts(ctx: &ViewContext) -> Vec<LearningVerdict> {
    verdicts_served(ctx)
}

#[spacetimedb::view(accessor = visible_poll_owners, public)]
fn visible_poll_owners(ctx: &ViewContext) -> Vec<PollOwner> {
    poll_owners_served(ctx)
}

#[spacetimedb::view(accessor = visible_work_package_links, public)]
fn visible_work_package_links(ctx: &ViewContext) -> Vec<WorkPackageLink> {
    links_served(ctx)
}

#[spacetimedb::view(accessor = visible_learnings, public)]
fn visible_learnings(ctx: &ViewContext) -> Vec<Learning> {
    learnings_served(ctx)
}

#[spacetimedb::view(accessor = own_settings, public)]
fn own_settings(ctx: &ViewContext) -> Vec<Setting> {
    settings_served(ctx)
}
