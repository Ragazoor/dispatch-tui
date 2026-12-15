//! The board's list of rows it cannot decode
//! (`observability.allium: BulkReadSkipsUndecodableRow`): every row left out
//! is listed with its kind, key and reason until a copy that decodes or a
//! removal replaces it.

use crate::models::{EpicId, LearningId, TaskId};
use crate::spacetime::bindings;
use crate::sync::memory_caller::Mirror;
use crate::sync::SharedRows;

fn kinds_and_keys(rows: &SharedRows) -> Vec<(&'static str, String)> {
    rows.unreadable_rows()
        .into_iter()
        .map(|r| (r.kind, r.key))
        .collect()
}

fn blank_epic() -> bindings::Epic {
    bindings::Epic {
        id: 4,
        title: "Blank".into(),
        created_at: "2026-09-18 10:00:00".into(),
        updated_at: "2026-09-18 10:00:00".into(),
        ..dispatch_spacetime_module::blank_epic().mirror()
    }
}

fn orchestrator_row() -> bindings::Orchestrator {
    bindings::Orchestrator {
        dispatch_session_id: None,
        migrated_directory: String::new(),
        id: 9,
        epic_id: 4,
        host: "h".into(),
        name: "orla1".into(),
        tmux_window: String::new(),
        started_at: String::new(),
        restarted_once: false,
        session_died: false,
        last_turn_at: String::new(),
        board_restarted: false,
        restart_asked_at: String::new(),
    }
}

#[test]
fn an_undecodable_epic_is_listed_until_a_good_copy_or_a_removal() {
    let rows = SharedRows::new();
    let mut epic = blank_epic();
    epic.status = "teleported".into();
    rows.upsert_epic(&epic);
    let listed = rows.unreadable_rows();
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!((listed[0].kind, listed[0].key.as_str()), ("epic", "4"));
    assert!(listed[0].reason.contains("teleported"), "{listed:?}");

    epic.status = "backlog".into();
    rows.upsert_epic(&epic);
    assert!(rows.unreadable_rows().is_empty());

    epic.status = "teleported".into();
    rows.upsert_epic(&epic);
    rows.remove_epic(EpicId(4));
    assert!(rows.unreadable_rows().is_empty());
}

#[test]
fn an_undecodable_task_is_listed() {
    let rows = SharedRows::new();
    let mut task: bindings::Task = dispatch_spacetime_module::blank_task().mirror();
    task.id = 12;
    task.status = "teleported".into();
    rows.upsert_task(&task);
    assert_eq!(kinds_and_keys(&rows), vec![("task", "12".to_string())]);
    rows.remove_task(TaskId(12));
    assert!(rows.unreadable_rows().is_empty());
}

/// Orchestration rows are decoded on read, and listed all the same.
#[test]
fn an_undecodable_orchestrator_row_is_listed_while_it_is_held() {
    let rows = SharedRows::new();
    let mut row = orchestrator_row();
    rows.upsert_orchestrator(&row);
    assert!(rows.unreadable_rows().is_empty());

    row.started_at = "yesterday".into();
    rows.upsert_orchestrator(&row);
    let listed = rows.unreadable_rows();
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(
        (listed[0].kind, listed[0].key.as_str()),
        ("orchestrator", "9")
    );
    assert!(listed[0].reason.contains("yesterday"), "{listed:?}");

    rows.remove_orchestrator(9);
    assert!(rows.unreadable_rows().is_empty());
}

/// A view update of one undecodable copy to another is insert(new) then
/// delete(old), in either order: the delete of the old copy must not forget
/// the new one (`sync.allium: AViewUpdateNeverErasesTheRow`).
#[test]
fn an_undecodable_to_undecodable_epic_update_keeps_the_listing() {
    let rows = SharedRows::new();
    let mut old = blank_epic();
    old.status = "teleported".into();
    let mut new = old.clone();
    new.title = "Renamed".into();
    rows.upsert_epic(&old);
    rows.upsert_epic(&new);
    rows.retire_epic(&old);
    assert_eq!(kinds_and_keys(&rows), vec![("epic", "4".to_string())]);
    rows.retire_epic(&new);
    assert!(rows.unreadable_rows().is_empty());
}

#[test]
fn a_learning_with_a_bad_timestamp_is_listed() {
    let rows = SharedRows::new();
    let learning = bindings::Learning {
        id: 3,
        kind: "pitfall".into(),
        summary: "s".into(),
        detail: None,
        scope: "user".into(),
        scope_ref: None,
        tags: "[]".into(),
        status: "approved".into(),
        source_task_id: None,
        upvote_count: 0,
        last_upvoted_at: None,
        created_at: "2026-09-18 10:00:00".into(),
        updated_at: "2026-09-18 10:00:00".into(),
        author: String::new(),
        embedding: None,
        workspace_id: 0,
        sorted_at: "not a time".into(),
    };
    rows.upsert_learning(&learning);
    assert_eq!(kinds_and_keys(&rows), vec![("learning", "3".to_string())]);
    rows.remove_learning(LearningId(3));
    assert!(rows.unreadable_rows().is_empty());
}
