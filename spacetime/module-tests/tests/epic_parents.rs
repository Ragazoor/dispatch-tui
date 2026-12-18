//! `core.allium: EveryParentEpicExists`: no write leaves an epic naming a
//! parent the store does not hold.

use crate::common::*;
use dispatch_spacetime_module::*;
#[allow(unused_imports)]
use spacetimedb::Table;

const MISSING: u128 = 9_999;

fn assert_no_dangling_parent(store: &Store) {
    let ids: std::collections::HashSet<u128> = store.db().epics().iter().map(|e| e.id).collect();
    let dangling: Vec<(u128, u128)> = store
        .db()
        .epics()
        .iter()
        .filter(|e| e.parent_epic_id != 0 && !ids.contains(&e.parent_epic_id))
        .map(|e| (e.id, e.parent_epic_id))
        .collect();
    assert!(
        dangling.is_empty(),
        "epics naming a missing parent: {dangling:?}"
    );
}

fn reparent(parent: u128) -> EpicPatch {
    EpicPatch {
        parent_epic_id: Some(parent),
        ..EpicPatch::default()
    }
}

#[test]
fn a_create_under_a_missing_parent_writes_nothing() {
    let store = Store::new();
    let row = Epic {
        title: "orphan".into(),
        parent_epic_id: MISSING,
        ..blank_epic()
    };
    assert!(store.call("alice", |ctx| create_epic(ctx, row)).is_err());
    assert_eq!(store.db().epics().iter().count(), 0);
}

#[test]
fn a_reparent_to_a_missing_epic_is_refused_on_both_patch_paths() {
    let store = Store::new();
    let epic = store.create_epic("alice", "E");
    assert!(store
        .call("alice", |ctx| patch_epic(ctx, epic, reparent(MISSING)))
        .is_err());
    assert!(store
        .call("alice", |ctx| update_epic(ctx, epic, reparent(MISSING)))
        .is_err());
    assert_eq!(store.epic(epic).parent_epic_id, 0);
}

#[test]
fn deleting_a_parent_takes_its_whole_subtree() {
    let store = Store::new();
    let root = store.create_epic("alice", "root");
    let child = store.create_sub_epic("alice", root);
    store.create_sub_epic("alice", child);
    let other = store.create_epic("alice", "other");

    store
        .call("alice", |ctx| delete_epic(ctx, root, vec![]))
        .expect("delete_epic");

    assert_no_dangling_parent(&store);
    let left: Vec<u128> = store.db().epics().iter().map(|e| e.id).collect();
    assert_eq!(left, vec![other]);
}

#[test]
fn a_batch_deleting_a_parent_alone_takes_its_children() {
    let store = Store::new();
    let root = store.create_epic("alice", "root");
    let child = store.create_sub_epic("alice", root);
    store.create_sub_epic("alice", child);

    store
        .call("alice", |ctx| batch_delete(ctx, vec![], vec![root], vec![]))
        .expect("batch_delete");

    assert_no_dangling_parent(&store);
    assert_eq!(store.db().epics().iter().count(), 0);
}

#[test]
fn a_batch_naming_a_parent_and_its_child_leaves_no_child_behind() {
    let store = Store::new();
    let root = store.create_epic("alice", "root");
    let child = store.create_sub_epic("alice", root);
    let grandchild = store.create_sub_epic("alice", child);
    let sibling = store.create_sub_epic("alice", root);

    store
        .call("alice", |ctx| {
            batch_delete(ctx, vec![], vec![grandchild, root, child], vec![])
        })
        .expect("batch_delete");

    assert_no_dangling_parent(&store);
    assert!(store.db().epics().id().find(sibling).is_none());
    assert_eq!(store.db().epics().iter().count(), 0);
}

#[test]
fn deleting_a_middle_epic_leaves_its_parent_and_takes_its_children() {
    let store = Store::new();
    let root = store.create_epic("alice", "root");
    let child = store.create_sub_epic("alice", root);
    store.create_sub_epic("alice", child);

    store
        .call("alice", |ctx| delete_epic(ctx, child, vec![]))
        .expect("delete_epic");

    assert_no_dangling_parent(&store);
    let left: Vec<u128> = store.db().epics().iter().map(|e| e.id).collect();
    assert_eq!(left, vec![root]);
}

#[test]
fn stale_delete_targets_protect_live_agents_and_the_rest_of_the_batch() {
    for batch in [false, true] {
        let store = Store::new();
        let root = store.create_epic("alice", "root");
        let child = store.create_sub_epic("alice", root);
        let id = store.create("alice", epic_task("Live task", child, "backlog"));
        dispatch_to_running(&store, id);
        let other = store.create_epic("alice", "other");
        let plain = store.create("alice", epic_task("Plain", other, "done"));
        let agent = store.db().agents().iter().find(|a| a.task_id == id).unwrap();
        let target = DeleteTarget {
            id,
            repo_path: "/repo".into(),
            worktree: format!("/wt/{id}-t"),
            tmux_window: held_window(&store, id),
        };
        let delete = |mut targets: Vec<DeleteTarget>| {
            if batch {
                targets.push(DeleteTarget {
                    id: plain, repo_path: "/repo".into(), worktree: String::new(), tmux_window: String::new(),
                });
                store.call("alice", |ctx| batch_delete(ctx, vec![plain], vec![root], targets))
            } else {
                store.call("alice", |ctx| delete_epic(ctx, root, targets))
            }
        };
        for stale in [
            vec![],
            vec![DeleteTarget { repo_path: "/old".into(), ..target.clone() }],
            vec![DeleteTarget { worktree: "/old".into(), ..target.clone() }],
            vec![DeleteTarget { tmux_window: String::new(), ..target.clone() }],
            vec![target.clone(), target.clone()],
        ] {
            let why = delete(stale).unwrap_err();
            assert!(why.contains("Live task") && why.contains(&agent.name), "{why}");
            assert_eq!(held_window(&store, id), target.tmux_window);
            assert_eq!(store.task(plain).status, "done");
            assert_eq!(store.task(id).worktree, target.worktree);
        }
        delete(vec![target]).unwrap();
        assert!(store.db().tasks().id().find(id).is_none());
        assert_eq!(store.db().tasks().id().find(plain).is_none(), batch);
    }
}
