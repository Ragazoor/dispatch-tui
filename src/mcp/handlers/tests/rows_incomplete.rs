//! `mcp-task-tools.allium: ToolsWaitForCompleteRows`, "Every other tool
//! holds to the same": reads past the entry check on rows a reconnect is
//! emptying (`sync.allium`: "A read by id says which it was").
//!
//! A drop between the entry check and a handler's reads cannot be staged
//! through `tools/call`, so these call past the gate with the rows already
//! dropped (docs/testing.md, "A noticed drop leaves the rows in place").

use super::*;

use crate::models::TaskId;
use crate::service::ServiceError;

fn state_and_store() -> (Arc<McpState>, Arc<Store>) {
    let store = Arc::new(Store::open_in_memory().unwrap());
    let db: Arc<dyn store::TaskStore> = store.clone();
    let (state, _) = state_over(
        db,
        Arc::new(MockProcessRunner::new(vec![])),
        None,
        None,
        None,
    );
    (state, store)
}

/// The answer's text, error or not.
fn text_of(resp: &JsonRpcResponse) -> String {
    if is_error(resp) {
        error_message(resp)
    } else {
        extract_response_text(resp)
    }
}

#[tokio::test]
async fn a_task_read_on_dropped_rows_is_rows_incomplete_not_absent() {
    let (state, store) = state_and_store();
    let task = create_task_fixture(&state).await;
    store.lose_the_connection();

    let err = state.task_svc.get_task(task).await.unwrap_err();

    assert!(matches!(err, ServiceError::RowsIncomplete), "{err:?}");
    assert!(!err.is_absent());
}

#[tokio::test]
async fn a_task_read_on_complete_rows_that_finds_none_is_not_found() {
    let (state, _store) = state_and_store();

    let err = state.task_svc.get_task(TaskId(4242)).await.unwrap_err();

    assert!(matches!(err, ServiceError::NotFound(_)), "{err:?}");
}

#[tokio::test]
async fn a_task_the_dropped_rows_still_show_is_read() {
    let (state, store) = state_and_store();
    let task = create_task_fixture(&state).await;
    store.notice_the_drop();

    assert_eq!(state.task_svc.get_task(task).await.unwrap().id, task);
}

#[tokio::test]
async fn an_epic_read_on_dropped_rows_is_rows_incomplete_not_absent() {
    let (state, store) = state_and_store();
    let epic = state
        .db_write()
        .create_epic("E", "", None)
        .await
        .unwrap()
        .id;
    store.lose_the_connection();

    let err = state.epic_svc.get_epic(epic).await.unwrap_err();

    assert!(matches!(err, ServiceError::RowsIncomplete), "{err:?}");
}

/// task_update's ready check reads the task before any write.
#[tokio::test]
async fn task_update_past_the_gate_on_dropped_rows_says_not_connected() {
    let (state, store) = state_and_store();
    let task = create_task_fixture(&state).await;
    store.lose_the_connection();

    let resp = super::super::tasks::handle_update_tasks(
        &state,
        Some(json!(1)),
        &CallerIdentity::Session,
        json!({ "task_ids": [task.0], "ready": true }),
    )
    .await;

    assert!(is_error(&resp), "{resp:?}");
    let text = error_message(&resp);
    assert!(text.contains("not connected"), "{text}");
    assert!(!text.contains("not found"), "{text}");
}

/// A batch's line for a task the dropped rows cannot show says that task was
/// not changed, not that the whole call changed nothing: another id may have
/// landed.
#[tokio::test]
async fn a_batch_update_on_dropped_rows_names_each_task_not_changed() {
    let (state, store) = state_and_store();
    let first = create_task_fixture(&state).await;
    let second = create_task_fixture(&state).await;
    store.lose_the_connection();

    let resp = super::super::tasks::handle_update_tasks(
        &state,
        Some(json!(1)),
        &CallerIdentity::Session,
        json!({ "task_ids": [first.0, second.0], "ready": true }),
    )
    .await;

    let text = extract_response_text(&resp);
    for task in [first, second] {
        assert!(
            text.contains(&format!(
                "Task {task} was not changed: the shared store is not connected"
            )),
            "{text}"
        );
    }
    assert!(!text.contains("nothing was read or changed"), "{text}");
}

#[tokio::test]
async fn a_task_callers_actor_on_dropped_agent_rows_is_rows_incomplete() {
    let (state, store) = state_and_store();
    let task = create_task_fixture(&state).await;
    store.give_agent(task);
    store.lose_the_connection();

    let actor =
        super::super::orchestration::change_actor(&state, &CallerIdentity::Task(task)).await;

    assert!(
        matches!(actor, Err(ServiceError::RowsIncomplete)),
        "{actor:?}"
    );
}

#[tokio::test]
async fn an_agents_ready_mark_on_dropped_agent_rows_is_rows_incomplete() {
    let (state, store) = state_and_store();
    let task = create_task_fixture(&state).await;
    store.give_agent(task);
    store.lose_the_connection();

    let marker =
        super::super::orchestration::ready_marker(&state, &CallerIdentity::Task(task)).await;

    assert!(
        matches!(marker, Err(ServiceError::RowsIncomplete)),
        "{marker:?}"
    );
}

#[tokio::test]
async fn an_orchestrators_ready_mark_on_dropped_rows_is_rows_incomplete() {
    let (state, store) = state_and_store();
    store.lose_the_connection();

    let marker = super::super::orchestration::ready_marker(
        &state,
        &CallerIdentity::Orchestrator("alda".into()),
    )
    .await;

    assert!(
        matches!(marker, Err(ServiceError::RowsIncomplete)),
        "{marker:?}"
    );
}

/// A read-only tool whose rows drop between the entry check and its answer:
/// an empty list would be wrong without saying so.
#[tokio::test]
async fn a_read_only_answer_from_rows_dropped_since_the_entry_check_is_refused() {
    let (state, store) = state_and_store();
    create_task_fixture(&state).await;
    let entry = state.db.seeding().await;
    assert!(entry.is_some());
    store.lose_the_connection();

    let resp = super::super::dispatch::answer_tool(
        &state,
        Some(json!(1)),
        &CallerIdentity::Session,
        "task_search",
        &mut json!({}),
        entry,
    )
    .await;

    let text = text_of(&resp);
    assert!(is_error(&resp), "{text}");
    assert!(text.contains("not connected"), "{text}");
}

#[tokio::test]
async fn a_read_only_answer_from_rows_complete_throughout_stands() {
    let (state, _store) = state_and_store();
    let task = create_task_fixture(&state).await;
    let entry = state.db.seeding().await;

    let resp = super::super::dispatch::answer_tool(
        &state,
        Some(json!(1)),
        &CallerIdentity::Session,
        "task_search",
        &mut json!({}),
        entry,
    )
    .await;

    assert!(!is_error(&resp), "{resp:?}");
    assert!(extract_response_text(&resp).contains(&task.0.to_string()));
}
