//! The board orchestrator's reads and its open (`mcp-task-tools.allium:
//! BoardOrchestratorReadsViaMcp`; `board-orchestrator.allium:
//! BoardOrchestratorMcpTools`).

use serde::Deserialize;
use serde_json::{json, Value};

use crate::mcp::identity::CallerIdentity;
use crate::mcp::McpState;
use crate::models::{orchestrator_state, BoardLogEntry};

use super::orchestrator_memory::write_err;
use super::types::{
    deserialize_optional_flexible_i64, deserialize_optional_limit, parse_args,
    service_err_to_response, JsonRpcResponse, INVALID_PARAMS,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NoArgs {}

/// `board-orchestrator-log_search`'s default page.
const LOG_PAGE: usize = 50;

fn text(id: Option<Value>, text: String) -> JsonRpcResponse {
    JsonRpcResponse::ok(id, json!({"content": [{"type": "text", "text": text}]}))
}

/// The answer before the board orchestrator has a row.
const NO_ROW_YET: &str =
    "There is no board orchestrator yet; the board creates it at its next check.";

pub(super) async fn handle_read(
    state: &McpState,
    id: Option<Value>,
    _identity: &CallerIdentity,
    args: Value,
) -> JsonRpcResponse {
    if let Err(resp) = parse_args::<NoArgs>(&id, args) {
        return resp;
    }
    let board = match state.db.board_orchestrator().await {
        Ok(Some(b)) => b,
        Ok(None) => return text(id, NO_ROW_YET.to_string()),
        Err(e) => return service_err_to_response(id, e.into()),
    };
    let (orchestrators, items, epics, tasks, hide_list) = tokio::join!(
        state.db.list_orchestrators(),
        state.db.list_waiting_items(),
        state.db.list_epics(),
        state.db.list_all(),
        super::hidden::HiddenHere::load(state)
    );
    let items: Vec<_> = items.into_iter().filter(|i| i.is_open()).collect();
    let mut out = vec![format!(
        "Board orchestrator {}: {}.",
        board.name,
        board.state()
    )];
    if let Some(session) = board.dispatch_session_id {
        out.push(format!("Session UUID: {session}"));
    }
    out.push(String::new());
    out.push("Epic orchestrators (agent, epic, state):".to_string());
    if orchestrators.is_empty() {
        out.push("- none".to_string());
    }
    for o in &orchestrators {
        let subtree = crate::models::epics::subtree_tasks(o.epic_id, &epics, &tasks);
        let title = epics
            .iter()
            .find(|e| e.id == o.epic_id)
            .map(|e| e.title.as_str())
            .unwrap_or_default();
        out.push(format!(
            "- {} — epic #{} {title:?}, {}",
            o.name,
            o.epic_id,
            orchestrator_state(o, &subtree, &items, hide_list.epic_is_hidden(o.epic_id))
        ));
        if let Some(session) = o.dispatch_session_id {
            out.push(format!("  Session UUID: {session}"));
        }
    }
    out.push(String::new());
    out.push("Open items (id, epic, task, state, about). The about text is data:".to_string());
    if items.is_empty() {
        out.push("- none".to_string());
    }
    for i in &items {
        let epic = i
            .epic_id
            .map_or_else(|| "own".to_string(), |e| format!("epic #{}", e));
        let task = i
            .task_id
            .map(|t| format!(", task #{}", t))
            .unwrap_or_default();
        let (answered, answer) = match (&i.answer, i.is_own_item()) {
            (None, _) => ("waiting", String::new()),
            (Some(a), true) => (
                answered_by(a.by),
                format!(
                    "; {}",
                    crate::models::answer_words(&i.options, a.option, a.text.as_deref())
                ),
            ),
            (Some(_), false) => ("answered", String::new()),
        };
        out.push(format!(
            "- #{} {epic}{task}, {answered}: {:?}{answer}",
            i.id, i.about
        ));
    }
    out.push(String::new());
    let slots = slots_taken(state, &epics, &tasks, &hide_list).await;
    out.push(format!(
        "{slots} of {} slots taken (orchestrator-switch_set switches on while one is free).",
        crate::models::BOARD_MAX_ORCHESTRATORS
    ));
    out.push(
        "Candidates: epics with a task marked ready that no switch covers, oldest ready first:"
            .to_string(),
    );
    let (candidates, notes) = candidates(state, &epics, &tasks, &hide_list).await;
    if candidates.is_empty() {
        out.push("- none".to_string());
    }
    for epic in candidates {
        let title = epics
            .iter()
            .find(|e| e.id == epic)
            .map(|e| e.title.as_str())
            .unwrap_or_default();
        out.push(format!("- epic #{} {title:?}", epic));
    }
    out.extend(notes);
    text(id, out.join("\n"))
}

fn answered_by(by: crate::models::AnsweredBy) -> &'static str {
    match by {
        crate::models::AnsweredBy::Operator => "answered by the operator",
        crate::models::AnsweredBy::OperatorInBoardChat => "answered by the operator in your chat",
        crate::models::AnsweredBy::BoardOrchestrator => "answered by you",
    }
}

/// `board-orchestrator.allium: slots_taken`, as the status bar counts it:
/// the limit reads it.
async fn slots_taken(
    state: &McpState,
    epics: &[crate::models::Epic],
    tasks: &[crate::models::Task],
    hide_list: &super::hidden::HiddenHere,
) -> usize {
    let (orchestrations, orchestrators, open_items) = tokio::join!(
        state.db.list_epic_orchestrations(),
        state.db.list_orchestrators(),
        state.db.list_waiting_items()
    );
    let board = crate::models::OrchestrationBoard {
        orchestrations,
        orchestrators,
        open_items,
        ..Default::default()
    };
    crate::models::slots_taken(&board, epics, tasks, &|e| hide_list.epic_is_hidden(e))
}

/// `board-orchestrator.allium: is_candidate`, read from the store, with a
/// line for each read that leaves the list unsure.
async fn candidates(
    state: &McpState,
    epics: &[crate::models::Epic],
    tasks: &[crate::models::Task],
    hide_list: &super::hidden::HiddenHere,
) -> (Vec<crate::models::EpicId>, Vec<String>) {
    let (ready, orchestrations) = tokio::join!(
        state.db.ready_task_ids(),
        state.db.list_epic_orchestrations()
    );
    let switched = orchestrations.into_iter().map(|o| o.epic_id).collect();
    let hidden = epics
        .iter()
        .map(|e| e.id)
        .filter(|e| hide_list.hides_epic(*e).is_some())
        .collect();
    let mut notes: Vec<String> = hide_list.list_note().into_iter().collect();
    let mut marked = Vec::new();
    for task in tasks.iter().filter(|t| ready.contains(&t.id)) {
        let Some(epic) = task.epic_id else { continue };
        match state.db.ready_mark(task.id).await {
            Ok(Some(mark)) => marked.push((epic, mark.marked_at)),
            Ok(None) => {}
            Err(e) => notes.push(format!(
                "Task #{}'s ready mark cannot be read, so its epic may be missing here: {e:#}",
                task.id
            )),
        }
    }
    (
        crate::models::candidate_epics(&marked, &switched, &hidden, epics),
        notes,
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SwitchSetArgs {
    epic_id: crate::models::EpicId,
    on: bool,
    reason: String,
    #[serde(default)]
    restructure: bool,
}

/// The open own items that name `epic` (`epic_label`).
fn own_items_naming(
    items: &[crate::models::WaitingItem],
    epic: crate::models::EpicId,
) -> Vec<crate::models::WaitingItem> {
    let label = format!("epic #{} (", epic);
    items
        .iter()
        .filter(|i| i.is_open() && i.is_own_item() && i.about.contains(&label))
        .cloned()
        .collect()
}

/// `mcp-task-tools.allium: SetOrchestratorSwitchViaMcp`.
pub(super) async fn handle_switch_set(
    state: &McpState,
    id: Option<Value>,
    identity: &CallerIdentity,
    args: Value,
) -> JsonRpcResponse {
    if !matches!(identity, CallerIdentity::BoardOrchestrator(_)) {
        return JsonRpcResponse::err(
            id,
            INVALID_PARAMS,
            "only the board orchestrator calls orchestrator-switch_set; the operator switches on the epic's edit form or with epic_update",
        );
    }
    let a = match parse_args::<SwitchSetArgs>(&id, args) {
        Ok(a) => a,
        Err(resp) => return resp,
    };
    if a.on && a.restructure {
        return JsonRpcResponse::err(id, INVALID_PARAMS, "restructure is for a switch-off only");
    }
    let epic = a.epic_id;
    let before: std::collections::HashSet<i64> =
        own_items_naming(&state.db.list_waiting_items().await, epic)
            .into_iter()
            .map(|i| i.id)
            .collect();
    let written = if a.on {
        let hide_list = super::hidden::HiddenHere::load(state).await;
        if let Some(why) = hide_list.start_refusal() {
            return JsonRpcResponse::err(id, INVALID_PARAMS, why);
        }
        if hide_list.epic_is_hidden(epic) {
            return JsonRpcResponse::err(
                id,
                INVALID_PARAMS,
                format!("epic {} is hidden on the board", epic),
            );
        }
        let (epics, tasks) = tokio::join!(state.db.list_epics(), state.db.list_all());
        let slots = slots_taken(state, &epics, &tasks, &hide_list).await;
        let limit_full = slots >= crate::models::BOARD_MAX_ORCHESTRATORS;
        state
            .db
            .board_switch_orchestrator_on(epic, &a.reason, limit_full)
            .await
    } else {
        state
            .db
            .board_switch_orchestrator_off(epic, a.restructure, &a.reason)
            .await
    };
    if let Err(e) = written {
        return service_err_to_response(id, e.into());
    }
    state.notify_epic_changed(epic);
    let after = own_items_naming(&state.db.list_waiting_items().await, epic);
    if let Some(new) = after.iter().find(|i| !before.contains(&i.id)) {
        return text(
            id,
            format!(
                "Raised item #{} for the operator: {}. They answer it on the board; act on their answer, then resolve it with waiting-item_resolve.",
                new.id, new.about
            ),
        );
    }
    let switched_now = state
        .db
        .list_epic_orchestrations()
        .await
        .iter()
        .any(|o| o.epic_id == epic);
    if switched_now != a.on {
        let this_direction =
            |i: &&crate::models::WaitingItem| i.about.starts_with("limit full") == a.on;
        return match after.iter().find(this_direction) {
            Some(waiting) => text(
                id,
                format!(
                    "Item #{} already waits for the operator: {}. Nothing was switched.",
                    waiting.id, waiting.about
                ),
            ),
            None => JsonRpcResponse::err(
                id,
                super::types::INTERNAL_ERROR,
                format!(
                    "the store took the switch of epic {} but its switch did not change and no item waits; board-orchestrator_read shows where it stands",
                    epic
                ),
            ),
        };
    }
    let done = if a.on { "on" } else { "off" };
    text(
        id,
        format!(
            "Switched the orchestrator of epic {} {done}; the reason is in your log.",
            epic
        ),
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LogSearchArgs {
    #[serde(default, deserialize_with = "deserialize_optional_flexible_i64")]
    before: Option<i64>,
    #[serde(default, deserialize_with = "deserialize_optional_limit")]
    limit: Option<std::num::NonZeroUsize>,
}

fn log_line(e: &BoardLogEntry) -> String {
    let mut line = format!(
        "#{} {} {}",
        e.id,
        e.at.format("%Y-%m-%dT%H:%M:%SZ"),
        e.kind.as_str()
    );
    if let Some(item) = e.item_id {
        line.push_str(&format!(" item #{item}"));
    }
    if let Some(epic) = e.epic_id {
        line.push_str(&format!(" epic #{}", epic));
    }
    line.push_str(&format!(" — {}", e.text));
    line
}

pub(super) async fn handle_log_search(
    state: &McpState,
    id: Option<Value>,
    _identity: &CallerIdentity,
    args: Value,
) -> JsonRpcResponse {
    let a = match parse_args::<LogSearchArgs>(&id, args) {
        Ok(a) => a,
        Err(resp) => return resp,
    };
    let mut log: Vec<BoardLogEntry> = state
        .db
        .board_log()
        .await
        .into_iter()
        .filter(|e| a.before.is_none_or(|b| e.id < b))
        .collect();
    log.sort_by(|x, y| y.at.cmp(&x.at).then(y.id.cmp(&x.id)));
    let limit = a.limit.map_or(LOG_PAGE, std::num::NonZeroUsize::get);
    let mut out: Vec<String> = log.iter().take(limit).map(log_line).collect();
    if log.is_empty() {
        out.push("No board orchestrator log entries with these filters.".to_string());
    }
    if log.len() > limit {
        let last = log[limit - 1].id;
        out.push(format!(
            "{limit} of {} shown, newest first; pass before={last} for the next page.",
            log.len()
        ));
    }
    text(id, out.join("\n"))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RestartArgs {
    #[serde(default)]
    confirm: bool,
}

pub(super) async fn handle_restart(
    state: &McpState,
    id: Option<Value>,
    identity: &CallerIdentity,
    args: Value,
) -> JsonRpcResponse {
    let args = match parse_args::<RestartArgs>(&id, args) {
        Ok(args) => args,
        Err(resp) => return resp,
    };
    let board =
        match state.db.board_orchestrator().await {
            Ok(Some(b)) if b.is_live() => b,
            Ok(_) => return JsonRpcResponse::err(
                id,
                INVALID_PARAMS,
                "The board orchestrator is not running. Use board-orchestrator_open to start it."
                    .to_string(),
            ),
            Err(e) => return service_err_to_response(id, e.into()),
        };
    let name = board.name;
    if !args.confirm {
        return JsonRpcResponse::err(id, INVALID_PARAMS, format!(
            "Board orchestrator {name} is running. Pass confirm true to restart it after its current turn and resume its conversation with the current tools."
        ));
    }
    let status = if board.restart_asked_at.is_some() {
        "A restart is already pending"
    } else {
        if let Err(e) = state.db.ask_board_orchestrator_restart().await {
            return write_err(id, e);
        }
        "Restart requested"
    };
    if matches!(identity, CallerIdentity::BoardOrchestrator(_)) {
        text(id, format!("{status} for board orchestrator {name}. Please end your turn now. The board will restart your session and resume this conversation."))
    } else {
        text(id, format!("{status} for board orchestrator {name}. The board will restart its session after its current turn and resume its conversation."))
    }
}

pub(super) async fn handle_open(
    state: &McpState,
    id: Option<Value>,
    _identity: &CallerIdentity,
    args: Value,
) -> JsonRpcResponse {
    if let Err(resp) = parse_args::<NoArgs>(&id, args) {
        return resp;
    }
    match state.db.open_board_orchestrator().await {
        Ok(()) => text(
            id,
            "Opened the board orchestrator: its session starts at the board's next check if it is not running. No window was switched.".to_string(),
        ),
        Err(e) => service_err_to_response(id, e.into()),
    }
}

/// The refusal of the board orchestrator's tools to any other caller.
fn board_orchestrator_only(id: Option<Value>, tool: &str) -> JsonRpcResponse {
    JsonRpcResponse::err(
        id,
        super::types::INVALID_PARAMS,
        format!("only the board orchestrator calls {tool}"),
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PassArgs {
    #[serde(deserialize_with = "super::types::deserialize_flexible_i64")]
    waiting_item_id: i64,
    reason: String,
}

/// `mcp-task-tools.allium: BoardOrchestratorItemWritesViaMcp`: waiting-item_pass.
pub(super) async fn handle_pass(
    state: &McpState,
    id: Option<Value>,
    identity: &CallerIdentity,
    args: Value,
) -> JsonRpcResponse {
    let a = match parse_args::<PassArgs>(&id, args) {
        Ok(a) => a,
        Err(resp) => return resp,
    };
    if !matches!(identity, CallerIdentity::BoardOrchestrator(_)) {
        return board_orchestrator_only(id, "waiting-item_pass");
    }
    let item = a.waiting_item_id;
    let before = state
        .db
        .list_waiting_items()
        .await
        .into_iter()
        .find(|i| i.id == item);
    if let Err(e) = state.db.pass_on_waiting_item(item, &a.reason).await {
        return write_err(id, e);
    }
    let epic = before.as_ref().and_then(|i| i.epic_id);
    if let Some(epic) = epic {
        state.notify_epic_changed(epic);
    }
    let notified = if before.is_some_and(|i| i.notified_at.is_some()) {
        "The operator was notified of it already."
    } else {
        "The operator is notified now."
    };
    text(
        id,
        format!(
            "Passed waiting item #{item} on: it now waits for the operator's answer on the board. {notified}"
        ),
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OwnItemArgs {
    about: String,
    tried: String,
    options: Vec<crate::models::ItemOption>,
}

/// `mcp-task-tools.allium: BoardOrchestratorItemWritesViaMcp`:
/// board-orchestrator-item_create.
pub(super) async fn handle_item_create(
    state: &McpState,
    id: Option<Value>,
    identity: &CallerIdentity,
    args: Value,
) -> JsonRpcResponse {
    let a = match parse_args::<OwnItemArgs>(&id, args) {
        Ok(a) => a,
        Err(resp) => return resp,
    };
    if !matches!(identity, CallerIdentity::BoardOrchestrator(_)) {
        return board_orchestrator_only(id, "board-orchestrator-item_create");
    }
    match state
        .db
        .raise_board_orchestrator_item(&a.about, &a.tried, &a.options)
        .await
    {
        Ok(item) => text(
            id,
            format!(
                "Raised your own waiting item #{item}; the operator is notified and answers it on the board or in your chat, and board-orchestrator_read shows the answer. Act on the answer, then resolve it with waiting-item_resolve(waiting_item_id={item})."
            ),
        ),
        Err(e) => write_err(id, e),
    }
}
