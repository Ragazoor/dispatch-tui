//! observability.allium: ReadByIdReportsAnUndecodableTask — not found and
//! undecodable are the only read failures that stand for an absent task;
//! every other failure reaches the caller.

use super::*;
use crate::hooks::wire::{
    Answer, HookRequest, HookResponse, PaneResumeAnswer, PaneResumeRequest, PaneViewRequest,
    Question,
};
use crate::models::TaskId;
use crate::service::ServiceError;

const UNREACHABLE: &str = "the shared store is unreachable";

fn unreachable() -> ServiceError {
    ServiceError::Internal(anyhow::anyhow!(UNREACHABLE))
}

/// A task service whose every read of a task fails as an unreachable store
/// would. A send to `ghost` resolves to task 5 first, so the hint for it has
/// a task to read.
#[derive(Default)]
struct UnreachableTaskService;

#[async_trait::async_trait]
impl crate::service::TaskServiceApiStub for UnreachableTaskService {
    async fn get_task(&self, _task_id: TaskId) -> Result<crate::models::Task, ServiceError> {
        Err(unreachable())
    }

    async fn record_peer_message_undelivered(
        &self,
        _sender_id: TaskId,
        _target_name: &str,
    ) -> Result<Option<TaskId>, ServiceError> {
        Ok(Some(TaskId(5)))
    }
}

crate::task_service_api!(service_api_stub_bridge, UnreachableTaskService);

/// A state over `db` whose task service cannot read a task.
fn unreachable_state(db: Arc<dyn store::TaskStore>) -> Arc<McpState> {
    state_over(
        db,
        Arc::new(MockProcessRunner::new(vec![])),
        None,
        Some(Arc::new(UnreachableTaskService)),
        None,
    )
    .0
}

#[tokio::test]
async fn the_pane_view_fails_when_its_task_cannot_be_read() {
    let state = unreachable_state(Arc::new(Store::open_in_memory().unwrap()));
    let answer = crate::mcp::handlers::handle_pane_view(
        axum::extract::State(state),
        axum::Json(PaneViewRequest { task_id: TaskId(5) }),
    )
    .await;
    let Err((status, message)) = answer else {
        panic!("a view with no task answered a failed read");
    };
    assert_eq!(status, axum::http::StatusCode::INTERNAL_SERVER_ERROR);
    assert!(message.contains(UNREACHABLE), "{message}");
}

#[tokio::test]
async fn the_pane_view_of_a_missing_task_has_no_task() {
    let state = test_state().await;
    let axum::Json(view) = crate::mcp::handlers::handle_pane_view(
        axum::extract::State(state),
        axum::Json(PaneViewRequest {
            task_id: TaskId(999),
        }),
    )
    .await
    .unwrap();
    assert!(view.task.is_none());
}

#[tokio::test]
async fn the_pane_resume_names_a_failed_read() {
    let state = unreachable_state(Arc::new(Store::open_in_memory().unwrap()));
    let axum::Json(answer) = crate::mcp::handlers::handle_pane_resume(
        axum::extract::State(state),
        axum::Json(PaneResumeRequest { task_id: TaskId(5) }),
    )
    .await;
    let PaneResumeAnswer::Refused { reason } = answer else {
        panic!("accepted a resume of a task it could not read");
    };
    assert!(reason.contains(UNREACHABLE), "{reason}");
    assert!(!reason.contains("not on the board"), "{reason}");
}

/// epic-pane.allium: AnswerIsTheStoresAnswer. A board that cannot write
/// refuses and says so; it is an answer, not an HTTP error.
#[tokio::test]
async fn the_pane_answer_names_a_failed_write() {
    let db = Arc::new(Store::open_in_memory().unwrap());
    db.fail_next_item_answer();
    let state = unreachable_state(db);
    let axum::Json(answer) = crate::mcp::handlers::handle_epic_pane_answer(
        axum::extract::State(state),
        axum::Json(crate::hooks::wire::EpicPaneAnswerRequest {
            item_id: 5,
            option: Some(1),
            text: None,
        }),
    )
    .await;
    let crate::hooks::wire::PaneItemAnswer::Refused { reason } = answer else {
        panic!("accepted an answer it could not write");
    };
    assert!(reason.contains("never sent"), "{reason}");
}

#[tokio::test]
async fn the_pane_resume_names_an_undecodable_task() {
    let db = Store::open_in_memory().unwrap();
    db.plant_undecodable_task(42);
    let (state, _db) = state_over(
        Arc::new(db),
        Arc::new(MockProcessRunner::new(vec![])),
        None,
        None,
        None,
    );
    let axum::Json(answer) = crate::mcp::handlers::handle_pane_resume(
        axum::extract::State(state),
        axum::Json(PaneResumeRequest {
            task_id: TaskId(42),
        }),
    )
    .await;
    let PaneResumeAnswer::Refused { reason } = answer else {
        panic!("accepted a resume of an undecodable task");
    };
    assert!(reason.contains("cannot decode"), "{reason}");
}

#[tokio::test]
async fn an_undelivered_message_hint_fails_when_its_target_cannot_be_read() {
    let state = unreachable_state(Arc::new(Store::open_in_memory().unwrap()));
    let axum::Json(response) = crate::mcp::handlers::handle_hook(
        axum::extract::State(state),
        axum::Json(HookRequest::Ask(Question::UndeliveredPeerMessage {
            task_id: TaskId(1),
            target: "ghost".to_string(),
            body: "hello".to_string(),
        })),
    )
    .await;
    match response {
        HookResponse::Answer(Answer::Failed { reason }) => {
            assert!(reason.contains(UNREACHABLE), "{reason}")
        }
        other => panic!("a failed read answered {other:?}"),
    }
}

#[tokio::test]
async fn a_task_reference_names_a_failed_read() {
    let state = unreachable_state(Arc::new(Store::open_in_memory().unwrap()));
    let reference = crate::mcp::handlers::types::task_ref(&state, TaskId(5)).await;
    assert!(
        reference.starts_with("Task 00000000-0000-0000-0000-000000000005 "),
        "{reference}"
    );
    assert!(reference.contains(UNREACHABLE), "{reference}");
}

/// An epic service whose every read of an epic fails as an unreachable store
/// would.
struct UnreachableEpicService;

#[async_trait::async_trait]
impl crate::service::EpicServiceApiStub for UnreachableEpicService {
    async fn get_epic(
        &self,
        _epic_id: crate::models::EpicId,
    ) -> Result<crate::models::Epic, ServiceError> {
        Err(unreachable())
    }
}

crate::epic_service_api!(service_api_stub_bridge, UnreachableEpicService);

#[tokio::test]
async fn an_epic_reference_names_a_failed_read() {
    let mut state = Arc::into_inner(test_state().await).expect("the only handle");
    state.epic_svc = Arc::new(UnreachableEpicService);
    let state = Arc::new(state);
    let reference = crate::mcp::handlers::types::epic_ref(&state, crate::models::EpicId(9)).await;
    assert!(
        reference.starts_with("Epic 00000000-0000-0000-0000-000000000009 "),
        "{reference}"
    );
    assert!(reference.contains(UNREACHABLE), "{reference}");
}

#[tokio::test]
async fn a_missing_epic_is_referenced_by_its_bare_id() {
    let state = test_state().await;
    let reference = crate::mcp::handlers::types::epic_ref(&state, crate::models::EpicId(9)).await;
    assert_eq!(reference, "Epic 00000000-0000-0000-0000-000000000009");
}

#[tokio::test]
async fn a_missing_task_is_referenced_by_its_bare_id() {
    let state = test_state().await;
    let reference = crate::mcp::handlers::types::task_ref(&state, TaskId(5)).await;
    assert_eq!(reference, "Task 00000000-0000-0000-0000-000000000005");
}

#[tokio::test]
async fn work_package_search_fails_when_an_item_task_cannot_be_read() {
    let (seeding, db) =
        test_state_with_overrides(Arc::new(MockProcessRunner::new(vec![])), None, None).await;
    let task = seeding
        .db_write()
        .create_task(
            store::CreateTaskRequest::fixture("item", "/repo"),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
    let created = call(
        &seeding,
        "tools/call",
        Some(json!({"name": "work-package_create", "arguments": {"title": "W", "link_task_ids": [task]}})),
    )
    .await;
    assert!(created.error.is_none(), "{:?}", created.error);

    let state = unreachable_state(db);
    let resp = call(
        &state,
        "tools/call",
        Some(json!({"name": "work-package_search", "arguments": {}})),
    )
    .await;
    assert_error(&resp, UNREACHABLE);
}

#[tokio::test]
async fn an_unreadable_archive_fails_the_write_instead_of_reading_as_not_found() {
    let db = Arc::new(Store::open_in_memory().unwrap());
    let (state, _db) = state_over(
        db.clone(),
        Arc::new(MockProcessRunner::new(vec![])),
        None,
        None,
        None,
    );
    db.fail_next_archived_read();
    let resp = call(
        &state,
        "tools/call",
        Some(json!({"name": "task_resume", "arguments": {"task_id": "0194ed5b-f38a-71a7-93fe-7d246f2003e7"}})),
    )
    .await;
    assert_error(&resp, "injected");
}

/// A learning service that records an entry but cannot list any.
struct UnlistableLearningService;

#[async_trait::async_trait]
impl crate::service::LearningServiceApiStub for UnlistableLearningService {
    async fn create_learning(
        &self,
        _params: crate::service::CreateLearningParams,
    ) -> Result<crate::models::LearningId, ServiceError> {
        Ok(crate::models::LearningId(77))
    }

    async fn list_learnings(
        &self,
        _filter: crate::store::LearningFilter,
    ) -> Result<Vec<crate::models::Learning>, ServiceError> {
        Err(unreachable())
    }
}

crate::learning_service_api!(service_api_stub_bridge, UnlistableLearningService);

/// learnings.allium: RecordLearningViaMcp. An empty similar list would read
/// as "no duplicate", so a failed lookup is an error naming the recorded id.
#[tokio::test]
async fn a_failed_similar_lookup_is_an_error_naming_the_recorded_learning() {
    let state = test_state().await;
    let task = state
        .db_write()
        .create_task(
            store::CreateTaskRequest::fixture("t", "/repo"),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
    let mut state = Arc::into_inner(state).expect("the only handle");
    state.learning_svc = Arc::new(UnlistableLearningService);
    let state = Arc::new(state);

    let resp = call(
        &state,
        "tools/call",
        Some(json!({"name": "learning_record", "arguments": {
            "task_id": task, "kind": "pitfall", "summary": "s", "scope": "repo"
        }})),
    )
    .await;
    let message = error_message(&resp);
    assert!(message.contains("Learning 77 was recorded"), "{message}");
    assert!(message.contains(UNREACHABLE), "{message}");
}
