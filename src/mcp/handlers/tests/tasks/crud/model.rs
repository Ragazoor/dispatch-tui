use super::*;
use crate::models::{TaskId, TaskModel};

// ---------------------------------------------------------------------------
// model: task_create, task_update and task_search (core.allium: TaskModel,
// tasks.allium: SetModel)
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
async fn create_task_stores_the_model() {
    let state = test_state().await;
    let id = extract_created_task_id(&create(&state, json!({ "model": "opus" })).await);
    let task = state.db.get_task(id).await.unwrap().unwrap();
    assert_eq!(task.model, Some(TaskModel::Opus));
}

#[tokio::test]
async fn create_task_without_a_model_leaves_it_unset() {
    let state = test_state().await;
    let id = extract_created_task_id(&create(&state, json!({})).await);
    let task = state.db.get_task(id).await.unwrap().unwrap();
    assert_eq!(task.model, None);
    assert_eq!(task.launch_model(), TaskModel::Opus);
}

#[tokio::test]
async fn create_task_refuses_an_unknown_model() {
    let state = test_state().await;
    let resp = create(&state, json!({ "model": "gpt-4" })).await;
    assert!(is_error(&resp));
    assert!(state.db.list_all().await.is_empty());
}

// obligation: rule-success.SetModel
#[tokio::test]
async fn update_tasks_sets_and_clears_the_model() {
    let state = test_state().await;
    let id = extract_created_task_id(&create(&state, json!({})).await);

    let resp = update(&state, json!({ "task_ids": [id], "model": "haiku" })).await;
    assert!(!is_error(&resp), "{}", error_message(&resp));
    assert_eq!(
        state.db.get_task(id).await.unwrap().unwrap().model,
        Some(TaskModel::Haiku)
    );

    let resp = update(
        &state,
        json!({ "task_ids": [id], "model": "gpt-6.2-astra" }),
    )
    .await;
    assert!(!is_error(&resp), "{}", error_message(&resp));
    assert!(get_task_text(&state, id)
        .await
        .contains("\nModel: gpt-6.2-astra\n"));

    let resp = update(&state, json!({ "task_ids": [id], "model": null })).await;
    assert!(!is_error(&resp), "{}", error_message(&resp));
    assert_eq!(state.db.get_task(id).await.unwrap().unwrap().model, None);
}

#[tokio::test]
async fn get_task_shows_the_model_and_the_default() {
    let state = test_state().await;
    let unset = extract_created_task_id(&create(&state, json!({})).await);
    let fable = extract_created_task_id(&create(&state, json!({ "model": "fable" })).await);

    assert!(
        get_task_text(&state, unset)
            .await
            .contains("\nModel: opus (default)"),
        "{}",
        get_task_text(&state, unset).await
    );
    let text = get_task_text(&state, fable).await;
    assert!(text.contains("\nModel: fable\n"), "{text}");
}

// obligation: rule-success.NewTaskCopiesItsEpicModel
#[tokio::test]
async fn epic_model_is_copied_into_task_details_and_can_be_cleared() {
    let state = test_state().await;
    let epic = state.db_write().create_epic("E", "", None).await.unwrap();
    let set = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "epic_update",
            "arguments": {"epic_id": epic.id, "default_task_model": "gpt-6.2-astra"}
        })),
    )
    .await;
    assert!(!is_error(&set), "{set:?}");
    let id = extract_created_task_id(&create(&state, json!({"epic_id":epic.id})).await);
    let task = state.db.get_task(id).await.unwrap().unwrap();
    assert_eq!(task.model, Some(TaskModel::Gpt62Astra));
    assert_eq!(task.launch_model(), TaskModel::Gpt62Astra);
    assert!(get_task_text(&state, id)
        .await
        .contains("\nModel: gpt-6.2-astra\n"));
    let cleared = update(&state, json!({"task_ids":[id],"model":null})).await;
    assert!(!is_error(&cleared), "{cleared:?}");
    assert!(get_task_text(&state, id)
        .await
        .contains("\nModel: opus (default)"));
}
