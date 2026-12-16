//! Explicit completion across the whole subtree.
use crate::common::*;
use dispatch_spacetime_module::*;

fn patch(store: &Store, epic: u128, p: EpicPatch) {
    store
        .call("alice", |ctx| patch_epic(ctx, epic, p))
        .expect("patch_epic");
}

fn switch_on(store: &Store, epic: u128) {
    store
        .call("alice", |ctx| switch_orchestrator_on(ctx, epic, None, None))
        .expect("switch on");
}

fn finish(store: &Store, task: u128) {
    store
        .call("alice", |ctx| {
            patch_task(ctx, task, status_patch("done"), "operator".to_string())
        })
        .expect("patch_task");
}

fn open_items(store: &Store, epic: u128) -> Vec<WaitingItem> {
    store
        .db()
        .waiting_items()
        .epic_id()
        .filter(epic)
        .filter(|i| i.resolved_at.is_empty())
        .collect()
}

fn orchestrated(store: &Store) -> (u128, u128) {
    let epic = store.create_epic("alice", "Hexed");
    switch_on(store, epic);
    let task = store.create("alice", epic_task("make the repo", epic, "running"));
    (epic, task)
}

#[test]
fn the_feed_supplies_the_next_work_even_after_a_manual_close() {
    let store = Store::new();
    let (epic, task) = orchestrated(&store);
    finish(&store, task);
    patch(&store, epic, epic_status_patch("done"));

    let command = |cmd: &str| EpicPatch {
        feed_command: Some(cmd.into()),
        ..EpicPatch::default()
    };
    patch(&store, epic, command("scan"));
    assert_eq!(store.epic(epic).status, "backlog");
    assert!(open_items(&store, epic).is_empty());

    patch(&store, epic, epic_status_patch("done"));
    patch(&store, epic, command("another scan"));
    assert_eq!(store.epic(epic).status, "done");

    let next = store.create("alice", epic_task("next", epic, "running"));
    assert_eq!(store.epic(epic).status, "backlog");
    finish(&store, next);
    assert_eq!(store.epic(epic).status, "backlog");
    assert!(open_items(&store, epic).is_empty());
}

// obligation: rule-success.RecalculateEpicStatus
#[test]
fn finishing_a_nested_task_leaves_every_epic_open_and_quiet() {
    let store = Store::new();
    let parent = store.create_epic("alice", "Root");
    switch_on(&store, parent);
    let child = store.create_sub_epic("alice", parent);
    // obligation: rule-failure.ReopeningCancelsTheClosingRun.1
    patch(&store, child, epic_status_patch("running"));
    let task = store.create("alice", epic_task("task", child, "running"));
    finish(&store, task);
    for id in [child, parent] {
        assert_eq!(store.epic(id).status, "backlog");
        assert!(store.epic(id).completed_at.is_empty());
        assert!(open_items(&store, id).is_empty());
    }
    patch(&store, parent, epic_status_patch("done"));
    let stamp = store.epic(parent).completed_at;
    store.create("alice", epic_task("history", child, "done"));
    assert_eq!(store.epic(parent).status, "done");
    assert_eq!(store.epic(parent).completed_at, stamp);
    store
        .call("alice", |ctx| {
            patch_task(ctx, task, status_patch("backlog"), "operator".into())
        })
        .unwrap();
    assert_eq!(store.epic(parent).status, "backlog");
}

// obligation: rule-failure.RecalculateEpicStatus.1
#[test]
fn a_recalculation_stops_at_the_depth_bound() {
    let store = Store::new();
    let root = store.create_epic("alice", "Root");
    let mut leaf = root;
    for _ in 0..64 {
        leaf = store.create_sub_epic("alice", leaf);
    }
    patch(&store, root, epic_status_patch("done"));
    patch(&store, leaf, epic_status_patch("done"));
    store.create("alice", epic_task("next", leaf, "backlog"));
    assert_eq!(store.epic(leaf).status, "backlog");
    assert_eq!(store.epic(root).status, "done");
}

#[test]
fn an_ephemeral_parent_needs_at_least_one_child_and_all_children_done() {
    let store = Store::new();
    let root = store.create_epic("alice", "Root");
    let enable = || EpicPatch {
        ephemeral: Some(true),
        ..EpicPatch::default()
    };
    patch(&store, root, enable());
    assert_eq!(store.epic(root).status, "backlog");
    let child = store.create_sub_epic("alice", root);
    let task = store.create("alice", epic_task("next", child, "backlog"));
    finish(&store, task);
    assert_eq!(store.epic(root).status, "backlog");
    patch(&store, child, enable());
    for id in [child, root] {
        assert_eq!(store.epic(id).status, "done");
        assert!(!store.epic(id).completed_at.is_empty());
    }
    store.create("alice", epic_task("another", child, "backlog"));
    for id in [child, root] {
        assert_eq!(store.epic(id).status, "backlog");
    }
}
