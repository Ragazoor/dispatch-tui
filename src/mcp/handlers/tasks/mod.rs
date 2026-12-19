use std::collections::HashMap;

use serde::Deserialize;

use crate::mcp::McpState;
use crate::models::{
    Agent, EpicId, SubStatus, Task, TaskId, TaskModel, TaskStatus, TaskTag, UrlType, WrapUpMode,
};
use crate::service::{FieldUpdate, UpdateTaskParams};

// Promoted to pub(super) so sub-modules can `use super::{parse_args, ...}`
pub(super) use super::types::{
    deserialize_flexible_id, deserialize_nullable_flexible_id, deserialize_nullable_model,
    deserialize_nullable_wrap_up_mode, deserialize_optional_flexible_i64,
    deserialize_optional_flexible_id, deserialize_optional_limit, deserialize_optional_url_type,
    fetch_caller_task, parse_args, reject_alongside, service_err_to_response, tool_error,
    FlexibleId, JsonRpcResponse, StatusFilter, INTERNAL_ERROR, INVALID_PARAMS,
};

mod archived;
pub(super) mod complete_rows;
mod crud;
// `pub(super)` so the handler tests under `handlers::tests` can reach
// `dispatched_text`, the success wording `task_dispatch` pins.
pub(super) mod dispatch;
mod resume;
mod verify;
mod wrap_up;

pub(super) use crud::{
    handle_create_task, handle_task_search, handle_update_tasks, handle_usage_read,
};
pub(super) use dispatch::handle_dispatch_task;
pub(super) use resume::handle_resume_task;
pub(crate) use resume::{hand_resume_to_board, pane_refusal_text, unresumable, Unresumable};
pub(super) use verify::{handle_default_wrap_up_mode_set, handle_verify_command_set};
pub(super) use wrap_up::{handle_exit_session, handle_wrap_up};

// ---------------------------------------------------------------------------
// Typed argument structs (JSON-RPC layer)
// ---------------------------------------------------------------------------

/// Shared by the task_create schema and its missing-argument error.
pub(super) const CREATE_TASK_EPIC_HELP: &str = "epic_id is required. Use epic_search to find the \
    epic whose goal fits this task. If there is no clear match, ask the covering orchestrator \
    or else the operator and wait before filing. Pass null only for explicitly standalone work.";

mcp_args! {
    /// Arguments for one task of the `task_update` MCP tool (the handler adds `task_id` per id).
    ///
    /// The task-field set is declared exactly once, here: the struct, the
    /// tool's JSON input schema (`update_task_schema`, the base of `update_tasks_schema`)
    /// and the arg→[`UpdateTaskParams`] mapping (`apply_to_params`) all expand
    /// from this list. Adding a field means adding one line.
    ///
    /// `url` and `url_type` are `[manual]` because they validate as a pair —
    /// a non-empty `url` requires a `url_type`, and an empty `url` clears
    /// instead of setting. `task_id` is `[manual]` because it is consumed
    /// constructing the builder rather than applied to it.
    pub(super) struct UpdateTaskArgs;
    schema fn update_task_schema;
    apply fn apply_to_params(UpdateTaskParams);

    #[serde(deserialize_with = "deserialize_flexible_id")]
    required task_id: TaskId = [manual] {
        "type": "string",
        "description": "The task ID"
    };

    #[serde(default)]
    optional status: Option<TaskStatus> = [set(status)] {
        "type": "string",
        "description": "New status: backlog, running, review, or done.",
        "enum": crate::models::TaskStatus::MCP_UPDATABLE.iter().map(|s| s.as_str()).collect::<Vec<_>>()
    };

    #[serde(default)]
    optional plan_path: Option<String> = [set(plan_path, FieldUpdate::Set)] {
        "type": "string",
        "description": "Absolute file path to the implementation plan"
    };

    #[serde(default)]
    optional title: Option<String> = [set(title)] {
        "type": "string",
        "description": "New title for the task"
    };

    #[serde(default)]
    optional description: Option<String> = [set(description)] {
        "type": "string",
        "description": "New description for the task"
    };

    #[serde(default)]
    optional repo_path: Option<String> = [set(repo_path)] {
        "type": "string",
        "description": "New repository path for the task"
    };

    #[serde(default, deserialize_with = "deserialize_optional_flexible_i64")]
    optional sort_order: Option<i64> = [set(sort_order)] {
        "type": "integer",
        "description": "Display order within column (lower values appear first)"
    };

    #[serde(default)]
    optional url: Option<String> = [manual] {
        "type": "string",
        "description": "The task's link (PR, issue, security alert, or other). An empty string clears it; a non-empty one needs url_type."
    };

    #[serde(default, deserialize_with = "deserialize_optional_url_type")]
    optional url_type: Option<UrlType> = [manual] {
        "type": "string",
        "description": "Type of the url; 'pr' enables PR polling and merge.",
        "enum": crate::models::UrlType::ALL.iter().map(|u| u.as_str()).collect::<Vec<_>>()
    };

    // MCP tag semantics: absent = leave untouched, present = set. There is no
    // clear-via-MCP, so the inner `Some` is unconditional — the setter's
    // `Some(None)` (clear) is unreachable from this boundary.
    #[serde(default)]
    optional tag: Option<TaskTag> = [set(tag, |t| Some(Some(t)))] {
        "type": "string",
        "description": "Task tag: bug, feature, chore, pr-review, research, fix, dependabot, or release-please. Controls dispatch behavior.",
        "enum": super::dispatch::task_tag_enum_values()
    };

    #[serde(default)]
    optional sub_status: Option<SubStatus> = [set(sub_status)] {
        "type": "string",
        "description": "Sub-status within the current status column. Running: active, needs_input, stale, crashed. Review: awaiting_review, changes_requested, approved. Must be valid for the task's current (or new) status.",
        "enum": crate::models::SubStatus::MCP_ADVERTISED.iter().map(|s| s.as_str()).collect::<Vec<_>>()
    };

    #[serde(default, deserialize_with = "deserialize_optional_flexible_id")]
    optional epic_id: Option<EpicId> = [set(epic_id)] {
        "type": "string",
        "description": "Link this task to an epic by ID"
    };

    #[serde(default)]
    optional base_branch: Option<String> = [set_some(base_branch)] {
        "type": "string",
        "description": "The base branch for rebase and PR operations (e.g. 'main', 'develop')."
    };

    #[serde(default, deserialize_with = "deserialize_nullable_wrap_up_mode")]
    optional wrap_up_mode: Option<Option<WrapUpMode>> = [set(wrap_up_mode)] {
        "type": ["string", "null"],
        "description": "Pre-set the wrap-up action: 'rebase' (rebase onto base_branch), 'pr' (create a PR), or 'done' (mark done immediately). Pass null to clear.",
        "enum": crate::models::WrapUpMode::ALL.iter().map(|m| Some(m.as_str())).chain(std::iter::once(None)).collect::<Vec<Option<&str>>>()
    };

    #[serde(default, deserialize_with = "deserialize_nullable_model")]
    optional model: Option<Option<TaskModel>> = [set(model)] {
        "type": ["string", "null"],
        "description": "The model the task's agent launches on. Claude Code accepts 'haiku', 'sonnet', 'opus' or 'fable'. Codex CLI accepts 'gpt-6.3-astra' or 'gpt-6.2-astra'. A task with no model runs on opus. Takes effect at the agent's next launch. Pass null to clear.",
        "enum": crate::models::TaskModel::ALL.iter().map(|m| Some(m.as_str())).chain(std::iter::once(None)).collect::<Vec<Option<&str>>>()
    };

    #[serde(default)]
    optional auto_run_plan: Option<bool> = [set(auto_run_plan)] {
        "type": "boolean",
        "description": "When true and a plan_path is set, the dispatched agent implements the plan immediately instead of summarizing it and asking for confirmation first."
    };

    #[serde(default)]
    optional code_mode_off: Option<bool> = [set(code_mode_off)] {
        "type": "boolean",
        "description": "When true, the task's Claude Code agent starts without Claude Code's Code Mode, so it calls tools directly, turn by turn, instead of from scripts. Use it for a task whose agent must decide turn by turn, such as a game player. Takes effect at the agent's next launch. It does not change a Codex model's agent."
    };

    #[serde(default)]
    optional phoenix: Option<bool> = [set(phoenix)] {
        "type": "boolean",
        "description": "When true, completing this task automatically recreates it as a fresh backlog copy carrying the same settings, and the flag moves to that copy. Without a schedule nothing dispatches the copy, you do; with one, the copy runs on it."
    };

    #[serde(default)]
    optional schedule: Option<String> = [set(schedule, FieldUpdate::from_string)] {
        "type": "string",
        "description": "Run this task on a schedule: a five-field cron string read in UTC (minute hour day-of-month month day-of-week), e.g. '0 9 * * 1' for Mondays 09:00 UTC. A running board dispatches it when due, or as soon as one starts if the time passed. A phoenix task repeats on it; any other task runs once, so for a one-off give a cron matching that date. An empty string clears it."
    };

    // Not a Task field: the board person's own bookmark on the task
    // (`core.allium: Bookmark`), written through `set_bookmark`.
    #[serde(default)]
    optional bookmarked: Option<bool> = [manual] {
        "type": "boolean",
        "description": "Bookmark the task for the person whose board this is (true) or remove the bookmark (false). The task and every epic above it are marked on their board until it is removed or the task is done. A done task cannot be bookmarked."
    };

    // Not a Task field: the task's ready mark (`core.allium: ReadyMark`),
    // written after the fields.
    #[serde(default)]
    optional ready: Option<bool> = [manual] {
        "type": "boolean",
        "description": READY_DESCRIPTION
    };

    // Not a Task field: an orchestrator's close writes it to its epic's log.
    #[serde(default)]
    optional reason: Option<String> = [manual] {
        "type": "string",
        "description": "Only with status done, and only from an epic's orchestrator, which must give it: one line on why the task is no longer wanted (the operator scoped it out, its work landed elsewhere, or it is obsolete). The epic's log keeps it. An orchestrator closes only tasks of its own epic."
    };
}

/// The `ready` argument's one wording, on `task_create` and `task_update`.
macro_rules! ready_description {
    () => {
        "Mark the task ready (true) or not ready (false): both epic and board orchestrators start only marked tasks. Mark one ready only when the work is already wanted: the operator asked for it, or it is a step of the epic's plan. A new idea or a side finding is not marked ready. Only a backlog task can be ready, and the mark ends when the task leaves backlog. Orchestrators can set true only under may_mark_ready. An epic orchestrator may do so only in its own subtree."
    };
}

pub(super) const READY_DESCRIPTION: &str = ready_description!();

/// `task_create` adds what leaving it out means there.
pub(super) const READY_CREATE_DESCRIPTION: &str = concat!(
    ready_description!(),
    " Defaults to false: a new task is not ready."
);

/// The `task_update` input schema: `UpdateTaskArgs`' fields, with `task_ids` in place
/// of `task_id`, so the field set is declared once.
pub(super) fn update_tasks_schema() -> serde_json::Value {
    let mut schema = update_task_schema();
    if let Some(props) = schema["properties"].as_object_mut() {
        props.remove("task_id");
        props.insert(
            "task_ids".into(),
            serde_json::json!({
                "type": "array",
                "items": { "type": "string" },
                "minItems": 1,
                "description": "The tasks to update. Each is updated independently, whatever its status."
            }),
        );
    }
    schema["required"] = serde_json::json!(["task_ids"]);
    schema
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct TaskSearchArgs {
    /// The detail form: one task in full. Takes no other argument
    /// (`GetTaskViaMcp`).
    #[serde(default, deserialize_with = "deserialize_optional_flexible_id")]
    pub(super) task_id: Option<TaskId>,
    #[serde(default)]
    pub(super) status: Option<StatusFilter>,
    #[serde(default, deserialize_with = "deserialize_optional_flexible_id")]
    pub(super) epic_id: Option<EpicId>,
    #[serde(default)]
    pub(super) repo_paths: Option<Vec<String>>,
    #[serde(default)]
    pub(super) recursive: bool,
    #[serde(default)]
    pub(super) base_branch: Option<String>,
    #[serde(default)]
    pub(super) query: Option<String>,
    #[serde(default, deserialize_with = "deserialize_optional_limit")]
    pub(super) limit: Option<std::num::NonZeroUsize>,
    /// Keep only tasks this board's person has bookmarked (true) or has not
    /// (false). Not a scope filter.
    #[serde(default)]
    pub(super) bookmarked: Option<bool>,
    /// Keep only tasks whose display agent is in one of these states.
    #[serde(default)]
    pub(super) agent_state: Option<AgentStateFilter>,
    /// List archived (deleted) tasks instead of live ones
    /// (`ListArchivedTasksViaMcp`).
    #[serde(default)]
    pub(super) archived: bool,
    /// Keep tasks whose `updated_at` is at or after / strictly before this
    /// time (`mcp-task-tools.allium`: `TimeFilterInput`).
    #[serde(default)]
    pub(super) updated_after: Option<String>,
    #[serde(default)]
    pub(super) updated_before: Option<String>,
    /// The same bounds on `completed_at`.
    #[serde(default)]
    pub(super) completed_after: Option<String>,
    #[serde(default)]
    pub(super) completed_before: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CreateTaskWithEpicArgs {
    pub(super) title: String,
    pub(super) repo_path: String,
    #[serde(default)]
    pub(super) description: String,
    pub(super) plan_path: Option<String>,
    /// Double-Option distinguishes "absent" (→ outer None) from "explicit
    /// null" (→ Some(None): deliberately standalone, no epic). Absent is a
    /// refusal, not a default — `epic_id` is a required argument whose value
    /// may be null (EveryTaskNamesItsEpicOrNull, mcp-task-tools.allium).
    /// The handler gives the same selection guidance as the schema on omission.
    #[serde(default, deserialize_with = "deserialize_nullable_flexible_id")]
    pub(super) epic_id: Option<Option<EpicId>>,
    #[serde(default, deserialize_with = "deserialize_optional_flexible_i64")]
    pub(super) sort_order: Option<i64>,
    #[serde(default)]
    pub(super) tag: Option<TaskTag>,
    #[serde(default)]
    pub(super) base_branch: Option<String>,
    #[serde(default)]
    pub(super) wrap_up_mode: Option<WrapUpMode>,
    #[serde(default)]
    pub(super) model: Option<TaskModel>,
    #[serde(default)]
    pub(super) auto_run_plan: bool,
    #[serde(default)]
    pub(super) code_mode_off: bool,
    #[serde(default)]
    pub(super) phoenix: bool,
    #[serde(default)]
    pub(super) schedule: Option<String>,
    #[serde(default)]
    pub(super) signal: bool,
    /// The new task's ready mark (`CreateTaskViaMcp`). Absent is not ready.
    #[serde(default)]
    pub(super) ready: bool,
}

// WrapUpAction lives in `crate::mcp` — it's shared between session_wrap-up (whose
// request row records it) and session_exit (whose call must name the same
// one), not a handler-local concept. Re-exported here so callers in this
// module can keep referring to it unqualified.
pub(super) use crate::mcp::WrapUpAction;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct WrapUpArgs {
    #[serde(deserialize_with = "deserialize_flexible_id")]
    pub(super) task_id: TaskId,
    pub(super) action: WrapUpAction,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ExitSessionArgs {
    #[serde(deserialize_with = "deserialize_flexible_id")]
    pub(super) task_id: TaskId,
    /// The exit token: the id of the done wrap_up row. Sent as a string (the
    /// schema's type) or, by an agent that echoes the number it was shown, as
    /// an integer.
    #[serde(default, deserialize_with = "deserialize_token")]
    pub(super) token: Option<String>,
    #[serde(default)]
    pub(super) action: Option<WrapUpAction>,
    #[serde(default)]
    pub(super) pr_url: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SetDefaultWrapUpModeArgs {
    pub(super) repo_path: String,
    #[serde(default)]
    pub(super) mode: Option<WrapUpMode>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SetVerifyCommandArgs {
    pub(super) repo_path: String,
    pub(super) command: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DispatchTaskArgs {
    #[serde(deserialize_with = "deserialize_flexible_id")]
    pub(super) task_id: TaskId,
    #[serde(default)]
    pub(super) reason: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ResumeTaskArgs {
    #[serde(deserialize_with = "deserialize_flexible_id")]
    pub(super) task_id: TaskId,
    #[serde(default)]
    pub(super) message: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct QueryUsageArgs {
    #[serde(default)]
    pub(super) category: Option<String>,
    #[serde(default)]
    pub(super) actor: Option<String>,
    #[serde(default)]
    pub(super) since: Option<String>,
    #[serde(default, deserialize_with = "deserialize_optional_limit")]
    pub(super) limit: Option<std::num::NonZeroUsize>,
}

// ---------------------------------------------------------------------------
// Response formatting (presentation layer)
// ---------------------------------------------------------------------------

pub(super) async fn build_epic_titles(state: &McpState) -> HashMap<EpicId, String> {
    state
        .db
        .list_epics()
        .await
        .into_iter()
        .map(|e| (e.id, e.title))
        .collect()
}

/// The text `task_search` returns with `task_id` for `task`; `dispatch://task/self` serves the
/// same rendering (`task_detail_text` in the spec).
pub(super) async fn task_detail_text(state: &McpState, task: &Task) -> String {
    let one_task = [task.id];
    let (
        epic_titles,
        verify_command,
        dispatch_request,
        agent,
        bookmarks,
        mark,
        covered_by,
        orchestrators,
        log,
        changes,
    ) = tokio::join!(
        build_epic_titles(state),
        crate::dispatch::fetch_verify_command(&*state.db, &task.repo_path),
        state.db.latest_dispatch_request_for_task(task.id),
        async {
            let agents = state.db.list_agents().await;
            crate::models::display_agent(agents.iter().filter(|a| a.task_id == task.id)).cloned()
        },
        state.db.bookmarked_task_ids(),
        state.db.ready_mark(task.id),
        super::orchestration::covering(state, task.epic_id),
        state.db.list_orchestrators(),
        state.db.orchestrator_log_of_task(task.id),
        state.db.task_changes_of(&one_task)
    );
    #[expect(
        clippy::disallowed_methods,
        reason = "the read error is shown in the orchestration line below"
    )]
    let covering_orchestrators: Vec<_> = covered_by
        .as_ref()
        .ok()
        .and_then(Option::as_ref)
        .map(|(epic, _)| {
            orchestrators
                .into_iter()
                .filter(|o| o.epic_id == epic.id)
                .collect()
        })
        .unwrap_or_default();
    let orchestration = match (&mark, &covered_by) {
        (Ok(mark), Ok(covered_by)) => super::orchestration::task_lines(
            task.status,
            mark.as_ref(),
            covered_by.as_ref(),
            &covering_orchestrators,
        ),
        (Err(e), _) | (_, Err(e)) => format!("\nOrchestration: {e:#}"),
    };
    let hidden_line = super::hidden::HiddenHere::load(state).await.task_line(task);
    let verify_command = match verify_command {
        Ok(cmd) => cmd,
        Err(e) => Some(format!("unknown — {e:#}")),
    };
    let (dispatch_request, unreadable_request) = match dispatch_request {
        Ok(row) => (row, String::new()),
        Err(e) => (None, format!("\nDispatch request: {e:#}")),
    };
    let orchestration_lines = format!(
        "{unreadable_request}{hidden_line}{orchestration}{}{}",
        super::orchestrator_memory::task_log_lines(&log, task),
        super::orchestrator_memory::task_change_lines(&changes)
    );
    format_task_detail(
        task,
        agent.as_ref(),
        &epic_titles,
        verify_command.as_deref(),
        dispatch_request.as_ref(),
        bookmarks.contains(&task.id),
        &orchestration_lines,
    )
}

/// `GetTaskViaMcp`'s `[Dispatch request]` line: the task's most recent
/// dispatch request this board's subscription holds — its id, its state and,
/// when failed, its reason. How a `task_dispatch` caller whose wait ended while
/// the request was still pending learns how it ended.
fn dispatch_request_line(request: &crate::models::DispatchRequest) -> String {
    let mut line = format!(
        "\nDispatch request: #{} {}",
        request.id,
        request.state.as_str()
    );
    if let Some(reason) = &request.reason {
        line.push_str(&format!(" — {reason}"));
    }
    line
}

/// An agent's state as `task_search` shows it and filters on it
/// (`AgentIdentity`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ShownAgentState {
    Live,
    Paused,
    Unprovisioned,
    Kept,
    NotStarted,
    Ended,
}

impl ShownAgentState {
    const ALL: [Self; 6] = [
        Self::Live,
        Self::Paused,
        Self::Unprovisioned,
        Self::Kept,
        Self::NotStarted,
        Self::Ended,
    ];

    pub(super) fn of(agent: &Agent, task: &Task) -> Self {
        use crate::models::AgentState;
        match agent.state {
            AgentState::Assigned => Self::NotStarted,
            AgentState::Ended => Self::Ended,
            AgentState::Current if agent.is_live() => Self::Live,
            AgentState::Current
                if matches!(task.status, TaskStatus::Running | TaskStatus::Review) =>
            {
                if task.worktree.is_some() {
                    Self::Paused
                } else {
                    Self::Unprovisioned
                }
            }
            AgentState::Current => Self::Kept,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::NotStarted => "not started",
            other => other.wire(),
        }
    }

    pub(super) fn wire(self) -> &'static str {
        match self {
            Self::Live => "live",
            Self::Paused => "paused",
            Self::Unprovisioned => "unprovisioned",
            Self::Kept => "kept",
            Self::NotStarted => "not_started",
            Self::Ended => "ended",
        }
    }

    pub(super) fn wire_names() -> Vec<&'static str> {
        Self::ALL.iter().map(|s| s.wire()).collect()
    }

    fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|state| state.wire() == s)
    }
}

/// `task_search.agent_state`: one state or an array of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct AgentStateFilter(pub(super) Vec<ShownAgentState>);

impl<'de> Deserialize<'de> for AgentStateFilter {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        use serde::de::Error;
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum OneOrMany {
            One(String),
            Many(Vec<String>),
        }
        let names = match OneOrMany::deserialize(deserializer)? {
            OneOrMany::One(name) => vec![name],
            OneOrMany::Many(names) => names,
        };
        names
            .iter()
            .map(|name| {
                ShownAgentState::parse(name).ok_or_else(|| {
                    D::Error::custom(format!(
                        "Unknown agent_state: {name}. Valid values: {}",
                        ShownAgentState::wire_names().join(", ")
                    ))
                })
            })
            .collect::<Result<_, _>>()
            .map(AgentStateFilter)
    }
}

/// How many paused agents `GetEpicViaMcp`'s line names before it points at
/// `task_search` for the rest.
const PAUSED_AGENTS_NAMED: usize = 10;

/// `GetEpicViaMcp`'s paused agents line, with its leading newline: the paused
/// display agents of the tasks of the epic and its sub-epics. Empty when there
/// are none.
pub(super) async fn paused_agents_line(state: &McpState, epic: EpicId) -> String {
    let filter = crate::service::ListTasksFilter {
        statuses: Some(vec![TaskStatus::Running, TaskStatus::Review]),
        epic_id: Some(epic),
        recursive: true,
        ..Default::default()
    };
    let (tasks, agents) = tokio::join!(state.task_svc.list_tasks(filter), state.db.list_agents());
    let tasks = match tasks {
        Ok(tasks) => tasks,
        Err(e) => return format!("\nPaused agents: {e}"),
    };
    let shown = crate::models::display_agents_by_task(&agents);
    let mut paused: Vec<(TaskId, &str)> = tasks
        .iter()
        .filter_map(|t| shown.get(&t.id).map(|a| (t, *a)))
        .filter(|(t, a)| ShownAgentState::of(a, t) == ShownAgentState::Paused)
        .map(|(t, a)| (t.id, a.name.as_str()))
        .collect();
    if paused.is_empty() {
        return String::new();
    }
    paused.sort_by_key(|(id, _)| id.0);
    let named: Vec<String> = paused
        .iter()
        .take(PAUSED_AGENTS_NAMED)
        .map(|(id, name)| format!("{name} (#{id})"))
        .collect();
    let mut line = format!("\nPaused agents (with sub-epics): {}", named.join(", "));
    if paused.len() > PAUSED_AGENTS_NAMED {
        line.push_str(&format!(
            ", +{} more: task_search epic_id={} recursive=true agent_state=paused",
            paused.len() - PAUSED_AGENTS_NAMED,
            epic
        ));
    }
    line
}

fn format_task_detail(
    task: &Task,
    agent: Option<&Agent>,
    epic_titles: &HashMap<EpicId, String>,
    verify_command: Option<&str>,
    dispatch_request: Option<&crate::models::DispatchRequest>,
    bookmarked: bool,
    orchestration_lines: &str,
) -> String {
    let mut text = format!(
        "Task {id}: {title}\nStatus: {status}\nRepo: {repo}\nDescription: {desc}",
        id = task.id,
        title = task.title,
        status = task.status.as_str(),
        repo = task.repo_path,
        desc = task.description,
    );
    if let Some(agent) = agent {
        text.push_str(&format!(
            "\nAgent: {} ({})",
            agent.name,
            ShownAgentState::of(agent, task).label()
        ));
        if let Some(session) = agent.dispatch_session_id {
            text.push_str(&format!("\nSession UUID: {session}"));
        }
    }
    text.push_str(&format!("\nSub-status: {}", task.sub_status.as_str()));
    if let Some(epic_id) = task.epic_id {
        let epic_label = match epic_titles.get(&epic_id) {
            Some(title) => format!("{title} (#{epic_id})"),
            None => format!("#{epic_id}"),
        };
        text.push_str(&format!("\nEpic: {epic_label}"));
    }
    if let Some(ref tag) = task.tag {
        text.push_str(&format!("\nTag: {tag}"));
    }
    if let Some(ref plan) = task.plan_path {
        text.push_str(&format!("\nPlan: {plan}"));
    }
    if let Some(u) = &task.url {
        text.push_str(&format!("\n{}: {}", u.label(), u.url));
    }
    if let Some(ref worktree) = task.worktree {
        text.push_str(&format!("\nWorktree: {worktree}"));
    }
    text.push_str(&format!("\nBase branch: {}", task.base_branch));
    if let Some(ref tmux_window) = task.tmux_window {
        text.push_str(&format!("\nTmux window: {tmux_window}"));
    }
    if let Some(request) = dispatch_request {
        text.push_str(&dispatch_request_line(request));
    }
    if let Some(sort_order) = task.sort_order {
        text.push_str(&format!("\nSort order: {sort_order}"));
    }
    if let Some(cmd) = verify_command {
        text.push_str(&format!("\nVerify command: {cmd}"));
    }
    if let Some(wrap_up_mode) = task.wrap_up_mode {
        text.push_str(&format!("\nWrap-up mode: {wrap_up_mode}"));
    }
    // Always shown: a task with no model still launches on one
    // (mcp-task-tools.allium: GetTaskViaMcp).
    match task.model {
        Some(model) => text.push_str(&format!("\nModel: {model}")),
        None => text.push_str(&format!("\nModel: {} (default)", TaskModel::DEFAULT)),
    }
    // Reported here, where the `/wrap-up` skill reads the task, rather than only
    // at `session_wrap-up` — the last call of its sequence. An agent that learns the
    // refusal at the end has already run a retro and a commit nobody wanted.
    if let Some(block) = task.wrap_up_block() {
        text.push_str(&format!(
            "\nWrap-up: refused — {}",
            crate::service::wrap_up_block_message(task.id, block)
        ));
    }
    if task.code_mode_off {
        text.push_str("\nCode mode: off");
    }
    // Rendered only when set: it tells a wrapping-up agent it is finishing THIS
    // run of a recurring task, not the task itself, so notes for its successor
    // belong in the description and not only in the commit.
    if task.phoenix {
        text.push_str("\nPhoenix: yes — completing this task recreates it as a fresh backlog copy");
    }
    // schedules.allium; mcp-task-tools.allium: GetTaskViaMcp.
    if let Some(cron) = task.schedule.as_deref() {
        text.push_str(&format!("\nSchedule: {cron} (UTC)"));
        if let Some(due) = task.next_due {
            text.push_str(&format!(", next due {}", due.format("%Y-%m-%d %H:%M UTC")));
        }
    }
    if let Some(why) = task.schedule_error.as_deref() {
        text.push_str(&format!("\nSchedule error: {why}"));
    }
    // The board person's own bookmark (core.allium: Bookmark), shown only when
    // set (mcp-task-tools.allium: GetTaskViaMcp).
    if bookmarked {
        text.push_str("\nBookmarked: yes");
    }
    text.push_str(orchestration_lines);
    text.push_str(&format!("\nCreated: {}", utc_stamp(task.created_at)));
    text.push_str(&format!("\nUpdated: {}", utc_stamp(task.updated_at)));
    text
}

/// The plan's goal; `None` when the file is gone or states none.
async fn plan_goal(path: &str) -> anyhow::Result<Option<String>> {
    let content = match tokio::fs::read_to_string(path).await {
        Ok(content) => content,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let description = crate::plan::parse_plan(&content)?.description;
    Ok((!description.is_empty()).then_some(description))
}

/// A timestamp as the task detail views show it.
fn utc_stamp(at: chrono::DateTime<chrono::Utc>) -> String {
    at.format("%Y-%m-%d %H:%M:%S UTC").to_string()
}

/// The longest goal a list row shows, in characters.
const GOAL_LINE_CHARS: usize = 80;

/// `s` on one line: every run of whitespace, line breaks included, becomes one
/// space, and the ends are trimmed.
fn collapse_whitespace(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A goal for a list row (`ListTasksViaMcp`): one line, cut to
/// [`GOAL_LINE_CHARS`] characters with "..." appended when it was longer.
pub(super) fn goal_line(s: &str) -> String {
    let one = collapse_whitespace(s);
    match one.char_indices().nth(GOAL_LINE_CHARS) {
        Some((end, _)) => format!("{}...", &one[..end]),
        None => one,
    }
}

fn format_task_line(
    t: &Task,
    bookmarked: bool,
    ready: bool,
    hidden: bool,
    agent: Option<&Agent>,
    epic_titles: &HashMap<EpicId, String>,
    goal: &str,
) -> String {
    let tag_indicator = match t.tag {
        Some(tag) => format!(" [{}]", tag.as_str()),
        None => String::new(),
    };
    let agent_indicator = agent.map_or(String::new(), |a| {
        let session = a
            .dispatch_session_id
            .map(|id| format!(" session:{id}"))
            .unwrap_or_default();
        format!(
            " agent:{} ({}){session}",
            a.name,
            ShownAgentState::of(a, t).label()
        )
    });
    let epic_indicator = match t.epic_id {
        Some(eid) => match epic_titles.get(&eid) {
            Some(title) => format!(" (epic:{eid} {title})"),
            None => format!(" (epic:{eid})"),
        },
        None => String::new(),
    };
    let pr_part = t
        .url
        .as_ref()
        .map(|u| format!(" | {}: {}", u.label(), u.url))
        .unwrap_or_default();
    let goal_part = if goal.is_empty() {
        String::new()
    } else {
        format!(" | Goal: {goal}")
    };
    // mcp-task-tools.allium: ListTasksViaMcp, "bookmarked narrows to the board
    // person's bookmarks".
    let bookmark_indicator = if bookmarked { " bookmarked" } else { "" };
    let ready_indicator = if ready { " ready" } else { "" };
    // mcp-task-tools.allium: ListTasksViaMcp, "Hidden work is marked".
    let hidden_indicator = if hidden { " hidden" } else { "" };
    format!(
        "- [{}] {}{}{}{}{} ({}/{}){}{} | Base: {} | Updated: {} | Completed: {}{}{}",
        t.id,
        collapse_whitespace(&t.title),
        bookmark_indicator,
        ready_indicator,
        hidden_indicator,
        agent_indicator,
        t.status.as_str(),
        t.sub_status.as_str(),
        tag_indicator,
        epic_indicator,
        t.base_branch,
        super::time_filter::iso(t.updated_at),
        super::time_filter::iso_or_dash(t.completed_at),
        pr_part,
        goal_part,
    )
}

// ---------------------------------------------------------------------------
// Task tool handlers (thin wrappers over TaskService)
// ---------------------------------------------------------------------------

async fn reflection_nudge(db: &dyn crate::store::TaskReadStore) -> anyhow::Result<&'static str> {
    let enabled = db
        .get_setting_bool(crate::models::LEARNING_REFLECTION_KEY)
        .await?
        .unwrap_or(true);
    Ok(if enabled {
        " Before finishing, did you discover anything non-obvious about \
this repo or task? If so, call learning_record with a brief summary."
    } else {
        ""
    })
}

/// An exit token as the agent sent it: a string, or the integer the
/// `Exit token:` line showed.
fn deserialize_token<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Token {
        Text(String),
        Number(i64),
    }
    Ok(
        Option::<Token>::deserialize(deserializer)?.map(|t| match t {
            Token::Text(s) => s,
            Token::Number(n) => n.to_string(),
        }),
    )
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use crate::models::{Task, TaskBuilder};

    use super::format_task_detail;

    fn make_task(base_branch: &str) -> Task {
        TaskBuilder::new(1)
            .title("Test task")
            .description("A description")
            .base_branch(base_branch)
            .build()
    }

    fn make_agent(window: Option<&str>) -> crate::models::Agent {
        crate::models::Agent {
            dispatch_session_id: None,
            id: crate::models::AgentId(1),
            task_id: crate::models::TaskId(1),
            name: "ada".into(),
            host: String::new(),
            start_mode: Some(crate::models::DispatchMode::Dispatch),
            state: crate::models::AgentState::Current,
            started_at: Some(chrono::Utc::now()),
            ended_at: None,
            end_reason: None,
            tmux_window: window.map(|w| crate::models::TmuxWindow::parse(w).unwrap()),
            last_pre_tool_use_at: None,
            last_notification_at: None,
            live_subagents: 0,
            stop_pending: false,
            stop_pending_at: None,
            background_work: crate::models::BackgroundWork::default(),
            session_busy: false,
            waiting_on_approval: false,
            window_launch: 0,
        }
    }

    #[test]
    fn the_agent_state_label_covers_every_state() {
        use crate::models::{AgentState, TaskStatus};
        let with = |status: TaskStatus| {
            TaskBuilder::new(1)
                .status(status)
                .worktree(Some("/wt"))
                .build()
        };
        let bare = |status: TaskStatus| TaskBuilder::new(1).status(status).build();
        let running = with(TaskStatus::Running);
        let mut agent = make_agent(None);
        agent.state = AgentState::Assigned;
        assert_eq!(
            super::ShownAgentState::of(&agent, &running).label(),
            "not started"
        );
        agent.state = AgentState::Ended;
        assert_eq!(
            super::ShownAgentState::of(&agent, &running).label(),
            "ended"
        );
        agent.state = AgentState::Current;
        assert_eq!(
            super::ShownAgentState::of(&agent, &running).label(),
            "paused"
        );
        assert_eq!(
            super::ShownAgentState::of(&agent, &with(TaskStatus::Review)).label(),
            "paused"
        );
        assert_eq!(
            super::ShownAgentState::of(&agent, &bare(TaskStatus::Running)).label(),
            "unprovisioned"
        );
        assert_eq!(
            super::ShownAgentState::of(&agent, &bare(TaskStatus::Review)).label(),
            "unprovisioned"
        );
        assert_eq!(
            super::ShownAgentState::of(&agent, &with(TaskStatus::Done)).label(),
            "kept"
        );
        assert_eq!(
            super::ShownAgentState::of(&agent, &with(TaskStatus::Backlog)).label(),
            "kept"
        );
        assert_eq!(
            super::ShownAgentState::of(&make_agent(Some("task-1")), &with(TaskStatus::Done))
                .label(),
            "live"
        );
    }

    #[test]
    fn format_task_detail_shows_a_live_agent() {
        let agent = make_agent(Some("task-1"));
        let output = format_task_detail(
            &make_task("main"),
            Some(&agent),
            &HashMap::new(),
            None,
            None,
            false,
            "",
        );
        assert!(output.contains("\nAgent: ada (live)"), "{output}");
    }

    #[test]
    fn format_task_detail_shows_a_running_task_agent_with_no_window_as_paused() {
        let agent = make_agent(None);
        let mut task = make_task("main");
        task.status = crate::models::TaskStatus::Running;
        task.worktree = Some("/repo/.worktrees/1-test-task".into());
        let output =
            format_task_detail(&task, Some(&agent), &HashMap::new(), None, None, false, "");
        assert!(output.contains("\nAgent: ada (paused)"), "{output}");
    }

    #[test]
    fn format_task_line_names_a_live_agent() {
        let agent = make_agent(Some("task-1"));
        let line = super::format_task_line(
            &make_task("main"),
            false,
            false,
            false,
            Some(&agent),
            &HashMap::new(),
            "",
        );
        assert!(line.contains(" agent:ada (live)"), "{line}");
    }

    #[test]
    fn format_task_detail_includes_base_branch() {
        let task = make_task("develop");
        let output = format_task_detail(&task, None, &HashMap::new(), None, None, false, "");
        assert!(
            output.contains("Base branch: develop"),
            "expected 'Base branch: develop' in output, got:\n{output}"
        );
    }

    #[test]
    fn format_task_detail_includes_verify_command_when_set() {
        let task = make_task("main");
        let output = format_task_detail(
            &task,
            None,
            &HashMap::new(),
            Some("cargo test"),
            None,
            false,
            "",
        );
        assert!(
            output.contains("Verify command: cargo test"),
            "expected 'Verify command: cargo test' in output, got:\n{output}"
        );
    }

    /// rule-guidance.GetTaskViaMcp. The description is one sentence now and
    /// need not quote any label (naming the lines a wrapping-up agent reads is
    /// the /wrap-up skill's job). Whatever it does quote must still be a label
    /// the renderer emits: render a task carrying all of them, harvest every
    /// single-quoted label out of the live description, and require each to
    /// appear in the render.
    #[test]
    fn task_search_description_quotes_only_labels_the_renderer_emits() {
        let mut task = make_task("main");
        task.wrap_up_mode = Some(crate::models::WrapUpMode::Rebase);
        let output = format_task_detail(
            &task,
            None,
            &HashMap::new(),
            Some("cargo test"),
            None,
            false,
            "",
        );

        let defs = crate::mcp::handlers::dispatch::tool_definitions();
        let desc = defs["tools"]
            .as_array()
            .expect("tools array")
            .iter()
            .find(|t| t["name"] == "task_search")
            .expect("task_search must be advertised")["description"]
            .as_str()
            .expect("description is a string")
            .to_string();

        let quoted: Vec<&str> = desc
            .split('\'')
            .skip(1)
            .step_by(2)
            .filter(|q| *q != "Label: value")
            .collect();
        for label in quoted {
            assert!(
                output.contains(label),
                "task_search's description quotes '{label}', which format_task_detail never \
                 emits — the description has gone stale. Rendered:\n{output}"
            );
        }
    }

    #[test]
    fn format_task_detail_omits_verify_command_when_unset() {
        let task = make_task("main");
        let output = format_task_detail(&task, None, &HashMap::new(), None, None, false, "");
        assert!(
            !output.contains("Verify command"),
            "expected no 'Verify command' line in output, got:\n{output}"
        );
    }
}
