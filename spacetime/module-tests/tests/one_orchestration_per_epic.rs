//! One orchestrator switch and one orchestrator per epic, whatever host a
//! call or a row names (`orchestrators.allium`, O3, O4, O11;
//! `core.allium: OneOrchestrationPerEpic`, `OneOrchestratorPerEpic`,
//! `OneOrchestratorOnAPath`; `SwitchOrchestratorOn`,
//! `ChangeOrchestratorSettings`, `SwitchOrchestratorOff`,
//! `TaskEnteringReviewIsLogged`, `ChangeEpicNote`; `epics.allium:
//! ReparentingKeepsOneOrchestratorOnAPath`, `DeleteEpic`;
//! `store-split.allium: RequestDispatch`), run against the in-memory store.

use crate::common::*;
use dispatch_spacetime_module::*;
#[allow(unused_imports)]
use spacetimedb::Table;

const A: &str = "host-a";
const B: &str = "host-b";

fn on(store: &Store, epic: i64, host: &str) -> Result<(), String> {
    on_with(store, epic, host, None, None)
}

fn on_with(
    store: &Store,
    epic: i64,
    host: &str,
    rule: Option<&str>,
    max: Option<i64>,
) -> Result<(), String> {
    store.call("alice", |ctx| {
        switch_orchestrator_on(ctx, epic, host.to_string(), rule.map(str::to_string), max)
    })
}

fn off(store: &Store, epic: i64, host: &str) -> Result<(), String> {
    store.call("alice", |ctx| switch_orchestrator_off(ctx, epic, host.to_string()))
}

fn switches(store: &Store, epic: i64) -> Vec<HostOrchestration> {
    store.db().host_orchestrations().epic_id().filter(epic).collect()
}

fn orchestrators(store: &Store, epic: i64) -> Vec<Orchestrator> {
    store.db().orchestrators().epic_id().filter(epic).collect()
}

fn ensure(store: &Store, epic: i64, host: &str) -> Result<(), String> {
    store.call("alice", |ctx| ensure_orchestrator(ctx, epic, host.to_string()))
}

fn raise(store: &Store, name: &str) {
    store
        .call("alice", |ctx| {
            raise_waiting_item(
                ctx,
                name.into(),
                0,
                "which first?".into(),
                "read the plan".into(),
                vec![
                    WaitingItemOption {
                        label: "this".into(),
                        leads_to: "this first".into(),
                        recommended: true,
                    },
                    WaitingItemOption {
                        label: "that".into(),
                        leads_to: "that first".into(),
                        recommended: false,
                    },
                ],
            )
        })
        .expect("raise");
}

fn open_items(store: &Store, epic: i64) -> usize {
    store
        .db()
        .waiting_items()
        .epic_id()
        .filter(epic)
        .filter(|i| i.resolved_at.is_empty())
        .count()
}

fn reparent(store: &Store, epic: i64, to: i64) {
    store
        .call("alice", |ctx| {
            patch_epic(
                ctx,
                epic,
                EpicPatch {
                    parent_epic_id: Some(to),
                    ..EpicPatch::default()
                },
            )
        })
        .expect("reparent");
}

#[test]
fn an_epic_has_one_switch_whatever_host_asks() {
    let store = Store::new();
    let epic = store.create_epic("alice", "E");

    on_with(&store, epic, A, Some("everything"), Some(5)).expect("on");

    assert_eq!(
        on(&store, epic, B).unwrap_err(),
        format!("epic {epic} already has an orchestrator")
    );
    let only = switches(&store, epic);
    assert_eq!(only.len(), 1);
    assert_eq!((only[0].start_rule.as_str(), only[0].max_parallel), ("everything", 5));
}

#[test]
fn a_switch_still_takes_a_named_host() {
    let store = Store::new();
    let epic = store.create_epic("alice", "E");

    assert_eq!(
        on(&store, epic, " ").unwrap_err(),
        "an orchestrator runs on a named host"
    );
    assert!(switches(&store, epic).is_empty());
}

#[test]
fn any_host_changes_the_epics_settings() {
    let store = Store::new();
    let epic = store.create_epic("alice", "E");
    on(&store, epic, A).expect("on");

    store
        .call("alice", |ctx| {
            change_orchestrator_settings(ctx, epic, B.to_string(), Some("everything".into()), Some(2))
        })
        .expect("change");

    let only = switches(&store, epic);
    assert_eq!(only.len(), 1);
    assert_eq!((only[0].start_rule.as_str(), only[0].max_parallel), ("everything", 2));
}

#[test]
fn one_orchestrator_on_a_path_holds_whatever_host_asks() {
    let store = Store::new();
    let parent = store.create_epic("alice", "Parent");
    let child = store.create_sub_epic("alice", parent);
    on(&store, parent, A).expect("on the parent");

    assert!(on(&store, child, B)
        .unwrap_err()
        .ends_with("above this one has an orchestrator"));
    off(&store, parent, A).expect("off the parent");
    on(&store, child, B).expect("on the child");
    assert!(on(&store, parent, A)
        .unwrap_err()
        .ends_with("below this one has an orchestrator"));
}

#[test]
fn an_epic_has_one_orchestrator_whatever_host_ensures_it() {
    let store = Store::new();
    let epic = store.create_epic("alice", "E");
    on(&store, epic, A).expect("on");

    ensure(&store, epic, A).expect("ensure");
    ensure(&store, epic, B).expect("ensure again");

    assert_eq!(orchestrators(&store, epic).len(), 1);
}

#[test]
fn switching_off_ends_the_orchestrator_and_every_open_item_of_the_epic() {
    let store = Store::new();
    let epic = store.create_epic("alice", "E");
    on(&store, epic, A).expect("on");
    ensure(&store, epic, A).expect("ensure");
    let orchestrator = orchestrators(&store, epic).remove(0);
    raise(&store, &orchestrator.name);
    let mut item = store
        .db()
        .waiting_items()
        .epic_id()
        .filter(epic)
        .next()
        .expect("the item");
    item.host = B.into();
    store.db().waiting_items().id().update(item);

    off(&store, epic, B).expect("off");

    assert!(switches(&store, epic).is_empty());
    assert!(orchestrators(&store, epic).is_empty());
    assert_eq!(open_items(&store, epic), 0);
}

#[test]
fn switching_off_removes_every_switch_row_an_older_store_left_on_the_epic() {
    let store = Store::new();
    let epic = store.create_epic("alice", "E");
    on(&store, epic, A).expect("on");
    let mut second = switches(&store, epic).remove(0);
    second.id = 0;
    second.host = B.into();
    store.db().host_orchestrations().insert(second);
    assert_eq!(switches(&store, epic).len(), 2);

    off(&store, epic, A).expect("off");

    assert!(switches(&store, epic).is_empty());
}

#[test]
fn any_host_starts_ends_and_restarts_the_epics_orchestrator() {
    let store = Store::new();
    let epic = store.create_epic("alice", "E");
    on(&store, epic, A).expect("on");
    ensure(&store, epic, A).expect("ensure");
    let id = orchestrators(&store, epic)[0].id;

    store
        .call("alice", |ctx| start_orchestrator_session(ctx, id, B.into(), false))
        .expect("start");
    store
        .call("alice", |ctx| end_orchestrator_session(ctx, id, B.into(), false))
        .expect("end");
    store
        .call("alice", |ctx| restart_orchestrator(ctx, id, B.into()))
        .expect("restart");
}

#[test]
fn reparenting_under_an_orchestrated_epic_switches_the_moved_subtree_off() {
    let store = Store::new();
    let top = store.create_epic("alice", "Top");
    let moved = store.create_epic("alice", "Moved");
    let free = store.create_epic("alice", "Free");
    on(&store, top, A).expect("on top");
    on(&store, moved, B).expect("on moved");
    on(&store, free, B).expect("on free");

    reparent(&store, moved, top);
    reparent(&store, free, moved);

    assert!(switches(&store, moved).is_empty(), "top covers it now");
    assert!(switches(&store, free).is_empty(), "top covers it now");
    assert_eq!(switches(&store, top).len(), 1);
}

#[test]
fn reparenting_under_an_unorchestrated_epic_keeps_the_switch() {
    let store = Store::new();
    let top = store.create_epic("alice", "Top");
    let moved = store.create_epic("alice", "Moved");
    on(&store, moved, A).expect("on moved");

    reparent(&store, moved, top);

    assert_eq!(switches(&store, moved).len(), 1);
}

#[test]
fn deleting_an_epic_switches_it_off() {
    let store = Store::new();
    let epic = store.create_epic("alice", "E");
    on(&store, epic, A).expect("on");

    store
        .call("alice", |ctx| delete_epic(ctx, epic))
        .expect("delete");

    assert!(switches(&store, epic).is_empty());
}

#[test]
fn the_epics_orchestrator_changes_a_note_whatever_host_the_note_names() {
    let store = Store::new();
    let epic = store.create_epic("alice", "E");
    on(&store, epic, A).expect("on");
    ensure(&store, epic, A).expect("ensure");
    let name = orchestrators(&store, epic)[0].name.clone();
    let note = store.db().epic_notes().insert(EpicNote {
        id: 0,
        epic_id: epic,
        text: "a fact".into(),
        done: false,
        written_at: "2026-12-02 10:00:00.000".into(),
        host: B.into(),
    });

    store
        .call("alice", |ctx| change_epic_note(ctx, name.clone(), note.id, None, Some(true)))
        .expect("change");

    assert!(store.db().epic_notes().id().find(note.id).expect("the note").done);
}

#[test]
fn entering_review_is_logged_once_in_the_covering_switchs_log() {
    let store = Store::new();
    let parent = store.create_epic("alice", "Parent");
    let child = store.create_sub_epic("alice", parent);
    let held = store.create("alice", epic_task("held", child, "backlog"));
    let free = store.create("alice", epic_task("free", child, "backlog"));
    on(&store, parent, A).expect("on the parent");
    dispatch_to_running(&store, held, B);

    for task in [held, free] {
        store
            .call("alice", |ctx| {
                patch_task(ctx, task, status_patch("review"), "operator".to_string())
            })
            .expect("to review");
    }

    let mut reviews: Vec<(i64, i64)> = store
        .db()
        .orchestrator_log()
        .iter()
        .filter(|e| e.kind == "review")
        .map(|e| (e.task_id, e.epic_id))
        .collect();
    reviews.sort();
    let mut expected = vec![(held, parent), (free, parent)];
    expected.sort();
    assert_eq!(reviews, expected);
}

#[test]
fn the_limit_counts_running_tasks_whatever_host_runs_them() {
    let store = Store::new();
    let epic = store.create_epic("alice", "E");
    let first = store.create("alice", epic_task("first", epic, "backlog"));
    let second = store.create("alice", epic_task("second", epic, "backlog"));
    on_with(&store, epic, A, None, Some(1)).expect("on");
    dispatch_to_running(&store, first, A);

    let refused = store.call("alice", |ctx| {
        request_dispatch(
            ctx,
            second,
            B.into(),
            "user".into(),
            String::new(),
            "operator".to_string(),
        )
    });

    assert_eq!(refused.unwrap_err(), format!("epic {epic} already runs 1 of 1 tasks"));
}
