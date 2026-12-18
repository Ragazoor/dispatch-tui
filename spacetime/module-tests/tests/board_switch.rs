//! The board orchestrator manages this machine's epic orchestrators
//! (`board-orchestrator.allium: BoardOrchestratorSwitchesOn`,
//! `BoardOrchestratorSwitchesOff`, `BoardOrchestratorRestartsAnOrchestrator`,
//! `BoardOrchestratorResolvesTheDownItem`; `orchestrators.allium:
//! OperatorRestartsADownOrchestrator`), run against the in-memory store.

use crate::common::*;
use dispatch_spacetime_module::*;
#[allow(unused_imports)]
use spacetimedb::Table;

fn setup() -> Store {
    let store = Store::new();
    store
        .call("alice", |ctx| ensure_board_orchestrator(ctx))
        .expect("board orchestrator");
    store
}

fn switch_on(store: &Store, epic: u128, reason: &str, limit_full: bool) -> Result<(), String> {
    switch_on_as(store, epic, reason, limit_full)
}

fn switch_on_as(
    store: &Store,
    epic: u128,
    reason: &str,
    limit_full: bool,
) -> Result<(), String> {
    store.call("alice", |ctx| {
        board_switch_orchestrator_on(ctx, epic, reason.into(), limit_full)
    })
}

fn switch_off(store: &Store, epic: u128, restructure: bool) -> Result<(), String> {
    switch_off_as(store, epic, restructure)
}

fn switch_off_as(store: &Store, epic: u128, restructure: bool) -> Result<(), String> {
    store.call("alice", |ctx| {
        board_switch_orchestrator_off(ctx, epic, restructure, "tidy up".into())
    })
}

fn switched(store: &Store, epic: u128) -> bool {
    store
        .db()
        .host_orchestrations()
        .iter()
        .any(|o| o.epic_id == epic)
}

fn board_log(store: &Store) -> Vec<BoardLogEntry> {
    let mut all: Vec<_> = store.db().board_log().iter().collect();
    all.sort_by_key(|e| e.id);
    all
}

fn own_items(store: &Store) -> Vec<WaitingItem> {
    store.db().waiting_items().epic_id().filter(0u128).collect()
}

fn orchestrator(store: &Store, epic: u128) -> Orchestrator {
    store
        .db()
        .orchestrators()
        .epic_id()
        .filter(epic)
        .next()
        .expect("the orchestrator")
}

/// An epic switched on here with its orchestrator row.
fn orchestrated(store: &Store, title: &str) -> (u128, Orchestrator) {
    let epic = store.create_epic("alice", title);
    switch_on(store, epic, "ready work", false).expect("switch on");
    store
        .call("alice", |ctx| ensure_orchestrator(ctx, epic))
        .expect("ensure");
    (epic, orchestrator(store, epic))
}

fn start(store: &Store, id: i64) -> Result<(), String> {
    store.call("alice", |ctx| start_orchestrator_session(ctx, id, false))
}

fn end(store: &Store, id: i64, died: bool) -> Result<(), String> {
    store.call("alice", |ctx| end_orchestrator_session(ctx, id, died, String::new()))
}

fn turn(store: &Store, name: &str) -> Result<(), String> {
    store.call("alice", |ctx| orchestrator_turn_completed(ctx, name.into()))
}

fn finish(store: &Store, epic: u128) {
    store
        .call("alice", |ctx| patch_epic(ctx, epic, epic_status_patch("done")))
        .expect("done");
}

/// Started, died, restarted by the board, died again.
fn died_twice(store: &Store, id: i64) {
    start(store, id).unwrap();
    end(store, id, true).unwrap();
    start(store, id).unwrap();
    end(store, id, true).unwrap();
}

fn board_restart(store: &Store, id: i64) -> Result<(), String> {
    store.call("alice", |ctx| board_restart_orchestrator(ctx, id))
}

fn resolve_down(store: &Store, item: i64) -> Result<(), String> {
    store.call("alice", |ctx| board_resolve_down_item(ctx, item))
}

fn down_item(store: &Store, epic: u128, id: i64) -> WaitingItem {
    store
        .call("alice", |ctx| raise_orchestrator_down_item(ctx, id))
        .expect("raise");
    store
        .db()
        .waiting_items()
        .epic_id()
        .filter(epic)
        .find(|i| i.about == DOWN_ABOUT)
        .expect("the keeps-dying item")
}

#[test]
fn a_switch_on_writes_the_switch_and_its_reason_in_one_write() {
    let store = setup();
    let epic = store.create_epic("alice", "E");

    switch_on(&store, epic, "task 4 is ready", false).expect("switch on");

    let switch = store.db().host_orchestrations().iter().find(|o| o.epic_id == epic).unwrap();
    assert_eq!(switch.start_rule, "may_mark_ready");
    let log = board_log(&store);
    assert_eq!(log.len(), 1, "{log:?}");
    assert_eq!(log[0].kind, BOARD_LOG_SWITCHED_ON);
    assert_eq!(log[0].epic_id, epic);
    assert_eq!(log[0].text, "task 4 is ready");
}

#[test]
fn a_switch_on_needs_a_reason_and_keeps_one_orchestrator_on_a_path() {
    let store = setup();
    let parent = store.create_epic("alice", "P");
    let child = store.create_sub_epic("alice", parent);

    let why = switch_on(&store, parent, " ", false).unwrap_err();
    assert!(why.contains("reason"), "{why}");
    switch_on(&store, child, "ready", false).expect("child on");
    let why = switch_on(&store, parent, "ready", false).unwrap_err();
    assert!(why.contains("below this one has an orchestrator"), "{why}");
    assert!(!switched(&store, parent));
}

#[test]
fn a_full_limit_raises_one_limit_full_item_per_epic_naming_it() {
    let store = setup();
    let epic = store.create_epic("alice", "Payments");

    switch_on(&store, epic, "task 4 is ready", true).expect("raise");
    switch_on(&store, epic, "task 4 is ready", true).expect("raise again");

    assert!(!switched(&store, epic));
    let items = own_items(&store);
    assert_eq!(items.len(), 1, "{items:?}");
    let item = &items[0];
    assert_eq!(
        item.about,
        format!("limit full: no slot to switch on the orchestrator of epic #{} (Payments)", spacetimedb::Uuid::from_u128(epic))
    );
    assert_eq!(item.tried, "task 4 is ready");
    assert!(!item.notified_at.is_empty());
    let options = item.options.clone().expect("options");
    assert_eq!(options.len(), 2);
    assert!(options[0].recommended && options[0].label == "Wait for a slot");
    assert_eq!(options[1].label, "Switch it on anyway");
    let raised: Vec<_> = board_log(&store)
        .into_iter()
        .filter(|e| e.kind == BOARD_LOG_RAISED)
        .collect();
    assert_eq!(raised.len(), 1);
    assert_eq!(raised[0].item_id, item.id);

    let other = store.create_epic("alice", "Other");
    switch_on(&store, other, "ready", true).expect("raise for another epic");
    assert_eq!(own_items(&store).len(), 2);
}

/// `has_open_own_item(about)` compares no host: a limit-full item raised
/// under one host stops a second one raised under another.
#[test]
fn a_limit_full_item_is_raised_once_whatever_host_the_call_names() {
    let store = setup();
    let epic = store.create_epic("alice", "Payments");

    switch_on_as(&store, epic, "ready", true).expect("raise");
    switch_on_as(&store, epic, "ready", true).expect("raise again");

    assert_eq!(own_items(&store).len(), 1, "{:?}", own_items(&store));
}

#[test]
fn an_unfinished_epic_goes_off_only_as_a_restructuring_move() {
    let store = setup();
    let (epic, _) = orchestrated(&store, "E");

    let why = switch_off(&store, epic, false).unwrap_err();
    assert!(why.starts_with(&format!("epic {} is not finished", spacetimedb::Uuid::from_u128(epic))), "{why}");
    assert!(switched(&store, epic));

    switch_off(&store, epic, true).expect("restructure");
    assert!(!switched(&store, epic));
    let last = board_log(&store).pop().expect("a line");
    assert_eq!(last.kind, BOARD_LOG_SWITCHED_OFF);
    assert_eq!(last.text, "tidy up");
}

#[test]
fn a_finished_epic_goes_off_once_its_summary_is_recorded() {
    let store = setup();
    let (epic, o) = orchestrated(&store, "E");
    start(&store, o.id).unwrap();
    finish(&store, epic);

    let why = switch_off(&store, epic, false).unwrap_err();
    assert!(why.contains("wait for its closing summary"), "{why}");

    store.advance_secs(1);
    store
        .call("alice", |ctx| record_orchestrator_summary(ctx, o.name.clone(), "all done".into()))
        .expect("summary");
    switch_off(&store, epic, false).expect("switch off");
    assert!(!switched(&store, epic));
}

#[test]
fn a_finished_epic_with_no_summary_goes_to_the_operator() {
    let store = setup();
    let (epic, o) = orchestrated(&store, "E");
    finish(&store, epic);

    let why = switch_off(&store, epic, false).unwrap_err();
    assert!(why.starts_with(&format!("epic {}'s orchestrator", spacetimedb::Uuid::from_u128(epic))), "{why}");
    assert!(why.contains("closing summary"), "{why}");
    start(&store, o.id).unwrap();
    let request = store.db().host_orchestrations().epic_id().filter(epic).next().unwrap().last_closed_at;
    store.call("alice", |ctx| end_orchestrator_session(ctx, o.id, false, request)).unwrap();
    switch_off(&store, epic, false).expect("raise");
    switch_off(&store, epic, false).expect("raise again");

    assert!(switched(&store, epic));
    let items = own_items(&store);
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(
        items[0].about,
        format!("epic #{} (E) is finished with no closing summary; switch its orchestrator off without one?", spacetimedb::Uuid::from_u128(epic))
    );
    let options = items[0].options.clone().expect("options");
    assert!(options[0].recommended && options[0].label == "Leave it on");
    assert_eq!(options[1].label, "I will switch it off");
}

/// B9: any open item of the epic stops the switch-off, whatever host the
/// item and the call name; the summary and the live check compare no host
/// either.
#[test]
fn an_open_item_under_any_host_stops_the_switch_off() {
    let store = setup();
    let (epic, o) = orchestrated(&store, "E");
    let task = store.create("alice", epic_task("t", epic, "backlog"));
    store
        .call("alice", |ctx| {
            raise_waiting_item(
                ctx,
                o.name.clone(),
                task,
                "which path?".into(),
                "read the code".into(),
                vec![
                    WaitingItemOption { label: "a".into(), leads_to: "a".into(), recommended: true },
                    WaitingItemOption { label: "b".into(), leads_to: "b".into(), recommended: false },
                ],
            )
        })
        .expect("raise");

    switch_off_as(&store, epic, true).expect("raise own item");
    assert!(switched(&store, epic));
    assert_eq!(own_items(&store).len(), 1);
}

/// A summary logged under the orchestrator's host lets a switch-off that
/// names another host through, and a running orchestrator stops it.
#[test]
fn a_finished_epics_summary_counts_whatever_host_the_call_names() {
    let store = setup();
    let (epic, o) = orchestrated(&store, "E");
    start(&store, o.id).unwrap();
    finish(&store, epic);

    let why = switch_off_as(&store, epic, false).unwrap_err();
    assert!(why.contains("wait for its closing summary"), "{why}");

    store.advance_secs(1);
    store
        .call("alice", |ctx| record_orchestrator_summary(ctx, o.name.clone(), "all done".into()))
        .expect("summary");
    switch_off_as(&store, epic, false).expect("switch off");
    assert!(!switched(&store, epic));
}

#[test]
fn an_epic_with_an_open_item_here_is_not_switched_off() {
    let store = setup();
    let (epic, o) = orchestrated(&store, "E");
    let task = store.create("alice", epic_task("t", epic, "backlog"));
    store
        .call("alice", |ctx| {
            raise_waiting_item(
                ctx,
                o.name.clone(),
                task,
                "which path?".into(),
                "read the code".into(),
                vec![
                    WaitingItemOption { label: "a".into(), leads_to: "a".into(), recommended: true },
                    WaitingItemOption { label: "b".into(), leads_to: "b".into(), recommended: false },
                ],
            )
        })
        .expect("raise");

    switch_off(&store, epic, true).expect("raise own item");

    assert!(switched(&store, epic));
    let open: Vec<_> = store
        .db()
        .waiting_items()
        .epic_id()
        .filter(epic)
        .filter(|i| i.resolved_at.is_empty())
        .collect();
    assert_eq!(open.len(), 1, "the epic's item stays open");
    let own = own_items(&store);
    assert_eq!(own.len(), 1, "{own:?}");
    assert!(own[0].about.contains("has open items"), "{}", own[0].about);
}

#[test]
fn the_board_orchestrator_restarts_a_keeps_dying_orchestrator_once_more() {
    let store = setup();
    let (_, o) = orchestrated(&store, "E");

    let why = board_restart(&store, o.id).unwrap_err();
    assert!(why.contains("has not died twice in a row"), "{why}");

    died_twice(&store, o.id);
    board_restart(&store, o.id).expect("restart once more");
    let row = orchestrator(&store, o.epic_id);
    assert!(row.board_restarted && !row.restarted_once && row.session_died);
    let last = board_log(&store).pop().expect("a line");
    assert_eq!(last.kind, BOARD_LOG_RESTARTED);
    assert_eq!(last.epic_id, o.epic_id);
    assert_eq!(last.text, "restarted once more");

    store.advance_secs(1);
    start(&store, o.id).expect("the one more start");
    end(&store, o.id, true).unwrap();
    let why = board_restart(&store, o.id).unwrap_err();
    assert!(why.contains("once already"), "{why}");
}

#[test]
fn a_restarted_session_that_worked_ends_the_bout() {
    let store = setup();
    let (_, o) = orchestrated(&store, "E");
    died_twice(&store, o.id);
    board_restart(&store, o.id).unwrap();
    store.advance_secs(1);
    start(&store, o.id).unwrap();
    turn(&store, &o.name).unwrap();

    end(&store, o.id, true).unwrap();
    start(&store, o.id).unwrap();
    end(&store, o.id, true).unwrap();

    board_restart(&store, o.id).expect("a new bout gets its restart");
}

#[test]
fn the_operators_restart_clears_the_board_orchestrators_restart() {
    let store = setup();
    let (_, o) = orchestrated(&store, "E");
    died_twice(&store, o.id);
    board_restart(&store, o.id).unwrap();

    store
        .call("alice", |ctx| restart_orchestrator(ctx, o.id))
        .expect("operator restart");

    assert!(!orchestrator(&store, o.epic_id).board_restarted);
}

#[test]
fn the_keeps_dying_item_is_resolved_once_the_restarted_orchestrator_worked() {
    let store = setup();
    let (epic, o) = orchestrated(&store, "E");
    died_twice(&store, o.id);
    let item = down_item(&store, epic, o.id);

    let why = resolve_down(&store, item.id).unwrap_err();
    assert!(why.contains("did not restart"), "{why}");

    board_restart(&store, o.id).unwrap();
    store.advance_secs(1);
    start(&store, o.id).unwrap();
    let why = resolve_down(&store, item.id).unwrap_err();
    assert!(why.contains("completed no turn"), "{why}");

    store.advance_secs(1);
    turn(&store, &o.name).unwrap();
    resolve_down(&store, item.id).expect("resolve");

    let item = store.db().waiting_items().id().find(item.id).expect("item");
    assert!(!item.resolved_at.is_empty());
    assert!(!orchestrator(&store, epic).board_restarted);
}

#[test]
fn only_the_keeps_dying_item_is_resolved_this_way() {
    let store = setup();
    let epic = store.create_epic("alice", "E");
    switch_on(&store, epic, "ready", true).unwrap();
    let own = own_items(&store).pop().expect("own item");

    let why = resolve_down(&store, own.id).unwrap_err();
    assert!(why.contains("not an orchestrator's keeps-dying item"), "{why}");
}

#[test]
fn reordering_a_new_close_cannot_reuse_an_old_summary() {
    let store = setup();
    let (epic, o) = orchestrated(&store, "E");
    start(&store, o.id).unwrap();
    finish(&store, epic);
    let old_stamp = store.epic(epic).completed_at;
    store.advance_secs(1);
    store.call("alice", |ctx| record_orchestrator_summary(ctx, o.name.clone(), "old".into())).unwrap();
    store.call("alice", |ctx| patch_epic(ctx, epic, epic_status_patch("backlog"))).unwrap();
    store.advance_secs(1);
    finish(&store, epic);
    store.call("alice", |ctx| patch_epic(ctx, epic, EpicPatch {
        completed_at: Some(old_stamp),
        ..EpicPatch::default()
    })).unwrap();
    let why = switch_off(&store, epic, false).unwrap_err();
    assert!(why.contains("wait for its closing summary"), "{why}");
}
