use serde_json::{json, Value};

use crate::mcp::identity::CallerIdentity;
use crate::mcp::McpState;

use super::{
    parse_args, JsonRpcResponse, SetDefaultWrapUpModeArgs, SetVerifyCommandArgs, INTERNAL_ERROR,
    INVALID_PARAMS,
};

pub(crate) async fn handle_default_wrap_up_mode_set(
    state: &McpState,
    id: Option<Value>,
    _identity: &CallerIdentity,
    args: Value,
) -> JsonRpcResponse {
    let parsed = match parse_args::<SetDefaultWrapUpModeArgs>(&id, args) {
        Ok(a) => a,
        Err(resp) => return resp,
    };
    tracing::info!(repo_path = %parsed.repo_path, "MCP default-wrap-up-mode_set");
    match state
        .db
        .set_default_wrap_up_mode(&parsed.repo_path, parsed.mode)
        .await
    {
        Ok(()) => {
            let msg = match parsed.mode {
                Some(mode) => format!(
                    "Default wrap-up mode set for `{}`: {mode}. It applies to new tasks only; existing tasks keep their mode.",
                    parsed.repo_path
                ),
                None => format!(
                    "Default wrap-up mode cleared for `{}`. Existing tasks keep their mode.",
                    parsed.repo_path
                ),
            };
            JsonRpcResponse::ok(id, json!({"content": [{"type": "text", "text": msg}]}))
        }
        Err(e) => JsonRpcResponse::err(
            id,
            INTERNAL_ERROR,
            format!("failed to set the default wrap-up mode: {e}"),
        ),
    }
}

pub(crate) async fn handle_verify_command_set(
    state: &McpState,
    id: Option<Value>,
    _identity: &CallerIdentity,
    args: Value,
) -> JsonRpcResponse {
    let parsed = match parse_args::<SetVerifyCommandArgs>(&id, args) {
        Ok(a) => a,
        Err(resp) => return resp,
    };
    tracing::info!(repo_path = %parsed.repo_path, "MCP verify-command_set");
    // Newline guard returns -32602 (invalid params) for a user-input error; the DB layer
    // would surface the same constraint as -32603 (internal error), so we validate here.
    // A blank/whitespace command is not rejected: it means clear. It is mapped to
    // None once here, so the store write and the reply agree.
    if parsed
        .command
        .as_deref()
        .is_some_and(|c| c.contains('\n') || c.contains('\r'))
    {
        return JsonRpcResponse::err(id, INVALID_PARAMS, "command must be a single line");
    }
    let command = parsed.command.as_deref().filter(|c| !c.trim().is_empty());
    match state
        .db
        .set_verify_command(&parsed.repo_path, command)
        .await
    {
        Ok(()) => {
            let msg = match command {
                Some(cmd) => format!("Verify command set for `{}`: `{cmd}`", parsed.repo_path),
                None => format!("Verify command cleared for `{}`", parsed.repo_path),
            };
            JsonRpcResponse::ok(id, json!({"content": [{"type": "text", "text": msg}]}))
        }
        Err(e) => JsonRpcResponse::err(
            id,
            INTERNAL_ERROR,
            format!("failed to set verify command: {e}"),
        ),
    }
}
