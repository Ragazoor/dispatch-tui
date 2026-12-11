//! The board orchestrator's caller identity (`mcp-task-tools.allium:
//! BoardOrchestratorToolsOnly`; `board-orchestrator.allium:
//! BoardOrchestratorIdentity`).

use super::*;

async fn tool_as(
    state: &Arc<McpState>,
    name: &str,
    arguments: Value,
    identity: CallerIdentity,
) -> JsonRpcResponse {
    call_as(
        state,
        "tools/call",
        Some(json!({ "name": name, "arguments": arguments })),
        identity,
    )
    .await
}

/// This machine's board orchestrator's name, its row created.
async fn board_orchestrator(state: &Arc<McpState>) -> String {
    state.db.ensure_board_orchestrator().await.unwrap();
    state
        .db
        .board_orchestrator_here()
        .await
        .unwrap()
        .expect("the row")
        .name
}

#[tokio::test]
async fn the_board_orchestrator_reads() {
    let state = test_state().await;
    let name = board_orchestrator(&state).await;

    let resp = tool_as(
        &state,
        "task_search",
        json!({}),
        CallerIdentity::BoardOrchestrator(name),
    )
    .await;

    assert!(!is_error(&resp), "{}", error_message(&resp));
}

#[tokio::test]
async fn every_write_that_is_not_its_own_refuses_the_board_orchestrator() {
    let state = test_state().await;
    let name = board_orchestrator(&state).await;

    for (tool, arguments) in [
        ("task_create", json!({ "title": "t", "epic_id": null })),
        ("task_update", json!({ "task_ids": [1], "status": "done" })),
        ("epic_create", json!({ "title": "e" })),
        (
            "waiting-item_answer",
            json!({ "item_id": 1, "text": "yes" }),
        ),
    ] {
        let resp = tool_as(
            &state,
            tool,
            arguments,
            CallerIdentity::BoardOrchestrator(name.clone()),
        )
        .await;
        assert!(is_error(&resp), "{tool} let the board orchestrator through");
        let message = error_message(&resp);
        assert!(
            message.contains(&format!("the board orchestrator does not call {tool}")),
            "{tool}: {message}"
        );
    }
}

#[tokio::test]
async fn a_name_that_is_not_this_machines_board_orchestrator_is_refused() {
    let state = test_state().await;
    board_orchestrator(&state).await;

    let resp = tool_as(
        &state,
        "task_search",
        json!({}),
        CallerIdentity::BoardOrchestrator("nobody".into()),
    )
    .await;

    assert!(is_error(&resp));
    assert!(
        error_message(&resp).contains("no board orchestrator of this machine is named nobody"),
        "{}",
        error_message(&resp)
    );
}

#[test]
fn only_reads_and_its_own_writes_are_the_board_orchestrators() {
    use super::super::dispatch::{board_orchestrator_may_call, BOARD_ORCHESTRATOR_WRITES};
    for tool in super::super::dispatch::TOOL_NAMES {
        let reads = super::super::dispatch::is_read_only(tool);
        assert_eq!(
            board_orchestrator_may_call(tool),
            reads || BOARD_ORCHESTRATOR_WRITES.contains(tool),
            "{tool}"
        );
    }
    assert!(!board_orchestrator_may_call("task_update"));
    assert!(!board_orchestrator_may_call("no_such_tool"));
}
