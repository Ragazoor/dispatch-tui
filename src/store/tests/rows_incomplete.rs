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
    let row = db.rows.epic_orchestration(epic).unwrap();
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

#[tokio::test]
async fn board_orchestrator_misses_require_complete_rows() {
    let db = in_memory_db().await;
    db.lose_the_connection();
    assert!(is_rows_incomplete(
        &db.board_orchestrator().await.unwrap_err()
    ));
    assert!(is_rows_incomplete(
        &db.board_orchestrator_named("ada").await.unwrap_err()
    ));
    db.finish_the_reseed(&[]);
    assert!(db.board_orchestrator().await.unwrap().is_none());
    assert!(db.board_orchestrator_named("ada").await.unwrap().is_none());
}

/// ADR 0003. A new optional orchestration read must go through a keyed
/// lookup. A list scan would compile even if it silently lost the error.
#[test]
fn orchestration_key_reads_use_the_checked_lookup() {
    let source = include_str!("../queries/orchestrators.rs");
    let checked = regex::Regex::new(r"self\.rows\.find_\w+\([^)]*\)\?").unwrap();
    for method in source.split("async fn ").skip(1) {
        let (signature, body) = method.split_once('{').unwrap();
        let signature = signature.split_whitespace().collect::<String>();
        if signature.contains("->Option<") || signature.contains("->Result<Option<") {
            assert!(
                checked.is_match(&body.split_whitespace().collect::<String>()),
                "{signature}"
            );
        }
    }
    let rows = include_str!("../../sync/rows.rs");
    for method in rows.split("pub fn find_").skip(1) {
        let (signature, body) = method.split_once('{').unwrap();
        assert!(body.trim_start().starts_with("self.keyed("), "{signature}");
    }
}

#[tokio::test]
async fn note_and_item_reads_distinguish_incomplete_absent_and_unreadable() {
    let db = in_memory_db().await;
    db.lose_the_connection();
    assert!(is_rows_incomplete(&db.epic_note(1).await.unwrap_err()));
    assert!(is_rows_incomplete(&db.waiting_item(71).await.unwrap_err()));
    db.finish_the_reseed(&[]);
    assert!(db.epic_note(1).await.unwrap().is_none());
    assert!(db.waiting_item(71).await.unwrap().is_none());

    db.plant_undecodable_wake_rows(1);
    db.rows
        .upsert_epic_note(&crate::spacetime::bindings::EpicNote {
            id: 1,
            epic_id: 1,
            host: String::new(),
            text: "note".into(),
            done: false,
            written_at: "yesterday".into(),
        });
    for err in [
        db.epic_note(1).await.unwrap_err(),
        db.waiting_item(71).await.unwrap_err(),
    ] {
        assert!(err.to_string().contains("cannot decode"), "{err}");
    }
}
