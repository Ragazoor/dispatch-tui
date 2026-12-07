use super::*;
use crate::notify::notify;

impl TuiRuntime {
    pub(super) async fn exec_insert_task(
        &self,
        app: &mut App,
        draft: tui::TaskDraft,
        epic_id: Option<models::EpicId>,
    ) {
        use crate::service::CreateTaskParams;
        let work_package = draft.work_package;
        let params = CreateTaskParams {
            title: draft.title,
            description: draft.description,
            repo_path: draft.repo_path,
            plan_path: None,
            epic_id,
            sort_order: None,
            tag: draft.tag,
            base_branch: Some(draft.base_branch),
            wrap_up_mode: draft.wrap_up_mode,
            model: draft.model,
            auto_run_plan: false,
            phoenix: draft.phoenix,
            schedule: None,
        };
        if let Some(task) = self.create_task(app, params).await {
            let id = task.id;
            app.update(Message::Task(crate::tui::messages::TaskMessage::Created {
                task: Box::new(task),
            }));
            self.link_new_task(app, work_package, id).await;
        }
    }

    /// Record trust for `repo_path` in Claude Code's config, then report to
    /// the board as `TaskMessage::TrustGranted`.
    ///
    /// Not awaited by the drain: `~/.claude.json` is several MB and may sit on
    /// a stalled mount, so the read-modify-write runs on a blocking thread and
    /// the board resumes the flow when the message arrives (dispatch.allium:
    /// "Repo-trust pre-gate"). A panic on that thread is reported as a failure
    /// too, so the flow always gets exactly one answer.
    fn spawn_grant_trust(&self, repo_path: String, flow: crate::tui::messages::TrustFlow) {
        let repo_path = self.expand_home(&repo_path);
        let claude_json_path = self.claude_json_path.clone();
        let tx = self.msg_tx.clone();
        tokio::task::spawn_blocking(move || {
            #[expect(
                clippy::disallowed_methods,
                reason = "the panic becomes the error returned"
            )]
            let result = repo_path.and_then(|repo_path| {
                std::panic::catch_unwind(|| {
                    crate::dispatch::trust_at(&claude_json_path, &repo_path)
                })
                .unwrap_or_else(|_| Err(anyhow::anyhow!("trust_at panicked")))
                .map_err(|e| format!("{e:#}"))
            });
            notify(
                &tx,
                Message::Task(crate::tui::messages::TaskMessage::TrustGranted { flow, result }),
            );
        });
    }

    /// Whether `repo_path` is already trusted, reported to the board as
    /// `TaskMessage::TrustChecked`. Off the drain, like [`Self::spawn_grant_trust`].
    fn spawn_check_trusted(&self, repo_path: String, flow: crate::tui::messages::TrustFlow) {
        let repo_path = self.expand_home(&repo_path);
        let claude_json_path = self.claude_json_path.clone();
        let tx = self.msg_tx.clone();
        tokio::task::spawn_blocking(move || {
            #[expect(
                clippy::disallowed_methods,
                reason = "the panic becomes the error returned"
            )]
            let result = repo_path.and_then(|repo_path| {
                std::panic::catch_unwind(|| {
                    crate::dispatch::is_trusted_at(&claude_json_path, &repo_path)
                })
                .unwrap_or_else(|_| Err(anyhow::anyhow!("is_trusted_at panicked")))
                .map_err(|e| e.to_string())
            });
            notify(
                &tx,
                Message::Task(crate::tui::messages::TaskMessage::TrustChecked { flow, result }),
            );
        });
    }

    /// `TaskCommand::TrustAndDispatch`: grant trust, then dispatch (the
    /// `TrustGranted` message carries on).
    pub(super) fn exec_trust_and_dispatch(
        &self,
        task: Box<models::Task>,
        mode: models::DispatchMode,
    ) -> Vec<Command> {
        let repo_path = task.repo_path.clone();
        self.spawn_grant_trust(
            repo_path.clone(),
            crate::tui::messages::TrustFlow::Dispatch {
                id: task.id,
                mode,
                repo_path,
            },
        );
        vec![]
    }

    /// `TaskCommand::CheckTrustAndDispatch`: dispatch if trusted, otherwise ask
    /// (the `TrustChecked` message decides).
    pub(super) fn exec_check_trust_and_dispatch(
        &self,
        id: models::TaskId,
        repo_path: String,
        mode: models::DispatchMode,
    ) -> Vec<Command> {
        self.spawn_check_trusted(
            repo_path.clone(),
            crate::tui::messages::TrustFlow::Dispatch {
                id,
                mode,
                repo_path,
            },
        );
        vec![]
    }

    /// `TaskCommand::QuickDispatch`.
    ///
    /// Mirrors `exec_check_trust_and_dispatch`: a fresh worktree launched into
    /// an untrusted repo would otherwise stall on Claude Code's own
    /// interactive trust prompt (see src/dispatch/trust.rs), silently
    /// defeating "quick" dispatch's unattended, immediate contract.
    pub(super) fn exec_check_trust_and_quick_dispatch(
        &self,
        draft: tui::TaskDraft,
        epic_id: Option<models::EpicId>,
    ) -> Vec<Command> {
        self.spawn_check_trusted(
            draft.repo_path.clone(),
            crate::tui::messages::TrustFlow::QuickDispatch { draft, epic_id },
        );
        vec![]
    }

    /// `TaskCommand::TrustAndQuickDispatch`: grant trust, then quick-dispatch.
    pub(super) fn exec_trust_and_quick_dispatch(
        &self,
        draft: tui::TaskDraft,
        epic_id: Option<models::EpicId>,
    ) -> Vec<Command> {
        self.spawn_grant_trust(
            draft.repo_path.clone(),
            crate::tui::messages::TrustFlow::QuickDispatch { draft, epic_id },
        );
        vec![]
    }

    pub(super) async fn exec_quick_dispatch(
        &self,
        app: &mut App,
        draft: tui::TaskDraft,
        epic_id: Option<models::EpicId>,
    ) {
        use crate::service::CreateTaskParams;
        let repo_path = draft.repo_path.clone();
        let work_package = draft.work_package;
        let Some(task) = self
            .create_task(
                app,
                CreateTaskParams {
                    title: draft.title,
                    description: draft.description,
                    repo_path: draft.repo_path,
                    plan_path: None,
                    epic_id,
                    sort_order: None,
                    tag: None,
                    // Left unnamed on purpose: `TaskService::create_task` asks
                    // the repository for its default
                    // (dispatch.allium: DefaultBaseBranchIsDetectedNotAssumed).
                    // Detecting it here too would make an invariant that says
                    // it binds every creation path have two implementations.
                    base_branch: None,
                    wrap_up_mode: None,
                    model: None,
                    auto_run_plan: false,
                    phoenix: false,
                    schedule: None,
                },
            )
            .await
        else {
            return;
        };
        app.update(Message::Task(crate::tui::messages::TaskMessage::Created {
            task: Box::new(task.clone()),
        }));
        app.update(Message::Task(
            crate::tui::messages::TaskMessage::MarkDispatching(task.id),
        ));
        self.exec_save_repo_path(app, repo_path).await;
        // A request like every other launch path (tasks.allium:
        // CreateQuickTask): origin `quick`, and the `quick` mode the module
        // never derives on its own, so this host's provisioning launches the
        // quick-dispatch agent. Nothing is provisioned here.
        let requested = self
            .request_for_dispatch(
                task.id,
                models::DispatchOrigin::Quick,
                Some(models::DispatchMode::Quick),
            )
            .await;
        if !requested {
            // The task was created before the request failed, so it stays in
            // Backlog. Say so, rather than leave it to be found.
            self.send_system_error(format!(
                "Quick dispatch failed; {} was created and stays in Backlog",
                task.label()
            ));
        }
        // After the request: the agent's launch does not wait on the link.
        self.link_new_task(app, work_package, task.id).await;
    }

    /// `tasks.allium: SeeTaskByLandingOnIt`. The board already dropped the
    /// mark locally; the store's row change confirms it, so nothing is read
    /// back here.
    pub(super) async fn exec_mark_task_seen(&self, id: models::TaskId) {
        if let Err(e) = self.task_svc.mark_task_seen(id).await {
            // allow-warn-head: the task id folds to N in the feed head
            tracing::warn!("marking task {id} seen: {e}");
        }
    }

    /// `tasks.allium: SetBookmark`. The board already flipped its copy; on a
    /// refusal it re-reads this person's bookmarks so the card shows the truth,
    /// and the refusal shows in the status bar.
    pub(super) async fn exec_set_bookmark(
        &self,
        app: &mut App,
        id: models::TaskId,
        bookmarked: bool,
    ) {
        if let Err(e) = self.task_svc.set_bookmark(id, bookmarked).await {
            let ids = self.board_reads.bookmarked_task_ids().await;
            app.update(Message::Task(
                crate::tui::messages::TaskMessage::BookmarksRefreshed(ids),
            ));
            app.update(Message::System(
                crate::tui::messages::SystemMessage::StatusInfo(e.to_string()),
            ));
        }
    }

    pub(super) async fn exec_persist_task(
        &self,
        app: &mut App,
        fields: crate::tui::commands::PersistFields,
    ) {
        use crate::service::{FieldUpdate, UpdateTaskParams};
        // `last_pre_tool_use_at` is intentionally omitted: hooks own that
        // column. Writing it here would let a stale in-memory snapshot
        // (e.g. from a tick reclassification or sort_order swap) overwrite
        // a fresher hook write, flipping the task to Stale on the next tick.
        // Backlog→Running seeds go through `SeedActivity` instead.
        let mut p = UpdateTaskParams::for_task(fields.id);
        if fields.status_write == crate::tui::commands::StatusWrite::Both {
            p = p.status(fields.status);
        }
        if fields.status_write != crate::tui::commands::StatusWrite::Neither {
            p = p.sub_status(fields.sub_status);
        }
        // worktree, host and window: an absent value on the board's copy is
        // "do not touch" unless the caller said it releases them. A stale copy
        // that lacks a worktree must not clear the store's, which also ends the
        // task's agent (tasks.allium: ABoardWriteLeavesThePointersAlone).
        match (fields.worktree, fields.release_worktree) {
            (Some(w), false) => p = p.worktree(FieldUpdate::Set(w)),
            (_, true) => p = p.worktree(FieldUpdate::Clear),
            (None, false) => {}
        }
        match (fields.host, fields.release_worktree) {
            (Some(h), false) => p = p.host(FieldUpdate::Set(h)),
            (_, true) => p = p.host(FieldUpdate::Clear),
            (None, false) => {}
        }
        match (fields.tmux_window, fields.release_tmux_window) {
            (Some(w), false) => p = p.tmux_window(crate::service::TmuxWindowUpdate::Set(w)),
            (_, true) => p = p.tmux_window(crate::service::TmuxWindowUpdate::Clear),
            (None, false) => {}
        }
        // No UrlUpdate::Clear is emitted for the None branch intentionally: no
        // runtime/persist flow removes a task URL. If that ever changes, emit
        //   p = p.url(crate::service::UrlUpdate::Clear);
        // here so the clear is persisted.
        if let Some(u) = fields.url {
            p = p.url(crate::service::UrlUpdate::Set(u));
        }
        if let Some(so) = fields.sort_order {
            p = p.sort_order(so);
        }
        if let Some(at) = fields.completed_at {
            p = p.completed_at(Some(at));
        }
        match self.task_svc.update_task(p, &fields.actor).await {
            Ok(result) => {
                app.dirty_since_refresh = true;
                self.write_back_task_completed_at(
                    app,
                    result.task_id,
                    result.completed_at_after_write,
                );
            }
            Err(e) => {
                app.update(Message::System(crate::tui::messages::SystemMessage::Error(
                    Self::db_error("persisting task", e),
                )));
            }
        }
    }

    /// Clear a task's subagent entries through the drain path. `SessionStart`
    /// and a crash clear without draining, through the hook CLI and the
    /// store's crash call. A failed clear is logged, not surfaced — it
    /// degrades to a phantom count, which is recoverable, and an error popup on
    /// a background cleanup would be worse than the drift.
    pub(super) async fn exec_clear_subagents(&self, id: models::TaskId) {
        let result = self
            .task_svc
            .record_subagent_event(id, models::SubagentEvent::Clear)
            .await;
        match result {
            Ok(()) => {}
            // The task was deleted while its hook was still in flight. There
            // are no entries left to clear, which is the state this call was
            // asking for — so it is not a fault, and warning about it only
            // trains the reader to skip the line.
            Err(crate::service::ServiceError::NotFound(_)) => {
                tracing::debug!(
                    task_id = id.0,
                    "skipped clearing subagent entries: task no longer exists"
                );
            }
            Err(e) => {
                tracing::warn!(task_id = id.0, error = %e, "failed to clear subagent entries");
            }
        }
    }

    /// If the write carried a `completed_at`, patch that one field onto
    /// the in-memory task immediately. The service — not the caller — computes
    /// it on a Done transition (`completed_at_for_status_transition`, run
    /// inside `update_task`), so without this the board keeps whatever the
    /// caller's snapshot held until the next refresh ~2s later and a
    /// freshly-completed task renders at the *bottom* of Done.
    ///
    /// The task twin of `write_back_epic_completed_at` (src/runtime/epics.rs),
    /// and identical in the two details that matter. It clones the **live
    /// board task**, not the caller's snapshot: `TaskMessage::Updated`
    /// replaces the board slot wholesale, so splicing a snapshot would
    /// re-impose every field it holds — including hook-owned
    /// `last_pre_tool_use_at` — reintroducing in memory the clobber
    /// `exec_persist_task` deliberately avoids on the DB write. And it bails
    /// when the task is absent from the board, because `handle_task_updated`
    /// *pushes* an unknown id, which would resurrect a ghost card for a task
    /// deleted while this write was in flight.
    ///
    /// Routed through `TaskMessage::Updated` — the same splice
    /// `spawn_refresh_task` uses — rather than reaching into `App.board`
    /// directly: see the "Visibility convention" in docs/conventions.md, only
    /// `crate::tui` code may mutate `App.board`.
    fn write_back_task_completed_at(
        &self,
        app: &mut App,
        task_id: TaskId,
        completed_at_after_write: Option<Option<chrono::DateTime<chrono::Utc>>>,
    ) {
        let Some(new_completed_at) = completed_at_after_write else {
            return;
        };
        let Some(mut task) = app.tasks().iter().find(|t| t.id == task_id).cloned() else {
            return;
        };
        task.completed_at = new_completed_at;
        app.update(Message::Task(crate::tui::messages::TaskMessage::Updated(
            Box::new(task),
        )));
    }

    /// Write `last_pre_tool_use_at` for a freshly running task. Used after
    /// Backlog→Running transitions so the tick classifier sees a recent
    /// activity stamp through the ACTIVE_THRESHOLD window before the agent's
    /// first PreToolUse hook fires.
    pub(super) async fn exec_seed_activity(
        &self,
        app: &mut App,
        id: models::TaskId,
        at: chrono::DateTime<chrono::Utc>,
    ) {
        use crate::service::UpdateTaskParams;
        if let Err(e) = self
            .task_svc
            .update_task(
                UpdateTaskParams::for_task(id).last_pre_tool_use_at(Some(at)),
                &models::ChangeActor::Operator,
            )
            .await
        {
            app.update(Message::System(crate::tui::messages::SystemMessage::Error(
                Self::db_error("seeding activity timestamp", e),
            )));
        }
    }

    pub(super) async fn exec_patch_sub_status(
        &self,
        app: &mut App,
        id: models::TaskId,
        sub_status: models::SubStatus,
    ) {
        use crate::service::UpdateTaskParams;
        if let Err(e) = self
            .task_svc
            .update_task(
                UpdateTaskParams::for_task(id).sub_status(sub_status),
                &models::ChangeActor::System(models::SystemComponent::Health),
            )
            .await
        {
            app.update(Message::System(crate::tui::messages::SystemMessage::Error(
                Self::db_error("patching sub_status", e),
            )));
        }
    }

    /// Write all pending tick-driven sub_status reclassifications in a single
    /// transaction instead of N individual DB round-trips.
    pub(super) async fn exec_batch_patch_sub_status(
        &self,
        app: &mut App,
        updates: Vec<(models::TaskId, models::SubStatus)>,
    ) {
        let health = models::ChangeActor::System(models::SystemComponent::Health);
        if let Err(e) = self
            .task_svc
            .batch_patch_sub_status(&updates, &health)
            .await
        {
            app.update(Message::System(crate::tui::messages::SystemMessage::Error(
                Self::db_error("batch patching sub_status", e),
            )));
        } else {
            app.dirty_since_refresh = true;
        }
    }

    /// Ask the store to end a background wait past its cap. The store
    /// decides; the subscription brings the move to review back.
    pub(super) async fn exec_expire_background_wait(&self, app: &mut App, id: models::TaskId) {
        if let Err(e) = self.task_svc.expire_background_wait(id).await {
            app.update(Message::System(crate::tui::messages::SystemMessage::Error(
                Self::db_error("ending a background wait", e),
            )));
        }
    }

    /// Ask the store to apply the crash; the board acts on it only when the
    /// store did (`agent-health.allium: DetectCrashedAgent`).
    pub(super) async fn exec_mark_agent_crashed(
        &self,
        app: &mut App,
        id: models::TaskId,
        seen: models::WindowSeen,
    ) -> Vec<Command> {
        let decided = self.task_svc.mark_agent_crashed(id, &seen).await;
        Self::store_decided(
            app,
            decided,
            crate::tui::messages::TaskMessage::CrashApplied(id),
            "recording the crash",
        )
    }

    /// Ask the store to release the window; the board mirrors it only when
    /// the store did, and a refusal is silent
    /// (`agent-health.allium: ForgetWindowOfStoppedAgent`).
    pub(super) async fn exec_release_agent_window(
        &self,
        app: &mut App,
        id: models::TaskId,
        seen: models::WindowSeen,
    ) -> Vec<Command> {
        let decided = self.task_svc.release_agent_window(id, &seen).await;
        Self::store_decided(
            app,
            decided,
            crate::tui::messages::TaskMessage::WindowReleased(id),
            "releasing the window",
        )
    }

    /// Act on a store's answer to a write it decides: `applied` goes to the
    /// board only when the store applied it. Either answer refreshes the
    /// board, whose copy the store judged stale or just changed; an error
    /// pops up.
    fn store_decided(
        app: &mut App,
        decided: Result<bool, crate::service::ServiceError>,
        applied: crate::tui::messages::TaskMessage,
        action: &str,
    ) -> Vec<Command> {
        match decided {
            Ok(applied_by_store) => {
                app.dirty_since_refresh = true;
                if applied_by_store {
                    app.update(Message::Task(applied))
                } else {
                    vec![]
                }
            }
            Err(e) => {
                app.update(Message::System(crate::tui::messages::SystemMessage::Error(
                    Self::db_error(action, e),
                )));
                vec![]
            }
        }
    }

    /// Move a task to a different epic (or detach it when `new_epic` is None),
    /// then refresh the board so the new membership and recalculated epic
    /// statuses are reflected. Returns the refresh follow-on commands.
    pub(super) async fn exec_move_task_to_epic(
        &self,
        app: &mut App,
        id: models::TaskId,
        new_epic: Option<models::EpicId>,
    ) -> Vec<Command> {
        if let Err(e) = self
            .task_svc
            .move_task_to_epic(id, new_epic, &models::ChangeActor::Operator)
            .await
        {
            app.update(Message::System(crate::tui::messages::SystemMessage::Error(
                Self::db_error("moving task to epic", e),
            )));
            return vec![];
        }
        self.exec_refresh_from_db(app).await
    }

    /// `tasks.allium: BatchMoveToEpic`: each task moves as `MoveTaskToEpic`
    /// moves it, a refusal is reported on its own and leaves the others moved,
    /// and the board refreshes ONCE after the last move. The refused ids go
    /// back to the board so they stay selected.
    pub(super) async fn exec_batch_move_to_epic(
        &self,
        app: &mut App,
        ids: Vec<models::TaskId>,
        new_epic: Option<models::EpicId>,
    ) -> Vec<Command> {
        let mut refused = Vec::new();
        for id in ids {
            if let Err(e) = self
                .task_svc
                .move_task_to_epic(id, new_epic, &models::ChangeActor::Operator)
                .await
            {
                app.update(Message::System(crate::tui::messages::SystemMessage::Error(
                    Self::db_error("moving task to epic", e),
                )));
                refused.push(id);
            }
        }
        app.update(Message::Task(
            crate::tui::messages::TaskMessage::BatchMoved { refused },
        ));
        self.exec_refresh_from_db(app).await
    }

    pub(super) async fn exec_delete_task(&self, id: TaskId) {
        // A refusal touches nothing: the guard runs before the service deletes.
        if !self
            .pass_delete_guard(&crate::tui::commands::DeleteGuard::Task(id))
            .await
        {
            return;
        }
        if let Err(e) = self.task_svc.delete_task(id).await {
            self.report_delete_refused(Self::db_error("deleting task", e));
        }
    }

    /// The single-task delete pre-check (`DeleteTask` in tasks.allium; a
    /// batch and an epic delete first instead): re-read the store's TRUE rows, not the
    /// board's view, before any teardown or purge. Returns `false`
    /// after reporting a `DeleteRefused` — the caller must then do nothing.
    /// A row already gone passes: there is nothing left to protect, and any
    /// teardown it still owes is the cleanup's to do.
    pub(super) async fn pass_delete_guard(
        &self,
        guard: &crate::tui::commands::DeleteGuard,
    ) -> bool {
        use crate::service::ServiceError;
        use crate::tui::commands::DeleteGuard;
        let (task_ids, epic_ids) = match guard {
            DeleteGuard::Task(id) => (vec![*id], vec![]),
            DeleteGuard::Epic(id) => (vec![], vec![*id]),
        };
        for id in task_ids {
            if let Err(e) = self.task_svc.ensure_deletable(id).await {
                if !matches!(e, ServiceError::NotFound(_)) {
                    self.report_delete_refused(Self::db_error("deleting", e));
                    return false;
                }
            }
        }
        for id in epic_ids {
            if let Err(e) = self.epic_svc.ensure_deletable(id).await {
                if !matches!(e, ServiceError::NotFound(_)) {
                    self.report_delete_refused(Self::db_error("deleting", e));
                    return false;
                }
            }
        }
        true
    }

    /// A delete did not happen. The board dropped the card(s) optimistically,
    /// so the message both reports the error and pulls the board back.
    pub(super) fn report_delete_refused(&self, error: String) {
        notify(
            &self.msg_tx,
            Message::Task(crate::tui::messages::TaskMessage::DeleteRefused { error }),
        );
    }

    /// `tasks.allium: BatchDelete`'s single atomic call — see
    /// `TaskService::batch_delete` and `Command::Task(TaskCommand::BatchDelete)`'s
    /// doc comments. Mirrors `exec_delete_task`'s shape: the pre-check runs
    /// first, so a stale view touches nothing, and a refusal from the reducer
    /// itself (the pre-check-to-reducer race) is reported as `DeleteRefused`,
    /// which pulls the board back from the store.
    pub(super) async fn exec_batch_delete(
        &self,
        task_ids: Vec<TaskId>,
        epic_ids: Vec<models::EpicId>,
        teardowns: Vec<crate::tui::commands::TeardownTarget>,
    ) {
        // Delete first, tear down after: the reducer is the one atomic check
        // against the true rows, so a refused batch tears nothing down, and an
        // agent another board started in the meantime is never killed.
        match self.task_svc.batch_delete(&task_ids, &epic_ids).await {
            Ok(()) => {
                drop(self.exec_cleanup_queues(teardowns));
                notify(
                    &self.msg_tx,
                    Message::Task(crate::tui::messages::TaskMessage::BatchDeleted),
                );
            }
            Err(e) => self.report_delete_refused(Self::db_error("batch deleting", e)),
        }
    }

    /// `dispatch.allium: DispatchTask` / `DispatchResearchTask` (and, through
    /// the same command, retry-fresh): write a `user` request naming this host
    /// with the operator's mode — or none, for retry-fresh, so the module
    /// derives it (`store-split.allium` D3) — and provision NOTHING here — this host's
    /// reactor claims and provisions the row (`serve_dispatch_requests`).
    ///
    /// The request is the guard, not the caller's snapshot:
    /// `handle_dispatch_task` filters on the board's copy of the status, which
    /// can be stale by the time this runs, and the module refuses a request
    /// for a task another entry point claimed first
    /// (`DispatchClaimExclusive` in `docs/specs/dispatch.allium`).
    pub(super) async fn exec_dispatch_agent(&self, id: TaskId, mode: Option<models::DispatchMode>) {
        self.request_for_dispatch(id, models::DispatchOrigin::User, mode)
            .await;
    }

    /// `schedules.allium: FireDueTask`: request a `schedule`-origin dispatch
    /// for each due task whose repo exists on this machine. A board without
    /// the repo leaves the task due for one that has it, so it never fails a
    /// schedule. A refusal is ordinary — another board fired it first, or the
    /// store's clock says it is not due yet — and is logged, not shown: no one
    /// asked for this dispatch at this moment. A stored `~` path no board can
    /// fire is shown.
    ///
    /// Off the event loop: nothing comes back to the App, and a burst of tasks
    /// due at the same minute is one store round trip each.
    pub(super) fn exec_fire_scheduled(
        &self,
        due: Vec<(TaskId, String)>,
    ) -> tokio::task::JoinHandle<()> {
        let task_svc = Arc::clone(&self.task_svc);
        let database = self.database.clone();
        let tx = self.msg_tx.clone();
        tokio::spawn(async move {
            for (id, repo_path) in due {
                if let Some(why) = models::unexpanded_stored_path(&repo_path) {
                    let label = match database.get_task(id).await {
                        Some(task) => task.label(),
                        None => "A scheduled task".to_string(),
                    };
                    notify(
                        &tx,
                        Message::System(crate::tui::messages::SystemMessage::Error(format!(
                            "{label} was not launched on its schedule: {why}"
                        ))),
                    );
                    continue;
                }
                if let Err(why) = models::validate_repo_path(&repo_path) {
                    tracing::debug!(task = id.0, %why, "scheduled task due, repo not on this machine");
                    continue;
                }
                match task_svc
                    .request_dispatch(
                        id,
                        models::DispatchOrigin::Schedule,
                        None,
                        &models::ChangeActor::System(models::SystemComponent::Schedule),
                    )
                    .await
                {
                    Ok(crate::store::RequestDispatchAnswer::Requested(_)) => {
                        tracing::info!(task = id.0, "scheduled task dispatched");
                    }
                    Ok(crate::store::RequestDispatchAnswer::Refused(why)) => {
                        tracing::info!(task = id.0, %why, "scheduled dispatch refused");
                    }
                    Err(e) => {
                        tracing::warn!(task = id.0, error = %e, "scheduled dispatch request failed");
                    }
                }
            }
        })
    }

    /// Write a dispatch request for `id`.
    ///
    /// A refused or errored request drains the pending DispatchingFeedback
    /// entry with a message (`LostClaimReported`): it wrote nothing and holds
    /// nothing, so there is nothing to release. A written one needs no message
    /// — its open row reaches the App through the next board reload and
    /// supersedes the pending entry (`SpansTheClaim`).
    /// How a message names task `id`: its display name, else its title
    /// (`agents.allium: BoardMessagesNameTasksAndEpics`).
    async fn task_label(&self, id: TaskId) -> String {
        match self.database.get_task(id).await {
            Some(task) => task.label(),
            None => "the task".to_string(),
        }
    }

    async fn request_for_dispatch(
        &self,
        id: TaskId,
        origin: models::DispatchOrigin,
        mode: Option<models::DispatchMode>,
    ) -> bool {
        let reason = match self
            .task_svc
            .request_dispatch(id, origin, mode, &models::ChangeActor::Operator)
            .await
        {
            Ok(crate::store::RequestDispatchAnswer::Requested(_)) => return true,
            Ok(crate::store::RequestDispatchAnswer::Refused(why)) => {
                format!("{} was not dispatched: {why}", self.task_label(id).await)
            }
            Err(e) => Self::db_error("requesting the dispatch", e),
        };
        notify(
            &self.msg_tx,
            Message::Task(crate::tui::messages::TaskMessage::DispatchAbandoned(id)),
        );
        self.send_system_error(reason);
        false
    }

    pub(super) fn exec_check_window(
        &self,
        id: TaskId,
        seen: models::WindowSeen,
    ) -> tokio::task::JoinHandle<()> {
        let tx = self.msg_tx.clone();
        let runner = self.runner.clone();

        tokio::task::spawn_blocking(move || {
            // A tmux query failure is treated as "still present" (see
            // `has_window_or_assume_present`) so a transient hiccup never
            // fires WindowGone and gets mistaken for a crashed agent.
            if !tmux::has_window_or_assume_present(&seen.window, &*runner) {
                notify(
                    &tx,
                    Message::Task(crate::tui::messages::TaskMessage::WindowGone(id, seen)),
                );
            }
        })
    }

    /// Check all task windows with a single `tmux list-windows -a` call,
    /// then send `WindowGone` for any task whose window is absent.
    pub(super) fn exec_batch_check_windows(
        &self,
        windows: Vec<(TaskId, models::WindowSeen)>,
    ) -> tokio::task::JoinHandle<()> {
        let tx = self.msg_tx.clone();
        let runner = self.runner.clone();

        tokio::task::spawn_blocking(move || {
            let live: std::collections::HashSet<String> =
                match tmux::list_all_window_names(&*runner) {
                    Ok(names) => names.into_iter().collect(),
                    Err(_) => return,
                };
            for (id, seen) in windows {
                if !live.contains(seen.window.as_str()) {
                    notify(
                        &tx,
                        Message::Task(crate::tui::messages::TaskMessage::WindowGone(id, seen)),
                    );
                }
            }
        })
    }

    /// `tasks.allium: ClearBuildOutputOfDoneTask`: remove each worktree's build
    /// output on a blocking thread. Best effort: what was removed is logged at
    /// info, what could not be at warn, and the Done transition is untouched.
    pub(super) fn exec_clear_build_output(
        &self,
        worktrees: Vec<(TaskId, String)>,
    ) -> tokio::task::JoinHandle<()> {
        tokio::task::spawn_blocking(move || {
            for (id, worktree) in worktrees {
                let cleared = dispatch::clear_build_output(std::path::Path::new(&worktree));
                for dir in &cleared.removed {
                    tracing::info!(task_id = id.0, dir = %dir.display(), "removed build output");
                }
                for (dir, e) in &cleared.failed {
                    tracing::warn!(
                        task_id = id.0,
                        dir = %dir.display(),
                        "could not remove build output: {e}"
                    );
                }
            }
        })
    }

    /// Ask a repository for its own default branch and hand the answer back to
    /// the base-branch field.
    ///
    /// Implements the read behind `DetectedPrefillNeverOverwritesTyping`
    /// (docs/specs/dispatch.allium). `replacing` rides along so the handler can
    /// tell an untouched prefill from one the user has since typed over.
    ///
    /// Fire-and-forget through `msg_tx`, like `exec_check_window` above, and
    /// that is the whole point rather than a style choice. The command drain
    /// awaits each handler in turn on the event loop, so awaiting the
    /// subprocess here would freeze the board — no frames, no keystrokes —
    /// until `git symbolic-ref` returned, up to `SUBPROCESS_TIMEOUT` on a
    /// repo behind a stalled mount or holding an index lock. It would also
    /// make the guarantee this serves unreachable: the user cannot type
    /// during an await, so the answer could never arrive late enough to be
    /// refused, and the guard would be dead code that tests pass against.
    pub(super) fn exec_detect_default_branch(
        &self,
        repo_path: String,
        replacing: String,
    ) -> tokio::task::JoinHandle<()> {
        let expanded = self.expand_home(&repo_path);
        let tx = self.msg_tx.clone();
        let runner = Arc::clone(&self.runner);

        tokio::task::spawn_blocking(move || {
            let read = expanded
                .map_err(anyhow::Error::msg)
                .and_then(|path| crate::git::detect_default_branch(&path, &*runner));
            let message = match read {
                Ok(branch) => {
                    Message::Input(crate::tui::messages::InputMessage::DefaultBranchDetected {
                        branch,
                        replacing,
                    })
                }
                Err(e) => Message::System(crate::tui::messages::SystemMessage::StatusInfo(
                    format!("{e:#}"),
                )),
            };
            notify(&tx, message);
        })
    }

    /// Records `branch` into `repo_path`'s most-recently-used base_branch
    /// history (see docs/specs/dispatch.allium: rule RecordBaseBranch), then
    /// refreshes `app.board.repo_base_branches` from the DB. Mirrors
    /// `exec_save_repo_path`'s upsert-then-refresh shape.
    pub(super) async fn exec_save_base_branch(
        &self,
        app: &mut App,
        repo_path: String,
        branch: String,
    ) {
        // Keyed like the saved repo path (exec_save_repo_path below).
        let Some(repo_path) = self.expand_home_or_report(app, &repo_path) else {
            return;
        };
        if let Err(e) = self.database.record_base_branch(&repo_path, &branch).await {
            app.update(Message::System(crate::tui::messages::SystemMessage::Error(
                Self::db_error("saving base branch", e),
            )));
        }
        let pairs = self.board_reads.list_all_base_branches().await;
        app.update(Message::BaseBranchesUpdated(
            super::group_base_branches_by_repo(pairs),
        ));
    }

    /// `path` with `~` expanded against this board's home directory.
    fn expand_home(&self, path: &str) -> Result<String, String> {
        models::expand_tilde(path, self.home.to_str())
    }

    /// [`Self::expand_home`], showing a failure on the board.
    #[expect(
        clippy::disallowed_methods,
        reason = "the map_err above shows the error on the board"
    )]
    fn expand_home_or_report(&self, app: &mut App, path: &str) -> Option<String> {
        self.expand_home(path)
            .map_err(|e| {
                app.update(Message::System(crate::tui::messages::SystemMessage::Error(
                    e,
                )))
            })
            .ok()
    }

    pub(super) async fn exec_save_repo_path(&self, app: &mut App, path: String) {
        let Some(path) = self.expand_home_or_report(app, &path) else {
            return;
        };
        if let Err(e) = self.database.save_repo_path(&path).await {
            app.update(Message::System(crate::tui::messages::SystemMessage::Error(
                Self::db_error("saving repo path", e),
            )));
        }
        let paths = self.board_reads.list_repo_paths().await;
        app.update(Message::RepoPathsUpdated(paths));
    }

    /// Reload the whole board on a tokio task, sending the results back as
    /// messages. Returns immediately so the caller's `select!` arm never blocks
    /// on I/O.
    ///
    /// Unguarded, unlike [`Self::exec_refresh_from_db`]: this path is only
    /// reached *after* something already said the board moved (an MCP
    /// notification, or a targeted refresh whose task had vanished), so a
    /// revision check would spend a read answering a question already answered.
    pub(super) fn spawn_refresh_from_db(&self) -> tokio::task::JoinHandle<()> {
        let db = Arc::clone(&self.board_reads);
        let tx = self.msg_tx.clone();
        tokio::spawn(async move {
            TuiRuntime::reload_board(db, tx).await;
        })
    }

    /// Bring the shared-store connection up and keep it up.
    ///
    /// One [`crate::sync::SyncSession`], stepped on the board's own tick
    /// interval. The session owns every decision — whether an attempt is due,
    /// how long the backoff is, whether an identity conflict is fatal — and
    /// this loop owns only the clock, which is why a twenty-minute outage is
    /// testable there without being one here.
    ///
    /// **Stepping on a timer is not polling the store.** Nothing here reads a
    /// row: the step either does nothing (the overwhelmingly common answer once
    /// connected) or makes one connection attempt. Rows arrive on their own, in
    /// [`Self::spawn_row_change_pump`].
    ///
    /// The loop ends on an identity conflict, which `sync.allium`'s
    /// `StopOnAUserIdentityConflict` makes terminal: continuing to step would
    /// be a retry the spec refuses, and the board is told to leave.
    ///
    /// `store` is passed in rather than taken from `self.database`: the session
    /// needs the identity, its credential and the subscription rows, and the
    /// runtime's read handle deliberately does not reach the last two. See
    /// `crate::sync::SyncStore` for why that surface mixes routed and local
    /// methods.
    /// `connector` is built by the caller rather than here, because the write
    /// side needs it too: the `Store`'s reducer caller is built over it at
    /// construction, and a connector created inside this task would be
    /// unreachable from there. One connector, so reads and writes cannot end up
    /// on two sockets to the same store.
    pub(super) fn spawn_shared_store_connection(
        &self,
        mut session: crate::sync::SyncSession,
        store: Arc<dyn crate::sync::SyncStore>,
        settled_identity: Arc<crate::sync::SettledIdentity>,
        reducer_caller: Arc<dyn crate::sync::ReducerCaller>,
        registration: anyhow::Result<()>,
    ) -> tokio::task::JoinHandle<()> {
        let tx = self.msg_tx.clone();
        tokio::spawn(async move {
            let first_registration = registration;
            let mut registration = RegistrationRetry::default();
            registration.record(first_registration, std::time::Instant::now(), &tx);
            let mut ticks = tokio::time::interval(super::TICK_INTERVAL);
            // `Delay`, not the default `Burst`. A connect attempt can run up to
            // CONNECT_TIMEOUT, which leaves ticks owed that `Burst` then fires
            // back to back with no wait — a handful of pointless wake-ups after
            // every slow attempt. The session owns the backoff either way, so
            // this only makes the loop mean what its name says.
            ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            let mut reported = None;
            loop {
                ticks.tick().await;
                let stop = step_shared_store(
                    &mut session,
                    &*store,
                    &settled_identity,
                    &*reducer_caller,
                    &tx,
                    &mut registration,
                    std::time::Instant::now(),
                )
                .await;
                report_connection(&session, &tx, &mut reported);
                if stop {
                    return;
                }
            }
        })
    }

    /// Redraw the board whenever the shared store sends a row.
    ///
    /// **This is what replaces polling.** The tick-driven refresh
    /// ([`Self::exec_refresh_from_db`]) still runs and is still cheap — its
    /// revision guard makes an unchanged tick free — but it is a backstop, not
    /// the mechanism. A teammate's edit reaches this board because the store
    /// pushed it, which is `sync.allium`'s `SubscribedRowsArriveUnasked`, and
    /// the difference an operator sees is between "within five ticks" and "now".
    ///
    /// The loop ends when the last [`crate::sync::SharedRows`] sender is
    /// dropped — that is, when the board is going away. It does not end on a
    /// disconnect: the rows are cleared, this fires once for that clearing, and
    /// the board correctly redraws to empty.
    pub(super) fn spawn_row_change_pump(
        &self,
        rows: Arc<crate::sync::SharedRows>,
    ) -> tokio::task::JoinHandle<()> {
        let reads = Arc::clone(&self.board_reads);
        let tx = self.msg_tx.clone();
        let watermark = Arc::clone(&self.last_change_count);
        let dispatch_host = self.dispatch_host();
        let session_host = self.session_host();
        tokio::spawn(async move {
            let mut changed = rows.changed();
            // Every wake-up reads the WHOLE board rather than applying a delta.
            // The signal deliberately carries no description of what moved (see
            // `SharedRows::changed`), and a reader that reconstructed one would
            // be a second copy of the store's own bookkeeping, free to drift.
            while changed.changed().await.is_ok() {
                let requests = TuiRuntime::reload_board(Arc::clone(&reads), tx.clone()).await;
                // Recorded so the 2s tick's guard sees this work as already
                // done. Without it the tick reads a revision the pump moved but
                // never claimed, and repeats the whole read — a doubled refresh
                // on every single teammate edit.
                let revision = reads.revision().await as i64;
                watermark.store(revision, std::sync::atomic::Ordering::Relaxed);
                // A pushed row may be a dispatch request this host must
                // provision (store-split.allium: HostClaimsDispatch). After the
                // reload, so the App has seen the row open before it is
                // claimed, and from the reload's own read of the rows.
                drop(dispatch_host.serve_rows(&requests).await);
                // The same for a session request this host must rebase or tear
                // down for (store-split.allium: HostClaimsSessionRequest), and
                // for an exit_session row seen failing.
                let sessions = reads.session_requests().await;
                drop(session_host.serve_rows(&sessions).await);
            }
        })
    }

    /// Re-read every table the board draws and send each result as a message.
    ///
    /// **One definition of "the board", deliberately.** There used to be a
    /// narrower twin covering only tasks and epics, justified by "this runs
    /// after a LOCAL write, where a repo path cannot have moved" — which is
    /// exactly the premise a shared store invalidates. Another host can move a
    /// repo path at any moment, including immediately after this board's own
    /// write, so the narrow version would have been the one that got it wrong.
    ///
    /// Getting it wrong is quiet rather than loud: the repo picker simply go on showing whatever they last read, including
    /// across a disconnect that emptied everything else. Two divergent
    /// definitions of "the board" is drift waiting to be paid for, and the
    /// guard against the extra reads already exists one level up, in
    /// `exec_refresh_from_db`'s revision check.
    ///
    /// Answers with the dispatch requests it read, so the row pump serves the
    /// same read rather than reading the rows a second time.
    async fn reload_board(
        db: Arc<dyn crate::store::BoardReads>,
        tx: tokio::sync::mpsc::UnboundedSender<Message>,
    ) -> Vec<crate::models::DispatchRequest> {
        let (messages, requests) = Self::read_board(&*db).await;
        for message in messages {
            notify(&tx, message);
        }
        requests
    }

    /// Read every table the board draws, as the messages that apply them, in
    /// the order they must apply. The one list both refresh paths use
    /// (`reload_board` sends them, `exec_refresh_from_db` applies them), so
    /// the tick backstop cannot read fewer tables than the pump path.
    ///
    /// Also answers with the dispatch requests it read, so a caller can serve
    /// them without reading the rows a second time.
    async fn read_board(
        db: &dyn crate::store::BoardReads,
    ) -> (Vec<Message>, Vec<crate::models::DispatchRequest>) {
        use crate::tui::messages::{EpicMessage, TaskMessage, WorkPackageMessage};
        let (
            (
                tasks,
                unseen,
                bookmarks,
                epics,
                packages,
                links,
                paths,
                pairs,
                wrap_up_defaults,
                requests,
                orchestration,
                unreadable,
            ),
            complete,
        ) = crate::store::read_whole(db, async {
            (
                db.list_all().await,
                db.unseen_task_ids().await,
                db.bookmarked_task_ids().await,
                db.list_epics().await,
                db.list_work_packages().await,
                db.list_work_package_links().await,
                db.list_repo_paths().await,
                db.list_all_base_branches().await,
                db.list_repo_wrap_up_defaults().await,
                // This host's dispatch requests, from the same read as the
                // cards, so DispatchingFeedback follows the row (dispatch.allium).
                db.dispatch_requests().await,
                db.orchestration_board().await,
                db.unreadable_count().await,
            )
        })
        .await;
        let messages = vec![
            Message::System(crate::tui::messages::SystemMessage::BoardRowsComplete(
                complete,
            )),
            Message::Task(TaskMessage::Refresh(tasks)),
            Message::Task(TaskMessage::UnseenRefreshed(unseen)),
            Message::Task(TaskMessage::BookmarksRefreshed(bookmarks)),
            Message::Epic(EpicMessage::Refresh(epics)),
            Message::WorkPackage(WorkPackageMessage::Refresh { packages, links }),
            Message::RepoPathsUpdated(paths),
            Message::BaseBranchesUpdated(super::group_base_branches_by_repo(pairs)),
            Message::RepoWrapUpDefaultsUpdated(wrap_up_defaults),
            Message::Task(TaskMessage::DispatchRequestsRefreshed(requests.clone())),
            Message::Epic(EpicMessage::OrchestrationRefreshed(Box::new(orchestration))),
            Message::System(
                crate::tui::messages::SystemMessage::UnreadableRowsRefreshed(unreadable),
            ),
        ];
        (messages, requests)
    }

    /// Spawn a single-task reload. Sends `TaskMessage::Updated` on success.
    /// Falls back to a full board refresh if the task is gone.
    pub(super) fn spawn_refresh_task(
        &self,
        task_id: crate::models::TaskId,
    ) -> tokio::task::JoinHandle<()> {
        let db = Arc::clone(&self.board_reads);
        let tx = self.msg_tx.clone();
        tokio::spawn(async move {
            match db.get_task(task_id).await {
                Some(task) => {
                    notify(
                        &tx,
                        Message::Task(crate::tui::messages::TaskMessage::Updated(Box::new(task))),
                    );
                }
                None => {
                    TuiRuntime::reload_board(db, tx).await;
                }
            }
        })
    }

    /// Body of [`Self::spawn_refresh_epic`]. Falls back to a full board refresh
    /// if the epic is gone.
    async fn refresh_epic_into(
        db: Arc<dyn crate::store::BoardReads>,
        tx: tokio::sync::mpsc::UnboundedSender<Message>,
        epic_id: crate::models::EpicId,
    ) {
        let Some(epic) = db.get_epic(epic_id).await else {
            TuiRuntime::reload_board(db, tx).await;
            return;
        };
        notify(
            &tx,
            Message::Epic(crate::tui::messages::EpicMessage::Updated(Box::new(epic))),
        );

        let tasks = db.list_tasks_for_epic(epic_id).await;
        for task in tasks {
            notify(
                &tx,
                Message::Task(crate::tui::messages::TaskMessage::Updated(Box::new(task))),
            );
        }
    }

    /// Spawn an epic + its tasks reload. Falls back to full refresh if epic is gone.
    pub(super) fn spawn_refresh_epic(
        &self,
        epic_id: crate::models::EpicId,
    ) -> tokio::task::JoinHandle<()> {
        let db = Arc::clone(&self.board_reads);
        let tx = self.msg_tx.clone();
        tokio::spawn(TuiRuntime::refresh_epic_into(db, tx, epic_id))
    }

    /// Full board refresh on the command-queue path, i.e. inline on the render
    /// thread. See [`Self::spawn_refresh_from_db`] for why the detached twin
    /// has no revision guard and this one does.
    pub(super) async fn exec_refresh_from_db(&self, app: &mut App) -> Vec<Command> {
        // Watermark guard: skip the full DB read when nothing has changed since
        // the last tick-driven refresh. The change counter is the cumulative
        // INSERT/UPDATE/DELETE count on this connection; it advances on every
        // mutation (hook writes, MCP calls, service operations). Comparing it
        // before and after is safe: if writes race with the read we just do one
        // extra refresh on the next tick, which is harmless.
        let current = self.board_reads.revision().await;
        if self.already_refreshed_at(current) {
            return vec![];
        }

        let (messages, _) = Self::read_board(&*self.board_reads).await;
        let mut cmds = Vec::new();
        for message in messages {
            cmds.extend(app.update(message));
        }
        // Snapshot *after* the refresh so the next tick only re-reads when a
        // write has occurred since this point.
        self.record_refreshed_at(self.board_reads.revision().await);
        cmds
    }

    /// Whether the board has already been refreshed at `revision`.
    ///
    fn already_refreshed_at(&self, revision: u64) -> bool {
        match self.last_change_count.load(Ordering::Relaxed) {
            -1 => false,
            last => last as u64 == revision,
        }
    }

    /// Record that the whole board has just been read at `revision`.
    ///
    /// Called by BOTH refresh paths. The tick's guard is only free if the
    /// pump's redraw counts as a refresh — otherwise every pushed row costs two
    /// full board reads instead of one.
    fn record_refreshed_at(&self, revision: u64) {
        self.last_change_count
            .store(revision as i64, Ordering::Relaxed);
    }

    pub(super) async fn exec_delete_repo_path(&self, app: &mut App, path: &str) {
        if let Err(e) = self.database.delete_repo_path(path).await {
            app.update(Message::System(crate::tui::messages::SystemMessage::Error(
                Self::db_error("deleting repo path", e),
            )));
            return;
        }
        let paths = self.board_reads.list_repo_paths().await;
        app.update(Message::RepoPathsUpdated(paths));
    }

    /// Clear a task's `worktree`, `tmux_window` and `host` columns: the DB
    /// half of `CleanupFollowUp::ClearPointerAndRedispatch`, i.e. the write a teardown
    /// earns by *succeeding*, applied from `handle_cleanup_succeeded`.
    ///
    /// `host` clears in the same patch as `worktree`: core/Task's
    /// `HostTracksWorktree` invariant (docs/specs/core.allium) pairs the two
    /// fields, and this is the write that forgets the worktree — see
    /// `RetryFresh` in docs/specs/dispatch.allium, which reaches this path
    /// only on its worktree-released arm.
    pub(super) async fn clear_worktree_pointer(&self, id: TaskId) {
        if let Err(e) = self
            .task_svc
            .update_task(
                crate::service::UpdateTaskParams::for_task(id)
                    .worktree(FieldUpdate::Clear)
                    .tmux_window(crate::service::TmuxWindowUpdate::Clear)
                    .host(FieldUpdate::Clear),
                &models::ChangeActor::Operator,
            )
            .await
        {
            self.send_system_error(format!("Clearing the worktree pointer failed: {e:#}"));
        }
    }

    /// Tear a task's live resources down, then report the outcome so the caller's
    /// follow-up write can depend on it.
    ///
    /// Kills the tmux window, removes the git worktree, deletes the branch
    /// best-effort. This is `TaskTeardown` from the head of the delete section
    /// of `docs/specs/tasks.allium`, and step 2 is unconditional: there is
    /// deliberately no shared-worktree check, because no two tasks can name the
    /// same worktree. The argument is `WorktreeIsNeverShared` in that spec — read
    /// it there before adding a guard here.
    ///
    /// `worktree` is optional because a task can own a window and no worktree
    /// (`TeardownIsOwedWheneverThereIsSomethingToRelease`). Which steps that shape
    /// owes is the primitive's decision; the only branch here is over what a
    /// failure means for the follow-up, and it reads
    /// `TeardownFailure::worktree_left` rather than these arguments.
    ///
    /// The removal shells out to git, so it runs detached — awaiting it here
    /// would stall the command drain (and with it input and rendering) for as
    /// long as git takes. That is why `follow_up` travels *with* the cleanup and
    /// is applied on its completion path: nothing that forgets the worktree path
    /// may run beside a removal that might not have happened
    /// (`WorktreeReleaseIsGated` in docs/specs/tasks.allium).
    ///
    /// Returns the removal's handle. The drain drops it, and so does every
    /// caller: what must follow the removal (RetryFresh's re-dispatch) rides on
    /// the completion message. Tests await it.
    pub(super) fn exec_cleanup(&self, request: CleanupRequest) -> tokio::task::JoinHandle<()> {
        let CleanupRequest {
            id,
            repo_path,
            worktree,
            tmux_window,
            follow_up,
        } = request;
        let tx = self.msg_tx.clone();
        let runner = self.runner.clone();

        tokio::task::spawn_blocking(move || {
            let result = dispatch::teardown_task(
                &repo_path,
                worktree.as_deref(),
                tmux_window.as_ref(),
                &*runner,
            );
            for msg in cleanup_outcome(id, tmux_window.as_ref(), result, follow_up) {
                notify(&tx, Message::Task(msg));
            }
        })
    }

    /// A batch delete's teardowns (`BatchTeardownsAreSerialPerRepo` in
    /// docs/specs/tasks.allium): one blocking job per repo, each running its
    /// repo's teardowns one after another so they do not contend on that
    /// repo's git index lock; distinct repos run in parallel. Nothing waits
    /// on them. Tests await the returned handles.
    pub(super) fn exec_cleanup_queues(
        &self,
        teardowns: Vec<crate::tui::commands::TeardownTarget>,
    ) -> Vec<tokio::task::JoinHandle<()>> {
        let mut by_repo: Vec<(String, Vec<crate::tui::commands::TeardownTarget>)> = Vec::new();
        for t in teardowns {
            let key = repo_queue_key(&t.repo_path);
            match by_repo.iter_mut().find(|(repo, _)| *repo == key) {
                Some((_, queue)) => queue.push(t),
                None => by_repo.push((key, vec![t])),
            }
        }
        by_repo
            .into_iter()
            .map(|(_, queue)| {
                let tx = self.msg_tx.clone();
                let runner = self.runner.clone();
                tokio::task::spawn_blocking(move || {
                    for t in queue {
                        let result = dispatch::teardown_task(
                            &t.repo_path,
                            t.worktree.as_deref(),
                            t.tmux_window.as_ref(),
                            &*runner,
                        );
                        for msg in cleanup_outcome(
                            t.id,
                            t.tmux_window.as_ref(),
                            result,
                            crate::tui::commands::CleanupFollowUp::Nothing,
                        ) {
                            notify(&tx, Message::Task(msg));
                        }
                    }
                })
            })
            .collect()
    }

    pub(super) async fn exec_resume(
        &self,
        id: models::TaskId,
        worktree: Option<String>,
        message: Option<String>,
    ) {
        let tx = self.msg_tx.clone();
        // The session is named after the current agent, so resume needs one.
        let agent_name = match dispatch::current_agent_name(&*self.database, id).await {
            Ok(name) => name,
            Err(e) => {
                notify(
                    &tx,
                    Message::Task(crate::tui::messages::TaskMessage::ResumeFailed {
                        id,
                        error: format!("Resume failed: {e:#}"),
                    }),
                );
                return;
            }
        };
        // Read at resume, not at dispatch: a model changed while the agent was
        // stopped takes effect here (`tasks.allium: SetModel`).
        let Some((model, tag)) = self
            .database
            .get_task(id)
            .await
            .map(|t| (t.launch_model(), t.tag))
        else {
            notify(
                &tx,
                Message::Task(crate::tui::messages::TaskMessage::ResumeFailed {
                    id,
                    error: "Resume failed: the task was not found".to_string(),
                }),
            );
            return;
        };
        let worktree_path = worktree.unwrap_or_default();
        let runner = self.runner.clone();

        tokio::task::spawn_blocking(move || {
            tracing::info!(task_id = id.0, "resuming task");
            match dispatch::resume_agent_with_message(
                id,
                tag,
                &agent_name,
                model,
                &worktree_path,
                message.as_deref(),
                &*runner,
            ) {
                Ok(result) => {
                    notify(
                        &tx,
                        Message::Task(crate::tui::messages::TaskMessage::Resumed {
                            id,
                            tmux_window: result.tmux_window,
                        }),
                    );
                    if result.reattached && message.is_some() {
                        notify(
                            &tx,
                            Message::Task(crate::tui::messages::TaskMessage::ResumeMessageDropped(
                                id,
                            )),
                        );
                    }
                }
                Err(e) => {
                    notify(
                        &tx,
                        Message::Task(crate::tui::messages::TaskMessage::ResumeFailed {
                            id,
                            error: format!("Resume failed: {e:#}"),
                        }),
                    );
                }
            }
        });
    }
}

/// Send the board the connection's state when it differs from `reported`, the
/// state last sent (sync.allium: ConnectionIndicator).
fn report_connection(
    session: &crate::sync::SyncSession,
    tx: &tokio::sync::mpsc::UnboundedSender<Message>,
    reported: &mut Option<crate::tui::StoreConnectionState>,
) {
    let connection = session.connection();
    let state = crate::tui::StoreConnectionState {
        status: store_connection_status(connection.status()),
        last_error: connection.last_error().map(str::to_string),
        attempts: connection.attempts(),
    };
    if reported.as_ref() != Some(&state) {
        *reported = Some(state.clone());
        notify(
            tx,
            Message::System(crate::tui::messages::SystemMessage::StoreConnectionChanged(
                state,
            )),
        );
    }
}

/// The sync layer's connection status as the board draws it.
fn store_connection_status(
    status: crate::sync::ConnectionStatus,
) -> crate::tui::StoreConnectionStatus {
    use crate::sync::ConnectionStatus as S;
    use crate::tui::StoreConnectionStatus as T;
    match status {
        S::Connecting => T::Connecting,
        S::Connected => T::Connected,
        S::Disconnected => T::Disconnected,
        S::Failed => T::Failed,
    }
}

/// This host's registration with the store (`sync.allium:
/// RegisterHostOnConnect`): whether the last attempt failed, and when to ask
/// again, backed off on the reconnect schedule.
#[derive(Default)]
pub(super) struct RegistrationRetry {
    failures: u32,
    /// Set while the last attempt failed.
    due_at: Option<std::time::Instant>,
}

impl RegistrationRetry {
    fn is_due(&self, now: std::time::Instant) -> bool {
        self.due_at.is_some_and(|due| now >= due)
    }

    /// A new connection sends the row anyway, so the backoff starts over.
    fn restart(&mut self) {
        self.failures = 0;
    }

    /// Tell the board how the attempt went: a failure once, when it starts,
    /// and the send that ends it.
    fn record(
        &mut self,
        outcome: anyhow::Result<()>,
        now: std::time::Instant,
        tx: &tokio::sync::mpsc::UnboundedSender<Message>,
    ) {
        let message = match outcome {
            Ok(()) => {
                if std::mem::take(self).due_at.is_none() {
                    return;
                }
                crate::tui::messages::SystemMessage::StatusInfo(
                    "This host is registered with the shared store again.".to_string(),
                )
            }
            Err(e) => {
                self.failures = self.failures.saturating_add(1);
                let due_at = now + crate::sync::connection::backoff(self.failures);
                if self.due_at.replace(due_at).is_some() {
                    return;
                }
                crate::tui::messages::SystemMessage::Error(format!(
                    "This host could not register with the shared store, and is retrying: {e:#}"
                ))
            }
        };
        notify(tx, Message::System(message));
    }
}

/// One tick of the shared-store connection loop. Returns `true` when the loop
/// must end: the store identified this install as somebody else, which is fatal.
/// `registration` carries a registration that failed, asked again while
/// connected once its backoff has passed.
async fn step_shared_store(
    session: &mut crate::sync::SyncSession,
    store: &dyn crate::sync::SyncStore,
    settled_identity: &crate::sync::SettledIdentity,
    reducer_caller: &dyn crate::sync::ReducerCaller,
    tx: &tokio::sync::mpsc::UnboundedSender<Message>,
    registration: &mut RegistrationRetry,
    now: std::time::Instant,
) -> bool {
    match session.step(store, now).await {
        crate::sync::StepOutcome::Conflicted => {
            // The connection already carries the composed message —
            // `identity_conflict_message` wrote it when the event
            // was applied — so this reports it rather than
            // recomposing it from the two identities and risking a
            // second, differently-worded version of the same fatal
            // state.
            let reason = session
                .connection()
                .last_error()
                .unwrap_or("the shared store identified this install as somebody else")
                .to_string();
            // Recorded first, so a write refused before the board has gone
            // quotes the conflict (sync.allium: AWriteWithNoConnectionIsRefused).
            settled_identity.set_last_error(Some(reason.clone()));
            notify(
                tx,
                Message::System(crate::tui::messages::SystemMessage::StoreIdentityConflict(
                    reason,
                )),
            );
            return true;
        }
        step @ (crate::sync::StepOutcome::Connected | crate::sync::StepOutcome::Idle)
            if step == crate::sync::StepOutcome::Connected
                || (registration.is_due(now)
                    && session.connection().status()
                        == crate::sync::ConnectionStatus::Connected) =>
        {
            if step == crate::sync::StepOutcome::Connected {
                registration.restart();
            }
            let outcome = on_store_connected(store, settled_identity, reducer_caller).await;
            registration.record(outcome, now, tx);
        }
        _ => {
            // Publish why the connection is down, so a write made
            // during the outage can say. Cleared by `settle` on the
            // next success, so a refusal never quotes an outage
            // that is over.
            settled_identity.set_last_error(session.connection().last_error().map(str::to_string));
        }
    }
    false
}

/// What [`TuiRuntime::exec_cleanup`] tears down, and what to do once it has.
pub(super) struct CleanupRequest {
    pub(super) id: TaskId,
    pub(super) repo_path: String,
    pub(super) worktree: Option<String>,
    pub(super) tmux_window: Option<TmuxWindow>,
    pub(super) follow_up: crate::tui::commands::CleanupFollowUp,
}

/// The key a batch's teardowns queue on, so one repo never contends on its
/// git index lock from two queues (`BatchTeardownsAreSerialPerRepo` in
/// docs/specs/tasks.allium).
pub(super) fn repo_queue_key(repo_path: &str) -> String {
    match repo_path.trim_end_matches('/') {
        "" => repo_path.to_string(),
        trimmed => trimmed.to_string(),
    }
}

/// The messages a finished [`TuiRuntime::exec_cleanup`] teardown reports, in
/// the order they apply.
fn cleanup_outcome(
    id: TaskId,
    window: Option<&TmuxWindow>,
    result: Result<(), dispatch::TeardownFailure>,
    follow_up: crate::tui::commands::CleanupFollowUp,
) -> Vec<crate::tui::messages::TaskMessage> {
    use crate::tui::messages::TaskMessage;
    let failure = match result {
        Ok(()) => return vec![TaskMessage::CleanupSucceeded { id, follow_up }],
        Err(failure) => failure,
    };
    let Some(worktree) = failure.worktree_left else {
        // Nothing was left on disk, so the gate has nothing to protect
        // and the follow-up still stands — withholding it would strand
        // the row instead. The window that would not close is reported.
        tracing::warn!(
            task_id = id.0,
            "tmux window teardown failed, no worktree to release: {failure}"
        );
        let mut messages: Vec<TaskMessage> = window
            .map(|window| TaskMessage::WindowKillFailed {
                id,
                window: window.clone(),
                error: failure.to_string(),
            })
            .into_iter()
            .collect();
        messages.push(TaskMessage::CleanupSucceeded { id, follow_up });
        return messages;
    };
    let error = format!("{:#}", failure.error);
    // The only durable record of a failed teardown. Without it
    // a leftover worktree cannot be attributed to anything
    // after the fact — see
    // docs/plans/archive/2026-08-11-3897-worktree-cleanup-investigation.md.
    tracing::error!(
        task_id = id.0,
        worktree_path = %worktree,
        %error,
        "worktree cleanup failed, worktree left on disk"
    );
    vec![TaskMessage::CleanupFailed {
        id,
        worktree,
        error,
        follow_up,
    }]
}

#[cfg(test)]
mod step_shared_store_tests {
    use super::{report_connection, step_shared_store, RegistrationRetry};
    use crate::store::{IdentityCredentialStore, Store};
    use crate::sync::memory_caller::MemoryReducerCaller;
    use crate::sync::tests::{accepted, ScriptedConnector};
    use crate::sync::{SettledIdentity, SharedRows, SyncSession};
    use crate::tui::messages::SystemMessage;
    use crate::tui::types::Message;
    use crate::tui::StoreConnectionStatus as ConnectionStatus;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    fn caller() -> MemoryReducerCaller {
        let clock: Arc<dyn crate::clock::Clock> = Arc::new(crate::clock::SystemClock);
        MemoryReducerCaller::new(Arc::new(SharedRows::new()), clock)
    }

    fn drain(rx: &mut tokio::sync::mpsc::UnboundedReceiver<Message>) -> Vec<SystemMessage> {
        let mut out = Vec::new();
        while let Ok(Message::System(m)) = rx.try_recv() {
            out.push(m);
        }
        out
    }

    /// `sync.allium: StopOnAUserIdentityConflict` — the board is told to
    /// leave, with the message naming both identities, and the reason is
    /// recorded so a write refused meanwhile quotes it.
    #[tokio::test]
    async fn a_conflict_tells_the_board_to_leave_and_records_the_reason() {
        let db = Store::open_in_memory().unwrap();
        db.adopt_user_identity_with_credential("user-a", "token-a")
            .await
            .unwrap();
        let connector = ScriptedConnector::new(vec![accepted("user-b", "token-b")]);
        let mut session = SyncSession::open("store.example", connector);
        let identity = SettledIdentity::default();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut reported = None;

        let stop = step_shared_store(
            &mut session,
            &db,
            &identity,
            &caller(),
            &tx,
            &mut RegistrationRetry::default(),
            Instant::now(),
        )
        .await;
        report_connection(&session, &tx, &mut reported);

        assert!(stop, "the loop ends on a conflict");
        let messages = drain(&mut rx);
        let reason = messages
            .iter()
            .find_map(|m| match m {
                SystemMessage::StoreIdentityConflict(r) => Some(r.clone()),
                _ => None,
            })
            .expect("the board is told to leave");
        assert!(
            reason.contains("user-a") && reason.contains("user-b"),
            "{reason}"
        );
        assert!(
            !messages
                .iter()
                .any(|m| matches!(m, SystemMessage::Error(_))),
            "not a dismissible popup"
        );
        assert_eq!(identity.last_error().as_deref(), Some(reason.as_str()));
    }

    /// `sync.allium: RegisterHostOnConnect` — a send that fails is shown
    /// once, retried while connected, and reported once it lands, as a row
    /// this host cannot read is.
    #[tokio::test]
    async fn a_registration_send_that_fails_is_shown_and_retried() {
        use crate::sync::{HostStore, InjectedFault};
        let db = Store::open_in_memory().unwrap();
        db.rename_host("laptop").await.unwrap();
        let connector = ScriptedConnector::new(vec![accepted("user-a", "token-a")]);
        let mut session = SyncSession::open("store.example", connector);
        let identity = SettledIdentity::default();
        let rows = Arc::new(SharedRows::new());
        let clock: Arc<dyn crate::clock::Clock> = Arc::new(crate::clock::SystemClock);
        let caller = MemoryReducerCaller::new(rows.clone(), clock).with_sender("user-a");
        caller.fail_next("register_host", InjectedFault::Unsent);
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut retry = RegistrationRetry::default();
        let start = Instant::now();

        step_shared_store(
            &mut session,
            &db,
            &identity,
            &caller,
            &tx,
            &mut retry,
            start,
        )
        .await;
        let first = drain(&mut rx);
        assert!(
            first
                .iter()
                .any(|m| matches!(m, SystemMessage::Error(e) if e.contains("register"))),
            "{first:?}"
        );
        assert!(
            retry.is_due(start + Duration::from_secs(3600)),
            "still pending"
        );

        step_shared_store(
            &mut session,
            &db,
            &identity,
            &caller,
            &tx,
            &mut retry,
            start + Duration::from_secs(1),
        )
        .await;
        let after = drain(&mut rx);
        assert!(
            after
                .iter()
                .any(|m| matches!(m, SystemMessage::StatusInfo(s) if s.contains("registered"))),
            "{after:?}"
        );
        assert!(
            !retry.is_due(start + Duration::from_secs(3600)),
            "nothing pending"
        );
        let (host_id, _) = db.ensure_host_identity().await.unwrap();
        assert_eq!(rows.host_owner(&host_id).as_deref(), Some("user-a"));
    }

    /// `sync.allium: RegisterHostOnConnect` — a row this host cannot read is
    /// shown once, retried while connected, and reported once it is sent.
    #[tokio::test]
    async fn a_registration_this_host_cannot_build_is_shown_and_retried() {
        use crate::sync::HostStore;
        // A fresh in-memory store has no host label yet.
        let db = Store::open_in_memory().unwrap();
        let connector = ScriptedConnector::new(vec![accepted("user-a", "token-a")]);
        let mut session = SyncSession::open("store.example", connector);
        let identity = SettledIdentity::default();
        let rows = Arc::new(SharedRows::new());
        let clock: Arc<dyn crate::clock::Clock> = Arc::new(crate::clock::SystemClock);
        let caller = MemoryReducerCaller::new(rows.clone(), clock).with_sender("user-a");
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut retry = RegistrationRetry::default();
        let start = Instant::now();

        step_shared_store(
            &mut session,
            &db,
            &identity,
            &caller,
            &tx,
            &mut retry,
            start,
        )
        .await;
        let first = drain(&mut rx);
        assert!(
            first
                .iter()
                .any(|m| matches!(m, SystemMessage::Error(e) if e.contains("label"))),
            "{first:?}"
        );
        assert!(
            retry.is_due(start + Duration::from_secs(3600)),
            "still pending"
        );

        step_shared_store(
            &mut session,
            &db,
            &identity,
            &caller,
            &tx,
            &mut retry,
            start + Duration::from_millis(500),
        )
        .await;
        assert!(drain(&mut rx).is_empty(), "the error is shown once");

        db.rename_host("laptop").await.unwrap();
        step_shared_store(
            &mut session,
            &db,
            &identity,
            &caller,
            &tx,
            &mut retry,
            start + Duration::from_millis(900),
        )
        .await;
        let (host_id, _) = db.ensure_host_identity().await.unwrap();
        assert_eq!(
            rows.host_owner(&host_id),
            None,
            "not asked again before the backoff"
        );
        step_shared_store(
            &mut session,
            &db,
            &identity,
            &caller,
            &tx,
            &mut retry,
            start + Duration::from_secs(1),
        )
        .await;
        let after = drain(&mut rx);
        assert!(
            after
                .iter()
                .any(|m| matches!(m, SystemMessage::StatusInfo(s) if s.contains("registered"))),
            "{after:?}"
        );
        assert!(
            !retry.is_due(start + Duration::from_secs(3600)),
            "nothing pending"
        );
        let (host_id, _) = db.ensure_host_identity().await.unwrap();
        assert_eq!(rows.host_owner(&host_id).as_deref(), Some("user-a"));
    }

    /// `sync.allium: RegisterHostOnConnect` — a registration that keeps
    /// failing is asked again on the reconnect backoff schedule, each wait
    /// double the last, not on every tick.
    #[tokio::test]
    async fn a_registration_that_keeps_failing_is_asked_again_less_often() {
        use crate::sync::HostStore;
        let db = Store::open_in_memory().unwrap();
        let connector = ScriptedConnector::new(vec![accepted("user-a", "token-a")]);
        let mut session = SyncSession::open("store.example", connector);
        let identity = SettledIdentity::default();
        let rows = Arc::new(SharedRows::new());
        let clock: Arc<dyn crate::clock::Clock> = Arc::new(crate::clock::SystemClock);
        let caller = MemoryReducerCaller::new(rows.clone(), clock).with_sender("user-a");
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut retry = RegistrationRetry::default();
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);

        // No label: fails at 0, asked again at 1s (fails), next due at 3s.
        for ms in [0, 1_000] {
            step_shared_store(
                &mut session,
                &db,
                &identity,
                &caller,
                &tx,
                &mut retry,
                at(ms),
            )
            .await;
        }
        db.rename_host("laptop").await.unwrap();
        let (host_id, _) = db.ensure_host_identity().await.unwrap();
        step_shared_store(
            &mut session,
            &db,
            &identity,
            &caller,
            &tx,
            &mut retry,
            at(2_900),
        )
        .await;
        assert_eq!(
            rows.host_owner(&host_id),
            None,
            "the second wait is two seconds"
        );
        step_shared_store(
            &mut session,
            &db,
            &identity,
            &caller,
            &tx,
            &mut retry,
            at(3_000),
        )
        .await;
        assert_eq!(rows.host_owner(&host_id).as_deref(), Some("user-a"));
        assert!(
            !retry.is_due(start + Duration::from_secs(3600)),
            "nothing pending"
        );
    }

    /// `sync.allium: RegisterHostOnConnect` — a new connection sends the row
    /// at once and starts the backoff over, rather than carrying on with the
    /// longer wait the last connection had reached.
    #[tokio::test]
    async fn a_new_connection_starts_the_registration_backoff_over() {
        use crate::sync::HostStore;
        let db = Store::open_in_memory().unwrap();
        let connector = ScriptedConnector::new(vec![
            accepted("user-a", "token-a"),
            accepted("user-a", "token-a"),
        ]);
        let mut session = SyncSession::open("store.example", connector.clone());
        let identity = SettledIdentity::default();
        let rows = Arc::new(SharedRows::new());
        let clock: Arc<dyn crate::clock::Clock> = Arc::new(crate::clock::SystemClock);
        let caller = MemoryReducerCaller::new(rows.clone(), clock).with_sender("user-a");
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut retry = RegistrationRetry::default();
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        macro_rules! step {
            ($ms:expr) => {
                step_shared_store(
                    &mut session,
                    &db,
                    &identity,
                    &caller,
                    &tx,
                    &mut retry,
                    at($ms),
                )
                .await
            };
        }

        // No label: two failures, so the next wait would be two seconds.
        step!(0);
        step!(1_000);
        connector.drop_the_socket("lid closed");
        step!(1_500);
        // The reconnect is due one second after the drop.
        step!(2_500);
        step!(2_500);
        db.rename_host("laptop").await.unwrap();
        let (host_id, _) = db.ensure_host_identity().await.unwrap();
        assert_eq!(
            rows.host_owner(&host_id),
            None,
            "the reconnect's send failed"
        );
        step!(3_500);
        assert_eq!(
            rows.host_owner(&host_id).as_deref(),
            Some("user-a"),
            "one second after the reconnect's failure, not four"
        );
    }

    /// `sync.allium: ConnectionIndicator` — the board hears each state once,
    /// and a drop reaches it with its reason and attempt count.
    #[tokio::test]
    async fn the_board_hears_each_connection_state_once() {
        let db = Store::open_in_memory().unwrap();
        let connector = ScriptedConnector::new(vec![accepted("user-a", "token-a")]);
        let mut session = SyncSession::open("store.example", connector);
        let identity = SettledIdentity::default();
        let caller = caller();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut reported = None;

        step_shared_store(
            &mut session,
            &db,
            &identity,
            &caller,
            &tx,
            &mut RegistrationRetry::default(),
            Instant::now(),
        )
        .await;
        report_connection(&session, &tx, &mut reported);
        let first = drain(&mut rx);
        assert!(
            first.iter().any(|m| matches!(
                m,
                SystemMessage::StoreConnectionChanged(s) if s.status == ConnectionStatus::Connected
            )),
            "{first:?}"
        );

        step_shared_store(
            &mut session,
            &db,
            &identity,
            &caller,
            &tx,
            &mut RegistrationRetry::default(),
            Instant::now(),
        )
        .await;
        report_connection(&session, &tx, &mut reported);
        assert!(
            drain(&mut rx).is_empty(),
            "an unchanged state is not re-sent"
        );

        session.report_drop("connection reset", std::time::Instant::now());
        step_shared_store(
            &mut session,
            &db,
            &identity,
            &caller,
            &tx,
            &mut RegistrationRetry::default(),
            Instant::now(),
        )
        .await;
        report_connection(&session, &tx, &mut reported);
        let after = drain(&mut rx);
        let state = after
            .iter()
            .find_map(|m| match m {
                SystemMessage::StoreConnectionChanged(s) => Some(s.clone()),
                _ => None,
            })
            .expect("the drop is reported");
        assert_eq!(state.status, ConnectionStatus::Disconnected);
        assert_eq!(state.last_error.as_deref(), Some("connection reset"));
        assert_eq!(state.attempts, 1);
    }
}
