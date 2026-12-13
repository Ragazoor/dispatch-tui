//! A native, in-process stand-in for a real SpacetimeDB reducer call.
//!
//! Spec: `docs/specs/spacetime-memory-store.allium`.
//!
//! [`MemoryReducerCaller`] implements [`super::writes::ReducerCaller`] the same
//! way [`super::sdk_connector::SdkReducerCaller`] does, but against a plain
//! in-process `Mutex`-guarded table set rather than a real server. It never
//! runs inside SpacetimeDB and never touches a `ReducerContext` — it is an
//! independent reimplementation of the module's reducers, not the module code
//! relocated, and `spacetime-memory-store.allium`'s `ReducerConformance`
//! contract is what obligates the two to agree.
//!
//! # What is reused, and what is not
//!
//! The module's pure, ctx-free helpers — [`module::derive_epic_status`],
//! [`module::stamps_completion`], [`module::apply_task_patch`],
//! [`module::apply_epic_patch`], [`module::validate_task_ownership`],
//! [`module::subscription_id`], [`module::claimable_by`] — are called directly
//! rather than re-derived here, per `ReducerConformance`'s `@guidance`.
//! Everything else a reducer does — row storage, lookup, delete
//! cascades, id generation, orchestration order — has no such shared source
//! and is this file's own reimplementation of what
//! `spacetime/module/src/lib.rs` does with a `ReducerContext` in hand.
//!
//! # After a call: pushed into `SharedRows`, not held separately
//!
//! Every mutation below pushes its resulting rows into the same
//! [`super::rows::SharedRows`] a real board's `Store` reads from —
//! `TestBoardReadsShareTheHandlesRows`. That is what lets every downstream read
//! (the store traits, `decode`, the board itself) run unchanged against this
//! store: nothing downstream of `SharedRows` can tell the difference between a
//! row that arrived over a subscription and one this caller just wrote.

use crate::unpoisoned::Unpoisoned;
pub(crate) use convert::Mirror;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use anyhow::Result;
use async_trait::async_trait;
use chrono::{DateTime, Utc};

use dispatch_spacetime_module as module;

use crate::clock::Clock;
use crate::models::{
    DispatchRequestId, EpicId, FeedRequestId, LearningId, LearningVerdict, NotificationWrite,
    PollScopeId, RetrievalSource, SessionRequestId, SubStatus, TaskId, WorkPackageId,
    WorkPackageItem,
};
use crate::spacetime::bindings;

use super::rows::SharedRows;
use super::writes::{DrainReadBack, ReducerCaller, ReducerOutcome};

mod agent_state;
mod agents;
mod board_orchestrator;
mod board_switch;
mod bookmark;
mod change_record;
mod config;
mod convert;
mod dispatch_requests;
mod feed;
mod feed_requests;
mod grouping;
mod identity;
mod learnings;
mod orchestration;
mod orchestrator;
mod orchestrator_memory;
mod pr_status;
mod session_requests;
mod tasks_epics;
mod unseen;
mod user_profiles;
mod views;
mod work_packages;

#[cfg(test)]
mod tests;

// ---------------------------------------------------------------------------
// The store's own vocabulary
// ---------------------------------------------------------------------------
//
// Mirrors of the module's own private `DONE` string constant and friends
// (spacetime/module/src/lib.rs). Not reusable directly — they are private to
// that crate — so they are restated here, character for character, rather
// than invented independently. There is no `archived` any more — task #4971
// removed the status from the module, and this store must not resurrect it.

const DONE: &str = "done";
const RUNNING: &str = "running";
const REVIEW: &str = "review";
const ACTIVE: &str = "active";
const AWAITING_REVIEW: &str = "awaiting_review";
const NEEDS_INPUT: &str = "needs_input";
const POLL_SCOPE_EPIC: &str = "epic";
const POLL_SCOPE_TASK: &str = "task";

/// Mirrors the module's own `MAX_EPIC_DEPTH`: a corrupt `parent_epic_id` cycle
/// is unreachable through any writer here, so this is a stack-overflow guard
/// rather than a correctness mechanism, on the same reasoning as the module's
/// copy.
const MAX_EPIC_DEPTH: usize = 64;

/// The timestamp format the store writes.
use super::encode::stamp;

// ---------------------------------------------------------------------------
// Native row storage
// ---------------------------------------------------------------------------

/// The native tables this caller covers, plus the next id each `#[auto_inc]`
/// column would hand out. Ids start at 1, matching SpacetimeDB's own
/// convention that 0 means "generate one" (see the module's header, "Absence
/// is a sentinel, not a null").
#[derive(Default, Clone)]
struct Tables {
    tasks: BTreeMap<i64, module::Task>,
    epics: BTreeMap<i64, module::Epic>,
    repo_paths: BTreeMap<i64, module::RepoPath>,
    repo_base_branches: BTreeMap<i64, module::RepoBaseBranch>,
    subscriptions: BTreeMap<String, module::Subscription>,
    unseen_tasks: BTreeMap<String, module::UnseenTask>,
    bookmarks: BTreeMap<String, module::Bookmark>,
    /// Keyed by row id.
    epic_orchestrations: BTreeMap<i64, module::HostOrchestration>,
    ready_marks: BTreeMap<i64, module::ReadyMark>,
    orchestrators: BTreeMap<i64, module::Orchestrator>,
    orchestrator_log: BTreeMap<i64, module::OrchestratorLogEntry>,
    board_orchestrators: BTreeMap<i64, module::BoardOrchestrator>,
    board_log: BTreeMap<i64, module::BoardLogEntry>,
    task_changes: BTreeMap<i64, module::TaskChange>,
    epic_notes: BTreeMap<i64, module::EpicNote>,
    waiting_items: BTreeMap<i64, module::WaitingItem>,
    user_profiles: BTreeMap<String, module::UserProfile>,
    settings: BTreeMap<String, module::Setting>,
    usage_events: BTreeMap<i64, module::UsageEvent>,
    poll_owners: BTreeMap<i64, module::PollOwner>,
    hosts: BTreeMap<String, module::Host>,
    retired_feed_items: BTreeMap<i64, module::RetiredFeedItem>,
    /// Not mirrored into `SharedRows`: no board subscribes to the archive; it
    /// is read through the `read_archived_task`/`list_archived_tasks` procedures.
    archived_tasks: BTreeMap<i64, module::ArchivedTask>,
    learnings: BTreeMap<i64, module::Learning>,
    learning_retrievals: BTreeMap<i64, module::LearningRetrieval>,
    /// Not mirrored into `SharedRows`: the board never reads a verdict, only
    /// the module's reducer does.
    learning_verdicts: BTreeMap<i64, module::LearningVerdict>,
    /// No primary key on the module's own `task_subagents` table either (see
    /// `TaskSubagent`'s doc comment) — a live set of rows, not entities with
    /// an identity of their own, so a plain `Vec` mirrors it exactly. Nothing
    /// here models `task_shells`: it is a dead table upstream too (no
    /// reducer writes it any more — see the module's `TaskShell` doc
    /// comment), so its cascade is always a no-op and there is nothing to
    /// gain by storing an empty table natively.
    task_subagents: Vec<module::TaskSubagent>,
    work_packages: BTreeMap<i64, module::WorkPackage>,
    /// Keyed by the module's derived link id (`module::work_package_link_id`).
    work_package_links: BTreeMap<String, module::WorkPackageLink>,
    /// `store-split.allium: DispatchRequest`. The module's timer table has no counterpart: the
    /// backstop is [`MemoryReducerCaller::expire_dispatch_request`].
    dispatch_requests: BTreeMap<i64, module::DispatchRequest>,
    /// `store-split.allium: SessionRequest`. As above, the module's timer table has no counterpart:
    /// the backstop is [`MemoryReducerCaller::expire_session_request`].
    session_requests: BTreeMap<i64, module::SessionRequest>,
    /// `feed_requests`: no timer, so nothing stands in for a backstop.
    feed_requests: BTreeMap<i64, module::FeedRequest>,
    /// agents A1.
    agents: BTreeMap<i64, module::Agent>,
    next_task_id: i64,
    next_epic_id: i64,
    next_repo_path_id: i64,
    next_repo_base_branch_id: i64,
    next_usage_event_id: i64,
    next_poll_owner_id: i64,
    next_retired_feed_item_id: i64,
    next_learning_id: i64,
    next_learning_retrieval_id: i64,
    next_learning_verdict_id: i64,
    next_work_package_id: i64,
    next_dispatch_request_id: i64,
    next_session_request_id: i64,
    next_feed_request_id: i64,
    next_agent_id: i64,
    next_orchestrator_id: i64,
    next_log_entry_id: i64,
    next_board_orchestrator_id: i64,
    next_board_log_entry_id: i64,
    next_task_change_id: i64,
    next_epic_note_id: i64,
    next_waiting_item_id: i64,
    next_host_orchestration_id: i64,
}

impl Tables {
    fn new() -> Self {
        Self {
            next_task_id: 1,
            next_epic_id: 1,
            next_repo_path_id: 1,
            next_repo_base_branch_id: 1,
            next_usage_event_id: 1,
            next_poll_owner_id: 1,
            next_retired_feed_item_id: 1,
            next_learning_id: 1,
            next_learning_retrieval_id: 1,
            next_learning_verdict_id: 1,
            next_work_package_id: 1,
            next_dispatch_request_id: 1,
            next_session_request_id: 1,
            next_feed_request_id: 1,
            next_agent_id: 1,
            next_orchestrator_id: 1,
            next_log_entry_id: 1,
            next_board_orchestrator_id: 1,
            next_board_log_entry_id: 1,
            next_task_change_id: 1,
            next_epic_note_id: 1,
            next_waiting_item_id: 1,
            next_host_orchestration_id: 1,
            ..Self::default()
        }
    }
}

/// A transport failure a test makes the next call to one reducer answer
/// with ([`MemoryReducerCaller::fail_next`]): the two ways a real call can
/// end in `Err` without the module having refused it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InjectedFault {
    /// The call never reached the module: nothing was applied.
    Unsent,
    /// The module applied the call, but its reply was lost on the way back.
    ReplyLost,
    /// This board refused to send the call: it was not connected, or its rows
    /// were not seeded (`crate::sync::NotConnected`).
    NotConnected,
}

/// The native in-process stand-in for a real SpacetimeDB reducer call.
pub struct MemoryReducerCaller {
    tables: Arc<Mutex<Tables>>,
    rows: Arc<SharedRows>,
    clock: Arc<dyn Clock>,
    /// The identity a real reducer reads off `ctx.sender`. Stamped as
    /// `created_by` on the sub-epics a routed write creates. Empty unless set.
    sender: String,
    /// Whether the identity rules are enforced; see
    /// [`MemoryReducerCaller::with_identity_rules`].
    identity_rules: bool,
    /// Faults queued by [`Self::fail_next`], each consumed by the next call
    /// to the reducer it names.
    faults: Mutex<Vec<(&'static str, InjectedFault)>>,
}

impl MemoryReducerCaller {
    /// `rows` is the SAME `SharedRows` a board's reads run against — pushing
    /// into it here is what `TestBoardReadsShareTheHandlesRows` means. `clock`
    /// supplies every timestamp a real reducer would take from
    /// `ctx.timestamp`.
    pub fn new(rows: Arc<SharedRows>, clock: Arc<dyn Clock>) -> Self {
        Self {
            tables: Arc::new(Mutex::new(Tables::new())),
            rows,
            clock,
            sender: String::new(),
            identity_rules: false,
            faults: Mutex::new(Vec::new()),
        }
    }

    /// Make the next call to `reducer` end in a transport error, `fault`
    /// saying whether the module applied it first. Only the request reducers a
    /// host calls honour it (`claim_dispatch_request`,
    /// `report_dispatch_provisioned`, `report_dispatch_failed`,
    /// `claim_session_request`, `report_session_request_done`,
    /// `report_session_request_failed`, `request_exit_session`,
    /// `report_pr_status`, `report_pr_unreadable`, `register_host`), and the reads
    /// `check_deletable` and `read_archived_task`; queue it twice
    /// to fail two calls.
    pub fn fail_next(&self, reducer: &'static str, fault: InjectedFault) {
        self.faults.lock_unpoisoned().push((reducer, fault));
    }

    /// Whether a fault is still queued for `reducer`: a test's sign that the
    /// call it faults has not been made yet.
    pub fn fault_pending(&self, reducer: &str) -> bool {
        self.faults
            .lock_unpoisoned()
            .iter()
            .any(|(r, _)| *r == reducer)
    }

    /// The first fault queued for `call`, removed from the queue.
    fn take_fault(&self, call: &str) -> Option<InjectedFault> {
        let mut faults = self.faults.lock_unpoisoned();
        faults
            .iter()
            .position(|(r, _)| *r == call)
            .map(|i| faults.remove(i).1)
    }

    /// Run `apply` as `reducer` would, unless a fault is queued for it.
    fn faulted(
        &self,
        reducer: &'static str,
        apply: impl FnOnce() -> Result<ReducerOutcome>,
    ) -> Result<ReducerOutcome> {
        match self.take_fault(reducer) {
            None => apply(),
            Some(InjectedFault::Unsent) => {
                anyhow::bail!("injected transport failure: {reducer} was never sent")
            }
            Some(InjectedFault::NotConnected) => {
                Err(anyhow::Error::new(super::writes::NotConnected(format!(
                    "injected: the shared store is not connected, so {reducer} was not sent"
                ))))
            }
            Some(InjectedFault::ReplyLost) => {
                #[expect(
                    clippy::let_underscore_must_use,
                    reason = "the injected fault replaces the outcome, as a lost reply would"
                )]
                let _ = apply();
                anyhow::bail!("injected transport failure: the reply to {reducer} was lost")
            }
        }
    }

    /// Another user of the SAME store: shares this caller's tables and rows,
    /// writes as `sender`. A fixture's way to have a second person own a row.
    /// Faults are not shared.
    pub fn as_user(&self, sender: impl Into<String>) -> Self {
        Self {
            tables: Arc::clone(&self.tables),
            rows: Arc::clone(&self.rows),
            clock: Arc::clone(&self.clock),
            sender: sender.into(),
            identity_rules: self.identity_rules,
            faults: Mutex::new(Vec::new()),
        }
    }

    /// Name the identity this caller writes as, where a reducer would read
    /// `ctx.sender` — the only place the real module learns who is asking.
    pub fn with_sender(mut self, sender: impl Into<String>) -> Self {
        self.sender = sender.into();
        self
    }

    /// Register `id` in the host registry, owned by `owner` — a fixture's
    /// way to give a host the owner the D11 checks compare its calls
    /// against (`store-split.allium`). Pair it with [`Self::with_sender`].
    pub fn with_registered_host(self, id: impl Into<String>, owner: impl Into<String>) -> Self {
        let id = id.into();
        let row = module::Host {
            id: id.clone(),
            label: String::new(),
            owner: owner.into(),
        };
        self.lock().hosts.insert(id, row.clone());
        self.rows.upsert_host(&row.mirror());
        self
    }

    /// Put a `repo_paths` row in the store as it would stand, bypassing the
    /// host-authority check — a fixture's way to give the store a row another
    /// host saved, or one saved before hosts were recorded (`host == ""`),
    /// which no reducer can create now.
    pub fn seed_repo_path(
        &self,
        path: impl Into<String>,
        host: impl Into<String>,
        github_path: impl Into<String>,
        verify_command: impl Into<String>,
    ) {
        let mut tables = self.lock();
        self.write_repo_path(
            &mut tables,
            module::RepoPath {
                id: 0,
                path: path.into(),
                last_used: self.now(),
                verify_command: verify_command.into(),
                host: host.into(),
                github_path: github_path.into(),
                default_wrap_up_mode: String::new(),
            },
        );
    }

    fn now(&self) -> String {
        stamp(self.clock.now())
    }

    /// A task's raw `owner` column, bypassing `SharedRows`/`crate::models::Task`
    /// (which does not carry this field at all). The one way the conformance
    /// suite can compare `owner` — the field `set_task_epic` mutates natively
    /// on this store — against the real reducer's column, read over SQL there.
    /// `None` if the task does not exist.
    pub fn task_owner(&self, id: i64) -> Option<String> {
        self.lock().tasks.get(&id).map(|t| t.owner.clone())
    }

    /// Make the next generated epic id `id`. The real store's auto-increment
    /// allocates in blocks and can jump (after a restart or republish) while
    /// this store counts by one, so a conformance test aligns the two with the
    /// id the real store returned before it replays a create here.
    pub fn align_next_epic_id(&self, id: i64) {
        self.lock().next_epic_id = id;
    }

    /// As [`Self::align_next_epic_id`], for tasks.
    pub fn align_next_task_id(&self, id: i64) {
        self.lock().next_task_id = id;
    }

    /// As [`Self::align_next_epic_id`], for learnings.
    pub fn align_next_learning_id(&self, id: i64) {
        self.lock().next_learning_id = id;
    }

    /// A caller like this one whose writes reach no board. A reducer body
    /// that can refuse after its first write runs on it, over a copy of the
    /// tables, before it runs for real: the module's rollback leaves nothing
    /// of a refused call behind, and this double has none.
    fn dry_run(&self) -> Self {
        Self {
            tables: Arc::new(Mutex::new(Tables::new())),
            rows: Arc::new(SharedRows::new()),
            clock: self.clock.clone(),
            sender: self.sender.clone(),
            identity_rules: self.identity_rules,
            faults: Mutex::new(Vec::new()),
        }
    }

    /// Run a reducer body that can refuse after its first write on a
    /// [`Self::dry_run`] copy of the tables first, then for real, so a refusal
    /// leaves nothing behind, as the module's rollback does.
    fn whole_or_nothing(
        &self,
        tables: &mut Tables,
        body: impl Fn(&Self, &mut Tables) -> Result<(), String>,
    ) -> ReducerOutcome {
        let dry_run = self.dry_run();
        let mut copy = tables.clone();
        let outcome = body(&dry_run, &mut copy).and_then(|()| body(self, tables));
        match outcome {
            Ok(()) => ReducerOutcome::Applied(vec![]),
            Err(why) => ReducerOutcome::Refused(why),
        }
    }

    /// The module's `validate_actor` over this store's rows.
    fn check_actor(&self, actor: &str) -> Result<(), String> {
        module::validate_actor(&*self.lock(), actor)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Tables> {
        self.tables.lock_unpoisoned()
    }

    /// A row's given id if it brought one, otherwise the next value off
    /// `counter` — mirroring the module's own auto-increment: a nonzero id is
    /// an explicit choice (seeding, a round-trip), and only a zero id asks
    /// this store to generate one.
    fn assign_id(given: i64, counter: &mut i64) -> i64 {
        if given != 0 {
            return given;
        }
        let id = *counter;
        *counter += 1;
        id
    }
}

#[async_trait]
impl ReducerCaller for MemoryReducerCaller {
    async fn create_task(&self, row: bindings::Task, actor: String) -> Result<TaskId> {
        self.apply_create_task(row, actor)
    }

    async fn create_task_signalled(&self, row: bindings::Task, actor: String) -> Result<TaskId> {
        self.apply_create_task_signalled(row, actor)
    }

    async fn set_display_name(&self, name: String) -> Result<ReducerOutcome> {
        self.apply_set_display_name(name)
    }

    async fn mark_task_seen(&self, subscriber: String, task_id: TaskId) -> Result<ReducerOutcome> {
        self.apply_mark_task_seen(subscriber, task_id)
    }

    async fn set_bookmark(
        &self,
        subscriber: String,
        task_id: TaskId,
        bookmarked: bool,
    ) -> Result<ReducerOutcome> {
        self.apply_set_bookmark(subscriber, task_id, bookmarked)
    }

    async fn switch_orchestrator_on(
        &self,
        epic: EpicId,
        host: String,
        start_rule: Option<String>,
        max_parallel: Option<i64>,
    ) -> Result<ReducerOutcome> {
        self.apply_switch_orchestrator_on(epic, host, start_rule, max_parallel)
    }

    async fn change_orchestrator_settings(
        &self,
        epic: EpicId,
        host: String,
        start_rule: Option<String>,
        max_parallel: Option<i64>,
    ) -> Result<ReducerOutcome> {
        self.apply_change_orchestrator_settings(epic, host, start_rule, max_parallel)
    }

    async fn switch_orchestrator_off(&self, epic: EpicId, host: String) -> Result<ReducerOutcome> {
        self.apply_switch_orchestrator_off(epic, host)
    }

    async fn mark_task_ready(
        &self,
        task: TaskId,
        marked_by: String,
        agent_name: String,
    ) -> Result<ReducerOutcome> {
        self.apply_mark_task_ready(task, marked_by, agent_name)
    }

    async fn clear_ready_mark(&self, task: TaskId, actor: String) -> Result<ReducerOutcome> {
        self.apply_clear_ready_mark(task, actor)
    }

    async fn ensure_orchestrator(&self, epic: EpicId, host: String) -> Result<ReducerOutcome> {
        self.apply_ensure_orchestrator(epic, host)
    }

    async fn start_orchestrator_session(
        &self,
        id: i64,
        host: String,
        resumed: bool,
    ) -> Result<ReducerOutcome> {
        self.apply_start_orchestrator_session(id, host, resumed)
    }

    async fn ensure_board_orchestrator(&self, host: String) -> Result<ReducerOutcome> {
        self.apply_ensure_board_orchestrator(host)
    }

    async fn start_board_orchestrator_session(
        &self,
        host: String,
        resumed: bool,
    ) -> Result<ReducerOutcome> {
        self.apply_start_board_orchestrator_session(host, resumed)
    }

    async fn end_board_orchestrator_session(
        &self,
        host: String,
        died: bool,
    ) -> Result<ReducerOutcome> {
        self.apply_end_board_orchestrator_session(host, died)
    }

    async fn open_board_orchestrator(&self, host: String) -> Result<ReducerOutcome> {
        self.apply_open_board_orchestrator(host)
    }

    async fn board_orchestrator_turn_completed(&self, name: String) -> Result<ReducerOutcome> {
        self.apply_board_orchestrator_turn_completed(name)
    }

    async fn raise_board_orchestrator_down_item(&self, host: String) -> Result<ReducerOutcome> {
        self.apply_raise_board_orchestrator_down_item(host)
    }

    async fn raise_board_orchestrator_item(
        &self,
        host: String,
        about: String,
        tried: String,
        options: Vec<crate::models::ItemOption>,
    ) -> Result<ReducerOutcome> {
        self.apply_raise_board_orchestrator_item(host, about, tried, options)
    }

    async fn pass_on_waiting_item(
        &self,
        id: i64,
        host: String,
        reason: String,
    ) -> Result<ReducerOutcome> {
        self.apply_pass_on_waiting_item(id, host, reason)
    }

    async fn board_orchestrator_resolve_item(
        &self,
        id: i64,
        host: String,
    ) -> Result<ReducerOutcome> {
        self.apply_board_orchestrator_resolve_item(id, host)
    }

    async fn triage_wait_ran_out(&self, id: i64, host: String) -> Result<ReducerOutcome> {
        self.apply_triage_wait_ran_out(id, host)
    }

    async fn board_switch_orchestrator_on(
        &self,
        epic_id: i64,
        host: String,
        reason: String,
        limit_full: bool,
    ) -> Result<ReducerOutcome> {
        self.apply_board_switch_orchestrator_on(epic_id, host, reason, limit_full)
    }

    async fn board_switch_orchestrator_off(
        &self,
        epic_id: i64,
        host: String,
        restructure: bool,
        reason: String,
    ) -> Result<ReducerOutcome> {
        self.apply_board_switch_orchestrator_off(epic_id, host, restructure, reason)
    }

    async fn board_restart_orchestrator(&self, id: i64, host: String) -> Result<ReducerOutcome> {
        self.apply_board_restart_orchestrator(id, host)
    }

    async fn board_resolve_down_item(&self, id: i64, host: String) -> Result<ReducerOutcome> {
        self.apply_board_resolve_down_item(id, host)
    }

    async fn orchestrator_request_dispatch(
        &self,
        task: TaskId,
        requester: String,
        name: String,
        reason: String,
    ) -> Result<ReducerOutcome> {
        self.apply_orchestrator_request_dispatch(task, requester, name, reason)
    }

    async fn record_orchestrator_answer(
        &self,
        name: String,
        task: TaskId,
        question: String,
        answer: String,
        reason: String,
    ) -> Result<ReducerOutcome> {
        self.apply_record_orchestrator_answer(name, task, question, answer, reason)
    }

    async fn record_orchestrator_summary(
        &self,
        name: String,
        text: String,
    ) -> Result<ReducerOutcome> {
        self.apply_record_orchestrator_summary(name, text)
    }

    async fn record_orchestrator_trouble(
        &self,
        name: String,
        task: TaskId,
        trouble: String,
        text: String,
    ) -> Result<ReducerOutcome> {
        self.apply_record_orchestrator_trouble(name, task, trouble, text)
    }

    async fn raise_waiting_item(
        &self,
        name: String,
        task: i64,
        about: String,
        tried: String,
        options: Vec<crate::models::ItemOption>,
    ) -> Result<ReducerOutcome> {
        self.apply_raise_waiting_item(name, task, about, tried, options)
    }

    async fn raise_orchestrator_down_item(&self, id: i64, host: String) -> Result<ReducerOutcome> {
        self.apply_raise_orchestrator_down_item(id, host)
    }

    async fn answer_waiting_item(
        &self,
        id: i64,
        option: i64,
        text: String,
        answered_by: String,
        answer_rule: String,
        host: String,
    ) -> Result<ReducerOutcome> {
        self.faulted("answer_waiting_item", || {
            self.apply_answer_waiting_item(id, option, text, answered_by, answer_rule, host)
        })
    }

    async fn resolve_waiting_item(&self, id: i64) -> Result<ReducerOutcome> {
        self.apply_resolve_waiting_item(id)
    }

    async fn write_epic_note(&self, name: String, text: String) -> Result<ReducerOutcome> {
        self.apply_write_epic_note(name, text)
    }

    async fn change_epic_note(
        &self,
        name: String,
        id: i64,
        text: Option<String>,
        done: Option<bool>,
    ) -> Result<ReducerOutcome> {
        self.apply_change_epic_note(name, id, text, done)
    }

    async fn remove_epic_note(&self, name: String, id: i64) -> Result<ReducerOutcome> {
        self.apply_remove_epic_note(name, id)
    }

    async fn end_orchestrator_session(
        &self,
        id: i64,
        host: String,
        died: bool,
    ) -> Result<ReducerOutcome> {
        self.apply_end_orchestrator_session(id, host, died)
    }

    async fn orchestrator_turn_completed(&self, name: String) -> Result<ReducerOutcome> {
        self.apply_orchestrator_turn_completed(name)
    }

    async fn restart_orchestrator(&self, id: i64, host: String) -> Result<ReducerOutcome> {
        self.apply_restart_orchestrator(id, host)
    }

    async fn patch_task(
        &self,
        id: TaskId,
        patch: bindings::TaskPatch,
        actor: String,
    ) -> Result<ReducerOutcome> {
        self.apply_patch_task(id, patch, actor)
    }

    async fn update_task(
        &self,
        id: TaskId,
        epic_id: Option<Option<EpicId>>,
        owner: String,
        host: String,
        patch: bindings::TaskPatch,
        subscriber: String,
        bookmarked: Option<bool>,
        actor: String,
    ) -> Result<ReducerOutcome> {
        self.apply_update_task(
            id,
            epic_id.map(crate::sync::encode::epic_ref),
            owner,
            host,
            patch,
            subscriber,
            bookmarked,
            actor,
        )
    }

    async fn delete_task(&self, id: TaskId) -> Result<ReducerOutcome> {
        self.apply_delete_task(id)
    }

    async fn set_task_epic(
        &self,
        id: TaskId,
        epic_id: Option<EpicId>,
        owner: String,
        actor: String,
    ) -> Result<ReducerOutcome> {
        self.apply_set_task_epic(id, epic_id, owner, actor)
    }

    async fn create_epic(&self, row: bindings::Epic) -> Result<EpicId> {
        self.apply_create_epic(row)
    }

    async fn patch_epic(&self, id: EpicId, patch: bindings::EpicPatch) -> Result<ReducerOutcome> {
        self.apply_patch_epic(id, patch)
    }

    async fn update_epic(&self, id: EpicId, patch: bindings::EpicPatch) -> Result<ReducerOutcome> {
        self.apply_update_epic(id, patch)
    }

    async fn delete_epic(&self, id: EpicId) -> Result<ReducerOutcome> {
        self.apply_delete_epic(id)
    }

    async fn regroup_epic(&self, root: EpicId) -> Result<ReducerOutcome> {
        self.apply_regroup_epic(root)
    }

    async fn flatten_epic(&self, root: EpicId) -> Result<ReducerOutcome> {
        self.apply_flatten_epic(root)
    }

    async fn set_epic_group_by_repo(
        &self,
        id: EpicId,
        group_by_repo: bool,
    ) -> Result<ReducerOutcome> {
        self.apply_set_epic_group_by_repo(id, group_by_repo)
    }

    async fn edit_epic(
        &self,
        id: EpicId,
        patch: bindings::EpicPatch,
        group_by_repo: Option<bool>,
        switch: Option<bindings::SwitchChange>,
    ) -> Result<ReducerOutcome> {
        self.apply_edit_epic(id, patch, group_by_repo, switch)
    }

    async fn batch_delete(
        &self,
        task_ids: Vec<TaskId>,
        epic_ids: Vec<EpicId>,
    ) -> Result<ReducerOutcome> {
        self.apply_batch_delete(task_ids, epic_ids)
    }

    async fn save_repo_path(
        &self,
        path: String,
        last_used: DateTime<Utc>,
        host: String,
        github_path: String,
    ) -> Result<ReducerOutcome> {
        self.apply_save_repo_path(path, last_used, host, github_path)
    }

    async fn adopt_repo_path(&self, path: String, host: String) -> Result<ReducerOutcome> {
        self.apply_adopt_repo_path(path, host)
    }

    async fn delete_repo_path(&self, path: String, host: String) -> Result<ReducerOutcome> {
        self.apply_delete_repo_path(path, host)
    }

    async fn set_verify_command(
        &self,
        path: String,
        host: String,
        command: String,
    ) -> Result<ReducerOutcome> {
        self.apply_set_verify_command(path, host, command)
    }

    async fn set_default_wrap_up_mode(
        &self,
        path: String,
        host: String,
        mode: String,
    ) -> Result<ReducerOutcome> {
        self.apply_set_default_wrap_up_mode(path, host, mode)
    }

    async fn record_base_branch(
        &self,
        repo_path: String,
        branch: String,
        last_used: DateTime<Utc>,
    ) -> Result<ReducerOutcome> {
        self.apply_record_base_branch(repo_path, branch, last_used)
    }

    async fn subscribe_to_epic(
        &self,
        subscriber: String,
        epic_id: EpicId,
    ) -> Result<ReducerOutcome> {
        self.apply_subscribe_to_epic(subscriber, epic_id)
    }

    async fn unsubscribe_from_epic(
        &self,
        subscriber: String,
        epic_id: EpicId,
    ) -> Result<ReducerOutcome> {
        self.apply_unsubscribe_from_epic(subscriber, epic_id)
    }

    async fn save_setting(
        &self,
        host: String,
        key: String,
        value: String,
    ) -> Result<ReducerOutcome> {
        self.apply_save_setting(host, key, value)
    }

    async fn clear_setting(&self, host: String, key: String) -> Result<ReducerOutcome> {
        self.apply_clear_setting(host, key)
    }

    async fn set_managed_feed_settings(
        &self,
        host: String,
        writes: Vec<bindings::SettingWrite>,
    ) -> Result<ReducerOutcome> {
        self.apply_set_managed_feed_settings(host, writes)
    }

    async fn create_learning(&self, row: bindings::Learning) -> Result<LearningId> {
        self.apply_create_learning(row)
    }

    async fn patch_learning(
        &self,
        id: LearningId,
        patch: bindings::LearningPatch,
    ) -> Result<ReducerOutcome> {
        self.apply_patch_learning(id, patch)
    }

    async fn delete_learning(&self, id: LearningId) -> Result<ReducerOutcome> {
        self.apply_delete_learning(id)
    }

    async fn record_learning_retrieval(
        &self,
        task_id: TaskId,
        learning_id: LearningId,
        source: RetrievalSource,
    ) -> Result<ReducerOutcome> {
        self.apply_record_learning_retrieval(task_id, learning_id, source)
    }

    async fn apply_learning_verdicts(
        &self,
        task_id: TaskId,
        verdicts: Vec<(LearningId, LearningVerdict)>,
    ) -> Result<ReducerOutcome> {
        self.apply_apply_learning_verdicts(task_id, verdicts)
    }

    async fn archive_stale_learnings(&self, cutoff: DateTime<Utc>) -> Result<ReducerOutcome> {
        self.apply_archive_stale_learnings(cutoff)
    }

    async fn mark_learnings_sorted(&self, ids: Vec<LearningId>) -> Result<ReducerOutcome> {
        self.apply_mark_learnings_sorted(ids)
    }

    async fn record_usage_event(&self, row: bindings::UsageEvent) -> Result<ReducerOutcome> {
        self.apply_record_usage_event(row)
    }

    async fn own_usage_summary(
        &self,
        category: Option<String>,
        actor: Option<String>,
        since: Option<String>,
        limit: i64,
    ) -> Result<Vec<bindings::UsageSummaryRow>> {
        Ok(self.apply_own_usage_summary(category, actor, since, limit))
    }

    async fn check_deletable(
        &self,
        task_ids: Vec<TaskId>,
        epic_ids: Vec<EpicId>,
    ) -> Result<bindings::DeleteCheck> {
        if self.take_fault("check_deletable").is_some() {
            anyhow::bail!("injected transport failure: check_deletable was never sent");
        }
        Ok(self.apply_check_deletable(task_ids, epic_ids))
    }

    async fn read_archived_task(&self, id: TaskId) -> Result<Option<bindings::ArchivedTask>> {
        if self.take_fault("read_archived_task").is_some() {
            anyhow::bail!("injected transport failure: read_archived_task was never sent");
        }
        Ok(self.apply_read_archived_task(id))
    }

    async fn list_archived_tasks(
        &self,
        epic_id: Option<EpicId>,
        repo_paths: Vec<String>,
    ) -> Result<Vec<bindings::ArchivedTask>> {
        Ok(self.apply_list_archived_tasks(epic_id, repo_paths))
    }

    async fn subagent_start(
        &self,
        task_id: TaskId,
        agent_id: String,
        session_id: String,
        started_at: DateTime<Utc>,
    ) -> Result<i64> {
        self.apply_subagent_start(task_id, agent_id, session_id, started_at)
    }

    async fn subagent_stop(
        &self,
        task_id: TaskId,
        agent_id: String,
        session_id: String,
    ) -> Result<DrainReadBack> {
        self.apply_subagent_stop(task_id, agent_id, session_id)
    }

    async fn subagent_clear(&self, task_id: TaskId) -> Result<DrainReadBack> {
        self.apply_subagent_clear(task_id)
    }

    async fn subagent_clear_and_void_pending_stop(
        &self,
        task_id: TaskId,
    ) -> Result<ReducerOutcome> {
        self.apply_subagent_clear_and_void_pending_stop(task_id)
    }

    async fn try_record_stop(
        &self,
        id: TaskId,
        stop_pending_at: DateTime<Utc>,
        background: crate::models::BackgroundWork,
    ) -> Result<Option<bool>> {
        self.apply_try_record_stop(id, stop_pending_at, background)
    }

    async fn expire_background_wait(&self, id: TaskId) -> Result<ReducerOutcome> {
        self.apply_expire_background_wait(id)
    }

    async fn mark_agent_crashed(
        &self,
        id: TaskId,
        seen: crate::models::WindowSeen,
        actor: String,
    ) -> Result<ReducerOutcome> {
        self.apply_mark_agent_crashed(id, seen, actor)
    }

    async fn release_agent_window(
        &self,
        id: TaskId,
        seen: crate::models::WindowSeen,
        actor: String,
    ) -> Result<ReducerOutcome> {
        self.apply_release_agent_window(id, seen, actor)
    }

    async fn record_pre_tool_use(
        &self,
        id: TaskId,
        sub_status: SubStatus,
        at: DateTime<Utc>,
    ) -> Result<ReducerOutcome> {
        self.apply_record_pre_tool_use(id, sub_status, at)
    }

    async fn record_notification(
        &self,
        id: TaskId,
        mode: NotificationWrite,
        at: DateTime<Utc>,
    ) -> Result<ReducerOutcome> {
        self.apply_record_notification(id, mode, at)
    }

    async fn record_session_state(&self, id: TaskId, busy: bool) -> Result<ReducerOutcome> {
        self.apply_record_session_state(id, busy)
    }

    async fn record_user_prompt_submit(
        &self,
        id: TaskId,
        activity_at: DateTime<Utc>,
        prompt_at: DateTime<Utc>,
    ) -> Result<ReducerOutcome> {
        self.apply_record_user_prompt_submit(id, activity_at, prompt_at)
    }

    async fn mark_pr_learnings_gate_shown(
        &self,
        id: TaskId,
        at: DateTime<Utc>,
    ) -> Result<ReducerOutcome> {
        self.apply_mark_pr_learnings_gate_shown(id, at)
    }

    async fn ingest_feed(
        &self,
        epic_id: EpicId,
        items: Vec<bindings::FeedIngestItem>,
        additive: bool,
        created_by: String,
        host: String,
    ) -> Result<ReducerOutcome> {
        self.apply_ingest_feed(epic_id, items, additive, created_by, host)
    }

    async fn request_feed_refresh(&self, epic: EpicId, host: String) -> Result<ReducerOutcome> {
        self.faulted("request_feed_refresh", || {
            self.apply_request_feed_refresh(epic, host)
        })
    }

    async fn claim_feed_request(&self, id: FeedRequestId, host: String) -> Result<ReducerOutcome> {
        self.faulted("claim_feed_request", || {
            self.apply_claim_feed_request(id, host)
        })
    }

    async fn report_feed_request_done(
        &self,
        id: FeedRequestId,
        reporter: String,
    ) -> Result<ReducerOutcome> {
        self.faulted("report_feed_request_done", || {
            self.apply_report_feed_request_done(id, reporter)
        })
    }

    async fn report_feed_request_failed(
        &self,
        id: FeedRequestId,
        reporter: String,
        reason: String,
    ) -> Result<ReducerOutcome> {
        self.faulted("report_feed_request_failed", || {
            self.apply_report_feed_request_failed(id, reporter, reason)
        })
    }

    async fn ensure_managed_epics(
        &self,
        reviews_command: String,
        reviews_interval_secs: i64,
        cve_command: String,
        cve_interval_secs: i64,
    ) -> Result<ReducerOutcome> {
        self.apply_ensure_managed_epics(
            reviews_command,
            reviews_interval_secs,
            cve_command,
            cve_interval_secs,
        )
    }

    async fn create_work_package(&self, row: bindings::WorkPackage) -> Result<WorkPackageId> {
        self.apply_create_work_package(row)
    }

    async fn create_work_package_with_links(
        &self,
        row: bindings::WorkPackage,
        links: Vec<WorkPackageItem>,
    ) -> Result<WorkPackageId> {
        self.apply_create_work_package_with_links(row, links)
    }

    async fn patch_work_package(
        &self,
        id: WorkPackageId,
        patch: bindings::WorkPackagePatch,
    ) -> Result<ReducerOutcome> {
        self.apply_patch_work_package(id, patch)
    }

    async fn update_work_package_with_links(
        &self,
        id: WorkPackageId,
        patch: bindings::WorkPackagePatch,
        unlink: Vec<WorkPackageItem>,
        link: Vec<WorkPackageItem>,
    ) -> Result<ReducerOutcome> {
        self.apply_update_work_package_with_links(id, patch, unlink, link)
    }

    async fn delete_work_package(&self, id: WorkPackageId) -> Result<ReducerOutcome> {
        self.apply_delete_work_package(id)
    }

    async fn link_work_package_item(
        &self,
        id: WorkPackageId,
        item: WorkPackageItem,
    ) -> Result<ReducerOutcome> {
        self.apply_link_work_package_item(id, item)
    }

    async fn unlink_work_package_item(
        &self,
        id: WorkPackageId,
        item: WorkPackageItem,
    ) -> Result<ReducerOutcome> {
        self.apply_unlink_work_package_item(id, item)
    }

    async fn claim_poll_owner(&self, target: PollScopeId, host: String) -> Result<ReducerOutcome> {
        self.apply_claim_poll_owner(target, host)
    }

    async fn override_poll_owner(
        &self,
        target: PollScopeId,
        host: String,
    ) -> Result<ReducerOutcome> {
        self.apply_override_poll_owner(target, host)
    }

    async fn batch_patch_sub_status(
        &self,
        updates: Vec<(TaskId, SubStatus)>,
        actor: String,
    ) -> Result<ReducerOutcome> {
        self.apply_batch_patch_sub_status(updates, actor)
    }

    async fn register_host(
        &self,
        id: String,
        label: String,
        owner: String,
    ) -> Result<ReducerOutcome> {
        self.faulted("register_host", || {
            self.apply_register_host(id, label, owner)
        })
    }

    async fn request_dispatch(
        &self,
        task: TaskId,
        requester: String,
        origin: String,
        mode: String,
        actor: String,
    ) -> Result<ReducerOutcome> {
        self.apply_request_dispatch(task, requester, origin, mode, actor)
    }

    async fn claim_dispatch_request(
        &self,
        id: DispatchRequestId,
        host: String,
    ) -> Result<ReducerOutcome> {
        self.faulted("claim_dispatch_request", || {
            self.apply_claim_dispatch_request(id, host)
        })
    }

    async fn report_dispatch_provisioned(
        &self,
        id: DispatchRequestId,
        reporter: String,
        worktree: String,
        tmux_window: String,
        reused_worktree: bool,
    ) -> Result<ReducerOutcome> {
        self.faulted("report_dispatch_provisioned", || {
            self.apply_report_dispatch_provisioned(
                id,
                reporter,
                worktree,
                tmux_window,
                reused_worktree,
            )
        })
    }

    async fn report_dispatch_failed(
        &self,
        id: DispatchRequestId,
        reporter: String,
        reason: String,
    ) -> Result<ReducerOutcome> {
        self.faulted("report_dispatch_failed", || {
            self.apply_report_dispatch_failed(id, reporter, reason)
        })
    }

    async fn fail_interrupted_dispatch_requests(&self, host: String) -> Result<ReducerOutcome> {
        self.apply_fail_interrupted_dispatch_requests(host)
    }

    async fn request_wrap_up(
        &self,
        task: TaskId,
        host: String,
        action: String,
    ) -> Result<ReducerOutcome> {
        self.apply_request_wrap_up(task, host, action)
    }

    async fn claim_session_request(
        &self,
        id: SessionRequestId,
        host: String,
    ) -> Result<ReducerOutcome> {
        self.faulted("claim_session_request", || {
            self.apply_claim_session_request(id, host)
        })
    }

    async fn report_session_request_done(
        &self,
        id: SessionRequestId,
        reporter: String,
    ) -> Result<ReducerOutcome> {
        self.faulted("report_session_request_done", || {
            self.apply_report_session_request_done(id, reporter)
        })
    }

    async fn report_session_request_failed(
        &self,
        id: SessionRequestId,
        reporter: String,
        reason: String,
        conflict: bool,
    ) -> Result<ReducerOutcome> {
        self.faulted("report_session_request_failed", || {
            self.apply_report_session_request_failed(id, reporter, reason, conflict)
        })
    }

    async fn report_pr_status(
        &self,
        task: TaskId,
        host: String,
        state: String,
        review_decision: String,
    ) -> Result<ReducerOutcome> {
        self.faulted("report_pr_status", || {
            self.apply_report_pr_status(task, host, state, review_decision)
        })
    }

    async fn report_pr_unreadable(
        &self,
        task: TaskId,
        host: String,
        reason: String,
    ) -> Result<ReducerOutcome> {
        self.faulted("report_pr_unreadable", || {
            self.apply_report_pr_unreadable(task, host, reason)
        })
    }

    async fn request_exit_session(
        &self,
        task: TaskId,
        token: SessionRequestId,
        action: String,
        pr_url: String,
        actor: String,
    ) -> Result<ReducerOutcome> {
        self.faulted("request_exit_session", || {
            self.apply_request_exit_session(task, token, action, pr_url, actor)
        })
    }

    async fn close_task(
        &self,
        task: TaskId,
        host: String,
        actor: String,
    ) -> Result<ReducerOutcome> {
        self.faulted("close_task", || self.apply_close_task(task, host, actor))
    }

    async fn orchestrator_close_task(
        &self,
        task: TaskId,
        host: String,
        name: String,
        reason: String,
    ) -> Result<ReducerOutcome> {
        self.faulted("orchestrator_close_task", || {
            self.apply_orchestrator_close_task(task, host, name, reason)
        })
    }

    async fn fail_interrupted_session_requests(&self, host: String) -> Result<ReducerOutcome> {
        self.apply_fail_interrupted_session_requests(host)
    }
}
