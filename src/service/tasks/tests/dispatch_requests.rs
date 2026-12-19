//! Dispatch as request rows, board side (`store-split.allium: DispatchRequest`).
//!
//! Two halves of one flow, pinned against the in-memory store so the row can
//! be driven and inspected directly:
//!
//! - **Asking** — `TaskService::request_dispatch`, the one call every launch
//!   path makes (`store-split.allium: RequestDispatch`, D6). It writes the
//!   request through the module's claim and provisions NOTHING itself.
//! - **Provisioning** — `TaskService::serve_dispatch_request`, this host's
//!   reaction to a `requested` row naming it (`store-split.allium:
//!   HostClaimsDispatch`, `dispatch.allium: ProvisionDispatch`): claim the
//!   row, provision with the row's mode under the row's deadline, and report
//!   dispatched or failed. The module writes the task's worktree, window and
//!   host, and releases the claim on failure; the host releases nothing.
//!
//! The deadline is driven through the injected clock
//! (`dispatch.allium: ProvisioningStopsAtTheDeadline`): a stalled subprocess
//! spends the time it is given on the [`FixedClock`], never the wall clock.

use super::*;

use std::future::Future;
use std::process::Output;
use std::sync::Mutex;
use std::time::Duration;

use chrono::TimeZone;

use crate::clock::FixedClock;
use crate::dispatch::mock_sequence::{DispatchScript, Step};
use crate::models::{
    DispatchMode, DispatchOrigin, DispatchRequest, DispatchRequestId, DispatchRequestState, Task,
};
use crate::process::{MockProcessRunner, ProcessRunner};
use crate::service::ServedDispatch;
use crate::store::RequestDispatchAnswer;
use crate::sync::{InjectedFault, MemoryReducerCaller, ReducerCaller, SettledIdentity, SharedRows};

/// The in-memory store with its caller and rows in hand, all on one
/// [`FixedClock`] — the module's clock that stamps `requested_at` and the
/// host's clock that reads the deadline are the same instant source, as they
/// are in production up to clock skew.
struct Fx {
    db: Arc<dyn store::TaskStore>,
    caller: Arc<MemoryReducerCaller>,
    rows: Arc<SharedRows>,
    clock: FixedClock,
    _host_dir: tempfile::TempDir,
}

fn fx() -> Fx {
    let rows = Arc::new(SharedRows::new());
    rows.mark_seeded();
    let clock = FixedClock::new(
        chrono::Utc
            .with_ymd_and_hms(2026, 10, 11, 12, 0, 0)
            .unwrap(),
    );
    let caller = Arc::new(
        MemoryReducerCaller::new(rows.clone(), Arc::new(clock.clone())).with_sender("test-user"),
    );
    let identity = Arc::new(SettledIdentity::default());
    identity.settle("test-user");
    let host_dir = tempfile::tempdir().unwrap();
    let db: Arc<dyn store::TaskStore> = Arc::new(Store::new(
        rows.clone(),
        caller.clone(),
        identity,
        Arc::new(clock.clone()),
        host_dir.path(),
    ));
    Fx {
        db,
        caller,
        rows,
        clock,
        _host_dir: host_dir,
    }
}

impl Fx {
    /// A service on this fixture's store and clock, provisioning through
    /// `runner`.
    fn svc(&self, runner: Arc<dyn ProcessRunner>) -> TaskService {
        super::task_svc_with_runner(&self.db, runner).with_clock(Arc::new(self.clock.clone()))
    }

    /// A backlog task rooted at a temp repo whose `.worktrees/<id>-<slug>`
    /// already exists, i.e. the reuse branch `DispatchScript::dispatch`
    /// scripts. The tempdir is returned so the caller keeps it alive.
    async fn backlog_task(&self, tag: Option<TaskTag>) -> (Task, tempfile::TempDir) {
        let svc = self.svc(MockProcessRunner::unused());
        let id = svc
            .create_task(
                CreateTaskParams {
                    tag,
                    ..make_task_params_on_branch("/placeholder", "main")
                },
                &crate::models::ChangeActor::Operator,
            )
            .await
            .unwrap();
        let task = svc.get_task(id).await.unwrap();
        let slug = format!("{}-{}", id, crate::models::slugify(&task.title));
        let (dir, repo_path, _) = crate::dispatch::tests::make_test_repo_with_worktree(&slug);
        svc.update_task(
            UpdateTaskParams::for_task(id).repo_path(repo_path),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
        (svc.get_task(id).await.unwrap(), dir)
    }

    async fn row(&self, id: DispatchRequestId) -> DispatchRequest {
        self.db
            .dispatch_request(id)
            .await
            .unwrap()
            .expect("the request row is in this host's subscription")
    }
}

fn requested(answer: RequestDispatchAnswer) -> DispatchRequestId {
    match answer {
        RequestDispatchAnswer::Requested(id) => id,
        RequestDispatchAnswer::Refused(why) => panic!("expected the request to apply: {why}"),
    }
}

/// Poll a future the in-memory caller answers without ever suspending. For a
/// call made from inside a [`ProcessRunner`], which runs on a blocking thread
/// with no runtime to await on.
fn ready<F: Future>(f: F) -> F::Output {
    let mut f = std::pin::pin!(f);
    match f
        .as_mut()
        .poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
    {
        std::task::Poll::Ready(v) => v,
        std::task::Poll::Pending => panic!("the in-memory caller answers synchronously"),
    }
}

// ===========================================================================
// Asking: RequestDispatch through the service
// ===========================================================================

/// The request names no host, carries the caller's origin and mode, claims
/// the task in the same transaction — and provisions nothing: the runner
/// panics on any call.
#[tokio::test]
async fn request_dispatch_writes_a_row_and_provisions_nothing() {
    let fx = fx();
    let (task, _repo) = fx.backlog_task(None).await;
    let runner = Arc::new(MockProcessRunner::new(vec![]));
    let svc = fx.svc(runner.clone());

    let id = requested(
        svc.request_dispatch(
            task.id,
            DispatchOrigin::User,
            Some(DispatchMode::Dispatch),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap(),
    );

    let row = fx.row(id).await;
    assert_eq!(row.task_id, task.id);
    assert_eq!(row.host, "", "a new row names no host");
    assert_eq!(row.origin, DispatchOrigin::User);
    assert_eq!(row.mode, DispatchMode::Dispatch);
    assert_eq!(row.state, DispatchRequestState::Requested);

    let claimed = svc.get_task(task.id).await.unwrap();
    assert_eq!(
        claimed.status,
        TaskStatus::Running,
        "the claim is the request"
    );
    assert!(claimed.worktree.is_none());
    assert!(
        runner.recorded_calls().is_empty(),
        "asking provisions nothing inline: {:?}",
        runner.recorded_calls()
    );
}

/// No mode: the module derives it (MCP asks this way).
#[tokio::test]
async fn request_dispatch_without_a_mode_lets_the_module_derive_it() {
    let fx = fx();
    let (task, _repo) = fx.backlog_task(Some(TaskTag::Research)).await;
    let svc = fx.svc(MockProcessRunner::unused());

    let id = requested(
        svc.request_dispatch(
            task.id,
            DispatchOrigin::Mcp,
            None,
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap(),
    );

    let row = fx.row(id).await;
    assert_eq!(row.mode, DispatchMode::Research);
    assert_eq!(row.origin, DispatchOrigin::Mcp);
}

/// A refusal is an ORDINARY answer (`RequestDispatch` guidance), not an
/// error: it is how a caller learns another entry point got there first.
#[tokio::test]
async fn a_refused_request_is_an_answer_and_writes_nothing() {
    let fx = fx();
    let (task, _repo) = fx.backlog_task(None).await;
    let svc = fx.svc(MockProcessRunner::unused());
    requested(
        svc.request_dispatch(
            task.id,
            DispatchOrigin::User,
            Some(DispatchMode::Dispatch),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap(),
    );

    let second = svc
        .request_dispatch(
            task.id,
            DispatchOrigin::Mcp,
            None,
            &crate::models::ChangeActor::Operator,
        )
        .await
        .expect("a refusal is not an error");

    match second {
        RequestDispatchAnswer::Refused(why) => assert!(why.contains("backlog"), "{why}"),
        other => panic!("a claimed task must be refused, got {other:?}"),
    }
    assert_eq!(fx.rows.dispatch_requests().len(), 1);
}

// ===========================================================================
// Provisioning: HostClaimsDispatch + ProvisionDispatch
// ===========================================================================

/// The happy path: claim, provision, report. The task's worktree, window and
/// host are written by the module from the report, and the row ends
/// dispatched with the same values.
#[tokio::test]
async fn serve_claims_provisions_and_reports_dispatched() {
    let fx = fx();
    let (task, _repo) = fx.backlog_task(None).await;
    let runner = DispatchScript::dispatch().shared_runner();
    let svc = fx.svc(runner);
    let id = requested(
        svc.request_dispatch(
            task.id,
            DispatchOrigin::User,
            Some(DispatchMode::Dispatch),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap(),
    );

    let outcome = svc.serve_dispatch_request(fx.row(id).await).await;

    let ServedDispatch::Dispatched(result) = outcome else {
        panic!("expected Dispatched, got {outcome:?}");
    };
    let row = fx.row(id).await;
    assert_eq!(row.state, DispatchRequestState::Dispatched);
    assert_eq!(row.worktree.as_deref(), Some(result.worktree_path.as_str()));
    assert!(
        row.claimed_at.is_some(),
        "the host claimed the row before provisioning"
    );

    let stored = svc.get_task(task.id).await.unwrap();
    assert_eq!(stored.status, TaskStatus::Running);
    assert_eq!(
        stored.worktree.as_deref(),
        Some(result.worktree_path.as_str())
    );
    assert_eq!(
        stored.tmux_window.as_ref().map(|w| w.as_str()),
        Some(result.tmux_window.as_str())
    );
}

/// `dispatch.allium: CodexSessionSkills`: the runner a dispatch provisions
/// through still knows the board's Codex home.
#[tokio::test]
async fn serve_launches_codex_with_the_task_model_and_the_boards_codex_home() {
    // obligation: invariant.ModelPicksTheHarness
    for alias in ["gpt-6.3-astra", "gpt-6.2-astra"] {
        check_codex_dispatch(alias).await;
    }
}

async fn check_codex_dispatch(alias: &str) {
    let fx = fx();
    let (task, _repo) = fx.backlog_task(None).await;
    let home = tempfile::tempdir().unwrap();
    crate::setup::codex_skills::install_fixture(home.path());
    let runner = Arc::new(
        DispatchScript::dispatch()
            .runner()
            .with_codex_home(home.path()),
    );
    let svc = fx.svc(runner.clone());
    svc.update_task(
        UpdateTaskParams::for_task(task.id)
            .model(Some(crate::models::TaskModel::parse(alias).unwrap())),
        &crate::models::ChangeActor::Operator,
    )
    .await
    .unwrap();
    let id = requested(
        svc.request_dispatch(
            task.id,
            DispatchOrigin::User,
            Some(DispatchMode::Dispatch),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap(),
    );

    let outcome = svc.serve_dispatch_request(fx.row(id).await).await;

    assert!(
        matches!(outcome, ServedDispatch::Dispatched(_)),
        "{outcome:?}"
    );
    let calls = runner.recorded_calls();
    let (_, window) = calls
        .iter()
        .find(|(_, args)| args.contains(&"new-window".to_string()))
        .expect("the dispatch opens a window");
    let want = format!("CODEX_HOME={}", home.path().display());
    assert!(window.contains(&want), "missing {want}: {window:?}");
    let launch = calls
        .iter()
        .flat_map(|(_, args)| args)
        .find(|arg| arg.contains("codex-session codex "))
        .expect("Codex launch");
    assert!(launch.contains(&format!(" -m {alias} ")), "{launch}");
    assert!(
        launch.contains(&format!(r#"-c 'model="{alias}"'"#)),
        "{launch}"
    );
}

/// D3: the mode is read from the row, never re-derived. A plain task whose row
/// names `research` gets the research agent.
#[tokio::test]
async fn serve_launches_the_agent_the_row_names() {
    let fx = fx();
    let (task, _repo) = fx.backlog_task(None).await;
    let svc = fx.svc(DispatchScript::dispatch().shared_runner());
    let id = requested(
        svc.request_dispatch(
            task.id,
            DispatchOrigin::User,
            Some(DispatchMode::Research),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap(),
    );

    let outcome = svc.serve_dispatch_request(fx.row(id).await).await;

    let ServedDispatch::Dispatched(result) = outcome else {
        panic!("expected Dispatched, got {outcome:?}");
    };
    let prompt =
        std::fs::read_to_string(format!("{}/.claude-prompt", result.worktree_path)).unwrap();
    assert!(
        prompt.contains(crate::dispatch::RESEARCH_AGENT_INTRO),
        "the row's research mode must reach the research agent: {prompt}"
    );
}

/// `tasks.allium: CreateQuickTask` — a `quick` row launches the quick-dispatch
/// agent with its own prompt variant.
#[tokio::test]
async fn serve_launches_the_quick_agent_for_a_quick_row() {
    let fx = fx();
    let (task, _repo) = fx.backlog_task(None).await;
    let svc = fx.svc(DispatchScript::dispatch().shared_runner());
    let id = requested(
        svc.request_dispatch(
            task.id,
            DispatchOrigin::Quick,
            Some(DispatchMode::Quick),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap(),
    );

    let outcome = svc.serve_dispatch_request(fx.row(id).await).await;

    let ServedDispatch::Dispatched(result) = outcome else {
        panic!("expected Dispatched, got {outcome:?}");
    };
    let prompt =
        std::fs::read_to_string(format!("{}/.claude-prompt", result.worktree_path)).unwrap();
    assert!(
        prompt.contains("quick-dispatched task"),
        "a quick row must reach build_quick_dispatch_prompt: {prompt}"
    );
}

/// `OnlyTheClaimedRequestProvisions`: a row another board (or an earlier
/// delivery) already claimed is refused at the claim, and nothing runs.
#[tokio::test]
async fn serve_provisions_nothing_when_its_claim_is_refused() {
    let fx = fx();
    let (task, _repo) = fx.backlog_task(None).await;
    let runner = Arc::new(MockProcessRunner::new(vec![]));
    let svc = fx.svc(runner.clone());
    let id = requested(
        svc.request_dispatch(
            task.id,
            DispatchOrigin::User,
            Some(DispatchMode::Dispatch),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap(),
    );
    let stale_copy = fx.row(id).await;
    assert!(fx.caller.claim_dispatch_request(id).await.unwrap().won());

    let outcome = svc.serve_dispatch_request(stale_copy).await;

    assert!(
        matches!(outcome, ServedDispatch::ClaimRefused(_)),
        "expected ClaimRefused, got {outcome:?}"
    );
    assert!(runner.recorded_calls().is_empty());
}

/// A claim that got no answer is not a refusal: it is `ClaimNotSent`, so the
/// host reactor serves the row again, and nothing is provisioned meanwhile.
#[tokio::test]
async fn serve_tells_an_unsent_claim_from_a_refused_one() {
    let fx = fx();
    let (task, _repo) = fx.backlog_task(None).await;
    let runner = Arc::new(MockProcessRunner::new(vec![]));
    let svc = fx.svc(runner.clone());
    let id = requested(
        svc.request_dispatch(
            task.id,
            DispatchOrigin::User,
            Some(DispatchMode::Dispatch),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap(),
    );
    fx.caller
        .fail_next("claim_dispatch_request", InjectedFault::Unsent);

    let outcome = svc.serve_dispatch_request(fx.row(id).await).await;

    assert!(
        matches!(outcome, ServedDispatch::ClaimNotSent(_)),
        "expected ClaimNotSent, got {outcome:?}"
    );
    assert_eq!(fx.row(id).await.state, DispatchRequestState::Requested);
    assert!(runner.recorded_calls().is_empty());
}

/// A provisioning failure is rolled back here and REPORTED; the module fails
/// the row with the host's reason and releases the claim.
#[tokio::test]
async fn serve_reports_a_provisioning_failure_and_the_module_releases_the_claim() {
    let fx = fx();
    let (task, _repo) = fx.backlog_task(None).await;
    let svc = fx.svc(
        DispatchScript::dispatch()
            .fails_at(Step::NewWindow)
            .shared_runner(),
    );
    let id = requested(
        svc.request_dispatch(
            task.id,
            DispatchOrigin::User,
            Some(DispatchMode::Dispatch),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap(),
    );

    let outcome = svc.serve_dispatch_request(fx.row(id).await).await;

    let ServedDispatch::Failed(reason) = outcome else {
        panic!("expected Failed, got {outcome:?}");
    };
    let row = fx.row(id).await;
    assert_eq!(row.state, DispatchRequestState::Failed);
    assert_eq!(row.reason.as_deref(), Some(reason.as_str()));
    let stored = svc.get_task(task.id).await.unwrap();
    assert_eq!(stored.status, TaskStatus::Backlog);
    assert!(stored.worktree.is_none());
    assert!(stored.tmux_window.is_none());
}

/// `dispatch.allium: ALocallyRefusedReportWaitsForTheStore`, for the failure
/// report: one this board refused itself is sent again once the rows are
/// seeded, so the module fails the row and releases the claim now, not at
/// the backstop.
#[tokio::test]
async fn a_failure_report_refused_locally_is_sent_again() {
    let fx = fx();
    let (task, _repo) = fx.backlog_task(None).await;
    let svc = fx.svc(
        DispatchScript::dispatch()
            .fails_at(Step::NewWindow)
            .shared_runner(),
    );
    let id = requested(
        svc.request_dispatch(
            task.id,
            DispatchOrigin::User,
            Some(DispatchMode::Dispatch),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap(),
    );
    fx.caller
        .fail_next("report_dispatch_failed", InjectedFault::NotConnected);

    let outcome = svc.serve_dispatch_request(fx.row(id).await).await;

    let ServedDispatch::Failed(reason) = outcome else {
        panic!("expected Failed, got {outcome:?}");
    };
    let row = fx.row(id).await;
    assert_eq!(row.state, DispatchRequestState::Failed);
    assert_eq!(row.reason.as_deref(), Some(reason.as_str()));
    assert_eq!(
        fx.db.get_task(task.id).await.unwrap().unwrap().status,
        TaskStatus::Backlog,
        "the module released the claim"
    );
}

/// A failure report whose reply was lost landed: its resend is refused, as
/// the row is failed already, and the host answers with the reason the row
/// recorded.
#[tokio::test]
async fn a_failure_report_whose_reply_was_lost_keeps_the_recorded_reason() {
    let fx = fx();
    let (task, _repo) = fx.backlog_task(None).await;
    let svc = fx.svc(
        DispatchScript::dispatch()
            .fails_at(Step::NewWindow)
            .shared_runner(),
    );
    let id = requested(
        svc.request_dispatch(
            task.id,
            DispatchOrigin::User,
            Some(DispatchMode::Dispatch),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap(),
    );
    fx.caller
        .fail_next("report_dispatch_failed", InjectedFault::ReplyLost);

    let outcome = svc.serve_dispatch_request(fx.row(id).await).await;

    let ServedDispatch::Failed(reason) = outcome else {
        panic!("expected Failed, got {outcome:?}");
    };
    let row = fx.row(id).await;
    assert_eq!(row.state, DispatchRequestState::Failed);
    assert_eq!(row.reason.as_deref(), Some(reason.as_str()));
}

// ===========================================================================
// ProvisioningStopsAtTheDeadline
// ===========================================================================

fn is_fetch(args: &[&str]) -> bool {
    args.contains(&"fetch")
}

/// A runner whose `git fetch` stalls: it never answers on its own, so the only
/// way past it is the timeout the caller hands it. The stall spends exactly
/// that timeout — on the injected clock, not the wall clock — then fails the
/// way a killed subprocess does.
struct StallingFetch {
    inner: MockProcessRunner,
    clock: FixedClock,
    fetch_timeouts: Mutex<Vec<Duration>>,
}

impl ProcessRunner for StallingFetch {
    fn run(&self, program: &str, args: &[&str]) -> anyhow::Result<Output> {
        assert!(
            !is_fetch(args),
            "a stalled fetch run with no timeout never returns — provisioning must bound it"
        );
        self.inner.run(program, args)
    }

    fn run_with_timeout(
        &self,
        program: &str,
        args: &[&str],
        timeout: Duration,
    ) -> anyhow::Result<Output> {
        if is_fetch(args) {
            // Recorded by the inner mock so the call log stays complete.
            let _ = self.inner.run_with_timeout(program, args, timeout);
            self.fetch_timeouts.lock().unwrap().push(timeout);
            self.clock
                .advance(chrono::Duration::from_std(timeout).unwrap());
            anyhow::bail!("{program} timed out after {timeout:?}");
        }
        self.inner.run_with_timeout(program, args, timeout)
    }

    fn agent_binaries(&self) -> crate::process::AgentBinaries {
        self.inner.agent_binaries()
    }
}

/// The behavioural test D4 asks for: a provisioning whose subprocess stalls
/// fails at the row's deadline. The stalled call is bounded by the time left
/// to the deadline (not by a whole `SUBPROCESS_TIMEOUT`), the attempt stops
/// there, nothing is launched, and the failure is reported "deadline passed",
/// which releases the claim.
#[tokio::test]
async fn a_stalled_subprocess_fails_the_dispatch_at_the_rows_deadline() {
    let fx = fx();
    let (task, _repo) = fx.backlog_task(None).await;
    let stalling = Arc::new(StallingFetch {
        inner: DispatchScript::dispatch().runner(),
        clock: fx.clock.clone(),
        fetch_timeouts: Mutex::new(Vec::new()),
    });
    let svc = fx.svc(stalling.clone());
    let id = requested(
        svc.request_dispatch(
            task.id,
            DispatchOrigin::User,
            Some(DispatchMode::Dispatch),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap(),
    );
    // The row sat requested for 55s before this host served it: 5s are left
    // (one deadline from requested_at, whatever the state — D4).
    fx.clock.advance(chrono::Duration::seconds(55));

    let outcome = svc.serve_dispatch_request(fx.row(id).await).await;

    let timeouts = stalling.fetch_timeouts.lock().unwrap().clone();
    assert!(
        !timeouts.is_empty(),
        "the scripted fetch must have been reached"
    );
    assert!(
        timeouts.iter().all(|t| *t <= Duration::from_secs(5)),
        "a call made 5s before the deadline may run for at most 5s: {timeouts:?}"
    );
    let ServedDispatch::Failed(reason) = outcome else {
        panic!("expected Failed at the deadline, got {outcome:?}");
    };
    assert_eq!(reason, crate::dispatch::DEADLINE_PASSED);
    let row = fx.row(id).await;
    assert_eq!(row.state, DispatchRequestState::Failed);
    assert_eq!(row.reason.as_deref(), Some("deadline passed"));
    let calls = stalling.inner.flattened_calls();
    assert!(
        !calls.iter().any(|c| c.contains("new-window")),
        "nothing may be launched past the deadline: {calls:?}"
    );
    let stored = svc.get_task(task.id).await.unwrap();
    assert_eq!(stored.status, TaskStatus::Backlog, "the claim is released");
}

/// A row whose deadline has already passed when this host gets to it runs no
/// subprocess at all and fails "deadline passed".
#[tokio::test]
async fn a_row_served_after_its_deadline_runs_nothing() {
    let fx = fx();
    let (task, _repo) = fx.backlog_task(None).await;
    let runner = Arc::new(MockProcessRunner::new(vec![]));
    let svc = fx.svc(runner.clone());
    let id = requested(
        svc.request_dispatch(
            task.id,
            DispatchOrigin::User,
            Some(DispatchMode::Dispatch),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap(),
    );
    fx.clock.advance(chrono::Duration::seconds(61));

    let outcome = svc.serve_dispatch_request(fx.row(id).await).await;

    assert!(
        matches!(&outcome, ServedDispatch::Failed(r) if r == crate::dispatch::DEADLINE_PASSED),
        "expected Failed(deadline passed), got {outcome:?}"
    );
    assert!(
        runner.recorded_calls().is_empty(),
        "{:?}",
        runner.recorded_calls()
    );
    let row = fx.row(id).await;
    assert_eq!(row.state, DispatchRequestState::Failed);
    assert_eq!(row.reason.as_deref(), Some("deadline passed"));
}

// ===========================================================================
// A row that fails under this host
// ===========================================================================

/// A runner that runs `action` once, just before the first call whose command
/// line contains `needle`, then answers from `inner`. How a test makes the
/// row fail mid-provisioning — the module's backstop firing, or the task being
/// deleted — at a known point in the call sequence.
struct OnCall {
    inner: MockProcessRunner,
    needle: &'static str,
    action: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl OnCall {
    fn fire_if_due(&self, program: &str, args: &[&str]) {
        let line = format!("{program} {}", args.join(" "));
        if line.contains(self.needle) {
            if let Some(action) = self.action.lock().unwrap().take() {
                action();
            }
        }
    }
}

impl ProcessRunner for OnCall {
    fn run(&self, program: &str, args: &[&str]) -> anyhow::Result<Output> {
        self.fire_if_due(program, args);
        self.inner.run(program, args)
    }

    fn run_with_timeout(
        &self,
        program: &str,
        args: &[&str],
        timeout: Duration,
    ) -> anyhow::Result<Output> {
        self.fire_if_due(program, args);
        self.inner.run_with_timeout(program, args, timeout)
    }

    fn agent_binaries(&self) -> crate::process::AgentBinaries {
        self.inner.agent_binaries()
    }
}

/// The dispatch script, plus the teardown the host runs once it learns its
/// row failed: the rollback's presence check finds the window this attempt
/// opened, named after the agent the claim launched on the fixture's first
/// task, then spare successes.
async fn script_with_spare_teardown(fx: &Fx) -> MockProcessRunner {
    let agent = crate::dispatch::current_agent_name(&*fx.db, fx.db.list_all().await[0].id)
        .await
        .expect("the claim launched an agent");
    let mut responses = DispatchScript::dispatch().responses();
    responses.push((
        None,
        MockProcessRunner::ok_with_stdout(format!("{agent}\n").as_bytes()),
    ));
    responses.extend((0..8).map(|_| (None, MockProcessRunner::ok())));
    MockProcessRunner::new_with_delays(responses)
}

/// `dispatch.allium: DispatchRequestServing`, "A row that fails under this host":
/// the module's backstop fails the row while the window is being created. The
/// dispatched report is refused, and the host tears down what THIS attempt
/// made — the window — but never the reused worktree. The task is left as
/// the module's release put it: backlog, with nothing recorded.
#[tokio::test]
async fn a_row_timed_out_under_the_host_is_torn_down_not_recorded() {
    let fx = fx();
    let (task, _repo) = fx.backlog_task(None).await;
    let svc0 = fx.svc(MockProcessRunner::unused());
    let id = requested(
        svc0.request_dispatch(
            task.id,
            DispatchOrigin::User,
            Some(DispatchMode::Dispatch),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap(),
    );
    let caller = fx.caller.clone();
    let runner = Arc::new(OnCall {
        inner: script_with_spare_teardown(&fx).await,
        needle: "new-window",
        action: Mutex::new(Some(Box::new(move || {
            assert!(caller.expire_dispatch_request(id).won());
        }))),
    });
    let svc = fx.svc(runner.clone());

    let outcome = svc.serve_dispatch_request(fx.row(id).await).await;

    assert!(
        matches!(outcome, ServedDispatch::Failed(_)),
        "a row that failed under the host is a failure, got {outcome:?}"
    );
    let row = fx.row(id).await;
    assert_eq!(row.state, DispatchRequestState::Failed);
    assert_eq!(
        row.reason.as_deref(),
        Some("timed out"),
        "the module's reason stands"
    );
    let stored = svc.get_task(task.id).await.unwrap();
    assert_eq!(stored.status, TaskStatus::Backlog);
    assert!(
        stored.worktree.is_none(),
        "a refused report is never recorded"
    );

    let calls = runner.inner.flattened_calls();
    // Kills target the pane id the window's name resolves to
    // (`TmuxWindowTargetedExactly`), never the bare name.
    let window = opened_window(&calls);
    let pane = runner.inner.pane_id_of(&window);
    assert!(
        calls
            .iter()
            .any(|c| c.contains("kill-window") && c.ends_with(&format!("-t {pane}"))),
        "the window this attempt opened ({window}, {pane}) must be killed: {calls:?}"
    );
    assert!(
        !calls.iter().any(|c| c.contains("worktree remove")),
        "a REUSED worktree is never removed by a rollback: {calls:?}"
    );
    let worktree_dir = std::path::Path::new(&task.repo_path)
        .join(".worktrees")
        .join(format!(
            "{}-{}",
            task.id,
            crate::models::slugify(&task.title)
        ));
    assert!(worktree_dir.exists(), "the reused worktree is left on disk");
}

/// D8: deleting the task fails its open request and removes its rows; the host
/// sees the request go and tears down what it made, so no agent runs for a task
/// that is gone.
#[tokio::test]
async fn a_task_deleted_under_the_host_is_torn_down() {
    let fx = fx();
    let (task, _repo) = fx.backlog_task(None).await;
    let svc0 = fx.svc(MockProcessRunner::unused());
    let id = requested(
        svc0.request_dispatch(
            task.id,
            DispatchOrigin::User,
            Some(DispatchMode::Dispatch),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap(),
    );
    let caller = fx.caller.clone();
    let db = fx.db.clone();
    let task_id = task.id;
    let runner = Arc::new(OnCall {
        inner: script_with_spare_teardown(&fx).await,
        needle: "new-window",
        action: Mutex::new(Some(Box::new(move || {
            // Only a done task may be deleted (`tasks.allium: DeleteTask`):
            // the operator moves it to done, then deletes it, while its
            // request is still open.
            ready(
                db.patch_task(
                    task_id,
                    &store::TaskPatch::new()
                        .status(TaskStatus::Done)
                        .sub_status(crate::models::SubStatus::default_for(TaskStatus::Done)),
                    &crate::models::ChangeActor::Operator,
                ),
            )
            .unwrap();
            ready(caller.delete_task(task_id))
                .unwrap()
                .applied()
                .unwrap();
        }))),
    });
    let svc = fx.svc(runner.clone());

    let outcome = svc.serve_dispatch_request(fx.row(id).await).await;

    assert!(
        matches!(outcome, ServedDispatch::Failed(_)),
        "expected Failed, got {outcome:?}"
    );
    assert!(
        fx.db.dispatch_request(id).await.unwrap().is_none(),
        "the request row went with its task"
    );
    let calls = runner.inner.flattened_calls();
    assert!(
        calls.iter().any(|c| c.contains("kill-window")),
        "the deleted task's window must be killed: {calls:?}"
    );
}

/// `GivingUpTheLaunchCancelsTheDispatch`: the operator moves the task back
/// to backlog while its host provisions. The dispatched report is refused, so
/// the host tears down what it made (here the window; the fixture's worktree
/// is reused, so it stays) and reports the failure; the task is left in backlog with no window and may be
/// dispatched again.
#[tokio::test]
async fn a_task_moved_back_to_backlog_under_the_host_is_torn_down() {
    let fx = fx();
    let (task, _repo) = fx.backlog_task(None).await;
    let svc0 = fx.svc(MockProcessRunner::unused());
    let id = requested(
        svc0.request_dispatch(
            task.id,
            DispatchOrigin::User,
            Some(DispatchMode::Dispatch),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap(),
    );
    let db = fx.db.clone();
    let task_id = task.id;
    let runner = Arc::new(OnCall {
        inner: script_with_spare_teardown(&fx).await,
        needle: "new-window",
        action: Mutex::new(Some(Box::new(move || {
            ready(
                db.patch_task(
                    task_id,
                    &store::TaskPatch::new()
                        .status(TaskStatus::Backlog)
                        .sub_status(crate::models::SubStatus::default_for(TaskStatus::Backlog)),
                    &crate::models::ChangeActor::Operator,
                ),
            )
            .unwrap();
        }))),
    });
    let svc = fx.svc(runner.clone());

    let outcome = svc.serve_dispatch_request(fx.row(id).await).await;

    let ServedDispatch::Failed(reason) = outcome else {
        panic!("a dispatch given up by the operator is a failure, got {outcome:?}");
    };
    assert_eq!(reason, crate::dispatch::MOVED_BACK_TO_BACKLOG);
    assert_eq!(
        crate::dispatch::MOVED_BACK_TO_BACKLOG,
        dispatch_spacetime_module::DISPATCH_REASON_MOVED_TO_BACKLOG,
        "the host records the module's reason"
    );
    assert_eq!(
        crate::dispatch::MOVED_TO_DONE,
        dispatch_spacetime_module::DISPATCH_REASON_MOVED_TO_DONE,
        "the host records the module's reason"
    );
    let row = fx.row(id).await;
    assert_eq!(row.state, DispatchRequestState::Failed);
    assert_eq!(
        row.reason.as_deref(),
        Some(crate::dispatch::MOVED_BACK_TO_BACKLOG)
    );
    let stored = svc.get_task(task.id).await.unwrap();
    assert_eq!(stored.status, TaskStatus::Backlog);
    assert!(
        stored.worktree.is_none(),
        "a refused report is never recorded"
    );
    assert!(
        stored.tmux_window.is_none(),
        "no window is left on the task"
    );

    let calls = runner.inner.flattened_calls();
    assert!(
        calls.iter().any(|c| c.contains("kill-window")),
        "the window this attempt opened must be killed: {calls:?}"
    );

    requested(
        svc0.request_dispatch(
            task.id,
            DispatchOrigin::User,
            Some(DispatchMode::Dispatch),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap(),
    );
}

/// D4, `HostReportsDispatched`'s deadline: an attempt that finishes
/// provisioning just past the row's deadline has its dispatched report
/// refused by the module's clock. The host tears down what it made and
/// reports "deadline passed", which releases the claim.
#[tokio::test]
async fn a_dispatch_finished_past_the_deadline_is_torn_down_and_failed() {
    let fx = fx();
    let (task, _repo) = fx.backlog_task(None).await;
    let id = requested(
        fx.svc(MockProcessRunner::unused())
            .request_dispatch(
                task.id,
                DispatchOrigin::User,
                Some(DispatchMode::Dispatch),
                &crate::models::ChangeActor::Operator,
            )
            .await
            .unwrap(),
    );
    // The clock passes the deadline during the LAST provisioning call, after
    // the deadline runner let it start, so provisioning itself succeeds.
    let clock = fx.clock.clone();
    let runner = Arc::new(OnCall {
        inner: script_with_spare_teardown(&fx).await,
        needle: "@dispatch_pane_role",
        action: Mutex::new(Some(Box::new(move || {
            clock.advance(chrono::Duration::seconds(61));
        }))),
    });
    let svc = fx.svc(runner.clone());

    let outcome = svc.serve_dispatch_request(fx.row(id).await).await;

    let ServedDispatch::Failed(reason) = outcome else {
        panic!("a report past the deadline is a failure, got {outcome:?}");
    };
    assert_eq!(reason, crate::dispatch::DEADLINE_PASSED);
    let row = fx.row(id).await;
    assert_eq!(row.state, DispatchRequestState::Failed);
    assert_eq!(
        row.reason.as_deref(),
        Some(crate::dispatch::DEADLINE_PASSED)
    );
    assert!(
        killed_a_window(&runner.inner),
        "{:?}",
        runner.inner.flattened_calls()
    );
    let stored = fx.db.get_task(task.id).await.unwrap().unwrap();
    assert_eq!(stored.status, TaskStatus::Backlog);
    assert!(
        stored.worktree.is_none(),
        "a refused report is never recorded"
    );
}

/// `DispatchRequest.reused_worktree`: provisioning's own answer travels with
/// the dispatched report and is kept on the row.
#[tokio::test]
async fn the_dispatched_report_records_whether_the_worktree_was_reused() {
    let fx = fx();
    let (task, _repo) = fx.backlog_task(None).await;

    let (outcome, id, _runner) = serve_with_report_faults(&fx, &task, &[]).await;

    let ServedDispatch::Dispatched(result) = outcome else {
        panic!("expected a dispatch, got {outcome:?}");
    };
    assert!(
        result.reused_worktree,
        "the fixture's worktree already exists"
    );
    assert!(fx.row(id).await.reused_worktree);
}

// ===========================================================================
// A dispatched report that ends in a transport error
// ===========================================================================

/// The kill of the window a dispatch opened, among a runner's calls.
fn killed_a_window(runner: &MockProcessRunner) -> bool {
    runner
        .flattened_calls()
        .iter()
        .any(|c| c.contains("kill-window"))
}

/// A served request whose provisioning succeeded, with `faults` queued on
/// `report_dispatch_provisioned` first. Answers the outcome, the request and
/// the runner, which also scripts any teardown.
async fn serve_with_report_faults(
    fx: &Fx,
    task: &Task,
    faults: &[InjectedFault],
) -> (ServedDispatch, DispatchRequestId, Arc<MockProcessRunner>) {
    let id = requested(
        fx.svc(MockProcessRunner::unused())
            .request_dispatch(
                task.id,
                DispatchOrigin::User,
                Some(DispatchMode::Dispatch),
                &crate::models::ChangeActor::Operator,
            )
            .await
            .unwrap(),
    );
    for fault in faults {
        fx.caller.fail_next("report_dispatch_provisioned", *fault);
    }
    let runner = Arc::new(script_with_spare_teardown(fx).await);
    let svc = fx.svc(runner.clone());
    let outcome = svc.serve_dispatch_request(fx.row(id).await).await;
    (outcome, id, runner)
}

/// `dispatch.allium: DispatchRequestServing`, "A report that ends in a transport
/// error": the module recorded the report but the reply was lost. The host
/// sends it again, the module accepts the repeat and changes nothing
/// (`store-split.allium: HostRepeatsDispatchedReport`), and the host keeps
/// the agent — tearing it down would orphan a task the module already shows
/// as running there.
#[tokio::test]
async fn a_lost_reply_to_a_recorded_report_keeps_the_dispatch() {
    let fx = fx();
    let (task, _repo) = fx.backlog_task(None).await;

    let (outcome, id, runner) =
        serve_with_report_faults(&fx, &task, &[InjectedFault::ReplyLost]).await;

    let ServedDispatch::Dispatched(result) = outcome else {
        panic!("a recorded report is a dispatch, got {outcome:?}");
    };
    let row = fx.row(id).await;
    assert_eq!(row.state, DispatchRequestState::Dispatched);
    assert_eq!(row.worktree.as_deref(), Some(result.worktree_path.as_str()));
    assert!(
        !killed_a_window(&runner),
        "a dispatched row keeps its agent: {:?}",
        runner.flattened_calls()
    );
    let stored = fx.db.get_task(task.id).await.unwrap().unwrap();
    assert_eq!(
        stored.worktree.as_deref(),
        Some(result.worktree_path.as_str())
    );
}

/// Serve a request whose provisioning succeeds on a spawned task, with
/// `faults` queued on `report_dispatch_provisioned`. The test moves the
/// store with `during` until they are all consumed and with `after` once
/// they are: the host waits for the rows to move before it resends
/// (`dispatch.allium: AnUnansweredReportIsSentUntilTheDeadline`).
async fn serve_through_report_faults(
    fx: &Fx,
    task: &Task,
    faults: &[InjectedFault],
    during: impl Fn(&Fx),
    after: impl Fn(&Fx),
) -> (ServedDispatch, DispatchRequestId, Arc<MockProcessRunner>) {
    let id = requested(
        fx.svc(MockProcessRunner::unused())
            .request_dispatch(
                task.id,
                DispatchOrigin::User,
                Some(DispatchMode::Dispatch),
                &crate::models::ChangeActor::Operator,
            )
            .await
            .unwrap(),
    );
    let runner = Arc::new(script_with_spare_teardown(fx).await);
    let svc = fx.svc(runner.clone());
    let row = fx.row(id).await;
    for fault in faults {
        fx.caller.fail_next("report_dispatch_provisioned", *fault);
    }
    let served = tokio::spawn(async move { svc.serve_dispatch_request(row).await });
    while fx.caller.fault_pending("report_dispatch_provisioned") && !served.is_finished() {
        tokio::task::yield_now().await;
        during(fx);
    }
    after(fx);
    (served.await.unwrap(), id, runner)
}

/// A reconnect: the rows drop and are seeded again.
fn reconnect(fx: &Fx) {
    fx.rows.mark_unseeded();
    fx.rows.mark_seeded();
}

/// The report never reached the module: the row is still provisioning, so
/// the host sends it again once the store has moved, and the resend lands.
#[tokio::test]
async fn an_unsent_report_is_sent_again_after_a_reconnect() {
    let fx = fx();
    let (task, _repo) = fx.backlog_task(None).await;

    let (outcome, id, runner) =
        serve_through_report_faults(&fx, &task, &[InjectedFault::Unsent], |_| {}, reconnect).await;

    assert!(
        matches!(outcome, ServedDispatch::Dispatched(_)),
        "the resent report lands, got {outcome:?}"
    );
    assert_eq!(fx.row(id).await.state, DispatchRequestState::Dispatched);
    assert!(!killed_a_window(&runner), "{:?}", runner.flattened_calls());
}

/// The first send lands, its reply is lost, and the resend made inside the
/// same outage gets no answer either: the host keeps resending across the
/// reconnect instead of tearing down an agent the module holds as
/// dispatched.
#[tokio::test]
async fn reports_unanswered_through_an_outage_are_resent_until_one_lands() {
    let fx = fx();
    let (task, _repo) = fx.backlog_task(None).await;

    let (outcome, id, runner) = serve_through_report_faults(
        &fx,
        &task,
        &[
            InjectedFault::ReplyLost,
            InjectedFault::Unsent,
            InjectedFault::Unsent,
        ],
        reconnect,
        reconnect,
    )
    .await;

    assert!(
        matches!(outcome, ServedDispatch::Dispatched(_)),
        "the agent is kept, got {outcome:?}"
    );
    assert_eq!(fx.row(id).await.state, DispatchRequestState::Dispatched);
    assert!(!killed_a_window(&runner), "{:?}", runner.flattened_calls());
}

/// No resend is answered before the row's deadline: the host cannot learn the
/// outcome, so it tears down what it made and reports the failure, which the
/// module accepts while the row is still provisioning.
#[tokio::test]
async fn a_report_unanswered_until_the_deadline_is_torn_down_and_failed() {
    let fx = fx();
    let (task, _repo) = fx.backlog_task(None).await;

    let (outcome, id, runner) = serve_through_report_faults(
        &fx,
        &task,
        &[InjectedFault::Unsent],
        |_| {},
        |fx| {
            // Far past any row's deadline.
            fx.clock.advance(chrono::Duration::days(1));
            reconnect(fx);
        },
    )
    .await;

    assert!(
        matches!(&outcome, ServedDispatch::Failed(r) if r == crate::dispatch::DEADLINE_PASSED),
        "expected deadline passed, got {outcome:?}"
    );
    assert_eq!(fx.row(id).await.state, DispatchRequestState::Failed);
    assert!(killed_a_window(&runner), "{:?}", runner.flattened_calls());
    assert_eq!(
        fx.db.get_task(task.id).await.unwrap().unwrap().status,
        TaskStatus::Backlog
    );
}

/// Serve `id` on a spawned task with one local refusal queued on the
/// dispatched report, and come back once that refusal has been answered: the
/// host is then waiting for the rows (the in-memory caller never suspends, so
/// nothing runs between the refusal and the wait).
async fn serve_until_refused_locally(
    fx: &Fx,
    task: &Task,
) -> (
    tokio::task::JoinHandle<ServedDispatch>,
    DispatchRequestId,
    Arc<OnCall>,
) {
    let id = requested(
        fx.svc(MockProcessRunner::unused())
            .request_dispatch(
                task.id,
                DispatchOrigin::User,
                Some(DispatchMode::Dispatch),
                &crate::models::ChangeActor::Operator,
            )
            .await
            .unwrap(),
    );
    fx.caller
        .fail_next("report_dispatch_provisioned", InjectedFault::NotConnected);
    let rows = fx.rows.clone();
    let runner = Arc::new(OnCall {
        inner: script_with_spare_teardown(fx).await,
        needle: "new-window",
        action: Mutex::new(Some(Box::new(move || rows.mark_unseeded()))),
    });
    let svc = fx.svc(runner.clone());
    let row = fx.row(id).await;
    let served = tokio::spawn(async move { svc.serve_dispatch_request(row).await });
    while fx.caller.fault_pending("report_dispatch_provisioned") {
        tokio::task::yield_now().await;
    }
    (served, id, runner)
}

/// A reconnect while the agent was provisioned: the report is refused
/// locally, the host waits for the rows to be seeded, sends it again, and
/// keeps the agent.
#[tokio::test]
async fn a_report_refused_during_a_reconnect_is_sent_once_the_rows_are_seeded() {
    let fx = fx();
    let (task, _repo) = fx.backlog_task(None).await;

    let (served, id, runner) = serve_until_refused_locally(&fx, &task).await;
    assert_eq!(
        fx.row(id).await.state,
        DispatchRequestState::Provisioning,
        "nothing is sent while the rows are not seeded"
    );
    fx.rows.mark_seeded();
    let outcome = served.await.unwrap();

    assert!(
        matches!(outcome, ServedDispatch::Dispatched(_)),
        "the resent report lands, got {outcome:?}"
    );
    assert_eq!(fx.row(id).await.state, DispatchRequestState::Dispatched);
    assert!(
        !killed_a_window(&runner.inner),
        "{:?}",
        runner.inner.flattened_calls()
    );
}

/// The store does not come back before the row's deadline: the host stops
/// waiting, tears down what it made and reports "deadline passed".
#[tokio::test]
async fn a_report_refused_until_the_deadline_is_torn_down() {
    let fx = fx();
    let (task, _repo) = fx.backlog_task(None).await;

    let (served, id, runner) = serve_until_refused_locally(&fx, &task).await;
    let deadline = fx.row(id).await.deadline;
    fx.clock
        .advance(deadline - crate::clock::Clock::now(&fx.clock) + chrono::Duration::seconds(1));
    // Waking the host: it reads the clock before the rows.
    fx.rows.mark_seeded();
    let outcome = served.await.unwrap();

    assert!(
        matches!(&outcome, ServedDispatch::Failed(r) if r == crate::dispatch::DEADLINE_PASSED),
        "expected deadline passed, got {outcome:?}"
    );
    assert!(
        killed_a_window(&runner.inner),
        "{:?}",
        runner.inner.flattened_calls()
    );
}

// ===========================================================================
// The task read after the claim: AClaimedRowsTaskWaitsForTheStore
// ===========================================================================

/// Request a dispatch of `task` and drop the task's row from this board's
/// view: the row to serve and its id.
async fn requested_without_its_task(fx: &Fx, task: &Task) -> (DispatchRequest, DispatchRequestId) {
    let id = requested(
        fx.svc(MockProcessRunner::unused())
            .request_dispatch(
                task.id,
                DispatchOrigin::User,
                Some(DispatchMode::Dispatch),
                &crate::models::ChangeActor::Operator,
            )
            .await
            .unwrap(),
    );
    let row = fx.row(id).await;
    fx.rows.remove_task(task.id);
    (row, id)
}

/// Request a dispatch of `task`, drop the task's row from this board's
/// unseeded view and serve the row on a spawned task. Comes back once the
/// claim has landed: the host's read then missed on incomplete rows and it is
/// waiting (the in-memory caller never suspends, so nothing runs between the
/// claim and the wait).
async fn serve_with_the_task_undelivered(
    fx: &Fx,
    task: &Task,
    runner: Arc<dyn ProcessRunner>,
) -> (tokio::task::JoinHandle<ServedDispatch>, DispatchRequestId) {
    let (row, id) = requested_without_its_task(fx, task).await;
    fx.rows.mark_unseeded();
    let svc = fx.svc(runner);
    let served = tokio::spawn(async move { svc.serve_dispatch_request(row).await });
    while fx.row(id).await.state == DispatchRequestState::Requested {
        tokio::task::yield_now().await;
    }
    (served, id)
}

/// A reconnect right after the claim: the task read misses on incomplete
/// rows, the host waits for the rows to be seeded, reads the task again and
/// provisions.
#[tokio::test]
async fn a_task_read_on_incomplete_rows_waits_for_the_seeded_rows() {
    let fx = fx();
    let (task, _repo) = fx.backlog_task(None).await;

    let (served, id) =
        serve_with_the_task_undelivered(&fx, &task, DispatchScript::dispatch().shared_runner())
            .await;
    assert_eq!(
        fx.row(id).await.state,
        DispatchRequestState::Provisioning,
        "nothing is reported while the rows are incomplete"
    );
    redeliver(&fx.caller, &fx.rows, task.id).await;
    fx.rows.mark_seeded();
    let outcome = served.await.unwrap();

    assert!(
        matches!(outcome, ServedDispatch::Dispatched(_)),
        "the second read finds the task, got {outcome:?}"
    );
    assert_eq!(fx.row(id).await.state, DispatchRequestState::Dispatched);
}

/// The rows are not seeded before the row's deadline: the host fails the row
/// with the reason that says why no work started, and runs nothing.
#[tokio::test]
async fn a_task_read_on_incomplete_rows_until_the_deadline_fails_the_row() {
    let fx = fx();
    let (task, _repo) = fx.backlog_task(None).await;
    let runner = Arc::new(MockProcessRunner::new(vec![]));

    let (served, id) = serve_with_the_task_undelivered(&fx, &task, runner.clone()).await;
    assert_eq!(
        fx.row(id).await.state,
        DispatchRequestState::Provisioning,
        "the host waits for the rows until the deadline"
    );
    let deadline = fx.row(id).await.deadline;
    fx.clock
        .advance(deadline - crate::clock::Clock::now(&fx.clock) + chrono::Duration::seconds(1));
    // Waking the host: it reads the clock before the rows.
    fx.rows.mark_seeded();
    let outcome = served.await.unwrap();

    assert!(
        matches!(&outcome, ServedDispatch::Failed(r) if r == crate::service::ROWS_NOT_COMPLETE),
        "expected the rows-incomplete reason, got {outcome:?}"
    );
    assert!(
        runner.recorded_calls().is_empty(),
        "{:?}",
        runner.recorded_calls()
    );
}

/// A miss on complete rows is a deleted task: the host fails the row at once.
#[tokio::test]
async fn a_task_missing_from_seeded_rows_fails_the_row_at_once() {
    let fx = fx();
    fx.rows.mark_seeded();
    let (task, _repo) = fx.backlog_task(None).await;
    let (row, _) = requested_without_its_task(&fx, &task).await;

    let outcome = fx
        .svc(MockProcessRunner::unused())
        .serve_dispatch_request(row)
        .await;

    assert!(
        matches!(&outcome, ServedDispatch::Failed(r) if r == "task deleted"),
        "{outcome:?}"
    );
}

/// The name of the window an attempt opened: its `new-window -n` argument,
/// the launched agent's name (`dispatch.allium: AgentWindowIsNamedAfterItsAgent`).
fn opened_window(calls: &[String]) -> String {
    calls
        .iter()
        .find_map(|c| {
            let rest = c.strip_prefix("tmux new-window -d -n ")?;
            Some(rest.split(' ').next()?.to_string())
        })
        .expect("the attempt opened a window")
}
