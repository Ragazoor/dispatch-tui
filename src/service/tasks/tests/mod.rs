use std::sync::Arc;

use super::{CreateTaskParams, ListTasksFilter, TaskService, UpdateTaskParams};
use crate::models::{
    EpicId, HookEventKind, NotificationKind, SubStatus, SubagentEvent, TaskId, TaskStatus, TaskTag,
};
use crate::service::epics::{CreateEpicParams, EpicService, UpdateEpicParams};
use crate::service::{FieldUpdate, ServiceError};
use crate::store::{self, EpicRead, Store, TaskRead};

async fn test_db() -> Arc<dyn store::TaskStore> {
    Arc::new(Store::open_in_memory().unwrap())
}

fn task_svc(db: &Arc<dyn store::TaskStore>) -> TaskService {
    task_svc_with_runner(
        db,
        crate::process::MockProcessRunner::unused_but_branch_probe(),
    )
}

/// A `TaskService` whose clock the caller drives. Hook-event ordering is
/// compared at sub-second resolution (`stop_pending_at`), so two wall-clock
/// reads in one test can tie; advance this instead.
fn task_svc_with_fixed_clock(
    db: &Arc<dyn store::TaskStore>,
) -> (TaskService, crate::clock::FixedClock) {
    let clock = crate::clock::FixedClock::new(chrono::Utc::now());
    (task_svc(db).with_clock(Arc::new(clock.clone())), clock)
}

fn epic_svc(db: &Arc<dyn store::TaskStore>) -> EpicService {
    EpicService::new(db.clone())
}

/// Construct a `TaskService` with a caller-supplied `ProcessRunner` (e.g. a
/// `MockProcessRunner`). Used by tests that assert on tmux/file-system
/// side effects deterministically.
fn task_svc_with_runner(
    db: &Arc<dyn store::TaskStore>,
    runner: Arc<dyn crate::process::ProcessRunner>,
) -> TaskService {
    TaskService::new(
        db.clone(),
        runner,
        Some("/nonexistent-test-home".to_string()),
    )
}

fn make_task_params(repo_path: &str) -> CreateTaskParams {
    CreateTaskParams::fixture("T", repo_path.to_string())
}

/// `make_task_params` with the base branch named, so creating the task makes
/// no `git symbolic-ref` probe of its own (`TaskService::create_task_returning`
/// resolves an omitted one from the repo). For a test whose subject is what
/// some LATER operation runs, and which therefore asserts on `recorded_calls`.
fn make_task_params_on_branch(repo_path: &str, base_branch: &str) -> CreateTaskParams {
    CreateTaskParams {
        base_branch: Some(base_branch.to_string()),
        ..make_task_params(repo_path)
    }
}

/// Helper: create a root epic with the given title.
async fn make_epic(svc: &EpicService, title: &str) -> crate::models::Epic {
    svc.create_epic(CreateEpicParams::fixture(title))
        .await
        .unwrap()
}

/// Helper: create a backlog task in the given (optional) epic.
async fn make_task(svc: &TaskService, epic_id: Option<EpicId>) -> TaskId {
    svc.create_task(
        CreateTaskParams {
            epic_id,
            ..CreateTaskParams::fixture("T", "/repo")
        },
        &crate::models::ChangeActor::Operator,
    )
    .await
    .unwrap()
}

/// Creating and editing a task are where an agent's or the operator's `~`
/// enters the store: both expand it against the home the service was handed,
/// so the dispatch adapter only ever reads expanded paths.
#[tokio::test]
async fn create_and_update_expand_tilde_against_the_service_home() {
    let db = test_db().await;
    let svc = TaskService::new(
        db.clone(),
        crate::process::MockProcessRunner::unused(),
        Some("/h".to_string()),
    );
    let id = svc
        .create_task(
            make_task_params_on_branch("~/created", "main"),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
    assert_eq!(
        db.get_task(id).await.unwrap().unwrap().repo_path,
        "/h/created"
    );

    svc.update_task(
        UpdateTaskParams::for_task(id).repo_path("~/updated".to_string()),
        &crate::models::ChangeActor::Operator,
    )
    .await
    .unwrap();
    assert_eq!(
        db.get_task(id).await.unwrap().unwrap().repo_path,
        "/h/updated"
    );
}

mod background_wait;
mod crud;
mod dispatch;
mod dispatch_requests;
mod property_tests;
mod session_requests;
mod validators;

/// The store delivers `task`'s row again, as a reseed would: a write through
/// the module, which publishes the row to `rows`.
async fn redeliver(
    caller: &crate::sync::MemoryReducerCaller,
    rows: &crate::sync::SharedRows,
    task: TaskId,
) {
    let patch = crate::sync::encode::task_patch(&store::TaskPatch::new().description("again"));
    crate::sync::ReducerCaller::patch_task(caller, task, patch, "operator".to_string())
        .await
        .unwrap();
    assert!(
        rows.task(task).is_some(),
        "the write delivered the task row"
    );
}
