//! A snapshot covers every shared table, and an empty table is a claim rather
//! than a silence.
//!
//! See `spacetime-seed.allium`: `Snapshot.SnapshotIsComplete`,
//! `Snapshot.NoTableAppearsTwice`, and the `TakeSnapshot` rule's "every table,
//! including the empty ones" guidance.

use crate::spacetime::SharedTable;

#[test]
fn no_shared_table_is_named_twice() {
    let mut names: Vec<&str> = SharedTable::ALL.iter().map(|t| t.name()).collect();
    names.sort_unstable();
    let before = names.len();
    names.dedup();
    assert_eq!(before, names.len(), "two variants share a table name");
}

#[tokio::test]
async fn archive_history_and_explicit_null_references_survive_restore_and_import() {
    use crate::spacetime::{import_old_store, restore, SnapshotTarget};
    use serde_json::json;

    let mut snapshot = super::snapshot_of_a_populated_board().await;
    for table in [SharedTable::ArchivedTasks, SharedTable::Learnings] {
        let extract = super::extract_mut(&mut snapshot, table);
        extract
            .rows
            .push(super::module_row(table, &[("id", json!(23))]));
    }
    for (table, field) in [
        (SharedTable::ArchivedTasks, "epic_id"),
        (SharedTable::Learnings, "source_task_id"),
        (SharedTable::Agents, "dispatch_session_id"),
        (SharedTable::Epics, "parent_epic_id"),
    ] {
        assert!(snapshot.extract(table).unwrap().rows[0][field].is_null());
    }

    let restored = super::store_for(&snapshot);
    restore(&restored, &snapshot).await.unwrap();
    let imported = super::store_for(&snapshot);
    import_old_store(&imported, &snapshot, "c0ffee")
        .await
        .unwrap();
    for store in [restored, imported] {
        assert_eq!(
            store.dump().await.unwrap().canonical_rows(),
            snapshot.canonical_rows()
        );
    }
}
