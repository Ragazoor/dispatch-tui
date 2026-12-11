//! Reads that name one orchestration row fail on a row this board cannot
//! decode, rather than answer "none"
//! (`observability.allium: ReadByKeyReportsAnUnreadableOrchestrationRow`), and
//! every such row is listed (`BulkReadSkipsUndecodableRow`).

use super::*;
use crate::models::ReadyMarker;

/// An epic switched on, with an open task and this host's orchestrator row.
async fn orchestrated(db: &Store) -> (EpicId, TaskId) {
    let epic = db.create_epic("E", "", None).await.unwrap();
    db.switch_orchestrator_on(epic.id, None, None)
        .await
        .unwrap();
    let task = db
        .create_task(
            CreateTaskRequest {
                epic_id: Some(epic.id),
                ..CreateTaskRequest::fixture("t", "/repo")
            },
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
    let host = db.host_id().to_string();
    db.ensure_orchestrator(epic.id, &host).await.unwrap();
    (epic.id, task)
}

#[tokio::test]
async fn an_orchestrator_this_board_cannot_decode_is_an_error_not_absent() {
    let db = in_memory_db().await;
    orchestrated(&db).await;
    let name = db.list_orchestrators().await[0].name.clone();
    db.corrupt_orchestrator_rows();

    let err = db.orchestrator_named(&name).await.unwrap_err().to_string();
    assert!(err.contains("cannot decode"), "{err}");
    assert!(db.orchestrator_named("nobody").await.unwrap().is_none());
    let listed = db.unreadable_rows().await;
    assert!(
        listed.iter().any(|r| r.kind == "orchestrator"),
        "{listed:?}"
    );
}

#[tokio::test]
async fn a_switch_this_board_cannot_decode_is_an_error_not_switched_off() {
    let db = in_memory_db().await;
    let (epic, _) = orchestrated(&db).await;
    let mut row = db.rows.epic_orchestration(epic, db.host_id()).unwrap();
    row.start_rule = "teleported".into();
    db.rows.upsert_epic_orchestration(&row);

    let err = db.epic_orchestration(epic).await.unwrap_err().to_string();
    assert!(err.contains("teleported"), "{err}");
    let other = db.create_epic("F", "", None).await.unwrap();
    assert!(db.epic_orchestration(other.id).await.unwrap().is_none());
}

#[tokio::test]
async fn a_ready_mark_this_board_cannot_decode_is_an_error_not_unmarked() {
    let db = in_memory_db().await;
    let task = db
        .create_task(
            CreateTaskRequest::fixture("t", "/repo"),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
    db.mark_task_ready(task, ReadyMarker::Operator, None)
        .await
        .unwrap();
    let mut row = db.rows.ready_mark(task).unwrap();
    row.marked_by = "teleported".into();
    db.rows.upsert_ready_mark(&row);

    let err = db.ready_mark(task).await.unwrap_err().to_string();
    assert!(err.contains("teleported"), "{err}");
    assert!(
        db.ready_task_ids().await.is_empty(),
        "an unreadable mark is listed as unreadable, not as Ready"
    );
}
