mod board_reads;
#[cfg(any(test, feature = "test-support"))]
mod fixtures;
mod queries;

/// The `settings` keys naming an install's machine identity. Production keeps
/// that identity in `host.json` (`crate::host_file`); these are the names the
/// snapshot code (`src/spacetime/snapshot.rs`) gives the host registry's
/// columns. Spelled inline there instead, a rename would silently match
/// nothing rather than fail to compile.
#[cfg(test)]
pub(crate) use queries::{HOST_ID_KEY, HOST_LABEL_KEY, USER_IDENTITY_KEY};

pub use crate::models::{
    CreateLearningRow, CreateTaskRequest, EpicPatch, LearningFilter, LearningPatch, TaskPatch,
    UsageQuery,
};
pub use crate::sync::{HostStore, IdentityCredentialStore, RowsIncomplete, SubscriptionStore};
pub use board_reads::{read_whole, BoardReads, RowsComplete};

#[cfg(test)]
mod tests;

#[cfg(any(test, feature = "test-support"))]
use anyhow::Context;
use anyhow::Result;
use std::path::Path;
use std::sync::Arc;

use crate::models::{
    Agent, ChangeActor, DispatchMode, DispatchOrigin, DispatchRequest, DispatchRequestId, Epic,
    EpicId, FeedItem, Learning, LearningId, LearningRetrieval, LearningVerdict, NotificationWrite,
    PollScopeId, RetrievalSource, SessionRequest, SessionRequestId, StopOutcome, SubStatus,
    SubagentDrain, Task, TaskId, TmuxWindow, UserPromptOutcome, WorkPackage, WorkPackageId,
    WorkPackageItem, WorkPackageLink, WrapUpMode,
};

// ---------------------------------------------------------------------------
// RemovedFeedTask — a row a feed stale-delete removed
// ---------------------------------------------------------------------------

/// A task row that a feed stale-delete removed and which still owns on-disk or
/// in-tmux state, so the caller has something to tear down. Returned by
/// [`TaskCrud::ingest_feed`].
///
/// Rows with neither a worktree nor a tmux window are deleted just the same but
/// are not reported — there is nothing to clean up for a plain card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemovedFeedTask {
    pub id: TaskId,
    pub repo_path: String,
    pub worktree: Option<String>,
    pub tmux_window: Option<crate::models::TmuxWindow>,
    /// The host that dispatched the task and so holds its worktree and window
    /// (`Task.host`); `None` for a task never dispatched. Only that host can tear
    /// the row down (`docs/invariants.md`, session seam).
    pub host: Option<String>,
}

/// What [`TaskCrud::ingest_feed`] did, as this board sees it afterwards.
///
/// `affected_epics` is the feed epic first, then every epic below it: the
/// module decides which of them it wrote to, and does not say, so the board
/// notifies them all. `removed` is the rows the module deleted that were in
/// this board's view of the subtree, for teardown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedIngestOutcome {
    pub affected_epics: Vec<EpicId>,
    pub removed: Vec<RemovedFeedTask>,
}

// ---------------------------------------------------------------------------
// Sub-traits — focused slices of the database API
// ---------------------------------------------------------------------------

/// One task the store's own rows say stops a delete (`check_deletable`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeleteBlocker {
    /// The epic whose delete the task blocks; `None` when the task itself was
    /// asked to be deleted.
    pub epic: Option<EpicId>,
    pub task_id: TaskId,
    pub title: String,
    pub status: String,
}

/// What the store would refuse of a delete, read from its true rows rather
/// than the board's subscription replica. Empty means the reducers would not
/// refuse it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DeleteCheck {
    pub blockers: Vec<DeleteBlocker>,
    /// A refusal naming no task: an epic subtree this caller cannot fully see,
    /// or one nested too deep to delete.
    pub refusal: Option<String>,
}

/// Read-only task queries, answered from the subscription's in-memory rows.
/// The one read error is a by-key miss on rows that are not complete
/// ([`RowsIncomplete`], `docs/adr/0003-by-key-reads-say-rows-incomplete.md`).
/// Held (via [`TaskReadStore`]) by non-service consumers so
/// a direct task *mutation* from a handler is a compile error — see the
/// "Service layer is the mutation boundary" section of `docs/conventions.md`.
#[async_trait::async_trait]
pub trait TaskRead: Send + Sync {
    /// The task, `Ok(None)` when complete rows hold none, and
    /// [`RowsIncomplete`] for a miss on rows that are not.
    async fn get_task(&self, id: TaskId) -> std::result::Result<Option<Task>, RowsIncomplete>;
    /// Whether a task row exists, without materialising it. For callers whose
    /// only question is existence — typically to honour a `NotFound` contract
    /// before a mutation — where [`get_task`](Self::get_task) would decode every
    /// column and discard the result.
    async fn task_exists(&self, id: TaskId) -> bool;
    /// Why the store's row for `id` does not decode on this board, when the
    /// store holds that task but [`get_task`](Self::get_task) answers `None`
    /// for it (observability.allium: `ReadByIdReportsAnUndecodableTask`).
    async fn get_undecodable_task_reason(&self, id: TaskId) -> Option<String>;
    /// Every row the store delivered that this board cannot decode
    /// (observability.allium: `BulkReadSkipsUndecodableRow`).
    async fn unreadable_rows(&self) -> Vec<crate::models::UnreadableRow>;
    /// How many rows [`Self::unreadable_rows`] lists.
    async fn unreadable_count(&self) -> usize;
    /// Why the `kind` row `key` did not decode, when the board holds one that
    /// did not.
    async fn unreadable_reason(&self, kind: &str, key: &str) -> Option<String>;
    async fn list_all(&self) -> Vec<Task>;
    /// The tasks [`Task::is_live_agent`] accepts and the tasks
    /// [`Task::is_detached`] accepts, each ordered by id — the agent-tree
    /// pane's agents section, read once a second per pane, so it filters
    /// rather than decoding every task ever created.
    async fn list_agent_tasks(&self) -> (Vec<Task>, Vec<Task>);
    async fn find_task_by_plan(&self, plan: &str) -> Option<Task>;
    /// The tasks this board's person has bookmarked (`core.allium:
    /// Bookmark`), ascending. Drives the board's bookmark mark and the MCP
    /// `bookmarked` line and filter.
    async fn bookmarked_task_ids(&self) -> Vec<TaskId>;
    /// `core.allium: ReadyMark`: the ready mark on `id`, if it has one. A
    /// row that does not decode is an error (observability.allium:
    /// `ReadByKeyReportsAnUnreadableOrchestrationRow`).
    async fn ready_mark(&self, id: TaskId) -> Result<Option<crate::models::ReadyMark>>;
    /// The tasks with a ready mark, ascending: the list form's " ready".
    async fn ready_task_ids(&self) -> Vec<TaskId>;
    /// One archived task (`core.allium: ArchivedTask`), asked of the STORE:
    /// the board holds no archived records. `Ok(None)` means never archived;
    /// `Err` means the store could not be asked.
    async fn archived_task(&self, id: TaskId) -> Result<Option<crate::models::ArchivedTask>>;
    /// The archived tasks in `epic_id` (`None` for any) and
    /// `repo_paths` (empty for any), newest archived first.
    async fn archived_tasks(
        &self,
        epic_id: Option<EpicId>,
        repo_paths: &[String],
    ) -> Result<Vec<crate::models::ArchivedTask>>;
}

/// Reading the agent rows the board's subscription holds, current and ended
/// (`agents.allium`). On [`TaskReadStore`]: the board never writes an agent,
/// the module does, inside the claim and the close.
#[async_trait::async_trait]
pub trait AgentRead: Send + Sync {
    /// Every agent, oldest first. What name resolution
    /// (`AgentNameResolvesToTask`) searches, ended agents included.
    async fn list_agents(&self) -> Vec<Agent>;
    /// `current_agent(task)`: the task's one current agent, if any.
    async fn current_agent(&self, task: TaskId) -> Option<Agent>;
}

/// Task mutations, layered on top of the read surface. Reachable only by the
/// service layer (which owns invariants like epic-status recalculation) and by
/// the sanctioned feed subsystem — non-service consumers hold [`TaskReadStore`].
#[async_trait::async_trait]
pub trait TaskCrud: TaskRead {
    /// The delete pre-check (`DeleteTask`, `DeleteEpic`, `BatchDelete`): ask
    /// the STORE, not this board's replica, which of these deletes it would
    /// refuse. An `Err` means the store could not be asked, and the caller
    /// must refuse the delete: only a real answer may let it through.
    async fn check_deletable(
        &self,
        task_ids: &[TaskId],
        epic_ids: &[EpicId],
    ) -> Result<DeleteCheck>;
    /// `actor`, on this and every task write below, is who makes the change
    /// (`tasks.allium: ActorOfAClientWrite`).
    async fn create_task(&self, req: CreateTaskRequest<'_>, actor: &ChangeActor) -> Result<TaskId>;
    /// [`Self::create_task`], marking the task unseen for every known person in
    /// the same transaction
    /// (`mcp-task-tools.allium: SignalMarksTheTaskForEveryone`).
    async fn create_task_signalled(
        &self,
        req: CreateTaskRequest<'_>,
        actor: &ChangeActor,
    ) -> Result<TaskId>;
    async fn delete_task(&self, id: TaskId) -> Result<()>;
    /// `tasks.allium: SeeTaskByLandingOnIt`: a key left this board's cursor on
    /// `id`'s card, so this board's person's unseen mark on it ends. A board
    /// with no settled identity has no marks to end and does nothing.
    async fn mark_task_seen(&self, id: TaskId) -> Result<()>;
    /// `tasks.allium: SetBookmark`: set or remove this board's person's
    /// bookmark on `id`. Refused for a Done task, an unseen one, and on a
    /// board that does not yet know who its person is.
    async fn set_bookmark(&self, id: TaskId, bookmarked: bool) -> Result<()>;
    /// `tasks.allium: MarkTaskReady`. `agent_name` is `Some` exactly for an
    /// agent's mark; the store refuses any other pairing, and a task outside
    /// backlog.
    async fn mark_task_ready(
        &self,
        id: TaskId,
        marked_by: crate::models::ReadyMarker,
        agent_name: Option<&str>,
    ) -> Result<()>;
    /// `tasks.allium: ClearReadyMark`.
    async fn clear_ready_mark(&self, id: TaskId, actor: &ChangeActor) -> Result<()>;
    /// `tasks.allium: BatchDelete`'s atomic counterpart to looping
    /// [`Self::delete_task`]/[`EpicCrud::delete_epic`] once per selected item.
    /// Validates every task and epic against the store's TRUE state and
    /// deletes all of them, or none, together — see
    /// `spacetime/module/src/tasks_epics.rs::batch_delete`. The joint guard
    /// runs in the store because a stale subscription view is what "one
    /// operation, or nothing at all" has to hold up against.
    async fn batch_delete(&self, task_ids: &[TaskId], epic_ids: &[EpicId]) -> Result<()>;
    async fn patch_task(
        &self,
        id: TaskId,
        patch: &TaskPatch<'_>,
        actor: &ChangeActor,
    ) -> Result<()>;
    /// The relink and the patch of one task update as ONE store transaction
    /// (`tasks.allium: UpdateTaskIsOneTransaction`). `epic` is `None` to
    /// leave the epic alone, `Some(None)` to detach onto the caller's board,
    /// `Some(Some(id))` to move. A missing task is an error here, unlike
    /// [`patch_task`](Self::patch_task)'s no-op.
    ///
    /// `bookmarked` is this board's person's own bookmark on the task, written
    /// in the same transaction (`UpdateTaskViaMcp`): a refusal of it, such as a
    /// Done task, leaves the fields unwritten too. `None` leaves it alone.
    async fn update_task(
        &self,
        id: TaskId,
        epic: Option<Option<EpicId>>,
        patch: &TaskPatch<'_>,
        bookmarked: Option<bool>,
        actor: &ChangeActor,
    ) -> Result<()>;
    /// Atomically set `pr_learnings_gate_shown_at` to now if it is currently null.
    /// Returns `true` if this call set it (first `gh pr create` for the task →
    /// caller should block), `false` if it was already set or the task does not
    /// exist (caller should allow the PR).
    async fn mark_pr_learnings_gate_shown(&self, id: TaskId) -> Result<bool>;
    /// Record a live subagent starting for `id`. Rows belonging to any session
    /// other than `session_id` are evicted first (a new `claude` process means
    /// a new session, so stale rows from a dead session are provably dead),
    /// then the `(task_id, agent_id)` row is upserted. Returns the resulting
    /// live count. Replaying the same `(agent_id, session_id)` is idempotent —
    /// it does not double-count.
    async fn subagent_start(
        &self,
        id: TaskId,
        agent_id: &str,
        session_id: &str,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<i64>;
    /// Record a live subagent stopping for `id`. Rows belonging to any session
    /// other than `session_id` are evicted first, then the `(task_id,
    /// agent_id)` row is deleted if present. An `agent_id` that was never
    /// started is a no-op, not an underflow.
    ///
    /// If this is the write that drains the last subagent of a task carrying a
    /// deferred `Stop`, the flip to `Review` is applied **in the same
    /// transaction** and reported in the result. See `HookSubagentStop` in
    /// `docs/specs/agent-health.allium`.
    async fn subagent_stop(
        &self,
        id: TaskId,
        agent_id: &str,
        session_id: &str,
    ) -> Result<SubagentDrain>;
    /// Remove every live-subagent row for `id`, zero `live_subagents`, and — if
    /// that drained a task carrying a deferred `Stop` — apply the flip, all in
    /// one transaction.
    ///
    /// For the draining clear point (`DetachTmux`), which owns that bit itself.
    /// Note the flip's `WHERE` requires a Running task, which is why this is not
    /// an unconditional `stop_pending = 0`: `docs/specs/split-pane.allium`
    /// clears the bit only for a Running task.
    async fn subagent_clear(&self, id: TaskId) -> Result<SubagentDrain>;
    /// [`subagent_clear`](Self::subagent_clear) minus the drain, plus
    /// `stop_pending = 0`, in one transaction. For the three non-draining clear
    /// points — `SessionStart`, crash and dispatch-claim — which void a
    /// deferred Stop rather than apply it, so the bit cannot survive into a
    /// later session and fire a spurious flip. See
    /// `ClearSubagentsOnSessionStart` in `docs/specs/agent-health.allium`.
    async fn subagent_clear_and_void_pending_stop(&self, id: TaskId) -> Result<()>;
    /// Apply the `Stop` hook to `id`, deciding against the row's committed
    /// state rather than a prior read.
    ///
    /// One transaction holding two conditional statements: flip to `Review`
    /// when nothing is live, else defer via `stop_pending`. Because the
    /// predicate is part of each statement, a concurrent hook process cannot
    /// interleave a stale decision — whichever commits second sees the other's
    /// value. See `HookStop` in `docs/specs/agent-health.allium`.
    ///
    /// `now` is when the hook *fired*, not when this write lands. The defer
    /// branch stores it as `stop_pending_at` so
    /// [`record_user_prompt_submit`](Self::record_user_prompt_submit) can order
    /// the two events independently of which write commits first.
    async fn try_record_stop(
        &self,
        id: TaskId,
        now: chrono::DateTime<chrono::Utc>,
        background: crate::models::BackgroundWork,
    ) -> Result<StopOutcome>;
    /// `ExpireBackgroundWait`: ask the store to apply `id`'s deferred Stop if
    /// it has waited on background work for the store's cap, counted from
    /// the Stop and from the latest tool call. The module owns the cap and
    /// decides against committed state; a row that does not qualify is left
    /// alone.
    async fn expire_background_wait(&self, id: TaskId) -> Result<()>;
    /// `DetectCrashedAgent`: `true` when the store crashed `id`, which it
    /// does only while its row is running and its agent holds `seen`'s
    /// window from its launch. The board's copy can be stale.
    async fn mark_agent_crashed(
        &self,
        id: TaskId,
        seen: &crate::models::WindowSeen,
        actor: &ChangeActor,
    ) -> Result<bool>;
    /// `ForgetWindowOfStoppedAgent`: `true` when the store released
    /// `id`'s window, which it does only while its row is not running and its
    /// agent holds `seen`'s window from its launch. The board's copy can be
    /// stale.
    async fn release_agent_window(
        &self,
        id: TaskId,
        seen: &crate::models::WindowSeen,
        actor: &ChangeActor,
    ) -> Result<bool>;
    /// Apply a `PreToolUse`/`PostToolUse` hook to `id`: stamp
    /// `last_pre_tool_use_at` and set `sub_status`, only while the task is
    /// still running.
    ///
    /// The `status = running` guard rides in the statement rather than being
    /// checked against a prior read. A concurrent `Stop` flipping the row to
    /// `Review` between the two would otherwise leave this write producing
    /// `(review, active)`, which the `tasks` CHECK constraint rejects — a loud
    /// error out of a hook process that has no caller to report it to. A row
    /// the guard rejects is a silent no-op. See `HookPreToolUse` in
    /// `docs/specs/agent-health.allium`.
    ///
    /// `sub_status` is still classified from a snapshot by the caller, which
    /// is sound here where it is not for `record_notification`: the value is
    /// re-derived from fresh state by `ClassifyAgentActivity` on the next
    /// tick, so a stale read self-corrects within a tick.
    async fn record_pre_tool_use(
        &self,
        id: TaskId,
        sub_status: SubStatus,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<()>;
    /// Apply a `Notification` hook to `id`, deciding against the row's
    /// committed state rather than a prior read.
    ///
    /// One conditional statement per [`NotificationWrite`] variant, each
    /// carrying its own predicate — `status = running` for all of them, plus
    /// `live_subagents = 0` for
    /// [`RaiseIfNoOwnWorkLive`](NotificationWrite::RaiseIfNoOwnWorkLive). The
    /// count is never read into the process first: every Claude Code hook is
    /// its own OS process, so a count read beforehand can already be stale by
    /// the time the write lands, and this is the same argument
    /// [`try_record_stop`](Self::try_record_stop) makes for the identical two
    /// counters.
    ///
    /// A row the predicate rejects — a task no longer running, or one whose
    /// own background work is still live — is a silent no-op, not an error:
    /// the hook observed a state that has since moved on. See
    /// `HookNotification` in `docs/specs/agent-health.allium`.
    async fn record_notification(
        &self,
        id: TaskId,
        write: NotificationWrite,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<()>;
    /// Record the session's busy flag on `id`'s current agent. A task that is
    /// not running writes nothing. See `HookSessionState` in
    /// `docs/specs/agent-health.allium`.
    async fn record_session_state(&self, id: TaskId, busy: bool) -> Result<()>;
    /// Apply the `UserPromptSubmit` hook to `id`: resume a `Review` task to
    /// `Running`, or refresh an already-`Running` one, and void the deferred
    /// `Stop` the human's prompt supersedes.
    ///
    /// One transaction, and the `stop_pending` clear is **conditional**: only a
    /// Stop that fired before `now` is voided, because one that fired after
    /// belongs to the turn this prompt started and no drain could re-create it.
    /// `HookUserPromptSubmit` in `docs/specs/agent-health.allium` carries the
    /// full argument.
    async fn record_user_prompt_submit(
        &self,
        id: TaskId,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<UserPromptOutcome>;
    /// Post one parsed feed emission to the store (`feeds.allium:
    /// IngestFeedEmission`). The three slices are co-indexed.
    /// The module alone decides what the items do: the strategy from the epic's
    /// own `feed_role` and `group_by_repo`, routing, sub-epics, grouping,
    /// upsert, the stale delete and the status recalculation.
    ///
    /// `additive` says the emission may not remove anything (degraded, or an
    /// append-only epic). The returned outcome is read from this board's own
    /// view before and after the call — see [`FeedIngestOutcome`].
    async fn ingest_feed(
        &self,
        epic_id: EpicId,
        items: &[FeedItem],
        repo_paths: &[String],
        base_branches: &[String],
        additive: bool,
    ) -> Result<FeedIngestOutcome>;
    /// Atomically update `sub_status` for multiple tasks in a single transaction.
    /// Used by the tick to batch all per-task reclassifications into one DB round-trip.
    async fn batch_patch_sub_status(
        &self,
        updates: &[(TaskId, SubStatus)],
        actor: &ChangeActor,
    ) -> Result<()>;
}

// ---------------------------------------------------------------------------
// Dispatch requests (`store-split.allium: DispatchRequest`)
// ---------------------------------------------------------------------------

/// What [`DispatchRequestStore::request_dispatch`] answered. A refusal is an
/// ORDINARY answer, not an error (`store-split.allium: RequestDispatch`): it
/// is how a caller learns another entry point claimed the task first, that
/// its worktree is on another machine, that an open request already
/// exists, or that the task's orchestrated epic runs its limit, and it wrote
/// nothing. A store that could not be reached is the
/// `Err` of the enclosing `Result` instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RequestDispatchAnswer {
    /// The task is claimed and a `requested` row naming this host exists.
    Requested(DispatchRequestId),
    /// The module's reason, verbatim.
    Refused(String),
}

/// Reading this host's dispatch request rows — the ones its subscription
/// holds (`sync.allium: SubscribeToThisHostsDispatchRequests`), in every
/// state. On [`TaskReadStore`] so a read-only handle can follow a request's
/// outcome; the writes are on [`DispatchRequestStore`], behind the mutation
/// boundary.
#[async_trait::async_trait]
pub trait DispatchRequestRead: Send + Sync {
    /// An error when the board holds the row but cannot decode it
    /// (observability.allium: `ReadByIdReportsAnUnreadableRequestRow`).
    async fn dispatch_request(&self, id: DispatchRequestId) -> Result<Option<DispatchRequest>>;
    /// Every row this host's subscription holds, oldest first.
    async fn dispatch_requests(&self) -> Vec<DispatchRequest>;
    /// `task`'s most recent request this subscription holds, if any — the
    /// row `task_search`'s `[Dispatch request]` line shows.
    /// An error when the newest one is held but cannot be decoded.
    async fn latest_dispatch_request_for_task(
        &self,
        task: TaskId,
    ) -> Result<Option<DispatchRequest>>;
    /// Fires whenever the subscribed rows move — a request row among them.
    /// What a caller WAITING on a request's outcome waits on (`task_dispatch`,
    /// `mcp-task-tools.allium: DispatchTaskViaMcp`), so the wait is a signal,
    /// never a poll. Subscribe before reading the row, then re-read on each
    /// wake.
    fn dispatch_request_changes(&self) -> tokio::sync::watch::Receiver<u64>;
    /// The identity this connection writes as — what the store stamps as
    /// `requested_by` on this board's own requests, and so the only
    /// requester whose rows this host serves (`store-split.allium`, D11).
    /// `None` before an identity has settled.
    async fn own_identity(&self) -> Option<String>;
}

/// The dispatch request reducers (`store-split.allium`: `RequestDispatch` and
/// the host rules after it). Every call names THIS host — the requester and
/// the reporter are always the machine the handle was built for — so a
/// caller cannot ask on another machine's behalf.
///
/// A request claims its task, so this is a task mutation: reachable from the
/// service layer, not from a read-only handle.
#[async_trait::async_trait]
pub trait DispatchRequestStore: DispatchRequestRead {
    /// `RequestDispatch`. `mode` `None` lets the module derive it (D3).
    async fn request_dispatch(
        &self,
        task: TaskId,
        origin: DispatchOrigin,
        mode: Option<DispatchMode>,
        actor: &ChangeActor,
    ) -> Result<RequestDispatchAnswer>;
    /// `orchestrators.allium: OrchestratorStartsATask`: `RequestDispatch` for
    /// orchestrator `name`, with its reason written as the epic's log entry
    /// in the same transaction.
    async fn request_orchestrated_dispatch(
        &self,
        task: TaskId,
        name: &str,
        reason: &str,
    ) -> Result<RequestDispatchAnswer>;
    /// `HostClaimsDispatch`. `false` is a refused claim — another board, or
    /// a redelivery, got it — and the caller provisions nothing.
    async fn claim_dispatch_request(&self, id: DispatchRequestId) -> Result<bool>;
    /// `HostReportsDispatched`. `false` is a refused report: the row failed
    /// under this host (the backstop, or the task's deletion), or its
    /// deadline passed first, and the caller owes the teardown of what it
    /// made. `reused_worktree` is provisioning's own answer, recorded on the
    /// row.
    async fn report_dispatch_provisioned(
        &self,
        id: DispatchRequestId,
        worktree: &str,
        tmux_window: &TmuxWindow,
        reused_worktree: bool,
    ) -> Result<bool>;
    /// `HostReportsDispatchFailed`. `false` when the row had already finished.
    async fn report_dispatch_failed(&self, id: DispatchRequestId, reason: &str) -> Result<bool>;
    /// `HostRestartFailsInterrupted`: fail this host's provisioning rows.
    async fn fail_interrupted_dispatch_requests(&self) -> Result<()>;

    /// Give `task` a current agent, as the dispatch claim does
    /// (`agents.allium: StartAgentOnFreshLaunch`), without the claim: the way
    /// a test sets up a task whose session holds a window or hook facts. Since
    /// agents A4 those facts live on the agent, so a patch that sets one needs
    /// an agent to land on. Only an in-memory handle has one to give.
    #[cfg(any(test, feature = "test-support"))]
    fn give_agent(&self, task: TaskId);
}

// ---------------------------------------------------------------------------
// Session requests (`store-split.allium: SessionRequest`)
// ---------------------------------------------------------------------------

/// What [`SessionRequestStore::request_wrap_up`] and
/// [`SessionRequestStore::request_exit_session`] answered. A refusal is an
/// ORDINARY answer, not an error (`store-split.allium: RequestWrapUp`,
/// `RequestExitSession`): it carries the module's reason, verbatim, and wrote
/// nothing. A store that could not be reached — or a call that got no answer,
/// which may or may not have landed — is the `Err` of the enclosing `Result`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionRequestAnswer {
    /// The row exists: a wrap_up row (its id is the exit token once done) or the
    /// exit_session row the close wrote.
    Requested(SessionRequestId),
    /// The module's reason, verbatim.
    Refused(String),
}

/// Reading this host's session request rows — the ones its subscription holds
/// (`sync.allium: SubscribeToThisHostsSessionRequests`), in every state. On
/// [`TaskReadStore`] so a read-only handle can follow a request's outcome; the
/// writes are on [`SessionRequestStore`].
#[async_trait::async_trait]
pub trait SessionRequestRead: Send + Sync {
    /// An error when the board holds the row but cannot decode it.
    async fn session_request(&self, id: SessionRequestId) -> Result<Option<SessionRequest>>;
    /// Every row this host's subscription holds, oldest first.
    async fn session_requests(&self) -> Vec<SessionRequest>;
    /// Fires whenever the subscribed rows move — a session row among them. What
    /// a caller WAITING on a row's outcome waits on (`session_wrap-up`,
    /// `mcp-task-tools.allium: WrapUpViaMcp`), so the wait is a signal, never a
    /// poll. Subscribe before writing, then re-read on each wake.
    fn session_request_changes(&self) -> tokio::sync::watch::Receiver<u64>;
}

/// The session request reducers (`store-split.allium`: `RequestWrapUp` and the
/// host rules after it). Every call but `request_exit_session` names THIS
/// host, so a caller cannot ask or report on another machine's behalf;
/// `request_exit_session` names none, because the module judges it by the
/// session's token.
///
/// A close rewrites its task, so this is a task mutation: reachable from the
/// service layer, not from a read-only handle.
#[async_trait::async_trait]
pub trait SessionRequestStore: SessionRequestRead {
    /// `RequestWrapUp`. `done` and `pr` are answered with a row already done.
    async fn request_wrap_up(
        &self,
        task: TaskId,
        action: WrapUpMode,
    ) -> Result<SessionRequestAnswer>;
    /// `RequestExitSession`: the token check, the close and the exit_session
    /// row, in one module transaction. `pr_url` is only read for
    /// the `pr` action.
    async fn request_exit_session(
        &self,
        task: TaskId,
        token: SessionRequestId,
        action: WrapUpMode,
        pr_url: Option<&str>,
        actor: &ChangeActor,
    ) -> Result<SessionRequestAnswer>;
    /// `RequestCloseTask` (`task_update`'s done path): the module applies the
    /// Done close in one transaction and, when there is host work on this
    /// host, writes a `close` row for the board to serve. A refusal is an
    /// `Err`, as is a call that got no answer; either way nothing is known to
    /// have landed.
    async fn close_task(&self, task: TaskId, actor: &ChangeActor) -> Result<()>;
    /// `orchestrators.allium: OrchestratorClosesATask`: [`Self::close_task`]
    /// for orchestrator `name`, with its reason written as the epic's
    /// `closed_task` log entry in the same transaction. A refusal (a task
    /// outside its epic, a blank reason) is an `Err` carrying the store's
    /// reason.
    async fn close_orchestrated_task(&self, task: TaskId, name: &str, reason: &str) -> Result<()>;
    /// `HostClaimsSessionRequest`. `false` is a refused claim — another board,
    /// a redelivery or the deadline got there first — and the caller does
    /// nothing.
    async fn claim_session_request(&self, id: SessionRequestId) -> Result<bool>;
    /// `HostReportsSessionRequestDone`. `false` is a refused report: the row
    /// failed under this host, or a rebase finished past its deadline.
    async fn report_session_request_done(&self, id: SessionRequestId) -> Result<bool>;
    /// `HostReportsSessionRequestFailed`. `conflict` is true only for a genuine
    /// rebase conflict; the module then sets the Conflict sub_status. `false`
    /// when the row had already finished.
    async fn report_session_request_failed(
        &self,
        id: SessionRequestId,
        reason: &str,
        conflict: bool,
    ) -> Result<bool>;
    /// `HostRestartFailsInterruptedSessionRequests`: fail this host's running
    /// rows.
    async fn fail_interrupted_session_requests(&self) -> Result<()>;
}

/// What [`FeedRequestStore::request_feed_refresh`] answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FeedRefreshAnswer {
    /// A refresh request for the epic is open for the poll owner: one this call
    /// wrote, or one already there.
    Requested,
    /// The module's reason, verbatim: no poll owner yet, this host is the owner,
    /// or the owner belongs to another person.
    Refused(String),
}

/// The feed request reducers (`store-split.allium: FeedRequest`). Every call
/// names THIS host, so a caller cannot ask or report on another machine's
/// behalf. The reads are the rows this host's subscription holds, in every
/// state.
#[async_trait::async_trait]
pub trait FeedRequestStore: Send + Sync {
    /// Every feed request row on this host, oldest first.
    async fn feed_requests(&self) -> Vec<crate::models::FeedRequest>;
    /// `RequestFeedRefresh`: ask the epic's poll owner to run one cycle.
    async fn request_feed_refresh(&self, epic: EpicId) -> Result<FeedRefreshAnswer>;
    /// `HostClaimsFeedRequest`. `false` is a refused claim.
    async fn claim_feed_request(&self, id: crate::models::FeedRequestId) -> Result<bool>;
    /// `HostReportsFeedRequestDone`. `false` is a refused report.
    async fn report_feed_request_done(&self, id: crate::models::FeedRequestId) -> Result<bool>;
    /// `HostReportsFeedRequestFailed`. `false` is a refused report.
    async fn report_feed_request_failed(
        &self,
        id: crate::models::FeedRequestId,
        reason: &str,
    ) -> Result<bool>;
}

/// PR state (`pr-workflow.allium`: `ReportPrStatus`, `ReportPrUnreadable`). The host
/// runs `gh` and posts what it read; the module writes the task. Every call
/// names THIS host. A task write, so reachable from the service layer only.
#[async_trait::async_trait]
pub trait PrStatusStore: Send + Sync {
    /// `ReportPrStatus`: the raw `state` and `reviewDecision` strings. `false`
    /// is a refusal (a string the module does not know), logged.
    async fn report_pr_status(
        &self,
        task: TaskId,
        state: &str,
        review_decision: &str,
    ) -> Result<bool>;
    /// `ReportPrUnreadable`: the host gave up on the task's PR.
    async fn report_pr_unreadable(&self, task: TaskId, reason: &str) -> Result<bool>;
}

/// Poll ownership (Phase 7): `core.allium: PollOwner`.
///
/// **Deliberately not on [`TaskCrud`].** Claiming or reassigning a
/// `PollOwner` row touches no `Task`/`Epic` row at all, so it does not belong
/// behind the task/epic mutation seal — a PR-poll tick handler (not a
/// sanctioned direct-mutation consumer; see the mutation-boundary section of
/// `docs/conventions.md`) needs to reach it through the plain read-only
/// `TaskReadStore` handle every general handler already holds, the same way
/// [`HostStore`] and [`RepoConfigStore`] do for their own non-CRUD writes.
#[async_trait::async_trait]
pub trait PollOwnershipStore: Send + Sync {
    /// Fill an absent claim. `claim_poll_owner` fills an absent row,
    /// `override_poll_owner` unconditionally reassigns an existing one. One
    /// method per operation rather than one per scope — `PollScopeId` already
    /// carries the type-safe task/epic distinction, so a second split here
    /// would only be the same fork twice.
    async fn claim_poll_owner(&self, target: PollScopeId) -> Result<()>;
    async fn override_poll_owner(&self, target: PollScopeId) -> Result<()>;
}

/// Whether `error` is a by-key miss on incomplete rows ([`RowsIncomplete`]).
pub fn is_rows_incomplete(error: &anyhow::Error) -> bool {
    error.downcast_ref::<RowsIncomplete>().is_some()
}

/// This host's orchestrator of the epic whose switch covers `epic`. None
/// only from complete rows; a switch this board cannot decode is an error.
pub async fn covering_orchestrator_on(
    db: &dyn TaskReadStore,
    epic: EpicId,
    host: &str,
) -> Result<Option<crate::models::Orchestrator>> {
    let Some((covering, _)) = covering(db, Some(epic)).await? else {
        return Ok(None);
    };
    let (orchestrators, complete) = read_whole(db, db.list_orchestrators()).await;
    match orchestrators
        .into_iter()
        .find(|o| o.epic_id == covering.id && o.host == host)
    {
        Some(o) => Ok(Some(o)),
        None if complete => Ok(None),
        None => Err(RowsIncomplete.into()),
    }
}

/// How far up an epic chain [`covering`] climbs before it gives up on a
/// chain that does not end.
const MAX_CHAIN: usize = 64;

/// `orchestrators.allium`'s `covering(epic)`: the switch on `epic` or on its
/// nearest ancestor that has one, with that epic. Finding none says so only
/// from complete rows; otherwise it is a [`RowsIncomplete`] error.
pub async fn covering(
    db: &dyn TaskReadStore,
    epic: Option<EpicId>,
) -> Result<Option<(crate::models::Epic, crate::models::EpicOrchestration)>> {
    match read_whole(db, covering_walk(db, epic)).await {
        (Ok(None), false) => Err(RowsIncomplete.into()),
        (found, _) => found,
    }
}

async fn covering_walk(
    db: &dyn TaskReadStore,
    epic: Option<EpicId>,
) -> Result<Option<(crate::models::Epic, crate::models::EpicOrchestration)>> {
    let mut next = epic;
    for _ in 0..MAX_CHAIN {
        let Some(id) = next else {
            return Ok(None);
        };
        let Some(found) = db.get_epic(id).await? else {
            let key = id.0.to_string();
            if let Some(reason) = db
                .unreadable_reason(crate::models::row_kind::EPIC, &key)
                .await
            {
                anyhow::bail!(crate::models::cannot_decode(format!("epic {key}"), reason));
            }
            return Ok(None);
        };
        if let Some(on) = db.epic_orchestration(found.id).await? {
            return Ok(Some((found, on)));
        }
        next = found.parent_epic_id;
    }
    Ok(None)
}

/// A switch an epic move turns off: the epic above with its machine's
/// switch, and the switched-off epic with its title.
pub type SwitchedOff = (EpicId, EpicId, String);

/// `epics.allium: ReparentingKeepsOneOrchestratorOnAPath`, read before the
/// move: every machine's switch in the moved subtree (`epic` included) whose
/// machine also has one on `new_parent` or above it. Finding none says so
/// only from complete rows; otherwise it is a [`RowsIncomplete`] error.
pub async fn switches_a_move_turns_off(
    db: &dyn TaskReadStore,
    epic: EpicId,
    new_parent: Option<EpicId>,
) -> Result<Vec<SwitchedOff>> {
    let Some(new_parent) = new_parent else {
        return Ok(Vec::new());
    };
    let ((epics, switches), complete) = read_whole(db, async {
        tokio::join!(db.list_epics(), db.list_epic_orchestrations())
    })
    .await;
    let on: std::collections::HashSet<(EpicId, &str)> = switches
        .iter()
        .map(|s| (s.epic_id, s.host.as_str()))
        .collect();
    let chain = crate::models::epic_path(new_parent, &epics);
    let titles: std::collections::HashMap<EpicId, &str> =
        epics.iter().map(|e| (e.id, e.title.as_str())).collect();
    let subtree = crate::models::descendant_epic_ids(epic, &epics);
    let mut off: Vec<SwitchedOff> = switches
        .iter()
        .filter(|s| subtree.contains(&s.epic_id))
        .filter_map(|s| {
            let above = chain
                .iter()
                .rev()
                .find(|a| on.contains(&(**a, s.host.as_str())))?;
            let title = titles.get(&s.epic_id).copied().unwrap_or_default();
            Some((*above, s.epic_id, title.to_string()))
        })
        .collect();
    if off.is_empty() && !complete {
        return Err(RowsIncomplete.into());
    }
    off.sort_unstable();
    off.dedup();
    Ok(off)
}

/// What a move says about the switches it turned off, one line each, in the
/// words both the board and `epic_update` use.
pub fn switched_off_lines(off: &[SwitchedOff]) -> Vec<String> {
    off.iter()
        .map(|(above, id, title)| {
            format!(
                "Switched off the orchestrator of epic {} ({title}): epic {} above it has one.",
                id.0, above.0
            )
        })
        .collect()
}

/// [`OrchestratorStore::orchestrator_tick_reads`].
pub enum OrchestratorTickReads {
    /// The rows are not a whole applied subscription (`sync.allium:
    /// board_rows_complete`): an outage, a reconnect or a seed under way.
    Incomplete,
    /// Rows of a kind the tick reads that this board cannot decode.
    Held(Vec<crate::models::UnreadableRow>),
    Ready(Box<OrchestratorTickInputs>),
}

pub struct OrchestratorTickInputs {
    pub orchestrations: Vec<crate::models::EpicOrchestration>,
    pub orchestrators: Vec<crate::models::Orchestrator>,
    pub epics: Vec<crate::models::Epic>,
    pub tasks: Vec<Task>,
    /// This board's saved hide-list (`HIDDEN_EPICS_KEY`).
    pub hidden_epics: Option<String>,
    pub items: Vec<crate::models::WaitingItem>,
    pub ready: std::collections::HashSet<crate::models::TaskId>,
    /// The changes of `tasks`.
    pub changes: Vec<crate::models::TaskChange>,
    /// The log, by epic, each oldest first.
    pub log:
        std::collections::BTreeMap<crate::models::EpicId, Vec<crate::models::OrchestratorLogEntry>>,
    pub requests: Vec<crate::models::DispatchRequest>,
    /// This machine's board orchestrator, before its first tick none.
    pub board_orchestrator: Option<crate::models::BoardOrchestrator>,
}

/// An orchestrated epic's orchestrator on each machine (`core.allium:
/// Orchestrator`). Its rows touch no task or epic, so, like
/// [`PollOwnershipStore`], the reads and the writes sit together on the
/// handle the board's orchestrator runner, the hook endpoint and the MCP name
/// resolver already hold. Every rule is the store's (`orchestrator.rs` in the
/// module); a refusal comes back as an error.
#[async_trait::async_trait]
pub trait OrchestratorStore: Send + Sync {
    /// Every orchestrator this board's subscription holds, every machine's.
    /// A row that does not decode is left out, and listed by
    /// [`TaskRead::unreadable_rows`].
    async fn list_orchestrators(&self) -> Vec<crate::models::Orchestrator>;
    /// What `BoardRunsItsOrchestrators` reads, from one moment of the
    /// board's rows, so no row changes between its parts.
    async fn orchestrator_tick_reads(&self) -> OrchestratorTickReads;
    /// Every orchestrator row's name and epic, read raw, so a name resolves
    /// to its orchestrator even when the rest of its row cannot be decoded.
    async fn orchestrator_names(&self) -> Vec<(String, EpicId)>;
    /// The orchestrator that holds `name`, if this board holds it; an error
    /// when it holds that row but cannot decode it, and a [`RowsIncomplete`]
    /// error for a miss on rows that are not complete.
    async fn orchestrator_named(&self, name: &str) -> Result<Option<crate::models::Orchestrator>>;
    /// `BoardRunsItsOrchestrators`'s create, once per epic and host.
    async fn ensure_orchestrator(&self, epic: EpicId, host: &str) -> Result<()>;
    /// `StartOrchestratorSession`. `resumed`: the board continues the
    /// conversation it last held for the epic.
    async fn start_orchestrator_session(&self, id: i64, host: &str, resumed: bool) -> Result<()>;
    /// This machine's board orchestrator (`core.allium: BoardOrchestrator`),
    /// `None` before its first tick; an error when this board holds the row
    /// but cannot decode it.
    async fn board_orchestrator_here(&self) -> Result<Option<crate::models::BoardOrchestrator>>;
    /// The board orchestrator that holds `name`, if this board holds it.
    async fn board_orchestrator_named(
        &self,
        name: &str,
    ) -> Result<Option<crate::models::BoardOrchestrator>>;
    /// This machine's board log, oldest first (`core.allium: BoardLogEntry`).
    async fn board_log_here(&self) -> Vec<crate::models::BoardLogEntry>;
    /// `BoardRunsItsBoardOrchestrator`'s create, once per host.
    async fn ensure_board_orchestrator(&self) -> Result<()>;
    /// `StartBoardOrchestratorSession` on this machine.
    async fn start_board_orchestrator_session(&self, resumed: bool) -> Result<()>;
    /// `EndBoardOrchestratorSession` (`died` false) and
    /// `BoardOrchestratorWindowGone` (`died` true) on this machine.
    async fn end_board_orchestrator_session(&self, died: bool) -> Result<()>;
    /// `OperatorOpensTheBoardOrchestrator` on this machine.
    async fn open_board_orchestrator(&self) -> Result<()>;
    /// `BoardOrchestratorTurnClearsTheRestartFlag`.
    async fn board_orchestrator_turn_completed(&self, name: &str) -> Result<()>;
    /// `BoardOrchestratorThatKeepsDyingWaitsForTheOperator` on this machine.
    async fn raise_board_orchestrator_down_item(&self) -> Result<()>;
    /// `BoardOrchestratorSwitchesOn` on this machine. `limit_full`: the
    /// board found `slots_taken` at the limit, so the store raises the
    /// limit-full item instead.
    async fn board_switch_orchestrator_on(
        &self,
        epic: EpicId,
        reason: &str,
        limit_full: bool,
    ) -> Result<()>;
    /// `BoardOrchestratorSwitchesOff` on this machine.
    async fn board_switch_orchestrator_off(
        &self,
        epic: EpicId,
        restructure: bool,
        reason: &str,
    ) -> Result<()>;
    /// `BoardOrchestratorRestartsAnOrchestrator`.
    async fn board_restart_orchestrator(&self, id: i64) -> Result<()>;
    /// `BoardOrchestratorResolvesTheDownItem`.
    async fn board_resolve_down_item(&self, id: i64) -> Result<()>;
    /// This machine's log of `epic`, oldest first (`core.allium:
    /// OrchestratorLogEntry`; `orchestrators.allium`, O20).
    async fn orchestrator_log_of_epic(
        &self,
        epic: EpicId,
    ) -> Vec<crate::models::OrchestratorLogEntry>;
    /// Every machine's log of `epic` this board holds, oldest first: for
    /// the curation hold, which any machine's summary ends
    /// (`learnings.allium`, Curation).
    async fn orchestrator_log_of_epic_on_every_machine(
        &self,
        epic: EpicId,
    ) -> Vec<crate::models::OrchestratorLogEntry>;
    /// This machine's log entries that name `task`, oldest first.
    async fn orchestrator_log_of_task(
        &self,
        task: TaskId,
    ) -> Vec<crate::models::OrchestratorLogEntry>;
    /// The changes this board holds of `tasks`, oldest first (`core.allium:
    /// TaskChange`).
    async fn task_changes_of(&self, tasks: &[TaskId]) -> Vec<crate::models::TaskChange>;
    /// This machine's epic notes (`core.allium: EpicNote`; O20).
    async fn list_epic_notes(&self) -> Vec<crate::models::EpicNote>;
    /// This machine's waiting items, open or resolved (`core.allium:
    /// WaitingItem`; O20).
    async fn list_waiting_items(&self) -> Vec<crate::models::WaitingItem>;
    /// `OrchestratorAnswersAnAgent`, for orchestrator `name`.
    async fn record_orchestrator_answer(
        &self,
        name: &str,
        task: TaskId,
        question: &str,
        answer: &str,
        reason: &str,
    ) -> Result<()>;
    /// `OrchestratorRecordsATroubleAction`, for orchestrator `name`.
    async fn record_orchestrator_trouble(
        &self,
        name: &str,
        task: TaskId,
        trouble: &str,
        text: &str,
    ) -> Result<()>;
    /// `OrchestratorRecordsItsSummary`, for orchestrator `name`.
    async fn record_orchestrator_summary(&self, name: &str, text: &str) -> Result<()>;
    /// `OrchestratorPassesOnToTheOperator`, for orchestrator `name`: the new
    /// item's id. `None` is the epic as a whole.
    async fn raise_waiting_item(
        &self,
        name: &str,
        task: Option<TaskId>,
        about: &str,
        tried: &str,
        options: &[crate::models::ItemOption],
    ) -> Result<i64>;
    /// `OrchestratorThatKeepsDyingWaitsForTheOperator`.
    async fn raise_orchestrator_down_item(&self, id: i64, host: &str) -> Result<()>;
    /// `OperatorAnswersAWaitingItem`: `option` counts from 1.
    async fn answer_waiting_item(
        &self,
        id: i64,
        option: Option<u32>,
        text: Option<&str>,
    ) -> Result<()>;
    /// `WaitingItemResolved`.
    async fn resolve_waiting_item(&self, id: i64) -> Result<()>;
    /// `OperatorAnswersAWaitingItem` by `by` for this machine: the board
    /// orchestrator's answer with its `rule`, or the operator's answer in its
    /// dialog (`board-orchestrator.allium: BoardOrchestratorAnswersAnItem`,
    /// `BoardOrchestratorRecordsADialogAnswer`).
    async fn answer_waiting_item_as(
        &self,
        id: i64,
        option: Option<u32>,
        text: Option<&str>,
        by: crate::models::AnsweredBy,
        rule: Option<&str>,
    ) -> Result<()>;
    /// `BoardOrchestratorPassesOn` on this machine.
    async fn pass_on_waiting_item(&self, id: i64, reason: &str) -> Result<()>;
    /// `BoardOrchestratorRaisesItsOwnItem` on this machine: the new item's id.
    async fn raise_board_orchestrator_item(
        &self,
        about: &str,
        tried: &str,
        options: &[crate::models::ItemOption],
    ) -> Result<i64>;
    /// `BoardOrchestratorResolvesItsOwnItem` on this machine.
    async fn board_orchestrator_resolve_item(&self, id: i64) -> Result<()>;
    /// `TriageWaitRunsOut` on this machine.
    async fn triage_wait_ran_out(&self, id: i64) -> Result<()>;
    /// `WriteEpicNote`, for orchestrator `name`: the new note's id.
    async fn write_epic_note(&self, name: &str, text: &str) -> Result<i64>;
    /// `ChangeEpicNote`, for orchestrator `name`.
    async fn change_epic_note(
        &self,
        name: &str,
        id: i64,
        text: Option<&str>,
        done: Option<bool>,
    ) -> Result<()>;
    /// `RemoveEpicNote`, for orchestrator `name`.
    async fn remove_epic_note(&self, name: &str, id: i64) -> Result<()>;
    /// `EndOrchestratorSession` (`died` false) and `OrchestratorWindowGone`
    /// (`died` true).
    async fn end_orchestrator_session(&self, id: i64, host: &str, died: bool) -> Result<()>;
    /// `OrchestratorTurnClearsTheRestartFlag`.
    async fn orchestrator_turn_completed(&self, name: &str) -> Result<()>;
    /// `OperatorRestartsADownOrchestrator`.
    async fn restart_orchestrator(&self, id: i64, host: &str) -> Result<()>;
}

/// Read-only epic queries. Held (via [`TaskReadStore`]) by non-service consumers.
#[async_trait::async_trait]
pub trait EpicRead: Send + Sync {
    /// The epic, `Ok(None)` when complete rows hold none, and
    /// [`RowsIncomplete`] for a miss on rows that are not.
    async fn get_epic(&self, id: EpicId) -> std::result::Result<Option<Epic>, RowsIncomplete>;
    /// `epic` and every epic above it, as the strings an epic `scope_ref`
    /// holds (`core.allium: Learning.applies_to_dispatch`). Empty for no epic.
    async fn list_epic_scope_refs(&self, epic: Option<EpicId>) -> Vec<String> {
        let Some(id) = epic else {
            return Vec::new();
        };
        crate::models::epics::epic_path(id, &self.list_epics().await)
            .into_iter()
            .map(|e| e.0.to_string())
            .collect()
    }
    async fn list_epics(&self) -> Vec<Epic>;
    /// List direct children of the given epic.
    async fn list_sub_epics(&self, parent_id: EpicId) -> Vec<Epic>;
    async fn list_tasks_for_epic(&self, epic_id: EpicId) -> Vec<Task>;
    /// Fetch all tasks that have a non-null epic_id in a single query.
    /// Use instead of looping over epics and calling list_tasks_for_epic() per epic.
    async fn list_all_tasks_with_epic_id(&self) -> Vec<Task>;
    /// `core.allium: EpicOrchestration`: this machine's orchestrator switch
    /// on `id` itself, if it is on (`orchestrators.allium`, O20). A row that
    /// does not decode is an error.
    async fn epic_orchestration(
        &self,
        id: EpicId,
    ) -> Result<Option<crate::models::EpicOrchestration>>;
    /// Every machine's orchestrator switches this board holds. A row that
    /// does not decode is left out.
    async fn list_epic_orchestrations(&self) -> Vec<crate::models::EpicOrchestration>;
}

/// The optional fields an epic can be created with.
#[derive(Debug, Default, Clone, Copy)]
pub struct EpicBirth<'a> {
    pub sort_order: Option<i64>,
    pub feed_command: Option<&'a str>,
    pub feed_interval_secs: Option<i64>,
    pub orchestrator_model: Option<crate::models::TaskModel>,
}

/// Epic mutations, layered on top of the read surface. The
/// module's reducers own the epic rollup (`store-split.allium` X3); reachable only by the service
/// layer and the sanctioned feed subsystem — non-service consumers hold
/// [`TaskReadStore`].
#[async_trait::async_trait]
pub trait EpicCrud: EpicRead {
    /// Create a new epic. `parent_epic_id` can be changed later via
    /// [`EpicCrud::patch_epic`]. A new epic cannot start a loop; the store
    /// refuses a re-parent that would make one.
    async fn create_epic(
        &self,
        title: &str,
        description: &str,
        parent_epic_id: Option<EpicId>,
    ) -> Result<Epic> {
        self.create_epic_configured(title, description, parent_epic_id, &EpicBirth::default())
            .await
    }
    /// [`EpicCrud::create_epic`] with the fields a caller may set at birth,
    /// carried in the one create row. A follow-up patch would leave a
    /// half-configured epic if it failed, and a retry would duplicate it.
    async fn create_epic_configured(
        &self,
        title: &str,
        description: &str,
        parent_epic_id: Option<EpicId>,
        birth: &EpicBirth<'_>,
    ) -> Result<Epic>;
    /// `epics.allium: ProvisionManagedEpics`, decided in the module in one
    /// transaction (`store-split.allium` X4). `None` is a disabled feed: nothing is
    /// created or removed for it. An interval of `None` is no interval.
    async fn ensure_managed_epics(
        &self,
        reviews_command: Option<&str>,
        reviews_interval_secs: Option<i64>,
        cve_command: Option<&str>,
        cve_interval_secs: Option<i64>,
    ) -> Result<()>;
    async fn patch_epic(&self, id: EpicId, patch: &EpicPatch<'_>) -> Result<()>;
    /// The patch as ONE store transaction (`epics.allium:
    /// UpdateEpicIsOneTransaction`): a refused part leaves nothing applied.
    /// A missing epic is an error here, unlike
    /// [`patch_epic`](Self::patch_epic)'s no-op.
    async fn update_epic(&self, id: EpicId, patch: &EpicPatch<'_>) -> Result<()>;
    async fn delete_epic(&self, id: EpicId) -> Result<()>;
    async fn set_task_epic_id(
        &self,
        task_id: TaskId,
        epic_id: Option<EpicId>,
        actor: &ChangeActor,
    ) -> Result<()>;
    /// `epics.allium: RegroupEpic`, decided and applied by the store in one
    /// transaction: every direct task of `root` moves into its per-repo
    /// sub-epic.
    async fn regroup_epic(&self, root: EpicId) -> Result<()>;
    /// `epics.allium: FlattenEpic`, likewise: the tasks of every `repo-group`
    /// sub-epic move back onto `root` and the emptied sub-epics are deleted.
    async fn flatten_epic(&self, root: EpicId) -> Result<()>;
    /// `epics.allium: EditEpicIsOneTransaction`: the epic editor's fields,
    /// grouping and switch in one transaction. A missing epic is an error.
    async fn edit_epic(
        &self,
        id: EpicId,
        patch: &EpicPatch<'_>,
        group_by_repo: Option<bool>,
        switch: Option<crate::models::OrchestrationChange>,
    ) -> Result<()>;
    /// `orchestrators.allium: SwitchOrchestratorOn`. `None` takes the
    /// default start rule, or the default limit.
    async fn switch_orchestrator_on(
        &self,
        id: EpicId,
        start_rule: Option<crate::models::StartRule>,
        max_parallel: Option<i64>,
    ) -> Result<()>;
    /// `orchestrators.allium: ChangeOrchestratorSettings`. `None` leaves it.
    async fn change_orchestrator_settings(
        &self,
        id: EpicId,
        start_rule: Option<crate::models::StartRule>,
        max_parallel: Option<i64>,
    ) -> Result<()>;
    /// `orchestrators.allium: SwitchOrchestratorOff`.
    async fn switch_orchestrator_off(&self, id: EpicId) -> Result<()>;
}

/// Read-only work-package queries (`work-packages.allium`). Held (via
/// [`TaskReadStore`] and [`BoardReads`]) by non-service consumers.
#[async_trait::async_trait]
pub trait WorkPackageRead: Send + Sync {
    /// Every work package this board holds, oldest first.
    async fn list_work_packages(&self) -> Vec<WorkPackage>;
    /// Every link this board holds, ordered by package, then item.
    async fn list_work_package_links(&self) -> Vec<WorkPackageLink>;
}

/// Work-package mutations. Off [`TaskReadStore`], like [`EpicCrud`]: writes go
/// through the service layer.
/// What one `update_work_package` call changes on the package itself; `None`
/// leaves a field alone.
#[derive(Debug, Default, Clone, Copy)]
pub struct WorkPackageFields<'a> {
    pub title: Option<&'a str>,
    pub description: Option<&'a str>,
    pub sort_order: Option<i64>,
}

#[async_trait::async_trait]
pub trait WorkPackageCrud: WorkPackageRead {
    /// Create a package stamped with this board's identity and link `links`
    /// to it, in one store transaction; answers its id. A missing item
    /// refuses the call and leaves no package.
    async fn create_work_package(
        &self,
        title: &str,
        description: &str,
        links: &[WorkPackageItem],
    ) -> Result<WorkPackageId>;
    /// The patch, then every unlink, then every link,
    /// in one store transaction (`work-packages.allium:
    /// UpdateWorkPackageIsOneTransaction`). `None` leaves a field alone; an
    /// unlink of an item that is not linked is a silent success.
    async fn update_work_package(
        &self,
        id: WorkPackageId,
        fields: WorkPackageFields<'_>,
        unlink: &[WorkPackageItem],
        link: &[WorkPackageItem],
    ) -> Result<()>;
    /// Change the title, description and/or manual order; `None` leaves a
    /// field alone.
    async fn patch_work_package(
        &self,
        id: WorkPackageId,
        title: Option<&str>,
        description: Option<&str>,
        sort_order: Option<i64>,
    ) -> Result<()>;
    /// Delete the package and its links; the linked items stay.
    async fn delete_work_package(&self, id: WorkPackageId) -> Result<()>;
    /// Link an item. Idempotent.
    async fn link_work_package_item(&self, id: WorkPackageId, item: WorkPackageItem) -> Result<()>;
    /// Unlink an item. Idempotent.
    async fn unlink_work_package_item(
        &self,
        id: WorkPackageId,
        item: WorkPackageItem,
    ) -> Result<()>;
}

/// Per-host preferences: key/value settings and the managed-feed config.
/// **Shared, not local** — a mutation is a reducer call scoped to this
/// install's own host id, and a read answers from the store's rows, so a board
/// that writes a setting reads it back from the same place; see
/// `docs/specs/settings.allium`.
#[async_trait::async_trait]
pub trait SettingsStore: Send + Sync {
    async fn get_setting_bool(&self, key: &str) -> Result<Option<bool>>;
    async fn set_setting_bool(&self, key: &str, value: bool) -> Result<()>;
    /// A [`RowsIncomplete`] error for a miss on rows that are not complete.
    async fn get_setting_string(&self, key: &str) -> Result<Option<String>>;
    async fn set_setting_string(&self, key: &str, value: &str) -> Result<()>;
    // -- Managed-feed config --
    // Typed reads of the two managed feed scripts and their poll intervals;
    // every write is `set_managed_feed_settings`, one change. Intervals are
    // stored as their decimal string. See `epics.allium`
    // ManagedFeedConfigViaMcp and `settings.allium` SetManagedFeedSettings.
    async fn get_reviews_feed_command(&self) -> Result<Option<String>>;
    async fn get_reviews_feed_interval_secs(&self) -> Result<Option<i64>>;
    async fn get_cve_feed_command(&self) -> Result<Option<String>>;
    async fn get_cve_feed_interval_secs(&self) -> Result<Option<i64>>;
    /// The provided managed-feed settings as ONE change: all land or none does
    /// (the module's `set_managed_feed_settings`). Absent fields stay as they
    /// are.
    async fn set_managed_feed_settings(&self, patch: ManagedFeedSettingsPatch) -> Result<()>;
}

/// Partial update for the four managed-feed settings: absent (`None`) leaves
/// a field unchanged, `Some(None)` clears it, `Some(Some(v))` sets it. A named
/// struct (rather than four positional double-Option params) so the two
/// `(command, interval)` pairs can't be transposed at a call site — mirrors
/// the read-side `ManagedFeedSettings` (service).
#[derive(Debug, Clone, Default)]
pub struct ManagedFeedSettingsPatch {
    pub reviews_command: Option<Option<String>>,
    pub reviews_interval_secs: Option<Option<i64>>,
    pub cve_command: Option<Option<String>>,
    pub cve_interval_secs: Option<Option<i64>>,
}

// ---------------------------------------------------------------------------
// RepoConfigRead, RepoConfigStore — the `repo_paths` and `repo_base_branches` shared tables
// ---------------------------------------------------------------------------

/// Repo registration and its per-repo config: the known repo paths, each one's
/// verify command, and the base-branch history. Shared tables
/// (`SharedTable::RepoPaths`, `SharedTable::RepoBaseBranches`) — see
/// [`TaskStore`].
/// The repo list's read surface, split from its writes the way
/// [`TaskRead`]/[`TaskCrud`] are, so a consumer that only draws the list
/// holds a handle that cannot write it.
#[async_trait::async_trait]
pub trait RepoConfigRead: Send + Sync {
    async fn list_repo_paths(&self) -> Vec<String>;

    /// The paths THIS host saved, most recent first. What a command that
    /// judges paths against this machine's disk may act on: a row another
    /// host saved, or one saved before hosts were recorded, is not in it.
    async fn list_repo_paths_saved_by_this_host(&self) -> Vec<String>;

    /// The distinct paths with a row this host does not own (another host's,
    /// or an unowned one): what stays saved when this host forgets its row.
    async fn list_repo_paths_saved_by_other_hosts(&self) -> Vec<String>;

    /// The paths saved before hosts were recorded, most recent first. No host
    /// owns them, so any host's prune may adopt or remove one.
    async fn list_unowned_repo_paths(&self) -> Vec<String>;

    /// An error when this host's saved row of `path` cannot be decoded.
    async fn get_verify_command(&self, path: &str) -> Result<Option<String>>;

    /// The default wrap-up mode of the repository at each saved path that has
    /// one, any host's row (`core.allium: SavedRepoPath.default_wrap_up_mode`).
    async fn list_repo_wrap_up_defaults(&self) -> std::collections::HashMap<String, WrapUpMode>;

    /// The GitHub path (`owner/repo`) of each saved path that has one, any
    /// host's row (`core.allium: SavedRepoPath.github_path`).
    async fn list_repo_github_paths(&self) -> std::collections::HashMap<String, String>;

    /// All `(repo_path, branch)` pairs across every repo, ordered by
    /// `last_used DESC, id DESC`.
    async fn list_all_base_branches(&self) -> Vec<(String, String)>;
}

#[async_trait::async_trait]
pub trait RepoConfigStore: RepoConfigRead {
    async fn save_repo_path(&self, path: &str) -> Result<()>;
    /// Stamp this host on `path`'s row if no host owns it yet. A row another
    /// host owns, or no row, is left as it is.
    async fn adopt_repo_path(&self, path: &str) -> Result<()>;
    /// Remove `path`'s row if this host owns it. A row another host or no
    /// host owns stays.
    async fn delete_repo_path(&self, path: &str) -> Result<()>;

    /// Set the verify command for a saved repo path.
    ///
    /// `None`, `""` and a whitespace-only command all clear it. A path that is
    /// not saved is refused (`no repo path ...`): this does not create the row,
    /// so call `save_repo_path` first (`repo set-verify` does).
    ///
    /// `command` must not contain a newline (`\n`) or carriage return (`\r`);
    /// returns an error if it does.
    async fn set_verify_command(&self, path: &str, command: Option<&str>) -> Result<()>;

    /// Set (`None` clears) the default wrap-up mode of `path`'s repository,
    /// through this host's row of it. A path this host has no row of is
    /// refused (`no repo path ...`).
    async fn set_default_wrap_up_mode(&self, path: &str, mode: Option<WrapUpMode>) -> Result<()>;

    // -- Base branch history (task #3422) --
    // Per-repo most-recently-used base_branch history. See
    // docs/specs/dispatch.allium (rule RecordBaseBranch, surface
    // BaseBranchPicker, config.max_base_branches_per_repo) and
    // docs/specs/core.allium (entity SavedRepoBranch).

    /// Upsert `(repo_path, branch)`, bumping `last_used` to now, then prune
    /// `repo_path`'s history down to the `max_base_branches_per_repo` (10)
    /// most-recently-used rows.
    async fn record_base_branch(&self, repo_path: &str, branch: &str) -> Result<()>;
}

// ---------------------------------------------------------------------------
// TaskAndEpicStore — composite for consumers that need tasks + epics only
// ---------------------------------------------------------------------------

pub trait TaskAndEpicStore: TaskCrud + EpicCrud + RowsComplete {}

impl<T: TaskCrud + EpicCrud + RowsComplete> TaskAndEpicStore for T {}

// ---------------------------------------------------------------------------
// PeopleStore — the caller's own profile (`people.allium`)
// ---------------------------------------------------------------------------

/// People and display names. A board reads the directory through
/// [`BoardReads`]-style row accessors; what it WRITES is only its own name.
#[async_trait::async_trait]
pub trait PeopleStore: Send + Sync {
    /// `people.allium: SetDisplayName`: set the display name of the
    /// identity this connection writes as. The store trims, bounds and refuses
    /// a blank or over-long name; answers the name it saved.
    async fn set_display_name(&self, name: &str) -> Result<String>;
}

// ---------------------------------------------------------------------------
// WorkPackageStore — composite for the work-package service
// ---------------------------------------------------------------------------

/// What `WorkPackageService` holds: the package writes, plus the task and epic
/// reads it checks a link's item against before writing.
pub trait WorkPackageStore: WorkPackageCrud + TaskRead + EpicRead + RowsComplete {}

impl<T: WorkPackageCrud + TaskRead + EpicRead + RowsComplete> WorkPackageStore for T {}

// ---------------------------------------------------------------------------
// LearningStore — narrow sub-trait for the learnings table
// ---------------------------------------------------------------------------

#[async_trait::async_trait]
pub trait LearningStore: Send + Sync {
    async fn create_learning(&self, row: CreateLearningRow<'_>) -> Result<LearningId>;

    /// A [`RowsIncomplete`] error for a miss on rows that are not complete.
    async fn get_learning(&self, id: LearningId) -> Result<Option<Learning>>;

    async fn list_learnings(&self, filter: LearningFilter) -> Result<Vec<Learning>>;

    async fn patch_learning(&self, id: LearningId, patch: &LearningPatch<'_>) -> Result<()>;

    async fn delete_learning(&self, id: LearningId) -> Result<bool>;

    /// `learnings.allium: MarkSortedViaMcp`.
    async fn mark_learnings_sorted(&self, ids: &[LearningId]) -> Result<()>;

    /// Returns all approved learnings that have embeddings stored,
    /// with their raw embedding bytes. Used by the RAG pipeline.
    async fn list_all_approved_learnings_with_embedding(&self) -> Result<Vec<(Learning, Vec<u8>)>>;

    /// Returns approved learnings that have no embedding stored yet.
    /// Used by the backfill job to determine which learnings need to be embedded.
    async fn list_learnings_missing_embedding(&self) -> Result<Vec<Learning>>;

    /// Archive approved learnings that have proven unvalued and gone stale:
    /// status = approved AND upvote_count <= 0 AND updated_at <= cutoff.
    /// Sets status = archived and updated_at = now. Returns the number of rows
    /// affected. See docs/specs/learnings.allium: ArchiveStaleLearning.
    async fn archive_stale_learnings(&self, cutoff: chrono::DateTime<chrono::Utc>) -> Result<u64>;
}

// ---------------------------------------------------------------------------
// LearningRetrievalStore — narrow sub-trait for retrievals + verdicts
// ---------------------------------------------------------------------------

#[async_trait::async_trait]
pub trait LearningRetrievalStore: Send + Sync {
    /// Insert a row into `learning_retrievals` recording that `learning_id` was
    /// surfaced to `task_id` via the given source.
    async fn record_retrieval(
        &self,
        task_id: TaskId,
        learning_id: LearningId,
        source: RetrievalSource,
    ) -> Result<()>;

    /// Return all retrievals recorded for `task_id`, ordered by id ascending.
    async fn list_retrievals_for_task(&self, task_id: TaskId) -> Result<Vec<LearningRetrieval>>;

    /// Apply a batch of `task_id`'s verdicts atomically. One verdict stands per
    /// (task, learning): a repeat replaces the earlier one and moves the score
    /// by the difference. `Helped` counts +1 toward `upvote_count` (and sets
    /// `last_upvoted_at`), `Wrong` counts -1 (a downvote; may go negative).
    /// Neither verdict changes status. A learning the task never retrieved
    /// refuses the whole batch.
    async fn apply_verdicts_tx(
        &self,
        task_id: TaskId,
        verdicts: &[(LearningId, LearningVerdict)],
    ) -> Result<()>;
}

// ---------------------------------------------------------------------------
// UsageStore — narrow sub-trait for the usage_events table
// ---------------------------------------------------------------------------

#[async_trait::async_trait]
pub trait UsageStore: Send + Sync {
    /// Retention is the store's rule (`USAGE_EVENT_CAP` in the module), not the caller's.
    async fn record_usage_event(&self, event: &crate::models::UsageEvent) -> Result<()>;
    /// Aggregated rows ordered by count ASC so the rarest features surface
    /// first — the primary use case is identifying candidates for pruning.
    async fn query_usage(&self, query: &UsageQuery) -> Result<Vec<crate::models::UsageSummary>>;
}

// ---------------------------------------------------------------------------
// TaskStore — the one complete store
// ---------------------------------------------------------------------------

/// Everything a board stores, in one trait.
///
/// **There is no shared/local seam any more** (task #4916). Phase 3 of the
/// SpacetimeDB migration split the store in two — a `SharedDomainStore` a
/// second backend would implement, and a `LocalStore` that stayed in SQLite —
/// so the store could be swapped half at a time. Phases 9 to 11 moved
/// settings, the knowledge base and usage to the shared side, and Phase 12
/// made the store mandatory, which left one backend and nothing for a seam to
/// separate. What stays on this machine — the Host row and the user identity
/// with its credential (`host.allium`) — is a property of what `Store`'s
/// methods do (they read and write `host.json`), not of which trait declares
/// them.
///
/// | Table | Reached through |
/// |---|---|
/// | `tasks`, `task_subagents` | [`TaskCrud`] / [`TaskRead`] |
/// | `epics` | [`EpicCrud`] / [`EpicRead`] |
/// | `repo_paths`, `repo_base_branches` | [`RepoConfigStore`] |
/// | `hosts` | [`HostStore`] |
/// | `subscriptions` | [`SubscriptionStore`] |
/// | `settings` | [`SettingsStore`] |
/// | `poll_owners` | [`PollOwnershipStore`] |
/// | `learnings` | [`LearningStore`] |
/// | `learning_retrievals` | [`LearningRetrievalStore`] |
/// | `usage_events` | [`UsageStore`] |
/// | `work_packages`, `work_package_links` | [`WorkPackageCrud`] / [`WorkPackageRead`] |
/// | the user identity's credential | [`IdentityCredentialStore`] |
///
/// Every table is reachable through one handle:
///
/// ```
/// use dispatch_tui::store::TaskStore;
/// use dispatch_tui::models::TaskId;
/// async fn every_table_ok(db: &dyn TaskStore) {
///     let _ = db.get_task(TaskId(1)).await;       // TaskRead
///     let _ = db.list_epics().await;              // EpicRead
///     let _ = db.list_repo_paths().await;         // RepoConfigStore
///     let _ = db.ensure_host_identity().await;    // HostStore
///     let _ = db.get_setting_string("k").await; // SettingsStore
///     let _ = db.user_identity_token().await;     // IdentityCredentialStore
/// }
/// ```
///
/// The old local half is gone, so there is nothing to name:
///
/// ```compile_fail
/// use dispatch_tui::store::LocalStore;
/// ```
///
/// and a handle to only what it used to cover — settings and the credential —
/// is not a complete store:
///
/// ```compile_fail
/// use dispatch_tui::store::{IdentityCredentialStore, SettingsStore, TaskStore};
/// trait OldLocalHalf: SettingsStore + IdentityCredentialStore {}
/// fn needs_a_store(_: &dyn TaskStore) {}
/// fn old_local_half(db: &dyn OldLocalHalf) {
///     needs_a_store(db);
/// }
/// ```
///
/// `TaskReadStore` is named explicitly although the other members already
/// cover every method it has: a supertrait is what makes `Arc<dyn TaskStore>`
/// upcast to `Arc<dyn TaskReadStore>`, which is how the read-only handles are
/// built.
pub trait TaskStore:
    TaskAndEpicStore
    + WorkPackageStore
    + PeopleStore
    + RepoConfigStore
    + HostStore
    + SubscriptionStore
    + SettingsStore
    + IdentityCredentialStore
    + LearningStore
    + LearningRetrievalStore
    + UsageStore
    + DispatchRequestStore
    + SessionRequestStore
    + FeedRequestStore
    + PrStatusStore
    + TaskReadStore
{
}

impl<
        T: TaskAndEpicStore
            + WorkPackageStore
            + PeopleStore
            + RepoConfigStore
            + HostStore
            + SubscriptionStore
            + SettingsStore
            + IdentityCredentialStore
            + LearningStore
            + LearningRetrievalStore
            + UsageStore
            + DispatchRequestStore
            + SessionRequestStore
            + FeedRequestStore
            + PrStatusStore
            + TaskReadStore,
    > TaskStore for T
{
}

// ---------------------------------------------------------------------------
// TaskReadStore — task/epic-read-only handle held by non-service consumers
// ---------------------------------------------------------------------------

/// The handle held by non-service consumers (`McpState`, `TuiRuntime`). It
/// exposes the task/epic **read** surface ([`TaskRead`] + [`EpicRead`]) but not
/// [`TaskCrud`]/[`EpicCrud`] mutations, so a direct `state.db.patch_task(...)`
/// from a handler is a **compile error**. Task and epic writes must go through
/// `TaskServiceApi`/`EpicServiceApi`, which reach the module's
/// reducers — see the mutation-boundary section of `docs/conventions.md`.
///
/// The name is deliberately scoped: it seals **task/epic** writes, not every
/// write. Repo-config, host, settings, learning and usage writes remain
/// reachable here — they carry no cross-entity invariant, so sealing them would
/// add churn without protecting anything. `TaskStore: TaskReadStore` holds
/// transitively, so a write-capable `Arc<dyn TaskStore>` upcasts to
/// `Arc<dyn TaskReadStore>` for free.
///
/// It is the *mutation* boundary: which methods a read-only handle may reach.
///
/// Reads are reachable through the handle:
///
/// ```
/// use dispatch_tui::store::{TaskReadStore, TaskRead};
/// use dispatch_tui::models::TaskId;
/// async fn reads_ok(db: &dyn TaskReadStore) {
///     let _ = db.get_task(TaskId(1)).await; // a query — fine
/// }
/// ```
///
/// Task/epic mutations are a **compile error** — there is no way to reach
/// `patch_task` (or any `TaskCrud`/`EpicCrud` method) through a `TaskReadStore`:
///
/// ```compile_fail
/// use dispatch_tui::store::{TaskReadStore, TaskPatch};
/// use dispatch_tui::models::TaskId;
/// async fn mutation_rejected(db: &dyn TaskReadStore) {
///     // `patch_task` lives on `TaskCrud`, which `TaskReadStore` does not expose.
///     let _ = db.patch_task(TaskId(1), &TaskPatch::new()).await;
/// }
/// ```
pub trait TaskReadStore:
    TaskRead
    + EpicRead
    + WorkPackageRead
    + RepoConfigStore
    + HostStore
    + SettingsStore
    + IdentityCredentialStore
    + PollOwnershipStore
    + LearningStore
    + LearningRetrievalStore
    + UsageStore
    + DispatchRequestRead
    + SessionRequestRead
    + AgentRead
    + OrchestratorStore
    + RowsComplete
{
}

impl<
        T: TaskRead
            + EpicRead
            + WorkPackageRead
            + RepoConfigStore
            + HostStore
            + SettingsStore
            + IdentityCredentialStore
            + PollOwnershipStore
            + LearningStore
            + LearningRetrievalStore
            + UsageStore
            + DispatchRequestRead
            + SessionRequestRead
            + AgentRead
            + OrchestratorStore
            + RowsComplete,
    > TaskReadStore for T
{
}

// ---------------------------------------------------------------------------
// Store
// ---------------------------------------------------------------------------

/// The handle every service and handler holds, and the one implementation of
/// every store trait above.
///
/// It sits directly on the two halves of the shared store
/// (`storage.allium`, `sync.allium`):
///
/// - **reads** answer from [`SharedRows`](crate::sync::SharedRows), the live
///   view of this connection's subscriptions
///   (`sync.allium: AConnectedBoardDrawsOnlyDeliveredRows`);
/// - **writes** are encoded here and sent as reducer calls through a
///   [`ReducerCaller`](crate::sync::ReducerCaller)
///   (`sync.allium: BoardWritesThroughTheStore`);
/// - **identity** is this install's `host.json` in `host_file_dir`
///   (`host.allium: IdentityLivesInHostFile`).
///
/// Every part is required, so there is no half-built handle: no "no store
/// attached" error, and no write that lands while its reads answer from
/// somewhere else. Nothing sits between a trait and the rows or reducers that
/// serve it: each method below is the implementation, not a hop to one.
pub struct Store {
    /// What this board can see. Every read, and the pre-reads a few writes
    /// take (a drain's prior status, a feed sync's removal candidates), answer
    /// from these rows — the same rows the board draws.
    rows: Arc<crate::sync::SharedRows>,
    /// The transport every mutation goes through.
    caller: Arc<dyn crate::sync::ReducerCaller>,
    /// Who the board is writing as. Read per write, not resolved at
    /// construction — see [`crate::sync::WriterIdentity`].
    identity: Arc<dyn crate::sync::WriterIdentity>,
    clock: Arc<dyn crate::clock::Clock>,
    /// Runs the git read a repo-path save stamps its GitHub path from.
    runner: Arc<dyn crate::process::ProcessRunner>,
    /// This machine's `Host` id, resolved once at bootstrap.
    ///
    /// Unlike the user identity this is known before any connection — it is
    /// minted locally on first run and immutable afterwards
    /// (`host.allium: MintHostIdentity`) — so it is a value rather than a cell.
    /// The claim needs it (a task whose worktree is on another machine is one
    /// this board must not take), and settings are scoped by it
    /// (`settings.allium`).
    host: String,
    /// The data directory whose `host.json` holds this install's identity
    /// (`host.allium: IdentityLivesInHostFile`).
    host_file_dir: std::path::PathBuf,
    /// The temporary data directory [`Store::open_in_memory`] keeps its host
    /// file in, removed with the handle.
    #[cfg(any(test, feature = "test-support"))]
    _memory_host_dir: Option<tempfile::TempDir>,
    /// The in-memory store's own caller, for [`Store::give_agent`].
    #[cfg(any(test, feature = "test-support"))]
    memory_caller: Option<Arc<crate::sync::memory_caller::MemoryReducerCaller>>,
}

/// The host id an in-memory handle's writes and host file both carry, and so
/// the host every poll-owner claim it makes is recorded under.
#[cfg(any(test, feature = "test-support"))]
pub const MEMORY_HOST_ID: &str = "test-host";

/// The user identity an in-memory handle writes as, and the owner its host is
/// registered to (`store-split.allium`, D11).
#[cfg(any(test, feature = "test-support"))]
pub const MEMORY_USER_ID: &str = "test-user";

impl Store {
    /// `identity` as a card or tool result names them: their display name, or
    /// the identity's prefix when they have set none
    /// (`people.allium: UserProfile.shown_name`).
    pub fn shown_name_of(&self, identity: &str) -> String {
        self.rows.shown_name_of(identity)
    }

    /// A handle over `rows`, writing through `caller`, with this install's
    /// identity in `<data_dir>/host.json`.
    ///
    /// `host` is this install's own `Host` id — known before any connection,
    /// because it is minted locally on first run (`host.allium:
    /// MintHostIdentity`).
    pub fn new(
        rows: Arc<crate::sync::SharedRows>,
        caller: Arc<dyn crate::sync::ReducerCaller>,
        identity: Arc<dyn crate::sync::WriterIdentity>,
        clock: Arc<dyn crate::clock::Clock>,
        host: String,
        data_dir: &Path,
    ) -> Self {
        Store {
            rows,
            caller,
            identity,
            clock,
            runner: Arc::new(crate::process::RealProcessRunner::default()),
            host,
            host_file_dir: data_dir.to_path_buf(),
            #[cfg(any(test, feature = "test-support"))]
            _memory_host_dir: None,
            #[cfg(any(test, feature = "test-support"))]
            memory_caller: None,
        }
    }

    /// A handle attached to a fresh in-memory store, which covers every
    /// reducer (spec: `spacetime-memory-store.allium`,
    /// `OpenInMemoryAttachesTheStore`).
    #[cfg(any(test, feature = "test-support"))]
    pub fn open_in_memory() -> Result<Self> {
        // Identity lives in a host file, as in production, so the handle gets
        // a private data directory holding one. It carries the host id the
        // memory writes settle as, so a claim and an identity read agree.
        let host_dir = tempfile::tempdir().context("creating the host file directory")?;
        let host_file = crate::host_file::host_file_path(host_dir.path());
        let identity = crate::host_file::HostIdentity {
            host_id: MEMORY_HOST_ID.to_string(),
            label: None,
            user_identity: None,
            credential: None,
            extra: Default::default(),
        };
        std::fs::write(&host_file, serde_json::to_vec(&identity)?)
            .context("writing the test host file")?;
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&host_file, std::fs::Permissions::from_mode(0o600))
                .context("restricting the test host file")?;
        }
        let mut db = Self::in_memory_with_host_file(host_dir.path());
        db._memory_host_dir = Some(host_dir);
        Ok(db)
    }

    /// This handle, running git through `runner`.
    #[cfg(test)]
    pub(crate) fn with_runner(mut self, runner: Arc<dyn crate::process::ProcessRunner>) -> Self {
        self.runner = runner;
        self
    }

    /// Plant task `id` as a row this board cannot decode (a status a newer
    /// binary wrote), as the subscription would deliver it.
    #[cfg(test)]
    pub(crate) fn plant_undecodable_task(&self, id: i64) {
        self.plant_undecodable_task_in_epic(id, 0);
    }

    /// Plant epic `id` as a row this board cannot decode (a status a newer
    /// binary wrote), as the subscription would deliver it.
    #[cfg(test)]
    pub(crate) fn plant_undecodable_epic(&self, id: i64) {
        let mut row = crate::sync::encode::create_epic_row(
            "From the future",
            "",
            None,
            MEMORY_USER_ID,
            "2026-10-11 12:00:00.000",
        );
        row.id = id;
        row.status = "teleported".into();
        self.rows.upsert_epic(&row);
    }

    /// Make every orchestrator row one this board cannot decode (a
    /// `started_at` that is not a timestamp), as the subscription would
    /// deliver a row a newer binary wrote.
    #[cfg(test)]
    pub(crate) fn corrupt_orchestrator_rows(&self) {
        for mut row in self.rows.orchestrators() {
            row.started_at = "yesterday".into();
            self.rows.upsert_orchestrator(&row);
        }
    }

    /// Deliver session request `id` of `task` again in a state this board
    /// does not know, as a newer binary's write would arrive.
    #[cfg(test)]
    pub(crate) fn corrupt_session_request(&self, id: SessionRequestId, task: TaskId) {
        self.rows
            .upsert_session_request(&crate::spacetime::bindings::SessionRequest {
                id: id.0,
                task_id: task.0,
                kind: "wrap_up".into(),
                action: "rebase".into(),
                state: "teleporting".into(),
                ..crate::sync::memory_caller::Mirror::mirror(
                    dispatch_spacetime_module::blank_session_request(),
                )
            });
    }

    /// Notice a drop: the rows stay in place but are no longer complete, as
    /// between `ConnectionDropped` and the next clear.
    #[cfg(test)]
    pub(crate) fn notice_the_drop(&self) {
        self.rows.mark_unseeded();
    }

    /// Drop the board's rows, as a lost connection does; the orchestrator
    /// rows it held come back for [`Self::finish_the_reseed`].
    #[cfg(test)]
    pub(crate) fn lose_the_connection(&self) -> Vec<crate::spacetime::bindings::Orchestrator> {
        let held = self.rows.orchestrators();
        self.rows.clear();
        held
    }

    /// A reconnect's applied subscription that delivers `orchestrators` again.
    #[cfg(test)]
    pub(crate) fn finish_the_reseed(
        &self,
        orchestrators: &[crate::spacetime::bindings::Orchestrator],
    ) {
        for row in orchestrators {
            self.rows.upsert_orchestrator(row);
        }
        self.rows.mark_seeded();
    }

    /// Plant epic `id` under `parent`, an epic the board does not hold, as
    /// the subscription would deliver a sub-epic whose parent is gone. The
    /// store refuses to create one, so a test about the missing parent plants
    /// it.
    #[cfg(test)]
    pub(crate) fn plant_orphan_epic(&self, id: i64, title: &str, parent: i64) {
        let mut row = crate::sync::encode::create_epic_row(
            title,
            "",
            Some(EpicId(parent)),
            MEMORY_USER_ID,
            "2026-10-11 12:00:00.000",
        );
        row.id = id;
        self.rows.upsert_epic(&row);
    }

    /// Plant a waiting item and a log entry of `epic_id`, and a task change,
    /// as rows this board cannot decode (a timestamp a newer binary wrote).
    #[cfg(test)]
    pub(crate) fn plant_undecodable_wake_rows(&self, epic_id: i64) {
        let bad = "not a timestamp".to_string();
        self.rows
            .upsert_waiting_item(&crate::spacetime::bindings::WaitingItem {
                id: 71,
                epic_id,
                host: String::new(),
                task_id: 0,
                about: "a".into(),
                tried: String::new(),
                recommendation: String::new(),
                raised_at: bad.clone(),
                resolved_at: String::new(),
                options: None,
                answered_at: String::new(),
                answer_option: 0,
                answer_text: String::new(),
                answered_by: String::new(),
                answer_rule: String::new(),
                notified_at: String::new(),
            });
        self.rows
            .upsert_task_change(&crate::spacetime::bindings::TaskChange {
                id: 72,
                task_id: 1,
                at: bad.clone(),
                field: "status".into(),
                from_value: String::new(),
                to_value: String::new(),
                actor: String::new(),
            });
        self.rows.upsert_orchestrator_log_entry(
            &crate::spacetime::bindings::OrchestratorLogEntry {
                id: 73,
                epic_id,
                host: String::new(),
                at: bad,
                kind: "note".into(),
                task_id: 0,
                text: String::new(),
                question: String::new(),
                trouble: String::new(),
            },
        );
    }

    /// [`Self::plant_undecodable_task`], filed under `epic_id`: the board's
    /// copy of a subtree task it cannot decode, while the store still holds
    /// the readable row.
    #[cfg(test)]
    pub(crate) fn plant_undecodable_task_in_epic(&self, id: i64, epic_id: i64) {
        let mut row = crate::sync::encode::create_task_row(
            &CreateTaskRequest::fixture("From the future", "/repo"),
            "",
            "u",
            "2026-10-11 12:00:00.000",
        );
        row.id = id;
        row.epic_id = epic_id;
        row.status = "teleported".into();
        self.rows.upsert_task(&row);
    }

    /// A handle over a fresh, private in-process store — one `SharedRows` and
    /// one `MemoryReducerCaller` over it — whose identity lives in
    /// `<data_dir>/host.json`. The writes settle as a fixed test user and
    /// host. For a test whose subject is the host file itself; every other
    /// test wants [`Self::open_in_memory`].
    #[cfg(any(test, feature = "test-support"))]
    pub fn in_memory_with_host_file(data_dir: &Path) -> Self {
        use crate::sync as s;
        let rows = Arc::new(s::SharedRows::new());
        let clock: Arc<dyn crate::clock::Clock> = Arc::new(crate::clock::SystemClock);
        let memory = Arc::new(
            s::memory_caller::MemoryReducerCaller::new(rows.clone(), clock.clone())
                .with_sender(MEMORY_USER_ID)
                .with_registered_host(MEMORY_HOST_ID, MEMORY_USER_ID),
        );
        // A real connection registers its profile on connect
        // (`people.allium: RegisterUserProfile`); a memory store has no
        // connect event, so the fixture does it.
        memory.register_user_profile();
        let caller: Arc<dyn s::ReducerCaller> = memory.clone();
        let identity = Arc::new(s::SettledIdentity::default());
        identity.settle(MEMORY_USER_ID);
        let mut db = Self::new(
            rows,
            caller,
            identity,
            clock,
            MEMORY_HOST_ID.to_string(),
            data_dir,
        );
        // Every memory write lands in the rows at once: the subscription
        // is applied from the start.
        db.rows.mark_seeded();
        db.memory_caller = Some(memory);
        db
    }

    /// A handle whose board copy lags its store: the store is one private
    /// in-process store, the handle's own rows (what the subscription would
    /// have delivered) are another, empty one. For a test about the delete
    /// pre-check, which must read the store (`tasks.allium: DeleteTask`,
    /// "ENFORCED THREE TIMES"). Seed it with [`Self::seed_lagging_epic`] and
    /// [`Self::seed_lagging_task`].
    #[cfg(test)]
    pub(crate) fn open_with_lagging_board() -> Result<Self> {
        let mut lagging = Self::open_in_memory()?;
        let store_rows = Arc::new(crate::sync::SharedRows::new());
        let clock: Arc<dyn crate::clock::Clock> = Arc::new(crate::clock::SystemClock);
        let memory = Arc::new(
            crate::sync::memory_caller::MemoryReducerCaller::new(store_rows, clock)
                .with_sender(MEMORY_USER_ID)
                .with_registered_host(MEMORY_HOST_ID, MEMORY_USER_ID),
        );
        memory.register_user_profile();
        let caller: Arc<dyn crate::sync::ReducerCaller> = memory.clone();
        lagging.caller = caller;
        lagging.memory_caller = Some(memory);
        Ok(lagging)
    }

    /// Make the next delete pre-check fail as a lost connection would.
    #[cfg(test)]
    pub(crate) fn fail_next_delete_check(&self) {
        self.fail_next_unsent("check_deletable");
    }

    /// Make the next archived-task read fail as a lost connection would.
    #[cfg(test)]
    pub(crate) fn fail_next_archived_read(&self) {
        self.fail_next_unsent("read_archived_task");
    }

    /// Make the next answer to a waiting item fail as a lost connection would.
    #[cfg(test)]
    pub(crate) fn fail_next_item_answer(&self) {
        self.fail_next_unsent("answer_waiting_item");
    }

    #[cfg(test)]
    fn fail_next_unsent(&self, call: &'static str) {
        self.memory_caller
            .as_ref()
            .expect("an in-memory handle")
            .fail_next(call, crate::sync::memory_caller::InjectedFault::Unsent);
    }

    /// Create an epic in the store, and plant the same row in this handle's
    /// own rows. For [`Self::open_with_lagging_board`].
    #[cfg(test)]
    pub(crate) async fn seed_lagging_epic(&self) -> EpicId {
        let mut row = crate::sync::encode::create_epic_row(
            "Lagging",
            "",
            None,
            MEMORY_USER_ID,
            "2026-10-11 12:00:00.000",
        );
        let id = self
            .caller
            .create_epic(row.clone())
            .await
            .expect("creating the epic in the store");
        row.id = id.0;
        self.rows.upsert_epic(&row);
        id
    }

    /// Create a task in the store with `store_status`, and plant it in this
    /// handle's own rows with `board_status`, as a board that has not yet
    /// heard of the change would hold it. For [`Self::open_with_lagging_board`].
    #[cfg(test)]
    pub(crate) async fn seed_lagging_task(
        &self,
        epic: Option<EpicId>,
        board_status: &str,
        store_status: &str,
    ) -> TaskId {
        let mut row = crate::sync::encode::create_task_row(
            &CreateTaskRequest::fixture("Reopened elsewhere", "/repo"),
            if epic.is_some() { "" } else { MEMORY_USER_ID },
            MEMORY_USER_ID,
            "2026-10-11 12:00:00.000",
        );
        row.epic_id = epic.map(|e| e.0).unwrap_or(0);
        row.status = store_status.into();
        row.sub_status = match store_status {
            "running" => "active",
            "review" => "awaiting_review",
            _ => "none",
        }
        .into();
        let id = self
            .caller
            .create_task(row.clone(), "operator".to_string())
            .await
            .expect("creating the task in the store");
        row.id = id.0;
        row.status = board_status.into();
        self.rows.upsert_task(&row);
        id
    }

    /// Let [`Self::give_agent`] reach `caller`: for a test that builds its own
    /// handle over a caller it holds on to, as the fault-injection ones do.
    #[cfg(any(test, feature = "test-support"))]
    pub fn with_memory_caller(
        mut self,
        caller: Arc<crate::sync::memory_caller::MemoryReducerCaller>,
    ) -> Self {
        self.memory_caller = Some(caller);
        self
    }

    /// A second person in the directory, as their first connection would have
    /// registered them: for a test about people.
    #[cfg(any(test, feature = "test-support"))]
    #[expect(
        clippy::expect_used,
        reason = "test support: a handle without the in-memory store is a bug in the test"
    )]
    pub fn seed_person(&self, identity: &str, display_name: &str) {
        self.memory_caller
            .as_ref()
            .expect("seed_person needs an in-memory handle")
            .seed_person(identity, display_name);
    }

    /// Make `setter` the person who set `epic`'s feed command, for a test
    /// about whose host may run it (`feeds.allium:
    /// FeedCommandRunsOnSettersHost`). Only an in-memory handle has one.
    #[cfg(any(test, feature = "test-support"))]
    #[expect(
        clippy::expect_used,
        reason = "test support: a handle without the in-memory store is a bug in the test"
    )]
    pub fn seed_feed_setter(&self, epic: crate::models::EpicId, setter: &str) {
        self.memory_caller
            .as_ref()
            .expect("seed_feed_setter needs an in-memory handle")
            .seed_feed_setter(epic.0, setter);
    }

    /// Make `host`, another host of this handle's owner, the poll owner of
    /// `epic`, for a test about a refresh asked of another host. Only an
    /// in-memory handle has one.
    #[cfg(any(test, feature = "test-support"))]
    #[expect(
        clippy::expect_used,
        reason = "test support: a handle without the in-memory store is a bug in the test"
    )]
    pub async fn seed_foreign_poll_owner(&self, epic: crate::models::EpicId, host: &str) {
        use crate::sync::ReducerCaller;
        let memory = self
            .memory_caller
            .as_ref()
            .expect("seed_foreign_poll_owner needs an in-memory handle");
        memory
            .register_host(host.into(), String::new(), MEMORY_USER_ID.into())
            .await
            .expect("registering the owning host");
        memory
            .claim_poll_owner(crate::models::PollScopeId::Epic(epic), host.into())
            .await
            .expect("claiming the poll")
            .applied()
            .expect("the claim");
    }

    /// Write a refresh request for `epic` as another host of this handle's owner
    /// would, for a test about serving one (`store-split.allium:
    /// RequestFeedRefresh`). This handle's host must already own the epic's
    /// poll. Only an in-memory handle has one.
    #[cfg(any(test, feature = "test-support"))]
    #[expect(
        clippy::expect_used,
        reason = "test support: a handle without the in-memory store is a bug in the test"
    )]
    pub async fn seed_feed_refresh_request(&self, epic: crate::models::EpicId, requester: &str) {
        use crate::sync::ReducerCaller;
        let memory = self
            .memory_caller
            .as_ref()
            .expect("seed_feed_refresh_request needs an in-memory handle");
        memory
            .register_host(requester.into(), String::new(), MEMORY_USER_ID.into())
            .await
            .expect("registering the requesting host");
        memory
            .request_feed_refresh(epic, requester.into())
            .await
            .expect("requesting a refresh")
            .applied()
            .expect("the refresh request");
    }

    /// Switch `epic`'s orchestrator on for `host`, another machine of this
    /// handle's owner, with the default settings: for a test about a switch
    /// this machine does not own (`orchestrators.allium`, O20). Only an
    /// in-memory handle has one.
    #[cfg(any(test, feature = "test-support"))]
    #[expect(
        clippy::expect_used,
        reason = "test support: a handle without the in-memory store is a bug in the test"
    )]
    pub async fn seed_foreign_switch(&self, epic: crate::models::EpicId, host: &str) {
        use crate::sync::ReducerCaller;
        let memory = self
            .memory_caller
            .as_ref()
            .expect("seed_foreign_switch needs an in-memory handle");
        memory
            .register_host(host.into(), String::new(), MEMORY_USER_ID.into())
            .await
            .expect("registering the other host");
        memory
            .switch_orchestrator_on(epic, host.into(), None, None)
            .await
            .expect("switching on")
            .applied()
            .expect("the switch");
    }

    /// [`DispatchRequestStore::give_agent`] without the trait in scope.
    #[cfg(any(test, feature = "test-support"))]
    #[expect(
        clippy::expect_used,
        reason = "test support: a handle without the in-memory store is a bug in the test"
    )]
    pub fn give_agent(&self, task: TaskId) {
        self.memory_caller
            .as_ref()
            .expect("give_agent needs an in-memory handle")
            .start_agent_for(task.0);
    }
}

/// The repo filter and epic hide-list this host's board last saved
/// (`board-layout.allium`, "Hidden Epics and Work Packages"). The one reader of
/// those rows: the board restores its filter from it at startup, and the pane
/// handler narrows its agent list by it (`agent-tree.allium:
/// ListsFollowTheBoardFilter`). An absent or unreadable repo row filters
/// nothing; a hide-list row that cannot be read is [`crate::models::UnreadableHideList`].
pub async fn load_saved_board_filter(db: &dyn SettingsStore) -> crate::models::SavedBoardFilter {
    use crate::models::{HIDDEN_EPICS_KEY, REPO_FILTER_KEY, REPO_FILTER_MODE_KEY};
    #[expect(
        clippy::disallowed_methods,
        reason = "an absent or unreadable row filters nothing, as the doc says"
    )]
    let repos = db.get_setting_string(REPO_FILTER_KEY).await.ok().flatten();
    #[expect(
        clippy::disallowed_methods,
        reason = "an absent or unreadable row filters nothing, as the doc says"
    )]
    let mode = db
        .get_setting_string(REPO_FILTER_MODE_KEY)
        .await
        .ok()
        .flatten();
    let hidden = match db.get_setting_string(HIDDEN_EPICS_KEY).await {
        Ok(hidden) => crate::models::parse_hide_list(hidden.as_deref()),
        Err(e) if is_rows_incomplete(&e) => crate::models::parse_hide_list(None),
        Err(e) => Err(crate::models::UnreadableHideList(format!("{e:#}"))),
    };
    crate::models::SavedBoardFilter::parse(repos.as_deref(), mode.as_deref(), hidden)
}
