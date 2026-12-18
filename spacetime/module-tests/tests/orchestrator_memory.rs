//! An orchestrated epic's memory: its log, its notes and the items that wait
//! for the operator (`core.allium: OrchestratorLogEntry`, `EpicNote`,
//! `WaitingItem`; `orchestrators.allium: OrchestratorStartsATask`,
//! `OrchestratorAnswersAnAgent`, `OrchestratorPassesOnToTheOperator`,
//! `WaitingItemResolved`, `TaskEndLeavesItsItemsOpen`,
//! `DeletedTaskLeavesItsItemsOpen`, `OrchestratorRecordsItsSummary`,
//! `OrchestratorThatKeepsDyingWaitsForTheOperator`, `WriteEpicNote`,
//! `ChangeEpicNote`, `RemoveEpicNote`, `SwitchOrchestratorOff`,
//! `DeletingAnEpicRemovesItsOrchestratorMemory`, the session entries),
//! run against the in-memory store.

use crate::common::*;
use dispatch_spacetime_module::*;
#[allow(unused_imports)]
use spacetimedb::Table;

const HOST: &str = "host-a";

/// An orchestrated epic with one backlog task and its orchestrator on HOST:
/// (epic, task, orchestrator).
fn setup(store: &Store) -> (u128, u128, Orchestrator) {
    let epic = store.create_epic("alice", "E");
    let task = store.create("alice", epic_task("t", epic, "backlog"));
    store
        .call("alice", |ctx| switch_orchestrator_on(ctx, epic, None, None))
        .expect("switch on");
    store
        .call("alice", |ctx| {
            ensure_orchestrator(ctx, epic)
        })
        .expect("ensure");
    let o = store
        .db()
        .orchestrators()
        .epic_id()
        .filter(epic)
        .next()
        .expect("the orchestrator");
    (epic, task, o)
}

fn log(store: &Store, epic: u128) -> Vec<OrchestratorLogEntry> {
    let mut all: Vec<_> = store.db().orchestrator_log().epic_id().filter(epic).collect();
    all.sort_by_key(|e| e.id);
    all
}

fn items(store: &Store, epic: u128) -> Vec<WaitingItem> {
    store.db().waiting_items().epic_id().filter(epic).collect()
}

fn notes(store: &Store, epic: u128) -> Vec<EpicNote> {
    store.db().epic_notes().epic_id().filter(epic).collect()
}

fn option(label: &str, recommended: bool) -> WaitingItemOption {
    WaitingItemOption {
        label: label.into(),
        leads_to: format!("{label}: what follows"),
        recommended,
    }
}

fn two_options() -> Vec<WaitingItemOption> {
    vec![
        option("keep it one more release", true),
        option("drop it now", false),
    ]
}

fn raise_with(
    store: &Store,
    name: &str,
    task: u128,
    options: Vec<WaitingItemOption>,
) -> Result<(), String> {
    store.call("alice", |ctx| {
        raise_waiting_item(
            ctx,
            name.into(),
            task,
            "may I drop the column?".into(),
            "read the migration".into(),
            options,
        )
    })
}

fn raise(store: &Store, name: &str, task: u128) -> Result<(), String> {
    raise_with(store, name, task, two_options())
}

fn answer(store: &Store, id: i64, option: i64, text: &str) -> Result<(), String> {
    answer_by(store, "alice", id, option, text, ANSWERED_BY_OPERATOR, "")
}

fn answer_by(
    store: &Store,
    caller: &str,
    id: i64,
    option: i64,
    text: &str,
    by: &str,
    rule: &str,
) -> Result<(), String> {
    answer_on(store, caller, id, option, text, by, rule)
}

#[allow(clippy::too_many_arguments)]
fn answer_on(
    store: &Store,
    caller: &str,
    id: i64,
    option: i64,
    text: &str,
    by: &str,
    rule: &str,
) -> Result<(), String> {
    store.call(caller, |ctx| {
        answer_waiting_item(ctx, id, option, text.into(), by.into(), rule.into())
    })
}

const RULE: &str = "board.md:3 \"Answer wrap-up questions with rebase\"";

fn done(store: &Store, task: u128) {
    store
        .call("alice", |ctx| {
            patch_task(ctx, task, status_patch("done"), "operator".to_string())
        })
        .expect("done");
}

#[test]
fn an_orchestrators_start_writes_its_reason_in_the_same_write() {
    let store = Store::new();
    let (epic, task, o) = setup(&store);

    store
        .call("alice", |ctx| {
            mark_task_ready(ctx, task, "operator".into(), String::new())?;
            orchestrator_request_dispatch(ctx, task, o.name.clone(), "first step".into())
        })
        .expect("start");

    let entries = log(&store, epic);
    assert_eq!(entries.len(), 1, "{entries:?}");
    assert_eq!(entries[0].kind, LOG_STARTED_TASK);
    assert_eq!(entries[0].task_id, task);
    assert_eq!(entries[0].text, "first step");
    assert_eq!(entries[0].host, "");
    assert!(!entries[0].at.is_empty());
    assert_eq!(store.task(task).status, "running");
}

#[test]
fn a_refused_start_leaves_no_entry() {
    let store = Store::new();
    let (epic, task, o) = setup(&store);
    done(&store, task);

    let why = store
        .call("alice", |ctx| {
            orchestrator_request_dispatch(ctx, task, o.name.clone(), "again".into())
        })
        .unwrap_err();

    assert!(!why.is_empty());
    assert!(log(&store, epic).is_empty());
}

#[test]
fn a_start_needs_a_reason_and_a_known_orchestrator() {
    let store = Store::new();
    let (_, task, o) = setup(&store);

    let blank = store
        .call("alice", |ctx| {
            orchestrator_request_dispatch(ctx, task, o.name.clone(), " ".into())
        })
        .unwrap_err();
    assert!(blank.contains("the reason must not be empty"), "{blank}");

    let unknown = store
        .call("alice", |ctx| {
            orchestrator_request_dispatch(ctx, task, "nobody".into(), "r".into())
        })
        .unwrap_err();
    assert!(unknown.contains("no orchestrator is named nobody"), "{unknown}");
    assert_eq!(store.task(task).status, "backlog");
}

fn close(store: &Store, task: u128, name: &str, reason: &str) -> Result<(), String> {
    store.call("alice", |ctx| {
        orchestrator_close_task(ctx, task, name.into(), reason.into())
    })
}

/// `OrchestratorClosesATask`: the close and its `closed_task` entry are one
/// write.
#[test]
fn an_orchestrators_close_writes_its_reason_in_the_same_write() {
    let store = Store::new();
    let (epic, task, o) = setup(&store);

    close(&store, task, &o.name, "scoped out by the operator").expect("close");

    assert_eq!(store.task(task).status, "done");
    let entries = log(&store, epic);
    assert_eq!(entries.len(), 1, "{entries:?}");
    assert_eq!(entries[0].kind, LOG_CLOSED_TASK);
    assert_eq!(entries[0].task_id, task);
    assert_eq!(entries[0].text, "scoped out by the operator");
    assert_eq!(entries[0].host, "");
}

/// A task of a sub-epic is the orchestrator's too: it covers the subtree.
#[test]
fn an_orchestrator_closes_a_task_of_a_sub_epic() {
    let store = Store::new();
    let (epic, _, o) = setup(&store);
    let child = store.create_sub_epic("alice", epic);
    let task = store.create("alice", epic_task("c", child, "backlog"));

    close(&store, task, &o.name, "obsolete").expect("close");

    assert_eq!(store.task(task).status, "done");
    assert_eq!(log(&store, epic).len(), 1);
}

#[test]
fn an_orchestrator_cannot_close_a_task_outside_its_epic() {
    let store = Store::new();
    let (epic, _, o) = setup(&store);
    let other_epic = store.create_epic("alice", "Other");
    let outside = store.create("alice", epic_task("x", other_epic, "backlog"));

    let why = close(&store, outside, &o.name, "r").unwrap_err();

    assert!(why.contains(&format!("task {} is not in epic {}", spacetimedb::Uuid::from_u128(outside), spacetimedb::Uuid::from_u128(epic))), "{why}");
    assert_eq!(store.task(outside).status, "backlog");
    assert!(log(&store, epic).is_empty());
}

#[test]
fn an_orchestrator_cannot_close_a_task_of_no_epic() {
    let store = Store::new();
    let (epic, _, o) = setup(&store);
    let loose = store.create("alice", user_task("loose", "alice"));

    let why = close(&store, loose, &o.name, "r").unwrap_err();

    assert!(why.contains(&format!("task {} is not in epic {}", spacetimedb::Uuid::from_u128(loose), spacetimedb::Uuid::from_u128(epic))), "{why}");
    assert_eq!(store.task(loose).status, "backlog");
    assert!(log(&store, epic).is_empty());
}

fn patch(store: &Store, task: u128, patch: TaskPatch) {
    store
        .call("alice", |ctx| {
            patch_task(ctx, task, patch, "operator".to_string())
        })
        .expect("patch");
}

/// D6: a close would kill a live agent, so the store refuses it and points
/// the orchestrator at a waiting item.
#[test]
fn an_orchestrator_cannot_close_a_task_with_a_live_agent() {
    let store = Store::new();
    let (epic, task, o) = setup(&store);
    dispatch_to_running(&store, task);

    let why = close(&store, task, &o.name, "obsolete").unwrap_err();

    assert!(why.contains(&format!("task {} has a live agent", spacetimedb::Uuid::from_u128(task))), "{why}");
    assert!(why.contains("raise a waiting item"), "{why}");
    assert_eq!(store.task(task).status, "running");
    assert!(log(&store, epic)
        .iter()
        .all(|e| e.kind != LOG_CLOSED_TASK));
    assert!(store
        .db()
        .session_requests()
        .iter()
        .all(|r| r.task_id != task));
}

/// A task whose agent has gone (no window) is closed: nothing is torn down.
#[test]
fn an_orchestrator_closes_a_running_task_with_no_window() {
    let store = Store::new();
    let (_, task, o) = setup(&store);
    dispatch_to_running(&store, task);
    patch(
        &store,
        task,
        TaskPatch {
            tmux_window: Some(String::new()),
            ..TaskPatch::default()
        },
    );

    close(&store, task, &o.name, "obsolete").expect("close");

    assert_eq!(store.task(task).status, "done");
}

/// D6: a close would close the task's PR, so the store refuses it.
#[test]
fn an_orchestrator_cannot_close_a_task_with_a_pr() {
    let store = Store::new();
    let (epic, task, o) = setup(&store);
    patch(
        &store,
        task,
        TaskPatch {
            url: Some("https://github.com/a/b/pull/1".into()),
            url_type: Some("pr".into()),
            ..TaskPatch::default()
        },
    );

    let why = close(&store, task, &o.name, "obsolete").unwrap_err();

    assert!(why.contains(&format!("task {} has a PR", spacetimedb::Uuid::from_u128(task))), "{why}");
    assert!(why.contains("raise a waiting item"), "{why}");
    assert_eq!(store.task(task).status, "backlog");
    assert!(log(&store, epic).is_empty());
}

/// One machine: a task whose row names another host is closed like any other.
#[test]
fn an_orchestrator_closes_a_task_naming_another_host() {
    let store = Store::new();
    let (epic, task, o) = setup(&store);
    let row = store.task(task);
    store.db().tasks().id().update(Task {
        host: "host-b".into(),
        ..row
    });

    close(&store, task, &o.name, "obsolete").expect("close");

    assert_eq!(store.task(task).status, "done");
    assert_eq!(log(&store, epic).len(), 1);
}

/// A status write by `name` through the board's `update_task`, as
/// `task_update` sends one.
fn orchestrator_update(store: &Store, task: u128, name: &str, patch: TaskPatch) -> Result<(), String> {
    store.call("alice", |ctx| {
        update_task(
            ctx,
            task,
            None,
            String::new(),
            patch,
            String::new(),
            None,
            orchestrator_actor(name),
        )
    })
}

/// Y2: a move back to backlog by an orchestrator would kill a live agent's
/// window, so the store refuses it as it refuses the close.
#[test]
fn an_orchestrators_move_to_backlog_cannot_kill_a_live_agent() {
    let store = Store::new();
    let (_, task, o) = setup(&store);
    dispatch_to_running(&store, task);
    let window = held_window(&store, task);
    assert!(!window.is_empty());

    for status in ["backlog", "done"] {
        let why = orchestrator_update(&store, task, &o.name, status_patch(status)).unwrap_err();

        assert!(
            why.contains(&format!("task {} has a live agent in window {window}", spacetimedb::Uuid::from_u128(task))),
            "{why}"
        );
        assert!(why.contains("raise a waiting item"), "{why}");
    }
    assert_eq!(store.task(task).status, "running");
    assert_eq!(held_window(&store, task), window);
    assert!(store
        .db()
        .session_requests()
        .iter()
        .all(|r| r.task_id != task));
}

/// One machine: a task whose row names another host, with no live window, is
/// moved back like any other.
#[test]
fn an_orchestrators_move_to_backlog_of_a_task_naming_another_host_lands() {
    let store = Store::new();
    let (_, task, o) = setup(&store);
    let row = store.task(task);
    store.db().tasks().id().update(Task {
        status: "running".into(),
        host: "host-b".into(),
        ..row
    });

    orchestrator_update(&store, task, &o.name, status_patch("backlog")).expect("move");

    assert_eq!(store.task(task).status, "backlog");
}

/// Only a move that gives up the launch is held back: an orchestrator may
/// still edit a working task, and move one whose agent has gone.
#[test]
fn an_orchestrators_other_writes_of_a_running_task_go_through() {
    let store = Store::new();
    let (_, task, o) = setup(&store);
    dispatch_to_running(&store, task);

    orchestrator_update(
        &store,
        task,
        &o.name,
        TaskPatch {
            title: Some("sharper".into()),
            ..TaskPatch::default()
        },
    )
    .expect("an edit kills nothing");
    patch(
        &store,
        task,
        TaskPatch {
            tmux_window: Some(String::new()),
            ..TaskPatch::default()
        },
    );
    orchestrator_update(&store, task, &o.name, status_patch("backlog"))
        .expect("no window to kill");

    assert_eq!(store.task(task).status, "backlog");
}

#[test]
fn a_close_needs_a_reason_and_a_known_orchestrator() {
    let store = Store::new();
    let (epic, task, o) = setup(&store);

    let blank = close(&store, task, &o.name, " ").unwrap_err();
    assert!(blank.contains("the reason must not be empty"), "{blank}");
    let unknown = close(&store, task, "nobody", "r").unwrap_err();
    assert!(unknown.contains("no orchestrator is named nobody"), "{unknown}");

    assert_eq!(store.task(task).status, "backlog");
    assert!(log(&store, epic).is_empty());
}

#[test]
fn an_orchestrator_cannot_start_a_task_outside_its_epic() {
    let store = Store::new();
    let (epic, _, o) = setup(&store);
    let other_epic = store.create_epic("alice", "Other");
    let outside = store.create("alice", epic_task("x", other_epic, "backlog"));

    let why = store
        .call("alice", |ctx| {
            orchestrator_request_dispatch(ctx, outside, o.name.clone(), "r".into())
        })
        .unwrap_err();

    assert!(why.contains(&format!("task {} is not in epic {}", spacetimedb::Uuid::from_u128(outside), spacetimedb::Uuid::from_u128(epic))), "{why}");
    assert_eq!(store.task(outside).status, "backlog");
    assert!(log(&store, epic).is_empty());
}

/// `orchestrators.allium: SameRulesAsAPerson`.
#[test]
fn an_orchestrator_starts_a_phoenix_task_like_any_other() {
    let store = Store::new();
    let (epic, _, o) = setup(&store);
    let phoenix = store.create(
        "alice",
        Task {
            phoenix: true,
            ..epic_task("p", epic, "backlog")
        },
    );

    store
        .call("alice", |ctx| {
            mark_task_ready(ctx, phoenix, "operator".into(), String::new())?;
            orchestrator_request_dispatch(ctx, phoenix, o.name.clone(), "r".into())
        })
        .expect("the orchestrator's start");

    assert_eq!(store.task(phoenix).status, "running");
    assert_eq!(log(&store, epic).len(), 1);
}

/// `orchestrators.allium: SameRulesAsAPerson`; `schedules.allium`, S8.
#[test]
fn an_orchestrator_may_start_a_task_before_its_scheduled_time() {
    let store = Store::new();
    let (epic, _, o) = setup(&store);
    let scheduled = store.create(
        "alice",
        Task {
            schedule: "* * * * *".into(),
            ..epic_task("s", epic, "backlog")
        },
    );
    assert!(!store.task(scheduled).next_due.is_empty(), "create arms it");

    store
        .call("alice", |ctx| {
            mark_task_ready(ctx, scheduled, "operator".into(), String::new())?;
            orchestrator_request_dispatch(ctx, scheduled, o.name.clone(), "r".into())
        })
        .expect("the orchestrator's start");

    assert_eq!(store.task(scheduled).status, "running");
    assert_eq!(log(&store, epic).len(), 1);
}

#[test]
fn an_answer_is_logged_on_its_task() {
    let store = Store::new();
    let (epic, task, o) = setup(&store);

    store
        .call("alice", |ctx| {
            record_orchestrator_answer(
                ctx,
                o.name.clone(),
                task,
                "rebase or pr?".into(),
                "rebase".into(),
                "the epic says rebase".into(),
            )
        })
        .expect("answer");

    let entry = log(&store, epic).pop().expect("an entry");
    assert_eq!(entry.kind, LOG_ANSWERED);
    assert_eq!(entry.task_id, task);
    assert_eq!(entry.question, "rebase or pr?");
    assert_eq!(entry.text, "rebase — the epic says rebase");
}

#[test]
fn an_answer_about_a_task_outside_the_epic_is_refused() {
    let store = Store::new();
    let (epic, _, o) = setup(&store);
    let other_epic = store.create_epic("alice", "Other");
    let outside = store.create("alice", epic_task("x", other_epic, "backlog"));

    let why = store
        .call("alice", |ctx| {
            record_orchestrator_answer(ctx, o.name.clone(), outside, "q".into(), "a".into(), "r".into())
        })
        .unwrap_err();

    assert!(why.contains(&format!("task {} is not in epic {}", spacetimedb::Uuid::from_u128(outside), spacetimedb::Uuid::from_u128(epic))), "{why}");
}

#[test]
fn a_raised_item_writes_its_passed_on_entry() {
    let store = Store::new();
    let (epic, task, o) = setup(&store);

    raise(&store, &o.name, task).expect("raise");

    let item = items(&store, epic).pop().expect("an item");
    assert_eq!(item.task_id, task);
    assert_eq!(item.host, "");
    assert!(item.resolved_at.is_empty() && !item.raised_at.is_empty());
    assert_eq!(item.options, Some(two_options()));
    assert_eq!(item.recommendation, "");
    assert!(item.answered_at.is_empty());
    let entry = log(&store, epic).pop().expect("an entry");
    assert_eq!(entry.kind, LOG_PASSED_ON);
    assert_eq!(entry.question, "may I drop the column?");
    assert_eq!(entry.text, "keep it one more release");
}

/// `core.allium: WaitingItemOptionsAreAChoice`: 2 to 4 options, exactly one
/// recommended, each with a label and what it leads to.
#[test]
fn an_item_without_a_real_choice_is_refused() {
    let store = Store::new();
    let (epic, task, o) = setup(&store);
    let refused = |options: Vec<WaitingItemOption>| raise_with(&store, &o.name, task, options).unwrap_err();

    assert_eq!(
        refused(vec![option("a", true)]),
        "a waiting item needs 2 to 4 options, not 1"
    );
    assert_eq!(
        refused((0..5).map(|i| option(&i.to_string(), i == 0)).collect()),
        "a waiting item needs 2 to 4 options, not 5"
    );
    assert_eq!(
        refused(vec![option("a", false), option("b", false)]),
        "a waiting item needs exactly one recommended option, not 0"
    );
    assert_eq!(
        refused(vec![option("a", true), option("b", true)]),
        "a waiting item needs exactly one recommended option, not 2"
    );
    let mut blank_label = two_options();
    blank_label[1].label = " ".into();
    assert_eq!(refused(blank_label), "option 2's label must not be empty");
    let mut blank_leads_to = two_options();
    blank_leads_to[0].leads_to = "".into();
    assert_eq!(
        refused(blank_leads_to),
        "what option 1 leads to must not be empty"
    );
    assert!(items(&store, epic).is_empty());
}

/// `orchestrators.allium: OperatorAnswersAWaitingItem`: the answer is set
/// once, the item stays open, and a second answer is refused.
#[test]
fn an_answer_is_stored_once_and_leaves_the_item_open() {
    let store = Store::new();
    let (epic, task, o) = setup(&store);
    raise(&store, &o.name, task).expect("raise");
    let id = items(&store, epic)[0].id;

    answer(&store, id, 2, "  but tell the team first ").expect("answer");

    let item = items(&store, epic).pop().expect("the item");
    assert!(!item.answered_at.is_empty());
    assert_eq!(item.answer_option, 2);
    assert_eq!(item.answer_text, "but tell the team first");
    assert!(item.resolved_at.is_empty(), "still open");
    assert_eq!(
        answer(&store, id, 1, "").unwrap_err(),
        format!("waiting item {id} is already answered")
    );
    assert_eq!(items(&store, epic)[0].answer_option, 2);
}

#[test]
fn an_answer_needs_an_option_or_a_text() {
    let store = Store::new();
    let (epic, task, o) = setup(&store);
    raise(&store, &o.name, task).expect("raise");
    let id = items(&store, epic)[0].id;

    assert_eq!(
        answer(&store, id, 0, "   ").unwrap_err(),
        "an answer needs an option or a text"
    );
    assert_eq!(
        answer(&store, id, 3, "").unwrap_err(),
        format!("waiting item {id} has 2 options; there is no option 3")
    );
    assert_eq!(
        answer(&store, id, -1, "").unwrap_err(),
        format!("waiting item {id} has 2 options; there is no option -1")
    );
    answer(&store, id, 0, "do neither").expect("a text alone");
    let item = items(&store, epic).pop().expect("the item");
    assert_eq!((item.answer_option, item.answer_text.as_str()), (0, "do neither"));
}

#[test]
fn a_resolved_or_unknown_item_takes_no_answer() {
    let store = Store::new();
    let (epic, task, o) = setup(&store);
    raise(&store, &o.name, task).expect("raise");
    let id = items(&store, epic)[0].id;
    store
        .call("alice", |ctx| resolve_waiting_item(ctx, id))
        .expect("resolve");

    assert_eq!(
        answer(&store, id, 1, "").unwrap_err(),
        format!("waiting item {id} is already resolved")
    );
    assert_eq!(
        answer(&store, 9999, 1, "").unwrap_err(),
        "waiting item 9999 does not exist"
    );
    assert!(items(&store, epic)[0].answered_at.is_empty());
}

/// `WaitingItemResolved` requires an open item: a second resolve is refused
/// and keeps the first stamp.
#[test]
fn resolving_a_resolved_item_is_refused() {
    let store = Store::new();
    let (epic, task, o) = setup(&store);
    raise(&store, &o.name, task).expect("raise");
    let id = items(&store, epic)[0].id;

    store
        .call("alice", |ctx| resolve_waiting_item(ctx, id))
        .expect("resolve");
    let first = items(&store, epic)[0].resolved_at.clone();
    assert!(!first.is_empty());
    store.advance_secs(5);
    let why = store
        .call("alice", |ctx| resolve_waiting_item(ctx, id))
        .unwrap_err();

    assert_eq!(why, format!("waiting item {id} is already resolved"));
    assert_eq!(items(&store, epic)[0].resolved_at, first);
}

/// The operator answers an item of a task that has finished, and the
/// orchestrator resolves it once it has acted on the answer.
#[test]
fn a_finished_task_leaves_its_items_open() {
    let store = Store::new();
    let (epic, task, o) = setup(&store);
    raise(&store, &o.name, task).expect("raise");
    let id = items(&store, epic)[0].id;

    done(&store, task);

    assert!(items(&store, epic)[0].resolved_at.is_empty());
    answer(&store, id, 1, "").expect("an answer after the task finished");
    store
        .call("alice", |ctx| resolve_waiting_item(ctx, id))
        .expect("resolve");
    assert!(!items(&store, epic)[0].resolved_at.is_empty());
}

#[test]
fn a_deleted_task_leaves_its_items_open() {
    let store = Store::new();
    let (epic, task, o) = setup(&store);
    raise(&store, &o.name, task).expect("raise");
    let id = items(&store, epic)[0].id;
    done(&store, task);

    store
        .call("alice", |ctx| delete_task(ctx, task))
        .expect("delete");

    let item = items(&store, epic).into_iter().find(|i| i.id == id).expect("kept");
    assert!(item.resolved_at.is_empty());
    assert_eq!(item.task_id, task);
    answer(&store, id, 1, "").expect("an answer after the task went");
}

#[test]
fn switching_off_resolves_the_epics_items_and_keeps_its_memory() {
    let store = Store::new();
    let (epic, task, o) = setup(&store);
    raise(&store, &o.name, task).expect("raise");
    store
        .call("alice", |ctx| {
            write_epic_note(ctx, o.name.clone(), None, "v3 next".into())
        })
        .expect("note");

    store
        .call("alice", |ctx| switch_orchestrator_off(ctx, epic))
        .expect("off");

    assert!(items(&store, epic).iter().all(|i| !i.resolved_at.is_empty()));
    assert_eq!(notes(&store, epic).len(), 1);
    assert!(!log(&store, epic).is_empty());
}

#[test]
fn deleting_the_epic_removes_its_memory() {
    let store = Store::new();
    let (epic, task, o) = setup(&store);
    raise(&store, &o.name, task).expect("raise");
    store
        .call("alice", |ctx| {
            write_epic_note(ctx, o.name.clone(), None, "v3 next".into())
        })
        .expect("note");
    done(&store, task);

    store
        .call("alice", |ctx| delete_epic(ctx, epic, targets(ctx, &[], &[epic])))
        .expect("delete epic");

    assert!(items(&store, epic).is_empty());
    assert!(notes(&store, epic).is_empty());
    assert!(log(&store, epic).is_empty());
}

#[test]
fn notes_are_written_changed_and_removed_by_their_orchestrator() {
    let store = Store::new();
    let (epic, _, o) = setup(&store);

    store
        .call("alice", |ctx| {
            write_epic_note(ctx, o.name.clone(), None, "use v3".into())
        })
        .expect("write");
    let note = notes(&store, epic).pop().expect("a note");
    assert!(!note.done && !note.written_at.is_empty());

    store
        .call("alice", |ctx| {
            change_epic_note(ctx, o.name.clone(), note.id, Some("use v4".into()), Some(true))
        })
        .expect("change");
    let changed = notes(&store, epic).pop().expect("the note");
    assert_eq!((changed.text.as_str(), changed.done), ("use v4", true));

    let nothing = store
        .call("alice", |ctx| {
            change_epic_note(ctx, o.name.clone(), note.id, None, None)
        })
        .unwrap_err();
    assert!(nothing.contains("needs its text, its done tick, or both"), "{nothing}");

    store
        .call("alice", |ctx| {
            remove_epic_note(ctx, o.name.clone(), note.id)
        })
        .expect("remove");
    assert!(notes(&store, epic).is_empty());
}

#[test]
fn another_epics_orchestrator_cannot_touch_a_note() {
    let store = Store::new();
    let (_, _, o) = setup(&store);
    let other = store.create_epic("alice", "Other");
    store.create("alice", epic_task("y", other, "backlog"));
    store
        .call("alice", |ctx| {
            switch_orchestrator_on(ctx, other, None, None)
        })
        .expect("switch on");
    store
        .call("alice", |ctx| {
            ensure_orchestrator(ctx, other)
        })
        .expect("ensure");
    let theirs = store.db().orchestrators().epic_id().filter(other).next().unwrap();
    store
        .call("alice", |ctx| {
            write_epic_note(ctx, o.name.clone(), None, "mine".into())
        })
        .expect("write");
    let note = store.db().epic_notes().iter().next().unwrap().id;

    let why = store
        .call("alice", |ctx| {
            remove_epic_note(ctx, theirs.name.clone(), note)
        })
        .unwrap_err();

    assert!(why.contains(&format!("note {note} belongs to epic")), "{why}");
}

#[test]
fn the_summary_waits_for_a_done_epic() {
    let store = Store::new();
    let (epic, task, o) = setup(&store);

    let early = store
        .call("alice", |ctx| {
            record_orchestrator_summary(ctx, o.name.clone(), "all done".into())
        })
        .unwrap_err();
    assert!(early.contains("is not done"), "{early}");

    done(&store, task);
    assert!(store.call("alice", |ctx| record_orchestrator_summary(ctx, o.name.clone(), "too early".into())).is_err());
    store.call("alice", |ctx| patch_epic(ctx, epic, epic_status_patch("done"))).unwrap();
    store
        .call("alice", |ctx| {
            record_orchestrator_summary(ctx, o.name.clone(), "all done".into())
        })
        .expect("summary");

    let entry = log(&store, epic).pop().expect("an entry");
    assert_eq!((entry.kind.as_str(), entry.text.as_str()), (LOG_SUMMARY, "all done"));
}

#[test]
fn the_session_writes_its_start_and_end() {
    let store = Store::new();
    let (epic, _, o) = setup(&store);

    store
        .call("alice", |ctx| {
            start_orchestrator_session(ctx, o.id, false)
        })
        .expect("start");
    store
        .call("alice", |ctx| {
            end_orchestrator_session(ctx, o.id, true, String::new())
        })
        .expect("died");
    store
        .call("alice", |ctx| {
            start_orchestrator_session(ctx, o.id, true)
        })
        .expect("restart");
    store
        .call("alice", |ctx| {
            end_orchestrator_session(ctx, o.id, false, String::new())
        })
        .expect("end");

    let texts: Vec<_> = log(&store, epic)
        .into_iter()
        .map(|e| (e.kind, e.text))
        .collect();
    let session = |t: &str| (LOG_SESSION.to_string(), t.to_string());
    assert_eq!(
        texts,
        vec![
            session(SESSION_STARTED),
            session(SESSION_DIED),
            session(SESSION_RESUMED),
            session(SESSION_ENDED)
        ]
    );
}

#[test]
fn an_orchestrator_that_keeps_dying_raises_one_item() {
    let store = Store::new();
    let (epic, _, o) = setup(&store);
    let down = |store: &Store| {
        store
            .call("alice", |ctx| {
                raise_orchestrator_down_item(ctx, o.id)
            })
            .expect("raise down item")
    };

    down(&store);
    assert!(items(&store, epic).is_empty(), "not down yet");

    for _ in 0..2 {
        store
            .call("alice", |ctx| {
                start_orchestrator_session(ctx, o.id, false)
            })
            .expect("start");
        store
            .call("alice", |ctx| {
                end_orchestrator_session(ctx, o.id, true, String::new())
            })
            .expect("died");
    }
    down(&store);
    down(&store);

    let raised = items(&store, epic);
    assert_eq!(raised.len(), 1, "{raised:?}");
    assert_eq!(raised[0].task_id, 0);
    assert_eq!(raised[0].about, DOWN_ABOUT);
    assert_eq!(raised[0].options, None, "the board's item has no options");
    assert_eq!(raised[0].recommendation, DOWN_RECOMMENDATION);

    let id = raised[0].id;
    assert_eq!(
        answer(&store, id, 1, "").unwrap_err(),
        format!("waiting item {id} has 0 options; there is no option 1")
    );
    answer(&store, id, 0, "restart it after lunch").expect("a typed answer");
}

/// store-split.allium D11: a caller that does not own the orchestrator's host
/// writes its note.
#[test]
fn a_note_is_written_by_a_caller_that_does_not_own_the_host() {
    let store = Store::new();
    let (epic, _, o) = setup(&store);
    store.enrol("zed");

    store
        .call("zed", |ctx| write_epic_note(ctx, o.name.clone(), None, "x".into()))
        .expect("any caller may write");

    assert_eq!(notes(&store, epic).len(), 1);
}

#[test]
fn only_an_orchestrator_writes_its_memory() {
    let store = Store::new();
    let (_, task, _) = setup(&store);

    let why = raise(&store, "plain-session", task).unwrap_err();
    assert!(why.contains("no orchestrator is named plain-session"), "{why}");
    let why = store
        .call("alice", |ctx| {
            write_epic_note(ctx, "plain-session".into(), None, "x".into())
        })
        .unwrap_err();
    assert!(why.contains("no orchestrator is named plain-session"), "{why}");
}

/// `OperatorAnswersAWaitingItem`: the operator's answer says who gave it and
/// cites no rule (`core.allium: AnAnswerSaysWhoGaveIt`).
#[test]
fn the_operators_answer_is_stored_as_the_operators() {
    let store = Store::new();
    let (epic, task, o) = setup(&store);
    raise(&store, &o.name, task).expect("raise");
    let id = items(&store, epic)[0].id;
    assert_eq!(items(&store, epic)[0].answered_by, "", "unanswered");

    answer(&store, id, 1, "").expect("answer");

    let item = items(&store, epic).pop().expect("the item");
    assert_eq!(item.answered_by, ANSWERED_BY_OPERATOR);
    assert_eq!(item.answer_rule, "");
}

/// `core.allium: ABoardAnswerCitesItsRule`: the board orchestrator's
/// answer is stored with the rule it cites, trimmed.
#[test]
fn the_board_orchestrators_answer_is_stored_with_its_rule() {
    let store = Store::new();
    let (epic, task, o) = setup(&store);
    raise(&store, &o.name, task).expect("raise");
    let id = items(&store, epic)[0].id;

    answer_by(&store, "alice", id, 2, "", ANSWERED_BY_BOARD_ORCHESTRATOR, &format!("  {RULE} "))
        .expect("answer");

    let item = items(&store, epic).pop().expect("the item");
    assert_eq!(item.answered_by, ANSWERED_BY_BOARD_ORCHESTRATOR);
    assert_eq!(item.answer_rule, RULE);
    assert_eq!(item.answer_option, 2);
    assert!(item.resolved_at.is_empty(), "its orchestrator resolves it");
}

#[test]
fn the_board_orchestrators_answer_without_a_cited_rule_is_refused() {
    let store = Store::new();
    let (epic, task, o) = setup(&store);
    raise(&store, &o.name, task).expect("raise");
    let id = items(&store, epic)[0].id;
    let want = "an answer by the board orchestrator cites a rule as <file>:<line> with its text quoted";

    for rule in [
        "",
        "   ",
        "rule 3",
        "board.md:3",
        "board.md \"Answer wrap-up questions with rebase\"",
        "board.md:x \"Answer\"",
        "board.md:0 \"Answer\"",
        "board.md:3 \"\"",
        "board.md:3 \"   \"",
        "board.md:3 Answer wrap-up questions",
        "epic.md:3 \"Answer\"",
    ] {
        assert_eq!(
            answer_by(&store, "alice", id, 1, "", ANSWERED_BY_BOARD_ORCHESTRATOR, rule).unwrap_err(),
            want,
            "{rule:?}"
        );
    }
    answer_by(&store, "alice", id, 1, "", ANSWERED_BY_BOARD_ORCHESTRATOR, "general.md:12 \"a\"")
        .expect("general.md is a rules file too");
}

#[test]
fn only_the_board_orchestrators_answer_cites_a_rule() {
    let store = Store::new();
    let (epic, task, o) = setup(&store);
    raise(&store, &o.name, task).expect("raise");
    let id = items(&store, epic)[0].id;

    for by in [ANSWERED_BY_OPERATOR, ANSWERED_BY_OPERATOR_IN_BOARD_CHAT] {
        assert_eq!(
            answer_by(&store, "alice", id, 1, "", by, RULE).unwrap_err(),
            "only the board orchestrator's answer cites a rule"
        );
    }
    assert!(items(&store, epic)[0].answered_at.is_empty());
}

/// B25: an answer the operator gave in the board orchestrator's dialog.
#[test]
fn a_dialog_answer_is_stored_as_the_operators_in_the_board_chat() {
    let store = Store::new();
    let (epic, task, o) = setup(&store);
    raise(&store, &o.name, task).expect("raise");
    let id = items(&store, epic)[0].id;

    answer_by(&store, "alice", id, 0, "go ahead", ANSWERED_BY_OPERATOR_IN_BOARD_CHAT, "")
        .expect("answer");

    let item = items(&store, epic).pop().expect("the item");
    assert_eq!(item.answered_by, ANSWERED_BY_OPERATOR_IN_BOARD_CHAT);
    assert_eq!(item.answer_rule, "");
}

#[test]
fn an_unknown_answerer_is_refused() {
    let store = Store::new();
    let (epic, task, o) = setup(&store);
    raise(&store, &o.name, task).expect("raise");
    let id = items(&store, epic)[0].id;

    for by in ["", "orchestrator", "task"] {
        assert_eq!(
            answer_by(&store, "alice", id, 1, "", by, "").unwrap_err(),
            format!(
                "{by:?} is not who answers an item: operator, board_orchestrator or operator_in_board_chat"
            )
        );
    }
}

/// An item with no epic, as the board orchestrator's own items are
/// (`core.allium: WaitingItem.is_own_item`). No reducer raises one yet.
fn own_item(store: &Store) -> i64 {
    own_item_with(store, two_options())
}

fn own_item_with(store: &Store, options: Vec<WaitingItemOption>) -> i64 {
    store
        .db()
        .waiting_items()
        .insert(WaitingItem {
            id: 0,
            epic_id: 0,
            host: HOST.into(),
            task_id: 0,
            about: "limit full".into(),
            tried: "switching on epic 7".into(),
            recommendation: String::new(),
            raised_at: "2026-12-11 10:00:00.000".into(),
            resolved_at: String::new(),
            options: Some(options),
            answered_at: String::new(),
            answer_option: 0,
            answer_text: String::new(),
            answered_by: String::new(),
            answer_rule: String::new(),
            notified_at: "2026-12-11 10:00:00.000".into(),
        })
        .id
}

/// `core.allium: OwnItemsAreTheOperatorsToAnswer`.
#[test]
fn the_board_orchestrators_own_item_is_the_operators_to_answer() {
    let store = Store::new();
    setup(&store);
    let id = own_item(&store);

    assert_eq!(
        answer_by(&store, "alice", id, 1, "", ANSWERED_BY_BOARD_ORCHESTRATOR, RULE).unwrap_err(),
        format!("waiting item {id} is the board orchestrator's own: the operator answers it")
    );
    answer(&store, id, 1, "").expect("the operator answers it");
    let item = store.db().waiting_items().id().find(id).expect("the item");
    assert_eq!(item.answered_by, ANSWERED_BY_OPERATOR);
}

/// `board-orchestrator.allium: BoardOrchestratorRecordsADialogAnswer`, B25:
/// the operator answers its own item in its chat.
#[test]
fn the_board_orchestrator_records_a_dialog_answer_to_its_own_item() {
    let store = Store::new();
    setup(&store);
    let id = own_item(&store);

    answer_by(&store, "alice", id, 2, "after the release", ANSWERED_BY_OPERATOR_IN_BOARD_CHAT, "")
        .expect("the dialog answer lands");
    let item = store.db().waiting_items().id().find(id).expect("the item");
    assert_eq!(item.answered_by, ANSWERED_BY_OPERATOR_IN_BOARD_CHAT);
    assert_eq!((item.answer_option, item.answer_text.as_str()), (2, "after the release"));
    let entries: Vec<_> = store
        .db()
        .board_log()
        .iter()
        .filter(|e| e.item_id == id && e.kind == BOARD_LOG_ANSWERED)
        .map(|e| (e.epic_id, e.text))
        .collect();
    assert_eq!(entries, [(0, BOARD_DIALOG_ANSWER_TEXT.to_string())]);
}

/// `core.allium: RuleProposalsAreAnsweredOnTheBoard`: a rule proposal, of
/// the board orchestrator's or of an epic, takes no dialog answer.
#[test]
fn a_rule_proposal_takes_no_dialog_answer() {
    let store = Store::new();
    let (epic, task, o) = setup(&store);
    let proposal = || vec![option(WRITE_IT, true), option("Do not", false)];
    let own = own_item_with(&store, proposal());
    raise_with(&store, &o.name, task, proposal()).expect("raise");
    let of_epic = items(&store, epic)[0].id;

    for id in [own, of_epic] {
        assert_eq!(
            answer_by(&store, "alice", id, 1, "", ANSWERED_BY_OPERATOR_IN_BOARD_CHAT, "")
                .unwrap_err(),
            format!("waiting item {id} is a rule proposal: the operator answers it on the board")
        );
        answer(&store, id, 1, "").expect("the operator answers it on the board");
    }
}

/// One machine: an answer naming another host than the item's lands.
#[test]
fn a_board_orchestrators_answer_naming_another_host_lands() {
    let store = Store::new();
    let (epic, task, o) = setup(&store);
    raise(&store, &o.name, task).expect("raise");
    let id = items(&store, epic)[0].id;

    answer_on(&store, "alice", id, 1, "", ANSWERED_BY_BOARD_ORCHESTRATOR, RULE)
        .expect("answer");
    assert!(!items(&store, epic)[0].answered_at.is_empty());
}

/// `OrchestratorPassesOnToTheOperator`: an item notifies when raised
/// (O16), and notified_at records it.
#[test]
fn a_raised_item_is_notified_at_its_raise() {
    let store = Store::new();
    let (epic, task, o) = setup(&store);
    raise(&store, &o.name, task).expect("raise");

    let item = items(&store, epic).pop().expect("the item");
    assert!(!item.notified_at.is_empty());
    assert_eq!(item.notified_at, item.raised_at);
}

/// `orchestrators.allium: AnswersAndNotificationsBackfilled`.
#[test]
fn the_upgrade_backfills_who_answered_and_when_each_item_notified() {
    let store = Store::new();
    let (epic, task, o) = setup(&store);
    raise(&store, &o.name, task).expect("raise");
    raise(&store, &o.name, 0).expect("raise");
    let ids: Vec<i64> = items(&store, epic).iter().map(|i| i.id).collect();
    answer(&store, ids[0], 1, "").expect("answer");
    for id in &ids {
        let mut item = store.db().waiting_items().id().find(*id).expect("the item");
        item.answered_by = String::new();
        item.notified_at = String::new();
        store.db().waiting_items().id().update(item);
    }

    for _ in 0..2 {
        store
            .call_as_scheduler(|ctx| {
                backfill_answers_and_notifications(ctx);
                Ok(())
            })
            .expect("migrate");
    }

    let answered = store.db().waiting_items().id().find(ids[0]).expect("answered");
    assert_eq!(answered.answered_by, ANSWERED_BY_OPERATOR);
    assert_eq!(answered.notified_at, answered.raised_at);
    let open = store.db().waiting_items().id().find(ids[1]).expect("open");
    assert_eq!(open.answered_by, "", "an unanswered item has no answerer");
    assert_eq!(open.notified_at, open.raised_at);
}

// obligation: rule-failure.EpicCloseRequestsOneSession.1
#[test]
fn upgrade_retires_only_the_latched_question_without_starting_old_closes() {
    let store = Store::new();
    let (parent, task, o) = setup(&store);
    let child = store.create_sub_epic("alice", parent);
    raise(&store, &o.name, 0).unwrap();
    let old = items(&store, parent)[0].id;
    raise(&store, &o.name, task).unwrap();
    let mut row = store.epic(child);
    row.next_step_item_id = old;
    row.origin = REPO_GROUP_ORIGIN.into();
    row.status = "done".into();
    store.db().epics().id().update(row);
    let mut root = store.epic(parent);
    root.status = "done".into();
    store.db().epics().id().update(root);
    for _ in 0..2 {
        store.call("alice", |ctx| {
            stamp_rules_version_on_connect(ctx);
            Ok(())
        }).unwrap();
    }
    assert_eq!(store.epic(child).next_step_item_id, 0);
    assert!(store.epic(child).ephemeral);
    assert!(!store.epic(parent).ephemeral);
    assert_eq!(store.epic(parent).status, "done");
    assert!(!store.db().host_orchestrations().epic_id().filter(parent).next().unwrap().closing_pending);
    let saved = items(&store, parent);
    assert_eq!(saved.len(), 2);
    for item in saved {
        assert_eq!(item.resolved_at.is_empty(), item.id != old);
    }
}

#[test]
fn board_edit_cannot_release_a_working_agent() {
    let store = Store::new();
    let (_, task, _) = setup(&store);
    store.call("alice", ensure_board_orchestrator).unwrap();
    let board = store.db().board_orchestrators().iter().next().unwrap();
    dispatch_to_running(&store, task);
    let window = held_window(&store, task);
    for status in ["backlog", "done"] {
        let why = store
            .call("alice", |ctx| {
                patch_task(ctx, task, status_patch(status), agent_actor(&board.name))
            })
            .unwrap_err();
        let id = spacetimedb::Uuid::from_u128(task);
        assert!(why.contains(&format!("task {id} has a live agent in window {window}")), "{why}");
        assert_eq!(held_window(&store, task), window);
        assert!(store
            .db()
            .session_requests()
            .iter()
            .all(|r| r.task_id != task));
    }
}

#[test]
fn board_edit_rechecks_switches_before_moving_a_subtree() {
    let store = Store::new();
    let (epic, _, o) = setup(&store);
    let moved = store.create_epic("alice", "Moved");
    store
        .call("alice", |ctx| {
            patch_epic(
                ctx,
                epic,
                EpicPatch {
                    parent_epic_id: Some(moved),
                    ..EpicPatch::default()
                },
            )
        })
        .unwrap();
    let sibling = store.create_sub_epic("alice", moved);
    store
        .call("alice", |ctx| {
            switch_orchestrator_on(ctx, sibling, None, None)
        })
        .unwrap();
    raise(&store, &o.name, 0).unwrap();
    let destination = store.create_epic("alice", "Destination");
    let edit = EpicPatch {
        parent_epic_id: Some(destination),
        title: Some("Renamed".into()),
        status: Some("running".into()),
        board_orchestrator_edit: Some(true),
        ..EpicPatch::default()
    };
    store
        .call("alice", |ctx| {
            switch_orchestrator_on(ctx, destination, None, None)
        })
        .unwrap();
    let why = store
        .call("alice", |ctx| patch_epic(ctx, moved, edit))
        .unwrap_err();
    assert!(why.contains("orchestrator-switch_set"), "{why}");
    for id in [epic, sibling] {
        assert!(why.contains(&store.epic(id).title), "{why}");
        assert_eq!(
            store
                .db()
                .host_orchestrations()
                .epic_id()
                .filter(id)
                .count(),
            1
        );
    }
    assert_eq!(store.epic(moved).title, "Moved");
    assert_eq!(store.epic(moved).parent_epic_id, 0);
    assert!(items(&store, epic)[0].resolved_at.is_empty());
    assert!(store.db().orchestrators().id().find(o.id).is_some());
}

#[test]
fn board_edit_cannot_close_an_epic_by_enabling_ephemeral() {
    let store = Store::new();
    let (epic, task, o) = setup(&store);
    patch(&store, task, status_patch("done"));
    for open in [false, true] {
        if open {
            raise(&store, &o.name, 0).unwrap();
        }
        let why = store
            .call("alice", |ctx| {
                patch_epic(
                    ctx,
                    epic,
                    EpicPatch {
                        ephemeral: Some(true),
                        board_orchestrator_edit: Some(true),
                        ..EpicPatch::default()
                    },
                )
            })
            .unwrap_err();
        assert!(why.contains("status done alone with a reason"), "{why}");
        let row = store.epic(epic);
        assert!(!row.ephemeral && row.completed_at.is_empty());
        assert_eq!(row.status, "backlog");
        assert_eq!(
            items(&store, epic)
                .iter()
                .filter(|i| i.resolved_at.is_empty())
                .count(),
            usize::from(open)
        );
        assert!(store
            .db()
            .board_log()
            .iter()
            .all(|e| e.kind != "closed_epic"));
        assert!(
            !store
                .db()
                .host_orchestrations()
                .epic_id()
                .filter(epic)
                .next()
                .unwrap()
                .closing_pending
        );
    }
}
