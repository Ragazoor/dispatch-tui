// ---------------------------------------------------------------------------
// Wrap-up and exit-session as request rows — the board's session host
// (`store-split.allium: SessionRequest`)
// ---------------------------------------------------------------------------
//
// The board reacts to the session rows its subscription delivers: it serves
// `requested` rows (`HostClaimsSessionRequest` ->
// `WrapUpRebase` / `ExitSessionTeardown`), tears down the window of an
// exit_session row it sees fail (`KillWindowOfFailedExitSession`), and at
// startup first fails the rows a previous board left `running`
// (`HostRestartFailsInterruptedSessionRequests`, which also kills the window
// of an exit_session row it failed) and then catches up on `requested` ones
// (W8).
use super::*;
use crate::models::{SessionRequestId, SessionRequestKind, SessionRequestState, WrapUpMode};
use crate::store::{SessionRequestAnswer, SessionRequestRead, SessionRequestStore};
use crate::sync::{InjectedFault, MemoryReducerCaller, SettledIdentity, SharedRows};

/// The worktree `DispatchScript::finish()` scripts its git calls for.
const REPO: &str = "/repo";
const WORKTREE: &str = "/repo/.worktrees/42-fix-bug";

struct SessionRig {
    rt: TuiRuntime,
    _msgs: mpsc::UnboundedReceiver<Message>,
    db: Arc<Store>,
    caller: Arc<MemoryReducerCaller>,
    rows: Arc<SharedRows>,
    _host_dir: tempfile::TempDir,
}

async fn session_rig(runner: Arc<dyn ProcessRunner>) -> SessionRig {
    let identity = Arc::new(SettledIdentity::default());
    identity.settle("test-user");
    session_rig_with_identity(runner, identity).await
}

async fn session_rig_with_identity(
    runner: Arc<dyn ProcessRunner>,
    identity: Arc<SettledIdentity>,
) -> SessionRig {
    let rows = Arc::new(SharedRows::new());
    let clock: Arc<dyn crate::clock::Clock> = Arc::new(crate::clock::SystemClock);
    let caller = Arc::new(
        MemoryReducerCaller::new(rows.clone(), clock.clone())
            .with_sender("test-user")
            .with_registered_host(crate::store::MEMORY_HOST_ID, "test-user")
            .with_registered_host("other-host", "test-user"),
    );
    let host_dir = tempfile::tempdir().unwrap();
    let db = Arc::new(
        Store::new(
            rows.clone(),
            caller.clone(),
            identity,
            clock,
            crate::store::MEMORY_HOST_ID.to_string(),
            host_dir.path(),
        )
        .with_memory_caller(caller.clone()),
    );
    let (tx, msgs) = mpsc::unbounded_channel();
    let rt = make_runtime(db.clone(), tx, runner).await;
    SessionRig {
        rt,
        _msgs: msgs,
        db,
        caller,
        rows,
        _host_dir: host_dir,
    }
}

fn asked(answer: SessionRequestAnswer) -> SessionRequestId {
    match answer {
        SessionRequestAnswer::Requested(id) => id,
        SessionRequestAnswer::Refused(why) => panic!("expected the request to apply: {why}"),
    }
}

impl SessionRig {
    /// A task running on this host, with the worktree the finish script expects
    /// and a window. Patched in directly, not dispatched: a dispatch request
    /// finishing in the same millisecond as the wrap-up would void the exit
    /// token (`store-split.allium`, W3).
    async fn running_task(&self) -> models::TaskId {
        let task = create_task_returning(
            &*self.db,
            "Wrap me",
            "desc",
            REPO,
            None,
            models::TaskStatus::Running,
        )
        .await
        .unwrap();
        self.db.give_agent(task.id);
        self.db
            .patch_task(
                task.id,
                &crate::store::TaskPatch::new()
                    .worktree(Some(WORKTREE))
                    .host(Some(crate::store::MEMORY_HOST_ID))
                    .tmux_window(Some(&test_tmux_window(&format!("task-{}", task.id.0)))),
                &crate::models::ChangeActor::Operator,
            )
            .await
            .unwrap();
        task.id
    }

    async fn wrap_up(&self, task: models::TaskId, action: WrapUpMode) -> SessionRequestId {
        asked(
            self.rt
                .task_svc
                .request_wrap_up(task, action)
                .await
                .unwrap(),
        )
    }

    async fn state(&self, id: SessionRequestId) -> SessionRequestState {
        self.db.session_request(id).await.unwrap().unwrap().state
    }

    /// The exit_session row of a close of `task`, accepted by the module.
    async fn close(&self, task: models::TaskId) -> SessionRequestId {
        let token = self.wrap_up(task, WrapUpMode::Done).await;
        asked(
            self.rt
                .task_svc
                .request_exit_session(
                    task,
                    token,
                    WrapUpMode::Done,
                    None,
                    &crate::models::ChangeActor::Operator,
                )
                .await
                .unwrap(),
        )
    }
}

async fn join_all(handles: Vec<tokio::task::JoinHandle<()>>) {
    for handle in handles {
        handle.await.unwrap();
    }
}

fn kill_calls(runner: &MockProcessRunner) -> usize {
    runner
        .flattened_calls()
        .iter()
        .filter(|c| c.contains("kill-window"))
        .count()
}

/// A `requested` session row naming `host`, written straight into the
/// subscription as `requested_by` — a rebase wrap-up for task 1, which need not
/// exist.
fn seed_row(rows: &SharedRows, id: i64, host: &str, requested_by: &str) {
    rows.upsert_session_request(&crate::spacetime::bindings::SessionRequest {
        id,
        task_id: 1,
        kind: "wrap_up".into(),
        action: "rebase".into(),
        host: host.into(),
        requested_by: requested_by.into(),
        state: "requested".into(),
        requested_at: "2026-10-12 12:00:00.000".into(),
        claimed_at: String::new(),
        finished_at: String::new(),
        reason: String::new(),
        pr_url: String::new(),
        wrap_up_request: 0,
        tmux_window: String::new(),
        chained_task: 0,
        deadline: "2099-01-01 00:00:00.000".into(),
    });
}

// -- The reactor serves every row ------------------------------------------------

/// A rebase row is claimed, rebased and reported done by the reactor — once,
/// however often the pump redelivers the set.
#[tokio::test]
async fn the_host_serves_wrap_up_rows_once() {
    let runner = DispatchScript::finish().no_remote().shared_runner();
    let r = session_rig(runner.clone()).await;
    let task = r.running_task().await;
    let mine = r.wrap_up(task, WrapUpMode::Rebase).await;

    join_all(r.rt.serve_session_requests().await).await;
    let again = r.rt.serve_session_requests().await;

    assert_eq!(r.state(mine).await, SessionRequestState::Done);
    assert!(again.is_empty(), "a row is handed out once");
}

/// A row naming another host is served like any other
/// (`sync.allium: SubscribeToSessionRequests`): one board serves the store.
#[tokio::test]
async fn a_wrap_up_row_naming_another_host_is_served() {
    let r = session_rig(DispatchScript::finish().no_remote().shared_runner()).await;
    let task = r.running_task().await;
    let crate::sync::ReducerOutcome::Applied(ids) = crate::sync::ReducerCaller::request_wrap_up(
        &*r.caller,
        task,
        "other-host".into(),
        "rebase".into(),
    )
    .await
    .unwrap() else {
        panic!("a wrap-up asked as another host must apply");
    };

    join_all(r.rt.serve_session_requests().await).await;

    assert_eq!(
        r.state(SessionRequestId(ids[0])).await,
        SessionRequestState::Done
    );
}

/// A claim that never reached the module leaves the row `requested` and this
/// board's to serve: the next reload hands it out again.
#[tokio::test]
async fn a_session_claim_that_could_not_be_sent_is_retried_on_the_next_reload() {
    let r = session_rig(DispatchScript::finish().no_remote().shared_runner()).await;
    let task = r.running_task().await;
    let id = r.wrap_up(task, WrapUpMode::Rebase).await;
    r.caller
        .fail_next("claim_session_request", InjectedFault::Unsent);

    join_all(r.rt.serve_session_requests().await).await;
    assert_eq!(r.state(id).await, SessionRequestState::Requested);

    join_all(r.rt.serve_session_requests().await).await;
    assert_eq!(r.state(id).await, SessionRequestState::Done);
}

/// store-split.allium D11: a row naming this host is served whoever requested
/// it.
#[tokio::test]
async fn the_host_serves_a_session_row_another_identity_requested() {
    let r = session_rig(Arc::new(MockProcessRunner::new(vec![]))).await;
    seed_row(&r.rows, 99, crate::store::MEMORY_HOST_ID, "beef");

    assert_eq!(r.rt.serve_session_requests().await.len(), 1);
}

/// An exit_session row is served too: the window it names is killed and the
/// row reported done, and a wrap_up row written already done is never work.
#[tokio::test]
async fn the_host_serves_an_exit_session_row_and_skips_rows_with_no_host_work() {
    let runner = Arc::new(MockProcessRunner::new(vec![
        MockProcessRunner::ok(), // show-options: no awaiting tag
        MockProcessRunner::ok(), // kill-window
    ]));
    let r = session_rig(runner.clone()).await;
    let task = r.running_task().await;
    let close = r.close(task).await;

    let served = r.rt.serve_session_requests().await;
    assert_eq!(served.len(), 1, "the done wrap_up row is not work");
    join_all(served).await;

    assert_eq!(r.state(close).await, SessionRequestState::Done);
    assert_eq!(kill_calls(&runner), 1);
}

// -- KillWindowOfFailedExitSession -----------------------------------------------

/// A teardown that itself failed leaves the window alive on a task whose close
/// already cleared it; the reactor SEES the row fail and tries once more.
/// Rows it first sees already failed are history and are left alone.
#[tokio::test]
async fn an_exit_session_row_seen_to_fail_has_its_window_killed_once_more() {
    let runner = Arc::new(MockProcessRunner::new(vec![
        MockProcessRunner::ok(), // show-options: no awaiting tag
        MockProcessRunner::fail("kill-window: boom"),
        MockProcessRunner::ok(), // show-options: no awaiting tag
        MockProcessRunner::ok(),
    ]));
    let r = session_rig(runner.clone()).await;
    let task = r.running_task().await;
    let close = r.close(task).await;

    join_all(r.rt.serve_session_requests().await).await;
    assert_eq!(r.state(close).await, SessionRequestState::Failed);
    assert_eq!(kill_calls(&runner), 1, "the teardown itself");

    join_all(r.rt.serve_session_requests().await).await;
    assert_eq!(kill_calls(&runner), 2, "one more attempt");

    join_all(r.rt.serve_session_requests().await).await;
    assert_eq!(kill_calls(&runner), 2, "and only one");
}

/// A row first seen already failed is history: this board was not running
/// when it failed, and does not go killing windows for it.
#[tokio::test]
async fn an_exit_session_row_first_seen_failed_is_history() {
    let runner = Arc::new(MockProcessRunner::new(vec![]));
    let r = session_rig(runner.clone()).await;
    r.rows
        .upsert_session_request(&crate::spacetime::bindings::SessionRequest {
            id: 12,
            task_id: 1,
            kind: "exit_session".into(),
            action: "done".into(),
            host: crate::store::MEMORY_HOST_ID.into(),
            requested_by: "test-user".into(),
            state: "failed".into(),
            requested_at: "2026-10-12 12:00:00.000".into(),
            claimed_at: String::new(),
            finished_at: "2026-10-12 12:00:40.000".into(),
            reason: "timed out".into(),
            pr_url: String::new(),
            wrap_up_request: 3,
            tmux_window: "task-1".into(),
            chained_task: 0,
            deadline: "2026-10-12 12:00:30.000".into(),
        });

    let served = r.rt.serve_session_requests().await;

    assert!(served.is_empty());
    assert!(runner.recorded_calls().is_empty());
}

// -- Startup ------------------------------------------------------------------------

/// `HostRestartFailsInterruptedSessionRequests` then W8's catch-up: at startup
/// the board first fails the rows a previous board left `running` ("host
/// restarted"), kills the window of an exit_session row it failed, and then
/// serves the rows still `requested`.
#[tokio::test]
async fn startup_fails_interrupted_rows_kills_their_windows_then_serves_requested_ones() {
    let mut responses = vec![
        (None, MockProcessRunner::ok()), // show-options: no awaiting tag
        (None, MockProcessRunner::ok()), // the interrupted close's kill
    ];
    responses.extend(DispatchScript::finish().no_remote().responses());
    let runner = Arc::new(MockProcessRunner::new_with_delays(responses));
    let r = session_rig(runner.clone()).await;

    let interrupted_task = r.running_task().await;
    let interrupted_close = r.close(interrupted_task).await;
    // The previous board claimed the teardown, then died before it ran.
    assert!(r.db.claim_session_request(interrupted_close).await.unwrap());
    let interrupted_row =
        r.db.session_request(interrupted_close)
            .await
            .unwrap()
            .unwrap();
    assert_eq!(interrupted_row.kind, SessionRequestKind::ExitSession);

    let waiting_task = r.running_task().await;
    let waiting = r.wrap_up(waiting_task, WrapUpMode::Rebase).await;

    join_all(r.rt.recover_session_requests().await).await;

    let failed =
        r.db.session_request(interrupted_close)
            .await
            .unwrap()
            .unwrap();
    assert_eq!(failed.state, SessionRequestState::Failed);
    assert_eq!(failed.reason.as_deref(), Some("host restarted"));
    assert_eq!(
        kill_calls(&runner),
        1,
        "the window the failed row names is killed, best effort"
    );
    assert_eq!(
        r.state(waiting).await,
        SessionRequestState::Done,
        "a requested row from the initial rows is picked up, after the sweep"
    );
}

/// A running wrap_up row is failed and not resumed: the process running it is
/// gone and the worktree may be mid-rebase.
#[tokio::test]
async fn startup_does_not_resume_an_interrupted_rebase() {
    let runner = Arc::new(MockProcessRunner::new(vec![]));
    let r = session_rig(runner.clone()).await;
    let task = r.running_task().await;
    let id = r.wrap_up(task, WrapUpMode::Rebase).await;
    assert!(r.db.claim_session_request(id).await.unwrap());

    join_all(r.rt.recover_session_requests().await).await;

    let row = r.db.session_request(id).await.unwrap().unwrap();
    assert_eq!(row.state, SessionRequestState::Failed);
    assert_eq!(row.reason.as_deref(), Some("host restarted"));
    assert!(runner.recorded_calls().is_empty());
}
