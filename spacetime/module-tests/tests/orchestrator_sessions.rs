//! An orchestrated epic's orchestrator (`core.allium:
//! Orchestrator`, `OneOrchestratorPerEpic`,
//! `OrchestratorNamesAreUnique`; `orchestrators.allium:
//! BoardRunsItsOrchestrators`, `OrchestratorWindowGone`,
//! `StartOrchestratorSession`, `OrchestratorTurnClearsTheRestartFlag`,
//! `EndOrchestratorSession`, `SwitchOrchestratorOff`), run against the
//! in-memory store.

use crate::common::*;
use dispatch_spacetime_module::*;
#[allow(unused_imports)]
use spacetimedb::Table;

const HOST: &str = "host-a";

fn orchestrated(store: &Store) -> u128 {
    let epic = store.create_epic("alice", "E");
    store
        .call("alice", |ctx| switch_orchestrator_on(ctx, epic, None, None))
        .expect("switch on");
    epic
}

fn ensure(store: &Store, epic: u128) -> Result<(), String> {
    store.call("alice", |ctx| ensure_orchestrator(ctx, epic))
}

fn rows(store: &Store, epic: u128) -> Vec<Orchestrator> {
    store.db().orchestrators().epic_id().filter(epic).collect()
}

fn row_on(store: &Store, epic: u128) -> Orchestrator {
    rows(store, epic)
        .into_iter()
        .next()
        .expect("the epic's orchestrator")
}

fn start(store: &Store, id: i64) -> Result<(), String> {
    store.call("alice", |ctx| start_orchestrator_session(ctx, id, false))
}

fn end(store: &Store, id: i64, died: bool) -> Result<(), String> {
    store.call("alice", |ctx| end_orchestrator_session(ctx, id, died, String::new()))
}

fn turn(store: &Store, name: &str) -> Result<(), String> {
    store.call("alice", |ctx| orchestrator_turn_completed(ctx, name.to_string()))
}

#[test]
fn ensuring_creates_one_row_per_epic_whatever_host_asks() {
    let store = Store::new();
    let epic = orchestrated(&store);

    ensure(&store, epic).expect("ensure");
    ensure(&store, epic).expect("ensure again");
    ensure(&store, epic).expect("ensure from another host");

    let all = rows(&store, epic);
    assert_eq!(all.len(), 1, "{all:?}");
    let here = row_on(&store, epic);
    assert!(here.tmux_window.is_empty());
    assert!(!here.restarted_once && !here.session_died);
}

#[test]
fn ensuring_without_a_switch_is_refused() {
    let store = Store::new();
    let epic = store.create_epic("alice", "E");

    let why = ensure(&store, epic).unwrap_err();
    assert!(why.contains("has no orchestrator"), "{why}");
    assert!(rows(&store, epic).is_empty());
}

#[test]
fn an_orchestrators_name_is_no_agents_and_no_agent_takes_it_later() {
    let store = Store::new();
    let epic = orchestrated(&store);
    ensure(&store, epic).expect("ensure");
    let name = row_on(&store, epic).name;

    for i in 0..20 {
        store.create("alice", epic_task(&format!("t{i}"), epic, "backlog"));
    }

    let agents: Vec<Agent> = store.db().agents().iter().collect();
    assert!(agents.iter().all(|a| a.name != name), "{name} also on an agent");
}

#[test]
fn a_start_records_the_window_and_the_time() {
    let store = Store::new();
    let epic = orchestrated(&store);
    ensure(&store, epic).unwrap();
    let id = row_on(&store, epic).id;

    start(&store, id).expect("start");

    let row = row_on(&store, epic);
    assert_eq!(row.tmux_window, row.name, "the window is the orchestrator's name");
    assert!(!row.started_at.is_empty());
    assert!(!row.restarted_once, "a first start spends no restart");
}

#[test]
fn a_second_start_of_a_live_session_is_refused() {
    let store = Store::new();
    let epic = orchestrated(&store);
    ensure(&store, epic).unwrap();
    let id = row_on(&store, epic).id;
    start(&store, id).unwrap();

    let why = start(&store, id).unwrap_err();
    assert!(why.contains("already running"), "{why}");
}

#[test]
fn any_host_starts_the_epics_orchestrator() {
    let store = Store::new();
    let epic = orchestrated(&store);
    ensure(&store, epic).unwrap();
    let id = row_on(&store, epic).id;

    start(&store, id).expect("a start from another host");
}

#[test]
fn an_ended_session_is_not_a_death_and_starts_again_freely() {
    let store = Store::new();
    let epic = orchestrated(&store);
    ensure(&store, epic).unwrap();
    let id = row_on(&store, epic).id;
    start(&store, id).unwrap();

    end(&store, id, false).expect("end");
    let row = row_on(&store, epic);
    assert!(row.tmux_window.is_empty());
    assert!(!row.session_died);

    start(&store, id).expect("start again");
    assert!(!row_on(&store, epic).restarted_once);
}

#[test]
fn a_died_session_gets_one_restart_and_then_waits() {
    let store = Store::new();
    let epic = orchestrated(&store);
    ensure(&store, epic).unwrap();
    let id = row_on(&store, epic).id;
    start(&store, id).unwrap();

    end(&store, id, true).expect("window gone");
    assert!(row_on(&store, epic).session_died);

    start(&store, id).expect("the one restart");
    let row = row_on(&store, epic);
    assert!(row.restarted_once);
    assert!(!row.session_died);

    end(&store, id, true).expect("gone again");
    let why = start(&store, id).unwrap_err();
    assert!(why.contains("died twice in a row"), "{why}");
}

#[test]
fn a_completed_turn_gives_the_restart_back() {
    let store = Store::new();
    let epic = orchestrated(&store);
    ensure(&store, epic).unwrap();
    let row = row_on(&store, epic);
    start(&store, row.id).unwrap();
    end(&store, row.id, true).unwrap();
    start(&store, row.id).unwrap();

    turn(&store, &row.name).expect("turn");
    let after = row_on(&store, epic);
    assert!(!after.restarted_once);
    assert!(!after.last_turn_at.is_empty());

    end(&store, row.id, true).unwrap();
    start(&store, row.id).expect("a fresh bout gets its restart");
}

#[test]
fn the_operators_restart_gives_a_down_orchestrator_a_fresh_restart() {
    let store = Store::new();
    let epic = orchestrated(&store);
    ensure(&store, epic).unwrap();
    let id = row_on(&store, epic).id;
    start(&store, id).unwrap();
    end(&store, id, true).unwrap();
    start(&store, id).unwrap();
    end(&store, id, true).unwrap();
    assert!(start(&store, id).is_err(), "down");

    store
        .call("alice", |ctx| restart_orchestrator(ctx, id))
        .expect("restart");
    assert!(!row_on(&store, epic).restarted_once);
    start(&store, id).expect("starts again");
    assert!(row_on(&store, epic).restarted_once, "the death still counts");

    let why = store
        .call("alice", |ctx| restart_orchestrator(ctx, id))
        .unwrap_err();
    assert!(why.contains("already running"), "{why}");
    let why = store
        .call("alice", |ctx| restart_orchestrator(ctx, id))
        .unwrap_err();
    assert!(why.contains("already running"), "{why}");
}

#[test]
fn a_late_turn_of_a_session_that_died_is_refused_and_gives_no_restart() {
    let store = Store::new();
    let epic = orchestrated(&store);
    ensure(&store, epic).unwrap();
    let row = row_on(&store, epic);
    start(&store, row.id).unwrap();
    end(&store, row.id, true).unwrap();
    start(&store, row.id).unwrap();
    end(&store, row.id, true).unwrap();

    let why = turn(&store, &row.name).unwrap_err();
    assert!(why.contains("is not running"), "{why}");
    let after = row_on(&store, epic);
    assert!(after.restarted_once);
    assert!(after.last_turn_at.is_empty());
    let why = start(&store, row.id).unwrap_err();
    assert!(why.contains("died twice in a row"), "{why}");
}

#[test]
fn a_turn_for_an_unknown_name_is_refused() {
    let store = Store::new();
    orchestrated(&store);
    let why = turn(&store, "nobody").unwrap_err();
    assert!(why.contains("no orchestrator is named nobody"), "{why}");
}

#[test]
fn ending_a_session_that_is_not_running_is_refused() {
    let store = Store::new();
    let epic = orchestrated(&store);
    ensure(&store, epic).unwrap();
    let id = row_on(&store, epic).id;

    let why = end(&store, id, false).unwrap_err();
    assert!(why.contains("is not running"), "{why}");
}

#[test]
fn switching_off_from_any_host_removes_the_epics_orchestrator() {
    let store = Store::new();
    let epic = orchestrated(&store);
    ensure(&store, epic).unwrap();

    store
        .call("alice", |ctx| switch_orchestrator_off(ctx, epic))
        .expect("switch off");

    assert!(rows(&store, epic).is_empty());
}

#[test]
fn deleting_the_epic_removes_its_orchestrators() {
    let store = Store::new();
    let epic = orchestrated(&store);
    ensure(&store, epic).unwrap();

    store.call("alice", |ctx| delete_epic(ctx, epic, vec![])).expect("delete");

    assert!(rows(&store, epic).is_empty());
}

#[test]
fn a_reparent_under_an_orchestrated_epic_removes_the_moved_epics_orchestrators() {
    let store = Store::new();
    let epic = orchestrated(&store);
    ensure(&store, epic).unwrap();
    let top = store.create_epic("alice", "Top");
    store
        .call("alice", |ctx| switch_orchestrator_on(ctx, top, None, None))
        .unwrap();

    store
        .call("alice", |ctx| {
            patch_epic(
                ctx,
                epic,
                EpicPatch {
                    parent_epic_id: Some(top),
                    ..EpicPatch::default()
                },
            )
        })
        .expect("reparent");

    assert!(rows(&store, epic).is_empty());
    assert!(!switch_on(&store, epic, HOST), "top covers it now");
}

fn switch_on(store: &Store, epic: u128, host: &str) -> bool {
    store
        .db()
        .host_orchestrations()
        .epic_id()
        .filter(epic)
        .any(|o| o.host == host)
}

fn ask_restart(store: &Store, id: i64) -> Result<(), String> {
    store.call("alice", |ctx| ask_orchestrator_restart(ctx, id))
}

fn session_log(store: &Store, epic: u128) -> Vec<String> {
    let mut entries: Vec<OrchestratorLogEntry> =
        store.db().orchestrator_log().epic_id().filter(epic).collect();
    entries.sort_by_key(|e| e.id);
    entries.into_iter().map(|e| e.text).collect()
}

#[test]
fn a_restart_asked_of_a_running_orchestrator_waits_for_its_turn_once() {
    let store = Store::new();
    let epic = orchestrated(&store);
    ensure(&store, epic).unwrap();
    let id = row_on(&store, epic).id;
    start(&store, id).unwrap();

    ask_restart(&store, id).expect("ask");
    let asked = row_on(&store, epic);
    assert!(!asked.restart_asked_at.is_empty());
    assert!(!asked.tmux_window.is_empty(), "the session keeps running");
    assert!(!asked.restarted_once && !asked.session_died && !asked.board_restarted);

    ask_restart(&store, id).expect("a second ask");
    assert_eq!(row_on(&store, epic).restart_asked_at, asked.restart_asked_at);
    let asks = session_log(&store, epic)
        .into_iter()
        .filter(|t| t == "restart asked")
        .count();
    assert_eq!(asks, 1);
}

#[test]
fn a_restart_ask_of_an_orchestrator_that_is_not_running_is_refused() {
    let store = Store::new();
    let epic = orchestrated(&store);
    ensure(&store, epic).unwrap();
    let id = row_on(&store, epic).id;

    let why = ask_restart(&store, id).unwrap_err();
    assert!(why.contains("is not running"), "{why}");
    assert!(row_on(&store, epic).restart_asked_at.is_empty());
}

#[test]
fn a_session_end_or_death_drops_the_restart_ask() {
    for died in [false, true] {
        let store = Store::new();
        let epic = orchestrated(&store);
        ensure(&store, epic).unwrap();
        let id = row_on(&store, epic).id;
        start(&store, id).unwrap();
        ask_restart(&store, id).unwrap();

        end(&store, id, died).unwrap();

        let row = row_on(&store, epic);
        assert!(row.restart_asked_at.is_empty(), "died: {died}");
        assert_eq!(row.session_died, died);
        start(&store, id).expect("starts again");
    }
}

#[test]
fn an_ambiguous_stop_changes_neither_role() {
    let store = Store::new();
    let epic = orchestrated(&store);
    ensure(&store, epic).unwrap();
    let agent = row_on(&store, epic);
    start(&store, agent.id).unwrap();
    store.call("alice", ensure_board_orchestrator).unwrap();
    store.call("alice", |ctx| start_board_orchestrator_session(ctx, false)).unwrap();
    let mut board = store.db().board_orchestrators().iter().next().unwrap();
    board.name = agent.name.clone();
    store.db().board_orchestrators().id().update(board);

    let reason = turn(&store, &agent.name).unwrap_err();
    assert!(reason.contains("ambiguous") && reason.contains(&agent.name), "{reason}");
    assert!(row_on(&store, epic).last_turn_at.is_empty());
    assert!(store.db().board_orchestrators().iter().next().unwrap().last_turn_at.is_empty());
}
