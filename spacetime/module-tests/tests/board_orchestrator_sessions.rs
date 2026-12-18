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

fn registered() -> Store {
    let store = Store::new();
    store
}

fn ensure(store: &Store) -> Result<(), String> {
    store.call("alice", |ctx| {
        ensure_board_orchestrator(ctx)
    })
}

fn row(store: &Store) -> BoardOrchestrator {
    store
        .db()
        .board_orchestrators()
        .iter()
        .min_by_key(|b| b.id)
        .expect("the host's board orchestrator")
}

fn start(store: &Store, resumed: bool) -> Result<(), String> {
    store.call("alice", |ctx| {
        start_board_orchestrator_session(ctx, resumed)
    })
}

fn end(store: &Store, died: bool) -> Result<(), String> {
    store.call("alice", |ctx| {
        end_board_orchestrator_session(ctx, died)
    })
}

fn open(store: &Store) -> Result<(), String> {
    store.call("alice", |ctx| {
        open_board_orchestrator(ctx)
    })
}

fn turn(store: &Store, name: &str) -> Result<(), String> {
    store.call("alice", |ctx| {
        board_orchestrator_turn_completed(ctx, name.to_string())
    })
}

fn raise_down(store: &Store) -> Result<(), String> {
    store.call("alice", |ctx| {
        raise_board_orchestrator_down_item(ctx)
    })
}

fn log(store: &Store) -> Vec<BoardLogEntry> {
    store
        .db()
        .board_log()
        .iter()
        .collect()
}

fn own_items(store: &Store) -> Vec<WaitingItem> {
    store.db().waiting_items().epic_id().filter(0u128).collect()
}

/// Two deaths in a row: started, died, restarted once, died again.
fn down(store: &Store) {
    ensure(store).unwrap();
    start(store, false).unwrap();
    end(store, true).unwrap();
    start(store, true).unwrap();
    end(store, true).unwrap();
}

#[test]
fn ensuring_creates_one_row_whatever_the_host() {
    let store = registered();

    ensure(&store).expect("ensure");
    ensure(&store).expect("ensure again");

    let all: Vec<BoardOrchestrator> = store.db().board_orchestrators().iter().collect();
    assert_eq!(all.len(), 1, "{all:?}");
    let here = row(&store);
    assert!(here.tmux_window.is_empty());
    assert!(!here.restarted_once && !here.session_died && !here.operator_opened);
}

/// `ExactlyOneBoardOrchestrator`: a row written under an old host id stays the
/// board orchestrator. Every call finds and updates it, and none adds a row.
#[test]
fn a_row_under_an_old_host_id_is_the_board_orchestrator_for_every_call() {
    let store = registered();
    let old = store.db().board_orchestrators().insert(BoardOrchestrator {
        dispatch_session_id: None,
        id: 0,
        host: "old-id".into(),
        name: "ines".into(),
        tmux_window: String::new(),
        started_at: String::new(),
        restarted_once: false,
        session_died: false,
        last_turn_at: String::new(),
        operator_opened: false,
        restart_asked_at: String::new(),
    });
    let call = |f: &dyn Fn(&spacetimedb::ReducerContext) -> Result<(), String>| {
        store.call("alice", f)
    };

    call(&|ctx| ensure_board_orchestrator(ctx)).expect("ensure");
    call(&|ctx| start_board_orchestrator_session(ctx, false)).expect("start");
    call(&|ctx| end_board_orchestrator_session(ctx, true)).expect("died");
    call(&|ctx| start_board_orchestrator_session(ctx, true)).expect("restart");
    call(&|ctx| end_board_orchestrator_session(ctx, true)).expect("died again");
    call(&|ctx| raise_board_orchestrator_down_item(ctx)).expect("raise");
    assert_eq!(own_items(&store).len(), 1, "the down item is raised once");
    assert_eq!(own_items(&store)[0].host, "", "a new item writes no host");
    call(&|ctx| open_board_orchestrator(ctx)).expect("open");

    let all: Vec<BoardOrchestrator> = store.db().board_orchestrators().iter().collect();
    assert_eq!(all.len(), 1, "{all:?}");
    assert_eq!((all[0].id, all[0].host.as_str()), (old.id, "old-id"), "the old row keeps its id");
    assert!(all[0].operator_opened);
}

#[test]
fn no_agent_takes_a_board_orchestrators_name() {
    let store = registered();
    ensure(&store).unwrap();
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
    ensure(&store).unwrap();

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
    ensure(&store).unwrap();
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
    ensure(&store).unwrap();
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
    ensure(&store).unwrap();
    raise_down(&store).expect("asking while it is not down");
    assert!(own_items(&store).is_empty(), "not down: nothing raised");

    down(&store);
    raise_down(&store).expect("raise");
    raise_down(&store).expect("raise again");

    let items = own_items(&store);
    assert_eq!(items.len(), 1, "{items:?}");
    let item = &items[0];
    assert_eq!(item.about, BOARD_DOWN_ABOUT);
    assert_eq!(item.host, "");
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

    let name = row(&store).name;
    store.call("alice", |ctx| orchestrator_turn_completed(ctx, name)).unwrap();

    assert!(!own_items(&store)[0].resolved_at.is_empty());
}

#[test]
fn a_rest_or_a_lost_window_clears_the_board_restart_request() {
    let store = registered();
    ensure(&store).unwrap();
    let ask = || store.call("alice", |ctx| ask_board_orchestrator_restart(ctx));
    assert!(ask().is_err());
    for died in [false, true] {
        start(&store, false).unwrap();
        ask().unwrap();
        let asked = row(&store).restart_asked_at;
        assert!(!asked.is_empty());
        ask().unwrap();
        assert_eq!(row(&store).restart_asked_at, asked);
        end(&store, died).unwrap();
        assert!(row(&store).restart_asked_at.is_empty());
        assert_eq!(row(&store).session_died, died);
    }
    assert_eq!(log(&store).iter().filter(|e| e.text == RESTART_ASKED).count(), 2);
}
