//! The dispatch seam: request rows (`store-split.allium: DispatchRequest`).
//!
//! Two halves of one flow, and the only two ways the board takes part in a
//! dispatch:
//!
//! - **Asking** — [`TaskService::request_dispatch`], the one call every launch
//!   path makes (`store-split.allium: RequestDispatch`, D6): the TUI keys and
//!   retry-fresh, quick dispatch and MCP `task_dispatch`. The
//!   module claims the task and writes a `requested` row naming this host in
//!   one transaction. Nothing is provisioned here, so `DispatchClaimExclusive`
//!   (`docs/specs/dispatch.allium`) is the module's: a second request for a
//!   claimed task is refused, whichever entry point sends it.
//! - **Provisioning** — [`TaskService::serve_dispatch_request`], this host's
//!   reaction to a `requested` row naming it (`store-split.allium:
//!   HostClaimsDispatch`, `dispatch.allium: ProvisionDispatch`): claim the row,
//!   provision with the row's mode under the row's deadline, and report
//!   dispatched or failed. The module writes the task's worktree, window and
//!   host, and releases the claim on any failure; the host releases nothing.

use std::sync::Arc;

use crate::dispatch::{
    self, DeadlineRunner, DEADLINE_PASSED, MOVED_BACK_TO_BACKLOG, MOVED_TO_DONE,
};
use crate::models::{
    DispatchMode, DispatchOrigin, DispatchRequest, DispatchRequestId, DispatchResult, TaskId,
    TaskStatus,
};
use crate::service::ServiceError;
use crate::store::RequestDispatchAnswer;
use crate::sync::NotConnected;

use super::crud::TaskService;

/// What [`TaskService::serve_dispatch_request`] made of a row.
#[derive(Debug)]
pub enum ServedDispatch {
    /// The module refused the claim — another board or an earlier delivery
    /// took the row, or it already finished. Nothing was provisioned and
    /// nothing is owed (`OnlyTheClaimedRequestProvisions`).
    ClaimRefused(String),
    /// The claim got no answer (a transport error): the row may still be
    /// `requested`, and is this board's to claim again on the next reload.
    /// Nothing was provisioned.
    ClaimNotSent(String),
    /// The agent is running and the module recorded the worktree and window.
    Dispatched(DispatchResult),
    /// The row ended failed: this host's provisioning failed or stopped at the
    /// deadline (rolled back and reported), or the row failed under it (torn
    /// down). The string is the reason the row records.
    Failed(String),
}

impl TaskService {
    /// `RequestDispatch`: claim `task_id` and write a `requested` row naming
    /// THIS host. `mode` `None` lets the module derive it (D3). Provisions
    /// nothing.
    ///
    /// A refusal is an ordinary [`RequestDispatchAnswer::Refused`], not an
    /// error: it is how a caller learns another entry point got there first.
    pub async fn request_dispatch(
        &self,
        task_id: TaskId,
        origin: DispatchOrigin,
        mode: Option<DispatchMode>,
        actor: &crate::models::ChangeActor,
    ) -> Result<RequestDispatchAnswer, ServiceError> {
        // The module rolls up the claimed task's epic chain in the same
        // transaction (`RequestDispatch`), so nothing is recalculated here.
        Ok(self
            .db
            .request_dispatch(task_id, origin, mode, actor)
            .await?)
    }

    /// `orchestrators.allium: OrchestratorStartsATask`: [`Self::request_dispatch`]
    /// for orchestrator `orchestrator`, whose `reason` the store writes as
    /// the epic's log entry in the same transaction.
    pub async fn request_orchestrated_dispatch(
        &self,
        task_id: TaskId,
        orchestrator: String,
        reason: String,
    ) -> Result<RequestDispatchAnswer, ServiceError> {
        Ok(self
            .db
            .request_orchestrated_dispatch(task_id, &orchestrator, &reason)
            .await?)
    }

    /// `HostRestartFailsInterrupted`: fail the rows this host left
    /// `provisioning` when its previous board stopped, releasing their claims.
    /// Run once, on the first connection, before any `requested` row is served
    /// (D5).
    ///
    /// The module rolls up each released task's epic chain itself
    /// (`ReleaseClaimOfFailedRequest`), so nothing is recalculated here.
    pub async fn fail_interrupted_dispatch_requests(&self) -> Result<(), ServiceError> {
        self.db.fail_interrupted_dispatch_requests().await?;
        Ok(())
    }

    /// `HostClaimsDispatch` then `ProvisionDispatch` for one delivered row.
    ///
    /// Claims the row (exactly one board's claim is accepted), provisions with
    /// the ROW's mode — never re-derived — under the ROW's deadline
    /// ([`DeadlineRunner`]), and reports. Every failure is rolled back by the
    /// provisioning itself and reported; the module releases the claim. A row
    /// that failed under this host — the backstop, or the task's deletion — or
    /// whose deadline passed before the dispatched report landed is learnt
    /// from the refused report, torn down here and reported failed, so no
    /// agent keeps running for a task that is back in backlog or gone.
    ///
    /// Never `Err`: every outcome is a [`ServedDispatch`]. Only this host's
    /// rows reach here: [`dispatch::DispatchRequestObserver`] hands out no
    /// other (`HostClaimsDispatch`'s `requires: request.host = local_host()`),
    /// and the module refuses a claim from any other host.
    pub async fn serve_dispatch_request(&self, request: DispatchRequest) -> ServedDispatch {
        let id = request.id;
        match self.db.claim_dispatch_request(id).await {
            Ok(true) => {}
            Ok(false) => {
                return ServedDispatch::ClaimRefused(format!(
                    "dispatch request {} is no longer requested",
                    id.0
                ))
            }
            Err(e) => return ServedDispatch::ClaimNotSent(format!("{e:#}")),
        }

        if self.deadline_passed(&request) {
            return self.report_failure(&request, DEADLINE_PASSED, false).await;
        }
        let task = match self
            .read_claimed_task(
                request.task_id,
                request.deadline,
                self.db.dispatch_request_changes(),
            )
            .await
        {
            Ok(task) => task,
            Err(e) => {
                return self
                    .report_failure(&request, &crate::service::unreadable_task_reason(e), false)
                    .await
            }
        };

        // The prologue reads the store, so it happens before the task is
        // handed to the blocking pool.
        let mut changes = self.db.dispatch_request_changes();
        let inputs = loop {
            match dispatch::prepare_inputs(&*self.db, &task, self.bots_conf.as_deref()).await {
                Ok(inputs) => break inputs,
                Err(e) if crate::store::is_rows_incomplete(&e) => {
                    tracing::info!(
                        task_id = task.id.0,
                        "the launch's inputs missed on incomplete rows; waiting for the store"
                    );
                    if !self
                        .wait_for_seeded_rows(request.deadline, &mut changes)
                        .await
                    {
                        return self
                            .report_failure(&request, crate::service::ROWS_NOT_COMPLETE, false)
                            .await;
                    }
                }
                Err(e) => {
                    return self
                        .report_failure(&request, &format!("{e:#}"), dispatch::is_setup_refusal(&e))
                        .await
                }
            }
        };
        let runner = DeadlineRunner::new(
            Arc::clone(&self.runner),
            Arc::clone(&self.clock),
            request.deadline,
        );
        // The rollback of a failed attempt runs unbounded: what it made
        // before the deadline still goes after it.
        let teardown = Arc::clone(&self.runner);
        let mode = request.mode;
        tracing::info!(
            task_id = task.id.0,
            request = id.0,
            label = mode.label(),
            "provisioning dispatch request"
        );
        let repo_path = task.repo_path.clone();
        let outcome = tokio::task::spawn_blocking(move || {
            dispatch::run_agent_for_mode(&task, mode, &runner, &*teardown, inputs)
        })
        .await;

        let provisioned = match outcome {
            Ok(Ok(dr)) => dr,
            Ok(Err(e)) => {
                // The provisioning rolled back what it made before returning.
                let (reason, setup_refusal) = if self.deadline_passed(&request) {
                    (DEADLINE_PASSED.to_string(), false)
                } else {
                    (format!("{e:#}"), dispatch::is_setup_refusal(&e))
                };
                return self.report_failure(&request, &reason, setup_refusal).await;
            }
            Err(e) => {
                return self
                    .report_failure(&request, &format!("dispatch worker died: {e}"), false)
                    .await
            }
        };

        // The module accepts a repeat of a report that already landed and
        // changes nothing (`store-split.allium: HostRepeatsDispatchedReport`),
        // so whichever send landed, an accepted resend means the agent is kept.
        let report = self
            .send_report(
                "dispatched report",
                id.0,
                request.deadline,
                self.db.dispatch_request_changes(),
                || self.report_provisioned(id, &provisioned),
            )
            .await;
        let reason = match report {
            Ok(true) => return ServedDispatch::Dispatched(provisioned),
            // Refused: the row failed under this host, or its deadline passed
            // before the report landed — the module's clock decides
            // (`HostReportsDispatched`). Nothing was recorded on the task.
            Ok(false) | Err(_) if self.deadline_passed(&request) => DEADLINE_PASSED.to_string(),
            // The operator gave up the launch (`HostReportsDispatched`'s
            // status check, `GivingUpTheLaunchCancelsTheDispatch`).
            Ok(false) => self
                .launch_given_up(&request)
                .await
                .unwrap_or("the dispatched report was refused")
                .to_string(),
            // Unknown, and the host can wait no longer. The failure report below lands
            // while the row is still provisioning and releases the claim now,
            // rather than when the backstop fires.
            Err(e) => format!("could not report the dispatch: {e:#}"),
        };
        // Either way what this attempt made must go, so no agent keeps running
        // against a task that is back in backlog or gone. On a row that
        // already failed the failure report is refused in turn, and the row
        // keeps the module's reason.
        self.tear_down(&repo_path, &provisioned).await;
        self.report_failure(&request, &reason, false).await
    }

    /// `dispatch.allium: AnUnansweredReportIsSentUntilTheDeadline` and
    /// `ALocallyRefusedReportWaitsForTheStore`: send a host report until the
    /// module answers it or `deadline` passes. `changes` wakes the waits;
    /// take it before the first send.
    pub(super) async fn send_report<F, Fut>(
        &self,
        what: &str,
        request: i64,
        deadline: chrono::DateTime<chrono::Utc>,
        mut changes: tokio::sync::watch::Receiver<u64>,
        send: F,
    ) -> anyhow::Result<bool>
    where
        F: Fn() -> Fut,
        Fut: std::future::Future<Output = anyhow::Result<bool>>,
    {
        loop {
            let error = match send().await {
                Err(error) => error,
                answered => return answered,
            };
            let waited = if NotConnected::is(&error) {
                tracing::info!(
                    request,
                    "the {what} was not sent; waiting for the store: {error:#}"
                );
                self.wait_for_seeded_rows(deadline, &mut changes).await
            } else {
                tracing::warn!(
                    request,
                    "a host report got no answer; sending it again once the store moves: {what}: {error:#}"
                );
                self.wait_for_rows_to_move(deadline, &mut changes).await
            };
            if !waited {
                return Err(error);
            }
        }
    }

    /// Wait until the rows change at least once and are then seeded: `true`,
    /// or `false` once `deadline` has passed first.
    async fn wait_for_rows_to_move(
        &self,
        deadline: chrono::DateTime<chrono::Utc>,
        changes: &mut tokio::sync::watch::Receiver<u64>,
    ) -> bool {
        self.wait_for_change(deadline, changes).await
            && self.wait_for_seeded_rows(deadline, changes).await
    }

    /// `dispatch.allium: AClaimedRowsTaskWaitsForTheStore`: read the task a
    /// claimed row names. A miss on incomplete rows waits for the rows to be
    /// seeded and reads again, until `deadline`. `changes` wakes the wait;
    /// take it before calling.
    pub(super) async fn read_claimed_task(
        &self,
        id: crate::models::TaskId,
        deadline: chrono::DateTime<chrono::Utc>,
        mut changes: tokio::sync::watch::Receiver<u64>,
    ) -> Result<crate::models::Task, crate::service::ServiceError> {
        loop {
            match crate::service::read_task(&*self.db, id).await {
                Err(crate::service::ServiceError::RowsIncomplete) => {
                    tracing::info!(
                        task_id = id.0,
                        "the claimed row's task read missed on incomplete rows; waiting for the store"
                    );
                    if !self.wait_for_seeded_rows(deadline, &mut changes).await {
                        return Err(crate::service::ServiceError::RowsIncomplete);
                    }
                }
                read => return read,
            }
        }
    }

    /// Wait until the rows are seeded: `true`, or `false` once `deadline`
    /// has passed first.
    async fn wait_for_seeded_rows(
        &self,
        deadline: chrono::DateTime<chrono::Utc>,
        changes: &mut tokio::sync::watch::Receiver<u64>,
    ) -> bool {
        loop {
            let now = self.clock.now();
            if now >= deadline {
                return false;
            }
            if self.db.rows_complete().await {
                return true;
            }
            if !self.wait_for_change(deadline, changes).await {
                return false;
            }
        }
    }

    /// Wait for the next change of the rows: `true`, or `false` once
    /// `deadline` has passed first.
    async fn wait_for_change(
        &self,
        deadline: chrono::DateTime<chrono::Utc>,
        changes: &mut tokio::sync::watch::Receiver<u64>,
    ) -> bool {
        let Ok(left) = (deadline - self.clock.now()).to_std() else {
            return false;
        };
        matches!(
            tokio::time::timeout(left, changes.changed()).await,
            Ok(Ok(()))
        )
    }

    async fn report_provisioned(
        &self,
        id: DispatchRequestId,
        provisioned: &DispatchResult,
    ) -> anyhow::Result<bool> {
        self.db
            .report_dispatch_provisioned(
                id,
                &provisioned.worktree_path,
                &provisioned.tmux_window,
                provisioned.reused_worktree,
            )
            .await
    }

    /// The reason to record when the operator moved the request's task to
    /// backlog or done meanwhile, as this host's view reads it now.
    async fn launch_given_up(&self, request: &DispatchRequest) -> Option<&'static str> {
        #[expect(
            clippy::disallowed_methods,
            reason = "a task the rows never showed keeps the report's own refusal as the reason"
        )]
        let task = self
            .read_claimed_task(
                request.task_id,
                request.deadline,
                self.db.dispatch_request_changes(),
            )
            .await
            .ok()?;
        match task.status {
            TaskStatus::Backlog => Some(MOVED_BACK_TO_BACKLOG),
            TaskStatus::Done => Some(MOVED_TO_DONE),
            _ => None,
        }
    }

    fn deadline_passed(&self, request: &DispatchRequest) -> bool {
        self.clock.now() >= request.deadline
    }

    /// Report `reason` and answer with the reason the row ends up recording —
    /// the module's own when the row had already failed under this host.
    /// `setup_refusal` logs it at info instead of warn
    /// (`SetupRefusalsLogBelowWarn`).
    async fn report_failure(
        &self,
        request: &DispatchRequest,
        reason: &str,
        setup_refusal: bool,
    ) -> ServedDispatch {
        if setup_refusal {
            tracing::info!(
                request = request.id.0,
                task_id = request.task_id.0,
                "dispatch refused by the task's setup: {reason}"
            );
        } else {
            tracing::warn!(
                request = request.id.0,
                task_id = request.task_id.0,
                "dispatch failed: {reason}"
            );
        }
        let id = request.id;
        let report = self
            .send_report(
                "failure report",
                id.0,
                request.deadline,
                self.db.dispatch_request_changes(),
                || self.db.report_dispatch_failed(id, reason),
            )
            .await;
        let recorded = match report {
            Ok(true) => reason.to_string(),
            Ok(false) => self
                .row_reason(id)
                .await
                .unwrap_or_else(|| reason.to_string()),
            Err(e) => {
                tracing::warn!(request = id.0, "could not report the failure: {e:#}");
                reason.to_string()
            }
        };
        // The module rolled up the task's epic chain with the release
        // (`ReleaseClaimOfFailedRequest`); nothing to recalculate here.
        ServedDispatch::Failed(recorded)
    }

    async fn row_reason(&self, id: DispatchRequestId) -> Option<String> {
        match self.db.dispatch_request(id).await {
            Ok(row) => row.and_then(|r| r.reason),
            Err(e) => {
                tracing::warn!(request = id.0, "could not read the recorded failure: {e:#}");
                None
            }
        }
    }

    /// The provisioning-failure rollback, after the fact: the window this
    /// attempt opened and, only if this attempt created it, the worktree and
    /// its branch ([`dispatch::rollback_failed_provisioning`], which logs its
    /// own failure). A reused worktree predates the attempt and is left alone.
    async fn tear_down(&self, repo_path: &str, provisioned: &DispatchResult) {
        let runner = Arc::clone(&self.runner);
        let repo_path = repo_path.to_string();
        let provisioned = provisioned.clone();
        let torn = tokio::task::spawn_blocking(move || {
            dispatch::rollback_failed_provisioning(
                &repo_path,
                &provisioned.worktree_path,
                Some(&provisioned.tmux_window),
                provisioned.reused_worktree,
                &*runner,
            );
        })
        .await;
        if let Err(e) = torn {
            tracing::warn!("the teardown of a failed dispatch died: {e}");
        }
    }
}
