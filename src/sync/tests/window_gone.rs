//! `is_stale_window_gone_refusal` over the store's own refusal texts.

use std::sync::Arc;

use dispatch_spacetime_module as module;

use crate::models::{TaskId, TmuxWindow, WindowSeen};
use crate::sync::memory_caller::MemoryReducerCaller;
use crate::sync::rows::SharedRows;
use crate::sync::writes::{is_stale_window_gone_refusal, ReducerCaller, ReducerOutcome};

fn held(window: &str, launch: i64) -> module::Agent {
    module::Agent {
        tmux_window: window.into(),
        window_launch: launch,
        ..module::blank_agent()
    }
}

#[test]
fn the_stale_copy_refusals_are_told_apart() {
    let running = module::Task {
        id: 7,
        status: "running".into(),
        ..module::blank_task()
    };
    let stopped = module::Task {
        status: "review".into(),
        ..running.clone()
    };
    let agent = held("task-7", 2);
    let refusals = [
        module::check_crash(&running, Some(&agent), "task-7", 1),
        module::check_crash(&stopped, Some(&agent), "task-7", 2),
        module::check_stopped_window_release(&running, Some(&agent), "task-7", 2),
        module::check_stopped_window_release(&stopped, None, "task-7", 2),
    ];
    for why in refusals {
        let why = why.expect_err("a refusal");
        assert!(is_stale_window_gone_refusal(&why), "{why}");
    }
}

#[tokio::test]
async fn a_missing_task_a_bad_actor_and_a_foreign_host_are_faults() {
    let rows = Arc::new(SharedRows::new());
    let caller = MemoryReducerCaller::new(rows, Arc::new(crate::clock::SystemClock));
    let seen = WindowSeen {
        window: TmuxWindow::legacy_for_task(TaskId(999)),
        launch: 1,
    };
    let refused = |outcome: ReducerOutcome| match outcome {
        ReducerOutcome::Refused(why) => why,
        applied => panic!("expected a refusal, got {applied:?}"),
    };
    let missing = refused(
        caller
            .mark_agent_crashed(TaskId(999), seen.clone(), "operator".into())
            .await
            .unwrap(),
    );
    let bad_actor = refused(
        caller
            .release_agent_window(TaskId(999), seen, "nobody".into())
            .await
            .unwrap(),
    );
    let foreign_host =
        module::validate_task_host_acting_for("host-a", None, "bob").expect_err("no host row");
    for why in [missing, bad_actor, foreign_host] {
        assert!(!is_stale_window_gone_refusal(&why), "{why}");
    }
}
