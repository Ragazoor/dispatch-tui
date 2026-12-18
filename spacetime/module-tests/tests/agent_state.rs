//! Agent session state: the subagent count, the deferred Stop and the PR
//! learnings gate (`docs/specs/agent-health.allium`), run against the
//! in-memory store.
//!
//! Not here: the cases that delete an existing `task_subagents` entry (the
//! dedupe of a repeated start, a drain that applies a deferred Stop). The table
//! has no primary key, so the module deletes by value, which is a raw host call
//! the in-memory store does not serve. Those stay in
//! `tests/spacetime_module/agent_state.rs`.

use crate::common::*;
use dispatch_spacetime_module::*;
#[allow(unused_imports)]
use spacetimedb::Table;

/// A running task on `HOST_A` with a live agent, dispatched through the public
/// reducers.
fn running_task() -> (Store, u128) {
    let store = Store::new();
    let id = store.create("alice", user_task("t", "alice"));
    dispatch_running(store, id)
}

/// `running_task` on an epic every member sees, so a second person is a
/// viewer of it.
fn running_epic_task() -> (Store, u128) {
    let store = Store::new();
    let epic = store.create_epic("alice", "e");
    let id = store.create("alice", epic_task("t", epic, "backlog"));
    dispatch_running(store, id)
}

fn dispatch_running(store: Store, id: u128) -> (Store, u128) {
    store
        .call("alice", |ctx| {
            request_dispatch(
                ctx,
                id,
                "user".into(),
                String::new(),
                "operator".to_string(),
            )
        })
        .expect("request_dispatch");
    let request = store
        .db()
        .dispatch_requests()
        .iter()
        .filter(|r| r.task_id == id)
        .map(|r| r.id)
        .max()
        .expect("a dispatch request");
    store
        .call("alice", |ctx| {
            claim_dispatch_request(ctx, request)
        })
        .expect("claim");
    store
        .call("alice", |ctx| {
            report_dispatch_provisioned(
                ctx,
                request,
                format!("/wt/{id}-t"),
                format!("task-{id}"),
                false,
            )
        })
        .expect("report provisioned");
    assert_eq!(store.task(id).status, "running");
    (store, id)
}

fn try_stop(store: &Store, task: u128, at: &str) -> Result<(), String> {
    try_stop_with(store, task, at, BackgroundWork::default())
}

fn try_stop_with(
    store: &Store,
    task: u128,
    at: &str,
    background: BackgroundWork,
) -> Result<(), String> {
    store.call("alice", |ctx| {
        try_record_stop(ctx, task, at.into(), background)
    })
}

fn shells(n: i64) -> BackgroundWork {
    BackgroundWork {
        shells: n,
        ..BackgroundWork::default()
    }
}

fn current(store: &Store, task: u128) -> Agent {
    store
        .db()
        .agents()
        .iter()
        .find(|a| a.task_id == task && a.state == "current")
        .expect("a current agent")
}

fn expire(store: &Store, task: u128) {
    try_expire_as(store, "alice", task).expect("expire_background_wait");
}

fn try_expire_as(store: &Store, who: &str, task: u128) -> Result<(), String> {
    store.call(who, |ctx| expire_background_wait(ctx, task))
}

fn try_crash(store: &Store, task: u128, window_seen: &str) -> Result<(), String> {
    try_crash_at(store, task, window_seen, launch_of(store, task))
}

fn try_crash_at(store: &Store, task: u128, window_seen: &str, launch: i64) -> Result<(), String> {
    store.call("alice", |ctx| {
        mark_agent_crashed(ctx, task, window_seen.into(), launch, "system:health".into())
    })
}

fn try_release(store: &Store, task: u128, window_seen: &str) -> Result<(), String> {
    try_release_at(store, task, window_seen, launch_of(store, task))
}

fn try_release_at(store: &Store, task: u128, window_seen: &str, launch: i64) -> Result<(), String> {
    store.call("alice", |ctx| {
        release_agent_window(ctx, task, window_seen.into(), launch, "system:health".into())
    })
}

fn launch_of(store: &Store, task: u128) -> i64 {
    current(store, task).window_launch
}

/// A resume: the agent is given its window again, under the same name.
fn give_window(store: &Store, task: u128, window: &str) {
    store
        .call("alice", |ctx| {
            patch_task(
                ctx,
                task,
                TaskPatch {
                    tmux_window: Some(window.into()),
                    ..TaskPatch::default()
                },
                "operator".to_string(),
            )
        })
        .expect("a window");
}

/// `core.allium: Agent.window_launch`: the dispatch report and every later
/// window write count one, a write of the same name included.
#[test]
fn every_window_written_to_the_agent_counts_a_launch() {
    let (store, id) = running_task();
    assert_eq!(launch_of(&store, id), 1);

    give_window(&store, id, &window_of(id));
    assert_eq!(launch_of(&store, id), 2);

    try_crash(&store, id, &window_of(id)).expect("the crash applies");
    assert_eq!(launch_of(&store, id), 2, "a cleared window is no launch");
}

/// A crash cleared the window and a resume gave the agent one of the same
/// name; a late `WindowGone` from a check issued before the crash names the
/// old launch, so the live agent is not crashed.
#[test]
fn mark_agent_crashed_refuses_a_late_window_gone_from_before_a_resume() {
    let (store, id) = running_task();
    let old = launch_of(&store, id);
    try_crash_at(&store, id, &window_of(id), old).expect("the crash applies");
    give_window(&store, id, &window_of(id));
    store
        .call("alice", |ctx| {
            patch_task(
                ctx,
                id,
                TaskPatch {
                    sub_status: Some("active".into()),
                    ..TaskPatch::default()
                },
                "operator".to_string(),
            )
        })
        .expect("the resume resets the sub-status");

    assert!(try_crash_at(&store, id, &window_of(id), old).is_err());

    assert_eq!(store.task(id).sub_status, "active");
    assert_eq!(current(&store, id).tmux_window, window_of(id));
    try_crash(&store, id, &window_of(id)).expect("the live launch's window crashes");
}

/// The same for a stopped task: a window of the same name given after the
/// check was issued is not released by the check's late report.
#[test]
fn release_agent_window_refuses_a_late_window_gone_from_an_earlier_launch() {
    let (store, id) = running_task();
    try_stop(&store, id, "2026-10-10 13:00:00.000").expect("stop");
    let old = launch_of(&store, id);
    give_window(&store, id, &window_of(id));

    assert!(try_release_at(&store, id, &window_of(id), old).is_err());

    assert_eq!(current(&store, id).tmux_window, window_of(id));
    try_release(&store, id, &window_of(id)).expect("the live launch's window is released");
}

fn window_of(id: u128) -> String {
    format!("task-{id}")
}

/// `DetectCrashedAgent`: a running task whose window went is crashed in one
/// call: the window forgotten, the subagents and the deferred Stop voided.
#[test]
fn mark_agent_crashed_crashes_a_running_task_and_voids_its_subagents_and_stop() {
    let (store, id) = running_task();
    store
        .call("alice", |ctx| {
            subagent_start(ctx, id, "a1".into(), "s1".into(), "2026-10-10 13:01:00".into())
        })
        .expect("subagent_start");
    try_stop(&store, id, "2026-10-10 13:02:00.000").expect("stop");
    assert!(current(&store, id).stop_pending);

    try_crash(&store, id, &window_of(id)).expect("the crash applies");

    let task = store.task(id);
    assert_eq!(task.status, "running");
    assert_eq!(task.sub_status, "crashed");
    let agent = current(&store, id);
    assert_eq!(agent.tmux_window, "");
    assert_eq!(agent.live_subagents, 0);
    assert!(!agent.stop_pending);
    assert_eq!(store.db().task_subagents().iter().filter(|s| s.task_id == id).count(), 0);
}

/// `AWindowReleaseWritesNoStatus`: a HookStop moved the task to review
/// before the board saw its window go. The store refuses the crash and writes
/// nothing; ForgetWindowOfStoppedAgent releases the window later.
#[test]
fn mark_agent_crashed_refuses_a_task_that_left_running() {
    let (store, id) = running_task();
    try_stop(&store, id, "2026-10-10 13:00:00.000").expect("stop");
    let before = store.task(id);
    assert_eq!(before.status, "review");

    assert!(try_crash(&store, id, &window_of(id)).is_err());

    let task = store.task(id);
    assert_eq!(task.status, "review");
    assert_eq!(task.sub_status, before.sub_status);
    assert_eq!(current(&store, id).tmux_window, window_of(id));
}

/// A resume gave the agent a new window before a late `WindowGone` for the
/// old one: the live agent keeps its window, its entries and its status.
#[test]
fn mark_agent_crashed_refuses_when_the_agent_holds_another_window() {
    let (store, id) = running_task();
    store
        .call("alice", |ctx| {
            subagent_start(ctx, id, "a1".into(), "s1".into(), "2026-10-10 13:01:00".into())
        })
        .expect("subagent_start");
    give_window(&store, id, "task-new");

    assert!(try_crash(&store, id, &window_of(id)).is_err());

    let task = store.task(id);
    assert_ne!(task.sub_status, "crashed");
    let agent = current(&store, id);
    assert_eq!(agent.tmux_window, "task-new");
    assert_eq!(agent.live_subagents, 1);
}

/// A second `WindowGone` for the same window is refused: the first crash
/// already forgot it, so the board notifies once.
#[test]
fn mark_agent_crashed_twice_applies_once() {
    let (store, id) = running_task();
    try_crash(&store, id, &window_of(id)).expect("the first crash applies");

    assert!(try_crash(&store, id, &window_of(id)).is_err());
}

/// `ForgetWindowOfStoppedAgent`: a stopped task whose agent holds the window
/// that went has it released, and nothing else changes.
#[test]
fn release_agent_window_releases_a_stopped_tasks_window() {
    let (store, id) = running_task();
    try_stop(&store, id, "2026-10-10 13:00:00.000").expect("stop");
    let before = store.task(id);

    try_release(&store, id, &window_of(id)).expect("the release applies");

    let task = store.task(id);
    assert_eq!(task.status, before.status);
    assert_eq!(task.sub_status, before.sub_status);
    assert_eq!(current(&store, id).tmux_window, "");
}

/// The store resumed the task before the board saw its old window go: the
/// row is running, so the live agent keeps its window, even one of the same
/// name.
#[test]
fn release_agent_window_refuses_a_running_task() {
    let (store, id) = running_task();

    assert!(try_release(&store, id, &window_of(id)).is_err());

    assert_eq!(current(&store, id).tmux_window, window_of(id));
    assert_eq!(store.task(id).status, "running");
}

/// The agent holds another window: the release refuses and writes nothing.
#[test]
fn release_agent_window_refuses_when_the_agent_holds_another_window() {
    let (store, id) = running_task();
    try_stop(&store, id, "2026-10-10 13:00:00.000").expect("stop");

    assert!(try_release(&store, id, "task-other").is_err());

    assert_eq!(current(&store, id).tmux_window, window_of(id));
}

/// A second `WindowGone` for the same window finds it already released.
#[test]
fn release_agent_window_twice_applies_once() {
    let (store, id) = running_task();
    try_stop(&store, id, "2026-10-10 13:00:00.000").expect("stop");
    try_release(&store, id, &window_of(id)).expect("the first release applies");

    assert!(try_release(&store, id, &window_of(id)).is_err());
}

/// `HookStop`: a Stop whose list holds background work defers like one with
/// live subagents, and records the counts it saw.
#[test]
fn try_record_stop_defers_while_background_work_is_listed() {
    let (store, id) = running_task();
    let background = BackgroundWork {
        shells: 2,
        workflows: 1,
        monitors: 1,
        mcp_tasks: 1,
    };

    try_stop_with(&store, id, "2026-10-10 13:00:00.000", background).expect("stop");

    assert_eq!(store.task(id).status, "running");
    let agent = current(&store, id);
    assert!(agent.stop_pending);
    assert_eq!(agent.stop_pending_at, "2026-10-10 13:00:00.000");
    assert_eq!(agent.background_work(), background);
}

/// `HookStop`: the wake-up turn's Stop lists nothing, so it flips the task,
/// even though the earlier Stop left the bit set.
#[test]
fn try_record_stop_with_an_empty_list_ends_the_wait() {
    let (store, id) = running_task();
    try_stop_with(&store, id, "2026-10-10 13:00:00.000", shells(1)).expect("first stop");

    try_stop(&store, id, "2026-10-10 13:05:00.000").expect("second stop");

    assert_eq!(store.task(id).status, "review");
    assert!(!current(&store, id).stop_pending);
}

/// Every defer overwrites all four counts: a Stop deferred for subagents only
/// after a background wait leaves no shell behind.
#[test]
fn a_subagent_only_defer_overwrites_the_background_counts() {
    let (store, id) = running_task();
    try_stop_with(&store, id, "2026-10-10 13:00:00.000", shells(1)).expect("first stop");
    store
        .call("alice", |ctx| {
            subagent_start(ctx, id, "a1".into(), "s1".into(), "2026-10-10 13:01:00".into())
        })
        .expect("subagent_start");

    try_stop(&store, id, "2026-10-10 13:02:00.000").expect("second stop");

    let agent = current(&store, id);
    assert!(agent.stop_pending);
    assert_eq!(agent.background_work(), BackgroundWork::default());
}

/// `HookNotification`: an idle_prompt while the agent waits on background work
/// is noise, not a block.
#[test]
fn idle_prompt_is_ignored_while_waiting_on_background_work() {
    let (store, id) = running_task();
    try_stop_with(&store, id, "2026-10-10 13:00:00.000", shells(1)).expect("stop");

    store
        .call("alice", |ctx| {
            record_notification(
                ctx,
                id,
                "raise_if_no_own_work_live".into(),
                "2026-10-10 13:01:00".into(),
            )
        })
        .expect("record_notification");

    assert_ne!(store.task(id).sub_status, "needs_input");
    assert_eq!(current(&store, id).last_notification_at, "");
}

/// `ExpireBackgroundWait`: past the cap on both clocks, the deferred Stop
/// applies.
#[test]
fn expire_background_wait_flips_a_wait_past_the_cap() {
    let (store, id) = running_task();
    try_stop_with(&store, id, "2026-10-10 12:00:00.000", shells(1)).expect("stop");
    store.advance_secs(30 * 60);

    expire(&store, id);

    assert_eq!(store.task(id).status, "review");
    assert!(!current(&store, id).stop_pending);
}

/// The cap counts from the Stop: a Stop younger than the module's cap holds.
#[test]
fn expire_background_wait_leaves_a_recent_stop_alone() {
    let (store, id) = running_task();
    try_stop_with(&store, id, "2026-10-10 12:00:00.000", shells(1)).expect("stop");
    store.advance_secs(30 * 60 - 1);

    expire(&store, id);

    assert_eq!(store.task(id).status, "running");
}

/// The cap also counts from the latest tool call: a turn that started without
/// voiding the Stop is not waiting. The Stop is 40 minutes old here, the tool
/// call 20.
#[test]
fn expire_background_wait_leaves_a_recently_active_agent_alone() {
    let (store, id) = running_task();
    try_stop_with(&store, id, "2026-10-10 12:00:00.000", shells(1)).expect("stop");
    store
        .call("alice", |ctx| {
            record_pre_tool_use(ctx, id, "active".into(), "2026-10-10 12:20:00".into())
        })
        .expect("record_pre_tool_use");
    store.advance_secs(40 * 60);

    expire(&store, id);

    assert_eq!(store.task(id).status, "running");
}

/// A Stop deferred for subagents only is not a background wait, so the cap
/// never applies it.
#[test]
fn expire_background_wait_ignores_a_subagent_only_defer() {
    let (store, id) = running_task();
    store
        .call("alice", |ctx| {
            subagent_start(ctx, id, "a1".into(), "s1".into(), "2026-10-10 12:00:00".into())
        })
        .expect("subagent_start");
    try_stop(&store, id, "2026-10-10 12:00:00.000").expect("stop");
    store.advance_secs(2 * 60 * 60);

    expire(&store, id);

    assert_eq!(store.task(id).status, "running");
}

/// Live subagents hold the task past the cap, as they always have.
#[test]
fn expire_background_wait_waits_for_live_subagents() {
    let (store, id) = running_task();
    store
        .call("alice", |ctx| {
            subagent_start(ctx, id, "a1".into(), "s1".into(), "2026-10-10 12:00:00".into())
        })
        .expect("subagent_start");
    try_stop_with(&store, id, "2026-10-10 12:00:00.000", shells(1)).expect("stop");
    store.advance_secs(2 * 60 * 60);

    expire(&store, id);

    assert_eq!(store.task(id).status, "running");
}

/// `DetachTmux` kills the window and the background work with it, so its
/// drain applies a Stop deferred for background work.
#[test]
fn detach_applies_a_stop_deferred_for_background_work() {
    let (store, id) = running_task();
    try_stop_with(&store, id, "2026-10-10 13:00:00.000", shells(1)).expect("stop");

    store
        .call("alice", |ctx| subagent_clear(ctx, id))
        .expect("subagent_clear");

    assert_eq!(store.task(id).status, "review");
}

#[test]
fn session_state_survives_either_order_of_prompt_and_stop() {
    for busy_first in [true, false] {
        for idle_first in [true, false] {
            let (store, id) = running_task();
            let session = current(&store, id).dispatch_session_id.unwrap();
            let state = |busy| {
                store
                    .call("alice", |ctx| record_session_state(ctx, id, session, busy))
                    .unwrap()
            };
            let stop = || try_stop(&store, id, "2036-10-10 13:00:00.000").unwrap();
            stop();
            if busy_first {
                state(true);
            }
            assert_eq!(store.task(id).status, "review");
            store
                .call("alice", |ctx| {
                    record_user_prompt_submit(
                        ctx,
                        id,
                        "2036-10-10 14:00:00.000".into(),
                        "2036-10-10 14:00:00.000".into(),
                    )
                })
                .unwrap();
            if !busy_first {
                state(true);
            }
            assert!(current(&store, id).session_busy);
            if idle_first {
                state(false);
            }
            stop();
            if !idle_first {
                state(false);
            }
            assert!(!current(&store, id).session_busy);
            assert_eq!(store.task(id).status, "review");
        }
    }
}

#[test]
fn interrupt_and_activity_follow_occurrence_order() {
    let interrupt = "2036-10-10 13:00:01.000";
    for activity in [
        "2036-10-10 13:00:00.999",
        interrupt,
        "2036-10-10 13:00:01.001",
    ] {
        for tool_first in [true, false] {
            let (store, id) = running_task();
            let tool = || {
                store
                    .call("alice", |ctx| {
                        record_pre_tool_use(ctx, id, "active".into(), activity.into())
                    })
                    .unwrap()
            };
            if tool_first {
                tool();
            }
            store
                .call("alice", |ctx| {
                    record_notification(ctx, id, "raise".into(), interrupt.into())
                })
                .unwrap();
            if !tool_first {
                tool();
            }
            let expected = if activity > interrupt {
                "active"
            } else {
                "needs_input"
            };
            assert_eq!(store.task(id).sub_status, expected);
            store
                .call("alice", |ctx| {
                    record_user_prompt_submit(ctx, id, interrupt.into(), interrupt.into())
                })
                .unwrap();
            assert_eq!(store.task(id).sub_status, expected);
            tool();
            assert_eq!(
                current(&store, id).last_pre_tool_use_at,
                activity.max(interrupt)
            );
        }
    }
}

/// `HookSessionState`: the session's state lands on the current agent.
#[test]
fn record_session_state_sets_the_busy_flag() {
    let (store, id) = running_task();
    let session = current(&store, id).dispatch_session_id.unwrap();
    assert!(store
        .call("alice", |ctx| record_session_state(
            ctx,
            id,
            session ^ 1,
            true
        ))
        .is_err());
    assert!(!current(&store, id).session_busy);

    store
        .call("alice", |ctx| record_session_state(ctx, id, session, true))
        .expect("busy");
    assert!(current(&store, id).session_busy);

    store
        .call("alice", |ctx| record_session_state(ctx, id, session, false))
        .expect("idle");
    assert!(!current(&store, id).session_busy);
}

/// `DetachTmux`'s draining clear: the window and its session are gone.
#[test]
fn subagent_clear_resets_the_busy_flag() {
    let (store, id) = running_task();
    let session = current(&store, id).dispatch_session_id.unwrap();
    store
        .call("alice", |ctx| record_session_state(ctx, id, session, true))
        .expect("busy");

    store
        .call("alice", |ctx| subagent_clear(ctx, id))
        .expect("subagent_clear");

    assert!(!current(&store, id).session_busy);
}

/// `ClearSubagentsOnSessionStart` goes through the non-draining clear.
#[test]
fn the_session_start_clear_resets_the_busy_flag() {
    let (store, id) = running_task();
    let session = current(&store, id).dispatch_session_id.unwrap();
    store
        .call("alice", |ctx| record_session_state(ctx, id, session, true))
        .expect("busy");

    store
        .call("alice", |ctx| subagent_clear_and_void_pending_stop(ctx, id))
        .expect("subagent_clear_and_void_pending_stop");

    assert!(!current(&store, id).session_busy);
}

/// `HookStop`: nothing live, so the Stop flips the task straight to `review`.
#[test]
fn try_record_stop_flips_a_running_task_with_nothing_live() {
    let (store, id) = running_task();

    try_stop(&store, id, "2026-10-10 13:00:00.000").expect("try_record_stop");

    assert_eq!(store.task(id).status, "review");
}

/// A Stop against a task that is not `Running` is refused outright, which lets
/// the `Store` read `NoOp` back unambiguously, rather than a silent no-op the
/// caller could not tell apart from a real flip.
#[test]
fn try_record_stop_refuses_a_task_that_is_not_running() {
    let store = Store::new();
    let id = store.create("alice", user_task("t", "alice"));

    assert!(
        try_stop(&store, id, "2026-10-10 13:00:00.000").is_err(),
        "a Stop against a non-Running task must be refused"
    );
}

/// The PR learnings gate fires EXACTLY once: the first call sets it and wins,
/// a second is refused. The `Store` reads that refusal as `false` via
/// `ReducerOutcome::won()`, the same shape as the dispatch claim.
#[test]
fn mark_pr_learnings_gate_shown_wins_exactly_once() {
    let (store, id) = running_task();

    store
        .call("alice", |ctx| {
            mark_pr_learnings_gate_shown(ctx, id, "2026-10-10 13:00:00.000".into())
        })
        .expect("the first call wins");

    let second = store.call("alice", |ctx| {
        mark_pr_learnings_gate_shown(ctx, id, "2026-10-10 13:00:01.000".into())
    });
    assert!(second.is_err(), "a second call must be refused");
}

/// store-split.allium D11: another person's board answers the hooks of a task
/// it does not hold.
#[test]
fn the_hook_reducers_answer_a_caller_that_does_not_own_the_tasks_host() {
    let (store, id) = running_epic_task();
    try_stop_with(&store, id, "2026-10-10 12:00:00.000", shells(1)).expect("stop");
    store.advance_secs(2 * 60 * 60);

    try_expire_as(&store, "bob", id).expect("bob may end the wait");
    assert_ne!(store.task(id).status, "running");
}

#[test]
fn background_wait_cutoff_is_the_cap_before_now() {
    assert_eq!(BACKGROUND_WAIT_CAP, chrono::Duration::minutes(30));
    assert_eq!(
        background_wait_cutoff("2026-10-10 13:30:00.000").unwrap(),
        "2026-10-10 13:00:00.000"
    );
    assert_eq!(
        background_wait_cutoff("2026-10-11 00:10:00.500").unwrap(),
        "2026-10-10 23:40:00.500"
    );
}

// obligation: derived.Agent.waiting_on_approval
// obligation: rule-success.ObserveCodexApproval
// obligation: rule-failure.ObserveCodexApproval.1
// obligation: rule-failure.ObserveCodexApproval.4
// obligation: rule-failure.ObserveCodexApproval.5
// obligation: rule-success.HookPreToolUse
// obligation: rule-success.HookUserPromptSubmit
#[test]
fn codex_approval_survives_parallel_activity_and_clears_without_a_tool_hook() {
    let (store, id) = running_task();
    let agent = current(&store, id);
    assert!(!agent.waiting_on_approval);
    let session = agent.dispatch_session_id.unwrap();
    let launch = agent.window_launch;
    let report = |key, window, waiting| {
        store
            .call("alice", |ctx| {
                record_codex_approval(ctx, id, key, window, waiting)
            })
            .unwrap();
    };
    report(session ^ 1, launch, true);
    report(session, launch - 1, true);
    assert!(!current(&store, id).waiting_on_approval);
    report(session, launch, true);
    report(session, launch, true);
    assert_eq!(store.task(id).sub_status, "needs_input");
    // A tick based on an older snapshot cannot erase a newly observed wait.
    store
        .call("alice", |ctx| {
            batch_patch_sub_status(
                ctx,
                vec![SubStatusUpdate {
                    task_id: id,
                    sub_status: "active".into(),
                }],
                "operator".into(),
            )
        })
        .unwrap();
    assert_eq!(store.task(id).sub_status, "needs_input");
    let at = "2099-01-01 00:00:00.000";
    store
        .call("alice", |ctx| {
            record_pre_tool_use(ctx, id, "active".into(), at.into())
        })
        .unwrap();
    assert_eq!(store.task(id).sub_status, "needs_input");
    store
        .call("alice", |ctx| {
            record_user_prompt_submit(ctx, id, at.into(), at.into())
        })
        .unwrap();
    assert_eq!(store.task(id).sub_status, "needs_input");
    report(session, launch, false);
    assert_eq!(store.task(id).sub_status, "active");
    assert_eq!(current(&store, id).last_pre_tool_use_at, at);
    assert!(current(&store, id).last_notification_at.is_empty());
    report(session, launch, true);
    store
        .call("alice", |ctx| {
            record_notification(ctx, id, "raise".into(), at.into())
        })
        .unwrap();
    report(session, launch, false);
    assert_eq!(store.task(id).sub_status, "needs_input");
    assert_eq!(current(&store, id).last_notification_at, at);
    report(session, launch, true);
    store
        .call("alice", |ctx| {
            record_notification(ctx, id, "clear".into(), "2099-01-01 00:00:00.001".into())
        })
        .unwrap();
    assert!(current(&store, id).last_notification_at.is_empty());
    assert_eq!(store.task(id).sub_status, "needs_input");
    try_stop(&store, id, at).unwrap();
    report(session, launch, true);
    assert!(!current(&store, id).waiting_on_approval);
    assert_eq!(store.task(id).status, "review");
}

// obligation: rule-failure.ObserveCodexApproval.2
// obligation: rule-failure.ObserveCodexApproval.3
#[test]
fn codex_approval_belongs_to_one_live_window() {
    let (store, id) = running_task();
    let agent = current(&store, id);
    let report = || {
        store
            .call("alice", |ctx| {
                record_codex_approval(
                    ctx,
                    id,
                    agent.dispatch_session_id.unwrap(),
                    agent.window_launch,
                    true,
                )
            })
            .unwrap()
    };
    report();
    assert!(current(&store, id).waiting_on_approval);
    try_crash(&store, id, &agent.tmux_window).unwrap();
    report();
    assert!(!current(&store, id).waiting_on_approval);
    assert_eq!(store.task(id).sub_status, "crashed");
    give_window(&store, id, &agent.tmux_window);
    report();
    assert!(!current(&store, id).waiting_on_approval);
}
