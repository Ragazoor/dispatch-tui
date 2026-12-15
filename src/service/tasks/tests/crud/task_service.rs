use super::*;

// -- TaskService ----------------------------------------------------------

#[tokio::test]
async fn create_and_get_task() {
    let db = test_db().await;
    let svc = task_svc(&db);

    let id = svc
        .create_task(
            CreateTaskParams {
                description: "desc".into(),
                ..CreateTaskParams::fixture("Test", "/repo")
            },
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();

    let task = svc.get_task(id).await.unwrap();
    assert_eq!(task.title, "Test");
    assert_eq!(task.status, TaskStatus::Backlog);
}

#[tokio::test]
async fn create_task_with_tag() {
    let db = test_db().await;
    let svc = task_svc(&db);

    let id = svc
        .create_task(
            CreateTaskParams {
                sort_order: Some(5),
                tag: Some(TaskTag::Bug),
                ..CreateTaskParams::fixture("Bug fix", "/repo")
            },
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();

    let task = svc.get_task(id).await.unwrap();
    assert_eq!(task.tag, Some(TaskTag::Bug));
    assert_eq!(task.sort_order, Some(5));
}

#[tokio::test]
async fn create_task_with_sort_order() {
    let db = test_db().await;
    let svc = task_svc(&db);

    let id = svc
        .create_task(
            CreateTaskParams {
                sort_order: Some(42),
                ..CreateTaskParams::fixture("Sorted", "/repo")
            },
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();

    let task = svc.get_task(id).await.unwrap();
    assert_eq!(task.sort_order, Some(42));
}

#[tokio::test]
async fn update_task_status() {
    let db = test_db().await;
    let svc = task_svc(&db);

    let id = svc
        .create_task(
            CreateTaskParams::fixture("T", "/repo"),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();

    svc.update_task(
        UpdateTaskParams::for_task(id).status(TaskStatus::Running),
        &crate::models::ChangeActor::Operator,
    )
    .await
    .unwrap();

    let task = svc.get_task(id).await.unwrap();
    assert_eq!(task.status, TaskStatus::Running);
}

// Note: the Done restriction (close-only via MarkTaskDoneViaMcp) lives at the
// MCP handler layer. The service itself allows any status transition (the
// TUI needs it).

#[tokio::test]
async fn update_task_no_fields_returns_error() {
    let db = test_db().await;
    let svc = task_svc(&db);

    let id = svc
        .create_task(
            CreateTaskParams::fixture("T", "/repo"),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();

    let err = svc
        .update_task(
            UpdateTaskParams::for_task(id),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap_err();
    assert!(matches!(err, ServiceError::Validation(_)));
}

#[tokio::test]
async fn update_task_params_builder_compiles() {
    let db = test_db().await;
    let svc = task_svc(&db);

    let id = svc
        .create_task(
            CreateTaskParams::fixture("T", "/repo"),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();

    svc.update_task(
        UpdateTaskParams::for_task(id).status(TaskStatus::Running),
        &crate::models::ChangeActor::Operator,
    )
    .await
    .unwrap();

    let task = svc.get_task(id).await.unwrap();
    assert_eq!(task.status, TaskStatus::Running);
}

#[tokio::test]
async fn update_task_invalid_substatus_for_status() {
    let db = test_db().await;
    let svc = task_svc(&db);

    let id = svc
        .create_task(
            CreateTaskParams::fixture("T", "/repo"),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();

    // active is not valid for backlog
    let err = svc
        .update_task(
            UpdateTaskParams::for_task(id).sub_status(SubStatus::Active),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap_err();
    assert!(matches!(err, ServiceError::Validation(_)));
}

#[tokio::test]
async fn update_task_entering_done_stamps_completed_at() {
    let db = test_db().await;
    let svc = task_svc(&db);
    let id = svc
        .create_task(
            make_task_params("/repo"),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();

    svc.update_task(
        UpdateTaskParams::for_task(id).status(TaskStatus::Review),
        &crate::models::ChangeActor::Operator,
    )
    .await
    .unwrap();
    svc.update_task(
        UpdateTaskParams::for_task(id).status(TaskStatus::Done),
        &crate::models::ChangeActor::Operator,
    )
    .await
    .unwrap();

    let task = svc.get_task(id).await.unwrap();
    assert_eq!(task.status, TaskStatus::Done);
    assert!(
        task.completed_at.is_some(),
        "expected a completion time on entering Done"
    );
    assert_eq!(
        task.sort_order,
        Some(1),
        "and the status transition must not touch sort_order"
    );
}

/// Leaving Done writes nothing. `completed_at` records the last completion,
/// not the current status (tasks.allium, ConfirmDone), so it survives the move
/// back out and the next entry overwrites it.
#[tokio::test]
async fn update_task_leaving_done_keeps_completed_at() {
    let db = test_db().await;
    let svc = task_svc(&db);
    let id = svc
        .create_task(
            make_task_params("/repo"),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();

    svc.update_task(
        UpdateTaskParams::for_task(id).status(TaskStatus::Done),
        &crate::models::ChangeActor::Operator,
    )
    .await
    .unwrap();
    let finished = svc.get_task(id).await.unwrap().completed_at;
    assert!(finished.is_some());

    svc.update_task(
        UpdateTaskParams::for_task(id).status(TaskStatus::Review),
        &crate::models::ChangeActor::Operator,
    )
    .await
    .unwrap();

    let task = svc.get_task(id).await.unwrap();
    assert_eq!(task.status, TaskStatus::Review);
    assert_eq!(task.completed_at, finished);
}

/// A task's manual ordering survives a round trip through Done. It used to be
/// cleared on the way out, because `sort_order` carried the completion rank as
/// well; it carries only manual and feed ordering now.
#[tokio::test]
async fn a_round_trip_through_done_preserves_sort_order() {
    let db = test_db().await;
    let svc = task_svc(&db);
    let id = svc
        .create_task(
            make_task_params("/repo"),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();

    svc.update_task(
        UpdateTaskParams::for_task(id).sort_order(7),
        &crate::models::ChangeActor::Operator,
    )
    .await
    .unwrap();
    svc.update_task(
        UpdateTaskParams::for_task(id).status(TaskStatus::Done),
        &crate::models::ChangeActor::Operator,
    )
    .await
    .unwrap();
    assert_eq!(svc.get_task(id).await.unwrap().sort_order, Some(7));

    svc.update_task(
        UpdateTaskParams::for_task(id).status(TaskStatus::Backlog),
        &crate::models::ChangeActor::Operator,
    )
    .await
    .unwrap();
    assert_eq!(svc.get_task(id).await.unwrap().sort_order, Some(7));
}

/// Reproduces the `exec_persist_task` shape: a caller sends both a status
/// change into Done AND a stale `completed_at` from the in-memory snapshot.
/// The service-derived stamp must win over the caller's value.
#[tokio::test]
async fn update_task_entering_done_overrides_a_stale_caller_completed_at() {
    let db = test_db().await;
    let svc = task_svc(&db);
    let id = svc
        .create_task(
            make_task_params("/repo"),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();

    let stale = chrono::DateTime::from_timestamp(1_600_000_000, 0).unwrap();
    svc.update_task(
        UpdateTaskParams::for_task(id)
            .status(TaskStatus::Done)
            .completed_at(Some(stale)),
        &crate::models::ChangeActor::Operator,
    )
    .await
    .unwrap();

    let task = svc.get_task(id).await.unwrap();
    assert_ne!(
        task.completed_at,
        Some(stale),
        "the Done-transition stamp must win over a caller-supplied stale value"
    );
    assert!(task.completed_at.is_some());
}

#[tokio::test]
async fn update_task_edit_while_done_leaves_completed_at_untouched() {
    let db = test_db().await;
    let svc = task_svc(&db);
    let id = svc
        .create_task(
            make_task_params("/repo"),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();

    svc.update_task(
        UpdateTaskParams::for_task(id).status(TaskStatus::Done),
        &crate::models::ChangeActor::Operator,
    )
    .await
    .unwrap();
    let after_entry = svc.get_task(id).await.unwrap().completed_at;

    // An unrelated field edit while already Done (no status change at all).
    svc.update_task(
        UpdateTaskParams::for_task(id).title("Renamed".to_string()),
        &crate::models::ChangeActor::Operator,
    )
    .await
    .unwrap();

    let task = svc.get_task(id).await.unwrap();
    assert_eq!(task.completed_at, after_entry);
}

#[tokio::test]
async fn update_task_non_done_status_change_preserves_sort_order() {
    // The complement of the two leaving-Done tests above: when neither the
    // prior nor the new status is Done, completed_at_for_status_transition
    // returns None and an explicitly-set sort_order must survive the status
    // change untouched. Distinct from
    // update_task_edit_while_done_leaves_completed_at_untouched,
    // which covers a no-status-change edit on an already-Done task.
    let db = test_db().await;
    let svc = task_svc(&db);
    let id = svc
        .create_task(
            make_task_params("/repo"),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();

    svc.update_task(
        UpdateTaskParams::for_task(id).sort_order(7),
        &crate::models::ChangeActor::Operator,
    )
    .await
    .unwrap();

    svc.update_task(
        UpdateTaskParams::for_task(id).status(TaskStatus::Running),
        &crate::models::ChangeActor::Operator,
    )
    .await
    .unwrap();

    let task = svc.get_task(id).await.unwrap();
    assert_eq!(task.status, TaskStatus::Running);
    assert_eq!(task.sort_order, Some(7));
}

#[tokio::test]
async fn update_task_done_to_backlog_is_unaffected_by_done_rule() {
    // With `archived` gone, Done is the last status in the enum and the only
    // finished one, so it is where MoveTaskBackward (prev_status) and the task
    // editor's freeform STATUS field both start a move back out. That write
    // routes through this same update_task, and the entering-done stamp
    // (tasks.allium: ConfirmDone, EditTask) must leave it alone: leaving done
    // clears nothing, so completed_at is KEPT and sort_order survives, and the
    // move must not error.
    let db = test_db().await;
    let svc = task_svc(&db);
    let id = svc
        .create_task(
            make_task_params("/repo"),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();

    svc.update_task(
        UpdateTaskParams::for_task(id).sort_order(4),
        &crate::models::ChangeActor::Operator,
    )
    .await
    .unwrap();
    svc.update_task(
        UpdateTaskParams::for_task(id).status(TaskStatus::Done),
        &crate::models::ChangeActor::Operator,
    )
    .await
    .unwrap();
    let finished = svc.get_task(id).await.unwrap().completed_at;
    assert!(finished.is_some(), "entering done stamps completed_at");

    // prev_status(done) is review: the one-step backward move.
    assert_eq!(TaskStatus::Done.prev(), TaskStatus::Review);
    svc.update_task(
        UpdateTaskParams::for_task(id).status(TaskStatus::Done.prev()),
        &crate::models::ChangeActor::Operator,
    )
    .await
    .unwrap();
    let task = svc.get_task(id).await.unwrap();
    assert_eq!(task.status, TaskStatus::Review);
    assert_eq!(task.completed_at, finished);

    svc.update_task(
        UpdateTaskParams::for_task(id).status(TaskStatus::Done),
        &crate::models::ChangeActor::Operator,
    )
    .await
    .unwrap();
    let refinished = svc.get_task(id).await.unwrap().completed_at;

    // The editor's freeform jump from done straight to backlog.
    svc.update_task(
        UpdateTaskParams::for_task(id).status(TaskStatus::Backlog),
        &crate::models::ChangeActor::Operator,
    )
    .await
    .unwrap();

    let task = svc.get_task(id).await.unwrap();
    assert_eq!(task.status, TaskStatus::Backlog);
    assert_eq!(task.sub_status, SubStatus::default_for(TaskStatus::Backlog));
    assert_eq!(
        task.completed_at, refinished,
        "leaving done keeps the last completion time"
    );
    assert_eq!(task.sort_order, Some(4), "and never touches sort_order");
}

#[tokio::test]
async fn list_tasks_with_filter() {
    let db = test_db().await;
    let svc = task_svc(&db);

    svc.create_task(
        CreateTaskParams::fixture("T1", "/repo"),
        &crate::models::ChangeActor::Operator,
    )
    .await
    .unwrap();

    let tasks = svc
        .list_tasks(ListTasksFilter {
            statuses: Some(vec![TaskStatus::Backlog]),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(tasks.len(), 1);

    let tasks = svc
        .list_tasks(ListTasksFilter {
            statuses: Some(vec![TaskStatus::Running]),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(tasks.is_empty());
}

#[tokio::test]
async fn get_task_not_found() {
    let db = test_db().await;
    let svc = task_svc(&db);
    let err = svc.get_task(TaskId(999)).await.unwrap_err();
    assert!(matches!(err, ServiceError::NotFound(_)));
}

/// A store holding task 00000000-0000-0000-0000-00000000002a in a form this board cannot decode.
fn store_with_undecodable_task() -> Arc<dyn store::TaskStore> {
    let db = Store::open_in_memory().unwrap();
    db.plant_undecodable_task(42);
    Arc::new(db)
}

fn assert_reports_undecodable(err: ServiceError) {
    assert!(
        matches!(err, ServiceError::Undecodable(_)),
        "an undecodable task is not a missing one: {err}"
    );
    let msg = err.to_string();
    assert!(
        msg.contains("task 00000000-0000-0000-0000-00000000002a"),
        "{msg}"
    );
    assert!(msg.contains("cannot decode"), "{msg}");
    assert!(msg.contains("teleported"), "the reason is named: {msg}");
    assert!(msg.contains("do not recreate"), "{msg}");
}

/// observability.allium: `ReadByIdReportsAnUndecodableTask`. A read by id
/// says the task is there but undecodable, and names the reason, rather than
/// answering "not found".
#[tokio::test]
async fn get_task_reports_a_task_the_board_cannot_decode() {
    let db = store_with_undecodable_task();
    let err = task_svc(&db).get_task(TaskId(42)).await.unwrap_err();
    assert_reports_undecodable(err);
}

/// The same rule covers a write's existence pre-check: a write to such a task
/// must not tell an agent the task is gone.
#[tokio::test]
async fn a_write_pre_check_reports_a_task_the_board_cannot_decode() {
    let db = store_with_undecodable_task();
    let err = task_svc(&db)
        .clear_subagents_no_drain(TaskId(42))
        .await
        .unwrap_err();
    assert_reports_undecodable(err);
}

#[tokio::test]
async fn update_task_with_epic_linkage() {
    let db = test_db().await;
    let task_svc = task_svc(&db);
    let epic_svc = epic_svc(&db);

    let epic = epic_svc
        .create_epic(CreateEpicParams::fixture("Epic"))
        .await
        .unwrap();

    let id = task_svc
        .create_task(
            CreateTaskParams::fixture("T", "/repo"),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();

    task_svc
        .update_task(
            UpdateTaskParams::for_task(id).epic_id(epic.id),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();

    let task = task_svc.get_task(id).await.unwrap();
    assert_eq!(task.epic_id, Some(epic.id));
}

#[tokio::test]
async fn update_task_status_recalculates_parent_epic() {
    // The module's epic rollup: epic with running task stays in backlog
    // (running and review tasks do not auto-advance epic status)
    let db = test_db().await;
    let task_svc = task_svc(&db);
    let epic_svc = epic_svc(&db);

    let epic = epic_svc
        .create_epic(CreateEpicParams::fixture("E"))
        .await
        .unwrap();

    let id = task_svc
        .create_task(
            CreateTaskParams {
                epic_id: Some(epic.id),
                ..CreateTaskParams::fixture("T", "/repo")
            },
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();

    task_svc
        .update_task(
            UpdateTaskParams::for_task(id).status(TaskStatus::Running),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();

    let refreshed = epic_svc.get_epic(epic.id).await.unwrap();
    assert_eq!(refreshed.status, TaskStatus::Backlog); // running task → epic stays backlog
}

#[tokio::test]
async fn update_task_relink_recalculates_old_and_new_epic() {
    // Linkage-change branch of the module's epic rollup: moving a Running
    // task between two epics. Both epics stay in Backlog because running
    // tasks do not auto-advance epic status.
    let db = test_db().await;
    let task_svc = task_svc(&db);
    let epic_svc = epic_svc(&db);

    let epic_a = epic_svc
        .create_epic(CreateEpicParams::fixture("A"))
        .await
        .unwrap();
    let epic_b = epic_svc
        .create_epic(CreateEpicParams::fixture("B"))
        .await
        .unwrap();

    let id = task_svc
        .create_task(
            CreateTaskParams {
                epic_id: Some(epic_a.id),
                ..CreateTaskParams::fixture("T", "/repo")
            },
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
    task_svc
        .update_task(
            UpdateTaskParams::for_task(id).status(TaskStatus::Running),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();

    // Sanity: epic A stays in Backlog (running task doesn't auto-advance).
    assert_eq!(
        epic_svc.get_epic(epic_a.id).await.unwrap().status,
        TaskStatus::Backlog
    );

    task_svc
        .update_task(
            UpdateTaskParams::for_task(id).epic_id(epic_b.id),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();

    // After relinking, both epics stay in Backlog (running task doesn't auto-advance)
    assert_eq!(
        epic_svc.get_epic(epic_a.id).await.unwrap().status,
        TaskStatus::Backlog
    );
    assert_eq!(
        epic_svc.get_epic(epic_b.id).await.unwrap().status,
        TaskStatus::Backlog
    );
}

/// Entering Done is stamped by the module, not the service; the result echoes
/// what the module wrote so the board's in-memory copy agrees with the store
/// (the stale-snapshot case is `update_task_entering_done_overrides_a_stale_caller_completed_at`).
#[tokio::test]
async fn update_task_into_done_echoes_the_modules_stamp() {
    let db = test_db().await;
    let svc = task_svc(&db);
    let id = svc
        .create_task(
            make_task_params("/repo"),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();

    let result = svc
        .update_task(
            UpdateTaskParams::for_task(id).status(TaskStatus::Done),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();

    let stored = svc.get_task(id).await.unwrap().completed_at;
    assert!(stored.is_some());
    assert_eq!(result.completed_at_after_write, Some(stored));
}

/// A patch that is not a transition into Done writes only what it names.
#[tokio::test]
async fn update_task_echoes_a_named_completion_when_not_entering_done() {
    let db = test_db().await;
    let svc = task_svc(&db);
    let id = svc
        .create_task(
            make_task_params("/repo"),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
    svc.update_task(
        UpdateTaskParams::for_task(id).status(TaskStatus::Done),
        &crate::models::ChangeActor::Operator,
    )
    .await
    .unwrap();
    let named = chrono::DateTime::from_timestamp(1_900_000_000, 0).unwrap();

    let result = svc
        .update_task(
            UpdateTaskParams::for_task(id).completed_at(Some(named)),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();

    assert_eq!(result.completed_at_after_write, Some(Some(named)));
    assert_eq!(svc.get_task(id).await.unwrap().completed_at, Some(named));
}
