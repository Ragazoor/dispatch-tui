//! `sync.allium`: "A read by id says which it was", at the store's own
//! by-key reads: a miss on rows that are not complete is `RowsIncomplete`,
//! never an absent row.

use super::*;
use crate::store::RowsIncomplete;

use crate::store::is_rows_incomplete;

#[tokio::test]
async fn a_task_miss_on_dropped_rows_is_rows_incomplete() {
    let db = in_memory_db().await;
    db.lose_the_connection();

    assert!(matches!(db.get_task(TaskId(1)).await, Err(RowsIncomplete)));
}

#[tokio::test]
async fn a_task_miss_on_complete_rows_is_absent() {
    let db = in_memory_db().await;

    assert!(matches!(db.get_task(TaskId(4242)).await, Ok(None)));
}

#[tokio::test]
async fn a_task_the_noticed_drop_still_holds_is_found() {
    let db = in_memory_db().await;
    let id = create_task_returning(&db, "T", "", "/repo", None, TaskStatus::Backlog)
        .await
        .unwrap()
        .id;
    db.notice_the_drop();

    assert_eq!(db.get_task(id).await.unwrap().unwrap().id, id);
}

#[tokio::test]
async fn an_epic_miss_on_dropped_rows_is_rows_incomplete() {
    let db = in_memory_db().await;
    db.lose_the_connection();

    assert!(matches!(db.get_epic(EpicId(1)).await, Err(RowsIncomplete)));
}

#[tokio::test]
async fn an_epic_miss_on_complete_rows_is_absent() {
    let db = in_memory_db().await;

    assert!(matches!(db.get_epic(EpicId(4242)).await, Ok(None)));
}

#[tokio::test]
async fn an_orchestrator_miss_on_dropped_rows_is_rows_incomplete() {
    let db = in_memory_db().await;
    db.lose_the_connection();

    let err = db.orchestrator_named("alda").await.unwrap_err();
    assert!(is_rows_incomplete(&err), "{err:#}");
}

#[tokio::test]
async fn an_orchestrator_miss_on_complete_rows_is_absent() {
    let db = in_memory_db().await;

    assert!(db.orchestrator_named("alda").await.unwrap().is_none());
}

#[tokio::test]
async fn a_setting_miss_on_dropped_rows_is_rows_incomplete() {
    let db = in_memory_db().await;
    db.lose_the_connection();

    let err = db.get_setting_string("theme").await.unwrap_err();
    assert!(is_rows_incomplete(&err), "{err:#}");
}

#[tokio::test]
async fn a_setting_miss_on_complete_rows_is_unset() {
    let db = in_memory_db().await;

    assert_eq!(db.get_setting_string("theme").await.unwrap(), None);
}

#[tokio::test]
async fn a_learning_miss_on_dropped_rows_is_rows_incomplete() {
    let db = in_memory_db().await;
    db.lose_the_connection();

    let err = db
        .get_learning(crate::models::LearningId(1))
        .await
        .unwrap_err();
    assert!(is_rows_incomplete(&err), "{err:#}");
}

#[test]
fn a_rows_incomplete_store_error_is_the_services_rows_incomplete() {
    let err = crate::service::ServiceError::from(anyhow::Error::new(RowsIncomplete));

    assert!(matches!(err, crate::service::ServiceError::RowsIncomplete));
}

/// `orchestrators.allium`'s `covering`: a switch the rows may not have
/// delivered yet is not "no switch covers the epic".
#[tokio::test]
async fn covering_on_incomplete_rows_without_the_switch_is_rows_incomplete() {
    let db = in_memory_db().await;
    let epic = db.create_epic("E", "", None).await.unwrap().id;
    db.switch_orchestrator_on(epic, None, None).await.unwrap();
    let row = db.rows.epic_orchestration(epic, db.host_id()).unwrap();
    db.rows.remove_epic_orchestration(row.id);
    db.notice_the_drop();

    let err = crate::store::covering(&db, Some(epic)).await.unwrap_err();

    assert!(is_rows_incomplete(&err), "{err:#}");
}

#[tokio::test]
async fn covering_on_complete_rows_without_a_switch_is_none() {
    let db = in_memory_db().await;
    let epic = db.create_epic("E", "", None).await.unwrap().id;

    assert!(crate::store::covering(&db, Some(epic))
        .await
        .unwrap()
        .is_none());
}
