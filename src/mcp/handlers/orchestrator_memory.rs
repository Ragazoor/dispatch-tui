//! An orchestrator's memory tools and the reads of it (`orchestrators.allium:
//! OrchestratorMcpTools`; `mcp-task-tools.allium: OrchestratorMemoryViaMcp`,
//! `ResolveWaitingItemViaMcp`, `ReadOrchestratorLogViaMcp`, `EpicNotesViaMcp`).
//! The board orchestrator can manage notes across epics.

use serde::Deserialize;
use serde_json::{json, Value};

use crate::mcp::identity::CallerIdentity;
use crate::mcp::McpState;
use crate::models::{
    item_line, log_line, newest_first, note_line, notes_in_order, open_items, orchestrator_state,
    Epic, EpicId, Orchestrator, OrchestratorLogEntry, Task, TaskChange, TaskId,
    ORCHESTRATOR_LOG_SHOWN as LOG_SHOWN,
};
use crate::service::ServiceError;

use super::types::{
    deserialize_flexible_i64, deserialize_flexible_id, deserialize_optional_flexible_i64,
    deserialize_optional_flexible_id, deserialize_optional_limit, parse_args,
    service_err_to_response, JsonRpcResponse, INVALID_PARAMS,
};

/// `orchestrator-log_search`'s default page.
const LOG_PAGE: usize = 50;

fn text(id: Option<Value>, text: String) -> JsonRpcResponse {
    JsonRpcResponse::ok(id, json!({"content": [{"type": "text", "text": text}]}))
}

pub(super) fn write_err(id: Option<Value>, e: anyhow::Error) -> JsonRpcResponse {
    service_err_to_response(id, e.into())
}

/// The calling orchestrator, or the refusal for any other caller.
async fn calling_orchestrator(
    state: &McpState,
    identity: &CallerIdentity,
    tool: &str,
) -> Result<Orchestrator, ServiceError> {
    let CallerIdentity::Orchestrator(name) = identity else {
        return Err(ServiceError::Validation(format!(
            "{tool} is an orchestrator's tool: only an epic's orchestrator calls it"
        )));
    };
    super::orchestration::orchestrator_named(state, name)
        .await?
        .ok_or_else(|| ServiceError::Validation(format!("no orchestrator is named {name}")))
}

macro_rules! orchestrator_or_refuse {
    ($state:expr, $id:expr, $identity:expr, $tool:literal) => {
        match calling_orchestrator($state, $identity, $tool).await {
            Ok(o) => o,
            Err(e @ ServiceError::RowsIncomplete) => return service_err_to_response($id, e),
            Err(why) => return JsonRpcResponse::err($id, INVALID_PARAMS, why.to_string()),
        }
    };
}

/// The more-entries line a read ends on when it cut the log.
fn more_line(
    shown: usize,
    total: usize,
    epic: crate::models::EpicId,
    task: Option<TaskId>,
) -> String {
    let task = task.map(|t| format!(", task_id={}", t)).unwrap_or_default();
    format!(
        "\n  ({shown} of {total} shown; orchestrator-log_search(epic_id={}{task}) reads the rest)",
        epic
    )
}

pub(super) fn push_notes(out: &mut String, notes: &[crate::models::EpicNote], epic_id: EpicId) {
    let notes = notes_in_order(notes, epic_id);
    if !notes.is_empty() {
        out.push_str("\nNotes:");
        for n in notes {
            out.push_str(&format!("\n  {}", note_line(n)));
        }
    }
}

/// `GetEpicViaMcp`'s orchestrator lines after its switch line, for an epic
/// whose own switch is on, each with its leading newline.
pub(super) async fn epic_memory_lines(
    state: &McpState,
    epic: &Epic,
    hidden: &super::hidden::HiddenHere,
) -> String {
    let (orchestrators, log, notes, items, epics, tasks) = tokio::join!(
        state.db.list_orchestrators(),
        state.db.orchestrator_log_of_epic(epic.id),
        state.db.list_epic_notes(),
        state.db.list_waiting_items(),
        state.db.list_epics(),
        state.db.list_all_tasks_with_epic_id()
    );
    let subtree = crate::models::epics::descendant_epic_ids(epic.id, &epics);
    let subtree_tasks: Vec<&Task> = tasks
        .iter()
        .filter(|t| {
            t.epic_id
                .is_some_and(|e| e == epic.id || subtree.contains(&e))
        })
        .collect();
    let epic_hidden = hidden.epic_is_hidden(epic.id);
    let mut out = String::new();
    for o in orchestrators.iter().filter(|o| o.epic_id == epic.id) {
        out.push_str(&format!(
            "\nOrchestrator {}: {}",
            o.name,
            orchestrator_state(o, &subtree_tasks, &items, epic_hidden)
        ));
        if let Some(session) = o.dispatch_session_id {
            out.push_str(&format!("\nSession UUID: {session}"));
        }
    }
    let open = open_items(&items, epic.id);
    if !open.is_empty() {
        out.push_str("\nWaiting for the operator:");
        for i in open {
            out.push_str(&format!("\n  {}", item_line(i)));
        }
    }
    push_notes(&mut out, &notes, epic.id);
    let entries = newest_first(&log, |_| true);
    if !entries.is_empty() {
        out.push_str("\nLog:");
        for e in entries.iter().take(LOG_SHOWN) {
            out.push_str(&format!("\n  {}", log_line(e)));
        }
        if entries.len() > LOG_SHOWN {
            out.push_str(&more_line(LOG_SHOWN, entries.len(), epic.id, None));
        }
    }
    out
}

/// The newest `limit` of `changes`, newest first, one line each.
fn newest_change_lines(changes: &[TaskChange], limit: usize) -> Vec<String> {
    let mut newest: Vec<&TaskChange> = changes.iter().collect();
    newest.sort_by_key(|c| std::cmp::Reverse(c.id));
    newest.iter().take(limit).map(|c| c.line()).collect()
}

/// `GetTaskViaMcp`'s `Changes` lines, with their leading newline, or
/// nothing when the task has no recorded change.
pub(crate) fn task_change_lines(changes: &[TaskChange]) -> String {
    let lines = newest_change_lines(changes, LOG_SHOWN);
    if lines.is_empty() {
        return String::new();
    }
    format!("\nChanges:\n  {}", lines.join("\n  "))
}

/// `GetTaskViaMcp`'s `Orchestrator log` lines, with their leading newline,
/// or nothing when no entry names the task.
pub(crate) fn task_log_lines(log: &[OrchestratorLogEntry], task: &Task) -> String {
    let entries = newest_first(log, |e| e.task_id == Some(task.id));
    let Some(first) = entries.first() else {
        return String::new();
    };
    let mut out = String::from("\nOrchestrator log:");
    for e in entries.iter().take(LOG_SHOWN) {
        out.push_str(&format!("\n  {}", log_line(e)));
    }
    if entries.len() > LOG_SHOWN {
        out.push_str(&more_line(
            LOG_SHOWN,
            entries.len(),
            first.epic_id,
            Some(task.id),
        ));
    }
    out
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AnswerArgs {
    #[serde(deserialize_with = "deserialize_flexible_id")]
    task_id: TaskId,
    question: String,
    answer: String,
    reason: String,
}

pub(super) async fn handle_answer_record(
    state: &McpState,
    id: Option<Value>,
    identity: &CallerIdentity,
    args: Value,
) -> JsonRpcResponse {
    let a = match parse_args::<AnswerArgs>(&id, args) {
        Ok(a) => a,
        Err(resp) => return resp,
    };
    let o = orchestrator_or_refuse!(state, id, identity, "orchestrator-answer_record");
    match state
        .db
        .record_orchestrator_answer(&o.name, a.task_id, &a.question, &a.answer, &a.reason)
        .await
    {
        Ok(()) => {
            state.notify_epic_changed(o.epic_id);
            text(
                id,
                format!(
                    "Recorded your answer to task #{} in epic {}'s log. Send the answer to its agent as a message if you have not.",
                    a.task_id, o.epic_id
                ),
            )
        }
        Err(e) => write_err(id, e),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TroubleArgs {
    #[serde(deserialize_with = "deserialize_flexible_id")]
    task_id: TaskId,
    trouble: String,
    text: String,
}

pub(super) async fn handle_trouble_record(
    state: &McpState,
    id: Option<Value>,
    identity: &CallerIdentity,
    args: Value,
) -> JsonRpcResponse {
    let a = match parse_args::<TroubleArgs>(&id, args) {
        Ok(a) => a,
        Err(resp) => return resp,
    };
    let o = orchestrator_or_refuse!(state, id, identity, "orchestrator-trouble_record");
    match state
        .db
        .record_orchestrator_trouble(&o.name, a.task_id, &a.trouble, &a.text)
        .await
    {
        Ok(()) => {
            state.notify_epic_changed(o.epic_id);
            text(
                id,
                format!(
                    "Recorded your retry for {} on task #{}. This is its one retry: if the trouble comes back, raise a waiting item.",
                    a.trouble, a.task_id
                ),
            )
        }
        Err(e) => write_err(id, e),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SummaryArgs {
    text: String,
}

pub(super) async fn handle_summary_record(
    state: &McpState,
    id: Option<Value>,
    identity: &CallerIdentity,
    args: Value,
) -> JsonRpcResponse {
    let a = match parse_args::<SummaryArgs>(&id, args) {
        Ok(a) => a,
        Err(resp) => return resp,
    };
    let o = orchestrator_or_refuse!(state, id, identity, "orchestrator-summary_record");
    match state.db.record_orchestrator_summary(&o.name, &a.text).await {
        Ok(()) => {
            state.notify_epic_changed(o.epic_id);
            text(
                id,
                format!("Recorded the closing summary of epic {}.", o.epic_id),
            )
        }
        Err(e) => write_err(id, e),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RaiseArgs {
    #[serde(default)]
    task_id: Option<super::types::FlexibleId<TaskId>>,
    about: String,
    tried: String,
    options: Vec<crate::models::ItemOption>,
}

pub(super) async fn handle_item_create(
    state: &McpState,
    id: Option<Value>,
    identity: &CallerIdentity,
    args: Value,
) -> JsonRpcResponse {
    let a = match parse_args::<RaiseArgs>(&id, args) {
        Ok(a) => a,
        Err(resp) => return resp,
    };
    let o = orchestrator_or_refuse!(state, id, identity, "waiting-item_create");
    let task = a.task_id.map(|t| t.0);
    match state
        .db
        .raise_waiting_item(&o.name, task, &a.about, &a.tried, &a.options)
        .await
    {
        Ok(item) => {
            state.notify_epic_changed(o.epic_id);
            text(
                id,
                format!(
                    "Raised waiting item #{item} for the operator in epic {}. The operator's answer wakes you; act on it, then resolve the item with waiting-item_resolve(waiting_item_id={item}).",
                    o.epic_id
                ),
            )
        }
        Err(e) => write_err(id, e),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ItemAnswerArgs {
    #[serde(deserialize_with = "deserialize_flexible_i64")]
    waiting_item_id: i64,
    #[serde(default)]
    option: Option<u32>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    rule_cited: Option<String>,
    #[serde(default)]
    in_dialog: Option<bool>,
}

/// Who an answer through the tool is stored as, and its rule, or the
/// refusal (`mcp-task-tools.allium: AnswerWaitingItemViaMcp`).
fn answerer(
    identity: &CallerIdentity,
    rule_cited: Option<&str>,
    in_dialog: Option<bool>,
) -> Result<(crate::models::AnsweredBy, Option<String>), String> {
    use crate::models::AnsweredBy;
    let rule = rule_cited.map(str::trim).filter(|r| !r.is_empty());
    match identity {
        CallerIdentity::Session if rule_cited.is_none() && in_dialog.is_none() => {
            Ok((AnsweredBy::Operator, None))
        }
        CallerIdentity::Session => {
            Err("rule_cited and in_dialog are the board orchestrator's".into())
        }
        CallerIdentity::BoardOrchestrator(_) => match (rule, in_dialog.unwrap_or(false)) {
            (Some(rule), false) => Ok((AnsweredBy::BoardOrchestrator, Some(rule.to_string()))),
            (None, true) if rule_cited.is_none() => Ok((AnsweredBy::OperatorInBoardChat, None)),
            _ => Err(
                "the board orchestrator answers by a rule (rule_cited) or records the operator's \
                 dialog answer (in_dialog true)"
                    .into(),
            ),
        },
        _ => Err(
            "only the operator answers waiting items, on the board or from their own session; \
             an orchestrator or a task agent does not"
                .into(),
        ),
    }
}

pub(super) async fn handle_item_answer(
    state: &McpState,
    id: Option<Value>,
    identity: &CallerIdentity,
    args: Value,
) -> JsonRpcResponse {
    let a = match parse_args::<ItemAnswerArgs>(&id, args) {
        Ok(a) => a,
        Err(resp) => return resp,
    };
    let (by, rule) = match answerer(identity, a.rule_cited.as_deref(), a.in_dialog) {
        Ok(found) => found,
        Err(why) => return JsonRpcResponse::err(id, INVALID_PARAMS, why),
    };
    let item = a.waiting_item_id;
    let written = state
        .db
        .answer_waiting_item_as(item, a.option, a.text.as_deref(), by, rule.as_deref())
        .await;
    if written.is_ok() {
        notify_item_epic(state, item).await;
    }
    let stored_as = match (by, rule) {
        (crate::models::AnsweredBy::BoardOrchestrator, Some(rule)) => {
            format!(" as the board orchestrator's, under {rule}")
        }
        (crate::models::AnsweredBy::OperatorInBoardChat, _) => {
            " as the operator's, given in your chat".to_string()
        }
        _ => String::new(),
    };
    match written {
        Ok(()) => text(
            id,
            format!(
                "Answered waiting item #{item}{stored_as}. The item stays open: its orchestrator acts on the answer and resolves it."
            ),
        ),
        Err(e) => write_err(id, e),
    }
}

/// Refreshes the epic of item `item`, if it has one.
async fn notify_item_epic(state: &McpState, item: i64) {
    let epic = state
        .db
        .list_waiting_items()
        .await
        .into_iter()
        .find(|i| i.id == item)
        .and_then(|i| i.epic_id);
    if let Some(epic) = epic {
        state.notify_epic_changed(epic);
    }
}

/// `WaitingItemAnswered`, from the MCP tool or from an orchestrator's pane:
/// the store's write, then a refresh of the item's epic.
pub(super) async fn answer_item(
    state: &McpState,
    item: i64,
    option: Option<u32>,
    text: Option<&str>,
) -> anyhow::Result<()> {
    state.db.answer_waiting_item(item, option, text).await?;
    notify_item_epic(state, item).await;
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ResolveArgs {
    #[serde(deserialize_with = "deserialize_flexible_i64")]
    waiting_item_id: i64,
}

pub(super) async fn handle_item_resolve(
    state: &McpState,
    id: Option<Value>,
    identity: &CallerIdentity,
    args: Value,
) -> JsonRpcResponse {
    let a = match parse_args::<ResolveArgs>(&id, args) {
        Ok(a) => a,
        Err(resp) => return resp,
    };
    let before = match state.db.waiting_item(a.waiting_item_id).await {
        Ok(item) => item,
        Err(e) => return write_err(id, e),
    };
    if let CallerIdentity::BoardOrchestrator(_) = identity {
        let of_an_epic = before
            .filter(|i| i.is_keeps_dying_item())
            .and_then(|i| i.epic_id);
        if let Some(epic) = of_an_epic {
            return match state.db.board_resolve_down_item(a.waiting_item_id).await {
                Ok(()) => {
                    state.notify_epic_changed(epic);
                    text(
                        id,
                        format!(
                            "Resolved waiting item #{}: the orchestrator of epic {} works again after your restart.",
                            a.waiting_item_id, epic
                        ),
                    )
                }
                Err(e) => write_err(id, e),
            };
        }
        return match state
            .db
            .board_orchestrator_resolve_item(a.waiting_item_id)
            .await
        {
            Ok(()) => text(
                id,
                format!("Resolved waiting item #{}, your own.", a.waiting_item_id),
            ),
            Err(e) => write_err(id, e),
        };
    }
    match state.db.resolve_waiting_item(a.waiting_item_id).await {
        Ok(()) => {
            let reply = match before {
                Some(crate::models::WaitingItem {
                    epic_id: Some(epic),
                    ..
                }) => {
                    state.notify_epic_changed(epic);
                    format!(
                        "Resolved waiting item #{} of epic {}.",
                        a.waiting_item_id, epic
                    )
                }
                Some(_) => format!(
                    "Resolved waiting item #{}, the board orchestrator's own.",
                    a.waiting_item_id
                ),
                None => format!("Resolved waiting item #{}.", a.waiting_item_id),
            };
            text(id, reply)
        }
        Err(e) => write_err(id, e),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RestartArgs {
    epic_id: crate::models::EpicId,
    #[serde(default)]
    confirm: bool,
}

/// `mcp-task-tools.allium: RestartOrchestratorViaMcp`.
pub(super) async fn handle_orchestrator_restart(
    state: &McpState,
    id: Option<Value>,
    identity: &CallerIdentity,
    args: Value,
) -> JsonRpcResponse {
    let a = match parse_args::<RestartArgs>(&id, args) {
        Ok(a) => a,
        Err(resp) => return resp,
    };
    let epic = a.epic_id;
    let covering = match crate::store::covering(&*state.db, Some(epic)).await {
        Ok(found) => found,
        Err(e) if crate::store::is_rows_incomplete(&e) => {
            return service_err_to_response(id, ServiceError::RowsIncomplete)
        }
        Err(e) => {
            return JsonRpcResponse::err(
                id,
                crate::mcp::handlers::types::INTERNAL_ERROR,
                format!("{e:#}"),
            )
        }
    };
    let Some((covering, _)) = covering else {
        return JsonRpcResponse::err(
            id,
            INVALID_PARAMS,
            format!("no orchestrator covers epic {}", a.epic_id),
        );
    };
    let (orchestrators, complete) =
        crate::store::read_whole(&*state.db, state.db.list_orchestrators()).await;
    let Some(o) = orchestrators
        .into_iter()
        .filter(|o| o.epic_id == covering.id)
        .min_by_key(|o| o.id)
    else {
        if !complete {
            return service_err_to_response(id, ServiceError::RowsIncomplete);
        }
        return JsonRpcResponse::err(
            id,
            INVALID_PARAMS,
            format!(
                "epic {} has no orchestrator yet; the board makes one once the epic has open work or an open item",
                covering.id
            ),
        );
    };
    if o.is_live() && !a.confirm {
        return JsonRpcResponse::err(
            id,
            INVALID_PARAMS,
            format!(
                "orchestrator {} of {} is running: a restart ends its session once its current turn ends and resumes its conversation, so it loads the tools the board offers now; pass confirm true to ask for it",
                o.name,
                covering.reference()
            ),
        );
    }
    let hidden = super::hidden::HiddenHere::load(state).await;
    if let Some(why) = hidden.start_refusal() {
        return JsonRpcResponse::err(id, INVALID_PARAMS, why);
    }
    if let Some((hider, title)) = hidden.hides_epic(covering.id) {
        return JsonRpcResponse::err(
            id,
            INVALID_PARAMS,
            format!(
                "orchestrator {} of epic {} has no session while epic {} ({title}) is hidden on this machine's board; showing it again starts the session",
                o.name, covering.id, hider
            ),
        );
    }
    if o.is_live() {
        return ask_restart(state, id, identity, &o, &covering).await;
    }
    if matches!(identity, CallerIdentity::BoardOrchestrator(_)) {
        return match state.db.board_restart_orchestrator(o.id).await {
            Ok(()) => {
                state.notify_epic_changed(covering.id);
                text(
                    id,
                    format!(
                        "Restarted orchestrator {} of {} once more: the board starts its session at its next check. Once it completes a turn, resolve its keeps-dying item with waiting-item_resolve; if it dies again, pass the item on with waiting-item_pass.",
                        o.name,
                        covering.reference()
                    ),
                )
            }
            Err(e) => write_err(id, e),
        };
    }
    match state.db.restart_orchestrator(o.id).await {
        Ok(()) => {
            state.notify_epic_changed(covering.id);
            text(
                id,
                format!(
                    "Restarted orchestrator {} of {}: the board starts its session at its next check.",
                    o.name,
                    covering.reference()
                ),
            )
        }
        Err(e) => write_err(id, e),
    }
}

/// `orchestrators.allium: AskToRestartARunningOrchestrator`, once the caller
/// confirmed it (`RestartOrchestratorViaMcp`).
async fn ask_restart(
    state: &McpState,
    id: Option<Value>,
    identity: &CallerIdentity,
    o: &crate::models::Orchestrator,
    covering: &crate::models::Epic,
) -> JsonRpcResponse {
    let epic = covering.reference();
    if o.restart_asked_at.is_some() {
        return text(
            id,
            format!(
                "A restart of orchestrator {} of {epic} is already asked: the board restarts its session when its current turn ends.",
                o.name
            ),
        );
    }
    if let Err(e) = state.db.ask_orchestrator_restart(o.id).await {
        return write_err(id, e);
    }
    state.notify_epic_changed(covering.id);
    let reply = if matches!(identity, CallerIdentity::Orchestrator(name) if *name == o.name) {
        format!(
            "Restart asked for you, orchestrator {} of {epic}: end your turn now. The board restarts your session when the turn ends and resumes this conversation.",
            o.name
        )
    } else {
        format!(
            "Asked orchestrator {} of {epic} to restart: the board restarts its session when its current turn ends, and resumes its conversation.",
            o.name
        )
    };
    text(id, reply)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NoteCreateArgs {
    #[serde(default, deserialize_with = "deserialize_optional_flexible_id")]
    epic_id: Option<EpicId>,
    text: String,
}

pub(super) async fn handle_note_create(
    state: &McpState,
    id: Option<Value>,
    identity: &CallerIdentity,
    args: Value,
) -> JsonRpcResponse {
    let a = match parse_args::<NoteCreateArgs>(&id, args) {
        Ok(a) => a,
        Err(resp) => return resp,
    };
    let (name, epic) = if let CallerIdentity::BoardOrchestrator(name) = identity {
        let Some(epic) = a.epic_id else {
            return JsonRpcResponse::err(
                id,
                INVALID_PARAMS,
                "the board orchestrator must supply epic_id for a note",
            );
        };
        (name.clone(), epic)
    } else {
        let o = orchestrator_or_refuse!(state, id, identity, "epic-note_create");
        (o.name, o.epic_id)
    };
    match state.db.write_epic_note(&name, a.epic_id, &a.text).await {
        Ok(note) => {
            state.notify_epic_changed(epic);
            text(id, format!("Wrote note #{note} for epic {epic}."))
        }
        Err(e) => write_err(id, e),
    }
}

/// The epic for the reply and change notification. The reducer checks
/// the writer against the note in the same transaction as the write.
async fn note_writer(
    state: &McpState,
    identity: &CallerIdentity,
    tool: &str,
    note_id: i64,
) -> Result<(String, EpicId), ServiceError> {
    if let CallerIdentity::BoardOrchestrator(name) = identity {
        let note =
            state.db.epic_note(note_id).await?.ok_or_else(|| {
                ServiceError::Validation(format!("note {note_id} does not exist"))
            })?;
        return Ok((name.clone(), note.epic_id));
    }
    let o = calling_orchestrator(state, identity, tool).await?;
    Ok((o.name, o.epic_id))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NoteUpdateArgs {
    #[serde(deserialize_with = "deserialize_flexible_i64")]
    epic_note_id: i64,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    done: Option<bool>,
}

pub(super) async fn handle_note_update(
    state: &McpState,
    id: Option<Value>,
    identity: &CallerIdentity,
    args: Value,
) -> JsonRpcResponse {
    let a = match parse_args::<NoteUpdateArgs>(&id, args) {
        Ok(a) => a,
        Err(resp) => return resp,
    };
    let (name, epic) = match note_writer(state, identity, "epic-note_update", a.epic_note_id).await
    {
        Ok(writer) => writer,
        Err(e) => return service_err_to_response(id, e),
    };
    match state
        .db
        .change_epic_note(&name, a.epic_note_id, a.text.as_deref(), a.done)
        .await
    {
        Ok(()) => {
            state.notify_epic_changed(epic);
            text(
                id,
                format!("Updated note #{} of epic {epic}.", a.epic_note_id),
            )
        }
        Err(e) => write_err(id, e),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NoteDeleteArgs {
    #[serde(deserialize_with = "deserialize_flexible_i64")]
    epic_note_id: i64,
}

pub(super) async fn handle_note_delete(
    state: &McpState,
    id: Option<Value>,
    identity: &CallerIdentity,
    args: Value,
) -> JsonRpcResponse {
    let a = match parse_args::<NoteDeleteArgs>(&id, args) {
        Ok(a) => a,
        Err(resp) => return resp,
    };
    let (name, epic) = match note_writer(state, identity, "epic-note_delete", a.epic_note_id).await
    {
        Ok(writer) => writer,
        Err(e) => return service_err_to_response(id, e),
    };
    match state.db.remove_epic_note(&name, a.epic_note_id).await {
        Ok(()) => {
            state.notify_epic_changed(epic);
            text(
                id,
                format!("Deleted note #{} of epic {epic}.", a.epic_note_id),
            )
        }
        Err(e) => write_err(id, e),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LogSearchArgs {
    #[serde(deserialize_with = "deserialize_flexible_id")]
    epic_id: crate::models::EpicId,
    #[serde(default)]
    task_id: Option<super::types::FlexibleId<TaskId>>,
    #[serde(default, deserialize_with = "deserialize_optional_flexible_i64")]
    before: Option<i64>,
    #[serde(default, deserialize_with = "deserialize_optional_limit")]
    limit: Option<std::num::NonZeroUsize>,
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
    let task = a.task_id.map(|t| t.0);
    let log = state.db.orchestrator_log_of_epic(a.epic_id).await;
    let entries = newest_first(&log, |e| {
        task.is_none_or(|t| e.task_id == Some(t)) && a.before.is_none_or(|b| e.id < b)
    });
    let limit = a.limit.map_or(LOG_PAGE, std::num::NonZeroUsize::get);
    let mut out: Vec<String> = entries.iter().take(limit).map(|e| log_line(e)).collect();
    if entries.is_empty() {
        out.push(format!(
            "No log entries for epic {} with these filters.",
            a.epic_id
        ));
    }
    if entries.len() > limit {
        let last = entries[limit - 1].id;
        out.push(format!(
            "{limit} of {} shown, newest first; pass before={last} for the next page.",
            entries.len()
        ));
    }
    if a.before.is_none() {
        let changes = board_changes(state, a.epic_id, task).await;
        let lines = newest_change_lines(&changes, limit);
        if !lines.is_empty() {
            out.push(String::new());
            out.push("Board changes, newest first:".to_string());
            out.extend(lines);
        }
    }
    text(id, out.join("\n"))
}

/// The recorded changes of `epic`'s subtree tasks, kept to `task` when
/// given (`ReadOrchestratorLogViaMcp`'s "Board changes" section).
async fn board_changes(
    state: &McpState,
    epic: crate::models::EpicId,
    task: Option<TaskId>,
) -> Vec<TaskChange> {
    let (epics, tasks) = tokio::join!(
        state.db.list_epics(),
        state.db.list_all_tasks_with_epic_id()
    );
    let ids: Vec<TaskId> = crate::models::epics::subtree_tasks(epic, &epics, &tasks)
        .into_iter()
        .map(|t| t.id)
        .filter(|id| task.is_none_or(|t| t == *id))
        .collect();
    state.db.task_changes_of(&ids).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::TaskStatus;
    use crate::models::{EpicId, TaskBuilder};

    fn row(live: bool) -> Orchestrator {
        Orchestrator {
            dispatch_session_id: None,
            migrated_directory: String::new(),
            id: 1,
            epic_id: EpicId(1),
            host: "host-a".into(),
            name: "o".into(),
            tmux_window: live
                .then(|| crate::models::TmuxWindow::legacy_for_orchestrator(EpicId(1))),
            started_at: None,
            restarted_once: false,
            session_died: false,
            last_turn_at: None,
            restart_asked_at: None,
        }
    }

    fn task(status: TaskStatus, host: Option<&str>) -> Task {
        let mut t = TaskBuilder::new(1).epic(Some(1)).status(status).build();
        t.host = host.map(str::to_string);
        t
    }

    /// orchestrators.allium: orchestrator_state.
    #[test]
    fn the_state_follows_the_session_and_the_work() {
        let running = task(TaskStatus::Running, Some("host-a"));
        let running_there = task(TaskStatus::Running, Some("host-b"));
        let done = task(TaskStatus::Done, None);

        assert_eq!(
            orchestrator_state(&row(true), &[&running], &[], false),
            "working"
        );
        assert_eq!(
            orchestrator_state(&row(true), &[&running_there], &[], false),
            "working"
        );
        assert_eq!(orchestrator_state(&row(true), &[&done], &[], false), "idle");
        assert_eq!(
            orchestrator_state(&row(false), &[&done], &[], false),
            "resting"
        );
        assert_eq!(
            orchestrator_state(&row(false), &[&running_there], &[], false),
            "down"
        );
    }

    fn open_item(host: &str) -> crate::models::WaitingItem {
        crate::models::WaitingItem {
            id: 1,
            epic_id: Some(EpicId(1)),
            host: host.into(),
            task_id: None,
            about: "which way?".into(),
            tried: "asked".into(),
            recommendation: "left".into(),
            options: vec![],
            answer: None,
            raised_at: chrono::Utc::now(),
            notified_at: None,
            resolved_at: None,
        }
    }

    /// orchestrators.allium: orchestrator_state. An open item of the epic,
    /// whatever host it names, keeps a session wanted after the work is done.
    #[test]
    fn an_open_item_makes_a_missing_session_down_whatever_host_it_names() {
        let done = task(TaskStatus::Done, None);

        assert_eq!(
            orchestrator_state(&row(false), &[&done], &[open_item("host-a")], false),
            "down"
        );
        assert_eq!(
            orchestrator_state(&row(false), &[&done], &[open_item("host-b")], false),
            "down"
        );
        assert_eq!(
            orchestrator_state(&row(false), &[&done], &[], false),
            "resting"
        );
        assert_eq!(
            orchestrator_state(&row(false), &[&done], &[open_item("host-a")], true),
            "hidden"
        );
    }

    /// orchestrators.allium: orchestrator_state, hidden.
    #[test]
    fn a_hidden_epics_orchestrator_with_open_work_reads_hidden_not_down() {
        let running_there = task(TaskStatus::Running, Some("host-b"));
        let done = task(TaskStatus::Done, None);

        assert_eq!(
            orchestrator_state(&row(false), &[&running_there], &[], true),
            "hidden"
        );
        assert_eq!(
            orchestrator_state(&row(false), &[&done], &[], true),
            "resting"
        );
    }
}

/// The GitHub paths of the repositories the tasks of `epic`'s subtree use
/// (`orchestrator-rules.allium: WhatAnEpicOrchestratorLoads`).
async fn subtree_github_paths(
    state: &McpState,
    epic: crate::models::EpicId,
) -> std::collections::BTreeSet<String> {
    let (epics, tasks, github) = tokio::join!(
        state.db.list_epics(),
        state.db.list_all_tasks_with_epic_id(),
        state.db.list_repo_github_paths()
    );
    crate::dispatch::subtree_github_paths(epic, &epics, &tasks, &github)
}

/// `orchestrator-rules.allium: ReadTheRules`.
pub(super) async fn handle_rules_read(
    state: &McpState,
    id: Option<Value>,
    identity: &CallerIdentity,
    _args: Value,
) -> JsonRpcResponse {
    // The dispatch gate already matched the name to this machine's board
    // orchestrator.
    if let CallerIdentity::BoardOrchestrator(_) = identity {
        return text(
            id,
            crate::dispatch::board_orchestrator_rules_text(&state.orchestrator_rules),
        );
    }
    let o = orchestrator_or_refuse!(state, id, identity, "orchestrator-rules_read");
    let repos = subtree_github_paths(state, o.epic_id).await;
    text(
        id,
        crate::dispatch::epic_orchestrator_rules_text(&state.orchestrator_rules, o.epic_id, &repos),
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum RuleFileArg {
    General,
    Epic,
    ThisEpic,
    Board,
    Repo,
}

/// The refusal of a board orchestrator's change to any other file.
const BOARD_FILES_ONLY: &str =
    "the board orchestrator proposes changes to general.md and board.md only";

/// The file a rule change names: refused unless `github_path` goes with
/// `repo` alone and is a repository a task of `epic`'s subtree uses. A
/// `None` epic is the board orchestrator's change.
async fn rule_file(
    state: &McpState,
    epic: Option<crate::models::EpicId>,
    file: RuleFileArg,
    github_path: Option<String>,
) -> Result<crate::dispatch::RulesFile, String> {
    let Some(epic) = epic else {
        return match (file, github_path) {
            (RuleFileArg::General, None) => Ok(crate::dispatch::RulesFile::General),
            (RuleFileArg::Board, None) => Ok(crate::dispatch::RulesFile::Board),
            _ => Err(BOARD_FILES_ONLY.into()),
        };
    };
    match (file, github_path) {
        (RuleFileArg::Repo, Some(github_path)) => {
            let repos = subtree_github_paths(state, epic).await;
            if repos.contains(&github_path) {
                return crate::dispatch::RepoFile::new(&github_path)
                    .map(crate::dispatch::RulesFile::Repo)
                    .map_err(|e| e.to_string());
            }
            let known = if repos.is_empty() {
                "none".to_string()
            } else {
                repos.into_iter().collect::<Vec<_>>().join(", ")
            };
            Err(format!(
                "github_path {github_path} is not a repository a task of epic {} uses; those are: \
                 {known}",
                epic
            ))
        }
        (RuleFileArg::Repo, None) => {
            Err("file repo needs github_path, the repository's owner/repo".into())
        }
        (_, Some(_)) => {
            Err("github_path belongs only to file repo; leave it out for other files".into())
        }
        (RuleFileArg::Board, None) => Err(
            "board.md is the board orchestrator's: an epic orchestrator does not change it".into(),
        ),
        (RuleFileArg::General, None) => Ok(crate::dispatch::RulesFile::General),
        (RuleFileArg::Epic, None) => Ok(crate::dispatch::RulesFile::Epic),
        (RuleFileArg::ThisEpic, None) => Ok(crate::dispatch::RulesFile::ThisEpic(epic)),
    }
}

/// The file a change names and the change as the board renders it, or the
/// refusal to send.
async fn rule_change(
    state: &McpState,
    id: &Option<Value>,
    epic: Option<crate::models::EpicId>,
    file: RuleFileArg,
    github_path: Option<String>,
    lines: &str,
    replaces: Option<&str>,
) -> Result<(crate::dispatch::RulesFile, String), JsonRpcResponse> {
    let file = rule_file(state, epic, file, github_path)
        .await
        .map_err(|why| JsonRpcResponse::err(id.clone(), INVALID_PARAMS, why))?;
    let change = crate::dispatch::render_change(&state.orchestrator_rules, &file, lines, replaces);
    Ok((file, change))
}

/// The label of a rule proposal's write option, as the store's
/// `WRITE_IT` reads it.
const WRITE_IT: &str = "Write it";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RuleProposeArgs {
    correction: String,
    reason: String,
    file: RuleFileArg,
    #[serde(default)]
    github_path: Option<String>,
    lines: String,
    #[serde(default)]
    replaces: Option<String>,
}

/// `orchestrator-rules.allium: ProposeRuleChange`: a waiting item whose
/// write option shows the change as the board renders it.
pub(super) async fn handle_rule_propose(
    state: &McpState,
    id: Option<Value>,
    identity: &CallerIdentity,
    args: Value,
) -> JsonRpcResponse {
    let a = match parse_args::<RuleProposeArgs>(&id, args) {
        Ok(a) => a,
        Err(resp) => return resp,
    };
    let o = if let CallerIdentity::BoardOrchestrator(_) = identity {
        None
    } else {
        Some(orchestrator_or_refuse!(
            state,
            id,
            identity,
            "orchestrator-rule_propose"
        ))
    };
    let replaces = a.replaces.as_deref();
    let (file, change) = match rule_change(
        state,
        &id,
        o.as_ref().map(|o| o.epic_id),
        a.file,
        a.github_path,
        &a.lines,
        replaces,
    )
    .await
    {
        Ok(found) => found,
        Err(resp) => return resp,
    };
    match crate::dispatch::changed_text(&state.orchestrator_rules, &file, &a.lines, replaces) {
        Ok(_) => {}
        Err(crate::dispatch::RuleWriteError::Io(e)) => return write_err(id, e),
        Err(why) => return JsonRpcResponse::err(id, INVALID_PARAMS, why.to_string()),
    }
    let relative = file.relative();
    let options = [
        crate::models::ItemOption {
            label: WRITE_IT.to_string(),
            leads_to: change,
            recommended: true,
        },
        crate::models::ItemOption {
            label: "Do not".to_string(),
            leads_to: "The rules stay as they are.".to_string(),
            recommended: false,
        },
    ];
    let about = format!("Change your rules for orchestrators in {relative}?");
    let tried = format!("You said: {}\n{}", a.correction.trim(), a.reason.trim());
    let raised = match &o {
        Some(o) => {
            let raised = state
                .db
                .raise_waiting_item(&o.name, None, &about, &tried, &options)
                .await;
            if raised.is_ok() {
                state.notify_epic_changed(o.epic_id);
            }
            raised
        }
        None => {
            state
                .db
                .raise_board_orchestrator_item(&about, &tried, &options)
                .await
        }
    };
    match raised {
        Ok(item) => {
            text(
                id,
                format!(
                    "Raised waiting item #{item}: the operator answers it on the board. Once they pick \
                     {WRITE_IT}, call orchestrator-rule_write with waiting_item_id={item} and the same \
                     file, github_path, lines and replaces. Do not ask it in AskUserQuestion."
                ),
            )
        }
        Err(e) => write_err(id, e),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RuleWriteArgs {
    #[serde(deserialize_with = "deserialize_flexible_i64")]
    waiting_item_id: i64,
    file: RuleFileArg,
    #[serde(default)]
    github_path: Option<String>,
    lines: String,
    #[serde(default)]
    replaces: Option<String>,
}

/// `orchestrator-rules.allium: RuleWriteLandsInTheNamedFile`,
/// `WriteNeedsTheOperatorsAnswer`.
pub(super) async fn handle_rule_write(
    state: &McpState,
    id: Option<Value>,
    identity: &CallerIdentity,
    args: Value,
) -> JsonRpcResponse {
    let a = match parse_args::<RuleWriteArgs>(&id, args) {
        Ok(a) => a,
        Err(resp) => return resp,
    };
    let o = if let CallerIdentity::BoardOrchestrator(_) = identity {
        None
    } else {
        Some(orchestrator_or_refuse!(
            state,
            id,
            identity,
            "orchestrator-rule_write"
        ))
    };
    let refuse = |why: String| JsonRpcResponse::err(id.clone(), INVALID_PARAMS, why);
    let replaces = a.replaces.as_deref();
    let (file, change) = match rule_change(
        state,
        &id,
        o.as_ref().map(|o| o.epic_id),
        a.file,
        a.github_path,
        &a.lines,
        replaces,
    )
    .await
    {
        Ok(found) => found,
        Err(resp) => return resp,
    };
    let item = match state.db.waiting_item(a.waiting_item_id).await {
        Ok(item) => item,
        Err(e) => return write_err(id, e),
    };
    let item = item.as_ref().filter(|i| match &o {
        Some(o) => i.epic_id == Some(o.epic_id),
        None => i.is_own_item(),
    });
    let Some(item) = item else {
        return refuse(match &o {
            Some(o) => format!(
                "waiting item {} is not an item of epic {}: name the item orchestrator-rule_propose raised",
                a.waiting_item_id, o.epic_id
            ),
            None => format!(
                "waiting item {} is not your own item: name the item orchestrator-rule_propose raised",
                a.waiting_item_id
            ),
        });
    };
    if let Err(why) = approved(item, &change) {
        return refuse(why);
    }
    let folder = state.orchestrator_rules.clone();
    let raised_at = item.raised_at;
    let (path, _lock) = match tokio::task::spawn_blocking(move || {
        crate::dispatch::write_rule(
            &folder,
            &file,
            &a.lines,
            a.replaces.as_deref(),
            a.waiting_item_id,
            raised_at,
        )
    })
    .await
    {
        Ok(Ok(written)) => written,
        Ok(Err(crate::dispatch::RuleWriteError::Io(e))) => return write_err(id, e),
        Ok(Err(why)) => return refuse(why.to_string()),
        Err(e) => return write_err(id, e.into()),
    };
    let resolved = match &o {
        Some(_) => state.db.resolve_waiting_item(a.waiting_item_id).await,
        None => {
            state
                .db
                .board_orchestrator_resolve_item(a.waiting_item_id)
                .await
        }
    };
    if let Err(e) = resolved {
        return write_err(
            id,
            e.context(format!(
                "wrote {} but could not resolve waiting item {}",
                path.display(),
                a.waiting_item_id
            )),
        );
    }
    if let Some(o) = &o {
        state.notify_epic_changed(o.epic_id);
    }
    text(
        id,
        format!(
            "Wrote {}. Waiting item #{} is resolved: one answer allows one write.",
            path.display(),
            a.waiting_item_id
        ),
    )
}

/// `WriteNeedsTheOperatorsAnswer`: the operator picked the write option of
/// the open `item`, and that option shows exactly `change`.
fn approved(item: &crate::models::WaitingItem, change: &str) -> Result<(), String> {
    if !item.is_open() {
        return Err(format!(
            "waiting item {} is resolved: one answer allows one write, so propose the change again",
            item.id
        ));
    }
    let Some(answer) = &item.answer else {
        return Err(format!(
            "waiting item {} has no answer from the operator yet; write only after their yes",
            item.id
        ));
    };
    if answer.by != crate::models::AnsweredBy::Operator {
        return Err(format!(
            "waiting item {} was answered by {}, not by the operator on the board: a rule \
             change needs the operator's own answer there",
            item.id,
            answer.by.as_str()
        ));
    }
    if answer.text.as_deref().is_some_and(|t| !t.trim().is_empty()) {
        return Err(format!(
            "the operator typed an answer on waiting item {}: read it, and propose the change \
             again with orchestrator-rule_propose when it asks for other wording",
            item.id
        ));
    }
    let picked = answer.option.and_then(|k| item.option(k));
    match picked {
        Some(option) if option.label == WRITE_IT && option.leads_to == change => Ok(()),
        Some(option) if option.label == WRITE_IT => Err(format!(
            "waiting item {} proposed a different change than this write: pass the same file, \
             github_path, lines and replaces as the proposal",
            item.id
        )),
        _ => Err(format!(
            "the operator did not pick {WRITE_IT} on waiting item {}; when their answer asks for \
             other wording, propose that as a new change with orchestrator-rule_propose",
            item.id
        )),
    }
}
