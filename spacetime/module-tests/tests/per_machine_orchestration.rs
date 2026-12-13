//! Orchestration is per machine (`orchestrators.allium`, O20;
//! `core.allium: EpicOrchestration`, `OneOrchestrationPerEpicAndHost`,
//! `OneOrchestratorOnAPath`, `EpicNote`; `SwitchOrchestratorOn`,
//! `ChangeOrchestratorSettings`, `SwitchOrchestratorOff`,
//! `TaskEnteringReviewIsLogged`, `WriteEpicNote`,
//! `SwitchesMoveToTheirMachines`; `epics.allium:
//! ReparentingKeepsOneOrchestratorOnAPath`, `DeleteEpic`), run against the
//! in-memory store.

use crate::common::*;
use dispatch_spacetime_module::*;
#[allow(unused_imports)]
use spacetimedb::Table;

const A: &str = "host-a";
const B: &str = "host-b";

fn hosts(store: &Store) {
    store.register_host_for(A, "alice");
    store.register_host_for(B, "alice");
}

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
    if !host.trim().is_empty() {
        store.ensure_host_for(host, "alice");
    }
    store.call("alice", |ctx| {
        switch_orchestrator_on(ctx, epic, host.to_string(), rule.map(str::to_string), max)
    })
}

fn off(store: &Store, epic: i64, host: &str) -> Result<(), String> {
    store.ensure_host_for(host, "alice");
    store.call("alice", |ctx| switch_orchestrator_off(ctx, epic, host.to_string()))
}

fn switch(store: &Store, epic: i64, host: &str) -> Option<HostOrchestration> {
    store
        .db()
        .host_orchestrations()
        .epic_id()
        .filter(epic)
        .find(|o| o.host == host)
}

fn ensure(store: &Store, epic: i64, host: &str) -> Orchestrator {
    store
        .call("alice", |ctx| ensure_orchestrator(ctx, epic, host.to_string()))
        .expect("ensure");
    store
        .db()
        .orchestrators()
        .epic_id()
        .filter(epic)
        .find(|o| o.host == host)
        .expect("the orchestrator")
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

fn open_items_on(store: &Store, epic: i64, host: &str) -> usize {
    store
        .db()
        .waiting_items()
        .epic_id()
        .filter(epic)
        .filter(|i| i.host == host && i.resolved_at.is_empty())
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
fn each_machine_switches_the_same_epic_on_with_its_own_settings() {
    let store = Store::new();
    let epic = store.create_epic("alice", "E");

    on_with(&store, epic, A, Some("everything"), Some(5)).expect("on for A");
    on(&store, epic, B).expect("on for B");

    let a = switch(&store, epic, A).expect("A's switch");
    let b = switch(&store, epic, B).expect("B's switch");
    assert_eq!((a.start_rule.as_str(), a.max_parallel), ("everything", 5));
    assert_eq!((b.start_rule.as_str(), b.max_parallel), ("marked_only", 0));
    assert_eq!(
        on(&store, epic, A).unwrap_err(),
        format!("epic {epic} already has an orchestrator")
    );
}

#[test]
fn a_switch_names_its_machine() {
    let store = Store::new();
    let epic = store.create_epic("alice", "E");

    assert_eq!(
        on(&store, epic, " ").unwrap_err(),
        "an orchestrator runs on a named host"
    );
    assert!(switch(&store, epic, " ").is_none());
}

#[test]
fn changing_the_settings_changes_only_this_machines_switch() {
    let store = Store::new();
    let epic = store.create_epic("alice", "E");
    on(&store, epic, A).expect("on for A");
    on(&store, epic, B).expect("on for B");

    store
        .call("alice", |ctx| {
            change_orchestrator_settings(ctx, epic, A.to_string(), Some("everything".into()), Some(2))
        })
        .expect("change A");

    assert_eq!(switch(&store, epic, A).unwrap().start_rule, "everything");
    assert_eq!(switch(&store, epic, B).unwrap().start_rule, "marked_only");
    assert_eq!(switch(&store, epic, B).unwrap().max_parallel, 0);
}

#[test]
fn one_orchestrator_on_a_path_holds_per_machine() {
    let store = Store::new();
    let parent = store.create_epic("alice", "Parent");
    let child = store.create_sub_epic("alice", parent);
    on(&store, parent, A).expect("A on the parent");

    on(&store, child, B).expect("B may orchestrate the child");
    assert!(on(&store, child, A)
        .unwrap_err()
        .ends_with("above this one has an orchestrator"));
    assert!(on(&store, parent, B)
        .unwrap_err()
        .ends_with("below this one has an orchestrator"));
}

#[test]
fn switching_off_ends_only_this_machines_orchestrator_and_items() {
    let store = Store::new();
    hosts(&store);
    let epic = store.create_epic("alice", "E");
    on(&store, epic, A).expect("on for A");
    on(&store, epic, B).expect("on for B");
    let on_a = ensure(&store, epic, A);
    let on_b = ensure(&store, epic, B);
    raise(&store, &on_a.name);
    raise(&store, &on_b.name);

    off(&store, epic, A).expect("off for A");

    assert!(switch(&store, epic, A).is_none());
    assert!(switch(&store, epic, B).is_some(), "B's switch stays");
    assert!(store.db().orchestrators().id().find(on_a.id).is_none());
    assert!(store.db().orchestrators().id().find(on_b.id).is_some());
    assert_eq!(open_items_on(&store, epic, A), 0);
    assert_eq!(open_items_on(&store, epic, B), 1, "B's item stays open");
    assert_eq!(
        off(&store, epic, A).unwrap_err(),
        format!("epic {epic} has no orchestrator")
    );
}

#[test]
fn a_machine_runs_an_orchestrator_only_for_its_own_switch() {
    let store = Store::new();
    hosts(&store);
    let epic = store.create_epic("alice", "E");
    on(&store, epic, A).expect("on for A");

    let refused = store.call("alice", |ctx| ensure_orchestrator(ctx, epic, B.to_string()));

    assert_eq!(refused.unwrap_err(), format!("epic {epic} has no orchestrator"));
}

#[test]
fn reparenting_switches_off_only_the_machines_that_orchestrate_above() {
    let store = Store::new();
    let top = store.create_epic("alice", "Top");
    let moved = store.create_epic("alice", "Moved");
    on(&store, top, A).expect("A on top");
    on(&store, moved, A).expect("A on moved");
    on(&store, moved, B).expect("B on moved");

    reparent(&store, moved, top);

    assert!(switch(&store, moved, A).is_none(), "A covers it from above now");
    assert!(switch(&store, moved, B).is_some(), "nothing above on B");
    assert!(switch(&store, top, A).is_some());
}

#[test]
fn deleting_an_epic_switches_it_off_on_every_machine() {
    let store = Store::new();
    let epic = store.create_epic("alice", "E");
    on(&store, epic, A).expect("on for A");
    on(&store, epic, B).expect("on for B");

    store
        .call("alice", |ctx| delete_epic(ctx, epic))
        .expect("delete");

    assert!(switch(&store, epic, A).is_none());
    assert!(switch(&store, epic, B).is_none());
}

#[test]
fn an_orchestrators_note_names_its_machine() {
    let store = Store::new();
    hosts(&store);
    let epic = store.create_epic("alice", "E");
    on(&store, epic, A).expect("on for A");
    on(&store, epic, B).expect("on for B");
    let on_a = ensure(&store, epic, A);
    let on_b = ensure(&store, epic, B);
    store
        .call("alice", |ctx| write_epic_note(ctx, on_a.name.clone(), "A's fact".into()))
        .expect("note");
    let note = store.db().epic_notes().epic_id().filter(epic).next().expect("the note");

    assert_eq!(note.host, A);
    let refused = store.call("alice", |ctx| {
        change_epic_note(ctx, on_b.name.clone(), note.id, None, Some(true))
    });
    assert!(refused.is_err(), "B's orchestrator does not touch A's note");
}

#[test]
fn entering_review_is_logged_on_each_machine_that_may_handle_the_task() {
    let store = Store::new();
    hosts(&store);
    let parent = store.create_epic("alice", "Parent");
    let child = store.create_sub_epic("alice", parent);
    let held = store.create("alice", epic_task("held", child, "backlog"));
    let free = store.create("alice", epic_task("free", child, "backlog"));
    on(&store, parent, A).expect("A on the parent");
    on(&store, child, B).expect("B on the child");
    dispatch_to_running(&store, held, B);

    for task in [held, free] {
        store
            .call("alice", |ctx| {
                patch_task(ctx, task, status_patch("review"), "operator".to_string())
            })
            .expect("to review");
    }

    let reviews: Vec<(i64, i64, String)> = store
        .db()
        .orchestrator_log()
        .iter()
        .filter(|e| e.kind == "review")
        .map(|e| (e.task_id, e.epic_id, e.host))
        .collect();
    let mut reviews = reviews;
    reviews.sort();
    let mut expected = vec![
        (held, child, B.to_string()),
        (free, parent, A.to_string()),
        (free, child, B.to_string()),
    ];
    expected.sort();
    assert_eq!(reviews, expected);
}

#[test]
fn the_shared_switches_move_to_the_machines_that_ran_them() {
    let store = Store::new();
    hosts(&store);
    let ran = store.create_epic("alice", "Ran on A");
    let never_ran = store.create_epic("alice", "Never ran");
    let db = store.db();
    for epic in [ran, never_ran] {
        db.epic_orchestrations().insert(EpicOrchestration {
            epic_id: epic,
            start_rule: "everything".into(),
            max_parallel: 4,
            switched_on_at: "2026-12-01 10:00:00.000".into(),
        });
    }
    db.orchestrators().insert(Orchestrator {
        id: 0,
        epic_id: ran,
        host: A.into(),
        name: "leena".into(),
        tmux_window: String::new(),
        started_at: String::new(),
        restarted_once: false,
        session_died: false,
        last_turn_at: String::new(),
        board_restarted: false,
    });
    for epic in [ran, never_ran] {
        db.epic_notes().insert(EpicNote {
            id: 0,
            epic_id: epic,
            text: "a fact".into(),
            done: true,
            written_at: "2026-12-02 10:00:00.000".into(),
            host: String::new(),
        });
    }

    store
        .call_as_scheduler(|ctx| {
            move_switches_to_machines(ctx);
            Ok(())
        })
        .expect("migrate");

    let a = switch(&store, ran, A).expect("A's switch");
    assert_eq!((a.start_rule.as_str(), a.max_parallel), ("everything", 4));
    assert_eq!(a.switched_on_at, "2026-12-01 10:00:00.000");
    assert!(switch(&store, ran, B).is_none(), "B never ran it");
    assert!(switch(&store, never_ran, A).is_some());
    assert!(switch(&store, never_ran, B).is_some());
    assert_eq!(db.epic_orchestrations().iter().count(), 0, "the shared rows go");

    let mut notes: Vec<(i64, String, bool)> = db
        .epic_notes()
        .iter()
        .map(|n| (n.epic_id, n.host, n.done))
        .collect();
    notes.sort();
    let mut expected = vec![
        (ran, A.to_string(), true),
        (never_ran, A.to_string(), true),
        (never_ran, B.to_string(), true),
    ];
    expected.sort();
    assert_eq!(notes, expected);
}

#[test]
fn only_the_hosts_owner_turns_its_switch() {
    let store = Store::new();
    let epic = store.create_epic("alice", "E");
    store.register_host_for(B, "bob");

    assert_eq!(
        on(&store, epic, B).unwrap_err(),
        format!("host {B} belongs to {}, so {} may not act for it", identity_of("bob"), identity_of("alice"))
    );
    store
        .call("bob", |ctx| switch_orchestrator_on(ctx, epic, B.to_string(), None, None))
        .expect("bob's own switch");
    assert!(off(&store, epic, B).is_err());
    let change = SwitchChange {
        kind: "off".into(),
        start_rule: None,
        max_parallel: None,
        host: B.into(),
    };
    assert!(store
        .call("alice", |ctx| edit_epic(ctx, epic, EpicPatch::default(), None, Some(change)))
        .is_err());
    assert!(switch(&store, epic, B).is_some());
}
