//! The board side of `HookDelivery` (`docs/specs/agent-health.allium`).
//!
//! Every Claude Code hook on this machine posts here instead of opening the
//! task database itself. That is what makes the denormalised counters
//! (`live_subagents`) safe under concurrent hooks: the read and
//! its dependent write are serialised by this one process, rather than raced
//! for across as many processes as there are live agent sessions.

use crate::notify::notify;
use crate::unpoisoned::Unpoisoned;
use std::sync::Arc;

use axum::{
    extract::State,
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};

use crate::hooks::wire::{
    Answer, EpicPaneTask, EpicPaneView, EpicPaneViewRequest, HookRequest, HookResponse,
    ObserveOutcome, ObservedEvent, OrchestratorEvent, PaneAgent, PaneEpic, PaneOrchestrator,
    PaneResumeAnswer, PaneResumeRequest, PaneTask, PaneView, PaneViewRequest, Question,
};
use crate::mcp::{trajectory, BackgroundWrite, McpState};
use crate::models::{EpicId, HookEventKind, Task, TaskId, TaskStatus};
use crate::service::ServiceError;

/// The reminder the gate blocks a task's first PR-creation attempt with.
///
/// It lives on the board rather than in the hook process because the board is
/// what decides: the hook binary is whichever `dispatch` is on `PATH`, which
/// need not be the build the board is running. Composed here, revised wording
/// takes effect with the board that serves it. See `PrLearningsGate` in
/// `docs/specs/pr-workflow.allium` for why it names a skill, not the
/// knowledge base, and why it names it in both harnesses.
const PR_GATE_REMINDER: &str = "Before creating this PR, load the dispatch `pull-request` skill (\
     `/dispatch:pull-request` in Claude Code or `$dispatch:pull-request` in Codex) \
     and check the PR against it: what the branch holds, and the title and body. If you \
     already wrote it with that skill, run the command again.";

/// The route handler: decodes the body itself so one the board cannot read
/// (a newer hook binary's event, say) still gets a JSON `Failed` outcome. The
/// extractor's own 422 would surface as an error in the agent's terminal.
///
/// A body that is not declared `application/json` is refused with 415 before
/// it is read: a cross-origin `text/plain` POST needs no preflight, so
/// without this a web page could forge `observe` events.
pub async fn handle_hook_body(
    State(state): State<Arc<McpState>>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    if !is_json_content_type(&headers) {
        return (
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "hook requests must be application/json",
        )
            .into_response();
    }
    match serde_json::from_slice::<HookRequest>(&body) {
        Ok(request) => handle_hook(State(state), Json(request))
            .await
            .into_response(),
        Err(e) => {
            tracing::warn!("undecodable hook body: {e}");
            Json(HookResponse::Observed(ObserveOutcome::Failed {
                reason: format!("the board could not read the hook request: {e}"),
            }))
            .into_response()
        }
    }
}

/// Whether the `Content-Type` is `application/json` (parameters such as
/// `charset` ignored).
fn is_json_content_type(headers: &HeaderMap) -> bool {
    #[expect(
        clippy::disallowed_methods,
        reason = "a non-ASCII content type is not JSON"
    )]
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .is_some_and(|m| m.trim().eq_ignore_ascii_case("application/json"))
}

pub async fn handle_hook(
    State(state): State<Arc<McpState>>,
    Json(request): Json<HookRequest>,
) -> Json<HookResponse> {
    Json(match request {
        HookRequest::Observe(event) => HookResponse::Observed(observe(&state, event).await),
        HookRequest::Ask(question) => HookResponse::Answer(answer(&state, question).await),
        HookRequest::ObserveOrchestrator(event) => {
            HookResponse::Observed(observe_orchestrator(&state, event).await)
        }
    })
}

/// Only the store can resolve the role and record the turn atomically.
async fn observe_orchestrator(state: &McpState, event: OrchestratorEvent) -> ObserveOutcome {
    let OrchestratorEvent::Stop { name } = event;
    match state.db.orchestrator_turn_completed(&name).await {
        Ok(()) => ObserveOutcome::Applied,
        Err(e) => ObserveOutcome::Failed {
            reason: format!("{e:#}"),
        },
    }
}

type PaneRead<T> = Result<T, (StatusCode, String)>;

/// A partial list would replace the last good view, even on a brief reconnect.
async fn complete_pane_read<T>(
    state: &McpState,
    read: impl std::future::Future<Output = T>,
) -> PaneRead<T> {
    match crate::store::read_whole(&*state.db, read).await {
        (answer, true) => Ok(answer),
        (_, false) => Err((
            StatusCode::SERVICE_UNAVAILABLE,
            crate::store::RowsIncomplete.to_string(),
        )),
    }
}

/// `BoardPaneView` (`docs/specs/agent-tree.allium`): the companion panes' read.
/// Answered from the board's own rows, changes nothing and notifies nobody.
pub async fn handle_pane_view(
    State(state): State<Arc<McpState>>,
    Json(request): Json<PaneViewRequest>,
) -> PaneRead<Json<PaneView>> {
    let (task, agents) = complete_pane_read(&state, async {
        tokio::join!(
            state.task_svc.get_task(request.task_id),
            agents_view(&state, AgentsScope::Board)
        )
    })
    .await?;
    let task = match task {
        Ok(task) => Some(PaneTask {
            worktree: task.worktree,
            base_branch: task.base_branch,
        }),
        Err(e) if e.is_absent() => None,
        Err(e) => return Err((StatusCode::INTERNAL_SERVER_ERROR, e.to_string())),
    };
    Ok(Json(PaneView { task, ..agents }))
}

/// `BoardEpicPaneView` (`docs/specs/epic-pane.allium`): an orchestrator's
/// pane's read. Answered from the board's own rows; changes nothing.
pub async fn handle_epic_pane_view(
    State(state): State<Arc<McpState>>,
    Json(request): Json<EpicPaneViewRequest>,
) -> PaneRead<Json<EpicPaneView>> {
    let (agents, epics, tasks, open_items, orchestrations, ready) =
        complete_pane_read(&state, async {
            tokio::join!(
                agents_view(&state, AgentsScope::Subtree(request.epic_id)),
                state.db.list_epics(),
                state.db.list_all_tasks_with_epic_id(),
                state.db.list_waiting_items(),
                state.db.list_epic_orchestrations(),
                state.db.ready_task_ids()
            )
        })
        .await?;
    let items = crate::models::epic_pane::epic_pane_items(request.epic_id, &open_items)
        .into_iter()
        .map(|item| crate::hooks::wire::EpicPaneItem::from_waiting_item(item, &tasks))
        .collect();
    let board = crate::models::OrchestrationBoard {
        orchestrations,
        open_items,
        ..Default::default()
    };
    let ready = ready.into_iter().collect();
    let epic_title = epics
        .iter()
        .find(|e| e.id == request.epic_id)
        .map(|e| e.title.clone());
    let rows = crate::models::epic_pane_rows(request.epic_id, &epics, &tasks, &board, &ready)
        .into_iter()
        .map(|row| EpicPaneTask {
            id: row.task.id,
            agent_name: row.task.agent_name.clone().unwrap_or_default(),
            title: row.task.title.clone(),
            stage: row.stage,
            // The card's own section word, so the row and the card agree.
            sub_status: (row.stage != crate::models::EpicPaneStage::Ready)
                .then(|| crate::models::ColumnSection::for_task(row.task))
                .flatten()
                .map(|s| s.header_label().to_string()),
            waiting: row.waiting,
            tmux_window: row
                .task
                .tmux_window
                .as_ref()
                .map(|w| w.as_str().to_string()),
            detached: row.task.is_detached(),
        })
        .collect();
    Ok(Json(EpicPaneView {
        epic_title,
        rows,
        agents,
        items,
    }))
}

/// `BoardBoardPaneView` (`docs/specs/epic-pane.allium`): the board
/// orchestrator's pane's read. Answered from the board's own rows; changes
/// nothing.
pub async fn handle_board_pane_view(
    State(state): State<Arc<McpState>>,
    Json(request): Json<crate::hooks::wire::BoardPaneViewRequest>,
) -> PaneRead<Json<crate::hooks::wire::BoardPaneView>> {
    use crate::hooks::wire::{BoardPaneOrchestrator, BoardPaneView};
    let (orchestrators, orchestrations, open_items, epics, tasks, hide_list, board_orch, log) =
        complete_pane_read(&state, async {
            tokio::join!(
                state.db.list_orchestrators(),
                state.db.list_epic_orchestrations(),
                state.db.list_waiting_items(),
                state.db.list_epics(),
                state.db.list_all_tasks_with_epic_id(),
                super::hidden::HiddenHere::load(&state),
                state.db.board_orchestrator(),
                state.db.board_log()
            )
        })
        .await?;
    let passed_on = crate::models::pass_on_reasons(log);
    let board = crate::models::OrchestrationBoard {
        orchestrators,
        orchestrations,
        open_items,
        ..Default::default()
    };
    let epic_hidden = |epic| hide_list.epic_is_hidden(epic);
    let waiting = crate::models::waits_on_operator(&board.open_items);
    let rows = crate::models::board_pane_rows(&board, &epics, &tasks, &epic_hidden, &waiting)
        .into_iter()
        .map(|row| BoardPaneOrchestrator {
            name: row.orchestrator.name.clone(),
            epic_title: row.epic_title,
            state: row.state.to_string(),
            waiting: row.waiting,
            tmux_window: row
                .orchestrator
                .tmux_window
                .as_ref()
                .map(|w| w.as_str().to_string()),
        })
        .collect();
    let board_name = match &board_orch {
        Ok(row) => row.as_ref().map(|b| b.name.as_str()),
        Err(e) => {
            tracing::warn!("could not read the board orchestrator for its inbox header: {e:#}");
            None
        }
    };
    let (items, groups) = crate::models::inbox_items(&board.open_items, &tasks, &passed_on)
        .into_iter()
        .map(|(item, kind)| {
            let header = crate::models::inbox_group_header(kind, &epics, board_name);
            (item, crate::models::InboxGroupLabel { kind, header })
        })
        .unzip();
    Ok(Json(BoardPaneView {
        decisions_request: state.board_decisions.for_pane(request.pane.as_deref()),
        rows,
        slots_taken: crate::models::slots_taken(&board, &epics, &tasks, &epic_hidden),
        limit: crate::models::BOARD_MAX_ORCHESTRATORS,
        items,
        groups,
        waiting: waiting.len(),
    }))
}

/// `BoardEpicPaneView.answer_item` (`docs/specs/epic-pane.allium`): the
/// operator's answer from an orchestrator's pane, written as the MCP tool
/// writes it (`AnswerIsTheStoresAnswer`). A refusal, the store's or a
/// failed write, is an answer worded for the pane's notice.
pub async fn handle_epic_pane_answer(
    State(state): State<Arc<McpState>>,
    Json(request): Json<crate::hooks::wire::EpicPaneAnswerRequest>,
) -> Json<crate::hooks::wire::PaneItemAnswer> {
    use crate::hooks::wire::PaneItemAnswer;
    match super::orchestrator_memory::answer_item(
        &state,
        request.item_id,
        request.option,
        request.text.as_deref(),
    )
    .await
    {
        Ok(()) => Json(PaneItemAnswer::Accepted),
        Err(e) => Json(PaneItemAnswer::Refused {
            reason: format!("{e:#}"),
        }),
    }
}

/// Which agents a pane's answer lists.
#[derive(Clone, Copy)]
enum AgentsScope {
    /// A task's pane: every agent the board's saved filter admits
    /// (agent-tree.allium: ListsFollowTheBoardFilter).
    Board,
    /// An orchestrator's pane: the agents of this epic's subtree, unnarrowed
    /// by the board's filter (epic-pane.allium: AgentsAreTheSubtreesAgents).
    Subtree(EpicId),
}

/// The agents half of a pane's answer, with no task.
async fn agents_view(state: &McpState, scope: AgentsScope) -> PaneView {
    let ((mut live_tasks, mut detached_tasks), epics, orchestrators) = tokio::join!(
        state.db.list_agent_tasks(),
        state.db.list_epics(),
        state.db.list_orchestrators()
    );
    let (hidden_agents, hidden_detached_agents, hide_list_unreadable, orchestrators) = match scope {
        AgentsScope::Board => {
            let filter = crate::store::load_saved_board_filter(state.db.as_ref()).await;
            let nothing = std::collections::HashSet::new();
            let (listed, hide_list_unreadable) = match &filter.hidden_epics {
                Ok(listed) => (listed, false),
                Err(_) => (&nothing, true),
            };
            let hidden = crate::models::hidden_epic_closure(listed, &epics);
            let (live_before, detached_before) = (live_tasks.len(), detached_tasks.len());
            live_tasks.retain(|t| filter.admits(t, &hidden));
            detached_tasks.retain(|t| filter.admits(t, &hidden));
            let hidden_detached_agents = detached_before - detached_tasks.len();
            let hidden_agents = live_before - live_tasks.len() + hidden_detached_agents;
            let orchestrators = listed_orchestrators(orchestrators, |e| !hidden.contains(&e));
            (
                hidden_agents,
                hidden_detached_agents,
                hide_list_unreadable,
                orchestrators,
            )
        }
        AgentsScope::Subtree(root) => {
            let subtree = crate::models::epics::descendant_epic_ids(root, &epics);
            let in_subtree = |t: &Task| t.epic_id.is_some_and(|e| subtree.contains(&e));
            live_tasks.retain(in_subtree);
            detached_tasks.retain(in_subtree);
            let orchestrators = listed_orchestrators(orchestrators, |e| subtree.contains(&e));
            (0, 0, false, orchestrators)
        }
    };
    // Each epic once, however many of its agents are listed.
    let by_id = crate::models::epics::epic_id_lookup(&epics);
    let mut pane_epics: std::collections::HashMap<crate::models::EpicId, PaneEpic> =
        std::collections::HashMap::new();
    for id in live_tasks
        .iter()
        .chain(&detached_tasks)
        .filter_map(|task| task.epic_id)
        .chain(orchestrators.iter().map(|(_, o)| o.epic_id))
    {
        if let (Some(epic), std::collections::hash_map::Entry::Vacant(slot)) =
            (by_id.get(&id), pane_epics.entry(id))
        {
            slot.insert(PaneEpic {
                id,
                breadcrumb: vec![epic.title.clone()],
                // Root first, the epic itself left off; an ancestor the board
                // does not hold is skipped (agent-tree.allium:
                // AgentListGroupsByEpic).
                ancestors: crate::models::epics::epic_path_with(id, &by_id)
                    .into_iter()
                    .filter(|&a| a != id)
                    .filter_map(|a| by_id.get(&a))
                    .map(|a| crate::hooks::wire::PaneEpicRef {
                        id: a.id,
                        title: a.title.clone(),
                    })
                    .collect(),
            });
        }
    }
    // The task row already carries its display name (agents A18) and its
    // current agent's window.
    let pane_agent = |task: crate::models::Task| PaneAgent {
        id: task.id,
        agent_name: task.agent_name.unwrap_or_default(),
        epic: task.epic_id.and_then(|id| pane_epics.get(&id).cloned()),
        tmux_window: task.tmux_window.map(|w| w.as_str().to_string()),
        title: task.title,
    };
    let live_agents = live_tasks.into_iter().map(pane_agent).collect();
    // A detached agent has no window (DetachedIsTheBoardsOwnDefinition).
    let detached_agents = detached_tasks.into_iter().map(pane_agent).collect();
    // An orchestrator of an epic the board does not hold has no group to lead.
    let orchestrators = orchestrators
        .into_iter()
        .filter_map(|(window, o)| {
            Some(PaneOrchestrator {
                tmux_window: window.as_str().to_string(),
                epic: pane_epics.get(&o.epic_id)?.clone(),
                name: o.name,
            })
        })
        .collect();
    PaneView {
        task: None,
        live_agents,
        detached_agents,
        hidden_agents,
        hidden_detached_agents,
        orchestrators,
        hide_list_unreadable,
    }
}

/// `OrchestratorsAreTheLiveOnes` (`docs/specs/agent-tree.allium`): the
/// orchestrators with a window, each with it, whose epic `admits` lets
/// through. An orchestrator has no repo for the repo filter to
/// judge.
pub(super) fn listed_orchestrators(
    all: Vec<crate::models::Orchestrator>,
    admits: impl Fn(EpicId) -> bool,
) -> Vec<(crate::models::TmuxWindow, crate::models::Orchestrator)> {
    all.into_iter()
        .filter(|o| admits(o.epic_id))
        .filter_map(|o| Some((o.tmux_window.clone()?, o)))
        .collect()
}

/// `BoardPaneView.resume_agent` (`docs/specs/agent-tree.allium`): a companion
/// pane asks the board to resume a detached agent. The same checks and the
/// same event as `task_resume` (`ResumeIsTheBoardsOwnResume`); a refusal is an
/// answer, worded for the pane's notice, never an HTTP error.
pub async fn handle_pane_resume(
    State(state): State<Arc<McpState>>,
    Json(request): Json<PaneResumeRequest>,
) -> Json<PaneResumeAnswer> {
    let refused = |reason: String| Json(PaneResumeAnswer::Refused { reason });
    let task = match state.task_svc.get_task(request.task_id).await {
        Ok(task) => task,
        Err(ServiceError::NotFound(_)) => {
            return refused("that task is not on the board".to_string())
        }
        Err(ServiceError::Undecodable(reason)) => return refused(reason),
        Err(e) => return refused(format!("the board could not read that task: {e}")),
    };
    if let Some(why) = super::tasks::unresumable(&task).await {
        return refused(super::tasks::pane_refusal_text(&task.label(), &why));
    }
    if let Err(e) = super::hidden::HiddenHere::for_resume(&state).await {
        return refused(e.to_string());
    }
    match super::tasks::hand_resume_to_board(
        &state,
        request.task_id,
        None,
        crate::models::ChangeActor::Operator,
    ) {
        Ok(()) => Json(PaneResumeAnswer::Accepted),
        Err(why) => refused(why.to_string()),
    }
}

/// Whether this is the first undecodable-task warning for `task_id` in this
/// process; later ones are dropped so `app.log` does not grow by a line per
/// tool call.
pub(super) fn first_undecodable_warning(task_id: TaskId) -> bool {
    static WARNED: std::sync::LazyLock<std::sync::Mutex<std::collections::HashSet<u128>>> =
        std::sync::LazyLock::new(Default::default);
    WARNED.lock_unpoisoned().insert(task_id.0)
}

async fn observe(state: &McpState, event: ObservedEvent) -> ObserveOutcome {
    // A pane keypress is usage, not a change to the task: it is recorded and
    // nothing is re-read or refreshed.
    let Some(task_id) = event.task_id() else {
        if let ObservedEvent::PaneKey { action, key } = &event {
            crate::service::record_usage_event_logged(
                state.db.as_ref(),
                &crate::models::UsageEvent::pane_key(action, key),
            )
            .await;
        }
        return ObserveOutcome::Applied;
    };
    let session_report = matches!(
        event,
        ObservedEvent::Event {
            kind: HookEventKind::SessionState(_),
            ..
        }
    );
    match apply(state, task_id, event).await {
        Ok(()) => {
            // agent-health.allium: HookEventsPushALiveRefresh. Scoped to this
            // one task (a single row re-read), not a full-board refresh, so
            // the cost scales with this task's own hook volume rather than
            // with board size.
            state.notify_task_changed(task_id);
            if session_report {
                ObserveOutcome::SessionStateApplied
            } else {
                ObserveOutcome::Applied
            }
        }
        // A stale or missing launch must not earn the mod's receipt or
        // refresh the task. Like a disconnected write, it exits quietly.
        Err(ServiceError::Validation(_)) if session_report => ObserveOutcome::Applied,
        // A hook fires from a session whose task may since have been
        // deleted. That is not a failure the agent can act on, so it
        // travels back as an outcome and the hook exits cleanly.
        Err(ServiceError::NotFound(_)) => ObserveOutcome::TaskNotFound,
        // A task this board cannot decode cannot take the event either, and
        // failing the hook would put an error in the agent's terminal on every
        // tool use for something it cannot act on. Warned here once per event
        // instead (observability.allium: `ReadByIdReportsAnUndecodableTask`),
        // once per task id: an agent fires a hook on every tool call.
        Err(ServiceError::Undecodable(reason)) => {
            if first_undecodable_warning(task_id) {
                tracing::warn!(task_id = %task_id, "hook event skipped: {reason}");
            }
            ObserveOutcome::TaskNotFound
        }
        Err(e) if matches!(e, ServiceError::RowsIncomplete) || e.is_not_connected() => {
            let outage = state.db.outage_number();
            if state
                .hook_outage_warned
                .fetch_max(outage, std::sync::atomic::Ordering::Relaxed)
                < outage
            {
                tracing::warn!(task_id = %task_id, "hook event skipped: {e}");
            }
            // The hook exits quietly. No refresh is sent for a dropped event.
            ObserveOutcome::Applied
        }
        Err(e) => {
            tracing::warn!(task_id = %task_id, "hook event failed: {e}");
            ObserveOutcome::Failed {
                reason: e.to_string(),
            }
        }
    }
}

async fn apply(
    state: &McpState,
    task_id: TaskId,
    event: ObservedEvent,
) -> Result<(), ServiceError> {
    match event {
        ObservedEvent::Event {
            kind,
            background,
            counts_unknown,
            occurred_at,
            session,
            ..
        } => {
            if kind == HookEventKind::Stop && counts_unknown {
                tracing::warn!(
                    task_id = %task_id,
                    "Stop with its background counts unknown: the hook could not read \
                     the payload's background_tasks, so it is recorded as one with \
                     nothing listed"
                );
            }
            state
                .task_svc
                .record_observed_hook(task_id, kind, background, occurred_at, session)
                .await
        }
        ObservedEvent::Subagent {
            agent_id,
            session_id,
            stop,
            ..
        } => {
            let event = ObservedEvent::subagent_event(agent_id, session_id, stop);
            state.task_svc.record_subagent_event(task_id, event).await
        }
        ObservedEvent::SubagentClear { .. } => {
            state.task_svc.clear_subagents_no_drain(task_id).await
        }
        ObservedEvent::PeerMessage { target, body, .. } => {
            state
                .task_svc
                .record_peer_message_sent(task_id, &target)
                .await?;
            append_peer_message_trajectory(state, task_id, &target, &body, true);
            Ok(())
        }
        // Answered in `observe`, before any task is touched.
        ObservedEvent::PaneKey { .. } => Ok(()),
    }
}

async fn answer(state: &McpState, question: Question) -> Answer {
    let task_id = question.task_id();
    match question {
        // The gate answers the agent's tool call rather than observing it, so
        // its verdict is the response rather than a side effect. It is on the
        // same endpoint as the observers for the reason they are: it is a
        // read-modify-write on one task row fired from a hook, and running it
        // in its own process is what made it a race.
        Question::PrGate { .. } => match state.task_svc.mark_pr_learnings_gate_shown(task_id).await
        {
            Ok(first_time) => Answer::PrGate {
                reminder: first_time.then(|| PR_GATE_REMINDER.to_string()),
            },
            Err(e) => {
                tracing::warn!(task_id = %task_id, "pr gate failed: {e}");
                Answer::Failed {
                    reason: e.to_string(),
                }
            }
        },
        Question::UndeliveredPeerMessage { target, body, .. } => {
            match undelivered(state, task_id, &target, &body).await {
                Ok(hint) => Answer::UndeliveredPeerMessage { hint },
                Err(e) => {
                    tracing::warn!(task_id = %task_id, "undelivered peer message failed: {e}");
                    Answer::Failed {
                        reason: e.to_string(),
                    }
                }
            }
        }
    }
}

/// Record a `SendMessage` from `task_id` that reached nobody and say what to
/// tell the sender (`agent-health.allium: UndeliveredPeerMessage`).
async fn undelivered(
    state: &McpState,
    task_id: TaskId,
    target: &str,
    body: &str,
) -> Result<Option<String>, ServiceError> {
    let resolved = state
        .task_svc
        .record_peer_message_undelivered(task_id, target)
        .await?;
    append_peer_message_trajectory(state, task_id, target, body, false);
    Ok(match resolved {
        Some(target_id) => undelivered_hint(state, target, target_id).await?,
        None => None,
    })
}

/// What to tell an agent whose `SendMessage` to `to` reached nobody, `to`
/// having resolved to task `target_id`. `None` when the task is gone. Never
/// suggests a fresh dispatch: a new agent has none of the old conversation,
/// so starting one is the operator's call.
async fn undelivered_hint(
    state: &McpState,
    to: &str,
    target_id: TaskId,
) -> Result<Option<String>, ServiceError> {
    use super::tasks::Unresumable;
    use crate::service::{parse_peer_message_target_name, peer_message_target_name};

    let task = match state.task_svc.get_task(target_id).await {
        Ok(task) => task,
        Err(e) if e.is_absent() => return Ok(None),
        Err(e) => return Err(e),
    };
    let n = target_id;
    let task_ref = task.reference();
    let legacy_session = crate::models::TmuxWindow::legacy_for_task(target_id).to_string();
    let by_window_name = parse_peer_message_target_name(to).is_some();
    let to = peer_message_target_name(to);
    let not_running = format!("{to} is not running, so your message was not delivered.");
    let reason = match super::tasks::unresumable(&task).await {
        None => {
            let agent = state
                .db
                .current_agent(target_id)
                .await
                .map_or(legacy_session.clone(), |a| a.name);
            let ended = if to != agent && !by_window_name {
                format!(" {to} is no longer that task's agent; a resume wakes its current agent, {agent}.")
            } else {
                String::new()
            };
            let moves = if matches!(task.status, TaskStatus::Review | TaskStatus::Done) {
                format!(
                    " The task is in {}, and resuming moves it back to running.",
                    task.status
                )
            } else {
                String::new()
            };
            return Ok(Some(format!(
                "{not_running} It is the agent of {task_ref}.{ended} To wake it with your \
                 message, call the dispatch MCP tool task_resume(task_id: {n}, message: <your \
                 message>): the message becomes the agent's first input when its session \
                 restarts.{moves}"
            )));
        }
        Some(Unresumable::Attached) => {
            // A session started before agents had names still answers to
            // `task-<id>`, so a send by agent name can miss a live session.
            let try_window = if by_window_name {
                String::new()
            } else {
                format!(" A session started before agents had names answers to {legacy_session}; try that name first.")
            };
            return Ok(Some(format!(
                "{to} did not answer, so your message was not delivered, but the board still \
                 shows the window of {task_ref} open: the session in it has exited or is not \
                 responding.{try_window} task_resume refuses a task whose window is open. If \
                 the send still fails, tell your operator so they can check the window."
            )));
        }
        Some(Unresumable::NeverRan(status)) => {
            format!("it is {status} and no agent has run on it yet")
        }
        Some(Unresumable::NoWorktree) => {
            "it has no worktree, so there is no conversation to continue".to_string()
        }
        Some(Unresumable::WorktreeGone(worktree)) => {
            format!("its worktree {worktree} is no longer on disk")
        }
    };
    Ok(Some(format!(
        "{not_running} It is {task_ref}, which cannot be resumed: {reason}. Starting a new \
         agent on it is your operator's decision; tell your user if the message matters."
    )))
}

/// The `SendMessage` trajectory entry, appended off the response path the way
/// every other trajectory write is. It used to be written by the hook process
/// into the data dir beside the database; the hook has no data dir any more,
/// so the board writes it into its own.
fn append_peer_message_trajectory(
    state: &McpState,
    task_id: TaskId,
    target: &str,
    body: &str,
    delivered: bool,
) {
    let entry = trajectory::TrajectoryEntry {
        timestamp: chrono::Utc::now(),
        task_id,
        method: "SendMessage".to_string(),
        args: serde_json::json!({"target": target, "body": body}),
        result: serde_json::json!({"observed": true, "delivered": delivered}),
        duration_ms: 0,
    };
    let data_dir = state.data_dir.clone();
    let done = state.test_hooks.bg_write_done_tx.clone();
    tokio::spawn(async move {
        trajectory::append_entry(&data_dir, &entry).await;
        if let Some(tx) = done {
            notify(&tx, BackgroundWrite::Trajectory);
        }
    });
}
