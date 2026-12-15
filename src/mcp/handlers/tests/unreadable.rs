use super::*;
use crate::store::{EpicCrud, OrchestratorStore, TaskCrud};

// =======================================================================
// observability.allium: UnreadableRowsAreNamed — a list read answers the
// rows it could decode and then names the ones it left out.
// =======================================================================

async fn tool(state: &Arc<McpState>, name: &str, arguments: Value) -> JsonRpcResponse {
    call(
        state,
        "tools/call",
        Some(json!({ "name": name, "arguments": arguments })),
    )
    .await
}

fn texts(resp: &JsonRpcResponse) -> String {
    resp.result.as_ref().expect("a result")["content"]
        .as_array()
        .expect("content")
        .iter()
        .filter_map(|c| c["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

#[tokio::test]
async fn a_task_list_names_the_tasks_it_could_not_decode() {
    let db = Store::open_in_memory().unwrap();
    db.plant_undecodable_task(42);
    let (state, _db) = state_over(
        Arc::new(db),
        Arc::new(MockProcessRunner::new(vec![])),
        None,
        None,
        None,
    );
    let text = texts(&tool(&state, "task_search", json!({})).await);
    assert!(text.contains("task 42"), "{text}");
    assert!(text.contains("teleported"), "{text}");
}

#[tokio::test]
async fn a_list_with_nothing_unreadable_says_nothing_of_it() {
    let db = Store::open_in_memory().unwrap();
    let (state, _db) = state_over(
        Arc::new(db),
        Arc::new(MockProcessRunner::new(vec![])),
        None,
        None,
        None,
    );
    let text = texts(&tool(&state, "task_search", json!({})).await);
    assert!(!text.contains("cannot decode"), "{text}");
}

/// A read of other things does not name an unreadable task.
#[tokio::test]
async fn a_read_names_only_the_kinds_it_reads() {
    let db = Store::open_in_memory().unwrap();
    db.plant_undecodable_task(42);
    let (state, _db) = state_over(
        Arc::new(db),
        Arc::new(MockProcessRunner::new(vec![])),
        None,
        None,
        None,
    );
    let text = texts(&tool(&state, "keybinding_search", json!({})).await);
    assert!(!text.contains("task 42"), "{text}");
}

/// A work package's linked tasks are part of what its search reads.
#[tokio::test]
async fn a_work_package_search_names_an_unreadable_task() {
    let db = Store::open_in_memory().unwrap();
    db.plant_undecodable_task(42);
    let (state, _db) = state_over(
        Arc::new(db),
        Arc::new(MockProcessRunner::new(vec![])),
        None,
        None,
        None,
    );
    let text = texts(&tool(&state, "work-package_search", json!({})).await);
    assert!(text.contains("task 42"), "{text}");
}

fn error_text(resp: &JsonRpcResponse) -> String {
    match (&resp.error, &resp.result) {
        (Some(e), _) => e.message.clone(),
        (None, Some(r)) if r["isError"] == Value::Bool(true) => r["content"][0]["text"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
        _ => panic!("expected an error, got {resp:?}"),
    }
}

/// observability.allium: ReadByIdReportsAnUndecodableTask, for an epic.
#[tokio::test]
async fn an_epic_read_by_id_that_cannot_be_decoded_says_so() {
    let db = Store::open_in_memory().unwrap();
    db.plant_undecodable_epic(0x0194ed5b_f38a_71a7_93fe_7d246f20004d);
    let (state, _db) = state_over(
        Arc::new(db),
        Arc::new(MockProcessRunner::new(vec![])),
        None,
        None,
        None,
    );
    let err = error_text(
        &tool(
            &state,
            "epic_search",
            json!({"epic_id": "0194ed5b-f38a-71a7-93fe-7d246f20004d"}),
        )
        .await,
    );
    assert!(err.contains("cannot decode"), "{err}");
}

/// observability.allium: ReadByKeyReportsAnUnreadableOrchestrationRow, as an
/// orchestrator's MCP call meets it.
#[tokio::test]
async fn an_orchestrator_whose_row_cannot_be_decoded_is_told_so() {
    let db = Store::open_in_memory().unwrap();
    let epic = db.create_epic("E", "", None).await.unwrap();
    db.switch_orchestrator_on(epic.id, None, None)
        .await
        .unwrap();
    db.create_task(
        crate::models::CreateTaskRequest {
            epic_id: Some(epic.id),
            ..crate::models::CreateTaskRequest::fixture("t", "/repo")
        },
        &crate::models::ChangeActor::Operator,
    )
    .await
    .unwrap();
    db.ensure_orchestrator(epic.id).await.unwrap();
    let name = db.list_orchestrators().await[0].name.clone();
    db.corrupt_orchestrator_rows();
    let (state, _db) = state_over(
        Arc::new(db),
        Arc::new(MockProcessRunner::new(vec![])),
        None,
        None,
        None,
    );
    let resp = call_as(
        &state,
        "tools/call",
        Some(json!({ "name": "learning_search", "arguments": {"task_id": epic.id} })),
        CallerIdentity::Orchestrator(name.clone()),
    )
    .await;
    let err = error_text(&resp);
    assert!(err.contains("cannot decode"), "{err}");
}
