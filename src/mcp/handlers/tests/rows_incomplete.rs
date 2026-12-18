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
        json!({ "task_ids": [task], "ready": true }),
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
        json!({ "task_ids": [first, second], "ready": true }),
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

    let marker = super::super::orchestration::ready_marker(
        &state,
        &CallerIdentity::Task(task),
        None,
        None,
        None,
    )
    .await;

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
        None,
        None,
        None,
    )
    .await;

    assert!(
        matches!(marker, Err(ServiceError::RowsIncomplete)),
        "{marker:?}"
    );
}

/// An orchestrator memory tool past the gate on dropped rows: the caller's
/// own row is not "no orchestrator is named".
#[tokio::test]
async fn an_orchestrators_tool_on_dropped_rows_says_not_connected() {
    let (state, store) = state_and_store();
    store.lose_the_connection();

    let resp = super::super::orchestrator_memory::handle_summary_record(
        &state,
        Some(json!(1)),
        &CallerIdentity::Orchestrator("alda".into()),
        json!({ "text": "done" }),
    )
    .await;

    let text = text_of(&resp);
    assert!(text.contains("not connected"), "{text}");
    assert!(!text.contains("no orchestrator"), "{text}");
}

async fn switched_on_epic(state: &McpState) -> crate::models::EpicId {
    let epic = state
        .db_write()
        .create_epic("E", "", None)
        .await
        .unwrap()
        .id;
    state
        .db_write()
        .switch_orchestrator_on(epic, None, None)
        .await
        .unwrap();
    epic
}

/// orchestrator_restart on rows a reconnect cleared: the epic's switch is
/// not "no orchestrator covers".
#[tokio::test]
async fn an_orchestrator_restart_on_dropped_rows_says_not_connected() {
    let (state, store) = state_and_store();
    let epic = switched_on_epic(&state).await;
    store.lose_the_connection();

    let resp = super::super::orchestrator_memory::handle_orchestrator_restart(
        &state,
        Some(json!(1)),
        &CallerIdentity::Session,
        json!({ "epic_id": epic }),
    )
    .await;

    let text = text_of(&resp);
    assert!(text.contains("not connected"), "{text}");
    assert!(!text.contains("no orchestrator"), "{text}");
}

/// orchestrator_restart on rows whose drop was noticed: the epic is still
/// shown, but its orchestrator rows may not all be in.
#[tokio::test]
async fn an_orchestrator_restart_on_noticed_drop_rows_says_not_connected() {
    let (state, store) = state_and_store();
    let epic = switched_on_epic(&state).await;
    store.notice_the_drop();

    let resp = super::super::orchestrator_memory::handle_orchestrator_restart(
        &state,
        Some(json!(1)),
        &CallerIdentity::Session,
        json!({ "epic_id": epic }),
    )
    .await;

    let text = text_of(&resp);
    assert!(text.contains("not connected"), "{text}");
    assert!(!text.contains("no orchestrator on this machine"), "{text}");
}

/// agent-health.allium: OrchestratorHooks. A Stop whose orchestrator the
/// board does not find on incomplete rows still goes to the store.
#[tokio::test]
async fn an_orchestrators_stop_on_dropped_rows_is_still_recorded() {
    use crate::hooks::wire::{HookRequest, HookResponse, ObserveOutcome, OrchestratorEvent};
    let (state, store) = state_and_store();
    let epic = switched_on_epic(&state).await;
    state.db.ensure_orchestrator(epic).await.unwrap();
    let row = state.db.list_orchestrators().await.remove(0);
    state
        .db
        .start_orchestrator_session(row.id, false)
        .await
        .unwrap();
    store.lose_the_connection();

    let request = HookRequest::ObserveOrchestrator(OrchestratorEvent::Stop {
        name: row.name.clone(),
    });
    let axum::Json(answer) = crate::mcp::handlers::hooks::handle_hook(
        axum::extract::State(state.clone()),
        axum::Json(request),
    )
    .await;

    assert_eq!(answer, HookResponse::Observed(ObserveOutcome::Applied));
    store.finish_the_reseed(&[]);
    let after = state
        .db
        .list_orchestrators()
        .await
        .into_iter()
        .find(|o| o.id == row.id)
        .expect("the store sends back the row the turn changed");
    assert!(after.last_turn_at.is_some());
}

/// learning_search ranks and records only from rows complete since the call
/// began: none here, so it records nothing and says not connected.
#[tokio::test]
async fn a_learning_search_on_incomplete_rows_is_rows_incomplete() {
    let (state, store) = state_and_store();
    let task = create_task_fixture(&state).await;
    store.notice_the_drop();

    let found = state
        .learning_svc
        .query_learnings(crate::service::QueryLearningsParams {
            task_id: task,
            query: None,
            tag_filter: vec![],
            limit: 5,
        })
        .await;

    assert!(
        matches!(found, Err(ServiceError::RowsIncomplete)),
        "{found:?}"
    );
}

/// resources/read whose rows drop between the entry check and its answer: a
/// task read from them would be wrong without saying so.
#[tokio::test]
async fn a_resource_read_from_rows_dropped_since_the_entry_check_is_refused() {
    let (state, store) = state_and_store();
    let task = create_task_fixture(&state).await;
    let entry = state.db.seeding().await;
    store.notice_the_drop();

    let resp = super::super::dispatch::answer_resources(
        &state,
        Some(json!(1)),
        &Ok(CallerIdentity::Session),
        "resources/read",
        Some(json!({ "uri": format!("dispatch://task/{}", task) })),
        entry,
    )
    .await;

    assert!(is_error(&resp), "{resp:?}");
    assert!(error_message(&resp).contains("not connected"), "{resp:?}");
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
        &crate::mcp::identity::Caller::session(),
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
        &crate::mcp::identity::Caller::session(),
        "task_search",
        &mut json!({}),
        entry,
    )
    .await;

    assert!(!is_error(&resp), "{resp:?}");
    assert!(extract_response_text(&resp).contains(&task.to_string()));
}

#[tokio::test]
async fn a_board_stop_on_dropped_rows_stamps_the_board_and_resolves_its_down_item() {
    use crate::hooks::wire::{HookRequest, HookResponse, ObserveOutcome, OrchestratorEvent};
    let (state, store) = state_and_store();
    let db = &state.db;
    db.ensure_board_orchestrator().await.unwrap();
    let name = db.board_orchestrator().await.unwrap().unwrap().name;
    for resumed in [false, true] {
        db.start_board_orchestrator_session(resumed).await.unwrap();
        db.end_board_orchestrator_session(true).await.unwrap();
    }
    db.raise_board_orchestrator_down_item().await.unwrap();
    db.open_board_orchestrator().await.unwrap();
    db.start_board_orchestrator_session(true).await.unwrap();
    store.lose_the_connection();
    let request = HookRequest::ObserveOrchestrator(OrchestratorEvent::Stop { name });
    let axum::Json(answer) =
        super::super::hooks::handle_hook(axum::extract::State(state.clone()), axum::Json(request))
            .await;
    assert_eq!(answer, HookResponse::Observed(ObserveOutcome::Applied));
    store.finish_the_reseed(&[]);
    assert!(db
        .board_orchestrator()
        .await
        .unwrap()
        .unwrap()
        .last_turn_at
        .is_some());
    assert!(db.list_waiting_items().await[0].resolved_at.is_some());
}

#[tokio::test]
async fn all_pane_views_refuse_incomplete_rows_and_recover() {
    use super::super::hooks::*;
    use crate::hooks::wire::{BoardPaneViewRequest, EpicPaneViewRequest, PaneViewRequest};
    use axum::{extract::State, http::StatusCode, response::IntoResponse, Json};
    let (state, store) = state_and_store();
    let task_id = create_task_fixture(&state).await;
    let epic_id = switched_on_epic(&state).await;
    let check = |expected: StatusCode| {
        let state = state.clone();
        async move {
            let app = || State(state.clone());
            assert_eq!(
                handle_pane_view(app(), Json(PaneViewRequest { task_id }))
                    .await
                    .into_response()
                    .status(),
                expected
            );
            assert_eq!(
                handle_epic_pane_view(
                    app(),
                    Json(EpicPaneViewRequest {
                        epic_id,
                        pane: None
                    })
                )
                .await
                .into_response()
                .status(),
                expected
            );
            assert_eq!(
                handle_board_pane_view(app(), Json(BoardPaneViewRequest::default()))
                    .await
                    .into_response()
                    .status(),
                expected
            );
        }
    };
    check(StatusCode::OK).await;
    store.notice_the_drop();
    check(StatusCode::SERVICE_UNAVAILABLE).await;
    store.lose_the_connection();
    check(StatusCode::SERVICE_UNAVAILABLE).await;
    store.finish_the_reseed(&[]);
    check(StatusCode::OK).await;
}

#[tokio::test]
async fn board_note_and_approval_misses_on_dropped_rows_report_unavailable() {
    use super::super::orchestrator_memory::{handle_note_delete, handle_rule_write};
    let (state, store) = state_and_store();
    store.lose_the_connection();
    let caller = CallerIdentity::BoardOrchestrator("alex".into());
    let note = handle_note_delete(&state, None, &caller, json!({"epic_note_id": 1})).await;
    let approval = handle_rule_write(
        &state,
        None,
        &caller,
        json!({"waiting_item_id": 1, "file":"general","lines":"test"}),
    )
    .await;
    for resp in [note, approval] {
        assert!(
            is_error(&resp) && text_of(&resp).contains("not connected"),
            "{resp:?}"
        );
    }
}

#[tokio::test]
async fn stops_ignore_unreadable_local_rows_for_both_roles() {
    use crate::hooks::wire::{HookRequest, HookResponse, ObserveOutcome, OrchestratorEvent};
    let (state, store) = state_and_store();
    let db = &state.db;
    let epic = switched_on_epic(&state).await;
    db.ensure_orchestrator(epic).await.unwrap();
    let row = db.list_orchestrators().await.remove(0);
    db.start_orchestrator_session(row.id, false).await.unwrap();
    db.ensure_board_orchestrator().await.unwrap();
    db.start_board_orchestrator_session(false).await.unwrap();
    let board = db.board_orchestrator().await.unwrap().unwrap();
    store.corrupt_orchestrator_rows();
    store.corrupt_board_orchestrator_rows();
    assert!(db.orchestrator_named(&row.name).await.is_err());
    assert!(db.board_orchestrator_named(&board.name).await.is_err());
    for name in [row.name, board.name] {
        let request = HookRequest::ObserveOrchestrator(OrchestratorEvent::Stop { name });
        let Json(answer) =
            super::super::hooks::handle_hook(State(state.clone()), Json(request)).await;
        assert_eq!(answer, HookResponse::Observed(ObserveOutcome::Applied));
    }
    assert!(db.list_orchestrators().await[0].last_turn_at.is_some());
    assert!(db
        .board_orchestrator()
        .await
        .unwrap()
        .unwrap()
        .last_turn_at
        .is_some());
}

#[tokio::test]
async fn board_item_resolution_does_not_guess_the_owner_during_reseed() {
    let (state, store) = state_and_store();
    store.lose_the_connection();
    let resp = super::super::orchestrator_memory::handle_item_resolve(
        &state,
        None,
        &CallerIdentity::BoardOrchestrator("alex".into()),
        json!({"waiting_item_id": 1}),
    )
    .await;
    assert!(text_of(&resp).contains("not connected"), "{resp:?}");
}

#[tokio::test]
async fn a_board_gate_crossing_a_reseed_refuses_even_if_the_name_matches() {
    let (state, store) = state_and_store();
    state.db.ensure_board_orchestrator().await.unwrap();
    let name = state.db.board_orchestrator().await.unwrap().unwrap().name;
    let entry = state.db.seeding().await;
    store.notice_the_drop();
    store.finish_the_reseed(&[]);
    let refusal =
        super::super::dispatch::board_orchestrator_gate(&state, &name, "task_search", entry)
            .await
            .unwrap_err();
    assert!(refusal.contains("not connected"), "{refusal}");
}
