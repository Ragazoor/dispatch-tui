//! `TaskService` — CRUD and lifecycle operations for tasks.
//!
//! Pure parameter shapes live in `params.rs`; the patch builder lives in
//! `validators.rs`. Methods that read or mutate DB state are kept here
//! because they need `&self`.

use std::sync::Arc;

use crate::models::{
    classify_agent_activity, BackgroundWork, ChangeActor, EpicId, HookEventKind, NotificationWrite,
    SubagentEvent, SystemComponent, Task, TaskId, TaskStatus, WrapUpBlock, DEFAULT_BASE_BRANCH,
};
use crate::service::ServiceError;
use crate::store::{self, CreateTaskRequest, TaskPatch};

use super::params::{CreateTaskParams, ListTasksFilter, UpdateTaskParams};
use super::validators::build_task_patch;
use crate::service::UrlUpdate;

/// Substrings of `gh pr close`'s stderr meaning the PR was already in a state
/// `gh` refuses to change — expected, not a fault, so
/// `TaskService::spawn_close_attached_pr` logs these at debug rather than
/// warn. The list is its own (deliberately not `dispatch::PERMANENT_GH_FAILURE_MARKERS`
/// — "expected" means something different for a close than for a view), but
/// the matching itself reuses `dispatch::matches_any_marker`, the same
/// primitive `classify_gh_failure` uses.
const EXPECTED_GH_CLOSE_FAILURE_MARKERS: &[&str] = &[
    "already merged",
    "already closed",
    "Pull request is not open",
];

/// The name part of a native `SendMessage` `to` value. Strips a
/// disambiguating `" [ref]"` suffix — `ListAgents`/`SendMessage` append one
/// when more than one live agent answers to a name.
pub(crate) fn peer_message_target_name(to: &str) -> &str {
    to.split(' ').next().unwrap_or(to)
}

/// Parse a native `SendMessage` `to` value as the `task-<id>` name dispatch
/// gave every session before it named them after their agents
/// (`session_name_flag` in `src/dispatch/agents.rs`), delegating to
/// [`TmuxWindow::legacy_task_id`](crate::models::TmuxWindow::legacy_task_id), the same parser
/// tmux window names go through. Still read for a session started before
/// agents and not resumed since, which keeps the name it began with. `None`
/// for any value that doesn't match this shape.
pub(crate) fn parse_peer_message_target_name(to: &str) -> Option<TaskId> {
    crate::models::TmuxWindow::parse(peer_message_target_name(to))?.legacy_task_id()
}

/// Result of [`TaskService::update_task`]. Carries the updated task id plus
/// presentation-relevant transition flags so MCP handlers can format their
/// response without re-reading the DB.
#[derive(Debug, Clone)]
pub struct UpdateTaskResult {
    pub task_id: TaskId,
    /// `true` when the same call set a PR-typed `url` on a task that
    /// previously had no url AND moved its status to Review.
    pub was_pr_finalisation: bool,
    /// Whether this call wrote `completed_at`, and to what.
    ///
    /// `None` means this call's patch didn't touch `completed_at` at all (the
    /// in-memory value the caller already holds is still current). `Some(v)`
    /// means the patch wrote `completed_at`, where `v` is exactly what was
    /// written — `Some(None)` for a clear, `Some(Some(t))` for a set to `t`.
    /// Callers that hold their own in-memory copy of the task (the TUI's
    /// `App.board.tasks`) use this to learn a value they could not have
    /// computed themselves: `completed_at_for_status_transition` runs inside
    /// this method, not at the call site.
    pub completed_at_after_write: Option<Option<chrono::DateTime<chrono::Utc>>>,
}

pub struct TaskService {
    /// The wide bundle, not the `TaskAndEpicStore` the CRUD methods alone would
    /// need: [`serve_dispatch_request`](Self::serve_dispatch_request) runs the
    /// dispatch prologue, which
    /// reads the whole [`TaskReadStore`](store::TaskReadStore) surface (agent
    /// name, epic banner and settings). `TaskStore` is
    /// the whole store plus that read bundle, so it is still the narrowest
    /// handle covering what this service actually calls — and one
    /// handle is what keeps the prologue's reads and the service's writes on
    /// the same database by construction.
    pub db: Arc<dyn store::TaskStore>,
    pub(super) clock: Arc<dyn crate::clock::Clock>,
    pub(super) runner: Arc<dyn crate::process::ProcessRunner>,
    /// The operator's home directory, which `~` in a repo path expands against.
    pub(super) home: Option<String>,
    /// This host's `<data_dir>/scripts/bots.conf`, which the dispatch prologue
    /// reads for a merge runbook. `None` on a service that never dispatches:
    /// a merge runbook launched through it is refused.
    pub(super) bots_conf: Option<std::path::PathBuf>,
    /// Handles for in-flight `ClosePrOnDone` closes (`spawn_close_attached_pr`),
    /// so a test can wait for a fire-and-forget close to actually finish —
    /// deterministically, rather than sleeping — before asserting on
    /// `MockProcessRunner::recorded_calls()`. See `wait_for_background_pr_closes`.
    /// Unused outside `cfg(test)`: production never reads this back, since the
    /// whole point of spawning is that nothing waits on it.
    #[cfg(test)]
    background_pr_closes: std::sync::Mutex<Vec<tokio::task::JoinHandle<()>>>,
}

impl TaskService {
    /// Construct a `TaskService` with an explicitly chosen process runner.
    ///
    /// Required, not defaulted: `TaskService` really does shell out (see
    /// `wrap_up.rs`), so a default would let a test silently touch the host.
    /// Tests pass `MockProcessRunner::unused`;
    /// production says so by name via
    /// [`new_with_real_runner`](Self::new_with_real_runner).
    pub fn new(
        db: Arc<dyn store::TaskStore>,
        runner: Arc<dyn crate::process::ProcessRunner>,
        home: Option<String>,
    ) -> Self {
        Self {
            db,
            clock: Arc::new(crate::clock::SystemClock),
            runner,
            home,
            bots_conf: None,
            #[cfg(test)]
            background_pr_closes: std::sync::Mutex::new(Vec::new()),
        }
    }

    /// Construct a `TaskService` that shells out for real. Named so that the
    /// non-hermetic choice is visible at the call site; see [`new`](Self::new).
    pub fn new_with_real_runner(db: Arc<dyn store::TaskStore>, home: Option<String>) -> Self {
        // `RealProcessRunner::default()` names no `~/.claude.json`, so an agent
        // dispatched through a service built here would carry no caller
        // identity. No caller does that today (pr-gate, hooks, plan attach);
        // one that needs to must hand the runner the path, as TUI startup does.
        Self::new(
            db,
            Arc::new(crate::process::RealProcessRunner::default()),
            home,
        )
    }

    /// Override the clock used for timestamping. Tests inject a
    /// [`FixedClock`](crate::clock::FixedClock) so timestamp-dependent flows
    /// (hook-event ordering) are deterministic without sleeping.
    ///
    /// Unlike the runner, this stays an optional builder on purpose:
    /// `SystemClock` only reads the wall clock, so an un-injected default
    /// costs determinism, never a real side effect.
    pub fn with_clock(mut self, clock: Arc<dyn crate::clock::Clock>) -> Self {
        self.clock = clock;
        self
    }

    /// Names the bots.conf a dispatch from this service reads.
    pub fn with_bots_conf(mut self, path: std::path::PathBuf) -> Self {
        self.bots_conf = Some(path);
        self
    }

    /// Updates a task. Used by MCP handlers and internal dispatch flows.
    ///
    /// Supports the full `UpdateTaskParams` builder (title, description,
    /// repo_path, pr_url, worktree, tmux_window, base_branch, sub_status,
    /// epic_id, sort_order, tag, status). Epic recalculation is the store's:
    /// the `update_task` reducer recalculates the epics it touches.
    ///
    /// This is the only status-writing path on the service: it can transition
    /// to any status including `Done`. The restriction against agents
    /// completing their own tasks lives at the MCP handler layer, not here —
    /// the TUI needs the unrestricted surface.
    pub async fn update_task(
        &self,
        params: UpdateTaskParams,
        actor: &ChangeActor,
    ) -> Result<UpdateTaskResult, ServiceError> {
        if !params.has_any_field() {
            return Err(ServiceError::Validation(
                "At least one field must be provided".into(),
            ));
        }

        let task_id = params.task_id;
        let expanded_repo_path = params
            .repo_path
            .as_deref()
            .map(|p| crate::models::expand_tilde(p, self.home.as_deref()))
            .transpose()
            .map_err(ServiceError::Validation)?;

        // The sub-status goes through as given: the store refuses one that is
        // illegal for the status the row will hold (`UpdateTaskViaMcp`,
        // `tasks.allium: SubStatusMovesMustBeLegal`).
        let patch = build_task_patch(&params, expanded_repo_path.as_deref(), params.sub_status);

        // Snapshot the task before the write, whenever `status` changes: the
        // PR-finalisation check reads the prior row. It only words a nudge, so
        // a stale cache costs a missing or extra reminder, not a data decision.
        let is_pr_url_set = matches!(
            params.url.as_ref(),
            Some(UrlUpdate::Set(u)) if u.is_pr()
        );
        #[expect(
            clippy::disallowed_methods,
            reason = "the prior row only words a nudge"
        )]
        let prior = if params.status.is_some() {
            self.db.get_task(task_id).await.ok().flatten()
        } else {
            None
        };
        let was_pr_finalisation = params.status == Some(TaskStatus::Review)
            && is_pr_url_set
            && prior.as_ref().is_some_and(|t| t.url.is_none());

        // ONE STORE CALL (tasks.allium: UpdateTaskIsOneTransaction). The
        // relink and the patch go to the module's `update_task` together, so a
        // refusal of either leaves the task as it was, and the order between
        // them is the module's. The completion stamp on entering Done is the
        // module's too, whatever completed_at the patch names, so nothing here
        // reads the board's cache to decide it. A task or epic deleted since
        // the caller looked is answered by the module, and mapped to the
        // `NotFound` the pre-checks used to give.
        self.db
            .update_task(
                task_id,
                params.epic_id.map(Some),
                &patch,
                params.bookmarked,
                actor,
            )
            .await
            .map_err(|e| Self::refusal_as_not_found(e, task_id, params.epic_id))?;

        // ClosePrOnDone (docs/specs/pr-workflow.allium) is not decided here: the
        // module's `update_task` sees the real prior row and the final url, and
        // writes a windowless close row when this call moves the task into Done
        // with a pr-typed url. The host serving that row runs `gh pr close`
        // (`TaskService::serve_session_request`), so a stale board cache can
        // neither skip the close nor repeat it.

        // No epic recalculation, no stop_pending clear and no phoenix respawn
        // here: `update_task` does all three in its transaction
        // (store-split.allium X2, X3).

        // What this call wrote to completed_at. A call that sets Done may have
        // been stamped by the module, so the stamp is read back rather than
        // computed, and the TUI's in-memory copy agrees with the store. See
        // `UpdateTaskResult`.
        #[expect(
            clippy::disallowed_methods,
            reason = "the write landed; a stamp the rows cannot show yet is reported as not written"
        )]
        let completed_at_after_write = if params.status == Some(TaskStatus::Done) {
            self.db
                .get_task(task_id)
                .await
                .ok()
                .flatten()
                .map(|t| t.completed_at)
        } else {
            patch.completed_at
        };

        Ok(UpdateTaskResult {
            task_id,
            was_pr_finalisation,
            completed_at_after_write,
        })
    }

    /// Spawn `gh pr close <url>` for a task that just entered Done carrying a
    /// pr-typed url, detached from the caller.
    ///
    /// Called only after the Done write has already persisted, and never
    /// awaited by the caller — deliberately: `update_task` and a served close run
    /// on the TUI's synchronous command-drain loop
    /// (`src/runtime/event_loop.rs::run_loop`), which does not redraw or read input
    /// again until every queued command's future resolves. Awaiting an actual
    /// `gh` network round trip inline there — bounded by
    /// `SUBPROCESS_TIMEOUT` (120s) — would freeze the whole TUI on the
    /// ordinary case of finishing a PR-backed task, not just an edge case.
    /// Detaching keeps the Done write's own latency exactly what it was
    /// before this feature existed.
    ///
    /// Never surfaces an error to anything: there is nothing to retry and no
    /// give-up state, unlike `PollPrStatus` — either the close took or it
    /// didn't, and the task is already Done either way. An expected failure
    /// (the PR was already merged or already closed — the outcome for a task
    /// entering Done via `PrMerged` itself, which this rule does not
    /// distinguish from any other route in) logs at debug; anything else
    /// warns.
    pub(super) fn spawn_close_attached_pr(&self, task_id: TaskId, url: String) {
        let runner = self.runner.clone();
        let close = async move {
            let joined =
                tokio::task::spawn_blocking(move || crate::dispatch::close_pr(&url, &*runner))
                    .await;
            match joined {
                Ok(Ok(())) => {}
                Ok(Err(e)) => {
                    let message = format!("{e:#}");
                    if crate::dispatch::matches_any_marker(
                        &message,
                        EXPECTED_GH_CLOSE_FAILURE_MARKERS,
                    ) {
                        tracing::debug!(
                            task_id = task_id.0,
                            "gh pr close: PR was already merged or closed: {message}"
                        );
                    } else {
                        tracing::warn!(task_id = task_id.0, "gh pr close failed: {message}");
                    }
                }
                Err(e) => tracing::warn!(task_id = task_id.0, "gh pr close: worker died: {e}"),
            }
        };
        #[cfg(test)]
        {
            let handle = tokio::spawn(close);
            // test-only bookkeeping — panics on poisoned mutex (programming error)
            self.background_pr_closes.lock().unwrap().push(handle);
        }
        #[cfg(not(test))]
        {
            tokio::spawn(close);
        }
    }

    /// Wait for every `ClosePrOnDone` close spawned so far
    /// (`spawn_close_attached_pr`) to actually finish, so a test can assert on
    /// `MockProcessRunner::recorded_calls()` deterministically instead of
    /// sleeping. Test-only: production never calls this, since the whole
    /// point of `spawn_close_attached_pr` is that nothing waits on it.
    #[cfg(test)]
    pub(crate) async fn wait_for_background_pr_closes(&self) {
        let handles: Vec<_> = self
            .background_pr_closes
            .lock()
            .unwrap()
            .drain(..)
            .collect();
        for handle in handles {
            let _ = handle.await;
        }
    }

    /// Move a task to a different epic, or detach it to standalone when
    /// `new_epic` is `None`. Validates that a chosen target epic exists, then
    /// hands the move to the store's `set_task_epic`, which routes a task moved
    /// onto a `group_by_repo` non-feed root into its per-repo sub-epic and
    /// recalculates both the previous epic and the new one.
    pub async fn move_task_to_epic(
        &self,
        task_id: TaskId,
        new_epic: Option<EpicId>,
        actor: &ChangeActor,
    ) -> Result<(), ServiceError> {
        // No pre-check against the board's cache: the module refuses a missing
        // task ("task N not found") or target epic ("epic M does not exist"),
        // against the true rows, and a delete that lands between the caller's
        // look and the write reads the same as one that landed before it.
        // The target is the ORIGINAL requested epic (the store may route into
        // a sub-epic, but the caller's intent is this epic); a detach (`None`)
        // has no target to exist.
        //
        // The store routes a task dropped onto a group_by_repo (non-feed) root
        // into its per-repo sub-epic, and recalculates both epics it touched.
        self.db
            .set_task_epic_id(task_id, new_epic, actor)
            .await
            .map_err(|e| Self::refusal_as_not_found(e, task_id, new_epic))?;
        Ok(())
    }

    /// Expand `~` in a repo path and canonicalise a plan path this host can
    /// see (`tasks.allium`: `APlanPathFromAnotherHostIsKeptAsGiven`), the
    /// operator-supplied-path pre-processing every task creation does.
    fn normalize_repo_and_plan(
        repo_path: &str,
        plan_path: Option<&str>,
        home: Option<&str>,
    ) -> Result<(String, Option<String>), ServiceError> {
        let repo_path =
            crate::models::expand_tilde(repo_path, home).map_err(ServiceError::Validation)?;
        #[expect(
            clippy::disallowed_methods,
            reason = "a path that cannot be resolved is stored as typed"
        )]
        let plan = plan_path.map(|p| {
            std::fs::canonicalize(p)
                .map(|abs| abs.to_string_lossy().into_owned())
                .unwrap_or_else(|_| p.to_string())
        });
        Ok((repo_path, plan))
    }

    /// Attach a plan file (by absolute path) to a task. Used by the `plan`
    /// CLI subcommand so plan attachment routes through the service like its
    /// siblings, rather than writing to the DB directly. Plan attachment
    /// carries no epic-status invariant, so no recalculation is needed.
    pub async fn attach_plan(&self, task_id: TaskId, plan_path: &str) -> Result<(), ServiceError> {
        // Verify the task exists so a bad id surfaces as NotFound rather than
        // a silent no-op.
        self.get_task(task_id).await?;
        self.db
            .patch_task(
                task_id,
                &TaskPatch::new().plan_path(Some(plan_path)),
                &ChangeActor::Operator,
            )
            .await
            .map_err(ServiceError::from)
    }

    pub async fn create_task(
        &self,
        params: CreateTaskParams,
        actor: &ChangeActor,
    ) -> Result<TaskId, ServiceError> {
        Ok(self.create_task_returning(params, actor).await?.id)
    }

    /// [`Self::create_task`], and mark the task unseen for every known person
    /// (`mcp-task-tools.allium: CreateTaskViaMcp`'s `signal`).
    pub async fn create_task_signalled(
        &self,
        params: CreateTaskParams,
        actor: &ChangeActor,
    ) -> Result<TaskId, ServiceError> {
        Ok(self.create_task_inner(params, true, actor).await?.id)
    }

    /// Create a task and return the full Task object (used by TUI).
    pub async fn create_task_returning(
        &self,
        params: CreateTaskParams,
        actor: &ChangeActor,
    ) -> Result<Task, ServiceError> {
        self.create_task_inner(params, false, actor).await
    }

    async fn create_task_inner(
        &self,
        params: CreateTaskParams,
        signal: bool,
        actor: &ChangeActor,
    ) -> Result<Task, ServiceError> {
        let (repo_path, plan) = Self::normalize_repo_and_plan(
            &params.repo_path,
            params.plan_path.as_deref(),
            self.home.as_deref(),
        )?;

        // DefaultBaseBranchIsDetectedNotAssumed (docs/specs/dispatch.allium):
        // an omitted base branch is resolved from the repository, never taken
        // as the literal DEFAULT_BASE_BRANCH. That literal is
        // `detect_default_branch`'s own last resort, for a repo that names no
        // default at all — reaching for it directly is what produced tasks in
        // "master" repos claiming "main", which could not be dispatched at all
        // because no such ref existed to cut a worktree from.
        //
        // Resolved here rather than in each caller so the one chokepoint holds
        // every creation path, for the same reason the epic-existence guard
        // below lives here: the TUI's own create path is held to it too. It
        // passes an explicit branch from its picker, so this is a no-op there.
        let base_branch = match params.base_branch.as_deref() {
            // A named branch is honoured verbatim, including one the repo does
            // not have yet — naming a branch that does not exist is legitimate,
            // and provisioning is where an unusable one gets caught
            // (dispatch.allium: UnresolvableBaseIsRefusedByName). A name git
            // would not accept as a branch is the store's to refuse
            // (tasks.allium: BaseBranchIsABranchName).
            Some(named) => named.to_string(),
            // Nothing to ask when the task is not pointed at a repo.
            None if repo_path.is_empty() => DEFAULT_BASE_BRANCH.to_string(),
            None => {
                crate::git::detect_default_branch_async(repo_path.clone(), Arc::clone(&self.runner))
                    .await
                    .map_err(|e| {
                        ServiceError::Validation(format!(
                            "{e:#}; pass base_branch to create it without detection"
                        ))
                    })?
            }
        };

        // The named epic must exist (`CreateTaskViaMcp`'s `requires`:
        // `if epic_id != null: core/Epic.exists(epic_id)`). The module's
        // `create_task` refuses one that does not, before the insert, so a
        // refused target leaves no task behind; the refusal is mapped to the
        // `NotFound` the caller's bad argument deserves rather than the
        // `Internal` a bare store failure would be. No pre-read of the
        // board's cache decides it.

        // Repo-grouping: the store places a task assigned to a group_by_repo
        // (non-feed) epic into its per-repo sub-epic, in the same transaction.
        let request = CreateTaskRequest {
            title: &params.title,
            description: &params.description,
            repo_path: &repo_path,
            plan: plan.as_deref(),
            status: TaskStatus::Backlog,
            base_branch: &base_branch,
            epic_id: params.epic_id,
            sort_order: params.sort_order,
            tag: params.tag,
            wrap_up_mode: params.wrap_up_mode,
            model: params.model,
            code_mode_off: params.code_mode_off,
            auto_run_plan: params.auto_run_plan,
            phoenix: params.phoenix,
            schedule: params.schedule.as_deref(),
        };
        let created = if signal {
            self.db.create_task_signalled(request, actor).await
        } else {
            self.db.create_task(request, actor).await
        };
        let task_id = created.map_err(|e| Self::refusal_as_epic_not_found(e, params.epic_id))?;

        self.get_task(task_id).await
    }

    /// The delete pre-check (`DeleteTask`, tasks.allium): the store's TRUE row
    /// must be done. Run before any teardown.
    ///
    /// Asks the store itself (`TaskCrud::check_deletable`), not this board's
    /// subscription replica, which can still read a reopened task as done. A
    /// task the store no longer holds passes: there is nothing left to
    /// protect. A store that cannot be asked is an error, so the delete is
    /// refused rather than let through.
    pub async fn ensure_deletable(&self, task_id: TaskId) -> Result<(), ServiceError> {
        let check = self.db.check_deletable(&[task_id], &[]).await?;
        if let Some(why) = check.refusal {
            return Err(ServiceError::Validation(why));
        }
        match check.blockers.first() {
            Some(blocker) => Err(ServiceError::Validation(format!(
                "cannot delete task {}: it is {}, not done",
                task_id.0, blocker.status
            ))),
            None => Ok(()),
        }
    }

    /// `tasks.allium: SeeTaskByLandingOnIt`. No existence pre-check: a mark on
    /// a task that is gone is gone with it, so there is nothing to refuse.
    pub async fn mark_task_seen(&self, task_id: TaskId) -> Result<(), ServiceError> {
        Ok(self.db.mark_task_seen(task_id).await?)
    }

    /// `tasks.allium: SetBookmark`. The store refuses a Done task, an unseen
    /// one and a board with no identity yet; the refusal reaches the caller as
    /// a validation error.
    pub async fn set_bookmark(
        &self,
        task_id: TaskId,
        bookmarked: bool,
    ) -> Result<(), ServiceError> {
        self.db
            .set_bookmark(task_id, bookmarked)
            .await
            .map_err(|e| Self::refusal_as_not_found(e, task_id, None))
    }

    /// `tasks.allium: MarkTaskReady`. The store refuses a task outside
    /// backlog and a marker that does not fit the name.
    pub async fn mark_task_ready(
        &self,
        task_id: TaskId,
        marked_by: crate::models::ReadyMarker,
        agent_name: Option<&str>,
    ) -> Result<(), ServiceError> {
        self.db
            .mark_task_ready(task_id, marked_by, agent_name)
            .await
            .map_err(|e| Self::refusal_as_not_found(e, task_id, None))
    }

    /// `tasks.allium: ClearReadyMark`.
    pub async fn clear_ready_mark(
        &self,
        task_id: TaskId,
        actor: &ChangeActor,
    ) -> Result<(), ServiceError> {
        self.db
            .clear_ready_mark(task_id, actor)
            .await
            .map_err(|e| Self::refusal_as_not_found(e, task_id, None))
    }

    pub async fn delete_task(&self, task_id: TaskId) -> Result<(), ServiceError> {
        self.get_task(task_id).await?;
        self.db
            .delete_task(task_id)
            .await
            .map_err(ServiceError::from)
    }

    /// Pass the board's confirmed tasks and resources unchanged to the
    /// atomic reducer (`tasks.allium: BatchDelete`).
    pub async fn batch_delete(
        &self,
        task_ids: &[TaskId],
        epic_ids: &[EpicId],
        targets: &[crate::models::TeardownTarget],
    ) -> Result<(), ServiceError> {
        self.db
            .batch_delete(task_ids, epic_ids, targets)
            .await
            .map_err(ServiceError::from)
    }

    pub async fn get_task(&self, task_id: TaskId) -> Result<Task, ServiceError> {
        crate::service::read_task(&*self.db, task_id).await
    }

    /// Batch-update `sub_status` for many tasks in a single transaction.
    ///
    /// `sub_status` is derived board state (activity classification), not a
    /// status/epic-linkage change, so it carries no epic recalculation
    /// obligation — but it still routes through the service so consumers
    /// (the tick) never touch the DB write surface directly.
    pub async fn batch_patch_sub_status(
        &self,
        updates: &[(TaskId, crate::models::SubStatus)],
        actor: &ChangeActor,
    ) -> Result<(), ServiceError> {
        self.db
            .batch_patch_sub_status(updates, actor)
            .await
            .map_err(ServiceError::from)
    }

    pub async fn list_tasks(&self, filter: ListTasksFilter) -> Result<Vec<Task>, ServiceError> {
        let tasks = self.db.list_all().await;

        let epic_scope: Option<std::collections::HashSet<EpicId>> = match filter.epic_id {
            Some(eid) if filter.recursive => Some(crate::models::descendant_epic_ids(
                eid,
                &self.db.list_epics().await,
            )),
            Some(eid) => Some(std::iter::once(eid).collect()),
            None => None,
        };

        let filtered: Vec<_> = tasks
            .into_iter()
            .filter(|t| match &filter.statuses {
                Some(statuses) => statuses.contains(&t.status),
                None => true,
            })
            .filter(|t| match &epic_scope {
                Some(scope) => t.epic_id.is_some_and(|eid| scope.contains(&eid)),
                None => true,
            })
            .filter(|t| match &filter.repo_paths {
                Some(paths) => paths.iter().any(|p| p == &t.repo_path),
                None => true,
            })
            .filter(|t| match &filter.base_branch {
                Some(branch) => &t.base_branch == branch,
                None => true,
            })
            .filter(|t| match &filter.query {
                Some(q) => crate::models::text_query_matches(q, &t.title, &t.description),
                None => true,
            })
            .collect();

        Ok(filtered)
    }

    /// Gate every wrap-up path.
    ///
    /// The decision itself is [`Task::wrap_up_block`]; what is here is the
    /// wording, because each block has its own remedy and only the caller-facing
    /// layer should be choosing sentences. The review-tag refusal names the
    /// retag rather than stopping at "no": an agent that took a review task over
    /// and did real work on it needs somewhere to put that work, and without the
    /// escape hatch it would leave it uncommitted. See
    /// `ReviewTasksAreNotWrappedUp` in `docs/specs/mcp-task-tools.allium`.
    pub async fn validate_wrap_up(&self, task_id: TaskId) -> Result<Task, ServiceError> {
        let task = self.get_task(task_id).await?;

        match task.wrap_up_block() {
            None => Ok(task),
            Some(block) => Err(ServiceError::Validation(wrap_up_block_message(
                task_id, block,
            ))),
        }
    }

    /// Record a Claude Code hook event for a task.
    ///
    /// `Stop` transitions Running → Review and clears both timestamps.
    /// `PreToolUse`/`Notification` stamp their timestamp and reclassify
    /// `sub_status`; both are no-ops on non-Running tasks. `UserPromptSubmit`
    /// additionally resumes a Review task straight to Running — it is the
    /// earliest signal that the human has continued the conversation — and
    /// voids the deferred `Stop` that prompt supersedes; it is a no-op outside
    /// {Running, Review}.
    pub async fn record_hook_event(
        &self,
        id: TaskId,
        kind: HookEventKind,
    ) -> Result<(), ServiceError> {
        self.record_observed_hook(id, kind, BackgroundWork::default(), None, None)
            .await
    }

    /// Keep a hook's occurrence time through delivery. Older clients omit it.
    pub async fn record_observed_hook(
        &self,
        id: TaskId,
        kind: HookEventKind,
        background: BackgroundWork,
        occurred_at: Option<chrono::DateTime<chrono::Utc>>,
        session: Option<crate::models::DispatchSessionId>,
    ) -> Result<(), ServiceError> {
        let now = occurred_at.unwrap_or_else(|| self.clock.now());
        // Exhaustive on purpose: every HookEventKind is handled here, so a new
        // variant is a compile error rather than a silent no-op.
        //
        // Every arm but PreToolUse takes no snapshot of the row at all. Each
        // decides its branch against the row's committed state, inside the
        // statement that applies it — another hook process (every Claude Code
        // hook is one) can invalidate a snapshot between the read and the
        // write. For Stop that is the flip-or-defer choice; for
        // UserPromptSubmit, whether the deferred Stop it would void is one this
        // prompt actually supersedes; for Notification, whether an idle_prompt
        // is a real block or the agent waiting on its own background work. See
        // HookStop / HookUserPromptSubmit / HookNotification in
        // agent-health.allium.
        match kind {
            HookEventKind::Stop => {
                self.db.try_record_stop(id, now, background).await?;
            }
            HookEventKind::UserPromptSubmit => {
                self.db.record_user_prompt_submit(id, now).await?;
            }
            HookEventKind::SessionState(busy) => {
                let session = session.ok_or_else(|| {
                    ServiceError::Validation("missing launch session UUID".into())
                })?;
                self.db.record_session_state(id, session, busy).await?;
            }
            HookEventKind::Notification(notification_kind) => {
                self.db
                    .record_notification(id, NotificationWrite::from_kind(notification_kind), now)
                    .await?;
            }
            HookEventKind::PreToolUse => {
                // The one arm that does need the row, and the only one that
                // pays for the read. The store rechecks the notification
                // against the committed activity stamp before writing, so
                // a racing interrupt wins immediately.
                //
                // A task this board cannot decode is still stamped, from what
                // a row with no notification and no live work reads as: the
                // store holds the row and checks `running` itself, and
                // dropping the event would freeze the agent's activity on
                // every board.
                let (last_notification_at, live_work) = match self.get_task(id).await {
                    Ok(task) => (task.last_notification_at, task.live_work()),
                    Err(ServiceError::Undecodable(_)) => (None, 0),
                    Err(e) => return Err(e),
                };
                let activity =
                    classify_agent_activity(Some(now), last_notification_at, live_work, false, now);
                self.db
                    .record_pre_tool_use(id, activity.to_sub_status(), now)
                    .await?;
            }
        }
        // Only Stop and UserPromptSubmit move task.status, and the module
        // recalculates their epic in the same transaction (store-split.allium
        // X3).
        Ok(())
    }

    /// Report an observed transition for the window the board checked.
    pub async fn record_codex_approval(
        &self,
        id: TaskId,
        session: crate::models::DispatchSessionId,
        launch: i64,
        waiting: bool,
    ) -> Result<(), ServiceError> {
        self.db
            .record_codex_approval(id, session, launch, waiting)
            .await?;
        Ok(())
    }

    /// `HookStop` with the Stop payload's background work, counted by kind.
    /// Background work in the list defers the Stop like live subagents do;
    /// the store decides at write time (`agent-health.allium: HookStop`).
    #[cfg(test)]
    pub async fn record_stop(
        &self,
        id: TaskId,
        background: BackgroundWork,
    ) -> Result<(), ServiceError> {
        self.record_observed_hook(id, HookEventKind::Stop, background, None, None)
            .await
    }

    /// `ExpireBackgroundWait`: ask the store to apply `id`'s deferred Stop
    /// if it has waited on background work for the store's cap,
    /// counted from the Stop and from the latest tool call. The store
    /// re-checks both against committed state.
    pub async fn expire_background_wait(&self, id: TaskId) -> Result<(), ServiceError> {
        self.db.expire_background_wait(id).await?;
        Ok(())
    }

    /// `DetectCrashedAgent`: `true` when the store crashed `id`, which it
    /// does only while its row is running and its agent holds `seen`'s window
    /// from its launch.
    pub async fn mark_agent_crashed(
        &self,
        id: TaskId,
        seen: &crate::models::WindowSeen,
    ) -> Result<bool, ServiceError> {
        let actor = ChangeActor::System(crate::models::SystemComponent::Health);
        Ok(self.db.mark_agent_crashed(id, seen, &actor).await?)
    }

    /// `ForgetWindowOfStoppedAgent`: `true` when the store released `id`'s
    /// window, which it does only while its row is not running and its agent
    /// holds `seen`'s window from its launch.
    pub async fn release_agent_window(
        &self,
        id: TaskId,
        seen: &crate::models::WindowSeen,
    ) -> Result<bool, ServiceError> {
        let actor = ChangeActor::System(crate::models::SystemComponent::Health);
        Ok(self.db.release_agent_window(id, seen, &actor).await?)
    }

    /// Record an observed native Claude Code `SendMessage` call from
    /// `sender_id`'s agent, addressed to session `target_name` (task #4098).
    /// Called from the `dispatch hook <id> peer-message` CLI subcommand, which
    /// the Claude Code hook pipeline invokes on `PostToolUse` for the
    /// `SendMessage` tool — dispatch never performs the delivery itself, only
    /// observes it to drive the TUI flash and reconstruct an audit trail.
    ///
    /// Stamps `last_peer_message_sent_at` on the sender's own row
    /// unconditionally. `target_name` is resolved against the agent names first (a
    /// session is named after its agent, `AgentSessionIsNamedAfterTheAgent`),
    /// then against the `task-<id>` name a session started before agents still
    /// carries; when it resolves to a task that still
    /// exists, that task's `last_peer_message_received_at` is stamped too. A
    /// name that doesn't parse, or a task id that no longer exists, is not an
    /// error — the sender addressed a session outside dispatch's own fleet
    /// (or one that's since been deleted), which is not dispatch's concern.
    /// Only a missing *sender* is an error, matching `record_hook_event`'s
    /// contract.
    pub async fn record_peer_message_sent(
        &self,
        sender_id: TaskId,
        target_name: &str,
    ) -> Result<(), ServiceError> {
        let now = self.stamp_peer_message_sender(sender_id).await?;
        if let Some(target_id) = self.resolve_peer_message_target(target_name).await {
            let stamped = self
                .db
                .patch_task(
                    target_id,
                    &TaskPatch::new().last_peer_message_received_at(Some(now)),
                    &ChangeActor::System(SystemComponent::Hooks),
                )
                .await;
            if let Err(e) = stamped {
                match Self::refusal_as_not_found(e, target_id, None) {
                    ServiceError::NotFound(why) => tracing::debug!(
                        target_id = target_id.0,
                        "peer-message target vanished before its stamp landed: {why}"
                    ),
                    other => return Err(other),
                }
            }
        }

        Ok(())
    }

    /// Record a `SendMessage` from `sender_id`'s agent that reached nobody
    /// (`agent-health.allium: UndeliveredPeerMessage`): the sender's stamp
    /// only, since no session received it. Returns the task `target_name`
    /// resolves to, the same way [`record_peer_message_sent`] resolves it, or
    /// `None` when it names no task. Only a missing sender is an error.
    ///
    /// [`record_peer_message_sent`]: Self::record_peer_message_sent
    pub async fn record_peer_message_undelivered(
        &self,
        sender_id: TaskId,
        target_name: &str,
    ) -> Result<Option<TaskId>, ServiceError> {
        self.stamp_peer_message_sender(sender_id).await?;
        Ok(self.resolve_peer_message_target(target_name).await)
    }

    /// Stamp `last_peer_message_sent_at` on the sender's row, returning the
    /// stamp. A missing sender is [`ServiceError::NotFound`].
    async fn stamp_peer_message_sender(
        &self,
        sender_id: TaskId,
    ) -> Result<chrono::DateTime<chrono::Utc>, ServiceError> {
        crate::service::require_task(&*self.db, sender_id).await?;
        let now = self.clock.now();
        self.db
            .patch_task(
                sender_id,
                &TaskPatch::new().last_peer_message_sent_at(Some(now)),
                &ChangeActor::System(SystemComponent::Hooks),
            )
            .await?;
        Ok(now)
    }

    /// The task a `SendMessage` `to` names: an agent name first (current or
    /// ended — a session is named after its agent,
    /// `AgentSessionIsNamedAfterTheAgent`), then the `task-<id>` name a
    /// session started before agents still carries. Does not check that the
    /// task still exists.
    async fn resolve_peer_message_target(&self, target_name: &str) -> Option<TaskId> {
        let name = peer_message_target_name(target_name);
        self.db
            .list_agents()
            .await
            .into_iter()
            .find(|a| a.name == name)
            .map(|a| a.task_id)
            .or_else(|| parse_peer_message_target_name(target_name))
    }

    /// Record a subagent lifecycle event and, when it drains the last
    /// subagent for a task carrying a deferred Stop, apply that Stop.
    ///
    /// A `Start` is handled on its own and returns before the drain path
    /// exists: it inserts its row *before* the recount, so the resulting count
    /// can never be zero and it can never drain. Keeping that as control flow
    /// rather than a condition means the drain predicate does not have to encode
    /// the invariant — nor silently depend on it.
    ///
    /// See `HookSubagentStart` / `HookSubagentStop` in
    /// `docs/specs/agent-health.allium`.
    pub async fn record_subagent_event(
        &self,
        id: TaskId,
        event: SubagentEvent,
    ) -> Result<(), ServiceError> {
        crate::service::require_task(&*self.db, id).await?;

        // Whether a deferred Stop applied is decided inside the same
        // transaction that recomputes the count, so there is nothing to check
        // out here — and no window in which the count has reached zero but the
        // flip has not landed. The flip recalculates its epic there too
        // (store-split.allium X3).
        match event {
            SubagentEvent::Start {
                agent_id,
                session_id,
            } => {
                // A Start can never drain: it only ever raises the count.
                self.db
                    .subagent_start(id, &agent_id, &session_id, self.clock.now())
                    .await?;
            }
            SubagentEvent::Stop {
                agent_id,
                session_id,
            } => {
                self.db.subagent_stop(id, &agent_id, &session_id).await?;
            }
            SubagentEvent::Clear => {
                self.db.subagent_clear(id).await?;
            }
        }
        Ok(())
    }

    /// "That task id doesn't exist", for a module refusal that says so; the
    /// service's own misses go through [`crate::service::task_missing`].
    fn task_not_found(id: TaskId) -> ServiceError {
        ServiceError::NotFound(format!("Task {} not found", id))
    }

    /// Map the module's "task N not found" / "task N does not exist" / "epic M
    /// does not exist" refusals of `update_task` and `set_bookmark` to the `NotFound` the service's own pre-checks answer,
    /// so a delete that lands between the caller's look and the write reads the
    /// same as one that landed before it. Any other refusal stays what
    /// [`ServiceError::from`] makes of it.
    fn refusal_as_not_found(
        e: anyhow::Error,
        task_id: TaskId,
        epic_id: Option<EpicId>,
    ) -> ServiceError {
        if let Some(refusal) = e.downcast_ref::<crate::sync::writes::StoreRefusal>() {
            // update_task says "not found", write_bookmark "does not exist".
            if refusal.0 == format!("task {} not found", task_id)
                || refusal.0 == format!("task {} does not exist", task_id)
            {
                return Self::task_not_found(task_id);
            }
            if let Some(epic_id) = epic_id {
                if refusal
                    .0
                    .contains(&format!("epic {} does not exist", epic_id))
                {
                    return ServiceError::NotFound(format!("Epic {} not found", epic_id));
                }
            }
        }
        ServiceError::from(e)
    }

    /// Map the module's "epic M does not exist" refusal of a create to the
    /// `NotFound` the caller's bad argument deserves. Any other refusal stays
    /// what [`ServiceError::from`] makes of it.
    fn refusal_as_epic_not_found(e: anyhow::Error, epic_id: Option<EpicId>) -> ServiceError {
        if let (Some(refusal), Some(epic_id)) = (
            e.downcast_ref::<crate::sync::writes::StoreRefusal>(),
            epic_id,
        ) {
            if refusal
                .0
                .contains(&format!("epic {} does not exist", epic_id))
            {
                return ServiceError::NotFound(format!("Epic {} not found", epic_id));
            }
        }
        ServiceError::from(e)
    }

    /// Clear a task's subagent entries and void any pending Stop **without**
    /// the drain path.
    ///
    /// Two callers: a crash, which already owns the resulting status (running
    /// the drain path there would leave a task Crashed-and-in-Review), and
    /// `SessionStart`, where a Stop deferred by the *previous* turn is stale by
    /// definition and must be voided, not applied. See
    /// `ClearSubagentsOnSessionStart` in `docs/specs/agent-health.allium`.
    ///
    /// `NotFound` for an unknown task, matching `record_subagent_event`: the
    /// hook CLI turns that into a silent skip rather than a failed tool call.
    /// Existence is all this needs, so it does not materialise the row.
    ///
    /// Entries and `stop_pending` go in one writer round trip. Not just for the
    /// saved trip: a partial clear-then-patch would briefly leave
    /// `live_subagents = 0` + `stop_pending` + Running, so a `SubagentStart`
    /// landing in that window would be counted against a task whose bit is
    /// about to be wiped. The single transaction rules that out.
    pub async fn clear_subagents_no_drain(&self, id: TaskId) -> Result<(), ServiceError> {
        crate::service::require_task(&*self.db, id).await?;
        self.db.subagent_clear_and_void_pending_stop(id).await?;
        Ok(())
    }

    /// Mark that the PR-learnings reminder has been shown for this task.
    ///
    /// Returns `true` if this call set the flag (first `gh pr create` →
    /// caller should block), `false` if it was already set or the task does
    /// not exist (caller should allow the PR). One-time reminder; no epic
    /// recalculation is involved.
    pub async fn mark_pr_learnings_gate_shown(&self, id: TaskId) -> Result<bool, ServiceError> {
        Ok(self.db.mark_pr_learnings_gate_shown(id).await?)
    }
}

/// The caller-facing sentence for each [`WrapUpBlock`].
///
/// Free-standing so `task_search` can render the same wording it would hit at
/// `session_wrap-up` — the block is reported where the `/wrap-up` skill first reads the
/// task, rather than only at the last call of its sequence, so an agent does
/// not run a retro and a commit before learning none of it was wanted.
pub fn wrap_up_block_message(task_id: TaskId, block: WrapUpBlock) -> String {
    match block {
        WrapUpBlock::NotDispatched => format!(
            "Task {} cannot be wrapped up. Requires Running or Review status with a worktree.",
            task_id.0
        ),
        WrapUpBlock::ReviewTag(tag) => format!(
            "Task {} is tagged `{}`, so it is not wrapped up. A review task ends when its PR \
             merges or closes, not when it is approved — the feed then moves the card to done — \
             or when you \
             hand it back to the user. If it became real code work, retag it \
             (task_update(task_ids=[{}], tag=\"chore\")) and call session_wrap-up again.",
            task_id.0,
            tag.as_str(),
            task_id.0,
        ),
    }
}
