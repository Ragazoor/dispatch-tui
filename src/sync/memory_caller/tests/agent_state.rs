use super::*;

/// The fixture, with calls sent as "alice", so she may register her own hosts
/// (`core.allium: LocalHostOwnerIsWrittenOnce`, enforced by `register_host`).
fn alices_caller() -> (MemoryReducerCaller, Arc<SharedRows>) {
    let (caller, rows) = caller();
    (caller.with_sender("alice"), rows)
}

/// Move a task to running, as a dispatch claim would.
async fn run(caller: &MemoryReducerCaller, id: TaskId) {
    caller
        .patch_task(
            id,
            bindings::TaskPatch {
                status: Some("running".into()),
                sub_status: Some("active".into()),
                ..blank_task_patch()
            },
            "operator".to_string(),
        )
        .await
        .unwrap()
        .applied()
        .unwrap();
}

// -- Agent session state: subagents ------------------------------------------

#[tokio::test]
async fn subagent_start_increments_live_subagents() {
    let (caller, rows) = caller();
    let id = caller
        .create_task(blank_task(), "operator".to_string())
        .await
        .unwrap();
    caller.start_agent_for(id.0);
    let live = start_subagent(&caller, id, "agent-a", "session-1").await;
    assert_eq!(live, 1);
    assert_eq!(rows.task(id).unwrap().live_subagents, 1);
}

#[tokio::test]
async fn subagent_start_fences_out_a_stale_session() {
    let (caller, rows) = caller();
    let id = caller
        .create_task(blank_task(), "operator".to_string())
        .await
        .unwrap();
    caller.start_agent_for(id.0);
    start_subagent(&caller, id, "agent-a", "session-1").await;
    // A new session for the same task evicts every row from the old one.
    let live = start_subagent(&caller, id, "agent-b", "session-2").await;
    assert_eq!(live, 1);
    assert_eq!(rows.task(id).unwrap().live_subagents, 1);
}

#[tokio::test]
async fn subagent_stop_drains_and_flips_a_pending_stop_to_review() {
    let (caller, rows) = caller();
    let id = caller
        .create_task(blank_task(), "operator".to_string())
        .await
        .unwrap();
    caller.start_agent_for(id.0);
    run(&caller, id).await;
    start_subagent(&caller, id, "agent-a", "session-1").await;
    // Live subagents means `try_record_stop` defers rather than flips.
    let deferred = caller
        .try_record_stop(id, at(TEST_STAMP), crate::models::BackgroundWork::default())
        .await
        .unwrap();
    assert_eq!(deferred, Some(false));
    assert!(rows.task(id).unwrap().stop_pending);

    let drained = caller
        .subagent_stop(id, "agent-a".into(), "session-1".into())
        .await
        .unwrap();
    assert_eq!(drained.live, 0);
    assert!(drained.is_review);
    assert_eq!(
        rows.task(id).unwrap().status,
        crate::models::TaskStatus::Review
    );
    assert!(!rows.task(id).unwrap().stop_pending);
}

#[tokio::test]
async fn subagent_clear_drains_every_subagent_for_a_task() {
    let (caller, rows) = caller();
    let id = caller
        .create_task(blank_task(), "operator".to_string())
        .await
        .unwrap();
    start_subagent(&caller, id, "agent-a", "session-1").await;
    start_subagent(&caller, id, "agent-b", "session-1").await;
    let drained = caller.subagent_clear(id).await.unwrap();
    assert_eq!(drained.live, 0);
    assert_eq!(rows.task(id).unwrap().live_subagents, 0);
}

#[tokio::test]
async fn subagent_clear_and_void_pending_stop_clears_the_flag_without_flipping() {
    let (caller, rows) = caller();
    let id = caller
        .create_task(blank_task(), "operator".to_string())
        .await
        .unwrap();
    caller.start_agent_for(id.0);
    run(&caller, id).await;
    start_subagent(&caller, id, "agent-a", "session-1").await;
    caller
        .try_record_stop(id, at(TEST_STAMP), crate::models::BackgroundWork::default())
        .await
        .unwrap();
    assert!(rows.task(id).unwrap().stop_pending);

    caller
        .subagent_clear_and_void_pending_stop(id)
        .await
        .unwrap();
    assert!(!rows.task(id).unwrap().stop_pending);
    // Voided, not applied: the task stays Running rather than flipping.
    assert_eq!(
        rows.task(id).unwrap().status,
        crate::models::TaskStatus::Running
    );
}

#[tokio::test]
async fn try_record_stop_refuses_when_the_task_is_not_running() {
    let (caller, _rows) = caller();
    let id = caller
        .create_task(blank_task(), "operator".to_string())
        .await
        .unwrap();
    let outcome = caller
        .try_record_stop(id, at(TEST_STAMP), crate::models::BackgroundWork::default())
        .await
        .unwrap();
    assert_eq!(outcome, None);
}

#[tokio::test]
async fn try_record_stop_flips_immediately_with_no_live_subagents() {
    let (caller, rows) = caller();
    let id = caller
        .create_task(blank_task(), "operator".to_string())
        .await
        .unwrap();
    run(&caller, id).await;
    let outcome = caller
        .try_record_stop(id, at(TEST_STAMP), crate::models::BackgroundWork::default())
        .await
        .unwrap();
    assert_eq!(outcome, Some(true));
    assert_eq!(
        rows.task(id).unwrap().status,
        crate::models::TaskStatus::Review
    );
}

/// store-split.allium D11: no hook write compares the caller with the owner
/// of the task's host, so a caller who does not own it is answered.
#[tokio::test]
async fn every_hook_write_answers_a_caller_who_does_not_own_the_tasks_host() {
    let (caller, rows) = caller();
    let bob = caller
        .with_sender("bob")
        .with_registered_host("bobs", "bob");
    let id = bob
        .create_task(
            bindings::Task {
                host: "bobs".into(),
                owner: "bob".into(),
                created_by: "bob".into(),
                ..blank_task()
            },
            "operator".to_string(),
        )
        .await
        .unwrap();
    bob.start_agent_for(id.0);
    run(&bob, id).await;
    start_subagent(&bob, id, "agent-a", "session-1").await;
    let deferred = bob
        .try_record_stop(id, at(TEST_STAMP), crate::models::BackgroundWork::default())
        .await
        .unwrap();
    assert_eq!(deferred, Some(false));
    let before = rows.task(id).unwrap();

    let alice = bob.as_user("alice");
    let later = at("2026-01-01 00:10:00.000");
    for (reducer, outcome) in [
        (
            "record_pre_tool_use",
            alice
                .record_pre_tool_use(id, SubStatus::Active, later)
                .await
                .unwrap(),
        ),
        (
            "record_notification",
            alice
                .record_notification(id, NotificationWrite::Raise, later)
                .await
                .unwrap(),
        ),
        (
            "record_user_prompt_submit",
            alice
                .record_user_prompt_submit(id, later, later)
                .await
                .unwrap(),
        ),
        (
            "subagent_clear_and_void_pending_stop",
            alice
                .subagent_clear_and_void_pending_stop(id)
                .await
                .unwrap(),
        ),
    ] {
        assert!(outcome.won(), "{reducer} must answer alice");
    }
    alice
        .subagent_start(id, "agent-b".into(), "session-1".into(), later)
        .await
        .unwrap();
    alice
        .subagent_stop(id, "agent-b".into(), "session-1".into())
        .await
        .unwrap();

    let after = rows.task(id).unwrap();
    assert!(!after.stop_pending, "alice voided the deferred Stop");
    assert_ne!(after.last_pre_tool_use_at, before.last_pre_tool_use_at);
}

// -- Agent session state: hooks -----------------------------------------------

#[tokio::test]
async fn record_pre_tool_use_is_a_no_op_unless_running() {
    let (caller, rows) = caller();
    let id = caller
        .create_task(blank_task(), "operator".to_string())
        .await
        .unwrap();
    caller.start_agent_for(id.0);
    // The claim stamps the new agent, so the guard is shown by the stamp not moving.
    let claimed = rows.task(id).unwrap().last_pre_tool_use_at;
    caller
        .record_pre_tool_use(id, SubStatus::Active, at(TEST_STAMP))
        .await
        .unwrap();
    assert_eq!(rows.task(id).unwrap().last_pre_tool_use_at, claimed);

    run(&caller, id).await;
    caller
        .record_pre_tool_use(id, SubStatus::Active, at(TEST_STAMP))
        .await
        .unwrap();
    assert!(rows.task(id).unwrap().last_pre_tool_use_at.is_some());
}

#[tokio::test]
async fn record_notification_raise_then_clear_round_trips() {
    let (caller, rows) = caller();
    let id = caller
        .create_task(blank_task(), "operator".to_string())
        .await
        .unwrap();
    run(&caller, id).await;

    caller
        .record_notification(id, NotificationWrite::Raise, at(TEST_STAMP))
        .await
        .unwrap();
    assert_eq!(
        rows.task(id).unwrap().sub_status,
        crate::models::SubStatus::NeedsInput
    );

    caller
        .record_notification(id, NotificationWrite::Clear, at(TEST_STAMP))
        .await
        .unwrap();
    assert_eq!(
        rows.task(id).unwrap().sub_status,
        crate::models::SubStatus::Active
    );
}

#[tokio::test]
async fn record_notification_raise_if_no_own_work_live_only_fires_when_idle() {
    let (caller, rows) = caller();
    let id = caller
        .create_task(blank_task(), "operator".to_string())
        .await
        .unwrap();
    caller.start_agent_for(id.0);
    run(&caller, id).await;
    start_subagent(&caller, id, "agent-a", "session-1").await;

    caller
        .record_notification(id, NotificationWrite::RaiseIfNoOwnWorkLive, at(TEST_STAMP))
        .await
        .unwrap();
    assert_eq!(
        rows.task(id).unwrap().sub_status,
        crate::models::SubStatus::Active
    );

    caller.subagent_clear(id).await.unwrap();
    caller
        .record_notification(id, NotificationWrite::RaiseIfNoOwnWorkLive, at(TEST_STAMP))
        .await
        .unwrap();
    assert_eq!(
        rows.task(id).unwrap().sub_status,
        crate::models::SubStatus::NeedsInput
    );
}

#[tokio::test]
async fn record_user_prompt_submit_resumes_from_review_and_voids_a_stale_pending_stop() {
    let (caller, rows) = caller();
    let id = caller
        .create_task(blank_task(), "operator".to_string())
        .await
        .unwrap();
    caller.start_agent_for(id.0);
    run(&caller, id).await;
    start_subagent(&caller, id, "agent-a", "session-1").await;
    caller
        .try_record_stop(
            id,
            at("2026-01-01 00:00:00.000"),
            crate::models::BackgroundWork::default(),
        )
        .await
        .unwrap();
    assert!(rows.task(id).unwrap().stop_pending);

    let outcome = caller
        .record_user_prompt_submit(id, at(TEST_STAMP), at("2026-01-02 00:00:00.000"))
        .await
        .unwrap();
    assert!(outcome.won());
    assert!(!rows.task(id).unwrap().stop_pending);
    assert_eq!(
        rows.task(id).unwrap().status,
        crate::models::TaskStatus::Running
    );
}

#[tokio::test]
async fn record_user_prompt_submit_refuses_a_done_task() {
    let (caller, _rows) = caller();
    let id = caller
        .create_task(blank_task(), "operator".to_string())
        .await
        .unwrap();
    let outcome = caller
        .record_user_prompt_submit(id, at(TEST_STAMP), at(TEST_STAMP))
        .await
        .unwrap();
    assert!(!outcome.won());
}

#[tokio::test]
async fn mark_pr_learnings_gate_shown_refuses_a_repeat() {
    let (caller, _rows) = caller();
    let id = caller
        .create_task(blank_task(), "operator".to_string())
        .await
        .unwrap();
    let first = caller
        .mark_pr_learnings_gate_shown(id, at(TEST_STAMP))
        .await
        .unwrap();
    assert!(first.won());
    let second = caller
        .mark_pr_learnings_gate_shown(id, at(TEST_STAMP))
        .await
        .unwrap();
    assert!(!second.won());
}

// -- Stragglers ---------------------------------------------------------------

#[tokio::test]
async fn batch_patch_sub_status_updates_many_and_ignores_missing_ids() {
    let (caller, rows) = caller();
    let running = bindings::Task {
        status: "running".into(),
        sub_status: "active".into(),
        ..blank_task()
    };
    let a = caller
        .create_task(running.clone(), "operator".to_string())
        .await
        .unwrap();
    let b = caller
        .create_task(running, "operator".to_string())
        .await
        .unwrap();
    caller
        .batch_patch_sub_status(
            vec![
                (a, SubStatus::Active),
                (b, SubStatus::Stale),
                (TaskId(999), SubStatus::Active),
            ],
            "operator".to_string(),
        )
        .await
        .unwrap();
    assert_eq!(
        rows.task(a).unwrap().sub_status,
        crate::models::SubStatus::Active
    );
    assert_eq!(
        rows.task(b).unwrap().sub_status,
        crate::models::SubStatus::Stale
    );
}

// -- Host registry --------------------------------------------------------

#[tokio::test]
async fn register_host_upserts_by_id() {
    // `SharedRows` deliberately exposes no `hosts` reader yet (see its
    // own comment), so this only exercises that a second registration of
    // the same id is accepted rather than refused as a duplicate.
    let (caller, _rows) = alices_caller();
    let first = caller
        .register_host("host-a".into(), "laptop".into(), "alice".into())
        .await
        .unwrap();
    assert!(first.won());
    let second = caller
        .register_host("host-a".into(), "renamed".into(), "alice".into())
        .await
        .unwrap();
    assert!(second.won());
}

/// `core.allium: LocalHostOwnerIsWrittenOnce`, enforced: nobody names
/// another identity as owner, and an owned host's owner never changes.
#[tokio::test]
async fn register_host_keeps_an_owner_written_once() {
    let (caller, _rows) = alices_caller();
    assert!(caller
        .register_host("host-a".into(), "laptop".into(), "alice".into())
        .await
        .unwrap()
        .won());

    assert!(
        !caller
            .register_host("host-b".into(), "".into(), "bob".into())
            .await
            .unwrap()
            .won(),
        "alice may not register a host as bob's"
    );
    assert!(
        !caller
            .register_host("host-a".into(), "laptop".into(), String::new())
            .await
            .unwrap()
            .won(),
        "an owned host cannot be disowned"
    );
    let bob = caller.with_sender("bob");
    assert!(
        !bob.register_host("host-a".into(), "mine".into(), "bob".into())
            .await
            .unwrap()
            .won(),
        "bob cannot take over alice's host"
    );
}

/// `store-split.allium` D11: a NEW host row must name its owner. Host ids are
/// public, so an ownerless row would go to whoever registered the id next —
/// a teammate could lock a new machine out of its own host.
#[tokio::test]
async fn register_host_refuses_an_ownerless_new_host() {
    let (caller, _rows) = alices_caller();
    assert!(
        !caller
            .register_host("fresh".into(), "laptop".into(), String::new())
            .await
            .unwrap()
            .won(),
        "a new host may not be registered ownerless"
    );
    // The id stays free for its real owner.
    assert!(caller
        .register_host("fresh".into(), "laptop".into(), "alice".into())
        .await
        .unwrap()
        .won());
}

#[tokio::test]
async fn register_host_refuses_an_empty_id() {
    let (caller, _rows) = caller();
    let outcome = caller
        .register_host(String::new(), "label".into(), "owner".into())
        .await
        .unwrap();
    assert!(!outcome.won());
}

/// store-split.allium D11: a `patch_task` that releases a held window
/// compares no caller with the host's owner, so another board may null it.
#[tokio::test]
async fn another_board_may_release_the_window_by_patching_the_row() {
    let (caller, rows) = caller();
    let bob = caller
        .with_sender("bob")
        .with_registered_host("bobs", "bob");
    let id = bob
        .create_task(
            bindings::Task {
                host: "bobs".into(),
                owner: "bob".into(),
                created_by: "bob".into(),
                ..blank_task()
            },
            "operator".to_string(),
        )
        .await
        .unwrap();
    bob.start_agent_for(id.0);
    let window = |w: &str| bindings::TaskPatch {
        tmux_window: Some(w.into()),
        ..blank_task_patch()
    };
    assert!(bob
        .patch_task(id, window("dispatch:x"), "operator".to_string())
        .await
        .unwrap()
        .won());
    let alice = bob.as_user("alice");
    assert!(alice
        .patch_task(id, window(""), "operator".to_string())
        .await
        .unwrap()
        .won());
    assert!(rows.task(id).unwrap().tmux_window.is_none());
}
