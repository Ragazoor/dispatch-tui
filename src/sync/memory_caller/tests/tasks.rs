use super::*;

// -- Tasks ----------------------------------------------------------------

#[tokio::test]
async fn create_task_generates_sequential_ids_starting_at_one() {
    let (caller, rows) = caller();
    let id1 = caller
        .create_task(blank_task(), "operator".to_string())
        .await
        .unwrap();
    let id2 = caller
        .create_task(blank_task(), "operator".to_string())
        .await
        .unwrap();
    assert_eq!(id1, TaskId(1));
    assert_eq!(id2, TaskId(2));
    assert_eq!(rows.tasks().len(), 2);
}

/// A1: a created task may not name another person's host, whose teardown a
/// stale delete would then run against a worktree the creator picked.
#[tokio::test]
async fn create_task_refuses_a_host_that_belongs_to_another_person() {
    let (caller, rows) = caller();
    let caller = caller
        .with_sender("me")
        .with_registered_host("host-theirs", "someone-else")
        .with_registered_host("host-mine", "me");
    let aimed = |host: &str| bindings::Task {
        host: host.into(),
        worktree: "/home/them/proj/.worktrees/1-live".into(),
        ..blank_task()
    };
    assert!(caller
        .create_task(aimed("host-theirs"), "operator".to_string())
        .await
        .is_err());
    assert!(caller
        .create_task_signalled(aimed("host-theirs"), "operator".to_string())
        .await
        .is_err());
    assert!(rows.tasks().is_empty());
    assert!(caller
        .create_task(aimed("host-mine"), "operator".to_string())
        .await
        .is_ok());
}

#[tokio::test]
async fn create_task_pushes_the_row_into_shared_rows() {
    let (caller, rows) = caller();
    let id = caller
        .create_task(
            bindings::Task {
                title: "hello".into(),
                ..blank_task()
            },
            "operator".to_string(),
        )
        .await
        .unwrap();
    let task = rows.task(id).expect("task landed in SharedRows");
    assert_eq!(task.title, "hello");
}

#[tokio::test]
async fn create_task_refuses_an_epicless_task_with_no_owner() {
    let (caller, _rows) = caller();
    let result = caller
        .create_task(
            bindings::Task {
                owner: String::new(),
                epic_id: 0,
                ..blank_task()
            },
            "operator".to_string(),
        )
        .await;
    assert!(result.is_err(), "OwnerTracksUserBoardTask must refuse this");
}

#[tokio::test]
async fn patch_task_on_a_missing_id_is_refused() {
    let (caller, _rows) = caller();
    let outcome = caller
        .patch_task(TaskId(999), blank_task_patch(), "operator".to_string())
        .await
        .unwrap();
    assert!(
        matches!(&outcome, ReducerOutcome::Refused(why) if why == "task 999 not found"),
        "{outcome:?}"
    );
}

#[tokio::test]
async fn patch_task_stamps_completed_at_on_transition_into_done() {
    let (caller, rows) = caller();
    let id = caller
        .create_task(blank_task(), "operator".to_string())
        .await
        .unwrap();
    caller
        .patch_task(
            id,
            bindings::TaskPatch {
                status: Some("done".into()),
                ..blank_task_patch()
            },
            "operator".to_string(),
        )
        .await
        .unwrap();
    let task = rows.task(id).unwrap();
    assert_eq!(task.status, crate::models::TaskStatus::Done);
    assert!(task.completed_at.is_some());
}

#[tokio::test]
async fn patch_task_regressing_out_of_done_keeps_the_old_completed_at() {
    let (caller, rows) = caller();
    let id = caller
        .create_task(blank_task(), "operator".to_string())
        .await
        .unwrap();
    caller
        .patch_task(
            id,
            bindings::TaskPatch {
                status: Some("done".into()),
                ..blank_task_patch()
            },
            "operator".to_string(),
        )
        .await
        .unwrap();
    let completed_at = rows.task(id).unwrap().completed_at;
    assert!(completed_at.is_some());

    caller
        .patch_task(
            id,
            bindings::TaskPatch {
                status: Some("backlog".into()),
                ..blank_task_patch()
            },
            "operator".to_string(),
        )
        .await
        .unwrap();
    let task = rows.task(id).unwrap();
    assert_eq!(task.status, crate::models::TaskStatus::Backlog);
    assert_eq!(task.completed_at, completed_at);
}

#[tokio::test]
async fn delete_task_removes_it_from_shared_rows() {
    let (caller, rows) = caller();
    let id = caller
        .create_task(blank_task(), "operator".to_string())
        .await
        .unwrap();
    // `delete_task` refuses anything but a `done` task (task #4971).
    caller
        .patch_task(
            id,
            bindings::TaskPatch {
                status: Some("done".into()),
                ..blank_task_patch()
            },
            "operator".to_string(),
        )
        .await
        .unwrap();
    caller.delete_task(id).await.unwrap();
    assert!(rows.task(id).is_none());
}

#[tokio::test]
async fn delete_task_refuses_a_task_that_is_not_done() {
    let (caller, rows) = caller();
    let id = caller
        .create_task(blank_task(), "operator".to_string())
        .await
        .unwrap();
    let outcome = caller.delete_task(id).await.unwrap();
    assert!(!outcome.won());
    assert!(rows.task(id).is_some());
}
