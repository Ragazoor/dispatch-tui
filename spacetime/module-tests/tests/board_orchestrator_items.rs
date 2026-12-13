//! The board orchestrator's items: its answer's log line, its pass-on, its
//! own items, their resolve and the triage wait (`board-orchestrator.allium:
//! BoardOrchestratorAnswersAnItem`, `BoardOrchestratorRecordsADialogAnswer`,
//! `BoardOrchestratorPassesOn`, `BoardOrchestratorRaisesItsOwnItem`,
//! `BoardOrchestratorResolvesItsOwnItem`, `TriageWaitRunsOut`;
//! `orchestrators.allium: OrchestratorPassesOnToTheOperator`), run against
//! the in-memory store.

use crate::common::*;
use dispatch_spacetime_module::*;
#[allow(unused_imports)]
use spacetimedb::Table;

const HOST: &str = "host-a";
const RULE: &str = "board.md:3 \"Answer wrap-up questions with rebase\"";

/// An orchestrated epic with one task, its orchestrator, and this machine's
/// board orchestrator, live when `live`: (epic, task, orchestrator name).
fn setup(store: &Store, live: bool) -> (i64, i64, String) {
    store.register_host_for(HOST, "alice");
    let epic = store.create_epic("alice", "E");
    let task = store.create("alice", epic_task("t", epic, "backlog"));
    store
        .call("alice", |ctx| switch_orchestrator_on(ctx, epic, None, None))
        .expect("switch on");
    store
        .call("alice", |ctx| ensure_orchestrator(ctx, epic))
        .expect("ensure");
    let name = store
        .db()
        .orchestrators()
        .epic_id()
        .filter(epic)
        .next()
        .expect("the orchestrator")
        .name;
    store
        .call("alice", |ctx| ensure_board_orchestrator(ctx))
        .expect("ensure the board orchestrator");
    if live {
        store
            .call("alice", |ctx| {
                start_board_orchestrator_session(ctx, false)
            })
            .expect("start the board orchestrator");
    }
    (epic, task, name)
}

fn options() -> Vec<WaitingItemOption> {
    vec![
        WaitingItemOption {
            label: "yes".into(),
            leads_to: "it goes ahead".into(),
            recommended: true,
        },
        WaitingItemOption {
            label: "no".into(),
            leads_to: "it stops".into(),
            recommended: false,
        },
    ]
}

/// Raises an item of the epic and returns it.
fn raise(store: &Store, name: &str, task: i64) -> WaitingItem {
    store
        .call("alice", |ctx| {
            raise_waiting_item(
                ctx,
                name.into(),
                task,
                "may I drop the column?".into(),
                "read the migration".into(),
                options(),
            )
        })
        .expect("raise");
    newest_item(store)
}

fn newest_item(store: &Store) -> WaitingItem {
    store
        .db()
        .waiting_items()
        .iter()
        .max_by_key(|i| i.id)
        .expect("an item")
}

fn item(store: &Store, id: i64) -> WaitingItem {
    store.db().waiting_items().id().find(id).expect("the item")
}

fn raise_own(store: &Store, about: &str) -> Result<(), String> {
    store.call("alice", |ctx| {
        raise_board_orchestrator_item(
            ctx,
            about.into(),
            "the limit is 4".into(),
            options(),
        )
    })
}

fn pass(store: &Store, id: i64, reason: &str) -> Result<(), String> {
    store.call("alice", |ctx| {
        pass_on_waiting_item(ctx, id, reason.into())
    })
}

fn answer(store: &Store, id: i64, by: &str, rule: &str) -> Result<(), String> {
    store.call("alice", |ctx| {
        answer_waiting_item(ctx, id, 1, String::new(), by.into(), rule.into())
    })
}

fn resolve_own(store: &Store, id: i64) -> Result<(), String> {
    store.call("alice", |ctx| {
        board_orchestrator_resolve_item(ctx, id)
    })
}

fn triage(store: &Store, id: i64) -> Result<(), String> {
    store.call("alice", |ctx| triage_wait_ran_out(ctx, id))
}

fn log(store: &Store) -> Vec<(String, i64, String)> {
    let mut all: Vec<BoardLogEntry> = store
        .db()
        .board_log()
        .iter()
        .filter(|e| e.kind != BOARD_LOG_SESSION)
        .collect();
    all.sort_by_key(|e| e.id);
    all.into_iter().map(|e| (e.kind, e.item_id, e.text)).collect()
}

/// B22: while the board orchestrator can triage, an item of an epic does not
/// notify at its raise.
#[test]
fn an_item_raised_while_the_board_orchestrator_runs_waits_to_notify() {
    let store = Store::new();
    let (_, task, name) = setup(&store, true);

    let raised = raise(&store, &name, task);

    assert!(raised.notified_at.is_empty());
}

/// B22: while it rests (not live, restart not spent) the raise wakes it, so
/// the pass-on notifies, not the raise.
#[test]
fn an_item_raised_while_the_board_orchestrator_rests_waits_to_notify() {
    let store = Store::new();
    let (_, task, name) = setup(&store, false);

    assert!(raise(&store, &name, task).notified_at.is_empty());
}

/// B22: while it is down (its restart spent) an item notifies when raised.
#[test]
fn an_item_raised_while_the_board_orchestrator_is_down_notifies_at_its_raise() {
    let store = Store::new();
    let (_, task, name) = setup(&store, true);
    let end = |store: &Store| {
        store
            .call("alice", |ctx| {
                end_board_orchestrator_session(ctx, true)
            })
            .expect("died");
    };
    end(&store);
    store
        .call("alice", |ctx| {
            start_board_orchestrator_session(ctx, false)
        })
        .expect("restarted once");
    end(&store);

    let raised = raise(&store, &name, task);

    assert_eq!(raised.notified_at, raised.raised_at);
}

/// `BoardOrchestratorPassesOn`: the pass-on notifies once and logs its reason.
#[test]
fn a_pass_on_notifies_and_logs_its_reason() {
    let store = Store::new();
    let (_, task, name) = setup(&store, true);
    let id = raise(&store, &name, task).id;

    pass(&store, id, "no rule covers dropping a column").expect("pass on");

    assert!(!item(&store, id).notified_at.is_empty());
    assert_eq!(
        log(&store),
        vec![(
            BOARD_LOG_PASSED_ON.to_string(),
            id,
            "no rule covers dropping a column".to_string()
        )]
    );
    assert_eq!(
        pass(&store, id, "again").unwrap_err(),
        format!("waiting item {id} is already passed on")
    );
}

/// An item that notified at its raise, while the board orchestrator was
/// down, does not notify again at its pass-on.
#[test]
fn a_pass_on_keeps_an_earlier_notification() {
    let store = Store::new();
    let (_, task, name) = setup(&store, true);
    let id = raise(&store, &name, task).id;
    let mut row = item(&store, id);
    row.notified_at = "2026-12-11 10:00:00.000".into();
    store.db().waiting_items().id().update(row);

    pass(&store, id, "no rule covers it").expect("pass on");

    assert_eq!(item(&store, id).notified_at, "2026-12-11 10:00:00.000");
}

#[test]
fn a_pass_on_needs_a_reason_and_an_unanswered_item_of_an_epic() {
    let store = Store::new();
    let (_, task, name) = setup(&store, true);
    let id = raise(&store, &name, task).id;

    assert_eq!(
        pass(&store, id, "  ").unwrap_err(),
        "the reason for the pass-on must not be empty"
    );
    raise_own(&store, "limit full").expect("own item");
    let own = newest_item(&store).id;
    assert_eq!(
        pass(&store, own, "why").unwrap_err(),
        format!("waiting item {own} is the board orchestrator's own: it waits for the operator already")
    );
    answer(&store, id, ANSWERED_BY_OPERATOR, "").expect("answer");
    assert_eq!(
        pass(&store, id, "why").unwrap_err(),
        format!("waiting item {id} is already answered")
    );
    assert_eq!(
        pass(&store, 999, "why").unwrap_err(),
        "waiting item 999 does not exist"
    );
    assert!(log(&store).iter().all(|(kind, _, _)| kind != BOARD_LOG_PASSED_ON));
}

/// `BoardOrchestratorAnswersAnItem`, `BoardOrchestratorRecordsADialogAnswer`:
/// the answer and its log line are one write; the operator's answer writes
/// no line.
#[test]
fn the_board_orchestrators_answers_are_logged() {
    let store = Store::new();
    let (_, task, name) = setup(&store, true);
    let by_rule = raise(&store, &name, task).id;
    let in_chat = raise(&store, &name, 0).id;
    let by_operator = {
        store
            .call("alice", |ctx| {
                raise_waiting_item(
                    ctx,
                    name.clone(),
                    0,
                    "another".into(),
                    "tried".into(),
                    options(),
                )
            })
            .expect("raise");
        newest_item(&store).id
    };

    answer(&store, by_rule, ANSWERED_BY_BOARD_ORCHESTRATOR, RULE).expect("by rule");
    answer(&store, in_chat, ANSWERED_BY_OPERATOR_IN_BOARD_CHAT, "").expect("in chat");
    answer(&store, by_operator, ANSWERED_BY_OPERATOR, "").expect("operator");
    assert!(answer(&store, by_operator, ANSWERED_BY_BOARD_ORCHESTRATOR, "").is_err());

    assert_eq!(
        log(&store),
        vec![
            (BOARD_LOG_ANSWERED.to_string(), by_rule, RULE.to_string()),
            (
                BOARD_LOG_ANSWERED.to_string(),
                in_chat,
                BOARD_DIALOG_ANSWER_TEXT.to_string()
            ),
        ]
    );
}

/// `BoardOrchestratorRaisesItsOwnItem`: no epic, notified when raised, with
/// its raised line.
#[test]
fn its_own_item_notifies_when_raised() {
    let store = Store::new();
    setup(&store, true);

    raise_own(&store, "limit full").expect("own item");

    let own = newest_item(&store);
    assert_eq!(own.epic_id, 0);
    assert_eq!(own.host, "");
    assert_eq!(own.notified_at, own.raised_at);
    assert_eq!(own.options.as_ref().map(Vec::len), Some(2));
    assert_eq!(
        log(&store),
        vec![(BOARD_LOG_RAISED.to_string(), own.id, "limit full".to_string())]
    );
}

#[test]
fn its_own_item_needs_its_text_options_and_row() {
    let store = Store::new();
    store.register_host_for(HOST, "alice");
    assert_eq!(
        raise_own(&store, "limit full").unwrap_err(),
        "there is no board orchestrator yet"
    );
    setup(&store, true);
    assert_eq!(
        raise_own(&store, " ").unwrap_err(),
        "what the item is about must not be empty"
    );
    let one = store.call("alice", |ctx| {
        raise_board_orchestrator_item(
            ctx,
            "limit full".into(),
            "tried".into(),
            options()[..1].to_vec(),
        )
    });
    assert!(one.unwrap_err().contains("needs 2 to"));
}

/// `BoardOrchestratorResolvesItsOwnItem` (B21).
#[test]
fn it_resolves_only_its_own_answered_items() {
    let store = Store::new();
    let (_, task, name) = setup(&store, true);
    raise_own(&store, "limit full").expect("own item");
    let own = newest_item(&store).id;
    let epics = raise(&store, &name, task).id;

    assert_eq!(
        resolve_own(&store, own).unwrap_err(),
        format!("waiting item {own} waits for the operator's answer")
    );
    answer(&store, epics, ANSWERED_BY_OPERATOR, "").expect("answer");
    assert!(resolve_own(&store, epics)
        .unwrap_err()
        .contains("its epic orchestrator resolves it"));
    answer(&store, own, ANSWERED_BY_OPERATOR, "").expect("answer own");

    resolve_own(&store, own).expect("resolve");

    assert!(!item(&store, own).resolved_at.is_empty());
    assert!(item(&store, epics).resolved_at.is_empty());
}

/// B2: an item of a task that finished before the operator answered stays in
/// the inbox: the board orchestrator still passes it on, the triage wait
/// still notifies, and the operator's answer still lands.
#[test]
fn an_item_of_a_finished_task_is_still_passed_on_and_answered() {
    let store = Store::new();
    let (_, task, name) = setup(&store, true);
    let passed = raise(&store, &name, task).id;
    let untriaged = raise(&store, &name, task).id;
    store
        .call("alice", |ctx| {
            patch_task(ctx, task, status_patch("done"), "operator".to_string())
        })
        .expect("done");

    pass(&store, passed, "no rule covers the game's rules").expect("pass on");
    triage(&store, untriaged).expect("triage");

    for id in [passed, untriaged] {
        let row = item(&store, id);
        assert!(row.resolved_at.is_empty(), "item {id} stays open");
        assert!(!row.notified_at.is_empty(), "item {id} notified");
    }
    answer(&store, passed, ANSWERED_BY_OPERATOR, "").expect("the operator's answer");
}

/// `TriageWaitRunsOut` (B28): an untriaged item notifies once; a triaged
/// or notified one is left alone.
#[test]
fn the_triage_wait_notifies_an_untriaged_item_once() {
    let store = Store::new();
    let (_, task, name) = setup(&store, true);
    let untriaged = raise(&store, &name, task).id;
    let passed = raise(&store, &name, 0).id;
    pass(&store, passed, "no rule").expect("pass");
    let passed_at = item(&store, passed).notified_at;
    let answered = {
        store
            .call("alice", |ctx| {
                raise_waiting_item(ctx, name.clone(), 0, "x".into(), "y".into(), options())
            })
            .expect("raise");
        newest_item(&store).id
    };
    answer(&store, answered, ANSWERED_BY_BOARD_ORCHESTRATOR, RULE).expect("answer");

    for id in [untriaged, passed, answered] {
        triage(&store, id).expect("triage");
    }

    assert!(!item(&store, untriaged).notified_at.is_empty());
    assert_eq!(item(&store, passed).notified_at, passed_at);
    assert!(item(&store, answered).notified_at.is_empty());
    raise_own(&store, "limit full").expect("own item");
    let own = newest_item(&store).id;
    assert!(triage(&store, own).unwrap_err().contains("own"));
}
