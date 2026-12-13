//! Batch sub-status, phoenix respawn and host registration, run against the
//! in-memory store. Twins of `tests/spacetime_module/epics_and_hosts.rs`.

use crate::common::*;
use dispatch_spacetime_module::*;
#[allow(unused_imports)]
use spacetimedb::Table;

/// One call updates every task in the batch, and leaves a missing id as a
/// silent no-op rather than failing the whole call.
#[test]
fn batch_patch_sub_status_applies_the_whole_batch_in_one_call() {
    let store = Store::new();
    let epic = store.create_epic("alice", "E");
    let a = store.create("alice", epic_task("a", epic, "running"));
    let b = store.create("alice", epic_task("b", epic, "running"));

    let updates = vec![
        SubStatusUpdate {
            task_id: a,
            sub_status: "active".into(),
        },
        SubStatusUpdate {
            task_id: b,
            sub_status: "stale".into(),
        },
        SubStatusUpdate {
            task_id: 999,
            sub_status: "active".into(),
        },
    ];
    store
        .call("alice", |ctx| {
            batch_patch_sub_status(ctx, updates, "operator".to_string())
        })
        .expect("a missing id must not fail the batch");

    assert_eq!(store.task(a).sub_status, "active");
    assert_eq!(store.task(b).sub_status, "stale");
}

