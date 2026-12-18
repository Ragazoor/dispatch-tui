//! Turning the shared store's rows into the board's own types.
//!
//! Spec: `docs/specs/sync.allium`'s `AConnectedBoardDrawsOnlyDeliveredRows`, and
//! `spacetime/module/README.md`'s "Why almost nothing here is `Option`" for the
//! sentinels this file undoes.
//!
//! # Keeping the decoders honest
//!
//! The in-memory store (`Store::open_in_memory`) decodes through this file
//! too, so every test that writes through a memory-attached handle exercises
//! it. Two things hold it to one policy:
//!
//! - **The parsers are shared, not re-implemented.** Status, sub-status, tag,
//!   wrap-up mode, tmux window, feed role and origin all go through the
//!   `models` constructors, and timestamps through
//!   [`super::parse_datetime`]. What is written here is the field
//!   mapping and the sentinel undo — nothing that parses.
//! - **Unknown values are refused.** Every enum column refuses a value this
//!   build does not know; the one exception, a malformed `tmux_window` on an
//!   agent or request row, is dropped with a warning (`core.allium`, "Storage
//!   Boundary Validation").
//!
//! # Why absence is refused rather than defaulted
//!
//! An unknown enum fails the row. The caller leaves it out and lists it, so a
//! task written by a newer binary is missing from the board, and counted on
//! it, rather than sitting on it with a plausible wrong status.

use chrono::{DateTime, Utc};

use crate::models::{
    Agent, AgentEndReason, AgentId, AgentState, ArchivedTask, BackgroundWork, DispatchMode,
    DispatchOrigin, DispatchRequest, DispatchRequestId, DispatchRequestState, Epic, EpicId,
    EpicOrigin, FeedRequest, FeedRequestId, FeedRequestKind, FeedRequestState, FeedRole, Learning,
    LearningId, LearningKind, LearningRetrieval, LearningScope, LearningStatus, RetrievalSource,
    SessionRequest, SessionRequestId, SessionRequestKind, SessionRequestState, SubStatus, Task,
    TaskId, TaskModel, TaskStatus, TaskTag, TaskUrl, TmuxWindow, UrlType, UsageSummary,
    WorkPackage, WorkPackageId, WorkPackageItem, WorkPackageLink, WrapUpMode,
};
use crate::spacetime::bindings;

use super::rows::{RepoBaseBranchRow, RepoPathRow};

/// Why one row could not become a domain value.
///
/// One type with a message rather than a taxonomy: every caller does the same
/// thing with it — drop the row and log — and the message is what a person
/// needs to work out which row and which column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodeError {
    message: String,
}

impl DecodeError {
    fn new(table: &str, id: impl std::fmt::Display, detail: impl std::fmt::Display) -> Self {
        Self {
            message: format!("{table} row {id}: {detail}"),
        }
    }
}

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for DecodeError {}

type Decoded<T> = Result<T, DecodeError>;

// ---------------------------------------------------------------------------
// Sentinels
// ---------------------------------------------------------------------------

/// `""` is absence. See `SharedTable::sentinel_columns`.
pub(super) fn text(raw: &str) -> Option<&str> {
    (!raw.is_empty()).then_some(raw)
}

/// `0` is absence, for a column holding a foreign key or an interval.
///
/// Safe because every id this is applied to is generated and SpacetimeDB's
/// `auto_inc` starts at 1 — zero is the value that ASKS for an id, so no real
/// row ever holds it.
fn id<T: Default + PartialEq>(raw: T) -> Option<T> {
    (raw != T::default()).then_some(raw)
}

/// An optional timestamp column, sentinel-encoded as `""`.
fn timestamp(
    table: &str,
    row_id: impl std::fmt::Display + Copy,
    column: &str,
    raw: &str,
) -> Decoded<Option<DateTime<Utc>>> {
    match text(raw) {
        None => Ok(None),
        Some(raw) => super::parse_datetime(raw)
            .map(Some)
            .map_err(|e| DecodeError::new(table, row_id, format!("{column}: {e}"))),
    }
}

/// A required timestamp column.
fn required_timestamp(
    table: &str,
    row_id: impl std::fmt::Display + Copy,
    column: &str,
    raw: &str,
) -> Decoded<DateTime<Utc>> {
    super::parse_datetime(raw)
        .map_err(|e| DecodeError::new(table, row_id, format!("{column}: {e}")))
}

// ---------------------------------------------------------------------------
// Tasks
// ---------------------------------------------------------------------------

/// The store's `tasks` row as the board's [`Task`].
pub fn task(row: &bindings::Task) -> Decoded<Task> {
    const T: &str = "tasks";
    let refuse = |detail: String| DecodeError::new(T, row.id, detail);

    let status = TaskStatus::parse(&row.status)
        .ok_or_else(|| refuse(format!("unknown status {:?}", row.status)))?;
    let sub_status = SubStatus::parse(&row.sub_status)
        .ok_or_else(|| refuse(format!("unknown sub_status {:?}", row.sub_status)))?;
    let tag = task_tag(&row.tag).map_err(refuse)?;
    let wrap_up_mode = wrap_up_mode("wrap_up_mode", &row.wrap_up_mode).map_err(refuse)?;
    let model = task_model(&row.model).map_err(refuse)?;

    Ok(Task {
        id: TaskId(row.id),
        title: row.title.clone(),
        description: row.description.clone(),
        repo_path: row.repo_path.clone(),
        status,
        worktree: text(&row.worktree).map(str::to_owned),
        migrated_worktree: text(&row.migrated_worktree).map(str::to_owned),
        // The live-session facts are the current agent's (agents A4): the
        // stored Task row's columns are never written and never read here.
        // `SharedRows` lays the agent's over this default when it hands the
        // task out (`models::with_session_of`).
        tmux_window: None,
        dispatch_session_id: None,
        host: text(&row.host).map(str::to_owned),
        plan_path: text(&row.plan_path).map(str::to_owned),
        epic_id: id(row.epic_id).map(EpicId),
        sub_status,
        url: url_pair(&row.url, &row.url_type).map_err(refuse)?,
        tag,
        // NOT sentinel-encoded, and the one column in this table that is not.
        // `sort_order` is a real integer whose zero is meaningful — it is the
        // top of a column — so it stayed an `Option` in the module and nothing
        // subscribes by it. See the Phase 4 note in the migration plan.
        sort_order: row.sort_order,
        base_branch: row.base_branch.clone(),
        external_id: text(&row.external_id).map(str::to_owned),
        labels: labels(T, row.id, &row.labels)?,
        created_at: required_timestamp(T, row.id, "created_at", &row.created_at)?,
        updated_at: required_timestamp(T, row.id, "updated_at", &row.updated_at)?,
        last_pre_tool_use_at: None,
        last_notification_at: None,
        last_peer_message_sent_at: timestamp(
            T,
            row.id,
            "last_peer_message_sent_at",
            &row.last_peer_message_sent_at,
        )?,
        last_peer_message_received_at: timestamp(
            T,
            row.id,
            "last_peer_message_received_at",
            &row.last_peer_message_received_at,
        )?,
        wrap_up_mode,
        model,
        code_mode_off: row.code_mode_off,
        auto_run_plan: row.auto_run_plan,
        phoenix: row.phoenix,
        schedule: text(&row.schedule).map(str::to_owned),
        next_due: timestamp(T, row.id, "next_due", &row.next_due)?,
        schedule_error: text(&row.schedule_error).map(str::to_owned),
        live_subagents: 0,
        stop_pending: false,
        stop_pending_at: None,
        background_work: BackgroundWork::default(),
        session_busy: false,
        waiting_on_approval: false,
        window_launch: 0,
        // The current agent's name too, laid over the same way.
        agent_name: None,
        completed_at: timestamp(T, row.id, "completed_at", &row.completed_at)?,
    })
}

/// `url` and `url_type` are one value or neither.
///
/// A url without a type (or the reverse) is a row the application cannot
/// produce, so it fails rather than being coerced to `None` — for the same reason
/// every decoder here refuses an inconsistent pair.
fn url_pair(url: &str, url_type: &str) -> Result<Option<TaskUrl>, String> {
    match (text(url), text(url_type)) {
        (None, None) => Ok(None),
        (Some(url), Some(raw)) => {
            let url_type =
                UrlType::parse(raw).ok_or_else(|| format!("unknown url_type {raw:?}"))?;
            Ok(Some(TaskUrl::new(url.to_owned(), url_type)))
        }
        (url, url_type) => Err(format!("inconsistent url={url:?} url_type={url_type:?}")),
    }
}

/// The store's `archived_tasks` record (`core.allium: ArchivedTask`), read
/// through the `read_archived_task`/`list_archived_tasks` procedures.
pub fn archived_task(row: &bindings::ArchivedTask) -> Decoded<ArchivedTask> {
    const T: &str = "archived_tasks";
    let refuse = |detail: String| DecodeError::new(T, row.id, detail);
    let tag = task_tag(&row.tag).map_err(refuse)?;
    Ok(ArchivedTask {
        id: TaskId(row.id),
        title: row.title.clone(),
        description: row.description.clone(),
        repo_path: row.repo_path.clone(),
        base_branch: row.base_branch.clone(),
        tag,
        url: url_pair(&row.url, &row.url_type).map_err(refuse)?,
        plan_path: text(&row.plan_path).map(str::to_owned),
        epic_id: id(row.epic_id).map(EpicId),
        epic_title: text(&row.epic_title).map(str::to_owned),
        agent_name: text(&row.agent_name).map(str::to_owned),
        created_at: required_timestamp(T, row.id, "created_at", &row.created_at)?,
        completed_at: timestamp(T, row.id, "completed_at", &row.completed_at)?,
        archived_at: required_timestamp(T, row.id, "archived_at", &row.archived_at)?,
    })
}

/// An optional tag column: `""` is none, anything else must be a known tag.
fn task_model(raw: &str) -> Result<Option<TaskModel>, String> {
    text(raw)
        .map(|raw| TaskModel::parse(raw).ok_or_else(|| format!("unknown model {raw:?}")))
        .transpose()
}

fn wrap_up_mode(column: &str, raw: &str) -> Result<Option<WrapUpMode>, String> {
    text(raw)
        .map(|raw| WrapUpMode::parse(raw).ok_or_else(|| format!("unknown {column} {raw:?}")))
        .transpose()
}

fn task_tag(raw: &str) -> Result<Option<TaskTag>, String> {
    text(raw)
        .map(|raw| TaskTag::parse(raw).ok_or_else(|| format!("unknown tag {raw:?}")))
        .transpose()
}

/// A window name an orchestrator row must carry well-formed when it carries
/// one: read as windowless, a live orchestrator reads as not live.
fn strict_tmux_window(
    table: &str,
    row_id: impl std::fmt::Display + Copy,
    raw: &str,
) -> Decoded<Option<TmuxWindow>> {
    text(raw)
        .map(|raw| {
            TmuxWindow::from_owned(raw.to_owned()).map_err(|raw| {
                DecodeError::new(
                    table,
                    row_id,
                    format!("tmux_window: not a window name {raw:?}"),
                )
            })
        })
        .transpose()
}

/// A malformed window name is dropped, not refused.
///
/// The card is still worth drawing without it; refusing would take the whole
/// task off the board over a cosmetic field.
fn tmux_window(raw: &str) -> Option<TmuxWindow> {
    let raw = text(raw)?;
    match TmuxWindow::from_owned(raw.to_owned()) {
        Ok(window) => Some(window),
        Err(raw) => {
            // Counted, not only logged. `sync::decode_fallback_count` is the
            // process-wide gauge for "this board is quietly dropping data", and
            // a soft-fail that skipped it would leave that number reading zero
            // on the board's primary read path.
            let count = super::bump_decode_fallback();
            tracing::warn!(
                count,
                raw,
                "ignoring malformed tmux_window from the shared store"
            );
            None
        }
    }
}

/// Labels travel as a JSON array, the same encoding a snapshot dump carries,
/// so a dump moves in and out of the store untouched.
fn labels(table: &str, row_id: impl std::fmt::Display + Copy, raw: &str) -> Decoded<Vec<String>> {
    let Some(raw) = text(raw) else {
        return Ok(Vec::new());
    };
    serde_json::from_str::<Vec<String>>(raw)
        .map_err(|e| DecodeError::new(table, row_id, format!("labels: invalid JSON: {e}")))
}

// ---------------------------------------------------------------------------
// Epics
// ---------------------------------------------------------------------------

/// The store's `epics` row as the board's [`Epic`].
pub fn epic(row: &bindings::Epic) -> Decoded<Epic> {
    const T: &str = "epics";

    let status = TaskStatus::parse(&row.status)
        .ok_or_else(|| DecodeError::new(T, row.id, format!("unknown status {:?}", row.status)))?;
    let feed_role = FeedRole::parse(&row.feed_role).ok_or_else(|| {
        DecodeError::new(T, row.id, format!("unknown feed_role {:?}", row.feed_role))
    })?;
    let origin = EpicOrigin::parse(&row.origin)
        .ok_or_else(|| DecodeError::new(T, row.id, format!("unknown origin {:?}", row.origin)))?;
    let orchestrator_model = task_model(&row.orchestrator_model)
        .map_err(|why| DecodeError::new(T, row.id, format!("orchestrator_model: {why}")))?;
    let default_task_model = task_model(&row.default_task_model)
        .map_err(|why| DecodeError::new(T, row.id, format!("default_task_model: {why}")))?;

    Ok(Epic {
        id: EpicId(row.id),
        title: row.title.clone(),
        description: row.description.clone(),
        status,
        plan_path: text(&row.plan_path).map(str::to_owned),
        sort_order: row.sort_order,
        parent_epic_id: id(row.parent_epic_id).map(EpicId),
        feed_command: text(&row.feed_command).map(str::to_owned),
        feed_interval_secs: id(row.feed_interval_secs),
        group_by_repo: row.group_by_repo,
        feed_append_only: row.feed_append_only,
        feed_role,
        origin,
        orchestrator_model,
        default_task_model,
        ephemeral: row.ephemeral,
        created_at: required_timestamp(T, row.id, "created_at", &row.created_at)?,
        updated_at: required_timestamp(T, row.id, "updated_at", &row.updated_at)?,
        completed_at: timestamp(T, row.id, "completed_at", &row.completed_at)?,
    })
}

/// A `work_packages` row (`work-packages.allium: WorkPackage`).
pub fn work_package(row: &bindings::WorkPackage) -> Decoded<WorkPackage> {
    const T: &str = "work_packages";
    Ok(WorkPackage {
        id: WorkPackageId(row.id),
        title: row.title.clone(),
        description: row.description.clone(),
        sort_order: row.sort_order,
        created_by: text(&row.created_by).map(str::to_owned),
        created_at: required_timestamp(T, row.id, "created_at", &row.created_at)?,
        updated_at: required_timestamp(T, row.id, "updated_at", &row.updated_at)?,
    })
}

/// A `work_package_links` row. A kind this binary does not know is refused
/// rather than guessed: a link is two ids and a kind, and without the kind
/// the id names nothing.
pub fn work_package_link(row: &bindings::WorkPackageLink) -> Decoded<WorkPackageLink> {
    let item = WorkPackageItem::from_parts(&row.kind, row.item_id).ok_or_else(|| {
        DecodeError::new(
            "work_package_links",
            row.work_package_id,
            format!("unknown item kind {:?} in link {:?}", row.kind, row.id),
        )
    })?;
    Ok(WorkPackageLink {
        work_package_id: WorkPackageId(row.work_package_id),
        item,
    })
}

// ---------------------------------------------------------------------------
// The tables whose rows have no domain type of their own
// ---------------------------------------------------------------------------
//
// Decoded here rather than where they are stored, so that undoing a sentinel
// happens in ONE file. `SharedTable::sentinel_columns` is the declaration; this
// module is the only consumer of it on the read path, and a column moving off
// `""` should mean one place to change.
//
// Only `repo_paths` can fail: `default_wrap_up_mode` is its one enum.

/// The store's `repo_paths` row.
pub fn repo_path(row: &bindings::RepoPath) -> Decoded<RepoPathRow> {
    let default_wrap_up_mode = wrap_up_mode("default_wrap_up_mode", &row.default_wrap_up_mode)
        .map_err(|detail| DecodeError::new("repo_paths", row.id, detail))?;
    Ok(RepoPathRow {
        id: row.id,
        path: row.path.clone(),
        last_used: row.last_used.clone(),
        verify_command: text(&row.verify_command).map(str::to_owned),
        host: row.host.clone(),
        github_path: row.github_path.clone(),
        default_wrap_up_mode,
    })
}

/// The store's `repo_base_branches` row.
pub fn repo_base_branch(row: &bindings::RepoBaseBranch) -> RepoBaseBranchRow {
    RepoBaseBranchRow {
        id: row.id,
        repo_path: row.repo_path.clone(),
        branch: row.branch.clone(),
        last_used: row.last_used.clone(),
    }
}

// ---------------------------------------------------------------------------
// Learnings and retrievals (Phase 10, task #4914)
// ---------------------------------------------------------------------------

/// The store's `learnings` row as the board's [`Learning`].
///
/// No sentinel-undo here, unlike every table above: `detail`, `scope_ref`,
/// `source_task_id` and `last_upvoted_at` are genuine `Option`s on the module
/// side too, because nothing ever subscribes by filtering on one of them —
/// see the module's own doc comment on `Learning`.
pub fn learning(row: &bindings::Learning) -> Decoded<Learning> {
    const T: &str = "learnings";

    let kind = LearningKind::parse(&row.kind)
        .ok_or_else(|| DecodeError::new(T, row.id, format!("unknown kind {:?}", row.kind)))?;
    let scope = LearningScope::parse(&row.scope)
        .ok_or_else(|| DecodeError::new(T, row.id, format!("unknown scope {:?}", row.scope)))?;
    let status = LearningStatus::parse(&row.status).map_err(|e| DecodeError::new(T, row.id, e))?;
    let tags: Vec<String> = serde_json::from_str(&row.tags)
        .map_err(|e| DecodeError::new(T, row.id, format!("malformed tags {:?}: {e}", row.tags)))?;

    Ok(Learning {
        id: LearningId(row.id),
        kind,
        summary: row.summary.clone(),
        detail: row.detail.clone(),
        scope,
        scope_ref: row.scope_ref.clone(),
        tags,
        status,
        source_task_id: row.source_task_id.map(TaskId),
        upvote_count: row.upvote_count,
        last_upvoted_at: row
            .last_upvoted_at
            .as_deref()
            .map(|s| required_timestamp(T, row.id, "last_upvoted_at", s))
            .transpose()?,
        created_at: required_timestamp(T, row.id, "created_at", &row.created_at)?,
        updated_at: required_timestamp(T, row.id, "updated_at", &row.updated_at)?,
        author: row.author.clone(),
        sorted_at: Some(row.sorted_at.as_str())
            .filter(|s| !s.is_empty())
            .map(|s| required_timestamp(T, row.id, "sorted_at", s))
            .transpose()?,
    })
}

/// The store's `learning_retrievals` row as the board's [`LearningRetrieval`].
pub fn learning_retrieval(row: &bindings::LearningRetrieval) -> Decoded<LearningRetrieval> {
    const T: &str = "learning_retrievals";

    let source = RetrievalSource::parse(&row.source).map_err(|e| DecodeError::new(T, row.id, e))?;

    Ok(LearningRetrieval {
        id: row.id,
        task_id: TaskId(row.task_id),
        learning_id: LearningId(row.learning_id),
        source,
        retrieved_at: required_timestamp(T, row.id, "retrieved_at", &row.retrieved_at)?,
    })
}

// ---------------------------------------------------------------------------
// Usage summary (task #98756)
// ---------------------------------------------------------------------------

/// One group `own_usage_summary` returned, as the board's [`UsageSummary`].
///
/// No enum validation on `category`/`actor`: `UsageStore::query_usage`
/// returns them as bare strings, and parsing them into
/// `UsageCategory`/`UsageActor` is a concern of its callers.
pub fn usage_summary_row(row: &bindings::UsageSummaryRow) -> Decoded<UsageSummary> {
    const T: &str = "own_usage_summary";

    Ok(UsageSummary {
        category: row.category.clone(),
        action: row.action.clone(),
        detail: row.detail.clone(),
        actor: row.actor.clone(),
        count: row.count,
        last_used: required_timestamp(T, row.count, "last_used", &row.last_used)?,
    })
}

// ---------------------------------------------------------------------------
// Dispatch requests (`store-split.allium: DispatchRequest`)
// ---------------------------------------------------------------------------

/// The `kind` every dispatch request row carries. Wrap-up and exit-session
/// requests are their own table (`session_requests`), so any other kind here is
/// from a newer binary and is refused rather than misread.
const DISPATCH_REQUEST_KIND: &str = "dispatch";

/// The store's `dispatch_requests` row as the board's [`DispatchRequest`].
///
/// An unknown kind, mode, origin or state refuses the row: read as open, a
/// row from a newer binary would keep a spinner alive forever; read as
/// finished, it would raise a failure nobody caused.
pub fn dispatch_request(row: &bindings::DispatchRequest) -> Decoded<DispatchRequest> {
    const T: &str = "dispatch_requests";
    let refuse = |detail: String| DecodeError::new(T, row.id, detail);

    if row.kind != DISPATCH_REQUEST_KIND {
        return Err(refuse(format!("unknown kind {:?}", row.kind)));
    }
    let mode = DispatchMode::parse(&row.mode)
        .ok_or_else(|| refuse(format!("unknown mode {:?}", row.mode)))?;
    let origin = DispatchOrigin::parse(&row.origin)
        .ok_or_else(|| refuse(format!("unknown origin {:?}", row.origin)))?;
    let state = DispatchRequestState::parse(&row.state)
        .ok_or_else(|| refuse(format!("unknown state {:?}", row.state)))?;

    Ok(DispatchRequest {
        id: DispatchRequestId(row.id),
        task_id: TaskId(row.task_id),
        host: row.host.clone(),
        requested_by: row.requested_by.clone(),
        mode,
        origin,
        state,
        requested_at: required_timestamp(T, row.id, "requested_at", &row.requested_at)?,
        claimed_at: timestamp(T, row.id, "claimed_at", &row.claimed_at)?,
        finished_at: timestamp(T, row.id, "finished_at", &row.finished_at)?,
        reason: text(&row.reason).map(str::to_owned),
        worktree: text(&row.worktree).map(str::to_owned),
        tmux_window: tmux_window(&row.tmux_window),
        reused_worktree: row.reused_worktree,
        deadline: required_timestamp(T, row.id, "deadline", &row.deadline)?,
    })
}

// ---------------------------------------------------------------------------
// Agents (agents A1)
// ---------------------------------------------------------------------------

/// The store's `agents` row as the board's [`Agent`]. An unknown start mode,
/// state or end reason refuses the row rather than guessing: read as current
/// or as ended, a row from a newer binary would name the wrong session. An
/// assigned agent (A17) has never launched, so it has no start mode and no
/// start; any other state needs both.
pub fn agent(row: &bindings::Agent) -> Decoded<Agent> {
    const T: &str = "agents";
    let refuse = |detail: String| DecodeError::new(T, row.id, detail);

    let state = AgentState::parse(&row.state)
        .ok_or_else(|| refuse(format!("unknown state {:?}", row.state)))?;
    let launched = state != AgentState::Assigned;
    let start_mode = match text(&row.start_mode) {
        None => None,
        Some(mode) => Some(
            DispatchMode::parse(mode)
                .ok_or_else(|| refuse(format!("unknown start mode {mode:?}")))?,
        ),
    };
    let started_at = timestamp(T, row.id, "started_at", &row.started_at)?;
    if launched && (start_mode.is_none() || started_at.is_none()) {
        return Err(refuse(format!(
            "a {} agent needs a start mode and a start",
            row.state
        )));
    }
    let end_reason = match text(&row.end_reason) {
        None => None,
        Some(reason) => Some(
            AgentEndReason::parse(reason)
                .ok_or_else(|| refuse(format!("unknown end reason {reason:?}")))?,
        ),
    };

    Ok(Agent {
        dispatch_session_id: row
            .dispatch_session_id
            .map(crate::models::DispatchSessionId),
        id: AgentId(row.id),
        task_id: TaskId(row.task_id),
        name: row.name.clone(),
        host: row.host.clone(),
        start_mode,
        state,
        started_at,
        ended_at: timestamp(T, row.id, "ended_at", &row.ended_at)?,
        end_reason,
        tmux_window: tmux_window(&row.tmux_window),
        last_pre_tool_use_at: timestamp(
            T,
            row.id,
            "last_pre_tool_use_at",
            &row.last_pre_tool_use_at,
        )?,
        last_notification_at: timestamp(
            T,
            row.id,
            "last_notification_at",
            &row.last_notification_at,
        )?,
        live_subagents: row.live_subagents,
        stop_pending: row.stop_pending,
        stop_pending_at: timestamp(T, row.id, "stop_pending_at", &row.stop_pending_at)?,
        background_work: BackgroundWork {
            shells: row.background_shells,
            workflows: row.background_workflows,
            monitors: row.background_monitors,
            mcp_tasks: row.background_mcp_tasks,
        },
        session_busy: row.session_busy,
        waiting_on_approval: row.waiting_on_approval,
        window_launch: row.window_launch,
    })
}

// ---------------------------------------------------------------------------
// Session requests (`store-split.allium: SessionRequest`)
// ---------------------------------------------------------------------------

/// The store's `session_requests` row as the board's [`SessionRequest`].
///
/// An unknown kind, action or state refuses the row, as for dispatch requests:
/// read as open, a row from a newer binary would keep a `session_wrap-up` waiting
/// forever; read as finished, it would issue a token nobody earned. The
/// deadline is `""` on a row with no host work and decodes to `None`.
pub fn session_request(row: &bindings::SessionRequest) -> Decoded<SessionRequest> {
    const T: &str = "session_requests";
    let refuse = |detail: String| DecodeError::new(T, row.id, detail);

    let kind = SessionRequestKind::parse(&row.kind)
        .ok_or_else(|| refuse(format!("unknown kind {:?}", row.kind)))?;
    let action = WrapUpMode::parse(&row.action)
        .ok_or_else(|| refuse(format!("unknown action {:?}", row.action)))?;
    let state = SessionRequestState::parse(&row.state)
        .ok_or_else(|| refuse(format!("unknown state {:?}", row.state)))?;

    Ok(SessionRequest {
        id: SessionRequestId(row.id),
        task_id: TaskId(row.task_id),
        kind,
        action,
        host: row.host.clone(),
        requested_by: row.requested_by.clone(),
        state,
        requested_at: required_timestamp(T, row.id, "requested_at", &row.requested_at)?,
        claimed_at: timestamp(T, row.id, "claimed_at", &row.claimed_at)?,
        finished_at: timestamp(T, row.id, "finished_at", &row.finished_at)?,
        reason: text(&row.reason).map(str::to_owned),
        pr_url: text(&row.pr_url).map(str::to_owned),
        wrap_up_request: id(row.wrap_up_request).map(SessionRequestId),
        tmux_window: tmux_window(&row.tmux_window),
        deadline: timestamp(T, row.id, "deadline", &row.deadline)?,
    })
}

/// The store's `feed_requests` row as the board's [`FeedRequest`]. An unknown
/// kind or state refuses the row: read as open, a row from a newer binary would
/// be served wrongly.
pub fn feed_request(row: &bindings::FeedRequest) -> Decoded<FeedRequest> {
    const T: &str = "feed_requests";
    let refuse = |detail: String| DecodeError::new(T, row.id, detail);
    let kind = FeedRequestKind::parse(&row.kind)
        .ok_or_else(|| refuse(format!("unknown kind {:?}", row.kind)))?;
    let state = FeedRequestState::parse(&row.state)
        .ok_or_else(|| refuse(format!("unknown state {:?}", row.state)))?;
    Ok(FeedRequest {
        id: FeedRequestId(row.id),
        kind,
        host: row.host.clone(),
        epic_id: id(row.epic_id).map(EpicId),
        task_id: id(row.task_id).map(TaskId),
        repo_path: row.repo_path.clone(),
        worktree: text(&row.worktree).map(str::to_owned),
        tmux_window: tmux_window(&row.tmux_window),
        requested_by: row.requested_by.clone(),
        state,
        requested_at: required_timestamp(T, row.id, "requested_at", &row.requested_at)?,
        claimed_at: timestamp(T, row.id, "claimed_at", &row.claimed_at)?,
        finished_at: timestamp(T, row.id, "finished_at", &row.finished_at)?,
        reason: text(&row.reason).map(str::to_owned),
    })
}

// ---------------------------------------------------------------------------
// Orchestration (orchestrators.allium, step 1's rows)
// ---------------------------------------------------------------------------

/// The store's `host_orchestrations` row. `max_parallel` 0 is absence: the
/// epic follows the default limit. An unknown start rule refuses the row.
pub fn epic_orchestration(
    row: &bindings::HostOrchestration,
) -> Decoded<crate::models::EpicOrchestration> {
    const T: &str = "host_orchestrations";
    let rule = match row.start_rule.as_str() {
        "everything" => "may_mark_ready", // Legacy storage only, never editor or MCP input.
        rule => rule,
    };
    let start_rule = crate::models::StartRule::parse(rule).ok_or_else(|| {
        DecodeError::new(
            T,
            row.id,
            format!("unknown start rule {:?}", row.start_rule),
        )
    })?;
    Ok(crate::models::EpicOrchestration {
        epic_id: EpicId(row.epic_id),
        host: row.host.clone(),
        start_rule,
        max_parallel: id(row.max_parallel),
        switched_on_at: required_timestamp(T, row.id, "switched_on_at", &row.switched_on_at)?,
        closing_requested_at: if row.closing_pending {
            row.last_closed_at.clone()
        } else {
            String::new()
        },
    })
}

/// The store's `orchestrators` row.
pub fn orchestrator(row: &bindings::Orchestrator) -> Decoded<crate::models::Orchestrator> {
    const T: &str = "orchestrators";
    Ok(crate::models::Orchestrator {
        migrated_directory: row.migrated_directory.clone(),
        dispatch_session_id: row
            .dispatch_session_id
            .map(crate::models::DispatchSessionId),
        id: row.id,
        epic_id: EpicId(row.epic_id),
        host: row.host.clone(),
        name: row.name.clone(),
        tmux_window: strict_tmux_window(T, row.id, &row.tmux_window)?,
        started_at: timestamp(T, row.id, "started_at", &row.started_at)?,
        restarted_once: row.restarted_once,
        session_died: row.session_died,
        last_turn_at: timestamp(T, row.id, "last_turn_at", &row.last_turn_at)?,
        restart_asked_at: timestamp(T, row.id, "restart_asked_at", &row.restart_asked_at)?,
    })
}

/// The store's `board_orchestrators` row.
pub fn board_orchestrator(
    row: &bindings::BoardOrchestrator,
) -> Decoded<crate::models::BoardOrchestrator> {
    const T: &str = "board_orchestrators";
    Ok(crate::models::BoardOrchestrator {
        dispatch_session_id: row
            .dispatch_session_id
            .map(crate::models::DispatchSessionId),
        id: row.id,
        host: row.host.clone(),
        name: row.name.clone(),
        tmux_window: strict_tmux_window(T, row.id, &row.tmux_window)?,
        started_at: timestamp(T, row.id, "started_at", &row.started_at)?,
        restarted_once: row.restarted_once,
        session_died: row.session_died,
        last_turn_at: timestamp(T, row.id, "last_turn_at", &row.last_turn_at)?,
        operator_opened: row.operator_opened,
        restart_asked_at: timestamp(T, row.id, "restart_asked_at", &row.restart_asked_at)?,
    })
}

/// The store's `board_log` row. An unknown kind refuses the row.
pub fn board_log_entry(row: &bindings::BoardLogEntry) -> Decoded<crate::models::BoardLogEntry> {
    const T: &str = "board_log";
    Ok(crate::models::BoardLogEntry {
        id: row.id,
        host: row.host.clone(),
        at: required_timestamp(T, row.id, "at", &row.at)?,
        kind: row
            .kind
            .parse()
            .map_err(|e| DecodeError::new(T, row.id, format!("kind: {e}")))?,
        item_id: (row.item_id != 0).then_some(row.item_id),
        epic_id: (row.epic_id != 0).then_some(EpicId(row.epic_id)),
        text: row.text.clone(),
    })
}

/// The store's `orchestrator_log` row. An unknown kind refuses the row.
pub fn orchestrator_log_entry(
    row: &bindings::OrchestratorLogEntry,
) -> Decoded<crate::models::OrchestratorLogEntry> {
    const T: &str = "orchestrator_log";
    Ok(crate::models::OrchestratorLogEntry {
        id: row.id,
        epic_id: EpicId(row.epic_id),
        host: row.host.clone(),
        at: required_timestamp(T, row.id, "at", &row.at)?,
        kind: row
            .kind
            .parse()
            .map_err(|e| DecodeError::new(T, row.id, format!("kind: {e}")))?,
        task_id: (row.task_id != 0).then_some(TaskId(row.task_id)),
        text: row.text.clone(),
        question: text(&row.question).map(str::to_string),
        trouble: text(&row.trouble).map(str::to_string),
    })
}

/// The store's `task_changes` row. An unknown field or actor refuses the row.
pub fn task_change(row: &bindings::TaskChange) -> Decoded<crate::models::TaskChange> {
    const T: &str = "task_changes";
    Ok(crate::models::TaskChange {
        id: row.id,
        task_id: TaskId(row.task_id),
        at: required_timestamp(T, row.id, "at", &row.at)?,
        field: row
            .field
            .parse()
            .map_err(|e| DecodeError::new(T, row.id, format!("field: {e}")))?,
        from: text(&row.from_value).map(str::to_string),
        to: text(&row.to_value).map(str::to_string),
        actor: crate::models::ChangeActor::parse(&row.actor).ok_or_else(|| {
            DecodeError::new(T, row.id, format!("actor: unknown actor {:?}", row.actor))
        })?,
    })
}

/// The store's `epic_notes` row.
pub fn epic_note(row: &bindings::EpicNote) -> Decoded<crate::models::EpicNote> {
    const T: &str = "epic_notes";
    Ok(crate::models::EpicNote {
        id: row.id,
        epic_id: EpicId(row.epic_id),
        host: row.host.clone(),
        text: row.text.clone(),
        done: row.done,
        written_at: required_timestamp(T, row.id, "written_at", &row.written_at)?,
    })
}

/// The store's `waiting_items` row.
pub fn waiting_item(row: &bindings::WaitingItem) -> Decoded<crate::models::WaitingItem> {
    const T: &str = "waiting_items";
    Ok(crate::models::WaitingItem {
        id: row.id,
        epic_id: id(row.epic_id).map(EpicId),
        host: row.host.clone(),
        task_id: (row.task_id != 0).then_some(TaskId(row.task_id)),
        about: row.about.clone(),
        tried: row.tried.clone(),
        options: row
            .options
            .iter()
            .flatten()
            .map(|o| crate::models::ItemOption {
                label: o.label.clone(),
                leads_to: o.leads_to.clone(),
                recommended: o.recommended,
            })
            .collect(),
        recommendation: row.recommendation.clone(),
        raised_at: required_timestamp(T, row.id, "raised_at", &row.raised_at)?,
        answer: item_answer(row)?,
        notified_at: timestamp(T, row.id, "notified_at", &row.notified_at)?,
        resolved_at: timestamp(T, row.id, "resolved_at", &row.resolved_at)?,
    })
}

/// A waiting item's answer, `None` while `answered_at` is blank.
fn item_answer(row: &bindings::WaitingItem) -> Decoded<Option<crate::models::ItemAnswer>> {
    const T: &str = "waiting_items";
    let Some(at) = timestamp(T, row.id, "answered_at", &row.answered_at)? else {
        return Ok(None);
    };
    let option = match row.answer_option {
        0 => None,
        n => Some(u32::try_from(n).map_err(|e| {
            DecodeError::new(
                T,
                row.id,
                format!("answer_option: {n} is not an option number ({e})"),
            )
        })?),
    };
    let by = row
        .answered_by
        .parse::<crate::models::AnsweredBy>()
        .map_err(|e| DecodeError::new(T, row.id, e))?;
    Ok(Some(crate::models::ItemAnswer {
        at,
        option,
        text: (!row.answer_text.is_empty()).then(|| row.answer_text.clone()),
        by,
        rule: (!row.answer_rule.is_empty()).then(|| row.answer_rule.clone()),
    }))
}

/// The store's `ready_marks` row. An unknown marker refuses the row.
pub fn ready_mark(row: &bindings::ReadyMark) -> Decoded<crate::models::ReadyMark> {
    const T: &str = "ready_marks";
    let marked_by = crate::models::ReadyMarker::parse(&row.marked_by).ok_or_else(|| {
        DecodeError::new(
            T,
            row.task_id,
            format!("unknown marker {:?}", row.marked_by),
        )
    })?;
    Ok(crate::models::ReadyMark {
        task_id: TaskId(row.task_id),
        marked_by,
        agent_name: text(&row.agent_name).map(str::to_owned),
        marked_at: required_timestamp(T, row.task_id, "marked_at", &row.marked_at)?,
    })
}
