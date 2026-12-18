//! Turning the board's own types into the shared store's rows.
//!
//! Spec: `docs/specs/sync.allium`'s `BoardWritesThroughTheStore`.
//!
//! The mirror of [`super::decode`], and the reason the two are separate files
//! rather than one is that they are not inverses of each other. Decoding turns
//! a whole row into a whole [`crate::models::Task`]. Encoding has two jobs:
//! building a whole row for a CREATE, and turning a PATCH — which says nothing
//! at all about most fields — into the module's patch, where "say nothing" has
//! to survive the trip.
//!
//! # The two absences, and why they do not collapse
//!
//! `store::TaskPatch` is a double `Option`: `None` means "do not touch this
//! field", `Some(None)` means "set it to absent", `Some(Some(v))` means "set it
//! to v". The module's patch is a single `Option`, because absence in a COLUMN
//! is a sentinel there (`""`, `0`) rather than a null — see "Why almost nothing
//! here is `Option`" in `spacetime/module/README.md`.
//!
//! So the mapping is:
//!
//! | `store::TaskPatch` | module `TaskPatch` |
//! |---|---|
//! | `None` | `None` — untouched |
//! | `Some(None)` | `Some(<sentinel>)` — cleared |
//! | `Some(Some(v))` | `Some(v)` — set |
//!
//! The middle row is the one that is easy to get wrong, and getting it wrong is
//! invisible: `None` and `Some(None)` both LOOK like absence, and collapsing
//! them turns "clear this task's worktree" into "leave this task's worktree
//! alone" — a task the board thinks was released, still holding a checkout.
//!
//! `sort_order` is the exception, on both sides. It is genuinely nullable in
//! the module too (zero is a real sort order and null means "fall back to the
//! id"), so it stays doubly optional all the way through.

use crate::models::{CreateTaskRequest, TaskPatch, TaskStatus};
use crate::spacetime::bindings;

/// The module's spelling of an empty label list. Not `""`: the column holds
/// JSON, and [`super::decode`] reads `[]` for a task with no labels.
const NO_LABELS: &str = "[]";

/// `list` as the JSON array text the store keeps.
fn json_list(list: &[String]) -> String {
    #[expect(
        clippy::disallowed_methods,
        reason = "serializing a list of strings cannot fail"
    )]
    serde_json::to_string(list).unwrap_or_else(|_| NO_LABELS.to_string())
}

/// Map a patch field that may be cleared.
///
/// `clear` supplies the module's sentinel for the column, so each call site
/// names it rather than this function guessing one — `""` and `0` are both
/// sentinels and the compiler is the only thing that can tell which a column
/// wants.
fn nullable<T, U>(field: Option<Option<T>>, set: impl Fn(T) -> U, clear: U) -> Option<U> {
    match field {
        None => None,
        Some(None) => Some(clear),
        Some(Some(value)) => Some(set(value)),
    }
}

/// The timestamp format the store writes: the module's `SQLITE_TIMESTAMP`
/// (named for the store it replaced, whose rows it stays sortable with).
/// Spelled out rather than shared, because the module is a separate crate —
/// the thing that has to agree is the FORMAT, which both names state.
pub(crate) fn stamp(at: chrono::DateTime<chrono::Utc>) -> String {
    at.format("%Y-%m-%d %H:%M:%S%.3f").to_string()
}

/// The `BackgroundWork` argument `try_record_stop` takes.
pub(crate) fn background_work(work: crate::models::BackgroundWork) -> bindings::BackgroundWork {
    bindings::BackgroundWork {
        shells: work.shells,
        workflows: work.workflows,
        monitors: work.monitors,
        mcp_tasks: work.mcp_tasks,
    }
}

pub(crate) fn item_options(
    options: Vec<crate::models::ItemOption>,
) -> Vec<bindings::WaitingItemOption> {
    options
        .into_iter()
        .map(|o| bindings::WaitingItemOption {
            label: o.label,
            leads_to: o.leads_to,
            recommended: o.recommended,
        })
        .collect()
}

/// The `started_at` a subagent row carries: RFC 3339. That column is never compared across rows,
/// so it has no need of [`stamp`]'s sortable format.
pub(crate) fn subagent_started_at(at: chrono::DateTime<chrono::Utc>) -> String {
    at.to_rfc3339()
}

/// The `LearningVerdictInput` batch the `apply_learning_verdicts` reducer takes.
pub(super) fn verdict_inputs(
    verdicts: &[(crate::models::LearningId, crate::models::LearningVerdict)],
) -> Vec<bindings::LearningVerdictInput> {
    verdicts
        .iter()
        .map(|(id, verdict)| bindings::LearningVerdictInput {
            learning_id: id.0,
            verdict: verdict.as_str().to_string(),
        })
        .collect()
}

/// The module's `record_notification` mode string for a write that reaches
/// the store; `None` for [`NotificationWrite::Ignore`](crate::models::agent_events::NotificationWrite::Ignore), which never does.
pub(crate) fn notification_mode(write: crate::models::NotificationWrite) -> Option<&'static str> {
    use crate::models::NotificationWrite as W;
    match write {
        W::Ignore => None,
        W::Clear => Some("clear"),
        W::Raise => Some("raise"),
        W::RaiseIfNoOwnWorkLive => Some("raise_if_no_own_work_live"),
    }
}

/// The module's spelling of "no epic": zero.
pub(crate) fn epic_ref(epic: Option<crate::models::EpicId>) -> u128 {
    epic.map_or(0, |e| e.0)
}

/// The batch the `batch_patch_sub_status` reducer takes: one wire update per
/// `(task, sub-status)` pair.
pub(super) fn sub_status_updates(
    updates: &[(crate::models::TaskId, crate::models::SubStatus)],
) -> Vec<bindings::SubStatusUpdate> {
    updates
        .iter()
        .map(|(id, sub_status)| bindings::SubStatusUpdate {
            task_id: id.0,
            sub_status: sub_status.as_str().to_string(),
        })
        .collect()
}

/// Build the row a `create_task` reducer inserts.
///
/// `id` is zero, which is how `#[auto_inc]` is asked to generate one. Every
/// field the request does not carry gets the module's absent sentinel rather
/// than a plausible default, because a create is not a patch: a field left out
/// here is a field the caller said nothing about, and the row has to say
/// "nothing" rather than "the empty string happens to mean this".
pub fn create_task_row(
    req: &CreateTaskRequest<'_>,
    owner: &str,
    created_by: &str,
    now: &str,
) -> bindings::Task {
    bindings::Task {
        id: 0,
        title: req.title.to_string(),
        description: req.description.to_string(),
        repo_path: req.repo_path.to_string(),
        status: req.status.as_str().to_string(),
        worktree: String::new(),
        migrated_worktree: String::new(),
        tmux_window: String::new(),
        plan_path: req.plan.unwrap_or_default().to_string(),
        epic_id: req.epic_id.map(|e| e.0).unwrap_or(0),
        sub_status: crate::models::SubStatus::default_for(req.status)
            .as_str()
            .to_string(),
        tag: req.tag.map(|t| t.as_str().to_string()).unwrap_or_default(),
        sort_order: req.sort_order,
        created_at: now.to_string(),
        updated_at: now.to_string(),
        base_branch: req.base_branch.to_string(),
        external_id: String::new(),
        labels: NO_LABELS.to_string(),
        last_pre_tool_use_at: String::new(),
        last_notification_at: String::new(),
        wrap_up_mode: req
            .wrap_up_mode
            .map(|m| m.as_str().to_string())
            .unwrap_or_default(),
        url: String::new(),
        url_type: String::new(),
        pr_learnings_gate_shown_at: String::new(),
        auto_run_plan: req.auto_run_plan,
        live_subagents: 0,
        stop_pending: false,
        stop_pending_at: String::new(),
        // Dead columns kept only because this store's migrations cannot drop
        // one — see the `Task` struct's doc comment in
        // `spacetime/module/src/lib.rs`. Every new row gets the zero value;
        // nothing ever reads or patches them again.
        live_shells: 0,
        oldest_live_shell_started_at: String::new(),
        last_peer_message_sent_at: String::new(),
        last_peer_message_received_at: String::new(),
        phoenix: req.phoenix,
        host: String::new(),
        // `core.allium: OwnerTracksUserBoardTask`, enforced by the module's
        // `write_task`: a task with no epic names whose board it sits on, and a
        // task with one must not. Supplied here rather than derived in the
        // module because the module cannot know who is calling.
        owner: if req.epic_id.is_none() {
            owner.to_string()
        } else {
            String::new()
        },
        completed_at: String::new(),
        // Unlike `owner`, this survives epic membership — it is how
        // the `own_tasks` view finds this task
        // regardless of which epic it lands in. `core.allium: Task.created_by`.
        created_by: created_by.to_string(),
        // Retired (`agents.allium`, step A5): the column stays, blank and
        // unread, because the store cannot automigrate a removed column.
        alias: String::new(),
        // The store arms `next_due` from it and ignores anything sent for the
        // other two (`schedules.allium: SetSchedule`).
        schedule: req.schedule.unwrap_or_default().to_string(),
        model: req
            .model
            .map(|m| m.as_str().to_string())
            .unwrap_or_default(),
        next_due: String::new(),
        schedule_error: String::new(),
        // Written only by feed ingest (`feeds.allium: KeepWorkedOnFeedTask`).
        left_feed: false,
        code_mode_off: req.code_mode_off,
    }
}

/// Translate a patch into the module's.
///
/// Every field the board may patch appears here. A field absent from
/// `store::TaskPatch` — `live_subagents` and the rest of the denormalised
/// counters — is absent here too: those have dedicated writers on purpose, so
/// no handler can desync a count, and giving them a patch route would undo
/// that.
pub fn task_patch(patch: &TaskPatch<'_>) -> bindings::TaskPatch {
    bindings::TaskPatch {
        title: patch.title.map(str::to_string),
        description: patch.description.map(str::to_string),
        repo_path: patch.repo_path.map(str::to_string),
        status: patch.status.map(|s| s.as_str().to_string()),
        worktree: nullable(patch.worktree, str::to_string, String::new()),
        tmux_window: nullable(patch.tmux_window, |w| w.to_string(), String::new()),
        plan_path: nullable(patch.plan_path, str::to_string, String::new()),
        // Not patchable through `store::TaskPatch` — `set_task_epic_id` owns it,
        // because moving a task between epics has to recalculate both.
        epic_id: None,
        sub_status: patch.sub_status.map(|s| s.as_str().to_string()),
        tag: nullable(patch.tag, |t| t.as_str().to_string(), String::new()),
        sort_order: patch.sort_order,
        base_branch: patch.base_branch.map(str::to_string),
        external_id: nullable(patch.external_id, str::to_string, String::new()),
        labels: patch.labels.map(json_list),
        last_pre_tool_use_at: nullable(patch.last_pre_tool_use_at, stamp, String::new()),
        last_notification_at: nullable(patch.last_notification_at, stamp, String::new()),
        wrap_up_mode: nullable(
            patch.wrap_up_mode,
            |m| m.as_str().to_string(),
            String::new(),
        ),
        // ONE FIELD ON THIS SIDE, TWO COLUMNS ON THE OTHER, so both move
        // together or neither does. A patch that set one and left the other
        // produces the `inconsistent url=.. url_type=..` row the decoder
        // refuses outright — a task that vanishes from the board with no other
        // symptom.
        url: nullable(patch.url, |u| u.url.clone(), String::new()),
        url_type: nullable(
            patch.url,
            |u| u.url_type.as_str().to_string(),
            String::new(),
        ),
        pr_learnings_gate_shown_at: None,
        auto_run_plan: patch.auto_run_plan,
        live_subagents: None,
        stop_pending: patch.stop_pending,
        stop_pending_at: None,
        last_peer_message_sent_at: nullable(patch.last_peer_message_sent_at, stamp, String::new()),
        last_peer_message_received_at: nullable(
            patch.last_peer_message_received_at,
            stamp,
            String::new(),
        ),
        phoenix: patch.phoenix,
        // Not patchable: `core.allium: OwnerTracksUserBoardTask` ties it to
        // `epic_id`, and a patch that could move one without the other would be
        // a task on two boards or on none.
        owner: None,
        completed_at: nullable(patch.completed_at, stamp, String::new()),
        // `""` clears it (`schedules.allium: ClearSchedule`).
        schedule: nullable(patch.schedule, str::to_string, String::new()),
        // `""` clears it back to the default (`tasks.allium: SetModel`).
        model: nullable(patch.model, |m| m.as_str().to_string(), String::new()),
        code_mode_off: patch.code_mode_off,
    }
}

/// The status a create with no explicit one lands in.
///
/// Here rather than inlined so the create path and the tests name the same
/// thing.
pub const DEFAULT_CREATE_STATUS: TaskStatus = TaskStatus::Backlog;

// ---------------------------------------------------------------------------
// Epics
// ---------------------------------------------------------------------------

/// Build the row a `create_epic` reducer inserts.
///
/// Backlog and manual: `epics.allium: CreateEpic`. Those two are the epic's birth state rather than defaults the caller forgot, and
/// spelling them here keeps them out of the module — the store should not have
/// an opinion about what a new epic looks like.
pub fn create_epic_row(
    title: &str,
    description: &str,
    parent_epic_id: Option<crate::models::EpicId>,
    created_by: &str,
    now: &str,
) -> bindings::Epic {
    create_epic_row_with(
        title,
        description,
        parent_epic_id,
        None,
        None,
        None,
        None,
        None,
        false,
        created_by,
        now,
    )
}

/// What a new epic or work package writes into the dead `visibility` column:
/// the column's default (`spacetime-seed.allium: SharedTable`).
const DEAD_VISIBILITY: &str = "public";

/// [`create_epic_row`] carrying the optional birth configuration, so an epic
/// is created fully formed in one write. `feed_command: None` and
/// `feed_interval_secs: None` are the row's `""` and `0`.
#[expect(
    clippy::too_many_arguments,
    reason = "one argument per column of the row it encodes"
)]
pub fn create_epic_row_with(
    title: &str,
    description: &str,
    parent_epic_id: Option<crate::models::EpicId>,
    sort_order: Option<i64>,
    feed_command: Option<&str>,
    feed_interval_secs: Option<i64>,
    orchestrator_model: Option<crate::models::TaskModel>,
    default_task_model: Option<crate::models::TaskModel>,
    ephemeral: bool,
    created_by: &str,
    now: &str,
) -> bindings::Epic {
    bindings::Epic {
        id: 0,
        title: title.to_string(),
        description: description.to_string(),
        status: TaskStatus::Backlog.as_str().to_string(),
        plan_path: String::new(),
        sort_order,
        created_at: now.to_string(),
        updated_at: now.to_string(),
        auto_dispatch: false,
        parent_epic_id: parent_epic_id.map(|e| e.0).unwrap_or(0),
        feed_command: feed_command.unwrap_or_default().to_string(),
        feed_interval_secs: feed_interval_secs.unwrap_or(0),
        group_by_repo: false,
        feed_role: crate::models::FeedRole::None.as_str().to_string(),
        origin: crate::models::EpicOrigin::Manual.as_str().to_string(),
        feed_append_only: false,
        completed_at: String::new(),
        // An epic has no `owner` at all, so this is the only way
        // the `own_epics` view can find it before
        // anyone follows it. `core.allium: Epic.created_by`.
        created_by: created_by.to_string(),
        // Dead columns (`spacetime-seed.allium: SharedTable`): their defaults.
        workspace_id: 0,
        visibility: DEAD_VISIBILITY.to_string(),
        // Stamped by the module with the caller; never client-named.
        feed_command_set_by: String::new(),
        orchestrator_model: orchestrator_model
            .map(|m| m.as_str().to_string())
            .unwrap_or_default(),
        default_task_model: default_task_model
            .map(|m| m.as_str().to_string())
            .unwrap_or_default(),
        ephemeral,
        ongoing: false,
        next_step_item_id: 0,
    }
}

/// Translate an epic editor's switch change into the module's.
pub fn switch_change(change: crate::models::OrchestrationChange) -> bindings::SwitchChange {
    use crate::models::OrchestrationChange as C;
    let (kind, start_rule, max_parallel) = match change {
        C::On {
            start_rule,
            max_parallel,
        } => ("on", start_rule, max_parallel),
        C::Off => ("off", None, None),
        C::Settings {
            start_rule,
            max_parallel,
        } => ("settings", start_rule, max_parallel),
    };
    bindings::SwitchChange {
        kind: kind.to_string(),
        start_rule: start_rule.map(|r| r.as_str().to_string()),
        max_parallel,
    }
}

/// Translate an epic patch into the module's.
pub fn epic_patch(patch: &crate::models::EpicPatch<'_>) -> bindings::EpicPatch {
    bindings::EpicPatch {
        title: patch.title.map(str::to_string),
        description: patch.description.map(str::to_string),
        status: patch.status.map(|s| s.as_str().to_string()),
        plan_path: nullable(patch.plan_path, str::to_string, String::new()),
        sort_order: patch.sort_order,
        // `0` is the absent parent, not epic zero — `#[auto_inc]` never hands
        // out an id of zero, which is what makes the sentinel unreachable as a
        // real value.
        parent_epic_id: nullable(patch.parent_epic_id, |e| e.0, 0),
        feed_command: nullable(patch.feed_command, str::to_string, String::new()),
        feed_interval_secs: nullable(patch.feed_interval_secs, |v| v, 0),
        group_by_repo: patch.group_by_repo,
        feed_role: patch.feed_role.map(|r| r.as_str().to_string()),
        origin: patch.origin.map(|o| o.as_str().to_string()),
        feed_append_only: patch.feed_append_only,
        completed_at: nullable(patch.completed_at, stamp, String::new()),
        orchestrator_model: nullable(
            patch.orchestrator_model,
            |m| m.as_str().to_string(),
            String::new(),
        ),
        default_task_model: nullable(
            patch.default_task_model,
            |m| m.as_str().to_string(),
            String::new(),
        ),
        ephemeral: patch.ephemeral,
        board_orchestrator_edit: patch.board_orchestrator_edit,
        board_close_reason: patch.board_close_reason.map(str::to_string),
    }
}

/// The row `create_work_package` inserts, on the terms [`create_epic_row`]
/// states: every field is chosen here, and the store adds only the id.
pub fn create_work_package_row(
    title: &str,
    description: &str,
    created_by: &str,
    now: &str,
) -> bindings::WorkPackage {
    bindings::WorkPackage {
        id: 0,
        title: title.trim().to_string(),
        description: description.to_string(),
        sort_order: None,
        created_by: created_by.to_string(),
        created_at: now.to_string(),
        updated_at: now.to_string(),
        // Dead columns (`spacetime-seed.allium: SharedTable`): their defaults.
        workspace_id: 0,
        visibility: DEAD_VISIBILITY.to_string(),
    }
}

// ---------------------------------------------------------------------------
// Feed ingestion (Phase 6c)
// ---------------------------------------------------------------------------

/// Resolve one feed item into the fully-formed row the `ingest_feed`
/// reducer applies. Resolves each item as follows — `sub_status` from
/// `SubStatus::default_for(item.status)`, `url_type` inferred where the item
/// does not name one explicitly — so the reducer itself never has to know a
/// feed item's domain defaults; see the module's `FeedTaskUpsertItem` doc
/// comment for why that boundary is drawn here rather than there.
pub fn feed_task_upsert_item(
    item: &crate::models::FeedItem,
    repo_path: &str,
    base_branch: &str,
) -> bindings::FeedTaskUpsertItem {
    let (url, url_type) = match item.resolved_url_type() {
        Some(t) => (item.url.clone(), t.as_str().to_string()),
        None => (String::new(), String::new()),
    };
    bindings::FeedTaskUpsertItem {
        external_id: item.external_id.clone(),
        title: item.title.clone(),
        description: item.description.clone(),
        repo_path: repo_path.to_string(),
        status: item.status.as_str().to_string(),
        sub_status: crate::models::SubStatus::default_for(item.status)
            .as_str()
            .to_string(),
        base_branch: base_branch.to_string(),
        tag: item.tag.as_str().to_string(),
        labels: json_list(&item.labels),
        sort_order: item.sort_order,
        url,
        url_type,
        wrap_up_mode: item
            .wrap_up_mode
            .map(|m| m.as_str().to_string())
            .unwrap_or_default(),
    }
}

/// The wire form of one parsed feed item for `ingest_feed`: the task fields
/// of [`feed_task_upsert_item`] plus the signals the module routes by.
pub fn feed_ingest_item(
    item: &crate::models::FeedItem,
    repo_path: &str,
    base_branch: &str,
) -> bindings::FeedIngestItem {
    bindings::FeedIngestItem {
        item: feed_task_upsert_item(item, repo_path, base_branch),
        #[expect(
            clippy::disallowed_methods,
            reason = "a signal serializes to a JSON string; one that does not is not a name"
        )]
        signals: item
            .signals
            .iter()
            .filter_map(|s| serde_json::to_value(s).ok())
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect(),
    }
}

// ---------------------------------------------------------------------------
// Learnings and retrievals (Phase 10, task #4914)
// ---------------------------------------------------------------------------

/// Build the row `create_learning`'s reducer inserts.
///
/// No `owner`/`created_by` to stamp: which dispatches receive a learning is
/// decided by its own `scope`/`scope_ref`, not by who created it — see
/// `docs/specs/learnings.allium`'s Storage Backend section.
pub fn create_learning_row(
    row: &crate::models::CreateLearningRow<'_>,
    now: &str,
) -> bindings::Learning {
    bindings::Learning {
        id: 0,
        kind: row.kind.as_str().to_string(),
        summary: row.summary.to_string(),
        detail: row.detail.map(str::to_string),
        scope: row.scope.as_str().to_string(),
        scope_ref: row.scope_ref.map(str::to_string),
        tags: json_list(row.tags),
        status: crate::models::LearningStatus::Approved.as_str().to_string(),
        source_task_id: row.source_task_id.map(|t| t.0),
        upvote_count: 0,
        last_upvoted_at: None,
        created_at: now.to_string(),
        updated_at: now.to_string(),
        embedding: row.embedding.map(<[u8]>::to_vec),
        // `workspace_id` is a dead column; the store stamps `author` with the
        // caller (`store-split.allium: IdentitiesAreTheCallers`).
        workspace_id: 0,
        author: String::new(),
        sorted_at: String::new(),
    }
}

/// Translate a learning patch into the module's.
///
/// `embedding` is genuinely doubly optional on both sides — unlike every
/// other column this module maps, `Learning.embedding` is a real `Option`,
/// not a sentinel-bearing required column (see the module's own doc comment
/// on `Learning`), so there is no sentinel to collapse into and `nullable`
/// does not apply. `store::LearningPatch::embedding` is a single `Option<&[u8]>`
/// (there is no "clear the embedding" caller), so `Some(bytes)` becomes
/// `Some(Some(bytes))` — untouched stays `None`.
pub fn learning_patch(patch: &crate::models::LearningPatch<'_>) -> bindings::LearningPatch {
    bindings::LearningPatch {
        status: patch.status.map(|s| s.as_str().to_string()),
        summary: patch.summary.map(str::to_string),
        embedding: patch.embedding.map(|b| Some(b.to_vec())),
    }
}

// ---------------------------------------------------------------------------
// Usage events (Phase 11, task #4915)
// ---------------------------------------------------------------------------

/// Build the row `record_usage_event`'s reducer inserts.
pub fn usage_event_row(event: &crate::models::UsageEvent, now: &str) -> bindings::UsageEvent {
    bindings::UsageEvent {
        id: 0,
        recorded_at: now.to_string(),
        category: event.category.as_str().to_string(),
        action: event.action.clone(),
        detail: event.detail.clone(),
        actor: event.actor.as_str().to_string(),
        // The store stamps the caller; whatever is sent here is ignored.
        recorded_by: String::new(),
    }
}

pub(crate) fn delete_targets(
    targets: &[crate::models::TeardownTarget],
) -> Vec<bindings::DeleteTarget> {
    targets
        .iter()
        .map(|t| bindings::DeleteTarget {
            id: t.id.0,
            repo_path: t.repo_path.clone(),
            worktree: t.worktree.clone().unwrap_or_default(),
            tmux_window: t
                .tmux_window
                .as_ref()
                .map(|w| w.as_str().to_owned())
                .unwrap_or_default(),
        })
        .collect()
}
