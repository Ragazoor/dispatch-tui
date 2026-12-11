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

/// Every tool that writes, other than the board orchestrator's own, refuses
/// it before it reads its arguments.
#[tokio::test]
async fn every_tool_that_writes_refuses_the_board_orchestrator() {
    use super::super::dispatch::{is_read_only, BOARD_ORCHESTRATOR_WRITES, TOOL_NAMES};
    let state = test_state().await;
    let name = board_orchestrator(&state).await;

    let writes = TOOL_NAMES
        .iter()
        .filter(|t| !is_read_only(t) && !BOARD_ORCHESTRATOR_WRITES.contains(t));
    for tool in writes {
        let resp = tool_as(
            &state,
            tool,
            json!({}),
            CallerIdentity::BoardOrchestrator(name.clone()),
        )
        .await;
        assert!(is_error(&resp), "{tool} let the board orchestrator through");
        assert!(
            error_message(&resp).contains(&format!("the board orchestrator does not call {tool}")),
            "{tool}: {}",
            error_message(&resp)
        );
    }
}

/// `orchestrator-rules.allium: WhatTheBoardOrchestratorLoads`, through its
/// read.
#[tokio::test]
async fn the_board_orchestrator_reads_general_and_board_rules() {
    let mut state = test_state().await;
    let rules = tempfile::tempdir().unwrap();
    std::fs::write(rules.path().join("general.md"), "- everyone\n").unwrap();
    std::fs::write(rules.path().join("board.md"), "- board only\n").unwrap();
    std::fs::write(rules.path().join("epic.md"), "- epics only\n").unwrap();
    Arc::get_mut(&mut state)
        .expect("the fixture's state is not shared yet")
        .orchestrator_rules = rules.path().to_path_buf();
    let name = board_orchestrator(&state).await;

    let resp = tool_as(
        &state,
        "orchestrator-rules_read",
        json!({}),
        CallerIdentity::BoardOrchestrator(name),
    )
    .await;

    let text = extract_response_text(&resp);
    assert!(text.contains("general.md\n1: - everyone"), "{text}");
    assert!(text.contains("board.md\n1: - board only"), "{text}");
    assert!(!text.contains("epics only"), "{text}");
}
