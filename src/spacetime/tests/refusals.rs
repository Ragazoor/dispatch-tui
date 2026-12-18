//! Nothing is written before the checks pass.
//!
//! See `spacetime-seed.allium`: the three `Refuse*` rules and the
//! `NothingIsWrittenBeforeTheChecksPass` guarantee on `SnapshotCommandLine`.
//!
//! An operator who sees a refusal must know the store is untouched — that is
//! what makes it safe to fix the input and retry, during exactly the incident
//! where retrying is the only move left.

use super::snapshot_of_a_populated_board;
use crate::spacetime::{
    restore, MemoryStore, RefusalReason, SharedTable, SnapshotTarget, SHARED_TABLE_COUNT,
};

/// A newer snapshot read by an older tool is the dangerous direction: the
/// fields it does not understand are the ones it would drop.
#[tokio::test]
async fn a_future_format_version_is_refused_without_writing() {
    let mut snapshot = snapshot_of_a_populated_board().await;
    snapshot.format_version += 1;
    let store = super::store_for(&snapshot);

    let refusal = restore(&store, &snapshot).await.unwrap_err().into_refusal();

    assert_eq!(refusal.reason, RefusalReason::FormatUnsupported);
    assert_store_untouched(&store).await;
}

/// Format 1 never recorded its columns, so there is nothing to check it
/// against. Refused rather than restored unchecked — see the comment on
/// `config.snapshot_format_version` in `spacetime-seed.allium`.
#[tokio::test]
async fn a_snapshot_from_before_columns_were_recorded_is_refused() {
    let mut snapshot = snapshot_of_a_populated_board().await;
    snapshot.format_version = 1;
    let store = super::store_for(&snapshot);

    let refusal = restore(&store, &snapshot).await.unwrap_err().into_refusal();

    assert_eq!(refusal.reason, RefusalReason::FormatUnsupported);
    assert_store_untouched(&store).await;
}

/// The direction that would silently DROP data: the snapshot carries a column
/// the store has no home for, so restoring would report success and lose it.
#[tokio::test]
async fn a_column_the_store_lacks_is_refused_without_writing() {
    let mut snapshot = snapshot_of_a_populated_board().await;
    let store = super::store_for(&snapshot);
    snapshot.add_column_for_test(SharedTable::Tasks, "no_such_column");

    let refusal = restore(&store, &snapshot).await.unwrap_err().into_refusal();

    assert_eq!(refusal.reason, RefusalReason::SchemaMismatch);
    assert_store_untouched(&store).await;
}

/// The other direction: the store has a column the snapshot never knew about,
/// so every restored row would be missing a value the store requires.
#[tokio::test]
async fn a_column_the_snapshot_lacks_is_refused_without_writing() {
    let snapshot = snapshot_of_a_populated_board().await;
    let store = super::store_for(&snapshot);
    let mut columns = store.columns(SharedTable::Tasks).await.unwrap();
    columns.push("no_such_column".into());
    store.set_columns(SharedTable::Tasks, columns);

    let refusal = restore(&store, &snapshot).await.unwrap_err().into_refusal();

    assert_eq!(refusal.reason, RefusalReason::SchemaMismatch);
    assert_store_untouched(&store).await;
}

/// A restore writes rows by column name, so the order the columns are listed
/// in cannot change the outcome. Refusing over it would refuse a restore that
/// was going to be correct.
#[tokio::test]
async fn columns_in_a_different_order_are_not_a_mismatch() {
    let snapshot = snapshot_of_a_populated_board().await;
    let store = super::store_for(&snapshot);
    for table in SharedTable::ALL {
        let mut columns = store.columns(table).await.unwrap();
        columns.reverse();
        store.set_columns(table, columns);
    }

    restore(&store, &snapshot).await.unwrap();
}

/// A schema refusal names the table and the column, not just "schema
/// mismatch". See the `RefusalIsSilentAboutNothing` guarantee.
#[tokio::test]
async fn a_schema_refusal_names_the_table_and_the_column() {
    let mut snapshot = snapshot_of_a_populated_board().await;
    let store = super::store_for(&snapshot);
    snapshot.add_column_for_test(SharedTable::Todos, "assignee");

    let refusal = restore(&store, &snapshot).await.unwrap_err().into_refusal();

    assert!(
        refusal.detail.contains("todos") && refusal.detail.contains("assignee"),
        "refusal detail {:?} names neither the table nor the column",
        refusal.detail
    );
}

#[tokio::test]
async fn an_incomplete_snapshot_is_refused_without_writing() {
    let mut snapshot = snapshot_of_a_populated_board().await;
    snapshot.drop_extract(SharedTable::Todos);
    let store = super::store_for(&snapshot);

    let refusal = restore(&store, &snapshot).await.unwrap_err().into_refusal();

    assert_eq!(refusal.reason, RefusalReason::Incomplete);
    assert_store_untouched(&store).await;
}

/// "Restore failed" is not an acceptable message for an operation somebody
/// reaches for during an incident. Each refusal names what it found.
#[tokio::test]
async fn a_refusal_names_what_it_found() {
    let mut snapshot = snapshot_of_a_populated_board().await;
    snapshot.drop_extract(SharedTable::Todos);
    let store = super::store_for(&snapshot);

    let refusal = restore(&store, &snapshot).await.unwrap_err().into_refusal();

    assert!(
        refusal.detail.contains("todos"),
        "refusal detail {:?} does not say which table is missing",
        refusal.detail
    );

    let mut wrong_version = snapshot_of_a_populated_board().await;
    wrong_version.format_version = 99;
    let refusal = restore(&store, &wrong_version)
        .await
        .unwrap_err()
        .into_refusal();
    assert!(
        refusal.detail.contains("99"),
        "refusal detail {:?} does not say which version it found",
        refusal.detail
    );
}

/// The completeness check counts tables rather than trusting the file's own
/// claim about itself, so a snapshot that lists ten extracts but repeats one is
/// refused too.
#[tokio::test]
async fn a_snapshot_that_repeats_a_table_is_refused() {
    let mut snapshot = snapshot_of_a_populated_board().await;
    snapshot.duplicate_extract_for_test(SharedTable::Tasks);
    assert_eq!(snapshot.extracts().len(), SHARED_TABLE_COUNT + 1);
    let store = super::store_for(&snapshot);

    let refusal = restore(&store, &snapshot).await.unwrap_err().into_refusal();

    assert_eq!(refusal.reason, RefusalReason::Incomplete);
    assert_store_untouched(&store).await;
}

pub(super) async fn assert_store_untouched(store: &MemoryStore) {
    for table in SharedTable::ALL {
        assert!(
            store.rows(table).await.unwrap().is_empty(),
            "{} was written to despite the refusal",
            table.name()
        );
        if table.generates_ids() {
            assert_eq!(
                store.next_generated_id(table),
                1,
                "{}'s counter was burned despite the refusal",
                table.name()
            );
        }
    }
}

/// A ceiling wildly out of proportion to the rows claiming it is treated as a
/// corrupt snapshot rather than a large board.
///
/// The burn is O(ceiling), not O(rows), and the ceiling comes out of a file an
/// operator may have hand-edited during an incident. One extra digit turns a
/// four-thousand-iteration loop into a four-billion-iteration one inside a
/// single open reducer transaction.
#[tokio::test]
async fn an_absurd_id_is_refused_rather_than_burned_towards() {
    let mut snapshot = snapshot_of_a_populated_board().await;
    snapshot
        .extracts_mut()
        .iter_mut()
        .find(|e| e.table == SharedTable::WorkPackages)
        .unwrap()
        .rows[0]
        .insert("id".into(), serde_json::json!(999_999_999_999_i64));
    let store = super::store_for(&snapshot);

    let refusal = restore(&store, &snapshot).await.unwrap_err().into_refusal();

    assert_eq!(refusal.reason, RefusalReason::Incomplete);
    assert!(
        refusal.detail.contains("999999999999"),
        "refusal does not name the id it balked at: {}",
        refusal.detail
    );
    assert_store_untouched(&store).await;
}

/// The real board's own proportions must not trip the bound. A guard that
/// refuses ordinary data is worse than no guard.
#[tokio::test]
async fn an_ordinary_board_is_not_mistaken_for_a_corrupt_one() {
    let snapshot = snapshot_of_a_populated_board().await;
    let store = super::store_for(&snapshot);

    restore(&store, &snapshot).await.unwrap();
}

/// A row whose id is not an integer claims no counter position, so the burn
/// would stop short of it: refused with the rest, before the burn.
#[tokio::test]
async fn a_row_without_an_integer_id_is_refused_before_the_burn() {
    use serde_json::json;
    let snapshot = crate::spacetime::Snapshot::new(
        SharedTable::ALL
            .iter()
            .copied()
            .map(|table| {
                let rows = match table {
                    SharedTable::WorkPackages => {
                        vec![vec![("id", json!(5))], vec![("id", json!("9000"))]]
                    }
                    _ => vec![],
                };
                super::module_extract(table, &rows)
            })
            .collect(),
    );
    let store = super::store_for(&snapshot);

    let refusal = restore(&store, &snapshot).await.unwrap_err().into_refusal();

    assert_eq!(refusal.reason, RefusalReason::Incomplete);
    assert!(
        refusal.detail.contains("work_packages") && refusal.detail.contains("integer id"),
        "{}",
        refusal.detail
    );
    assert_store_untouched(&store).await;
}

#[tokio::test]
async fn retired_status_names_every_offending_uuid_before_the_burn() {
    use SharedTable::{Epics, Tasks};
    for tables in [&[Tasks][..], &[Epics], &[Tasks, Epics]] {
        let mut snapshot = snapshot_of_a_populated_board().await;
        let mut offenders = Vec::new();
        for &table in tables {
            for row in &mut super::extract_mut(&mut snapshot, table).rows[..2] {
                row["status"] = "archived".into();
                offenders.push(row["id"].as_str().unwrap().to_owned());
            }
        }
        let store = super::store_for(&snapshot);
        let refusal = restore(&store, &snapshot).await.unwrap_err().into_refusal();
        assert_eq!(refusal.reason, RefusalReason::ArchivedRowsPresent);
        for id in offenders {
            assert!(refusal.detail.contains(&id), "{}", refusal.detail);
        }
        assert_store_untouched(&store).await;
    }
}

#[tokio::test]
async fn missing_declared_uuids_stop_restore_and_import_before_the_burn() {
    use SharedTable::{Agents, Epics, Tasks, WorkPackageLinks};
    for (table, index, column) in [
        (Tasks, 1, "id"),
        (Epics, 1, "id"),
        (Tasks, 2, "epic_id"),
        (Epics, 0, "parent_epic_id"),
        (Agents, 0, "dispatch_session_id"),
        (WorkPackageLinks, 1, "item_id"),
    ] {
        let mut snapshot = snapshot_of_a_populated_board().await;
        let extract = super::extract_mut(&mut snapshot, table);
        assert!(extract.columns.iter().any(|name| name == column));
        extract.rows[index].remove(column).unwrap();
        assert_uuid_refusal(&snapshot, table, index + 1, column, "missing").await;
    }
}

#[tokio::test]
async fn null_and_malformed_required_uuids_stop_restore_and_import() {
    for table in [SharedTable::Tasks, SharedTable::Epics] {
        for invalid in [serde_json::Value::Null, "bad-key".into(), 42.into()] {
            let mut snapshot = snapshot_of_a_populated_board().await;
            let extract = super::extract_mut(&mut snapshot, table);
            extract.rows[1]["id"] = invalid;
            assert_uuid_refusal(&snapshot, table, 2, "id", "UUIDv7").await;
        }
    }
}

async fn assert_uuid_refusal(
    snapshot: &crate::spacetime::Snapshot,
    table: SharedTable,
    row: usize,
    column: &str,
    problem: &str,
) {
    let store = super::store_for(snapshot);
    let restored = restore(&store, snapshot).await.unwrap_err().into_refusal();
    assert_store_untouched(&store).await;
    let imported = crate::spacetime::import_old_store(&store, snapshot, "c0ffee")
        .await
        .unwrap_err()
        .into_refusal();
    assert_store_untouched(&store).await;
    assert_eq!(store.agent_backfills(), 0);
    for refusal in [restored, imported] {
        assert_eq!(refusal.reason, RefusalReason::Incomplete);
        for part in [table.name(), &format!("row {row}"), column, problem] {
            assert!(refusal.detail.contains(part), "{}", refusal.detail);
        }
    }
}
