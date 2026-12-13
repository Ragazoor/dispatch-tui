//! The board orchestrator (`core.allium: BoardOrchestrator`,
//! `ExactlyOneBoardOrchestrator`, `OrchestratorNamesAreUnique`;
//! `board-orchestrator.allium: BoardRunsItsBoardOrchestrator`,
//! `StartBoardOrchestratorSession`, `BoardOrchestratorWindowGone`,
//! `EndBoardOrchestratorSession`, `OperatorOpensTheBoardOrchestrator`,
//! `BoardOrchestratorTurnClearsTheRestartFlag`,
//! `BoardOrchestratorThatKeepsDyingWaitsForTheOperator`), run against the
//! in-memory store.

use crate::common::*;
use dispatch_spacetime_module::*;
#[allow(unused_imports)]
use spacetimedb::Table;

const HOST: &str = "host-a";
const OTHER: &str = "host-b";

fn registered() -> Store {
    let store = Store::new();
    store.register_host_for(HOST, "alice");
    store.register_host_for(OTHER, "alice");
    store
}

fn ensure(store: &Store, host: &str) -> Result<(), String> {
    store.call("alice", |ctx| {
        ensure_board_orchestrator(ctx, host.to_string())
    })
}

fn row(store: &Store) -> BoardOrchestrator {
    store
        .db()
        .board_orchestrators()
        .host()
        .find(&HOST.to_string())
        .expect("the host's board orchestrator")
}

fn start(store: &Store, resumed: bool) -> Result<(), String> {
    store.call("alice", |ctx| {
        start_board_orchestrator_session(ctx, HOST.to_string(), resumed)
    })
}

fn end(store: &Store, died: bool) -> Result<(), String> {
    store.call("alice", |ctx| {
        end_board_orchestrator_session(ctx, HOST.to_string(), died)
    })
}

fn open(store: &Store) -> Result<(), String> {
    store.call("alice", |ctx| {
        open_board_orchestrator(ctx, HOST.to_string())
    })
}

fn turn(store: &Store, name: &str) -> Result<(), String> {
    store.call("alice", |ctx| {
        board_orchestrator_turn_completed(ctx, name.to_string())
    })
}

fn raise_down(store: &Store) -> Result<(), String> {
    store.call("alice", |ctx| {
        raise_board_orchestrator_down_item(ctx, HOST.to_string())
    })
}

fn log(store: &Store) -> Vec<BoardLogEntry> {
    store
        .db()
        .board_log()
        .host()
        .filter(&HOST.to_string())
        .collect()
}

fn own_items(store: &Store) -> Vec<WaitingItem> {
    store.db().waiting_items().epic_id().filter(0i64).collect()
}

/// Two deaths in a row: started, died, restarted once, died again.
fn down(store: &Store) {
    ensure(store, HOST).unwrap();
    start(store, false).unwrap();
    end(store, true).unwrap();
    start(store, true).unwrap();
    end(store, true).unwrap();
}

#[test]
fn ensuring_creates_one_row_whatever_the_host() {
    let store = registered();

    ensure(&store, HOST).expect("ensure");
    ensure(&store, HOST).expect("ensure again");
    ensure(&store, OTHER).expect("ensure under another host");

    let all: Vec<BoardOrchestrator> = store.db().board_orchestrators().iter().collect();
    assert_eq!(all.len(), 1, "{all:?}");
    let here = row(&store);
    assert!(here.tmux_window.is_empty());
    assert!(!here.restarted_once && !here.session_died && !here.operator_opened);
}

/// `ExactlyOneBoardOrchestrator`: a row written under an old host id is the
/// board orchestrator for a call that names any other host.
#[test]
fn every_reducer_finds_the_row_whatever_host_it_is_called_with() {
    let store = registered();
    ensure(&store, HOST).unwrap();
    let call = |f: &dyn Fn(&spacetimedb::ReducerContext) -> Result<(), String>| {
        store.call("alice", f)
    };
    let other = || OTHER.to_string();

    call(&|ctx| start_board_orchestrator_session(ctx, other(), false)).expect("start");
    call(&|ctx| end_board_orchestrator_session(ctx, other(), true)).expect("died");
    call(&|ctx| start_board_orchestrator_session(ctx, other(), true)).expect("restart");
    call(&|ctx| end_board_orchestrator_session(ctx, other(), true)).expect("died again");
    call(&|ctx| raise_board_orchestrator_down_item(ctx, other())).expect("raise");
    raise_down(&store).expect("raise under the row's own host");
    assert_eq!(own_items(&store).len(), 1, "the down item is raised once");
    call(&|ctx| open_board_orchestrator(ctx, other())).expect("open");
    assert!(row(&store).operator_opened);

    let all: Vec<BoardOrchestrator> = store.db().board_orchestrators().iter().collect();
    assert_eq!(all.len(), 1, "{all:?}");
}

#[test]
fn no_agent_takes_a_board_orchestrators_name() {
    let store = registered();
    ensure(&store, HOST).unwrap();
    let name = row(&store).name;
    let epic = store.create_epic("alice", "E");

    for i in 0..20 {
        store.create("alice", epic_task(&format!("t{i}"), epic, "backlog"));
    }

    let agents: Vec<Agent> = store.db().agents().iter().collect();
    assert!(
        agents.iter().all(|a| a.name != name),
        "{name} also on an agent"
    );
}

#[test]
fn a_start_records_the_window_and_says_whether_it_resumed() {
    let store = registered();
    ensure(&store, HOST).unwrap();

    start(&store, false).expect("start");
    let started = row(&store);
    assert_eq!(started.tmux_window, started.name);
    assert!(!started.started_at.is_empty());
    assert!(!started.restarted_once, "a first start spends no restart");
    assert!(start(&store, false)
        .unwrap_err()
        .contains("already running"));

    end(&store, true).unwrap();
    start(&store, true).expect("restart");
    assert!(
        row(&store).restarted_once,
        "a start after a death spends the restart"
    );

    let texts: Vec<String> = log(&store).into_iter().map(|e| e.text).collect();
    assert_eq!(
        texts,
        vec!["session started", "session died", "session resumed"],
        "every line is a session line"
    );
    assert!(log(&store).iter().all(|e| e.kind == BOARD_LOG_SESSION));
}

#[test]
fn a_second_death_in_a_row_starts_nothing() {
    let store = registered();
    down(&store);

    let why = start(&store, true).unwrap_err();
    assert!(why.contains("died twice"), "{why}");
}

#[test]
fn the_operators_open_gives_a_fresh_restart_and_keeps_the_session() {
    let store = registered();
    down(&store);

    open(&store).expect("open");
    let opened = row(&store);
    assert!(opened.operator_opened);
    assert!(!opened.restarted_once, "the open is a fresh budget");
    start(&store, true).expect("the opened board orchestrator starts");

    let why = end(&store, false).unwrap_err();
    assert!(why.contains("operator opened"), "{why}");
    assert!(
        !row(&store).tmux_window.is_empty(),
        "an opened session stays"
    );

    end(&store, true).expect("its window went");
    let gone = row(&store);
    assert!(!gone.operator_opened, "a window that went ends the open");
    assert!(gone.session_died);
}

#[test]
fn the_board_ends_a_session_it_did_not_open() {
    let store = registered();
    ensure(&store, HOST).unwrap();
    start(&store, false).unwrap();

    end(&store, false).expect("end");

    let ended = row(&store);
    assert!(ended.tmux_window.is_empty());
    assert!(!ended.session_died);
    assert_eq!(
        log(&store).last().map(|e| e.text.clone()),
        Some("session ended".into())
    );
}

#[test]
fn a_turn_clears_the_restart_and_a_turn_of_a_dead_session_is_refused() {
    let store = registered();
    ensure(&store, HOST).unwrap();
    start(&store, false).unwrap();
    end(&store, true).unwrap();
    start(&store, true).unwrap();
    let name = row(&store).name;

    turn(&store, &name).expect("turn");
    let after = row(&store);
    assert!(!after.restarted_once);
    assert!(!after.last_turn_at.is_empty());

    end(&store, true).unwrap();
    assert!(turn(&store, &name).unwrap_err().contains("not running"));
    assert!(turn(&store, "nobody")
        .unwrap_err()
        .contains("no board orchestrator"));
}

#[test]
fn the_down_item_is_raised_once_and_notifies_at_the_raise() {
    let store = registered();
    ensure(&store, HOST).unwrap();
    raise_down(&store).expect("asking while it is not down");
    assert!(own_items(&store).is_empty(), "not down: nothing raised");

    down(&store);
    raise_down(&store).expect("raise");
    raise_down(&store).expect("raise again");

    let items = own_items(&store);
    assert_eq!(items.len(), 1, "{items:?}");
    let item = &items[0];
    assert_eq!(item.about, BOARD_DOWN_ABOUT);
    assert_eq!(item.host, HOST);
    assert!(item.options.is_none());
    assert!(
        !item.notified_at.is_empty(),
        "an own item notifies when raised"
    );
    let raised: Vec<BoardLogEntry> = log(&store)
        .into_iter()
        .filter(|e| e.kind == BOARD_LOG_RAISED)
        .collect();
    assert_eq!(raised.len(), 1);
    assert_eq!(raised[0].item_id, item.id);
}

#[test]
fn the_first_turn_after_the_operators_open_resolves_the_down_item() {
    let store = registered();
    down(&store);
    raise_down(&store).unwrap();
    open(&store).unwrap();
    start(&store, true).unwrap();
    assert!(
        own_items(&store)[0].resolved_at.is_empty(),
        "a start alone resolves nothing"
    );

    turn(&store, &row(&store).name).unwrap();

    assert!(!own_items(&store)[0].resolved_at.is_empty());
}
