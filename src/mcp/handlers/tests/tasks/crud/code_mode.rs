use super::*;
use crate::models::TaskId;

// ---------------------------------------------------------------------------
// code_mode_off: task_create, task_update and task_search (core.allium:
// Task.code_mode_off, mcp-task-tools.allium: UpdateTaskViaMcp)
// ---------------------------------------------------------------------------

async fn update(state: &Arc<McpState>, args: serde_json::Value) -> JsonRpcResponse {
    call(
        state,
        "tools/call",
        Some(json!({ "name": "task_update", "arguments": args })),
    )
    .await
}

async fn get_task_text(state: &Arc<McpState>, id: TaskId) -> String {
    extract_response_text(
        &call(
            state,
            "tools/call",
            Some(json!({ "name": "task_search", "arguments": { "task_id": id } })),
        )
        .await,
    )
}

async fn create(state: &Arc<McpState>, extra: serde_json::Value) -> JsonRpcResponse {
    let mut args = json!({ "title": "T", "repo_path": "/repo", "epic_id": null });
    for (k, v) in extra.as_object().unwrap() {
        args[k] = v.clone();
    }
    call(
        state,
        "tools/call",
        Some(json!({ "name": "task_create", "arguments": args })),
    )
    .await
}

#[tokio::test]
async fn create_task_stores_code_mode_off() {
    let state = test_state().await;
    let id = extract_created_task_id(&create(&state, json!({ "code_mode_off": true })).await);
    assert!(state.db.get_task(id).await.unwrap().unwrap().code_mode_off);
}

#[tokio::test]
async fn create_task_without_code_mode_off_keeps_code_mode_on() {
    let state = test_state().await;
    let id = extract_created_task_id(&create(&state, json!({})).await);
    assert!(!state.db.get_task(id).await.unwrap().unwrap().code_mode_off);
}

#[tokio::test]
async fn update_tasks_sets_and_clears_code_mode_off() {
    let state = test_state().await;
    let id = extract_created_task_id(&create(&state, json!({})).await);

    let resp = update(&state, json!({ "task_ids": [id], "code_mode_off": true })).await;
    assert!(!is_error(&resp), "{}", error_message(&resp));
    assert!(state.db.get_task(id).await.unwrap().unwrap().code_mode_off);

    let resp = update(&state, json!({ "task_ids": [id], "title": "U" })).await;
    assert!(!is_error(&resp), "{}", error_message(&resp));
    assert!(
        state.db.get_task(id).await.unwrap().unwrap().code_mode_off,
        "an update that leaves code_mode_off out keeps it"
    );

    let resp = update(&state, json!({ "task_ids": [id], "code_mode_off": false })).await;
    assert!(!is_error(&resp), "{}", error_message(&resp));
    assert!(!state.db.get_task(id).await.unwrap().unwrap().code_mode_off);
}

#[tokio::test]
async fn get_task_shows_code_mode_only_when_it_is_off() {
    let state = test_state().await;
    let on = extract_created_task_id(&create(&state, json!({})).await);
    let off = extract_created_task_id(&create(&state, json!({ "code_mode_off": true })).await);

    let text = get_task_text(&state, on).await;
    assert!(!text.contains("Code mode"), "{text}");
    let text = get_task_text(&state, off).await;
    assert!(text.contains("\nCode mode: off\n"), "{text}");
}

#[tokio::test]
async fn both_tool_schemas_advertise_code_mode_off() {
    let state = test_state().await;
    let resp = call(&state, "tools/list", None).await;
    let tools = resp.result.unwrap()["tools"].as_array().unwrap().clone();
    for name in ["task_create", "task_update"] {
        let tool = tools.iter().find(|t| t["name"] == name).unwrap();
        assert_eq!(
            tool["inputSchema"]["properties"]["code_mode_off"]["type"], "boolean",
            "{name}"
        );
    }
}
