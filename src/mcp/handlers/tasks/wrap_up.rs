use serde_json::{json, Value};

use crate::mcp::identity::CallerIdentity;
use crate::mcp::McpState;
use crate::models::{
    SessionRequest, SessionRequestId, SessionRequestKind, SessionRequestState, Task, TaskId,
};
use crate::store::SessionRequestAnswer;

use crate::service::ROWS_NOT_COMPLETE;

use super::complete_rows::{current_task_ref, wait_for_row, CallSeeding, Waited};
use super::{
    fetch_caller_task, parse_args, service_err_to_response, ExitSessionArgs, JsonRpcResponse,
    WrapUpAction, WrapUpArgs, INTERNAL_ERROR, INVALID_PARAMS,
};

const ERR_NO_TOKEN: &str = "no exit token — call session_wrap-up first";

fn exit_instruction(action: WrapUpAction) -> String {
    let extra_arg = match action {
        WrapUpAction::Pr => ", and pr_url (the URL returned by `gh pr create`)",
        WrapUpAction::Rebase | WrapUpAction::Done => "",
    };
    format!(
        "call `session_exit` with action=\"{}\" and this token{extra_arg}",
        action.as_str()
    )
}

/// Checks the task is wrappable, returning the JSON-RPC error response to
/// return immediately if not. The module checks it again when the request is
/// written; this is the early refusal, with the same wording, before the
/// commit check (`ReviewTasksAreNotWrappedUp`).
async fn validate_wrap_up_request(
    state: &McpState,
    id: &Option<Value>,
    task_id: TaskId,
) -> Result<Task, JsonRpcResponse> {
    state
        .task_svc
        .validate_wrap_up(task_id)
        .await
        .map_err(|e| service_err_to_response(id.clone(), e))
}

/// The success response of a wrap-up whose request row is done: hand over the
/// row's id as the exit token recording `action`, and name the exit_session
/// call. Only the surrounding prose differs per action. No action's answer
/// names the verify command: the agent ran it before this call and does not
/// run it again (`AgentsRunTheVerifyCommand`).
fn wrap_up_complete(
    id: Option<Value>,
    task_ref: &str,
    action: WrapUpAction,
    token: SessionRequestId,
) -> JsonRpcResponse {
    let exit_line = exit_instruction(action);
    let tail = match action {
        WrapUpAction::Rebase => {
            " You MUST call `session_exit` next as your final action — without it, the tmux window stays alive \
             and the task remains in its current status."
                .to_string()
        }
        WrapUpAction::Done | WrapUpAction::Pr => {
            let learning_rate_nudge = match action {
                WrapUpAction::Pr => {
                    "\n\n\
                    Before you finish: if any knowledge base entry was surfaced to you this task \
                    and you haven't rated it yet, call `learning_rate` now (helped, wrong, or not_applicable if it did not fit). \
                    You can only rate learnings that were surfaced to you during this session."
                }
                WrapUpAction::Done | WrapUpAction::Rebase => "",
            };
            format!("{learning_rate_nudge} You MUST call `session_exit` next as your final action.")
        }
    };
    let no_git_note = match action {
        WrapUpAction::Done => " No git operations performed.",
        WrapUpAction::Pr | WrapUpAction::Rebase => "",
    };
    JsonRpcResponse::ok(
        id,
        json!({"content": [{"type": "text", "text": format!(
            "wrap_up complete ({task_ref}, action: {action_str}).{no_git_note} \
        The session is NOT yet closed. \
        Exit token: {token} — {exit_line}.{tail}",
            action_str = action.as_str(),
            token = token.0,
        )}]}),
    )
}

/// Shapes the outcome of a rebase request row (`WrapUpRebase` in
/// `docs/specs/pr-workflow.allium`) into a JSON-RPC response. The git work, the
/// `Conflict` sub_status and the report are this board's host and the module's;
/// what is left here is which error code each outcome earns and the prose.
async fn answer_rebase(
    state: &McpState,
    id: Option<Value>,
    task: &Task,
    request: SessionRequestId,
    changes: &mut tokio::sync::watch::Receiver<u64>,
) -> JsonRpcResponse {
    let task_id = task.id;
    let waited = wait_for_row(
        state,
        state.wrap_up_wait_cap,
        changes,
        || state.db.session_request(request),
        SessionRequest::is_open,
    )
    .await;
    // The module sets the Conflict flag with a failed report, and the host's
    // refresh follows the row; nudge the board to re-read the task now.
    state.notify_task_changed(task_id);
    let row = match waited {
        Ok(Waited::Seen(row)) => row,
        Ok(Waited::RowsIncomplete) => {
            return JsonRpcResponse::err(
                id,
                INTERNAL_ERROR,
                format!(
                    "wrap_up request #{} for {}: {ROWS_NOT_COMPLETE}, so whether the rebase \
                     finished is unknown, and no exit token was issued. Call session_wrap-up \
                     again once the store is back.",
                    request.0,
                    current_task_ref(state, task_id, task.reference()).await
                ),
            )
        }
        Err(e) => {
            return JsonRpcResponse::err(
                id,
                INTERNAL_ERROR,
                format!("wrap_up request #{}: {e:#}", request.0),
            )
        }
    };
    match row {
        Some(row) if row.state == SessionRequestState::Done => {
            let task_ref = current_task_ref(state, task_id, task.reference()).await;
            wrap_up_complete(id, &task_ref, WrapUpAction::Rebase, request)
        }
        Some(row) if row.state == SessionRequestState::Failed => {
            let reason = row
                .reason
                .unwrap_or_else(|| "no reason recorded".to_string());
            JsonRpcResponse::err(id, INTERNAL_ERROR, format!("wrap_up failed: {reason}"))
        }
        // Still open when the wait ended (the store unreachable, or the host
        // gone without the backstop yet firing): not a token, and the next
        // request is refused while this one is still open.
        open => {
            let state_word = open
                .as_ref()
                .map(|r| r.state.as_str())
                .unwrap_or(SessionRequestState::Requested.as_str());
            JsonRpcResponse::err(
                id,
                INTERNAL_ERROR,
                format!(
                    "wrap_up request #{} for {} is still {state_word} and no exit token was \
                     issued. Wait a moment and call wrap_up again — a second request is refused \
                     while this one is still open.",
                    request.0,
                    current_task_ref(state, task_id, task.reference()).await
                ),
            )
        }
    }
}

/// AgentReadsWaitingMessagesBeforeClosing. Hold the session lock through
/// the request, never through the rebase. Exit checks again after it lands.
async fn check_messages(
    state: &McpState,
    id: &Option<Value>,
    identity: &CallerIdentity,
    task: &Task,
    exit: Option<WrapUpAction>,
) -> Result<Option<tokio::sync::OwnedMutexGuard<()>>, JsonRpcResponse> {
    let Some(key) = task
        .dispatch_session_id
        .filter(|_| *identity == CallerIdentity::Task(task.id) && task.is_live_agent())
    else {
        return Ok(None);
    };
    let guard = state.lock_session(key).await;
    let home = state.home.clone();
    let result =
        tokio::task::spawn_blocking(move || super::super::message::waiting_senders(&home, key))
            .await
            .map_err(anyhow::Error::from)
            .and_then(|r| r);
    let retry = match exit {
        None => "retry session_wrap-up",
        Some(_) => "retry session_exit with the same token and arguments",
    };
    let landed = if exit == Some(WrapUpAction::Rebase) {
        " Only session_exit was refused. The completed rebase has already landed. Do not rebase again."
    } else {
        ""
    };
    let senders = result.map_err(|e| {
        JsonRpcResponse::err(
            id.clone(),
            INTERNAL_ERROR,
            format!(
                "Cannot read your Codex message queue: {e:#}. No request was made.{landed} \
                 You can {retry} or ask the operator to close from the board."
            ),
        )
    })?;
    if senders.is_empty() {
        return Ok(Some(guard));
    }
    let count = senders.len();
    let noun = if count == 1 { "message" } else { "messages" };
    Err(JsonRpcResponse::err(
        id.clone(),
        INVALID_PARAMS,
        format!(
            "{count} {noun} waiting from {}.{landed} End your turn now so the messages arrive. \
             Read and act on them, then {retry}.",
            senders.join(", ")
        ),
    ))
}

pub(crate) async fn handle_wrap_up(
    state: &McpState,
    id: Option<Value>,
    identity: &CallerIdentity,
    args: Value,
) -> JsonRpcResponse {
    let seeding = CallSeeding::now(state).await;
    let parsed = match parse_args::<WrapUpArgs>(&id, args) {
        Ok(a) => a,
        Err(resp) => return resp,
    };
    tracing::info!(task_id = parsed.task_id.0, action = ?parsed.action, "MCP session_wrap-up");

    let task = match validate_wrap_up_request(state, &id, parsed.task_id).await {
        Ok(t) => t,
        Err(resp) => return seeding.refusal(state, id, resp).await,
    };

    // For rebase the worktree path names a branch (the rebase needs one):
    // refused as a bad request rather than reported as a failed rebase, and
    // before the commit check (`store-split.allium` W2).
    if parsed.action == WrapUpAction::Rebase {
        let worktree = task.worktree.clone().unwrap_or_default();
        if crate::dispatch::branch_from_worktree(&worktree).is_none() {
            return JsonRpcResponse::err(
                id,
                INVALID_PARAMS,
                format!("Cannot derive branch from worktree: {worktree}"),
            );
        }
    }

    // The host-local check, before anything is written: a refusal here writes
    // no request row and issues no token. `WrapUpRefusesUnfinishedWork`.
    if let Err(e) = state.task_svc.check_wrap_up_ready(task.clone()).await {
        return service_err_to_response(id, e);
    }
    let guard = match check_messages(state, &id, identity, &task, None).await {
        Ok(guard) => guard,
        Err(resp) => return resp,
    };

    // Subscribed BEFORE the request is written, so no change to the row can
    // land between writing it and starting to wait on it.
    let mut changes = state.db.session_request_changes();
    let request = match state
        .task_svc
        .request_wrap_up(task.id, parsed.action.mode())
        .await
    {
        Ok(SessionRequestAnswer::Requested(request)) => request,
        Ok(SessionRequestAnswer::Refused(why)) => {
            return JsonRpcResponse::err(id, INVALID_PARAMS, why)
        }
        Err(e) => return service_err_to_response(id, e),
    };

    drop(guard);
    match parsed.action {
        // No host work: the module wrote the row already done.
        WrapUpAction::Done | WrapUpAction::Pr => {
            wrap_up_complete(id, &task.reference(), parsed.action, request)
        }
        WrapUpAction::Rebase => answer_rebase(state, id, &task, request, &mut changes).await,
    }
}

/// The accepted close's response.
fn session_closed(state: &McpState, id: Option<Value>, task: &Task) -> JsonRpcResponse {
    state.notify_task_changed(task.id);
    if let Some(epic_id) = task.epic_id {
        state.notify_epic_changed(epic_id);
    }
    JsonRpcResponse::ok(
        id,
        json!({"content": [{"type": "text", "text": "Session closed."}]}),
    )
}

/// A call that got no answer from the store may or may not have landed. The
/// rows settle it: an exit_session row that consumed this token means the close
/// took effect.
async fn settled_request(state: &McpState, task_id: TaskId, token: SessionRequestId) -> bool {
    state.db.session_requests().await.into_iter().any(|r| {
        r.kind == SessionRequestKind::ExitSession
            && r.task_id == task_id
            && r.wrap_up_request == Some(token)
    })
}

pub(crate) async fn handle_exit_session(
    state: &McpState,
    id: Option<Value>,
    identity: &CallerIdentity,
    args: Value,
) -> JsonRpcResponse {
    let seeding = CallSeeding::now(state).await;
    let parsed = match parse_args::<ExitSessionArgs>(&id, args) {
        Ok(a) => a,
        Err(resp) => return resp,
    };
    let task_id = parsed.task_id;

    let task = match fetch_caller_task(&*state.db, &id, task_id).await {
        Ok(t) => t,
        Err(resp) => return seeding.refusal(state, id, resp).await,
    };

    // Checked here, before any call: there is nothing to ask the module
    // without them.
    let Some(token_text) = parsed.token else {
        return JsonRpcResponse::err(id, INVALID_PARAMS, ERR_NO_TOKEN);
    };
    let Ok(token) = token_text.trim().parse() else {
        return JsonRpcResponse::err(
            id,
            INVALID_PARAMS,
            format!("invalid exit token: {token_text} is not the number session_wrap-up returned"),
        );
    };
    let token = SessionRequestId(token);
    let Some(action) = parsed.action else {
        return JsonRpcResponse::err(
            id,
            INVALID_PARAMS,
            "action is required — pass the same action used in session_wrap-up",
        );
    };

    let actor = match super::super::orchestration::change_actor(state, identity).await {
        Ok(actor) => actor,
        Err(e) => return service_err_to_response(id, e),
    };
    let _guard = match check_messages(state, &id, identity, &task, Some(action)).await {
        Ok(guard) => guard,
        Err(resp) => return resp,
    };
    match state
        .task_svc
        .request_exit_session(task_id, token, action.mode(), parsed.pr_url, &actor)
        .await
    {
        // The module applied the close, consumed the token and wrote the
        // teardown row. The answer does NOT wait for the teardown: it kills this
        // agent's own window, so a reply that waited would never be read.
        Ok(SessionRequestAnswer::Requested(_)) => session_closed(state, id, &task),
        Ok(SessionRequestAnswer::Refused(why)) => JsonRpcResponse::err(id, INVALID_PARAMS, why),
        Err(e) => unanswered_exit(state, id, &task, token, e).await,
    }
}

/// A close that got no answer, settled from the rows (`ExitSessionViaMcp`):
/// a row that consumed `token` means it landed; a call this board refused to
/// send, or complete rows without such a row, mean it did not; incomplete
/// rows cannot tell.
async fn unanswered_exit(
    state: &McpState,
    id: Option<Value>,
    task: &Task,
    token: SessionRequestId,
    e: crate::service::ServiceError,
) -> JsonRpcResponse {
    tracing::warn!(task_id = task.id.0, "exit_session got no answer: {e}");
    if e.is_not_connected() {
        return close_did_not_take_effect(id, task);
    }
    let (settled, complete) =
        crate::store::read_whole(&*state.db, settled_request(state, task.id, token)).await;
    if settled {
        return session_closed(state, id, task);
    }
    if complete {
        return close_did_not_take_effect(id, task);
    }
    JsonRpcResponse::err(
        id,
        INTERNAL_ERROR,
        format!(
            "exit_session got no answer from the shared store, and {ROWS_NOT_COMPLETE}, so this \
             board cannot tell whether the close took effect for {}. If it did, your tmux session \
             closes shortly; if not, call session_exit again with the same token once the store \
             is back.",
            task.reference()
        ),
    )
}

fn close_did_not_take_effect(id: Option<Value>, task: &Task) -> JsonRpcResponse {
    JsonRpcResponse::err(
        id,
        INTERNAL_ERROR,
        format!(
            "exit_session got no answer from the shared store and the close did not \
             take effect: {} is unchanged, your tmux session is still alive and the \
             token is still valid — call session_exit again.",
            task.reference()
        ),
    )
}
