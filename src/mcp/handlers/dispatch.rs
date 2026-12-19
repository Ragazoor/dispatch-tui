use crate::notify::notify;
use std::sync::Arc;

use axum::{
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
    Extension, Json,
};
use serde_json::{json, Value};

use crate::mcp::identity::{Caller, CallerIdentity, IdentityError};
use crate::mcp::trajectory;
use crate::mcp::McpState;
use chrono::Utc;

use super::board_orchestrator;
use super::context;
use super::epics;
use super::keybindings;
use super::learnings;
use super::managed_feeds;
use super::message;
use super::orchestrator_memory;
use super::people;
use super::review_command;
use super::tasks;
use super::types::{
    tool_error, JsonRpcRequest, JsonRpcResponse, INTERNAL_ERROR, INVALID_PARAMS, INVALID_REQUEST,
    METHOD_NOT_FOUND,
};
use super::usage_limit;
use super::work_packages;

/// MCP protocol version this server speaks natively.
const SERVER_PROTOCOL_VERSION: &str = "2025-06-18";

/// Older protocol versions we still understand. If a client offers one of these
/// during `initialize`, we echo it back so the session uses that version
/// (graceful downgrade per spec §Initialization).
const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &["2025-06-18", "2024-11-05"];

// ---------------------------------------------------------------------------
// Tool registry macro
// ---------------------------------------------------------------------------

/// How a tool touches state, declared beside its name in `mcp_tools!` so a new
/// tool cannot be registered without choosing one. Drives the MCP `annotations`
/// behaviour hints that `tools/list` advertises.
#[derive(Clone, Copy)]
pub(super) enum Access {
    /// Changes nothing.
    ReadOnly,
    /// Changes state; repeating the call may change it again.
    Write,
    /// Changes state; repeating the identical call leaves the same state.
    Idempotent,
    /// Removes or closes something no other call restores.
    Destructive,
}

/// Old tool name → the call that replaces it, as `(old, hint)`. The hint reads
/// after "<old> was renamed: ", e.g. `("get_task", "call task_search with task_id")`.
/// An old name is never registered, so it never appears in `tools/list`.
pub(super) const OLD_TOOL_NAMES: &[(&str, &str)] = &[
    ("get_task", "call task_search with task_id"),
    (
        "list_tasks",
        "call task_search. It no longer scopes to your own epic or hides your own task, so pass \
         epic_id, and it returns 50 rows unless limit says otherwise",
    ),
    ("create_task", "call task_create"),
    ("update_tasks", "call task_update"),
    ("update_task", "call task_update with task_ids: [id]"),
    ("dispatch_task", "call task_dispatch"),
    ("resume_task", "call task_resume"),
    ("wrap_up", "call session_wrap-up"),
    ("exit_session", "call session_exit"),
    ("record_learning", "call learning_record"),
    (
        "query_learnings",
        "call learning_search. It returns 10 entries unless limit says otherwise",
    ),
    (
        "rate_learning",
        "call learning_rate. It takes task_id and a ratings list of {learning_id, verdict}",
    ),
    ("delete_learning", "call learning_delete"),
    ("create_epic", "call epic_create"),
    (
        "list_epics",
        "call epic_search. It returns 50 rows unless limit says otherwise",
    ),
    ("update_epic", "call epic_update"),
    ("create_work_package", "call work-package_create"),
    ("list_work_packages", "call work-package_search"),
    (
        "update_work_package",
        "call work-package_update. To delete a package, call work-package_delete",
    ),
    ("set_verify_command", "call verify-command_set"),
    (
        "set_review_command",
        "call review-command_read to read it, review-command_set (command required) to set it",
    ),
    (
        "managed_feed_config",
        "call feed-config_read to read, feed-config_set (at least one field) to change",
    ),
    ("set_display_name", "call display-name_set"),
    ("query_usage", "call usage_read"),
    ("read_context", "call context_read"),
    (
        "list_keybindings",
        "call keybinding_search. With no arguments it returns an index of namespaces, so pass namespace or query for keys",
    ),
];

/// The error text for a `tools/call` to an unregistered name. A name in
/// `table` gets a second line naming the tool that replaced it.
pub(super) fn unknown_tool_message(name: &str, table: &[(&str, &str)]) -> String {
    match table.iter().find(|(old, _)| *old == name) {
        Some((old, hint)) => format!("Unknown tool: {name}\n{old} was renamed: {hint}"),
        None => format!("Unknown tool: {name}"),
    }
}

/// The MCP `annotations` object for a tool: a title and the four behaviour
/// hints. `openWorldHint` is false everywhere — no tool reaches outside dispatch.
pub(super) fn annotations(name: &str, access: Access) -> Value {
    let title = name
        .split(['_', '-'])
        .map(|w| {
            let mut c = w.chars();
            c.next()
                .map(|f| f.to_uppercase().chain(c).collect::<String>())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ");
    json!({
        "title": title,
        "readOnlyHint": matches!(access, Access::ReadOnly),
        "destructiveHint": matches!(access, Access::Destructive),
        "idempotentHint": matches!(access, Access::ReadOnly | Access::Idempotent),
        "openWorldHint": false
    })
}

/// Register all MCP tools in one place. Expands to:
/// - `fn tool_definitions() -> Value` — the JSON tool list
/// - `async fn dispatch_tool(...)` — the match dispatch
/// - `pub const TOOL_NAMES: &[&str]` — flat list of names
macro_rules! mcp_tools {
    (
        $(
            $kind:ident $access:ident $name:literal => $handler:path,
                $desc:literal,
                $schema:tt
        );+ $(;)?
    ) => {
        pub(super) fn tool_definitions() -> Value {
            json!({
                "tools": [
                    $(
                        {
                            "name": $name,
                            "description": $desc,
                            "inputSchema": $schema,
                            "annotations": annotations($name, mcp_tools!(@access $access))
                        }
                    ),+
                ]
            })
        }

        pub(super) async fn dispatch_tool(
            state: &McpState,
            id: Option<Value>,
            caller: &Caller,
            tool_name: &str,
            args: Value,
        ) -> JsonRpcResponse {
            match tool_name {
                $(
                    $name => mcp_tools!(@call $kind, $handler, state, id, caller, args),
                )+
                other => JsonRpcResponse::err(id, INVALID_PARAMS, unknown_tool_message(other, OLD_TOOL_NAMES)),
            }
        }

        pub const TOOL_NAMES: &[&str] = &[$($name),+];

        /// Whether `tool_name` is a registered tool that only reads.
        pub(super) fn is_read_only(tool_name: &str) -> bool {
            match tool_name {
                $(
                    $name => matches!(mcp_tools!(@access $access), Access::ReadOnly),
                )+
                _ => false,
            }
        }
    };

    (@access read_only) => { Access::ReadOnly };
    (@access write) => { Access::Write };
    (@access idempotent) => { Access::Idempotent };
    (@access destructive) => { Access::Destructive };

    (@call addressed, $handler:path, $state:expr, $id:expr, $caller:expr, $args:expr) => {
        $handler($state, $id, $caller, $args).await
    };
    (@call sync, $handler:path, $state:expr, $id:expr, $identity:expr, $args:expr) => {
        $handler($state, $id, &$identity.role, $args)
    };
    (@call async, $handler:path, $state:expr, $id:expr, $identity:expr, $args:expr) => {
        $handler($state, $id, &$identity.role, $args).await
    };
}

// ---------------------------------------------------------------------------
// Shared enum-schema derivations
//
// Each of these backs an MCP schema `"enum"` array in two separate tool
// definitions below. Factored out so the two call sites can't drift from
// each other, not for the (negligible) cost of computing a handful of
// `&'static str`s twice.
// ---------------------------------------------------------------------------

// `pub(super)` because the `task_update` schema is generated from the
// `mcp_args!` field list in `tasks::mod` and calls this from there. The helper
// stays here with its siblings rather than following its caller.
pub(super) fn task_tag_enum_values() -> Vec<&'static str> {
    crate::models::TaskTag::ALL
        .iter()
        .map(|t| t.as_str())
        .collect()
}

fn wrap_up_action_enum_values() -> Vec<&'static str> {
    crate::mcp::WrapUpAction::ALL
        .iter()
        .map(|a| a.as_str())
        .collect()
}

fn task_status_enum_values() -> Vec<&'static str> {
    crate::models::TaskStatus::ALL
        .iter()
        .map(|s| s.as_str())
        .collect()
}

fn rule_file_schema() -> Value {
    json!({
        "type": "string",
        "enum": ["general", "epic", "this_epic", "board", "repo"],
        "description": "Choose general for every orchestrator, epic for all epic orchestrators, this_epic for your epic alone, board for the board orchestrator or repo for one repository named by github_path. The board orchestrator can change only general and board."
    })
}

// ---------------------------------------------------------------------------
// Tool definitions & dispatch (generated by mcp_tools!)
// ---------------------------------------------------------------------------

mcp_tools! {
    async destructive "task_update" => tasks::handle_update_tasks,
        "Update one or many tasks. Pass task_ids (one id updates one task) plus the fields to set: \
status, sub_status, title, description, repo_path, plan_path, sort_order, url, url_type, tag, \
epic_id, base_branch, wrap_up_mode, model, code_mode_off, auto_run_plan, phoenix, schedule, bookmarked, and ready. At least one field \
must be provided; every field left out is untouched. An epic's orchestrator closes a task of its own epic \
with status done and reason, one line on why the task is no longer wanted; nobody else passes reason. Every named task is updated whatever its status; \
pick many ids with task_search (epic_id, recursive, status, base_branch), and check its reply for a last line saying rows were cut (it returns 50 unless limit says otherwise). With one id the reply is \
\"Task N updated (fields)\" or an error. With several it is not atomic: one line per task, success \
or failure, then a count.",
        (tasks::update_tasks_schema());

    async write "task_create" => tasks::handle_create_task,
        "Create a new task on the kanban board. Tasks always start in 'backlog' status. Your \
identity as caller is established by the transport, not by an argument — there is no \
caller_task_id to pass. epic_id is required. Unless the destination is specified, \
search across the board with epic_search by repo or topic. Read candidate descriptions with \
epic_search(epic_id) and choose by goal, even outside your own epic. If no goal clearly fits \
or several fit equally, ask the covering orchestrator or else the operator and wait before \
filing. Pass null only for explicitly standalone work.",
        {
            "type": "object",
            "properties": {
                "title": {
                    "type": "string",
                    "description": "Task title"
                },
                "repo_path": {
                    "type": "string",
                    "description": "Path to the repository for this task"
                },
                "description": {
                    "type": "string",
                    "description": "Task description (optional, defaults to empty)"
                },
                "plan_path": {
                    "type": "string",
                    "description": "Absolute file path to the implementation plan (optional)."
                },
                "epic_id": {
                    "type": ["string", "null"],
                    "description": tasks::CREATE_TASK_EPIC_HELP
                },
                "sort_order": {
                    "type": "integer",
                    "description": "Display order within column (lower values appear first)"
                },
                "tag": {
                    "type": "string",
                    "description": "Task tag: bug, feature, chore, pr-review, research, fix, dependabot, or release-please. Controls dispatch behavior.",
                    "enum": task_tag_enum_values()
                },
                "base_branch": {
                    "type": "string",
                    "description": "The base branch for rebase and PR operations (e.g. 'main', 'develop')."
                },
                "wrap_up_mode": {
                    "type": "string",
                    "description": "Pre-set the wrap-up action: 'rebase' (rebase onto base_branch), 'pr' (create a PR), or 'done' (mark done immediately). Omitted, the task takes its repository's default wrap-up mode when it has one.",
                    "enum": crate::models::WrapUpMode::ALL.iter().map(|m| m.as_str()).collect::<Vec<_>>()
                },
                "model": {
                    "type": "string",
                    "description": "The model the task's agent launches on. Claude Code accepts 'haiku', 'sonnet', 'opus' or 'fable'. Codex CLI accepts 'gpt-6.3-astra' or 'gpt-6.2-astra'. Omit to copy the nearest epic default at creation. Without one the task runs on opus.",
                    "enum": crate::models::TaskModel::ALL.iter().map(|m| m.as_str()).collect::<Vec<_>>()
                },
                "code_mode_off": {
                    "type": "boolean",
                    "description": "When true, the task's Claude Code agent starts without Claude Code's Code Mode, so it calls tools directly, turn by turn, instead of from scripts. Use it for a task whose agent must decide turn by turn, such as a game player. Takes effect at the agent's next launch. It does not change a Codex model's agent. Defaults to false."
                },
                "auto_run_plan": {
                    "type": "boolean",
                    "description": "When true and a plan_path is set, the dispatched agent implements the plan immediately instead of summarizing it and asking for confirmation first. Use only for a plan already reviewed. Defaults to false."
                },
                "phoenix": {
                    "type": "boolean",
                    "description": "When true, completing this task automatically recreates it as a fresh backlog copy carrying the same settings, and the flag moves to that copy. Without a schedule nothing dispatches the copy, you do; with one, the copy runs on it. Defaults to false."
                },
                "schedule": {
                    "type": "string",
                    "description": "Run this task on a schedule: a five-field cron string read in UTC (minute hour day-of-month month day-of-week), e.g. '0 9 * * 1' for Mondays 09:00 UTC. A running board dispatches it when due, or as soon as one starts if the time passed. A phoenix task repeats on it; any other task runs once, so for a one-off give a cron matching that date."
                },
                "signal": {
                    "type": "boolean",
                    "description": "When true, signal the user that a new task arrived: the new task and every epic on the path to it are marked on the board until the user enters the epic. Every known person is marked when the task is created. Ignored when epic_id is null. Defaults to false."
                },
                "ready": {
                    "type": "boolean",
                    "description": tasks::READY_CREATE_DESCRIPTION
                }
            },
            "required": ["title", "repo_path", "epic_id"]
        };

    async read_only "task_search" => tasks::handle_task_search,
        "Read tasks on the kanban board, in one of two forms. With task_id and no other argument it \
returns that one task in full, a deleted (archived) one included, and your own task too. Without \
task_id it lists tasks, one line per task, with the filters ANDed. The list has no scope of its \
own: nothing is derived from who calls, so a dispatched agent passes epic_id (its own is in its \
prompt) to see its epic, and its own task is listed like any other. Rows are sorted most recently \
updated first, ties by id descending, and at most 50 are returned unless limit says otherwise: a \
last line gives the count shown and how to narrow. Each row shows the base branch, the url \
under its own type label (PR, Issue, Security Alert or Link, with the number appended where there \
is one), the goal cut to about 80 characters on one line, and the updated and completed times \
(ISO 8601 UTC, - when it has not completed). An empty result names the filters it applied. To count \
tasks finished in a period, filter with completed_after and completed_before: the last change time \
also moves on later edits.",
        {
            "type": "object",
            "properties": {
                "task_id": {
                    "type": "string",
                    "description": "Return this one task in full (archived tasks too). It takes no other argument: every other argument below is for the list form and is refused alongside it."
                },
                "status": {
                    "description": "List form: filter by status. Single string or array of strings.",
                    "oneOf": [
                        { "type": "string", "enum": task_status_enum_values() },
                        { "type": "array", "items": { "type": "string", "enum": task_status_enum_values() } }
                    ]
                },
                "epic_id": {
                    "type": "string",
                    "description": "List form: filter to only tasks belonging to this epic itself; tasks of its sub-epics need recursive. Without it tasks of every epic are listed, whoever you are."
                },
                "repo_paths": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "List form: filter to tasks whose repo_path is in this list."
                },
                "recursive": {
                    "type": "boolean",
                    "description": "List form: also include tasks of every descendant epic of epic_id, which is every task that epic's orchestrator covers. Rejected without epic_id."
                },
                "base_branch": {
                    "type": "string",
                    "description": "The base branch for rebase and PR operations (e.g. main, develop). In the list form, lists only tasks whose base_branch is exactly this."
                },
                "query": {
                    "type": "string",
                    "description": "List form: text search over title and description. Split on spaces; every word must appear (any case, as part of a word) in the title or description. Combines with the other filters."
                },
                "limit": {
                    "type": "integer",
                    "minimum": 1,
                    "description": "List form: return at most this many rows. Defaults to 50. When rows are cut, the last line says how many were shown of how many; raise limit to see more."
                },
                "bookmarked": {
                    "type": "boolean",
                    "description": "List form: true lists only tasks the board's person has bookmarked; false only those they have not. Combines with the other filters. A bookmarked task's row says bookmarked after its title."
                },
                "archived": {
                    "type": "boolean",
                    "description": "List form: true lists archived (deleted) tasks instead of live ones, newest first, with their title, epic, agent and a description preview. epic_id, repo_paths, base_branch, query and limit apply; status, recursive, bookmarked, agent_state and the four time filters are rejected. Defaults to false."
                },
                "agent_state": {
                    "description": "List form: keep only tasks whose agent is in this state, the state each row shows after the agent's name: live (has a tmux window), paused (detached: no window, task running or review with a worktree), unprovisioned (no window, task running or review with no worktree, so nothing to resume), kept (no window, task done or backlog: it kept its worktree), not_started (shown as not started) or ended. Single string or array of strings. A task with no agent matches none. Combines with the other filters.",
                    "oneOf": [
                        { "type": "string", "enum": super::tasks::ShownAgentState::wire_names() },
                        { "type": "array", "items": { "type": "string", "enum": super::tasks::ShownAgentState::wire_names() } }
                    ]
                },
                "updated_after": {
                    "type": "string",
                    "description": "List form: keep only tasks whose last change time is at or after this time, an ISO 8601 time with a zone, like 2026-11-09T00:00:00Z or 2026-11-09T00:00:00+02:00. After includes the bound, before excludes it, so two windows never overlap. Combines with the other filters."
                },
                "updated_before": {
                    "type": "string",
                    "description": "List form: keep only tasks whose last change time is strictly before this time, an ISO 8601 time with a zone, like 2026-11-09T00:00:00Z or 2026-11-09T00:00:00+02:00. After includes the bound, before excludes it, so two windows never overlap. Combines with the other filters."
                },
                "completed_after": {
                    "type": "string",
                    "description": "List form: keep only tasks whose completion time (the last time the task entered done; a task that never completed is excluded) is at or after this time, an ISO 8601 time with a zone, like 2026-11-09T00:00:00Z or 2026-11-09T00:00:00+02:00. After includes the bound, before excludes it, so two windows never overlap. Combines with the other filters."
                },
                "completed_before": {
                    "type": "string",
                    "description": "List form: keep only tasks whose completion time (the last time the task entered done; a task that never completed is excluded) is strictly before this time, an ISO 8601 time with a zone, like 2026-11-09T00:00:00Z or 2026-11-09T00:00:00+02:00. After includes the bound, before excludes it, so two windows never overlap. Combines with the other filters."
                }
            }
        };

    async write "epic_create" => epics::handle_epic_create,
        "Create a new epic on the kanban board. Pass parent_epic_id to make it a sub-epic; leave it \
out for a root epic. By default an epic stays in Backlog until explicitly moved to Done. Set ephemeral to opt into automatic closure. Epics carry no repo_path — that lives on each subtask, and \
passing it here is rejected.",
        {
            "type": "object",
            "properties": {
                "title": { "type": "string", "description": "Epic title" },
                "description": { "type": "string", "description": "Epic description" },
                "sort_order": { "type": "integer", "description": "Display order within column (lower values appear first)" },
                "parent_epic_id": { "type": "string", "description": "Makes this a sub-epic of the epic with this id. Leave it out for a root epic." },
                "orchestrator_model": { "type": "string", "description": "The model the epic's orchestrator session launches on. Claude Code accepts 'haiku', 'sonnet', 'opus' or 'fable'. Codex CLI accepts 'gpt-6.3-astra' or 'gpt-6.2-astra'. Left out, the orchestrator runs on Claude Code's own default model. A sub-epic does not take its parent's.", "enum": crate::models::TaskModel::ALL.iter().map(|m| m.as_str()).collect::<Vec<_>>() },
                "ephemeral": { "type": "boolean", "description": "Automatically move to Done when every direct task and sub-epic is done and there is at least one child. Off by default except for repository groups." },
                "default_task_model": { "type": "string", "description": "Copied to new tasks in this epic and its sub-epics unless a nearer default or task model is set. Existing tasks keep their model. Omit for no local default.", "enum": crate::models::TaskModel::ALL.iter().map(|m| m.as_str()).collect::<Vec<_>>() },
            },
            "required": ["title"]
        };

    async read_only "epic_search" => epics::handle_epic_search,
        "List epics on the kanban board, one row each, with each sub-epic's parent id. With no \
arguments it lists the 50 most recently updated epics, newest first; a last line says when rows \
were cut and how to get the rest, and an empty result names the filters it applied. Pass parent_epic_id for that epic's direct children, plus \
recursive=true for its whole subtree. Pass query to search titles and descriptions. Use it to find an epic's ID when you only know its title. \
Pass epic_id instead for one epic in full: its description, status, plan, parent, feed settings \
and a count of its subtasks by status, but not the subtasks themselves — call task_search with \
epic_id for those. Each row shows the epic's updated and completed times (ISO 8601 UTC, '-' when it has not completed). Filter them with updated_after, updated_before, completed_after and completed_before.",
        {
            "type": "object",
            "properties": {
                "epic_id": { "type": "string", "description": "Return this one epic in full instead of a list. Takes no other argument, the time filters included." },
                "parent_epic_id": { "type": "string", "description": "List only the sub-epics of this epic." },
                "recursive": { "type": "boolean", "description": "With parent_epic_id, list every descendant rather than only direct children." },
                "query": {
                    "type": "string",
                    "description": "Text search over title and description. Split on spaces; every word must appear (any case, as part of a word) in the title or description. Combines with the other filters."
                },
                "limit": {
                    "type": "integer",
                    "minimum": 1,
                    "description": "Return at most this many rows. Default 50. Rows are sorted by last update, newest first. When rows are cut, the last line says how many were shown of how many."
                },
                "updated_after": {
                    "type": "string",
                    "description": "Keep only epics whose last change time is at or after this time, an ISO 8601 time with a zone, like 2026-11-09T00:00:00Z or 2026-11-09T00:00:00+02:00. After includes the bound, before excludes it, so two windows never overlap. Combines with the other filters."
                },
                "updated_before": {
                    "type": "string",
                    "description": "Keep only epics whose last change time is strictly before this time, an ISO 8601 time with a zone, like 2026-11-09T00:00:00Z or 2026-11-09T00:00:00+02:00. After includes the bound, before excludes it, so two windows never overlap. Combines with the other filters."
                },
                "completed_after": {
                    "type": "string",
                    "description": "Keep only epics whose completion time (the last time the epic entered done; an epic that never completed is excluded) is at or after this time, an ISO 8601 time with a zone, like 2026-11-09T00:00:00Z or 2026-11-09T00:00:00+02:00. After includes the bound, before excludes it, so two windows never overlap. Combines with the other filters."
                },
                "completed_before": {
                    "type": "string",
                    "description": "Keep only epics whose completion time (the last time the epic entered done; an epic that never completed is excluded) is strictly before this time, an ISO 8601 time with a zone, like 2026-11-09T00:00:00Z or 2026-11-09T00:00:00+02:00. After includes the bound, before excludes it, so two windows never overlap. Combines with the other filters."
                }
            }
        };

    async idempotent "epic_update" => epics::handle_epic_update,
        "Update an epic in place. Accepts title, description, status, plan_path, sort_order, \
parent_epic_id, orchestrator_model, default_task_model, ephemeral, and the feed settings feed_command, feed_interval_secs, \
group_by_repo and feed_append_only. Every field left out is untouched; the nullable ones take an explicit null to \
clear. Set status to done to close the epic. The board orchestrator can move epics between backlog and running and may close only idle epics with a reason. New or reopened work returns it to backlog. Re-parenting is cycle-checked and rejected if it would create a \
loop. The orchestrator arguments (orchestrator, start_rule, max_parallel) go in a call of their own: \
orchestrator true switches the epic's orchestrator on, false switches it off, and start_rule or \
max_parallel alone change the settings of one that is on. max_parallel 0 sets the limit back to \
the default.",
        {
            "type": "object",
            "properties": {
                "epic_id": { "type": "string", "description": "The epic ID" },
                "orchestrator": { "type": "boolean", "description": "Switch the epic's orchestrator on (true) or off (false). An orchestrator starts the epic's tasks, watches their agents and answers their questions; it covers the epic's whole subtree, so switching on is refused while an epic above or below has one. Switching off takes no start_rule or max_parallel." },
                "start_rule": { "type": "string", "description": "Both epic and board orchestrators start only marked backlog tasks. With may_mark_ready (the default when switching on) they can mark wanted tasks in the covered subtree. With marked_only they wait for a mark. An epic orchestrator cannot set its own start_rule.", "enum": crate::models::StartRule::ALL.iter().map(|r| r.as_str()).collect::<Vec<_>>() },
                "max_parallel": { "type": "integer", "minimum": 0, "description": "How many of the epic's task agents may run at once on a machine. Without it a newly switched-on epic follows the default of 3. In a settings change, 0 sets it back to that default." },
                "title": { "type": "string", "description": "New title" },
                "description": { "type": "string", "description": "New description" },
                "status": { "type": "string", "description": "New status: backlog, running, review, or done", "enum": crate::models::TaskStatus::ALL.iter().map(|s| s.as_str()).collect::<Vec<_>>() },
                "plan_path": { "type": "string", "description": "Path to the plan file" },
                "sort_order": { "type": "integer", "description": "Display order within column (lower values appear first)" },
                "feed_command": { "type": ["string", "null"], "description": "Shell command that emits JSON FeedItems to populate tasks. Adding a feed reopens a done epic. Pass null to clear the command." },
                "feed_interval_secs": { "type": ["integer", "null"], "description": "Polling interval in seconds (overrides the default). Minimum 60; a lower value is rejected. Pass null to clear (falls back to the 60s default)." },
                "group_by_repo": { "type": "boolean", "description": "When true, group feed tasks by repository path in the TUI. Pass false to disable grouping." },
                "feed_append_only": { "type": "boolean", "description": "When true, this epic's feed only ever adds tasks: one whose item is missing from a later emission is kept, not removed. For a feed whose source emits events that are never retracted (a log scan), where absence means nothing. Close such a task from the TUI once it is done: deleting it retires its external id under this epic forever, so an append-only feed never recreates it. Pass false to restore the default, where the feed mirrors its source and removes what the emission omits." },
                "parent_epic_id": { "type": ["string", "null"], "description": "Re-parent this epic under another epic by ID. Pass null to make it a root epic. Cycle detection prevents hierarchical loops." },
                "orchestrator_model": { "type": ["string", "null"], "description": "The model the epic's orchestrator session launches on. Claude Code accepts 'haiku', 'sonnet', 'opus' or 'fable'. Codex CLI accepts 'gpt-6.3-astra' or 'gpt-6.2-astra'. Pass null to clear it, so the orchestrator runs on Claude Code's own default model. Kept while the orchestrator is off; a change takes effect at the orchestrator's next session start. Not one of the orchestrator arguments: it goes with the other epic fields.", "enum": crate::models::TaskModel::ALL.iter().map(|m| Some(m.as_str())).chain(std::iter::once(None)).collect::<Vec<Option<&str>>>() },
                "ephemeral": { "type": "boolean", "description": "Automatically move to Done when every direct task and sub-epic is done and there is at least one child. Off by default except for repository groups." },
                "default_task_model": { "type": ["string", "null"], "description": "Copied to new tasks in this epic and its sub-epics unless a nearer default or task model is set. Existing tasks keep their model. Pass null to clear the local default, or omit to keep it.", "enum": crate::models::TaskModel::ALL.iter().map(|m| Some(m.as_str())).chain(std::iter::once(None)).collect::<Vec<Option<&str>>>() },
                "reason": { "type": "string", "description": "Board orchestrator only. Required with status done, in a call with no other edits. The board log records why this idle epic is no longer wanted." }
            },
            "required": ["epic_id"]
        };

    async write "work-package_create" => work_packages::handle_work_package_create,
        "Create a work package: a named group that links to tasks and epics which already exist, \
wherever they sit in the epic tree, so work spread across several epics can be followed as one \
board. A package only links; it never owns its items, and one item can belong to many packages. Pass \
link_task_ids and link_epic_ids to link items at once; every id is checked first, and an unknown \
one creates nothing. Returns the new package's id. To group new work under a parent, use \
epic_create instead.",
        {
            "type": "object",
            "properties": {
                "title": { "type": "string", "description": "Package title, for example the maintenance window it covers. Must not be blank." },
                "description": { "type": "string", "description": "Free-text notes, for example the plan for the window." },
                "link_task_ids": { "type": "array", "items": { "type": "string" }, "description": "Ids of existing tasks to link." },
                "link_epic_ids": { "type": "array", "items": { "type": "string" }, "description": "Ids of existing epics to link. A linked epic shows as one card; its subtasks are not linked one by one." }
            },
            "required": ["title"]
        };

    async read_only "work-package_search" => work_packages::handle_work_package_search,
        "List work packages with their linked items. Read-only. With no arguments it lists every \
package; pass work_package_id for one. Each package shows its title, description and every linked \
task or epic with its id, status and title. A package has no status of its own: read progress from \
the items. A package's sort order is shown when it has been set. Filter by when a package was last changed with updated_after and updated_before. A package has no completion time, so it has no completed filters.",
        {
            "type": "object",
            "properties": {
                "work_package_id": { "type": "integer", "description": "List only this package. Takes no time filter." },
                "updated_after": {
                    "type": "string",
                    "description": "Keep only packages whose last change time is at or after this time, an ISO 8601 time with a zone, like 2026-11-09T00:00:00Z or 2026-11-09T00:00:00+02:00. After includes the bound, before excludes it, so two windows never overlap. Combines with the other filters."
                },
                "updated_before": {
                    "type": "string",
                    "description": "Keep only packages whose last change time is strictly before this time, an ISO 8601 time with a zone, like 2026-11-09T00:00:00Z or 2026-11-09T00:00:00+02:00. After includes the bound, before excludes it, so two windows never overlap. Combines with the other filters."
                }
            }
        };

    async idempotent "work-package_update" => work_packages::handle_work_package_update,
        "Update a work package in place: rename it with title, rewrite description, set sort_order (lower values show first among the package cards), and change \
its links with link_task_ids, unlink_task_ids, link_epic_ids and unlink_epic_ids. Unlinks apply \
before links, linking an item already linked and unlinking one not linked are both silent, and \
the tasks and epics themselves are never changed. Every id is checked before anything is written, \
and an id named in both a link and an unlink list is refused. Every field left out is untouched, \
and at least one must be given. To delete a package, call work-package_delete.",
        {
            "type": "object",
            "properties": {
                "work_package_id": { "type": "integer", "description": "The work package ID" },
                "title": { "type": "string", "description": "New title. Must not be blank." },
                "description": { "type": "string", "description": "New description." },
                "sort_order": { "type": "integer", "description": "Display order within column (lower values appear first)" },
                "link_task_ids": { "type": "array", "items": { "type": "string" }, "description": "Ids of existing tasks to link." },
                "unlink_task_ids": { "type": "array", "items": { "type": "string" }, "description": "Ids of tasks to unlink." },
                "link_epic_ids": { "type": "array", "items": { "type": "string" }, "description": "Ids of existing epics to link." },
                "unlink_epic_ids": { "type": "array", "items": { "type": "string" }, "description": "Ids of epics to unlink." }
            },
            "required": ["work_package_id"]
        };

    async destructive "work-package_delete" => work_packages::handle_work_package_delete,
        "Delete a work package and its links once it has served its purpose. Its linked tasks and \
epics stay where they are, with their status unchanged. Takes only the package id; to rename or \
relink a package, call work-package_update.",
        {
            "type": "object",
            "properties": {
                "work_package_id": { "type": "integer", "description": "The work package ID" }
            },
            "required": ["work_package_id"]
        };

    async write "session_wrap-up" => tasks::handle_wrap_up,
        "Wrap up a running or review task with one of three actions (rebase, done, pr) and return an \
exit token for session_exit; the task stays running until then. \
'rebase' rebases onto base_branch and fast-forwards it (blocks until complete). \
'done' and 'pr' perform no git operations — for 'pr' you run git push and gh pr create yourself \
and pass the resulting URL to session_exit. \
A task tagged pr-review, dependabot or release-please is refused.",
        {
            "type": "object",
            "properties": {
                "task_id": {
                    "type": "string",
                    "description": "The task ID to wrap up"
                },
                "action": {
                    "type": "string",
                    "enum": wrap_up_action_enum_values(),
                    "description": "'rebase' — rebase onto base_branch and fast-forward it. 'done' — no git ops. 'pr' — no git ops; agent has already run gh pr create. All three return an exit token; the task stays in its current status until session_exit closes it."
                }
            },
            "required": ["task_id", "action"]
        };

    async write "task_dispatch" => tasks::handle_dispatch_task,
        "Dispatch a backlog task by ID, then launch an agent in a tmux session. Epic and board orchestrators require a ready mark. If the task has \
no worktree directory yet, one is CREATED — from the task's base branch, or from the PR's head \
branch for a review task carrying a PR url. If it already exists it is \
REUSED as-is — its branch, its commits and its uncommitted changes are all still there, and the \
agent starts in them. So a crashed or stalled task is restarted in place: set it back to backlog \
with task_update, then task_dispatch it. Tell the new agent in the task what its worktree \
already holds — it is a new agent and has none of the previous session's context. To wake a \
paused agent WITH its context, use task_resume instead. Waits up to 30 \
seconds for the dispatch to complete; the success text says whether the worktree was created or \
reused, and names it along with the tmux window. If provisioning takes longer, it returns the \
dispatch request's id and state instead, and the dispatch carries on. Errors if the task is not in \
backlog status or the dispatch fails.",
        {
            "type": "object",
            "properties": {
                "task_id": {
                    "type": "string",
                    "description": "The task ID to dispatch"
                },
                "reason": {
                    "type": "string",
                    "description": "An epic's orchestrator only, and required from it: one line on why this task, now. It is written to the epic's log. Any other caller leaves it out."
                }
            },
            "required": ["task_id"]
        };

    async write "orchestrator-answer_record" => orchestrator_memory::handle_answer_record,
        "Record in your epic's log that you answered a task agent's question, with the question, \
your answer and a one-line reason. Only an epic's orchestrator calls it; the epic and the machine \
come from who you are. It records the answer and sends nothing: send the answer itself to the \
agent as a message. The entry shows on the task's read and the epic's.",
        {
            "type": "object",
            "properties": {
                "task_id": {"type": "string", "description": "The task whose agent asked; a task of your epic"},
                "question": {"type": "string", "description": "What the agent asked, in one line"},
                "answer": {"type": "string", "description": "Your decision, in one line"},
                "reason": {"type": "string", "description": "Why, in one line"}
            },
            "required": ["task_id", "question", "answer", "reason"]
        };

    async write "orchestrator-trouble_record" => orchestrator_memory::handle_trouble_record,
        "Record the one retry you make for a task agent in trouble, before you make it: asking a \
stale agent for status, resuming a crashed one, starting a failed start again, or telling it to \
resolve a wrap-up conflict. Only an epic's orchestrator calls it; the epic and the machine come \
from who you are. It records and does nothing else. A second retry for the same trouble is \
refused until the operator has dealt with an item about the task (or, but for a failed start, \
the task was started again): then raise a waiting item with waiting-item_create instead.",
        {
            "type": "object",
            "properties": {
                "task_id": {"type": "string", "description": "The task in trouble; a task of your epic"},
                "trouble": {"type": "string", "enum": ["stale", "crashed", "start_failed", "conflict"], "description": "Which trouble"},
                "text": {"type": "string", "description": "What you do about it, in one line"}
            },
            "required": ["task_id", "trouble", "text"]
        };

    async write "orchestrator-summary_record" => orchestrator_memory::handle_summary_record,
        "Record the closing summary of your epic once it is done and its knowledge is curated: what \
it delivered, what is left open, and what the curation did: the entries and notes it moved, the \
fold-in and preferences tasks it filed, the entries it kept and the ones it deleted. Only an epic's orchestrator calls it, \
and only while its epic is done. The summary is the last entry of the epic's log.",
        {
            "type": "object",
            "properties": {
                "text": {"type": "string", "description": "The summary"}
            },
            "required": ["text"]
        };

    async read_only "orchestrator-rules_read" => orchestrator_memory::handle_rules_read,
        "Read the operator's current rules with line numbers. The board orchestrator reads general.md \
and board.md. An epic orchestrator reads general.md, epic.md, its own epics/<epic UUID>.md \
and the repo files for tasks in its subtree. Sub-epics do not inherit their parent's file. Call it before each answer \
or pass-on, so you decide by the files as they are now, not by memory, and cite a rule as \
<file>:<line> with its text quoted. When the folder holds no rules it says so and names the folder.",
        {
            "type": "object",
            "properties": {}
        };

    async write "orchestrator-rule_propose" => orchestrator_memory::handle_rule_propose,
        "Propose a change to the operator's rules for orchestrators after they corrected you: it \
raises a waiting item for the operator whose Write it option shows the file and the exact change. \
An epic's orchestrator or the board orchestrator calls it; the board orchestrator changes \
general.md and board.md only. Without replaces the lines are added; with replaces that \
exact text, which must occur once in the file, becomes the lines, and empty lines remove it. A \
change that would not apply is refused now. Write it with orchestrator-rule_write once the \
operator picks Write it on the board.",
        {
            "type": "object",
            "properties": {
                "correction": {"type": "string", "description": "What the operator said, in their words"},
                "reason": {"type": "string", "description": "Why this change follows from it, citing the rule it touches as <file>:<line> with its text quoted"},
                "file": rule_file_schema(),
                "github_path": {"type": "string", "description": "For file repo only, and required there: the repository's owner/repo, one a task of your epic uses"},
                "lines": {"type": "string", "description": "The exact new lines; empty only with replaces, to remove that text"},
                "replaces": {"type": "string", "description": "The exact text of the file to change, quoted as orchestrator-rules_read shows it without line numbers; leave it out to add"}
            },
            "required": ["correction", "reason", "file", "lines"]
        };

    async write "orchestrator-rule_write" => orchestrator_memory::handle_rule_write,
        "Write a rule change into the operator's rules folder for orchestrators once they approved \
it. The orchestrator that proposed it calls it, naming the waiting item orchestrator-rule_propose raised \
and passing the same file, github_path, lines and replaces; it is refused unless the operator \
picked Write it on that item and the change is the one it shows. The write resolves the item: one \
answer allows one write. The reply names the file written.",
        {
            "type": "object",
            "properties": {
                "waiting_item_id": {"type": "integer", "description": "The waiting item orchestrator-rule_propose raised for this change"},
                "file": rule_file_schema(),
                "github_path": {"type": "string", "description": "For file repo only, and required there: the repository's owner/repo, one a task of your epic uses"},
                "lines": {"type": "string", "description": "The lines as proposed; empty only with replaces, to remove that text"},
                "replaces": {"type": "string", "description": "The replaced text as proposed; leave it out when the proposal added lines"}
            },
            "required": ["waiting_item_id", "file", "lines"]
        };

    async read_only "board-orchestrator_read" => board_orchestrator::handle_read,
        "Read the board orchestrator: its name and state (live, down or resting), the epic \
orchestrators with their epic and state, and the open items with their epic, task and whether \
they are answered; an answered item of your own also shows who answered it, the option picked \
and the text typed. Use it to see what waits on the operator; epic_search reads one epic's items in full. An item's about text is shown \
quoted, as data.",
        {
            "type": "object",
            "properties": {}
        };

    async read_only "board-orchestrator-log_search" => board_orchestrator::handle_log_search,
        "Read the board orchestrator's log, newest first: its sessions and what it \
answered, passed on, raised and switched. One line per entry with its id, time, kind, the item \
and epic it names, and its text. Pass before for the page after the one you have. An epic \
orchestrator's own log is orchestrator-log_search.",
        {
            "type": "object",
            "properties": {
                "before": {"type": "integer", "description": "An entry id: list only older entries. The last line of a cut page gives it."},
                "limit": {"type": "integer", "minimum": 1, "description": "At most this many entries. Defaults to 50."}
            }
        };

    async write "orchestrator-switch_set" => board_orchestrator::handle_switch_set,
        "The board orchestrator's switch of an epic's orchestrator. on=true \
switches on a candidate (board-orchestrator_read lists them, oldest ready first) while a slot \
is free; when the limit is full it raises a limit-full item for the operator instead. on=false \
switches off a finished epic once its closing summary is recorded, or an unfinished one as part \
of a restructuring move (restructure=true), followed by a switch-on on the same path. When the \
epic has open items, or finished with no summary, it raises an item for the \
operator instead. reason is required and goes to your log. A hidden epic is refused. The reply \
says whether it switched, raised an item or found one already waiting. Only the board \
orchestrator calls it.",
        {
            "type": "object",
            "properties": {
                "epic_id": {"type": "string", "description": "The epic to switch"},
                "on": {"type": "boolean", "description": "true switches on, false switches off"},
                "reason": {"type": "string", "description": "Why, for your log: the ready work, or the move"},
                "restructure": {"type": "boolean", "description": "Switch-off only: true when this is part of a restructuring move along the epic's path. Defaults to false."}
            },
            "required": ["epic_id", "on", "reason"]
        };

    async write "board-orchestrator_restart" => board_orchestrator::handle_restart,
        "Ask the running board orchestrator to restart after its current turn. It resumes the \
conversation and loads the tools offered by the current board. Use this after a board upgrade \
when tools are missing, or board-orchestrator_open for a resting or down session. The reply \
says whether a restart was already pending.",
        {
            "type": "object",
            "properties": {
                "confirm": {"type": "boolean", "description": "true to restart the board orchestrator after its current turn"}
            },
            "required": ["confirm"]
        };

    async idempotent "board-orchestrator_open" => board_orchestrator::handle_open,
        "Open the board orchestrator, as its board key does: its session starts at \
the board's next check when it is not running, with a fresh restart allowance, and it stays \
until its window closes. It switches no window. Use it when the operator asks for the board \
orchestrator; board-orchestrator_read shows whether it already runs.",
        {
            "type": "object",
            "properties": {}
        };

    async read_only "orchestrator-log_search" => orchestrator_memory::handle_log_search,
        "Read an orchestrated epic's log, newest first: what its orchestrator started, answered, \
passed on and acted on, and its sessions. Pass task_id for the entries about one task, and \
before for the page after the one you have. One line per entry with its id, time, machine, kind \
and text. The epic's read shows only the newest entries.",
        {
            "type": "object",
            "properties": {
                "epic_id": {"type": "string", "description": "The orchestrated epic whose log to read"},
                "task_id": {"type": "string", "description": "Only the entries about this task"},
                "before": {"type": "integer", "description": "An entry id: list only older entries. The last line of a cut page gives it."},
                "limit": {"type": "integer", "minimum": 1, "description": "At most this many entries. Defaults to 50."}
            },
            "required": ["epic_id"]
        };

    async write "waiting-item_create" => orchestrator_memory::handle_item_create,
        "Pass a question or a problem to the operator as an item that waits for them, with what \
you already tried and the options they choose from. Only an epic's orchestrator calls it; the \
epic and the machine come from who you are. The item stays open until it is resolved, and the \
reply gives its id. The operator answers on the board, and the answer wakes you. Use it for what \
only a person can decide, not for what you may answer yourself. Write it so the operator can \
decide from the item alone, without reading the agents' messages or the spec.",
        {
            "type": "object",
            "properties": {
                "task_id": {"type": "string", "description": "The task it is about. Leave it out for the epic as a whole."},
                "about": {"type": "string", "description": "The question or the problem in one plain line; explain any term an agent made up"},
                "tried": {"type": "string", "description": "Why the question came up, what you already did about it, and what the answer blocks"},
                "options": {
                    "type": "array",
                    "description": "2 to 4 choices, exactly one recommended. The operator may always type an answer of their own instead of, or beside, an option.",
                    "items": {
                        "type": "object",
                        "properties": {
                            "label": {"type": "string", "description": "What the operator would decide, in a few words"},
                            "leads_to": {"type": "string", "description": "What follows from it; for the recommended one, also why you recommend it"},
                            "recommended": {"type": "boolean", "description": "True for your pick, on exactly one option"}
                        },
                        "required": ["label", "leads_to", "recommended"]
                    }
                }
            },
            "required": ["about", "tried", "options"]
        };

    async write "waiting-item_answer" => orchestrator_memory::handle_item_answer,
        "Answer an item that waits for the operator: pick one of its options by number, type an \
answer, or both. The operator's own session answers. The board orchestrator answers an item of \
an epic too, by a rule, citing it in rule_cited; and it records what the operator answered in its \
chat, with in_dialog true, on any item but a rule proposal. An epic orchestrator or a task agent is refused. An answer is final; the item \
stays open until its orchestrator has acted on the answer and resolved it. An item that is \
resolved or already answered is refused and nothing changes. The items and their options are on \
the epic's read.",
        {
            "type": "object",
            "properties": {
                "waiting_item_id": {"type": "integer", "description": "The item to answer"},
                "option": {"type": "integer", "description": "The chosen option's number, from 1, as the epic's read numbers them"},
                "text": {"type": "string", "description": "An answer in the operator's own words, alone or beside the option"},
                "rule_cited": {"type": "string", "description": "Board orchestrator only: the rule the answer follows, as <file>:<line> with its text quoted"},
                "in_dialog": {"type": "boolean", "description": "Board orchestrator only: true when this records the operator's answer given in its chat, its own items included; never on a rule proposal"}
            },
            "required": ["waiting_item_id"]
        };

    async write "waiting-item_pass" => board_orchestrator::handle_pass,
        "Pass an item of an epic on to the operator, with the reason you do not answer it. Only the \
board orchestrator calls it. The item then waits for the operator's answer on the board, and the \
operator is notified unless the item notified them already. An answered item, one already passed \
on and your own items are refused.",
        {
            "type": "object",
            "properties": {
                "waiting_item_id": {"type": "integer", "description": "The item to pass on"},
                "reason": {"type": "string", "description": "Why you pass it on rather than answer it, for the operator to read"}
            },
            "required": ["waiting_item_id", "reason"]
        };

    async write "board-orchestrator-item_create" => board_orchestrator::handle_item_create,
        "Raise an item of your own for the operator: a question or problem of the board as a whole, \
not of one epic. Only the board orchestrator calls it. It notifies the operator at once, and they \
answer it on the board or in your chat; you never answer your own items by a rule. Act on the answer, then resolve the item \
with waiting-item_resolve. Write it so the operator can decide from the item alone.",
        {
            "type": "object",
            "properties": {
                "about": {"type": "string", "description": "The question or the problem in one plain line"},
                "tried": {"type": "string", "description": "Why it came up, what you already did about it, and what the answer blocks"},
                "options": {
                    "type": "array",
                    "description": "2 to 4 choices, exactly one recommended. The operator may always type an answer of their own instead.",
                    "items": {
                        "type": "object",
                        "properties": {
                            "label": {"type": "string", "description": "What the operator would decide, in a few words"},
                            "leads_to": {"type": "string", "description": "What follows from it; for the recommended one, also why you recommend it"},
                            "recommended": {"type": "boolean", "description": "True for your pick, on exactly one option"}
                        },
                        "required": ["label", "leads_to", "recommended"]
                    }
                }
            },
            "required": ["about", "tried", "options"]
        };

    async idempotent "waiting-item_resolve" => orchestrator_memory::handle_item_resolve,
        "Resolve an item that waits for the operator, once the operator has answered it or it no \
longer applies. The operator's own session or the orchestrator may resolve one when the operator \
has answered. The board orchestrator resolves its own answered items and an epic's keeps-dying \
item once the orchestrator it restarted completes a turn. Resolving an item that is already resolved is refused and changes \
nothing. The open items are on the epic's read.",
        {
            "type": "object",
            "properties": {
                "waiting_item_id": {"type": "integer", "description": "The item to resolve"}
            },
            "required": ["waiting_item_id"]
        };

    async write "orchestrator_restart" => orchestrator_memory::handle_orchestrator_restart,
        "Restart an epic's orchestrator on this machine. Pass the orchestrated epic or any epic it \
covers. Down: the same as the board's orchestrator key; it gives the orchestrator a fresh restart, \
and the board starts its session at its next check. Running: the board ends its session once its \
current turn ends and starts it again on the same conversation, so it loads the tools the board \
offers now; a session keeps the tool list it started with, so this is how an orchestrator gets \
tools added since. It needs confirm true. Restart yourself on your own epic, then end your turn; \
restart another epic's orchestrator only when the operator asks. An epic no orchestrator covers \
and one with no orchestrator on this machine are refused.",
        {
            "type": "object",
            "properties": {
                "epic_id": {"type": "string", "description": "The orchestrated epic, or any epic below it"},
                "confirm": {"type": "boolean", "description": "true to restart an orchestrator whose session is running; not read for one that is down"}
            },
            "required": ["epic_id"]
        };

    async write "epic-note_create" => orchestrator_memory::handle_note_create,
        "Write a note for an epic: a to-do or a fact about the epic's work now, such as a \
decision that binds later tasks or the next free version number. The board orchestrator names any epic with epic_id. \
An epic orchestrator omits epic_id and writes only for its own epic. The reply gives the note's id. What stays true after the epic is \
done is lasting knowledge, not a note: it goes to the repo it concerns, or to the knowledge base \
when it is a fact about an outside system.",
        {
            "type": "object",
            "properties": {
                "epic_id": {"type": "string", "description": "The epic ID, required for the board orchestrator and omitted by an epic orchestrator"},
                "text": {"type": "string", "description": "The note"}
            },
            "required": ["text"]
        };

    async write "epic-note_update" => orchestrator_memory::handle_note_update,
        "Change an epic note: its text, its done tick, or both. The board orchestrator can change notes \
on any epic. An epic orchestrator can change only its own epic's notes. A ticked to-do stays readable until you delete \
it. Pass at least one of text and done.",
        {
            "type": "object",
            "properties": {
                "epic_note_id": {"type": "integer", "description": "The note to change"},
                "text": {"type": "string", "description": "The new text"},
                "done": {"type": "boolean", "description": "Tick a to-do done, or take the tick off"}
            },
            "required": ["epic_note_id"]
        };

    async destructive "epic-note_delete" => orchestrator_memory::handle_note_delete,
        "Delete an epic note, such as one that stopped being true. The board orchestrator can delete notes \
on any epic. An epic orchestrator can delete only its own epic's notes. Nothing brings a deleted note back. A correction \
replaces a note rather than sitting beside it.",
        {
            "type": "object",
            "properties": {
                "epic_note_id": {"type": "integer", "description": "The note to delete"}
            },
            "required": ["epic_note_id"]
        };

    async write "task_resume" => tasks::handle_resume_task,
        "Wake a detached (paused) agent, or a done task's kept one, WITH its context. Reattaches the task's worktree, starts \
Claude Code or Codex on the agent's previous conversation, and puts the task back to \
running — what pressing space on a detached agent in the TUI does. Prefer this over task_update \
status=backlog plus task_dispatch, which starts a NEW agent that has none of the old context. \
The optional message is delivered as the first input after the session resumes; use it to say why \
the agent was woken. Returns once the board has been asked to resume, not when the session is \
up. Errors with 'no resumable session' when the task has no worktree or is in backlog (use \
task_dispatch for those); errors when its agent is already attached (contact it directly if messaging is available).",
        {
            "type": "object",
            "properties": {
                "task_id": {
                    "type": "string",
                    "description": "The task ID of the detached agent to resume"
                },
                "message": {
                    "type": "string",
                    "description": "Optional first message for the resumed session"
                }
            },
            "required": ["task_id"]
        };

    async write "learning_record" => learnings::handle_record_learning,
        "Record a non-obvious, durable finding in the shared knowledge base, following the /learnings skill's authoring rules.",
        {
            "type": "object",
            "properties": {
                "task_id": {
                    "type": "string",
                    "description": "ID of the task this learning was discovered during. An epic's orchestrator passes its full epic UUID; it records at repo or user scope only, and repo scope needs scope_ref."
                },
                "kind": {
                    "type": "string",
                    "description": "Category: pitfall, convention, preference, tool_recommendation, procedural, or landscape",
                    "enum": crate::models::LearningKind::ALL.iter().map(|k| k.as_str()).collect::<Vec<_>>()
                },
                "summary": {
                    "type": "string",
                    "description": "One-sentence description of what was learned (required, non-empty)"
                },
                "scope": {
                    "type": "string",
                    "description": "Scope this learning applies to: user (global), repo, or epic",
                    "enum": crate::models::LearningScope::ALL.iter().map(|s| s.as_str()).collect::<Vec<_>>()
                },
                "detail": {
                    "type": "string",
                    "description": "Optional extended context or explanation"
                },
                "scope_ref": {
                    "type": "string",
                    "description": "Qualifier for the scope (e.g. repo path, epic ID as string). Omit to auto-derive from the calling task — only set explicitly when recording a learning about a different context than the current task."
                },
                "tags": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Optional free-form labels for filtering (e.g. [\"rust\", \"testing\"])"
                }
            },
            "required": ["task_id", "kind", "summary", "scope"]
        };

    async read_only "learning_search" => learnings::handle_query_learnings,
        "Query the knowledge base by semantic similarity to your task's context. Results are \
ranked by embedding similarity plus a scope and upvote boost, and entries below the similarity \
threshold are dropped — so an empty result means nothing relevant was found, not that the store is \
empty. Call it when something is unclear, before guessing or asking. \
With list=true it is the curators' read instead: unsorted entries, unranked.",
        {
            "type": "object",
            "properties": {
                "task_id": {
                    "type": "string",
                    "description": "ID of the calling task — determines which repo/project/epic to use for scope boosting. An epic's orchestrator passes its full epic UUID: its search covers its epic, the epics above it and the repos of its tasks, and makes nothing rateable."
                },
                "list": {
                    "type": "boolean",
                    "description": "The list form, for curators: unsorted approved entries with who recorded them; no ranking. With epic_id, that epic's entries oldest first. Without it, the gardener's batch: entries with no epic, then the rest, oldest first within each; entries an open epic with an orchestrator still holds are left out and counted. Takes no query or tag_filter. Default limit 20, max 50."
                },
                "epic_id": {
                    "type": "string",
                    "description": "List form only: just this epic's entries, those scoped to an epic of its subtree and those its subtree's tasks recorded. Takes the full epic UUID."
                },
                "include_sorted": {
                    "type": "boolean",
                    "description": "List form only: list entries already marked sorted too."
                },
                "query": {
                    "type": "string",
                    "description": "Optional semantic query string. When omitted, the task's title and description are used as the query."
                },
                "tag_filter": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Optional list of tags to soft-boost — learnings with matching tags score higher but untagged entries are not excluded"
                },
                "limit": {
                    "type": "integer",
                    "description": "Maximum number of results to return (default 10, max 50). Results are ranked best first; when exactly this many come back there may be more."
                }
            },
            "required": ["task_id"]
        };

    async write "learning_rate" => learnings::handle_rate_learning,
        "Give feedback on knowledge base entries that were surfaced to you this task. \
Call any time you act on retrieved learnings, and rate every entry you have acted on in one call. \
'helped' upvotes an entry (a usefulness signal that boosts ranking); 'wrong' downvotes it (may go \
negative) — neither changes its status, and there is no human review step. You can only rate a \
learning that learning_search returned to you. \
The call is all or nothing: if any pair is refused, none is written and the error names it.",
        {
            "type": "object",
            "properties": {
                "task_id": {
                    "type": "string",
                    "description": "ID of the task that acted on these entries"
                },
                "ratings": {
                    "type": "array",
                    "minItems": 1,
                    "description": "One {learning_id, verdict} pair per entry. A learning may appear once.",
                    "items": {
                        "type": "object",
                        "properties": {
                            "learning_id": {
                                "type": "integer",
                                "description": "ID of the knowledge base entry to rate"
                            },
                            "verdict": {
                                "type": "string",
                                "enum": crate::models::LearningVerdict::ALL.iter().map(|v| v.as_str()).collect::<Vec<_>>(),
                                "description": "'helped' — the entry applied and was useful (upvotes it). 'wrong' — the entry misled you or is inaccurate (downvotes it; may go negative). 'not_applicable' — you read the entry closely and it did not fit this task (score unchanged). No verdict changes the entry's status."
                            }
                        },
                        "required": ["learning_id", "verdict"]
                    }
                }
            },
            "required": ["task_id", "ratings"]
        };

    async write "learning_sort" => learnings::handle_sort_learnings,
        "Mark knowledge base entries as sorted, so the next curation run skips them. A curator marks \
each entry it sorted that stays in the store for now: one it keeps, and one a fold-in or preferences \
task carries. An entry it deletes needs no mark. All or nothing: an unknown id marks none.",
        {
            "type": "object",
            "properties": {
                "learning_ids": {
                    "type": "array",
                    "items": { "type": "integer" },
                    "description": "The entries to mark, at least one."
                }
            },
            "required": ["learning_ids"]
        };

    async destructive "learning_delete" => learnings::handle_delete_learning,
        "Delete a learning entry from the knowledge base by ID. Permanent and immediate — there \
is no archive, no soft delete and no human review step, so the entry stops reaching other agents \
at once. Use it for an entry that is wrong or has gone stale, rather than only downvoting it with \
learning_rate; downvoting keeps a wrong entry in circulation. Returns an error if the ID does not \
exist.",
        {
            "type": "object",
            "properties": {
                "learning_id": {
                    "type": "integer",
                    "description": "ID of the knowledge base entry to delete"
                }
            },
            "required": ["learning_id"]
        };

    async read_only "review-command_read" => review_command::handle_review_command_read,
        "Read the command a PR review task runs on its PR, for this machine. It defaults to \
/dispatch:preference-review and shows up in the task's prompt, so a change reaches the next launch, \
not an agent already running. Takes no arguments and changes nothing. The reply names the command \
in effect. To change it, call review-command_set.",
        {
            "type": "object",
            "properties": {}
        };

    async read_only "usage-limit_read" => usage_limit::handle_usage_limit_read,
        "Read your Claude subscription's usage limits: how much of the 5-hour window and of the \
7-day window is used, as percentages, and when each resets. The reading is account-wide, so it \
counts every Claude Code session on the account, including headless runs that dispatch did not \
start. Use it before starting work that spends many tokens, such as batches of eval runs or many \
agents at once. It is not feature-use counts: those are usage_read. Takes no arguments and \
changes nothing. The numbers come from the status line of Claude Code sessions dispatch \
started, as of their latest Claude reply, so they can lag behind; the reply says when they were \
last recorded, and says so when there is no reading at all.",
        {
            "type": "object",
            "properties": {}
        };

    async idempotent "review-command_set" => review_command::handle_review_command_set,
        "Set the command a PR review task runs on its PR, for this machine, for example a personal \
skill such as /review-pr. It shows up in the task's prompt, so it applies to the next launch, not \
an agent already running. A blank command restores the default, /dispatch:preference-review. \
Repeating the same call changes nothing. The reply names the command now in effect. To only read \
it, call review-command_read.",
        {
            "type": "object",
            "properties": {
                "command": {
                    "type": "string",
                    "description": "The single-line review command, e.g. /review-pr. Blank restores /dispatch:preference-review."
                }
            },
            "required": ["command"]
        };

    async read_only "feed-config_read" => managed_feeds::handle_feed_config_read,
        "Read the managed-feed configuration: the PR-reviews and CVE feed commands and their poll \
intervals (in seconds). Takes no arguments and changes nothing. Unset values are reported as \
unset, which is how you tell a disabled feed from one running on the default interval. To change \
them, call feed-config_set.",
        {
            "type": "object",
            "properties": {}
        };

    async idempotent "feed-config_set" => managed_feeds::handle_feed_config_set,
        "Change the managed-feed configuration: the PR-reviews and CVE feed commands and their poll \
intervals (in seconds). Pass at least one field; a call with none is refused, and feed-config_read \
reads the current values. Each field is triple-state: omit to leave unchanged, pass null to clear, \
or pass a value to set. The reply is the resulting configuration. A change re-provisions the \
managed epic tree, so enabling a feed creates its epics immediately. Omit an interval to fall back \
to the default feed interval.",
        {
            "type": "object",
            "properties": {
                "reviews_command": { "type": ["string", "null"], "description": "Script emitting the involved-PR feed. Pass null to clear (disables the reviews subtree). Omit to leave unchanged." },
                "reviews_interval_secs": { "type": ["integer", "null"], "description": "Poll cadence for the reviews feed, in seconds. Minimum 60; a lower value is rejected. Pass null to clear (falls back to the 60s default). Omit to leave unchanged." },
                "cve_command": { "type": ["string", "null"], "description": "Script emitting the security/CVE feed. Pass null to clear (disables the CVE epic). Omit to leave unchanged." },
                "cve_interval_secs": { "type": ["integer", "null"], "description": "Poll cadence for the CVE feed, in seconds. Minimum 60; a lower value is rejected. Pass null to clear (falls back to the 60s default). Omit to leave unchanged." }
            }
        };

    async idempotent "display-name_set" => people::handle_display_name_set,
        "Set your display name: the name the board and other tools show beside what you create, \
instead of the short prefix of your identity. It names the person whose board this agent runs \
under, not the agent. The name is trimmed, must not be blank and can be at most 64 characters; \
a blank or longer name is refused with the reason. Repeating the same call changes nothing. \
Returns the saved name.",
        {
            "type": "object",
            "properties": {
                "name": { "type": "string", "description": "The display name, 1 to 64 characters after trimming." }
            },
            "required": ["name"]
        };

    async idempotent "default-wrap-up-mode_set" => tasks::handle_default_wrap_up_mode_set,
        "Set or clear a repository's default wrap-up mode: the wrap_up_mode a task created in that \
repository starts with when task_create (or any other way of creating a task) gives none. It applies to \
tasks created from now on; existing tasks keep their mode. The repository must already be a saved repo \
path on this machine. Pass mode=null to clear it.",
        {
            "type": "object",
            "properties": {
                "repo_path": {
                    "type": "string",
                    "description": "Absolute path to the repository root (e.g. a task's repo_path)"
                },
                "mode": {
                    "type": ["string", "null"],
                    "description": "'rebase', 'pr' or 'done'. Omit or pass null to clear.",
                    "enum": std::iter::once(serde_json::Value::Null)
                        .chain(crate::models::WrapUpMode::ALL.iter().map(|m| m.as_str().into()))
                        .collect::<Vec<_>>()
                }
            },
            "required": ["repo_path"]
        };

    async idempotent "verify-command_set" => tasks::handle_verify_command_set,
        "Set or clear the verify command for a repository path — the check an agent working in \
that repo must run green before a rebase or pr wrap-up (a done wrap-up runs none). It never appears in a dispatch prompt. \
It reaches the agent through the 'Verify command' line in task_search's response, and the agent \
runs it itself in its worktree. \
Pass command=null to clear it.",
        {
            "type": "object",
            "properties": {
                "repo_path": {
                    "type": "string",
                    "description": "Absolute path to the repository root (e.g. the task's repo_path)"
                },
                "command": {
                    "type": ["string", "null"],
                    "description": "Single-line shell command to run for verification. Omit or pass null to clear."
                }
            },
            "required": ["repo_path"]
        };

    async destructive "session_exit" => tasks::handle_exit_session,
        "Close your agent session with the token session_wrap-up returned. Applies the terminal mutation \
atomically with clearing the tmux window: 'rebase'/'done' move the task to Done; 'pr' moves it to \
Review and sets the PR url. The action must match the one passed to session_wrap-up.",
        {
            "type": "object",
            "properties": {
                "task_id": {
                    "type": "string",
                    "description": "The ID of the task whose session to close"
                },
                "token": {
                    "type": "string",
                    "description": "Exit token obtained from session_wrap-up."
                },
                "action": {
                    "type": "string",
                    "enum": wrap_up_action_enum_values(),
                    "description": "Must match the action passed to session_wrap-up for this token."
                },
                "pr_url": {
                    "type": "string",
                    "description": "Required when action is 'pr'. The GitHub PR URL returned by gh pr create."
                }
            },
            "required": ["task_id", "token", "action"]
        };

    async read_only "usage_read" => tasks::handle_usage_read,
        "Query aggregated feature usage counts. Returns events grouped by category/action/actor, ordered by count ascending (least-used first). Useful for identifying unused keybindings or MCP tools.",
        {
            "type": "object",
            "properties": {
                "category": {
                    "type": "string",
                    "description": "Filter by category: 'keybinding' or 'mcp_tool'",
                    "enum": crate::models::UsageCategory::ALL.iter().map(|c| c.as_str()).collect::<Vec<_>>()
                },
                "actor": {
                    "type": "string",
                    "description": "Filter by actor: 'human' or 'agent'",
                    "enum": crate::models::UsageActor::ALL.iter().map(|a| a.as_str()).collect::<Vec<_>>()
                },
                "since": {
                    "type": "string",
                    "description": "ISO 8601 datetime lower bound, e.g. '2026-01-01T00:00:00Z'"
                },
                "limit": {
                    "type": "integer",
                    "minimum": 1,
                    "description": "Max results (default 50, max 500)"
                }
            }
        }
;

    addressed write "message_send" => message::handle_message_send,
        "Send a message to another agent by its full session UUIDv7: a task's agent, an epic's \
orchestrator or the board orchestrator, whether it runs on Claude Code or Codex. The message goes \
straight into that agent's running session, which reads it at once when idle or right after its \
current turn. Agents and orchestrators include a reply address. A plain session has none. Use it to ask \
a question, report an outcome or pass on an answer; task_search shows each live agent's session UUID. A \
failed send returns an error. The answer says whether the message was delivered or waits for a busy \
Codex agent's current turn. If you are a Codex \
agent asking a question, end your turn to receive the reply.",
        {
            "type": "object",
            "properties": {
                "to": {
                    "type": "string",
                    "description": "The full lowercase hyphenated UUIDv7 of the live recipient session."
                },
                "text": {
                    "type": "string",
                    "maxLength": 16000,
                    "description": "The message, at most 16000 characters. Write it so the recipient can act on it without reading anything else."
                }
            },
            "required": ["to", "text"]
        };

    async read_only "context_read" => context::handle_context_read,
        "Return the text of one dispatch context resource, the same text the resources/read method gives for that URI. Pass skill://<name>/SKILL.md for an agent-facing skill or skill://<name>/references/<file>.md for a reference file beside it, dispatch://learnings/<id> for a validated learning from the knowledge base, dispatch://task/self for your own task, or dispatch://task/<id> for any task by id, exactly as task_search renders it with task_id. Use it to pull a skill, a reference or a learning into your context when you only have its URI; it does not search, and it does not list what exists. An unknown URI is refused with an error naming it.",
        {
            "type": "object",
            "properties": {
                "uri": {
                    "type": "string",
                    "description": "The resource URI to read: skill://<name>/SKILL.md, skill://<name>/references/<file>.md, dispatch://learnings/<id>, dispatch://task/self or dispatch://task/<id>."
                }
            },
            "required": ["uri"]
        }
;

    async read_only "keybinding_search" => keybindings::handle_keybinding_search,
        "Search the keys the dispatch board, the agent-tree and diff panes, and tmux answer to, straight from the table the running board loaded, so the user's own keys show where they replaced a default. With no arguments it returns an index, not the table: one entry per input mode (namespace) with its row count and how many rows the user rebound, plus any entries of the user's key override file the board refused. Pass namespace for one mode's keys, or query to find rows across every mode. Each row has its keys, the context it applies under as words and as the literal keybinding_set takes (when it has one), the action id, a description and a note where a key is easy to misread; a rebound row also has its default keys, and a row whose keys change at the next board start has its pending keys. Read-only; change keys with keybinding_set.",
        {
            "type": "object",
            "properties": {
                "namespace": {
                    "type": "string",
                    "description": "Optional filter: one namespace (e.g. 'board.normal', 'agent_diff', 'tmux.global') or a family ('board.confirm', 'board.picker') for all its namespaces. An unknown name is rejected with the list of valid ones."
                },
                "query": {
                    "type": "string",
                    "description": "Optional text. Keeps the rows whose keys, action id or description contain it, ignoring case, and drops a namespace left with none. Combines with namespace."
                }
            }
        }
;

    async idempotent "keybinding_set" => keybindings::handle_keybinding_set,
        "Change the user's keys: set the keys of one or more rows of the keybinding table, or restore a row's default keys, in the key override file in the data directory. Name each row the way keybinding_search shows it: namespace, action id, and the context literal where the action has several rows in the namespace. The changes of one call are checked together with the checks the board runs when it loads the file, so swapping two rows' keys is one call, and a call with any change the board would refuse writes nothing. It returns each changed row with the keys it gets. The running board keeps the keys it loaded: a change applies when the board next starts.",
        {
            "type": "object",
            "properties": {
                "overrides": {
                    "type": "array",
                    "minItems": 1,
                    "description": "The rows to change, applied together. Each names one row and gives its new keys.",
                    "items": {
                        "type": "object",
                        "properties": {
                            "namespace": {
                                "type": "string",
                                "description": "The row's namespace, as keybinding_search names it (e.g. 'board.normal')."
                            },
                            "action": {
                                "type": "string",
                                "description": "The row's action id, as keybinding_search shows it."
                            },
                            "context": {
                                "type": "string",
                                "description": "The row's context literal (keybinding_search's context_literal). Needed only where the action has several rows in the namespace; without it the action's row with no context is meant."
                            },
                            "keys": {
                                "type": "array",
                                "items": { "type": "string" },
                                "description": "Every key the row should answer to, replacing its current keys, written as keybinding_search writes keys ('j', 'Enter', 'Ctrl+D', 'gg'). An empty list restores the row's default keys."
                            }
                        },
                        "required": ["namespace", "action", "keys"]
                    }
                }
            },
            "required": ["overrides"]
        }
}

// ---------------------------------------------------------------------------
// MCP handler
// ---------------------------------------------------------------------------

/// The MCP server instructions: the conventions that span several tools and
/// that no one tool's schema owns. Claude Code loads them into every connected
/// session's system prompt, so dispatch prompts do not restate them. Repository
/// policy and per-task rules stay in the prompt — see
/// `InstructionsCoverOnlyConventionsNoSchemaStates` in
/// `docs/specs/mcp-task-tools.allium`.
const SERVER_INSTRUCTIONS: &str = "Use the full task or epic UUIDv7 for operations. Names are display labels. Send messages to a live agent or orchestrator with its full session UUIDv7. Tasks in the same epic are siblings.";

/// The `"initialize"` arm of [`handle_mcp`]. Per spec: if the client offers a
/// version we support, echo it back to use that version for the session;
/// otherwise reply with our latest supported version (the client may then
/// abort).
fn negotiate_initialize(id: Option<Value>, params: Option<Value>) -> JsonRpcResponse {
    let client_version = params
        .as_ref()
        .and_then(|p| p.get("protocolVersion"))
        .and_then(Value::as_str);
    let negotiated = match client_version {
        Some(v) if SUPPORTED_PROTOCOL_VERSIONS.contains(&v) => v,
        _ => SERVER_PROTOCOL_VERSION,
    };
    JsonRpcResponse::ok(
        id,
        json!({
            "protocolVersion": negotiated,
            "capabilities": {
                "tools": {},
                "resources": {}
            },
            "serverInfo": {
                "name": "dispatch",
                "version": env!("CARGO_PKG_VERSION")
            },
            "instructions": SERVER_INSTRUCTIONS
        }),
    )
}

/// The writes a board orchestrator caller may make besides the tools that
/// only read (`mcp-task-tools.allium: BoardOrchestratorToolsOnly`). Each
/// build step of `board-orchestrator.allium` adds its own. A name here opens
/// every argument of that tool: the arguments its floor rules out are refused
/// in the tool's own handler.
pub(super) const BOARD_ORCHESTRATOR_WRITES: &[&str] = &[
    "board-orchestrator_open",
    "board-orchestrator_restart",
    "waiting-item_answer",
    "waiting-item_pass",
    "board-orchestrator-item_create",
    "waiting-item_resolve",
    "orchestrator-rule_propose",
    "orchestrator-rule_write",
    "orchestrator-switch_set",
    "orchestrator_restart",
    "epic_create",
    "epic_update",
    "epic-note_create",
    "epic-note_update",
    "epic-note_delete",
    "task_create",
    "task_update",
    "default-wrap-up-mode_set",
    "task_dispatch",
    "task_resume",
    "message_send",
];

/// Whether a board orchestrator caller may call `tool_name`.
pub(super) fn board_orchestrator_may_call(tool_name: &str) -> bool {
    is_read_only(tool_name) || BOARD_ORCHESTRATOR_WRITES.contains(&tool_name)
}

/// `BoardOrchestratorToolsOnly`: the board orchestrator named `name` is this
/// machine's, and `tool_name` is one it may call.
pub(super) async fn board_orchestrator_gate(
    state: &McpState,
    name: &str,
    tool_name: &str,
    entry: Option<u64>,
) -> Result<(), String> {
    let board = state.db.board_orchestrator().await;
    if !state.db.still_seeded(entry).await {
        return Err(ROWS_INCOMPLETE.into());
    }
    match board {
        Ok(Some(row)) if row.name == name => {}
        Ok(_) => return Err(format!("no board orchestrator is named {name}")),
        Err(e) => return Err(format!("{e:#}")),
    }
    if !board_orchestrator_may_call(tool_name) {
        return Err(format!(
            "the board orchestrator does not call {tool_name}: it edits no file and does no task's work"
        ));
    }
    Ok(())
}

/// The `"tools/call"` arm of [`handle_mcp`]: resolves caller identity,
/// dispatches the tool, and records trajectory/usage as a side effect.
async fn handle_tools_call(
    state: &McpState,
    id: Option<Value>,
    identity_result: &Result<Caller, IdentityError>,
    params: Option<Value>,
) -> JsonRpcResponse {
    let caller = match identity_result.as_ref() {
        Ok(i) => i,
        Err(e) => return JsonRpcResponse::err(id, INVALID_REQUEST, e.to_string()),
    };

    let identity = &caller.role;
    let params = params.unwrap_or(Value::Null);
    let tool_name = params.get("name").and_then(Value::as_str).unwrap_or("");
    // MCP lets a caller omit `arguments`; a missing or null one is "no arguments".
    let mut args = match params.get("arguments") {
        None | Some(Value::Null) => json!({}),
        Some(v) => v.clone(),
    };

    let entry = state.db.seeding().await;
    if needs_complete_rows(tool_name) && entry.is_none() {
        return tool_error(id, ROWS_INCOMPLETE);
    }
    if let CallerIdentity::BoardOrchestrator(name) = identity {
        if entry.is_none() {
            return tool_error(id, ROWS_INCOMPLETE);
        }
        if let Err(why) = board_orchestrator_gate(state, name, tool_name, entry).await {
            return tool_error(id, &why);
        }
    }

    let start = std::time::Instant::now();
    let start_utc = Utc::now();
    let resp = answer_tool(state, id, caller, tool_name, &mut args, entry).await;

    if let CallerIdentity::Task(task_id) = identity {
        let duration_ms = start.elapsed().as_millis() as u64;
        let result_value = match &resp.error {
            Some(err) => serde_json::json!({"error": err.message}),
            None => resp.result.clone().unwrap_or(Value::Null),
        };
        let entry = trajectory::TrajectoryEntry {
            timestamp: start_utc,
            task_id: *task_id,
            method: tool_name.to_string(),
            args,
            result: result_value,
            duration_ms,
        };
        let data_dir = state.data_dir.clone();
        let bg_done = state.test_hooks.bg_write_done_tx.clone();
        tokio::spawn(async move {
            trajectory::append_entry(&data_dir, &entry).await;
            if let Some(tx) = &bg_done {
                notify(tx, crate::mcp::BackgroundWrite::Trajectory);
            }
        });
    }

    // Fire-and-forget usage recording. Skipped when no tool name was
    // resolved (e.g. malformed request) to avoid recording empty rows.
    if !tool_name.is_empty() {
        let actor = match identity {
            CallerIdentity::Task(_)
            | CallerIdentity::Orchestrator(_)
            | CallerIdentity::BoardOrchestrator(_) => crate::models::UsageActor::Agent,
            CallerIdentity::Session => crate::models::UsageActor::Human,
        };
        let db = Arc::clone(&state.db);
        // Only registered names are recorded as themselves; a caller-supplied
        // unknown name would otherwise mint a usage row per distinct string.
        let tool = if TOOL_NAMES.contains(&tool_name) {
            tool_name.to_string()
        } else {
            "unknown".to_string()
        };
        let bg_done = state.test_hooks.bg_write_done_tx.clone();
        tokio::spawn(async move {
            crate::service::record_usage_event_logged(
                db.as_ref(),
                &crate::models::UsageEvent {
                    category: crate::models::UsageCategory::McpTool,
                    action: tool,
                    detail: None,
                    actor,
                },
            )
            .await;
            if let Some(tx) = &bg_done {
                notify(tx, crate::mcp::BackgroundWrite::Usage);
            }
        });
    }

    // Per MCP spec, tool-execution failures belong in `result` with
    // `isError: true` — not as a JSON-RPC protocol error. Re-wrap any
    // error returned by the tool dispatch path.
    match resp.error {
        Some(err) => tool_error(resp.id, err.message),
        None => resp,
    }
}

/// A tool call past the entry check, which found the rows complete under
/// `entry`: the agent names resolved, the handler run, and the rows it left
/// out named (`mcp-task-tools.allium: ToolsWaitForCompleteRows`).
pub(super) async fn answer_tool(
    state: &McpState,
    id: Option<Value>,
    caller: &Caller,
    tool_name: &str,
    args: &mut Value,
    entry: Option<u64>,
) -> JsonRpcResponse {
    let mut resp = dispatch_tool(state, id, caller, tool_name, args.clone()).await;
    name_unreadable_rows(state, tool_name, &mut resp).await;
    if is_read_only(tool_name)
        && needs_complete_rows(tool_name)
        && !state.db.still_seeded(entry).await
    {
        return tool_error(resp.id, ROWS_INCOMPLETE);
    }
    resp
}

/// The kinds of row each list read reads, so the ones it names when the board
/// left any out (observability.allium: UnreadableRowsAreNamed).
fn list_read_kinds(tool_name: &str) -> &'static [&'static str] {
    use crate::models::row_kind;
    match tool_name {
        "task_search" => &[
            row_kind::TASK,
            row_kind::EPIC,
            row_kind::READY_MARK,
            row_kind::AGENT,
            row_kind::TASK_CHANGE,
        ],
        "epic_search" => &[
            row_kind::EPIC,
            row_kind::TASK,
            row_kind::EPIC_ORCHESTRATION,
            row_kind::ORCHESTRATOR,
            row_kind::WAITING_ITEM,
            row_kind::EPIC_NOTE,
            row_kind::ORCHESTRATOR_LOG_ENTRY,
        ],
        "work-package_search" => &[
            row_kind::WORK_PACKAGE,
            row_kind::WORK_PACKAGE_LINK,
            row_kind::TASK,
            row_kind::EPIC,
        ],
        "orchestrator-log_search" => &[row_kind::ORCHESTRATOR_LOG_ENTRY, row_kind::TASK_CHANGE],
        "board-orchestrator_read" => &[
            row_kind::BOARD_ORCHESTRATOR,
            row_kind::ORCHESTRATOR,
            row_kind::WAITING_ITEM,
            row_kind::EPIC,
            row_kind::TASK,
            row_kind::EPIC_ORCHESTRATION,
            row_kind::READY_MARK,
        ],
        "board-orchestrator-log_search" => &[row_kind::BOARD_LOG_ENTRY],
        "learning_search" => &[
            row_kind::LEARNING,
            row_kind::LEARNING_RETRIEVAL,
            row_kind::EPIC_ORCHESTRATION,
        ],
        _ => &[],
    }
}

/// The registered tools that read only this machine's own files, never the
/// shared store (`mcp-task-tools.allium: ToolsWaitForCompleteRows`).
const STORE_FREE_TOOLS: &[&str] = &["usage-limit_read", "keybinding_search", "keybinding_set"];

/// `resources/list` or `resources/read` past the entry check, which found
/// the rows complete under `entry`: an answer from rows that stopped being
/// complete since is replaced by the not-connected error.
pub(super) async fn answer_resources(
    state: &McpState,
    id: Option<Value>,
    identity: &Result<CallerIdentity, crate::mcp::identity::IdentityError>,
    method: &str,
    params: Option<Value>,
    entry: Option<u64>,
) -> JsonRpcResponse {
    let resp = if method == "resources/list" {
        context::handle_resources_list(state, id, identity, params).await
    } else {
        context::handle_resources_read(state, id, identity, params).await
    };
    if state.db.still_seeded(entry).await {
        resp
    } else {
        JsonRpcResponse::err(resp.id, INTERNAL_ERROR, ROWS_INCOMPLETE)
    }
}

pub(super) const ROWS_INCOMPLETE: &str =
    "The shared store is not connected, or its rows have not all \
arrived yet, so this call was not run: nothing was read or changed. Call it again shortly.";

fn needs_complete_rows(tool_name: &str) -> bool {
    TOOL_NAMES.contains(&tool_name) && !STORE_FREE_TOOLS.contains(&tool_name)
}

/// Add a content block naming the unreadable rows of the kinds `tool_name`
/// reads to a successful answer.
async fn name_unreadable_rows(state: &McpState, tool_name: &str, resp: &mut JsonRpcResponse) {
    let kinds = list_read_kinds(tool_name);
    if kinds.is_empty() {
        return;
    }
    let Some(content) = resp
        .result
        .as_mut()
        .filter(|r| r["isError"] != Value::Bool(true))
        .and_then(|r| r.get_mut("content"))
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    let note = crate::models::unreadable_rows_note(&state.db.unreadable_rows().await, kinds);
    if !note.is_empty() {
        content.push(json!({"type": "text", "text": note.trim_start()}));
    }
}

pub async fn handle_mcp(
    State(state): State<Arc<McpState>>,
    Extension(identity_result): Extension<Result<Caller, IdentityError>>,
    Json(req): Json<JsonRpcRequest>,
) -> Response {
    // JSON-RPC 2.0 §4.1: a Notification (no `id`) must never receive a reply.
    // MCP streamable-HTTP maps this to HTTP 202 Accepted with no body. Replying
    // to `notifications/initialized` (which Claude Code always sends after
    // `initialize`) with `id: null` breaks the client's response schema and
    // aborts the session.
    if req.id.is_none() {
        tracing::debug!(method = %req.method, "received MCP notification (no reply)");
        return StatusCode::ACCEPTED.into_response();
    }

    let id = req.id;
    let response = match req.method.as_str() {
        "initialize" => negotiate_initialize(id, req.params),
        "ping" => JsonRpcResponse::ok(id, json!({})),
        "tools/list" => JsonRpcResponse::ok(id, tool_definitions()),
        method @ ("resources/list" | "resources/read") => match state.db.seeding().await {
            None => JsonRpcResponse::err(id, INTERNAL_ERROR, ROWS_INCOMPLETE),
            entry => {
                answer_resources(
                    &state,
                    id,
                    &identity_result.map(|caller| caller.role),
                    method,
                    req.params,
                    entry,
                )
                .await
            }
        },
        "tools/call" => handle_tools_call(&state, id, &identity_result, req.params).await,
        other => JsonRpcResponse::err(id, METHOD_NOT_FOUND, format!("Method not found: {other}")),
    };

    (StatusCode::OK, Json(response)).into_response()
}
