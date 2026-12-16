//! The second machine's leftovers go once, on the first connection after
//! the upgrade (`orchestrators.allium: SecondMachinesLeftoversGo`; ADR
//! 0007), run against the in-memory store.

use crate::common::*;
use dispatch_spacetime_module::*;
#[allow(unused_imports)]
use spacetimedb::Table;

const A: &str = "host-a";
const B: &str = "host-b";
const MISSING_EPIC: u128 = 12318;

fn connect(store: &Store, who: &str) {
    store
        .call(who, |ctx| {
            stamp_rules_version_on_connect(ctx);
            Ok(())
        })
        .expect("connect");
}

fn clean_up_again(store: &Store) {
    store
        .call_as_scheduler(|ctx| {
            remove_second_machines_leftovers(ctx);
            Ok(())
        })
        .expect("clean up");
}

fn task_on(store: &Store, who: &str, host: &str) -> u128 {
    store.create(
        who,
        Task {
            host: host.into(),
            ..user_task("work", who)
        },
    )
}

fn note(store: &Store, epic: u128, host: &str, text: &str) {
    store.db().epic_notes().insert(EpicNote {
        id: 0,
        epic_id: epic,
        text: text.into(),
        done: false,
        written_at: "2026-12-02 10:00:00.000".into(),
        host: host.into(),
    });
}

fn switch_on(store: &Store, epic: u128, host: &str, rule: &str, max: i64) {
    store.db().host_orchestrations().insert(HostOrchestration {
        id: 0,
        epic_id: epic,
        host: host.into(),
        start_rule: rule.into(),
        max_parallel: max,
        switched_on_at: "2026-12-01 10:00:00.000".into(),
        last_closed_at: String::new(),
        closing_pending: false,
    });
}

fn orchestrator(store: &Store, epic: u128, host: &str, name: &str) {
    store.db().orchestrators().insert(Orchestrator {
        dispatch_session_id: None, migrated_directory: String::new(),
        id: 0,
        epic_id: epic,
        host: host.into(),
        name: name.into(),
        tmux_window: String::new(),
        started_at: String::new(),
        restarted_once: false,
        session_died: false,
        last_turn_at: String::new(),
        board_restarted: false,
        restart_asked_at: String::new(),
    });
}

fn board(store: &Store, host: &str, name: &str) {
    store.db().board_orchestrators().insert(BoardOrchestrator {
        dispatch_session_id: None,
        id: 0,
        host: host.into(),
        name: name.into(),
        tmux_window: String::new(),
        started_at: String::new(),
        restarted_once: false,
        session_died: false,
        last_turn_at: String::new(),
        operator_opened: false,
        restart_asked_at: String::new(),
    });
}

fn claim(store: &Store, scope: &str, scope_id: u128, host: &str) {
    store.db().poll_owners().insert(PollOwner {
        id: 0,
        scope: scope.into(),
        scope_id,
        host: host.into(),
        claimed_at: String::new(),
    });
}

fn mark_unseen(store: &Store, who: &str, task: u128) {
    let subscriber = identity_of(who);
    store.db().unseen_tasks().insert(UnseenTask {
        id: unseen_id(&subscriber, task),
        task_id: task,
        subscriber,
    });
}

fn item(store: &Store, epic: u128, host: &str, resolved_at: &str) {
    store.db().waiting_items().insert(WaitingItem {
        id: 0,
        epic_id: epic,
        host: host.into(),
        task_id: 0,
        about: "a question".into(),
        tried: String::new(),
        recommendation: "yes".into(),
        raised_at: "2026-12-01 10:00:00.000".into(),
        resolved_at: resolved_at.into(),
        options: None,
        answered_at: String::new(),
        answer_option: 0,
        answer_text: String::new(),
        answered_by: String::new(),
        answer_rule: String::new(),
        notified_at: String::new(),
    });
}

fn sorted<T: Ord>(rows: impl Iterator<Item = T>) -> Vec<T> {
    let mut rows: Vec<T> = rows.collect();
    rows.sort();
    rows
}

fn identities(names: &[&str]) -> Vec<String> {
    sorted(names.iter().map(|n| identity_of(n)))
}

fn host_ids(store: &Store) -> Vec<String> {
    sorted(store.db().hosts().iter().map(|h| h.id))
}

fn note_hosts(store: &Store) -> Vec<(String, String)> {
    sorted(store.db().epic_notes().iter().map(|n| (n.host, n.text)))
}

fn profiles(store: &Store) -> Vec<String> {
    sorted(store.db().user_profiles().iter().map(|p| p.identity))
}

fn unseen_subscribers(store: &Store) -> Vec<String> {
    sorted(store.db().unseen_tasks().iter().map(|u| u.subscriber))
}

fn claims(store: &Store) -> Vec<(String, u128, String)> {
    sorted(store.db().poll_owners().iter().map(|c| (c.scope, c.scope_id, c.host)))
}

/// The live store on 2026-12-13: a second machine of a second identity
/// left copied notes, a claim on a deleted epic and marks of other people.
fn second_machine_store() -> (Store, u128, u128) {
    let store = Store::new();
    store.seed_host(A, "alice");
    store.seed_host(B, "bob");
    store.enrol("carol");
    let epic = store.create_epic("alice", "Orchestrated");
    let task = task_on(&store, "alice", A);
    task_on(&store, "alice", A);
    note(&store, epic, A, "a fact");
    note(&store, epic, B, "a fact");
    switch_on(&store, epic, A, "everything", 4);
    switch_on(&store, epic, B, "everything", 4);
    orchestrator(&store, epic, A, "leena");
    orchestrator(&store, epic, B, "leena-b");
    board(&store, A, "bo-a");
    board(&store, B, "bo-b");
    claim(&store, "epic", epic, A);
    claim(&store, "epic", MISSING_EPIC, B);
    claim(&store, "task", task, B);
    claim(&store, "task", 999_999, A);
    for who in ["alice", "bob", "carol"] {
        mark_unseen(&store, who, task);
    }
    (store, epic, task)
}

#[test]
fn the_second_machines_copies_and_workless_rows_go_on_the_first_connection() {
    let (store, epic, _) = second_machine_store();

    connect(&store, "alice");

    assert_eq!(host_ids(&store), vec![A.to_string()]);
    assert_eq!(note_hosts(&store), vec![(A.into(), "a fact".into())]);
    let switches: Vec<String> = store.db().host_orchestrations().iter().map(|s| s.host).collect();
    assert_eq!(switches, vec![A.to_string()]);
    let orchestrators: Vec<String> = store.db().orchestrators().iter().map(|o| o.name).collect();
    assert_eq!(orchestrators, vec!["leena".to_string()]);
    let boards: Vec<String> = store.db().board_orchestrators().iter().map(|b| b.host).collect();
    assert_eq!(boards, vec![A.to_string()]);
    assert_eq!(claims(&store), vec![("epic".into(), epic, A.into())]);
    assert_eq!(profiles(&store), identities(&["alice"]));
    assert_eq!(unseen_subscribers(&store), identities(&["alice"]));
}

#[test]
fn a_second_run_changes_nothing() {
    let (store, _, _) = second_machine_store();
    connect(&store, "alice");
    let before = (host_ids(&store), note_hosts(&store), claims(&store), profiles(&store));

    clean_up_again(&store);

    let after = (host_ids(&store), note_hosts(&store), claims(&store), profiles(&store));
    assert_eq!(before, after);
}

#[test]
fn a_store_already_on_these_rules_is_left_alone() {
    let (store, _, _) = second_machine_store();
    store.db().rules_version().insert(RulesVersion {
        id: 1,
        version: RULES_VERSION,
    });

    connect(&store, "alice");

    assert_eq!(host_ids(&store), vec![A.to_string(), B.to_string()]);
}

#[test]
fn rows_that_are_not_copies_stay_with_their_host() {
    let store = Store::new();
    store.seed_host(A, "alice");
    store.seed_host(B, "bob");
    let epic = store.create_epic("alice", "Orchestrated");
    task_on(&store, "alice", A);
    note(&store, epic, B, "only B knows");
    switch_on(&store, epic, A, "marked", 0);
    switch_on(&store, epic, B, "everything", 4);
    orchestrator(&store, epic, B, "leena-b");
    item(&store, epic, B, "");
    item(&store, epic, B, "2026-12-03 10:00:00.000");

    connect(&store, "alice");

    assert_eq!(note_hosts(&store), vec![(B.into(), "only B knows".into())]);
    assert_eq!(store.db().host_orchestrations().iter().count(), 2, "B's settings differ");
    assert_eq!(store.db().orchestrators().iter().count(), 1, "its switch stays");
    assert_eq!(store.db().waiting_items().iter().count(), 2, "items are never deleted");
    assert_eq!(host_ids(&store), vec![A.to_string(), B.to_string()], "B is still named");
    assert_eq!(profiles(&store), identities(&["alice", "bob"]));
}

#[test]
fn a_host_named_by_a_task_stays_but_its_copies_go() {
    let store = Store::new();
    store.seed_host(A, "alice");
    store.seed_host(B, "bob");
    let epic = store.create_epic("alice", "E");
    task_on(&store, "alice", A);
    task_on(&store, "alice", A);
    task_on(&store, "bob", B);
    note(&store, epic, A, "a fact");
    note(&store, epic, B, "a fact");

    connect(&store, "alice");

    assert_eq!(host_ids(&store), vec![A.to_string(), B.to_string()]);
    assert_eq!(note_hosts(&store), vec![(A.into(), "a fact".into())]);
}

#[test]
fn the_host_with_the_most_tasks_stays() {
    let store = Store::new();
    store.seed_host(A, "alice");
    store.seed_host(B, "bob");
    let epic = store.create_epic("alice", "E");
    task_on(&store, "alice", A);
    task_on(&store, "bob", B);
    task_on(&store, "bob", B);
    note(&store, epic, A, "a fact");
    note(&store, epic, B, "a fact");

    connect(&store, "alice");

    assert_eq!(note_hosts(&store), vec![(B.into(), "a fact".into())]);
}

#[test]
fn a_tie_keeps_an_owned_host_then_the_lowest_id() {
    let store = Store::new();
    store.seed_host(B, "bob");
    store.seed_host("host-c", "carol");
    store.db().hosts().insert(Host {
        id: A.into(),
        label: A.into(),
        owner: String::new(),
    });

    connect(&store, "alice");

    assert_eq!(host_ids(&store), vec![B.to_string()]);
    assert_eq!(profiles(&store), identities(&["bob"]));
}

#[test]
fn a_fresh_store_keeps_its_profiles() {
    let store = Store::bare();
    connect(&store, "alice");
    connect(&store, "bob");
    assert_eq!(profiles(&store), identities(&["alice", "bob"]));
}

#[test]
fn a_kept_host_with_no_owner_keeps_every_profile_and_mark() {
    let store = Store::new();
    store.enrol("bob");
    store.db().hosts().insert(Host {
        id: A.into(),
        label: A.into(),
        owner: String::new(),
    });
    mark_unseen(&store, "bob", 1);

    connect(&store, "alice");

    assert_eq!(profiles(&store), identities(&["alice", "bob"]));
    assert_eq!(unseen_subscribers(&store), identities(&["bob"]));
}
