use dispatch_tui::models::*;
use dispatch_tui::store::{
    CreateLearningRow, CreateTaskRequest, EpicCrud, EpicPatch, EpicRead, LearningStore, Store,
    TaskCrud, TaskPatch, TaskRead,
};

#[tokio::test]
async fn full_epic_lifecycle() {
    let db = Store::open_in_memory().unwrap();

    // 1. Create an epic
    let epic = db
        .create_epic("Auth Rewrite", "Rewrite auth system", None)
        .await
        .unwrap();

    // 2. Create subtasks linked to epic
    let sub1 = db
        .create_task(
            CreateTaskRequest {
                description: "desc",
                ..CreateTaskRequest::fixture("Extract middleware", "/repo")
            },
            &dispatch_tui::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
    let sub2 = db
        .create_task(
            CreateTaskRequest {
                description: "desc",
                ..CreateTaskRequest::fixture("Add JWT validation", "/repo")
            },
            &dispatch_tui::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
    db.set_task_epic_id(
        sub1,
        Some(epic.id),
        &dispatch_tui::models::ChangeActor::Operator,
    )
    .await
    .unwrap();
    db.set_task_epic_id(
        sub2,
        Some(epic.id),
        &dispatch_tui::models::ChangeActor::Operator,
    )
    .await
    .unwrap();

    // 3. Verify epic status is Backlog (new epics start as Backlog)
    let epic = db.get_epic(epic.id).await.unwrap().unwrap();
    assert_eq!(epic.status, TaskStatus::Backlog);

    // 4. Move epic status to Running
    db.patch_epic(epic.id, &EpicPatch::new().status(TaskStatus::Running))
        .await
        .unwrap();
    let epic = db.get_epic(epic.id).await.unwrap().unwrap();
    assert_eq!(epic.status, TaskStatus::Running);

    // 5. Finish both tasks, then explicitly close their epic.

    db.patch_task(
        sub1,
        &TaskPatch::new().status(TaskStatus::Done),
        &dispatch_tui::models::ChangeActor::Operator,
    )
    .await
    .unwrap();
    db.patch_task(
        sub2,
        &TaskPatch::new().status(TaskStatus::Done),
        &dispatch_tui::models::ChangeActor::Operator,
    )
    .await
    .unwrap();
    let epic = db.get_epic(epic.id).await.unwrap().unwrap();
    assert_eq!(epic.status, TaskStatus::Backlog);
    db.patch_epic(epic.id, &EpicPatch::new().status(TaskStatus::Done))
        .await
        .unwrap();
    let epic = db.get_epic(epic.id).await.unwrap().unwrap();
    assert_eq!(epic.status, TaskStatus::Done);

    // 6. Delete epic cascades
    db.delete_epic(
        epic.id,
        &dispatch_tui::models::TeardownTarget::snapshot(&db.list_all().await),
    )
    .await
    .unwrap();
    assert!(db.get_epic(epic.id).await.unwrap().is_none());
    assert!(db.get_task(sub1).await.unwrap().is_none());
    assert!(db.get_task(sub2).await.unwrap().is_none());
}

/// Regression: deleting an epic must not violate FK constraints from
/// `learnings.source_task_id`.
///
/// `DeleteEpic` runs `DELETE FROM tasks WHERE epic_id = ?` (recursively, for
/// the whole subtree); `learnings.source_task_id` is `ON DELETE SET NULL`, so
/// a learning that names a doomed task as its source must survive the delete
/// and keep naming the archived task, not block it.
#[tokio::test]
async fn delete_epic_with_a_learning_referencing_a_subtask_succeeds() {
    let db = Store::open_in_memory().unwrap();

    let epic = db.create_epic("Auth Rewrite", "desc", None).await.unwrap();

    let task_id = db
        .create_task(
            CreateTaskRequest {
                description: "desc",
                status: TaskStatus::Done,
                ..CreateTaskRequest::fixture("Subtask", "/repo")
            },
            &dispatch_tui::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
    db.set_task_epic_id(
        task_id,
        Some(epic.id),
        &dispatch_tui::models::ChangeActor::Operator,
    )
    .await
    .unwrap();

    // Insert a learning that references the task as its source.
    let learning_id = db
        .create_learning(CreateLearningRow {
            kind: LearningKind::Convention,
            summary: "Test learning",
            detail: None,
            scope: LearningScope::Repo,
            scope_ref: Some("/repo"),
            tags: &[],
            source_task_id: Some(task_id),
            embedding: None,
        })
        .await
        .unwrap();

    db.delete_epic(
        epic.id,
        &dispatch_tui::models::TeardownTarget::snapshot(&db.list_all().await),
    )
    .await
    .expect("a learning referencing a doomed subtask must not block the delete");

    assert!(db.get_epic(epic.id).await.unwrap().is_none());
    assert!(db.get_task(task_id).await.unwrap().is_none());
    let learning = db
        .get_learning(learning_id)
        .await
        .unwrap()
        .expect("the learning row survives the delete");
    assert_eq!(
        learning.source_task_id,
        Some(task_id),
        "source_task_id keeps naming the archived task (ArchiveDeletedTask)"
    );
}

/// Verifies the new epic placement behavior: epic stays in backlog while tasks
/// run, enter review and finish.
#[tokio::test]
async fn epic_stays_in_backlog_while_tasks_run_and_finish() {
    let db = Store::open_in_memory().unwrap();

    let epic = db.create_epic("Feature X", "desc", None).await.unwrap();
    assert_eq!(epic.status, TaskStatus::Backlog);

    let req = |title: &'static str| CreateTaskRequest {
        description: "desc",
        ..CreateTaskRequest::fixture(title, "/repo")
    };

    let t1 = db
        .create_task(req("Task 1"), &dispatch_tui::models::ChangeActor::Operator)
        .await
        .unwrap();
    let t2 = db
        .create_task(req("Task 2"), &dispatch_tui::models::ChangeActor::Operator)
        .await
        .unwrap();
    db.set_task_epic_id(
        t1,
        Some(epic.id),
        &dispatch_tui::models::ChangeActor::Operator,
    )
    .await
    .unwrap();
    db.set_task_epic_id(
        t2,
        Some(epic.id),
        &dispatch_tui::models::ChangeActor::Operator,
    )
    .await
    .unwrap();

    // Tasks dispatched → epic stays backlog
    db.patch_task(
        t1,
        &TaskPatch::new().status(TaskStatus::Running),
        &dispatch_tui::models::ChangeActor::Operator,
    )
    .await
    .unwrap();
    assert_eq!(
        db.get_epic(epic.id).await.unwrap().unwrap().status,
        TaskStatus::Backlog,
        "epic should stay backlog while t1 is running"
    );

    // t1 moves to review → epic still backlog
    db.patch_task(
        t1,
        &TaskPatch::new().status(TaskStatus::Review),
        &dispatch_tui::models::ChangeActor::Operator,
    )
    .await
    .unwrap();
    assert_eq!(
        db.get_epic(epic.id).await.unwrap().unwrap().status,
        TaskStatus::Backlog,
        "epic should stay backlog while t1 is in review"
    );

    // t1 done, t2 still backlog → epic still backlog
    db.patch_task(
        t1,
        &TaskPatch::new().status(TaskStatus::Done),
        &dispatch_tui::models::ChangeActor::Operator,
    )
    .await
    .unwrap();
    assert_eq!(
        db.get_epic(epic.id).await.unwrap().unwrap().status,
        TaskStatus::Backlog,
        "epic should stay backlog while t2 is still backlog"
    );

    // The last task finishes.
    db.patch_task(
        t2,
        &TaskPatch::new().status(TaskStatus::Done),
        &dispatch_tui::models::ChangeActor::Operator,
    )
    .await
    .unwrap();
    assert_eq!(
        db.get_epic(epic.id).await.unwrap().unwrap().status,
        TaskStatus::Backlog,
        "finishing the last task leaves the epic in backlog"
    );
}
