use anyhow::Result;

use crate::models::{
    Agent, ArchivedTask, ChangeActor, EpicId, FeedItem, NotificationWrite, StopOutcome, SubStatus,
    SubagentDrain, Task, TaskId, TaskStatus, UserPromptOutcome,
};
use crate::sync::{decode, encode, ReducerOutcome};

use super::super::{
    CreateTaskRequest, DeleteBlocker, DeleteCheck, FeedIngestOutcome, Store, TaskCrud, TaskPatch,
};

#[async_trait::async_trait]
impl super::super::TaskRead for Store {
    async fn get_task(&self, id: TaskId) -> Result<Option<Task>, crate::store::RowsIncomplete> {
        self.rows.find_task(id)
    }

    async fn task_exists(&self, id: TaskId) -> bool {
        self.rows.has_task(id)
    }

    async fn get_undecodable_task_reason(&self, id: TaskId) -> Option<String> {
        self.rows.undecodable_task_reason(id)
    }

    async fn unreadable_rows(&self) -> Vec<crate::models::UnreadableRow> {
        self.rows.unreadable_rows()
    }

    async fn unreadable_count(&self) -> usize {
        self.rows.unreadable_count()
    }

    async fn unreadable_reason(&self, kind: &str, key: &str) -> Option<String> {
        self.rows.unreadable_reason(kind, key)
    }

    async fn list_agent_tasks(&self) -> (Vec<Task>, Vec<Task>) {
        self.rows.agent_tasks()
    }

    async fn list_all(&self) -> Vec<Task> {
        self.rows.tasks()
    }

    async fn find_task_by_plan(&self, plan: &str) -> Option<Task> {
        self.rows.task_by_plan(plan)
    }

    async fn archived_task(&self, id: TaskId) -> Result<Option<ArchivedTask>> {
        let row = self.caller.read_archived_task(id).await?;
        Ok(row.as_ref().map(decode::archived_task).transpose()?)
    }

    async fn archived_tasks(
        &self,
        epic_id: Option<EpicId>,
        repo_paths: &[String],
    ) -> Result<Vec<ArchivedTask>> {
        let rows = self
            .caller
            .list_archived_tasks(epic_id, repo_paths.to_vec())
            .await?;
        // Already newest archived first (`archived_tasks_for`).
        Ok(rows
            .iter()
            .map(decode::archived_task)
            .collect::<std::result::Result<Vec<_>, _>>()?)
    }

    async fn bookmarked_task_ids(&self) -> Vec<TaskId> {
        self.rows.bookmarked_task_ids()
    }

    async fn ready_task_ids(&self) -> Vec<TaskId> {
        self.rows.ready_task_ids()
    }

    async fn ready_mark(&self, id: TaskId) -> Result<Option<crate::models::ReadyMark>> {
        let Some(row) = self.rows.ready_mark(id) else {
            return Ok(None);
        };
        decode::ready_mark(&row)
            .map(Some)
            .map_err(|e| super::unreadable("the ready mark of task", id.0, &e))
    }
}

#[async_trait::async_trait]
impl super::super::AgentRead for Store {
    async fn list_agents(&self) -> Vec<Agent> {
        self.rows.agents()
    }

    async fn current_agent(&self, task: TaskId) -> Option<Agent> {
        self.rows.current_agent(task)
    }
}

#[async_trait::async_trait]
impl TaskCrud for Store {
    async fn check_deletable(
        &self,
        task_ids: &[TaskId],
        epic_ids: &[EpicId],
    ) -> Result<DeleteCheck> {
        let answer = self
            .caller
            .check_deletable(task_ids.to_vec(), epic_ids.to_vec())
            .await?;
        Ok(DeleteCheck {
            blockers: answer
                .blockers
                .into_iter()
                .map(|b| DeleteBlocker {
                    epic: (b.epic_id != 0).then_some(EpicId(b.epic_id)),
                    task_id: TaskId(b.task_id),
                    title: b.title,
                    status: b.status,
                })
                .collect(),
            refusal: answer.refusal,
        })
    }

    async fn create_task(&self, req: CreateTaskRequest<'_>, actor: &ChangeActor) -> Result<TaskId> {
        // EVERY CREATE NEEDS A SETTLED IDENTITY NOW, not only an epic-less
        // one — `sync.allium: CreatesRequireASettledIdentity`. An epic-less
        // task still needs it for `owner` (`core.allium:
        // OwnerTracksUserBoardTask`); a task landing in an epic needs it for
        // `created_by`, which survives epic membership and is how
        // the `own_tasks` view finds this task
        // regardless of which epic it lands in.
        let identity = self
            .require_identity("there is no name to stamp on a new task; it was not created")
            .await?;
        let owner = if req.epic_id.is_none() {
            identity.as_str()
        } else {
            ""
        };
        let row = encode::create_task_row(&req, owner, &identity, &self.now());
        self.caller.create_task(row, actor.as_store()).await
    }

    async fn create_task_signalled(
        &self,
        req: CreateTaskRequest<'_>,
        actor: &ChangeActor,
    ) -> Result<TaskId> {
        let identity = self
            .require_identity("there is no name to stamp on a new task; it was not created")
            .await?;
        let owner = if req.epic_id.is_none() {
            identity.as_str()
        } else {
            ""
        };
        let row = encode::create_task_row(&req, owner, &identity, &self.now());
        self.caller
            .create_task_signalled(row, actor.as_store())
            .await
    }

    /// tasks.allium: `DeleteTask`. A feed task's delete retires its
    /// `external_id` under its `nearest_feed_epic` (core/Epic) in the same
    /// reducer transaction as the row delete — a cycle landing between the two
    /// would otherwise re-insert. A second delete of an already-retired id
    /// (core/RetiredFeedItem: `UniqueRetiredFeedItemPerFeed`) is a no-op on
    /// the record rather than a failed delete. A manual task (no
    /// `external_id`) or one under no feed epic in its chain retires nothing —
    /// there is no cycle to suppress.
    async fn delete_task(&self, id: TaskId) -> Result<()> {
        self.caller.delete_task(id).await?.applied()
    }

    async fn mark_task_seen(&self, id: TaskId) -> Result<()> {
        let Some(identity) = self.identity.user().await? else {
            return Ok(());
        };
        self.caller.mark_task_seen(identity, id).await?.applied()
    }

    async fn set_bookmark(&self, id: TaskId, bookmarked: bool) -> Result<()> {
        let Some(identity) = self.identity.user().await? else {
            return Err(crate::sync::writes::StoreRefusal(
                "this board does not know who you are yet; try again once it has connected".into(),
            )
            .into());
        };
        self.caller
            .set_bookmark(identity, id, bookmarked)
            .await?
            .applied()
    }

    async fn mark_task_ready(
        &self,
        id: TaskId,
        marked_by: crate::models::ReadyMarker,
        agent_name: Option<&str>,
    ) -> Result<()> {
        self.caller
            .mark_task_ready(
                id,
                marked_by.as_str().to_string(),
                agent_name.unwrap_or_default().to_string(),
            )
            .await?
            .applied()
    }

    async fn clear_ready_mark(&self, id: TaskId, actor: &ChangeActor) -> Result<()> {
        self.caller
            .clear_ready_mark(id, actor.as_store())
            .await?
            .applied()
    }

    /// tasks.allium: `BatchDelete`'s atomic counterpart to `delete_task`/
    /// `delete_epic` looped per item — one reducer call over both domains,
    /// which is where the joint guard runs. See
    /// `spacetime/module/src/tasks_epics.rs::batch_delete`'s doc comment.
    async fn batch_delete(&self, task_ids: &[TaskId], epic_ids: &[EpicId]) -> Result<()> {
        let task_ids = task_ids.to_vec();
        let epic_ids = epic_ids.to_vec();
        self.caller
            .batch_delete(task_ids, epic_ids)
            .await?
            .applied()
    }

    async fn patch_task(
        &self,
        id: TaskId,
        patch: &TaskPatch<'_>,
        actor: &ChangeActor,
    ) -> Result<()> {
        if !patch.has_changes() {
            return Ok(());
        }
        // Whether the sub-status is legal for the status is the store's to say
        // (`patch_task`'s check), not this client's: a second copy here was a
        // validator free to disagree with the real one. An empty patch is
        // answered above because it is about the argument, and a round trip to
        // be told so is a round trip for nothing. Every check that needs to see
        // other rows is the store's — see
        // `sync.allium: StoreRejectsAnInvalidMutation`.
        self.caller
            .patch_task(id, encode::task_patch(patch), actor.as_store())
            .await?
            .applied()
    }

    async fn update_task(
        &self,
        id: TaskId,
        epic: Option<Option<EpicId>>,
        patch: &TaskPatch<'_>,
        bookmarked: Option<bool>,
        actor: &ChangeActor,
    ) -> Result<()> {
        // The person is needed only for a bookmark; one without an identity is
        // refused before the fields are sent, as `set_bookmark` refuses it.
        let subscriber =
            match bookmarked {
                Some(_) => match self.identity.user().await? {
                    Some(identity) => identity,
                    None => return Err(crate::sync::writes::StoreRefusal(
                        "this board does not know who you are yet; try again once it has connected"
                            .into(),
                    )
                    .into()),
                },
                None => String::new(),
            };
        let owner = match epic {
            Some(target) => self.owner_for_epic_move(target).await?,
            None => String::new(),
        };
        self.caller
            .update_task(
                id,
                epic,
                owner,
                self.host.clone(),
                encode::task_patch(patch),
                subscriber,
                bookmarked,
                actor.as_store(),
            )
            .await?
            .applied()
    }

    async fn ingest_feed(
        &self,
        epic_id: EpicId,
        items: &[FeedItem],
        repo_paths: &[String],
        base_branches: &[String],
        additive: bool,
    ) -> Result<FeedIngestOutcome> {
        self.ingest_feed_inner(epic_id, items, repo_paths, base_branches, additive)
            .await
    }

    /// `Applied`/`Refused` map straight onto `true`/`false` via
    /// [`ReducerOutcome::won`] — no read-back needed.
    async fn mark_pr_learnings_gate_shown(&self, id: TaskId) -> Result<bool> {
        Ok(self
            .caller
            .mark_pr_learnings_gate_shown(id, self.clock.now())
            .await?
            .won())
    }

    // -- Agent session state ---------------------------------------------------
    //
    // `docs/specs/agent-health.allium` is the reference. `started_at`/
    // `last_pre_tool_use_at`/`last_notification_at`/`stop_pending_at` are all
    // EVENT times — this connection's `now`, the instant the hook fired — not
    // the store's `updated_at`.

    async fn subagent_start(
        &self,
        id: TaskId,
        agent_id: &str,
        session_id: &str,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<i64> {
        self.caller
            .subagent_start(id, agent_id.to_string(), session_id.to_string(), now)
            .await
    }

    async fn subagent_stop(
        &self,
        id: TaskId,
        agent_id: &str,
        session_id: &str,
    ) -> Result<SubagentDrain> {
        let prior_running = self.prior_status_was(id, TaskStatus::Running);
        let read = self
            .caller
            .subagent_stop(id, agent_id.to_string(), session_id.to_string())
            .await?;
        Ok(Self::drain_outcome(prior_running, read))
    }

    async fn subagent_clear(&self, id: TaskId) -> Result<SubagentDrain> {
        let prior_running = self.prior_status_was(id, TaskStatus::Running);
        let read = self.caller.subagent_clear(id).await?;
        Ok(Self::drain_outcome(prior_running, read))
    }

    async fn subagent_clear_and_void_pending_stop(&self, id: TaskId) -> Result<()> {
        self.caller
            .subagent_clear_and_void_pending_stop(id)
            .await?
            .applied()
    }

    /// `Refused` reads as `NoOp` (the task was not `Running`); once accepted,
    /// `Flipped` and `Deferred` are unambiguous from the row the module reads
    /// back — see `try_record_stop`'s own doc comment in the module for why.
    async fn try_record_stop(
        &self,
        id: TaskId,
        now: chrono::DateTime<chrono::Utc>,
        background: crate::models::BackgroundWork,
    ) -> Result<StopOutcome> {
        Ok(
            match self.caller.try_record_stop(id, now, background).await? {
                None => StopOutcome::NoOp,
                Some(true) => StopOutcome::Flipped,
                Some(false) => StopOutcome::Deferred,
            },
        )
    }

    async fn expire_background_wait(&self, id: TaskId) -> Result<()> {
        self.caller.expire_background_wait(id).await?.applied()
    }

    async fn mark_agent_crashed(
        &self,
        id: TaskId,
        seen: &crate::models::WindowSeen,
        actor: &ChangeActor,
    ) -> Result<bool> {
        let answer = self
            .caller
            .mark_agent_crashed(id, seen.clone(), actor.as_store())
            .await?;
        Ok(window_gone_applied(answer, id, "crash"))
    }

    async fn release_agent_window(
        &self,
        id: TaskId,
        seen: &crate::models::WindowSeen,
        actor: &ChangeActor,
    ) -> Result<bool> {
        let answer = self
            .caller
            .release_agent_window(id, seen.clone(), actor.as_store())
            .await?;
        Ok(window_gone_applied(answer, id, "window release"))
    }

    async fn record_pre_tool_use(
        &self,
        id: TaskId,
        sub_status: SubStatus,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<()> {
        self.caller
            .record_pre_tool_use(id, sub_status, now)
            .await?
            .applied()
    }

    async fn record_notification(
        &self,
        id: TaskId,
        write: NotificationWrite,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<()> {
        // Ignore never reaches the store, which saves a round trip for the
        // commonest kind (`auth_success`).
        if write == NotificationWrite::Ignore {
            return Ok(());
        }
        self.caller
            .record_notification(id, write, now)
            .await?
            .applied()
    }

    async fn record_session_state(&self, id: TaskId, busy: bool) -> Result<()> {
        self.caller.record_session_state(id, busy).await?.applied()
    }

    /// Resumed vs. Refreshed is NOT decodable from the row the module writes
    /// — both write the identical field set (`status = running`, `sub_status
    /// = active`, `last_pre_tool_use_at`). Classified instead from a PRE-read
    /// (was the task in `Review` just before this call — the same kind of
    /// read [`Store::prior_status_was`] does for the drain methods, just
    /// testing the other status) taken before the call; advisory only,
    /// because the reducer decides `resumed` from its own unambiguous view
    /// and recalculates the epic itself when it is true.
    async fn record_user_prompt_submit(
        &self,
        id: TaskId,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<UserPromptOutcome> {
        let prior_review = self.prior_status_was(id, TaskStatus::Review);
        // Both timestamps are the SAME event time: the store side uses the
        // millis format for both, since parsing tolerates the extra precision
        // either way.
        match self.caller.record_user_prompt_submit(id, now, now).await? {
            ReducerOutcome::Refused(_) => Ok(UserPromptOutcome::NoOp),
            ReducerOutcome::Applied(_) => Ok(if prior_review {
                UserPromptOutcome::Resumed
            } else {
                UserPromptOutcome::Refreshed
            }),
        }
    }

    async fn batch_patch_sub_status(
        &self,
        updates: &[(TaskId, SubStatus)],
        actor: &ChangeActor,
    ) -> Result<()> {
        if updates.is_empty() {
            return Ok(());
        }
        self.caller
            .batch_patch_sub_status(updates.to_vec(), actor.as_store())
            .await?
            .applied()
    }
}

#[async_trait::async_trait]
impl super::super::PollOwnershipStore for Store {
    /// `core.allium: PollOwner`. Fills an absent row; claims as this host.
    async fn claim_poll_owner(&self, target: crate::models::PollScopeId) -> Result<()> {
        self.caller
            .claim_poll_owner(target, self.host.clone())
            .await?
            .applied()
    }

    /// Unconditionally reassigns an existing row to this host.
    async fn override_poll_owner(&self, target: crate::models::PollScopeId) -> Result<()> {
        self.caller
            .override_poll_owner(target, self.host.clone())
            .await?
            .applied()
    }
}

/// Whether the store applied a window-gone write. A refusal a stale board
/// copy earns is silent; any other leaves a warning, since the task would
/// stay on a dead window with nothing else saying why
/// (`agent-health.allium: DetectCrashedAgent`).
fn window_gone_applied(answer: ReducerOutcome, id: TaskId, write: &str) -> bool {
    match answer {
        ReducerOutcome::Applied(_) => true,
        ReducerOutcome::Refused(why) => {
            if !dispatch_spacetime_module::is_stale_window_gone_refusal(&why) {
                tracing::warn!(
                    task_id = id.0,
                    write,
                    reason = %why,
                    "the shared store refused a window-gone write"
                );
            }
            false
        }
    }
}
