//! Observers and deadlines for dispatch and session requests (`store-split.allium: DispatchRequest`).
//!
//! Spec: `docs/specs/store-split.allium` (`HostClaimsDispatch`, D4, D5) and
//! `docs/specs/dispatch.allium` (`ProvisionDispatch`,
//! `ProvisioningStopsAtTheDeadline`). Two pure pieces the service and the
//! runtime build on:
//!
//! - [`DispatchRequestObserver`] decides which delivered rows this board must
//!   serve, once each.
//! - [`DeadlineRunner`] bounds every subprocess a provisioning runs by the time
//!   left to the row's deadline, and refuses to start one past it.
//!
//! [`SessionRequestObserver`] makes the same decision for the
//! wrap_up and exit_session rows (`HostClaimsSessionRequest`,
//! `KillWindowOfFailedExitSession`); [`DeadlineRunner`] bounds their rebase and
//! teardown too.

use std::collections::HashSet;
use std::process::Output;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use chrono::{DateTime, Utc};

use crate::clock::Clock;
use crate::models::{
    DispatchRequest, DispatchRequestId, DispatchRequestState, SessionRequest, SessionRequestId,
    SessionRequestState,
};
use crate::process::{AgentBinaries, ProcessRunner};

/// `ProvisioningStopsAtTheDeadline`'s reason, as the row records it.
pub const DEADLINE_PASSED: &str = "deadline passed";

/// A provisioning failure only the operator's own task setup can clear
/// (`SetupRefusalsLogBelowWarn` in docs/specs/dispatch.allium). Its message is
/// the reason the row records.
#[derive(Debug)]
pub struct SetupRefusal(pub String);

impl std::fmt::Display for SetupRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SetupRefusal {}

/// Whether `e`, or an error it wraps, is a [`SetupRefusal`].
pub fn is_setup_refusal(e: &anyhow::Error) -> bool {
    e.chain().any(|cause| cause.is::<SetupRefusal>())
}
/// The reason a dispatch given up by a move back to backlog records, the
/// module's `DISPATCH_REASON_MOVED_TO_BACKLOG`
/// (`store-split.allium: GivingUpTheLaunchCancelsTheDispatch`).
pub const MOVED_BACK_TO_BACKLOG: &str = "task moved back to backlog";
/// The reason a dispatch given up by a move to done records, the module's
/// `DISPATCH_REASON_MOVED_TO_DONE`.
pub const MOVED_TO_DONE: &str = "task moved to done";

/// Which delivered rows this board serves (`HostClaimsDispatch`'s trigger).
///
/// The `requested` rows, whatever host they name, each handed out once however often
/// the row pump redelivers the whole set — a live insert and the initial rows
/// a starting board receives alike (D5). The module refuses a second claim
/// anyway; this keeps the board from asking twice.
///
/// Handing a row out marks it, so two wake-ups racing on the same set never
/// both serve it. A row whose claim was never answered — the claim could not
/// be sent, or the board had no settled identity to check the requester
/// against — is [`released`](Self::release), and the next reload hands it
/// out again. That retry ends when the row stops being `requested`: claimed,
/// or failed by the module's backstop at its deadline.
#[derive(Debug, Default)]
pub struct DispatchRequestObserver {
    served: HashSet<DispatchRequestId>,
}

impl DispatchRequestObserver {
    /// The rows in `rows` to serve now: requested and not handed out before.
    pub fn observe(&mut self, rows: &[DispatchRequest]) -> Vec<DispatchRequest> {
        rows.iter()
            .filter(|r| r.state == DispatchRequestState::Requested)
            .filter(|r| self.served.insert(r.id))
            .cloned()
            .collect()
    }

    /// Forget that `id` was handed out, so the next [`Self::observe`] that
    /// still sees it `requested` hands it out again.
    pub fn release(&mut self, id: DispatchRequestId) {
        self.served.remove(&id);
    }
}

/// A [`ProcessRunner`] that holds a provisioning to its row's deadline
/// (`dispatch.allium: ProvisioningStopsAtTheDeadline`).
///
/// Every call is bounded by the time left to `deadline` on `clock` — a
/// stalled subprocess is killed at the deadline rather than at its own
/// `SUBPROCESS_TIMEOUT` — and a call that would start at or past the deadline
/// is not started: it fails with [`DEADLINE_PASSED`], which stops the attempt
/// at the next step. A plain [`ProcessRunner::run`] is bounded too; nothing a
/// provisioning runs may outlive the deadline.
///
/// The provisioning-failure rollback is exempt: its caller hands it the
/// unwrapped runner (`run_agent_for_mode`'s `teardown`), because what an
/// attempt made past the deadline still has to be torn down.
pub struct DeadlineRunner {
    inner: Arc<dyn ProcessRunner>,
    clock: Arc<dyn Clock>,
    deadline: DateTime<Utc>,
}

impl DeadlineRunner {
    pub fn new(
        inner: Arc<dyn ProcessRunner>,
        clock: Arc<dyn Clock>,
        deadline: DateTime<Utc>,
    ) -> Self {
        Self {
            inner,
            clock,
            deadline,
        }
    }

    /// The time left, or the refusal once there is none.
    fn left(&self, program: &str) -> Result<Duration> {
        match (self.deadline - self.clock.now()).to_std() {
            Ok(left) if !left.is_zero() => Ok(left),
            _ => anyhow::bail!("{DEADLINE_PASSED}: {program} was not started"),
        }
    }
}

#[deny(
    clippy::missing_trait_methods,
    reason = "a trait default would hide the inner runner's answer"
)]
impl ProcessRunner for DeadlineRunner {
    fn run(&self, program: &str, args: &[&str]) -> Result<Output> {
        let left = self.left(program)?;
        self.inner.run_with_timeout(program, args, left)
    }

    fn run_with_timeout(&self, program: &str, args: &[&str], timeout: Duration) -> Result<Output> {
        let left = self.left(program)?;
        self.inner
            .run_with_timeout(program, args, timeout.min(left))
    }

    fn run_with_timeout_capped(
        &self,
        program: &str,
        args: &[&str],
        timeout: Duration,
        max_stdout: usize,
    ) -> Result<Output> {
        let left = self.left(program)?;
        self.inner
            .run_with_timeout_capped(program, args, timeout.min(left), max_stdout)
    }

    fn launch(
        &self,
        program: &str,
        _args: &[&str],
        _wait: Duration,
    ) -> Result<Option<std::process::ExitStatus>> {
        anyhow::bail!("{program} could outlive the request's deadline")
    }

    fn agent_binaries(&self) -> AgentBinaries {
        self.inner.agent_binaries()
    }

    fn claude_json_path(&self) -> Option<std::path::PathBuf> {
        self.inner.claude_json_path()
    }

    fn codex_home(&self) -> Option<std::path::PathBuf> {
        self.inner.codex_home()
    }

    fn sccache_available(&self) -> bool {
        self.inner.sccache_available()
    }

    fn board_cargo_build_jobs(&self) -> Option<String> {
        self.inner.board_cargo_build_jobs()
    }

    fn available_cores(&self) -> usize {
        self.inner.available_cores()
    }

    fn cargo_config_sets_jobs(&self, dir: &str) -> bool {
        self.inner.cargo_config_sets_jobs(dir)
    }

    fn agent_scope(&self) -> Option<crate::process::AgentScope> {
        // Past the deadline the launch goes unwrapped rather than spend the
        // probe and the cap read outside it.
        #[expect(
            clippy::disallowed_methods,
            reason = "past the deadline the launch goes unwrapped, as the comment above says"
        )]
        let left = self.left("systemd-run").ok()?;
        // A decided answer costs nothing. The first probe can run three
        // subprocesses of 10 s each; with less time than that left it is
        // skipped, so it never runs past the deadline.
        if let Some(decided) = self.inner.agent_scope_cached() {
            return decided;
        }
        if left < crate::process::PREPARE_SCOPE_WORST_CASE {
            return None;
        }
        self.inner.agent_scope()
    }

    fn start_sccache_server(&self) {
        self.start_sccache_server_within(Duration::MAX);
    }

    fn start_sccache_server_within(&self, limit: Duration) {
        if let Ok(left) = self.left("sccache") {
            self.inner.start_sccache_server_within(limit.min(left));
        }
    }

    fn agent_scope_cached(&self) -> Option<Option<crate::process::AgentScope>> {
        self.inner.agent_scope_cached()
    }
}

/// `store-split.allium: config.wrap_up_rebase_timeout`: how long a wrap_up
/// rebase request may stay open, from `requested_at`. The module stores the
/// deadline on the row and the host enforces the row's value; this copy is only
/// for what has no row to read — the `session_wrap-up` tool's wait cap is derived from
/// it.
pub const WRAP_UP_REBASE_TIMEOUT: Duration = Duration::from_secs(120);

/// `store-split.allium: config.exit_session_teardown_timeout`: how long an
/// exit_session request's teardown may stay open. As [`WRAP_UP_REBASE_TIMEOUT`],
/// the host reads the row's own deadline.
pub const EXIT_SESSION_TEARDOWN_TIMEOUT: Duration = Duration::from_secs(30);

/// What a delivery of session request rows asks of this board.
#[derive(Debug, Default)]
pub struct SessionWork {
    /// `requested` rows with host work, to claim and do
    /// (`HostClaimsSessionRequest` -> `WrapUpRebase` / `ExitSessionTeardown`).
    pub serve: Vec<SessionRequest>,
    /// exit_session rows this board SAW fail, whose window is still to be
    /// killed (`pr-workflow.allium: KillWindowOfFailedExitSession`).
    pub tear_down: Vec<SessionRequest>,
}

/// Which delivered session request rows this board must act on
/// (`HostClaimsSessionRequest`'s trigger and `KillWindowOfFailedExitSession`),
/// the session twin of [`DispatchRequestObserver`].
///
/// A row is served once however often the row pump redelivers the whole set,
/// until [`released`](Self::release) because its claim was never answered. A
/// failed exit_session row is torn down only when this board saw it OPEN first:
/// a row that arrives already failed is history, as `store-split.allium` D12
/// says, and a board that was not running when it failed does not go killing
/// windows for it.
#[derive(Debug, Default)]
pub struct SessionRequestObserver {
    served: HashSet<SessionRequestId>,
    /// exit_session rows seen requested or running, and not yet torn down.
    open_exits: HashSet<SessionRequestId>,
}

impl SessionRequestObserver {
    fn remember_open_exits(&mut self, rows: &[SessionRequest]) {
        for r in rows {
            if r.kind.is_teardown() && r.is_open() {
                self.open_exits.insert(r.id);
            }
        }
    }

    /// Record the open exit_session rows in `rows` WITHOUT handing anything
    /// out. Startup calls it before the sweep that fails the rows a previous
    /// board left running, so that failure is then seen as one, and their
    /// windows are killed.
    pub fn note_open(&mut self, rows: &[SessionRequest]) {
        self.remember_open_exits(rows);
    }

    /// What to do about `rows` now.
    pub fn observe(&mut self, rows: &[SessionRequest]) -> SessionWork {
        let tear_down = rows
            .iter()
            .filter(|r| {
                r.kind.is_teardown()
                    && r.state == SessionRequestState::Failed
                    && r.tmux_window.is_some()
                    && self.open_exits.remove(&r.id)
            })
            .cloned()
            .collect();
        let serve = rows
            .iter()
            .filter(|r| r.state == SessionRequestState::Requested && r.has_host_work())
            .filter(|r| self.served.insert(r.id))
            .cloned()
            .collect();
        self.remember_open_exits(rows);
        SessionWork { serve, tear_down }
    }

    /// Forget that `id` was handed out, so the next [`Self::observe`] that
    /// still sees it `requested` hands it out again.
    pub fn release(&mut self, id: SessionRequestId) {
        self.served.remove(&id);
    }

    /// Forget that the tear-down of `id` was handed out, so the next
    /// [`Self::observe`] that still sees it failed hands it out again. For a
    /// tear-down that was not attempted.
    pub fn reopen(&mut self, id: SessionRequestId) {
        self.open_exits.insert(id);
    }
}
