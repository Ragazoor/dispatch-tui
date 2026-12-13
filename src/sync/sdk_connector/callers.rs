//! [`SdkReducerCaller`]: every reducer call, over the live connection.

use anyhow::anyhow;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use spacetimedb_sdk::Table as _;
use std::sync::Arc;

use super::answer::{awaiting_answer, fire};
use super::outcome::{
    current_live_subagents, flag_or_refused, generated_id, held_task, is_review, matches_create,
    matches_created_epic, matches_created_learning, matches_created_work_package, outcome_of,
    outcome_with_ids, subagent_drain_read_back, value_or_bail,
};
use super::SpacetimeSdkConnector;
use crate::models::{
    DispatchRequestId, EpicId, FeedRequestId, LearningId, LearningVerdict, NotificationWrite,
    PollScopeId, RetrievalSource, SessionRequestId, SubStatus, TaskId, WorkPackageId,
    WorkPackageItem,
};
use crate::spacetime::bindings;
use crate::spacetime::bindings::{
    adopt_repo_path as _, answer_waiting_item as _, apply_learning_verdicts as _,
    archive_stale_learnings as _, batch_delete as _, batch_patch_sub_status as _,
    board_orchestrator_resolve_item as _, board_orchestrator_turn_completed as _,
    board_resolve_down_item as _, board_restart_orchestrator as _,
    board_switch_orchestrator_off as _, board_switch_orchestrator_on as _, change_epic_note as _,
    change_orchestrator_settings as _, check_deletable as _, claim_dispatch_request as _,
    claim_feed_request as _, claim_poll_owner as _, claim_session_request as _,
    clear_ready_mark as _, clear_setting as _, close_task as _, create_epic as _,
    create_learning as _, create_task as _, create_task_signalled as _, create_work_package as _,
    create_work_package_with_links as _, delete_epic as _, delete_learning as _,
    delete_repo_path as _, delete_task as _, delete_work_package as _, edit_epic as _,
    end_board_orchestrator_session as _, end_orchestrator_session as _,
    ensure_board_orchestrator as _, ensure_managed_epics as _, ensure_orchestrator as _,
    expire_background_wait as _, fail_interrupted_dispatch_requests as _,
    fail_interrupted_session_requests as _, flatten_epic as _, ingest_feed as _,
    link_work_package_item as _, list_archived_tasks as _, mark_agent_crashed as _,
    mark_learnings_sorted as _, mark_pr_learnings_gate_shown as _, mark_task_ready as _,
    mark_task_seen as _, open_board_orchestrator as _, orchestrator_close_task as _,
    orchestrator_request_dispatch as _, orchestrator_turn_completed as _, override_poll_owner as _,
    own_usage_summary as _, pass_on_waiting_item as _, patch_epic as _, patch_learning as _,
    patch_task as _, patch_work_package as _, raise_board_orchestrator_down_item as _,
    raise_board_orchestrator_item as _, raise_orchestrator_down_item as _, raise_waiting_item as _,
    read_archived_task as _, record_base_branch as _, record_learning_retrieval as _,
    record_notification as _, record_orchestrator_answer as _, record_orchestrator_summary as _,
    record_orchestrator_trouble as _, record_pre_tool_use as _, record_session_state as _,
    record_usage_event as _, record_user_prompt_submit as _, register_host as _, regroup_epic as _,
    release_agent_window as _, remove_epic_note as _, report_dispatch_failed as _,
    report_dispatch_provisioned as _, report_feed_request_done as _,
    report_feed_request_failed as _, report_pr_status as _, report_pr_unreadable as _,
    report_session_request_done as _, report_session_request_failed as _, request_dispatch as _,
    request_exit_session as _, request_feed_refresh as _, request_wrap_up as _,
    resolve_waiting_item as _, restart_orchestrator as _, save_repo_path as _, save_setting as _,
    set_bookmark as _, set_default_wrap_up_mode as _, set_display_name as _,
    set_epic_group_by_repo as _, set_managed_feed_settings as _, set_task_epic as _,
    set_verify_command as _, start_board_orchestrator_session as _,
    start_orchestrator_session as _, subagent_clear as _,
    subagent_clear_and_void_pending_stop as _, subagent_start as _, subagent_stop as _,
    subscribe_to_epic as _, switch_orchestrator_off as _, switch_orchestrator_on as _,
    triage_wait_ran_out as _, try_record_stop as _, unlink_work_package_item as _,
    unsubscribe_from_epic as _, update_epic as _, update_task as _,
    update_work_package_with_links as _, write_epic_note as _, DbConnection,
    OwnEpicsTableAccess as _, OwnPackagesTableAccess as _, OwnTasksTableAccess as _,
    VisibleDispatchRequestsTableAccess as _, VisibleEpicNotesTableAccess as _,
    VisibleLearningsTableAccess as _, VisibleSessionRequestsTableAccess as _,
    VisibleWaitingItemsTableAccess as _,
};
use crate::sync::encode;
use crate::sync::writes::{DrainReadBack, NotConnected, ReducerCaller, ReducerOutcome};
use crate::sync::SettledIdentity;

/// [`ReducerCaller`] over this connector's live connection.
///
/// Spec: `docs/specs/sync.allium`'s `BoardWritesThroughTheStore`.
///
/// Holds the connector rather than a connection, because the connection is
/// replaced on every reconnect and a caller that captured one would go on
/// talking to a socket that is closed. Every call reads the current one, and
/// finding none, or one whose subscription has not applied yet, is the
/// refusal `AWriteWithNoConnectionIsRefused` demands.
pub struct SdkReducerCaller {
    connector: Arc<SpacetimeSdkConnector>,
    /// Where the session publishes why the connection is down.
    ///
    /// Read only when there is no connection, to make the refusal name the
    /// outage rather than merely report one — `sync.allium`'s
    /// `AWriteWithNoConnectionIsRefused` carries `connection.last_error`, and
    /// the session that owns it is deliberately not reachable from the
    /// transport.
    status: Arc<SettledIdentity>,
}

impl SdkReducerCaller {
    pub fn new(connector: Arc<SpacetimeSdkConnector>, status: Arc<SettledIdentity>) -> Self {
        Self { connector, status }
    }

    /// The live connection, or the refusal.
    ///
    /// ONE PLACE, so no call site can spell "the store is down" differently —
    /// the operator reads this string, and `EveryFailureNamesItself` says it
    /// has to be actionable.
    fn connection(&self) -> anyhow::Result<Arc<DbConnection>> {
        let refusal = match self.connector.current_and_seeded() {
            Some((connection, true)) => return Ok(connection),
            Some((_, false)) => NOT_CONNECTED.to_string(),
            None => match self.status.last_error() {
                Some(why) => format!(
                    "the shared store is unreachable ({why}), so the change was not made \
                     and nothing was queued"
                ),
                // Before the first connection has failed there is nothing to
                // quote, and inventing a cause would be worse than saying only
                // what is certain.
                None => NOT_CONNECTED.to_string(),
            },
        };
        Err(anyhow::Error::new(NotConnected(refusal)))
    }
}

const NOT_CONNECTED: &str =
    "the shared store is not connected, so the change was not made and nothing was queued";

/// One reducer call whose only answer is "did it work?".
///
/// Written as a macro because the body is identical fifteen times over and the
/// only things that vary are the reducer's name and its arguments. Spelled out
/// fifteen times it would be fifteen chances to forget the callback.
macro_rules! answered_call {
    ($self:ident, $what:expr, $reducer:ident ( $($arg:expr),* $(,)? )) => {{
        let connection = $self.connection()?;
        awaiting_answer($what, move |tx| {
            connection
                .reducers
                .$reducer($($arg,)* move |_, result| {
                    fire(tx, outcome_of(result));
                })
        })
        .await
    }};
}

/// A create-shaped reducer call: send it, then read the generated id back off
/// the transaction by matching the row this board just sent.
///
/// The sibling of [`answered_call!`] for the calls whose answer is an id. What
/// varies is the reducer, the table to search and the predicate that picks
/// out the caller's own row; everything else — the callback, the read-back
/// and the refusal text of [`generated_id`] — is written once here.
macro_rules! created_call {
    ($self:ident, $what:expr, $label:expr, $reducer:ident ( $($arg:expr),* $(,)? ), $table:ident, |$row:ident| $pred:expr) => {{
        let connection = $self.connection()?;
        let answer = awaiting_answer($what, move |tx| {
            connection
                .reducers
                .$reducer($($arg,)* move |ctx, result| {
                    fire(
                        tx,
                        outcome_with_ids(result, || {
                            ctx.db
                                .$table()
                                .iter()
                                .filter(|$row| $pred)
                                .map(|$row| $row.id)
                                .collect()
                        }),
                    );
                })
        })
        .await?;
        generated_id(answer, $label)
    }};
}

/// The wire form of the items a work-package call names.
fn item_refs(items: &[WorkPackageItem]) -> Vec<bindings::WorkPackageItemRef> {
    items
        .iter()
        .map(|i| bindings::WorkPackageItemRef {
            kind: i.kind().to_string(),
            item_id: i.raw_id(),
        })
        .collect()
}

#[async_trait]
impl ReducerCaller for SdkReducerCaller {
    /// Create a task and read its generated id back off the transaction.
    ///
    /// # How a reducer answers, given that it cannot
    ///
    /// The callback runs with a view of the database AFTER this transaction, so
    /// the row is there — the problem is saying which one it is. The row is
    /// matched on the fields this board just sent: the title, the repo, the
    /// owner, the epic, the creator and the creation instant, which is this
    /// board's clock to the millisecond. The highest matching id is taken.
    ///
    /// **The tie is real and it is benign.** Two identical creates from the
    /// same board inside one millisecond produce two indistinguishable rows,
    /// and this returns the later one's id. Both were genuinely created and
    /// both are the caller's; returning either returns a task the caller just
    /// made. What it cannot do is return somebody else's row, because the
    /// creator and the creation instant are ours.
    async fn create_task(&self, row: bindings::Task, actor: String) -> anyhow::Result<TaskId> {
        let wanted = row.clone();
        created_call!(
            self,
            "the new task",
            "task",
            create_task_then(row, actor),
            own_tasks,
            |t| matches_create(t, &wanted)
        )
        .map(TaskId)
    }

    /// [`Self::create_task`] through the signalling reducer, matched the same
    /// way.
    async fn create_task_signalled(
        &self,
        row: bindings::Task,
        actor: String,
    ) -> anyhow::Result<TaskId> {
        let wanted = row.clone();
        created_call!(
            self,
            "the new task",
            "task",
            create_task_signalled_then(row, actor),
            own_tasks,
            |t| matches_create(t, &wanted)
        )
        .map(TaskId)
    }

    async fn set_display_name(&self, name: String) -> anyhow::Result<ReducerOutcome> {
        answered_call!(self, "the display name change", set_display_name_then(name))
    }

    async fn mark_task_seen(
        &self,
        subscriber: String,
        task_id: TaskId,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "marking the task seen",
            mark_task_seen_then(subscriber, task_id.0)
        )
    }

    async fn set_bookmark(
        &self,
        subscriber: String,
        task_id: TaskId,
        bookmarked: bool,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "setting the bookmark",
            set_bookmark_then(subscriber, task_id.0, bookmarked)
        )
    }

    async fn switch_orchestrator_on(
        &self,
        epic: EpicId,
        host: String,
        start_rule: Option<String>,
        max_parallel: Option<i64>,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "switching the orchestrator on",
            switch_orchestrator_on_then(epic.0, host, start_rule, max_parallel)
        )
    }

    async fn change_orchestrator_settings(
        &self,
        epic: EpicId,
        host: String,
        start_rule: Option<String>,
        max_parallel: Option<i64>,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the orchestrator settings",
            change_orchestrator_settings_then(epic.0, host, start_rule, max_parallel)
        )
    }

    async fn switch_orchestrator_off(
        &self,
        epic: EpicId,
        host: String,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "switching the orchestrator off",
            switch_orchestrator_off_then(epic.0, host)
        )
    }

    async fn mark_task_ready(
        &self,
        task: TaskId,
        marked_by: String,
        agent_name: String,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the ready mark",
            mark_task_ready_then(task.0, marked_by, agent_name)
        )
    }

    async fn clear_ready_mark(
        &self,
        task: TaskId,
        actor: String,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "clearing the ready mark",
            clear_ready_mark_then(task.0, actor)
        )
    }

    async fn ensure_orchestrator(
        &self,
        epic: EpicId,
        host: String,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the orchestrator row",
            ensure_orchestrator_then(epic.0, host)
        )
    }

    async fn ensure_board_orchestrator(&self, host: String) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the board orchestrator row",
            ensure_board_orchestrator_then(host)
        )
    }

    async fn start_board_orchestrator_session(
        &self,
        host: String,
        resumed: bool,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "starting the board orchestrator's session",
            start_board_orchestrator_session_then(host, resumed)
        )
    }

    async fn end_board_orchestrator_session(
        &self,
        host: String,
        died: bool,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "ending the board orchestrator's session",
            end_board_orchestrator_session_then(host, died)
        )
    }

    async fn open_board_orchestrator(&self, host: String) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "opening the board orchestrator",
            open_board_orchestrator_then(host)
        )
    }

    async fn board_orchestrator_turn_completed(
        &self,
        name: String,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the board orchestrator's turn",
            board_orchestrator_turn_completed_then(name)
        )
    }

    async fn raise_board_orchestrator_down_item(
        &self,
        host: String,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the down board orchestrator's item",
            raise_board_orchestrator_down_item_then(host)
        )
    }

    /// The new item's id is read back: the newest open own item of `host`
    /// about the same thing.
    async fn raise_board_orchestrator_item(
        &self,
        host: String,
        about: String,
        tried: String,
        options: Vec<crate::models::ItemOption>,
    ) -> anyhow::Result<ReducerOutcome> {
        let connection = self.connection()?;
        let wanted = about.trim().to_string();
        let here = host.clone();
        let options = encode::item_options(options);
        awaiting_answer("the board orchestrator's item", move |tx| {
            connection.reducers.raise_board_orchestrator_item_then(
                host,
                about,
                tried,
                options,
                move |ctx, result| {
                    fire(
                        tx,
                        outcome_with_ids(result, || {
                            ctx.db
                                .visible_waiting_items()
                                .iter()
                                .filter(|i| {
                                    i.epic_id == 0
                                        && i.host == here
                                        && i.about == wanted
                                        && i.resolved_at.is_empty()
                                })
                                .map(|i| i.id)
                                .max()
                                .into_iter()
                                .collect()
                        }),
                    );
                },
            )
        })
        .await
    }

    async fn pass_on_waiting_item(
        &self,
        id: i64,
        host: String,
        reason: String,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "passing the item on",
            pass_on_waiting_item_then(id, host, reason)
        )
    }

    async fn board_orchestrator_resolve_item(
        &self,
        id: i64,
        host: String,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "resolving the board orchestrator's item",
            board_orchestrator_resolve_item_then(id, host)
        )
    }

    async fn triage_wait_ran_out(&self, id: i64, host: String) -> anyhow::Result<ReducerOutcome> {
        answered_call!(self, "the triage wait", triage_wait_ran_out_then(id, host))
    }

    async fn board_switch_orchestrator_on(
        &self,
        epic_id: i64,
        host: String,
        reason: String,
        limit_full: bool,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the board orchestrator's switch-on",
            board_switch_orchestrator_on_then(epic_id, host, reason, limit_full)
        )
    }

    async fn board_switch_orchestrator_off(
        &self,
        epic_id: i64,
        host: String,
        restructure: bool,
        reason: String,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the board orchestrator's switch-off",
            board_switch_orchestrator_off_then(epic_id, host, restructure, reason)
        )
    }

    async fn board_restart_orchestrator(
        &self,
        id: i64,
        host: String,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the board orchestrator's restart",
            board_restart_orchestrator_then(id, host)
        )
    }

    async fn board_resolve_down_item(
        &self,
        id: i64,
        host: String,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the board orchestrator's resolve of the keeps-dying item",
            board_resolve_down_item_then(id, host)
        )
    }

    async fn start_orchestrator_session(
        &self,
        id: i64,
        host: String,
        resumed: bool,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "starting the orchestrator's session",
            start_orchestrator_session_then(id, host, resumed)
        )
    }

    /// The request's id is read back as [`Self::request_dispatch`] reads it.
    async fn orchestrator_request_dispatch(
        &self,
        task: TaskId,
        requester: String,
        name: String,
        reason: String,
    ) -> anyhow::Result<ReducerOutcome> {
        let connection = self.connection()?;
        let host = requester.clone();
        awaiting_answer("the orchestrator's dispatch request", move |tx| {
            connection.reducers.orchestrator_request_dispatch_then(
                task.0,
                requester,
                name,
                reason,
                move |ctx, result| {
                    fire(
                        tx,
                        outcome_with_ids(result, || {
                            ctx.db
                                .visible_dispatch_requests()
                                .iter()
                                .filter(|r| {
                                    r.task_id == task.0 && r.host == host && r.state == "requested"
                                })
                                .map(|r| r.id)
                                .max()
                                .into_iter()
                                .collect()
                        }),
                    );
                },
            )
        })
        .await
    }

    async fn record_orchestrator_answer(
        &self,
        name: String,
        task: TaskId,
        question: String,
        answer: String,
        reason: String,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the orchestrator's answer",
            record_orchestrator_answer_then(name, task.0, question, answer, reason)
        )
    }

    async fn record_orchestrator_trouble(
        &self,
        name: String,
        task: TaskId,
        trouble: String,
        text: String,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the orchestrator's trouble action",
            record_orchestrator_trouble_then(name, task.0, trouble, text)
        )
    }

    async fn record_orchestrator_summary(
        &self,
        name: String,
        text: String,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the orchestrator's summary",
            record_orchestrator_summary_then(name, text)
        )
    }

    /// The new item's id is read back: the newest open item of this
    /// orchestrator's epic about the same thing.
    async fn raise_waiting_item(
        &self,
        name: String,
        task: i64,
        about: String,
        tried: String,
        options: Vec<crate::models::ItemOption>,
    ) -> anyhow::Result<ReducerOutcome> {
        let connection = self.connection()?;
        let wanted = about.trim().to_string();
        let options = encode::item_options(options);
        awaiting_answer("the waiting item", move |tx| {
            connection.reducers.raise_waiting_item_then(
                name,
                task,
                about,
                tried,
                options,
                move |ctx, result| {
                    fire(
                        tx,
                        outcome_with_ids(result, || {
                            ctx.db
                                .visible_waiting_items()
                                .iter()
                                .filter(|i| {
                                    i.task_id == task
                                        && i.about == wanted
                                        && i.resolved_at.is_empty()
                                })
                                .map(|i| i.id)
                                .max()
                                .into_iter()
                                .collect()
                        }),
                    );
                },
            )
        })
        .await
    }

    async fn raise_orchestrator_down_item(
        &self,
        id: i64,
        host: String,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the down orchestrator's item",
            raise_orchestrator_down_item_then(id, host)
        )
    }

    async fn answer_waiting_item(
        &self,
        id: i64,
        option: i64,
        text: String,
        answered_by: String,
        answer_rule: String,
        host: String,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "answering the item",
            answer_waiting_item_then(id, option, text, answered_by, answer_rule, host)
        )
    }

    async fn resolve_waiting_item(&self, id: i64) -> anyhow::Result<ReducerOutcome> {
        answered_call!(self, "resolving the item", resolve_waiting_item_then(id))
    }

    /// The new note's id is read back: the newest note with this text.
    async fn write_epic_note(&self, name: String, text: String) -> anyhow::Result<ReducerOutcome> {
        let connection = self.connection()?;
        let wanted = text.trim().to_string();
        awaiting_answer("the epic note", move |tx| {
            connection
                .reducers
                .write_epic_note_then(name, text, move |ctx, result| {
                    fire(
                        tx,
                        outcome_with_ids(result, || {
                            ctx.db
                                .visible_epic_notes()
                                .iter()
                                .filter(|n| n.text == wanted)
                                .map(|n| n.id)
                                .max()
                                .into_iter()
                                .collect()
                        }),
                    );
                })
        })
        .await
    }

    async fn change_epic_note(
        &self,
        name: String,
        id: i64,
        text: Option<String>,
        done: Option<bool>,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the note change",
            change_epic_note_then(name, id, text, done)
        )
    }

    async fn remove_epic_note(&self, name: String, id: i64) -> anyhow::Result<ReducerOutcome> {
        answered_call!(self, "the note removal", remove_epic_note_then(name, id))
    }

    async fn end_orchestrator_session(
        &self,
        id: i64,
        host: String,
        died: bool,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "ending the orchestrator's session",
            end_orchestrator_session_then(id, host, died)
        )
    }

    async fn orchestrator_turn_completed(&self, name: String) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the orchestrator's turn",
            orchestrator_turn_completed_then(name)
        )
    }

    async fn restart_orchestrator(&self, id: i64, host: String) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "restarting the orchestrator",
            restart_orchestrator_then(id, host)
        )
    }

    async fn patch_task(
        &self,
        id: TaskId,
        patch: bindings::TaskPatch,
        actor: String,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(self, "the task change", patch_task_then(id.0, patch, actor))
    }

    async fn update_task(
        &self,
        id: TaskId,
        epic_id: Option<Option<EpicId>>,
        owner: String,
        host: String,
        patch: bindings::TaskPatch,
        subscriber: String,
        bookmarked: Option<bool>,
        actor: String,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the task update",
            update_task_then(
                id.0,
                epic_id.map(encode::epic_ref),
                owner,
                host,
                patch,
                subscriber,
                bookmarked,
                actor
            )
        )
    }

    async fn delete_task(&self, id: TaskId) -> anyhow::Result<ReducerOutcome> {
        answered_call!(self, "the task deletion", delete_task_then(id.0))
    }

    async fn set_task_epic(
        &self,
        id: TaskId,
        epic_id: Option<EpicId>,
        owner: String,
        actor: String,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the epic move",
            set_task_epic_then(id.0, encode::epic_ref(epic_id), owner, actor)
        )
    }

    /// The epic twin of [`Self::create_task`], matched the same way.
    async fn create_epic(&self, row: bindings::Epic) -> anyhow::Result<EpicId> {
        let wanted = row.clone();
        created_call!(
            self,
            "the new epic",
            "epic",
            create_epic_then(row),
            own_epics,
            |e| matches_created_epic(e, &wanted)
        )
        .map(EpicId)
    }

    async fn patch_epic(
        &self,
        id: EpicId,
        patch: bindings::EpicPatch,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(self, "the epic change", patch_epic_then(id.0, patch))
    }

    async fn update_epic(
        &self,
        id: EpicId,
        patch: bindings::EpicPatch,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(self, "the epic update", update_epic_then(id.0, patch))
    }

    async fn delete_epic(&self, id: EpicId) -> anyhow::Result<ReducerOutcome> {
        answered_call!(self, "the epic deletion", delete_epic_then(id.0))
    }

    async fn batch_delete(
        &self,
        task_ids: Vec<TaskId>,
        epic_ids: Vec<EpicId>,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the batch delete",
            batch_delete_then(
                task_ids.into_iter().map(|id| id.0).collect(),
                epic_ids.into_iter().map(|id| id.0).collect()
            )
        )
    }

    async fn regroup_epic(&self, root: EpicId) -> anyhow::Result<ReducerOutcome> {
        answered_call!(self, "the epic regrouping", regroup_epic_then(root.0))
    }

    async fn flatten_epic(&self, root: EpicId) -> anyhow::Result<ReducerOutcome> {
        answered_call!(self, "the epic flattening", flatten_epic_then(root.0))
    }

    async fn set_epic_group_by_repo(
        &self,
        id: EpicId,
        group_by_repo: bool,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "setting group-by-repo",
            set_epic_group_by_repo_then(id.0, group_by_repo)
        )
    }

    async fn edit_epic(
        &self,
        id: EpicId,
        patch: bindings::EpicPatch,
        group_by_repo: Option<bool>,
        switch: Option<bindings::SwitchChange>,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the epic edit",
            edit_epic_then(id.0, patch, group_by_repo, switch)
        )
    }

    async fn save_repo_path(
        &self,
        path: String,
        last_used: DateTime<Utc>,
        host: String,
        github_path: String,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the repo path",
            save_repo_path_then(path, encode::stamp(last_used), host, github_path)
        )
    }

    async fn adopt_repo_path(&self, path: String, host: String) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the repo path adoption",
            adopt_repo_path_then(path, host)
        )
    }

    async fn delete_repo_path(&self, path: String, host: String) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the repo path removal",
            delete_repo_path_then(path, host)
        )
    }

    async fn set_verify_command(
        &self,
        path: String,
        host: String,
        command: String,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the verify command",
            set_verify_command_then(path, host, command)
        )
    }

    async fn set_default_wrap_up_mode(
        &self,
        path: String,
        host: String,
        mode: String,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the default wrap-up mode",
            set_default_wrap_up_mode_then(path, host, mode)
        )
    }

    async fn record_base_branch(
        &self,
        repo_path: String,
        branch: String,
        last_used: DateTime<Utc>,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the base branch",
            record_base_branch_then(repo_path, branch, encode::stamp(last_used))
        )
    }

    async fn subscribe_to_epic(
        &self,
        subscriber: String,
        epic_id: EpicId,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the subscription",
            subscribe_to_epic_then(subscriber, epic_id.0)
        )
    }

    async fn unsubscribe_from_epic(
        &self,
        subscriber: String,
        epic_id: EpicId,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the unsubscribe",
            unsubscribe_from_epic_then(subscriber, epic_id.0)
        )
    }

    async fn save_setting(
        &self,
        host: String,
        key: String,
        value: String,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(self, "the setting", save_setting_then(host, key, value))
    }

    async fn clear_setting(&self, host: String, key: String) -> anyhow::Result<ReducerOutcome> {
        answered_call!(self, "the setting clear", clear_setting_then(host, key))
    }

    async fn set_managed_feed_settings(
        &self,
        host: String,
        writes: Vec<bindings::SettingWrite>,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the managed-feed settings",
            set_managed_feed_settings_then(host, writes)
        )
    }

    // -- Learnings and retrievals (Phase 10, task #4914) ----------------------

    /// Create a learning and read its generated id back off the transaction —
    /// the same mechanism [`Self::create_task`] uses, matched on content
    /// instead of on identity because a learning is not owned by anyone.
    async fn create_learning(&self, row: bindings::Learning) -> anyhow::Result<LearningId> {
        let wanted = row.clone();
        created_call!(
            self,
            "the new learning",
            "learning",
            create_learning_then(row),
            visible_learnings,
            |l| matches_created_learning(l, &wanted)
        )
        .map(LearningId)
    }

    async fn patch_learning(
        &self,
        id: LearningId,
        patch: bindings::LearningPatch,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the learning change",
            patch_learning_then(id.0, patch)
        )
    }

    async fn delete_learning(&self, id: LearningId) -> anyhow::Result<ReducerOutcome> {
        answered_call!(self, "the learning deletion", delete_learning_then(id.0))
    }

    async fn record_learning_retrieval(
        &self,
        task_id: TaskId,
        learning_id: LearningId,
        source: RetrievalSource,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the learning retrieval",
            record_learning_retrieval_then(task_id.0, learning_id.0, source.as_str().to_string())
        )
    }

    async fn apply_learning_verdicts(
        &self,
        task_id: TaskId,
        verdicts: Vec<(LearningId, LearningVerdict)>,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the learning verdicts",
            apply_learning_verdicts_then(task_id.0, encode::verdict_inputs(&verdicts))
        )
    }

    async fn archive_stale_learnings(
        &self,
        cutoff: DateTime<Utc>,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the stale-learning sweep",
            archive_stale_learnings_then(encode::stamp(cutoff))
        )
    }

    async fn mark_learnings_sorted(&self, ids: Vec<LearningId>) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the sorted mark",
            mark_learnings_sorted_then(ids.into_iter().map(|id| id.0).collect())
        )
    }

    // -- Usage events (Phase 11, task #4915) ---------------------------------

    async fn record_usage_event(
        &self,
        row: bindings::UsageEvent,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(self, "the usage event", record_usage_event_then(row))
    }

    async fn own_usage_summary(
        &self,
        category: Option<String>,
        actor: Option<String>,
        since: Option<String>,
        limit: i64,
    ) -> anyhow::Result<Vec<bindings::UsageSummaryRow>> {
        let connection = self.connection()?;
        let answer = awaiting_answer("the usage query", move |tx| {
            connection.procedures.own_usage_summary_then(
                category,
                actor,
                since,
                limit,
                move |_, result| {
                    fire(tx, result);
                },
            );
            Ok(())
        })
        .await?;
        answer.map_err(|why| anyhow!("the shared store could not answer the usage query: {why}"))
    }

    async fn check_deletable(
        &self,
        task_ids: Vec<TaskId>,
        epic_ids: Vec<EpicId>,
    ) -> anyhow::Result<bindings::DeleteCheck> {
        let connection = self.connection()?;
        let task_ids: Vec<i64> = task_ids.into_iter().map(|id| id.0).collect();
        let epic_ids: Vec<i64> = epic_ids.into_iter().map(|id| id.0).collect();
        let answer = awaiting_answer("the delete check", move |tx| {
            connection
                .procedures
                .check_deletable_then(task_ids, epic_ids, move |_, result| {
                    fire(tx, result);
                });
            Ok(())
        })
        .await?;
        answer.map_err(|why| anyhow!("the shared store could not answer the delete check: {why}"))
    }

    async fn read_archived_task(
        &self,
        id: TaskId,
    ) -> anyhow::Result<Option<bindings::ArchivedTask>> {
        let connection = self.connection()?;
        let answer = awaiting_answer("the archived task read", move |tx| {
            connection
                .procedures
                .read_archived_task_then(id.0, move |_, result| {
                    fire(tx, result);
                });
            Ok(())
        })
        .await?;
        answer.map_err(|why| anyhow!("the shared store could not read the archived task: {why}"))
    }

    async fn list_archived_tasks(
        &self,
        epic_id: Option<EpicId>,
        repo_paths: Vec<String>,
    ) -> anyhow::Result<Vec<bindings::ArchivedTask>> {
        let connection = self.connection()?;
        let epic_id = epic_id.map_or(0, |e| e.0);
        let answer = awaiting_answer("the archived task listing", move |tx| {
            connection.procedures.list_archived_tasks_then(
                epic_id,
                repo_paths,
                move |_, result| {
                    fire(tx, result);
                },
            );
            Ok(())
        })
        .await?;
        answer.map_err(|why| anyhow!("the shared store could not list archived tasks: {why}"))
    }

    // -- Agent session state (Phase 6b) --------------------------------------
    //
    // Every method below acts on a row whose id is already known — never a
    // generated one — so its answer is a read of THAT row by primary key,
    // inside the `_then` callback, whose view is "after this transaction" the
    // same way `create_task`'s is. No subscription-widening question arises:
    // a task with a live hook firing against it is one this board is already
    // running, hence already subscribed.
    //
    // Six of these answer with a bespoke type (`i64`, `DrainReadBack`,
    // `Option<bool>`) rather than `ReducerOutcome`'s `Vec<i64>`, because each
    // has a genuine fact to read back and a positional slot is exactly the
    // kind of thing a transposed index compiles cleanly through. None of them
    // has an application-level refusal that `ReducerOutcome::Refused` needs
    // to carry EXCEPT `try_record_stop`, whose `None` plays that role
    // directly. The other five never refuse (they mirror SQL paths with no
    // `requires` guard at all), so an `InternalError` from the SDK is folded
    // into a genuine `anyhow::Error` here rather than into "nothing
    // happened" — unlike [`outcome_of`]'s fold, which is correct for every
    // reducer that DOES have an ordinary refusal to answer with.

    /// `live_subagents` after the write. Never refuses: starting a subagent has no precondition.
    async fn subagent_start(
        &self,
        task_id: TaskId,
        agent_id: String,
        session_id: String,
        started_at: DateTime<Utc>,
    ) -> anyhow::Result<i64> {
        let connection = self.connection()?;
        let (task_id, started_at) = (task_id.0, encode::subagent_started_at(started_at));
        awaiting_answer("the subagent start", move |tx| {
            connection.reducers.subagent_start_then(
                task_id,
                agent_id,
                session_id,
                started_at,
                move |ctx, result| {
                    fire(
                        tx,
                        value_or_bail(result, "the subagent start", || {
                            current_live_subagents(ctx, task_id)
                        }),
                    );
                },
            )
        })
        .await?
    }

    /// The live subagent count and whether the row is now in `review`, after
    /// the write. Never refuses: an unrecognised
    /// `agent_id` is a no-op rather than an error.
    async fn subagent_stop(
        &self,
        task_id: TaskId,
        agent_id: String,
        session_id: String,
    ) -> anyhow::Result<DrainReadBack> {
        let connection = self.connection()?;
        let task_id = task_id.0;
        awaiting_answer("the subagent stop", move |tx| {
            connection.reducers.subagent_stop_then(
                task_id,
                agent_id,
                session_id,
                move |ctx, result| {
                    fire(
                        tx,
                        value_or_bail(result, "the subagent stop", || {
                            subagent_drain_read_back(ctx, task_id)
                        }),
                    );
                },
            )
        })
        .await?
    }

    /// Same shape as [`Self::subagent_stop`].
    async fn subagent_clear(&self, task_id: TaskId) -> anyhow::Result<DrainReadBack> {
        let connection = self.connection()?;
        let task_id = task_id.0;
        awaiting_answer("the subagent clear", move |tx| {
            connection
                .reducers
                .subagent_clear_then(task_id, move |ctx, result| {
                    fire(
                        tx,
                        value_or_bail(result, "the subagent clear", || {
                            subagent_drain_read_back(ctx, task_id)
                        }),
                    );
                })
        })
        .await?
    }

    async fn subagent_clear_and_void_pending_stop(
        &self,
        task_id: TaskId,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the subagent clear",
            subagent_clear_and_void_pending_stop_then(task_id.0)
        )
    }

    /// `None` when the task was not `Running` (this task's refusal, and the
    /// ONE agent-session-state method here with an application-level "no").
    /// Otherwise `Some(is_review)` — `true` if the row is now in `review`,
    /// `false` if it deferred instead. See `try_record_stop`'s doc comment in
    /// the module for why refusing the precondition is what makes this
    /// unambiguous.
    async fn try_record_stop(
        &self,
        id: TaskId,
        stop_pending_at: DateTime<Utc>,
        background: crate::models::BackgroundWork,
    ) -> anyhow::Result<Option<bool>> {
        let connection = self.connection()?;
        let (id, stop_pending_at) = (id.0, encode::stamp(stop_pending_at));
        let background = encode::background_work(background);
        awaiting_answer("the stop", move |tx| {
            connection.reducers.try_record_stop_then(
                id,
                stop_pending_at,
                background,
                move |ctx, result| {
                    fire(
                        tx,
                        flag_or_refused(result, "the stop", || {
                            held_task(&ctx.db, id).is_some_and(|t| is_review(&t.status))
                        }),
                    );
                },
            )
        })
        .await?
    }

    async fn expire_background_wait(&self, id: TaskId) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the background wait",
            expire_background_wait_then(id.0)
        )
    }

    async fn mark_agent_crashed(
        &self,
        id: TaskId,
        seen: crate::models::WindowSeen,
        actor: String,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the crash",
            mark_agent_crashed_then(id.0, seen.window.to_string(), seen.launch, actor)
        )
    }

    async fn release_agent_window(
        &self,
        id: TaskId,
        seen: crate::models::WindowSeen,
        actor: String,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the window release",
            release_agent_window_then(id.0, seen.window.to_string(), seen.launch, actor)
        )
    }

    async fn record_pre_tool_use(
        &self,
        id: TaskId,
        sub_status: SubStatus,
        at: DateTime<Utc>,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the activity stamp",
            record_pre_tool_use_then(id.0, sub_status.as_str().to_string(), encode::stamp(at))
        )
    }

    async fn record_notification(
        &self,
        id: TaskId,
        mode: NotificationWrite,
        at: DateTime<Utc>,
    ) -> anyhow::Result<ReducerOutcome> {
        let Some(mode) = encode::notification_mode(mode) else {
            return Ok(ReducerOutcome::Applied(vec![]));
        };
        answered_call!(
            self,
            "the notification",
            record_notification_then(id.0, mode.to_string(), encode::stamp(at))
        )
    }

    async fn record_session_state(&self, id: TaskId, busy: bool) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the session state",
            record_session_state_then(id.0, busy)
        )
    }

    /// Plain applied/refused — `Resumed` vs. `Refreshed` is not decodable
    /// here at all (both write the identical row); the `Store` classifies
    /// it from a pre-read instead. See its own doc comment.
    async fn record_user_prompt_submit(
        &self,
        id: TaskId,
        activity_at: DateTime<Utc>,
        prompt_at: DateTime<Utc>,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the prompt",
            record_user_prompt_submit_then(
                id.0,
                encode::stamp(activity_at),
                encode::stamp(prompt_at)
            )
        )
    }

    async fn mark_pr_learnings_gate_shown(
        &self,
        id: TaskId,
        at: DateTime<Utc>,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the PR learnings gate",
            mark_pr_learnings_gate_shown_then(id.0, encode::stamp(at))
        )
    }

    // -- Feed ingestion (Phase 6c) --------------------------------------------
    //
    // Plain applied-or-refused calls: which rows a stale-delete removed is
    // decoded in the `Store`, from its own pre-read, not here — see this
    // task's plan doc, decision 1.

    async fn ingest_feed(
        &self,
        epic_id: EpicId,
        items: Vec<bindings::FeedIngestItem>,
        additive: bool,
        created_by: String,
        host: String,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the feed ingest",
            ingest_feed_then(epic_id.0, items, additive, created_by, host)
        )
    }

    async fn request_feed_refresh(
        &self,
        epic: EpicId,
        host: String,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the feed refresh request",
            request_feed_refresh_then(epic.0, host)
        )
    }

    async fn claim_feed_request(
        &self,
        id: FeedRequestId,
        host: String,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the feed request claim",
            claim_feed_request_then(id.0, host)
        )
    }

    async fn report_feed_request_done(
        &self,
        id: FeedRequestId,
        reporter: String,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the feed request done report",
            report_feed_request_done_then(id.0, reporter)
        )
    }

    async fn report_feed_request_failed(
        &self,
        id: FeedRequestId,
        reporter: String,
        reason: String,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the feed request failure report",
            report_feed_request_failed_then(id.0, reporter, reason)
        )
    }

    async fn ensure_managed_epics(
        &self,
        reviews_command: String,
        reviews_interval_secs: i64,
        cve_command: String,
        cve_interval_secs: i64,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the managed-epic provisioning",
            ensure_managed_epics_then(
                reviews_command,
                reviews_interval_secs,
                cve_command,
                cve_interval_secs
            )
        )
    }

    // -- Work packages -----------------------------------------------------------

    /// The work-package twin of [`Self::create_epic`], matched on the fields
    /// this board chose, its creator and creation instant included.
    async fn create_work_package(
        &self,
        row: bindings::WorkPackage,
    ) -> anyhow::Result<WorkPackageId> {
        let wanted = row.clone();
        created_call!(
            self,
            "the new work package",
            "work package",
            create_work_package_then(row),
            own_packages,
            |p| matches_created_work_package(p, &wanted)
        )
        .map(WorkPackageId)
    }

    async fn create_work_package_with_links(
        &self,
        row: bindings::WorkPackage,
        links: Vec<WorkPackageItem>,
    ) -> anyhow::Result<WorkPackageId> {
        let wanted = row.clone();
        created_call!(
            self,
            "the new work package",
            "work package",
            create_work_package_with_links_then(row, item_refs(&links)),
            own_packages,
            |p| matches_created_work_package(p, &wanted)
        )
        .map(WorkPackageId)
    }

    async fn update_work_package_with_links(
        &self,
        id: WorkPackageId,
        patch: bindings::WorkPackagePatch,
        unlink: Vec<WorkPackageItem>,
        link: Vec<WorkPackageItem>,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the work package change",
            update_work_package_with_links_then(id.0, patch, item_refs(&unlink), item_refs(&link))
        )
    }

    async fn patch_work_package(
        &self,
        id: WorkPackageId,
        patch: bindings::WorkPackagePatch,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the work package change",
            patch_work_package_then(id.0, patch)
        )
    }

    async fn delete_work_package(&self, id: WorkPackageId) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the work package deletion",
            delete_work_package_then(id.0)
        )
    }

    async fn link_work_package_item(
        &self,
        id: WorkPackageId,
        item: WorkPackageItem,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the work package link",
            link_work_package_item_then(id.0, item.kind().to_string(), item.raw_id())
        )
    }

    async fn unlink_work_package_item(
        &self,
        id: WorkPackageId,
        item: WorkPackageItem,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the work package unlink",
            unlink_work_package_item_then(id.0, item.kind().to_string(), item.raw_id())
        )
    }

    async fn claim_poll_owner(
        &self,
        target: PollScopeId,
        host: String,
    ) -> anyhow::Result<ReducerOutcome> {
        let (scope, scope_id) = target.wire();
        answered_call!(
            self,
            "the poll claim",
            claim_poll_owner_then(scope.to_string(), scope_id, host)
        )
    }

    async fn override_poll_owner(
        &self,
        target: PollScopeId,
        host: String,
    ) -> anyhow::Result<ReducerOutcome> {
        let (scope, scope_id) = target.wire();
        answered_call!(
            self,
            "the poll override",
            override_poll_owner_then(scope.to_string(), scope_id, host)
        )
    }

    // -- Stragglers ------------------------------------------------------------

    async fn batch_patch_sub_status(
        &self,
        updates: Vec<(TaskId, SubStatus)>,
        actor: String,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the sub-status batch",
            batch_patch_sub_status_then(encode::sub_status_updates(&updates), actor)
        )
    }

    // -- Host registry (Phase 6c) -----------------------------------------------

    async fn register_host(
        &self,
        id: String,
        label: String,
        owner: String,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the host registration",
            register_host_then(id, label, owner)
        )
    }

    /// The request's id is read back off the transaction: the open row this
    /// call just wrote for `task` on `requester`'s host. At most one can be
    /// open per task (`OneOpenDispatchRequestPerTask`), so the match is
    /// exact; the subscription delivers it because a board only ever requests
    /// as its own host (`sync.allium: SubscribeToThisHostsDispatchRequests`).
    async fn request_dispatch(
        &self,
        task: TaskId,
        requester: String,
        origin: String,
        mode: String,
        actor: String,
    ) -> anyhow::Result<ReducerOutcome> {
        let connection = self.connection()?;
        let host = requester.clone();
        awaiting_answer("the dispatch request", move |tx| {
            connection.reducers.request_dispatch_then(
                task.0,
                requester,
                origin,
                mode,
                actor,
                move |ctx, result| {
                    fire(
                        tx,
                        outcome_with_ids(result, || {
                            ctx.db
                                .visible_dispatch_requests()
                                .iter()
                                .filter(|r| {
                                    r.task_id == task.0 && r.host == host && r.state == "requested"
                                })
                                .map(|r| r.id)
                                .max()
                                .into_iter()
                                .collect()
                        }),
                    );
                },
            )
        })
        .await
    }

    async fn claim_dispatch_request(
        &self,
        id: DispatchRequestId,
        host: String,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the dispatch request claim",
            claim_dispatch_request_then(id.0, host)
        )
    }

    async fn report_dispatch_provisioned(
        &self,
        id: DispatchRequestId,
        reporter: String,
        worktree: String,
        tmux_window: String,
        reused_worktree: bool,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the dispatched report",
            report_dispatch_provisioned_then(
                id.0,
                reporter,
                worktree,
                tmux_window,
                reused_worktree
            )
        )
    }

    async fn report_dispatch_failed(
        &self,
        id: DispatchRequestId,
        reporter: String,
        reason: String,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the dispatch failure report",
            report_dispatch_failed_then(id.0, reporter, reason)
        )
    }

    async fn fail_interrupted_dispatch_requests(
        &self,
        host: String,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the interrupted-dispatch sweep",
            fail_interrupted_dispatch_requests_then(host)
        )
    }

    /// The wrap_up row's id is read back off the transaction: the highest
    /// wrap_up row this call just wrote for `task` on `host`. A task has at
    /// most one OPEN session request (`OneOpenSessionRequestPerTask`) and a
    /// finished one is older, so the highest id is this call's; the
    /// subscription delivers it because a board only ever requests as its own
    /// host (`sync.allium: SubscribeToThisHostsSessionRequests`).
    async fn request_wrap_up(
        &self,
        task: TaskId,
        host: String,
        action: String,
    ) -> anyhow::Result<ReducerOutcome> {
        let connection = self.connection()?;
        let for_host = host.clone();
        awaiting_answer("the wrap-up request", move |tx| {
            connection
                .reducers
                .request_wrap_up_then(task.0, host, action, move |ctx, result| {
                    fire(
                        tx,
                        outcome_with_ids(result, || {
                            ctx.db
                                .visible_session_requests()
                                .iter()
                                .filter(|r| {
                                    r.task_id == task.0 && r.host == for_host && r.kind == "wrap_up"
                                })
                                .map(|r| r.id)
                                .max()
                                .into_iter()
                                .collect()
                        }),
                    );
                })
        })
        .await
    }

    async fn claim_session_request(
        &self,
        id: SessionRequestId,
        host: String,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the session request claim",
            claim_session_request_then(id.0, host)
        )
    }

    async fn report_session_request_done(
        &self,
        id: SessionRequestId,
        reporter: String,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the session request done report",
            report_session_request_done_then(id.0, reporter)
        )
    }

    async fn report_session_request_failed(
        &self,
        id: SessionRequestId,
        reporter: String,
        reason: String,
        conflict: bool,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the session request failure report",
            report_session_request_failed_then(id.0, reporter, reason, conflict)
        )
    }

    async fn report_pr_status(
        &self,
        task: TaskId,
        host: String,
        state: String,
        review_decision: String,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the PR status report",
            report_pr_status_then(task.0, host, state, review_decision)
        )
    }

    async fn report_pr_unreadable(
        &self,
        task: TaskId,
        host: String,
        reason: String,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the PR unreadable report",
            report_pr_unreadable_then(task.0, host, reason)
        )
    }

    /// The exit_session row's id is read back off the transaction: the row
    /// that consumed `token` (`wrap_up_request`), which the module wrote for
    /// this task in the same call.
    async fn request_exit_session(
        &self,
        task: TaskId,
        token: SessionRequestId,
        action: String,
        pr_url: String,
        actor: String,
    ) -> anyhow::Result<ReducerOutcome> {
        let connection = self.connection()?;
        awaiting_answer("the exit-session request", move |tx| {
            connection.reducers.request_exit_session_then(
                task.0,
                token.0,
                action,
                pr_url,
                actor,
                move |ctx, result| {
                    fire(
                        tx,
                        outcome_with_ids(result, || {
                            ctx.db
                                .visible_session_requests()
                                .iter()
                                .filter(|r| {
                                    r.task_id == task.0
                                        && r.kind == "exit_session"
                                        && r.wrap_up_request == token.0
                                })
                                .map(|r| r.id)
                                .max()
                                .into_iter()
                                .collect()
                        }),
                    );
                },
            )
        })
        .await
    }

    async fn close_task(
        &self,
        task: TaskId,
        host: String,
        actor: String,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(self, "the close", close_task_then(task.0, host, actor))
    }

    async fn orchestrator_close_task(
        &self,
        task: TaskId,
        host: String,
        name: String,
        reason: String,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the orchestrator's close",
            orchestrator_close_task_then(task.0, host, name, reason)
        )
    }

    async fn fail_interrupted_session_requests(
        &self,
        host: String,
    ) -> anyhow::Result<ReducerOutcome> {
        answered_call!(
            self,
            "the interrupted-session sweep",
            fail_interrupted_session_requests_then(host)
        )
    }
}
