//! What the task and epic tools read and decide about the orchestrator switch
//! and the ready mark (`orchestrators.allium: OrchestratorMcpTools`).

use crate::mcp::identity::CallerIdentity;
use crate::mcp::McpState;
use crate::models::{
    ChangeActor, Epic, EpicId, EpicOrchestration, ReadyMark, ReadyMarker, StartRule, TaskId,
    TaskStatus,
};
use crate::service::ServiceError;

/// The orchestrator and its reason for an act that takes one
/// (`OrchestratorStartsATask`, `OrchestratorClosesATask`): an orchestrator
/// must give it, and nobody else may. `act` finishes the refusal of a
/// missing one, after "an orchestrator gives a reason with every ".
pub(super) fn orchestrator_reason(
    identity: &CallerIdentity,
    reason: Option<String>,
    act: &str,
) -> Result<Option<(String, String)>, String> {
    match (identity, reason) {
        (CallerIdentity::Orchestrator(name), Some(reason)) => Ok(Some((name.clone(), reason))),
        (CallerIdentity::Orchestrator(_), None) => {
            Err(format!("an orchestrator gives a reason with every {act}"))
        }
        (_, Some(_)) => Err("only an epic's orchestrator gives a reason; leave reason out".into()),
        (_, None) => Ok(None),
    }
}

/// `crate::store::covering` over this server's store.
pub(super) async fn covering(
    state: &McpState,
    epic: Option<EpicId>,
) -> anyhow::Result<Option<(Epic, EpicOrchestration)>> {
    crate::store::covering(&*state.db, epic).await
}

/// Who a ready mark set by `identity` names (`UpdateTaskViaMcp`, "Who marked
/// it"): the operator for a session, an orchestrator or the board
/// orchestrator by its own name, else the agent of the caller's task.
pub(super) async fn ready_marker(
    state: &McpState,
    identity: &CallerIdentity,
    current: Option<&crate::models::Task>,
    epic: Option<EpicId>,
    repo: Option<&str>,
) -> Result<(ReadyMarker, Option<String>), ServiceError> {
    match identity {
        CallerIdentity::Session => Ok((ReadyMarker::Operator, None)),
        CallerIdentity::Orchestrator(name) | CallerIdentity::BoardOrchestrator(name) => {
            let owner = if matches!(identity, CallerIdentity::Orchestrator(_)) {
                let Some(o) = orchestrator_named(state, name).await? else {
                    return Err(ServiceError::Validation(format!(
                        "no orchestrator is named {name}; an orchestrator's ready mark names it"
                    )));
                };
                Some(o.epic_id)
            } else {
                None
            };
            let target = mark_destination(state, current, epic, repo).await?;
            let Some((root, switch)) = covering(state, target).await? else {
                return Err(ServiceError::Validation(
                    "no covering start rule allows this orchestrator to mark tasks ready".into()));
            };
            if owner.is_some_and(|id| id != root.id) {
                return Err(ServiceError::Validation(
                    "an epic orchestrator may mark tasks ready only in its own subtree".into()));
            }
            if switch.start_rule == StartRule::MarkedOnly {
                return Err(ServiceError::Validation(
                    "start rule marked_only does not allow orchestrators to mark tasks ready".into()));
            }
            Ok((ReadyMarker::Agent, Some(name.clone())))
        }
        CallerIdentity::Task(task) => match task_agent_name(state, *task).await? {
            Some(name) => Ok((ReadyMarker::Agent, Some(name))),
            None => Err(ServiceError::Validation(format!(
                    "your task {} has no agent name to mark with; an agent's ready mark names the agent",
                    task
                ))),
        },
    }
}

/// Check the destination before any fields land, including a repo edit
/// that routes a task to a sibling group. The store checks the actual row.
async fn mark_destination(
    state: &McpState,
    current: Option<&crate::models::Task>,
    epic: Option<EpicId>,
    repo: Option<&str>,
) -> Result<Option<EpicId>, ServiceError> {
    let Some(target) = epic.or_else(|| current.and_then(|t| t.epic_id)) else {
        return Ok(None);
    };
    if epic.is_none() && repo.is_none() {
        return Ok(Some(target));
    }
    let path = match repo {
        Some(path) => crate::models::expand_tilde(path, state.home.to_str())
            .map_err(ServiceError::Validation)?,
        None => current.map(|t| t.repo_path.clone()).unwrap_or_default(),
    };
    let (epics, complete) = crate::store::read_whole(&*state.db, state.db.list_epics()).await;
    if !complete {
        return Err(ServiceError::RowsIncomplete);
    }
    // A changed repo can move a task out of an existing automatic group.
    let root = epics
        .iter()
        .find(|e| e.id == target)
        .filter(|e| {
            current.is_some_and(|t| t.repo_path != path)
                && !e.can_auto_group()
                && e.origin == crate::models::EpicOrigin::RepoGroup
        })
        .and_then(|e| e.parent_epic_id)
        .filter(|parent| epics.iter().any(|e| e.id == *parent && e.can_auto_group()))
        .unwrap_or(target);
    Ok(Some(crate::models::epics::repo_destination(
        root, &path, &epics,
    )))
}

/// The orchestrator named `name`. `None` only from complete rows; a row
/// this board holds but cannot decode is `Undecodable`.
pub(super) async fn orchestrator_named(
    state: &McpState,
    name: &str,
) -> Result<Option<crate::models::Orchestrator>, ServiceError> {
    state
        .db
        .orchestrator_named(name)
        .await
        .map_err(|e| match ServiceError::from(e) {
            ServiceError::Internal(e) => ServiceError::Undecodable(format!("{e:#}")),
            other => other,
        })
}

/// The refusal `ready: true` gets when the task will not be in backlog,
/// worded as the store words it.
pub(super) fn not_backlog_refusal() -> ServiceError {
    ServiceError::Validation("only a backlog task can be marked ready".into())
}

/// Who an MCP caller's task write names as its actor (`tasks.allium:
/// ActorOfAClientWrite`): a task caller is its task's agent, by name.
pub(crate) async fn change_actor(
    state: &McpState,
    identity: &CallerIdentity,
) -> Result<ChangeActor, ServiceError> {
    match identity {
        CallerIdentity::Session => Ok(ChangeActor::Session),
        CallerIdentity::Orchestrator(name) => Ok(ChangeActor::Orchestrator(name.clone())),
        CallerIdentity::BoardOrchestrator(name) => Ok(ChangeActor::Agent(name.clone())),
        CallerIdentity::Task(task) => Ok(ChangeActor::Agent(
            task_agent_name(state, *task).await?.unwrap_or_default(),
        )),
    }
}

/// The name of `task`'s display agent, read from complete agent rows.
async fn task_agent_name(state: &McpState, task: TaskId) -> Result<Option<String>, ServiceError> {
    let (agents, complete) = crate::store::read_whole(&*state.db, state.db.list_agents()).await;
    if !complete {
        return Err(ServiceError::RowsIncomplete);
    }
    Ok(
        crate::models::display_agent(agents.iter().filter(|a| a.task_id == task))
            .map(|a| a.name.clone()),
    )
}

/// Mark `task` ready as `marker`, or clear its mark when `marker` is `None`.
pub(super) async fn write_ready(
    state: &McpState,
    task: TaskId,
    marker: Option<&(ReadyMarker, Option<String>)>,
    actor: &ChangeActor,
) -> Result<(), ServiceError> {
    match marker {
        Some((by, name)) => {
            state
                .task_svc
                .mark_task_ready(task, *by, name.as_deref())
                .await
        }
        None => state.task_svc.clear_ready_mark(task, actor).await,
    }
}

/// `GetTaskViaMcp`'s `Ready` and `Orchestrated by` lines, each with its
/// leading newline. Ready is said of a backlog task only. `orchestrators`
/// are the covering epic's, every machine's.
pub(super) fn task_lines(
    status: TaskStatus,
    mark: Option<&ReadyMark>,
    covered_by: Option<&(Epic, EpicOrchestration)>,
    orchestrators: &[crate::models::Orchestrator],
) -> String {
    let mut text = String::new();
    if status == TaskStatus::Backlog {
        let line = match mark {
            Some(m) => match (&m.marked_by, m.agent_name.as_deref()) {
                (ReadyMarker::Agent, Some(name)) => format!("yes (marked by agent {name})"),
                (ReadyMarker::Agent, None) => "yes (marked by an agent)".to_string(),
                (ReadyMarker::Operator, _) => "yes (marked by the operator)".to_string(),
            },
            None => "no".to_string(),
        };
        text.push_str(&format!("\nReady: {line}"));
    }
    if let Some((epic, _)) = covered_by {
        text.push_str(&format!(
            "\nOrchestrated by: epic {} ({})",
            epic.id, epic.title
        ));
        for o in orchestrators {
            text.push_str(&format!(", orchestrator {} on {}", o.name, o.host));
        }
    }
    text
}

/// `GetEpicViaMcp`'s Orchestrator line, with its leading newline, or nothing
/// when no orchestrator covers `epic`.
pub(super) async fn epic_line(state: &McpState, epic: &Epic) -> String {
    let on = match state.db.epic_orchestration(epic.id).await {
        Ok(on) => on,
        Err(e) => return format!("\nOrchestrator: {e:#}"),
    };
    if let Some(on) = on {
        let default = if on.max_parallel.is_none() {
            " (default)"
        } else {
            ""
        };
        let model = epic
            .orchestrator_model
            .map_or("Claude Code's default", |m| m.as_str());
        return format!(
            "\nOrchestrator: on, start rule {}, limit {}{default}, model {model}",
            on.start_rule,
            on.limit()
        );
    }
    let own_model = epic
        .orchestrator_model
        .map(|m| format!(", model {m}"))
        .unwrap_or_default();
    match covering(state, epic.parent_epic_id).await {
        Ok(Some((above, _))) => format!(
            "\nOrchestrator: covered by epic {} ({}){own_model}",
            above.id, above.title
        ),
        Ok(None) if own_model.is_empty() => String::new(),
        Ok(None) => format!("\nOrchestrator: off{own_model}"),
        Err(e) => format!("\nOrchestrator: {e:#}"),
    }
}
