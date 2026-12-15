//! An ongoing epic (`core.allium: Epic.ongoing`; `epics.allium:
//! RecalculateEpicStatus`, `UpdateEpicViaMcp`; `orchestrators.allium:
//! OngoingEpicAsksForTheNextStep`), run against the in-memory store.

use crate::common::*;
use dispatch_spacetime_module::*;
#[allow(unused_imports)]
use spacetimedb::Table;

fn ongoing_patch(ongoing: bool) -> EpicPatch {
    EpicPatch {
        ongoing: Some(ongoing),
        ..EpicPatch::default()
    }
}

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

/// An ongoing epic whose switch is on, with one running task.
fn resolve(store: &Store, item: i64) {
    store
        .call("alice", |ctx| resolve_waiting_item(ctx, item))
        .expect("resolve");
}

fn orchestrated_ongoing(store: &Store) -> (u128, u128) {
    let epic = store.create_epic("alice", "Hexed");
    patch(store, epic, ongoing_patch(true));
    switch_on(store, epic);
    let task = store.create("alice", epic_task("make the repo", epic, "running"));
    (epic, task)
}

#[test]
fn the_feed_supplies_the_next_work_even_after_a_manual_close() {
    let store = Store::new();
    let (epic, task) = orchestrated_ongoing(&store);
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
    patch(&store, epic, ongoing_patch(false));
    assert_eq!(store.epic(epic).status, "done");

    let next = store.create("alice", epic_task("next", epic, "running"));
    assert_eq!(store.epic(epic).status, "backlog");
    finish(&store, next);
    assert_eq!(store.epic(epic).status, "backlog");
    assert!(open_items(&store, epic).is_empty());
}

#[test]
fn an_ongoing_epic_stays_open_when_its_tasks_run_out() {
    let store = Store::new();
    let epic = store.create_epic("alice", "E");
    patch(&store, epic, ongoing_patch(true));
    let task = store.create("alice", epic_task("t", epic, "running"));

    finish(&store, task);

    assert!(store.epic(epic).ongoing);
    assert_eq!(store.epic(epic).status, "backlog");
    assert!(open_items(&store, epic).is_empty(), "no orchestrator, no item");
}

#[test]
fn an_orchestrated_ongoing_epic_asks_for_the_next_step() {
    let store = Store::new();
    let (epic, task) = orchestrated_ongoing(&store);
    assert!(open_items(&store, epic).is_empty(), "work is open");

    finish(&store, task);

    assert_eq!(store.epic(epic).status, "backlog");
    let items = open_items(&store, epic);
    assert_eq!(items.len(), 1, "{items:?}");
    let item = &items[0];
    assert_eq!(item.task_id, 0, "an epic-wide item");
    assert!(
        item.about.contains(&format!("epic {epic} (Hexed) is ongoing")),
        "{}",
        item.about
    );
    let options = item.options.clone().expect("the ask carries options");
    assert_eq!(options.len(), 3);
    assert_eq!(options.iter().filter(|o| o.recommended).count(), 1);
    assert_eq!(store.epic(epic).next_step_item_id, item.id);
    let passed_on = store
        .db()
        .orchestrator_log()
        .iter()
        .filter(|e| e.epic_id == epic && e.kind == "passed_on")
        .count();
    assert_eq!(passed_on, 1);
}

#[test]
fn an_open_ask_is_not_raised_again() {
    let store = Store::new();
    let (epic, task) = orchestrated_ongoing(&store);
    finish(&store, task);
    let next = store.create("alice", epic_task("next", epic, "running"));
    finish(&store, next);

    assert_eq!(open_items(&store, epic).len(), 1);
}

#[test]
fn a_resolved_ask_comes_back_when_the_tasks_run_out_again() {
    let store = Store::new();
    let (epic, task) = orchestrated_ongoing(&store);
    finish(&store, task);
    let first = open_items(&store, epic)[0].id;
    resolve(&store, first);
    assert!(open_items(&store, epic).is_empty());

    let next = store.create("alice", epic_task("next", epic, "running"));
    finish(&store, next);

    assert_eq!(open_items(&store, epic).len(), 1);
}

#[test]
fn an_ongoing_sub_epic_asks_through_its_covering_epic() {
    let store = Store::new();
    let root = store.create_epic("alice", "Root");
    switch_on(&store, root);
    let sub = store.create_sub_epic("alice", root);
    patch(&store, sub, ongoing_patch(true));
    let task = store.create("alice", epic_task("t", sub, "running"));

    finish(&store, task);

    assert_eq!(store.epic(sub).status, "backlog");
    assert_eq!(store.epic(root).status, "backlog", "an open child holds it");
    let items = open_items(&store, root);
    assert_eq!(items.len(), 1);
    assert!(items[0].about.contains(&format!("epic {sub} (")));
    assert!(open_items(&store, sub).is_empty());
}

#[test]
fn clearing_the_flag_finishes_an_epic_whose_tasks_are_done() {
    let store = Store::new();
    let (epic, task) = orchestrated_ongoing(&store);
    finish(&store, task);

    patch(&store, epic, ongoing_patch(false));

    let row = store.epic(epic);
    assert!(!row.ongoing);
    assert_eq!(row.status, "done");
    assert!(!row.completed_at.is_empty());
}

#[test]
fn setting_the_flag_reopens_a_done_epic_and_asks() {
    let store = Store::new();
    let epic = store.create_epic("alice", "Hexed");
    switch_on(&store, epic);
    let task = store.create("alice", epic_task("make the repo", epic, "running"));
    finish(&store, task);
    assert_eq!(store.epic(epic).status, "done");
    assert!(open_items(&store, epic).is_empty());

    patch(&store, epic, ongoing_patch(true));

    assert_eq!(store.epic(epic).status, "backlog");
    assert_eq!(open_items(&store, epic).len(), 1);
}

#[test]
fn setting_the_flag_it_already_has_changes_nothing() {
    let store = Store::new();
    let (epic, task) = orchestrated_ongoing(&store);
    finish(&store, task);
    let first = open_items(&store, epic)[0].id;
    resolve(&store, first);

    patch(&store, epic, ongoing_patch(true));

    assert!(open_items(&store, epic).is_empty());
}

#[test]
fn a_hand_close_of_an_ongoing_epic_stands() {
    let store = Store::new();
    let (epic, task) = orchestrated_ongoing(&store);
    finish(&store, task);

    patch(&store, epic, epic_status_patch("done"));
    assert_eq!(store.epic(epic).status, "done");
    // A done child changing again recalculates the epic; it stays done.
    let late = store.create("alice", epic_task("late", epic, "done"));
    assert_ne!(late, 0);

    assert_eq!(store.epic(epic).status, "done");
    assert!(store.epic(epic).ongoing, "the flag is kept");
}

#[test]
fn a_recalculation_that_finds_the_tasks_still_done_does_not_ask_again() {
    let store = Store::new();
    let (epic, task) = orchestrated_ongoing(&store);
    finish(&store, task);
    resolve(&store, open_items(&store, epic)[0].id);

    let done = store.create("alice", epic_task("already done", epic, "done"));
    store
        .call("alice", |ctx| delete_task(ctx, done))
        .expect("delete_task");

    assert!(open_items(&store, epic).is_empty());
}

#[test]
fn two_ongoing_sub_epics_each_ask() {
    let store = Store::new();
    let root = store.create_epic("alice", "Root");
    switch_on(&store, root);
    let mut tasks = vec![];
    for _ in 0..2 {
        let sub = store.create_sub_epic("alice", root);
        patch(&store, sub, ongoing_patch(true));
        tasks.push(store.create("alice", epic_task("t", sub, "running")));
    }
    for t in tasks {
        finish(&store, t);
    }

    assert_eq!(open_items(&store, root).len(), 2);
}

#[test]
fn clearing_the_flag_resolves_the_open_ask() {
    let store = Store::new();
    let (epic, task) = orchestrated_ongoing(&store);
    finish(&store, task);

    patch(&store, epic, ongoing_patch(false));

    assert!(open_items(&store, epic).is_empty());
    assert_eq!(store.epic(epic).next_step_item_id, 0);
}

#[test]
fn a_hand_close_resolves_the_open_ask() {
    let store = Store::new();
    let (epic, task) = orchestrated_ongoing(&store);
    finish(&store, task);

    patch(&store, epic, epic_status_patch("done"));

    assert!(open_items(&store, epic).is_empty());
    assert_eq!(store.epic(epic).next_step_item_id, 0);
}

#[test]
fn a_new_open_task_resolves_the_ask() {
    let store = Store::new();
    let (epic, task) = orchestrated_ongoing(&store);
    finish(&store, task);

    store.create("alice", epic_task("next", epic, "backlog"));

    assert!(open_items(&store, epic).is_empty());
    assert_eq!(store.epic(epic).next_step_item_id, 0);
}
