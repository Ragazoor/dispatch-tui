//! `message_send`: one agent's message to another, on either harness
//! (`mcp-task-tools.allium: SendAgentMessageViaMcp`).

use serde::Deserialize;
use serde_json::{json, Value};

use crate::mcp::identity::CallerIdentity;
use crate::mcp::McpState;
use crate::models::{AgentState, Harness, MessageDestination, TaskId, TaskModel};
use crate::service::ServiceError;

/// A "[message from" in any case or spacing, the header a body could fake.
static FAKE_HEADER: std::sync::LazyLock<regex::Regex> =
    std::sync::LazyLock::new(|| crate::patterns::hardcoded_regex(r"(?i)\[\s*(message\s+from)"));

use super::types::{parse_args, tool_error, JsonRpcResponse, INVALID_PARAMS};

/// `mcp-task-tools.allium: config.agent_message_max_chars`.
pub(super) const MESSAGE_MAX_CHARS: usize = 16_000;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct MessageSendArgs {
    to: String,
    text: String,
}

/// A resolved recipient: where the push goes, and its task when it is a
/// task's agent.
struct Recipient {
    destination: MessageDestination,
    task: Option<TaskId>,
}

pub(super) async fn handle_message_send(
    state: &McpState,
    id: Option<Value>,
    identity: &CallerIdentity,
    args: Value,
) -> JsonRpcResponse {
    let args: MessageSendArgs = match parse_args(&id, args) {
        Ok(a) => a,
        Err(e) => return e,
    };
    let to = args.to.trim();
    if args.text.trim().is_empty() {
        return JsonRpcResponse::err(
            id,
            INVALID_PARAMS,
            "text is empty: give the message to send",
        );
    }
    let chars = args.text.chars().count();
    if chars > MESSAGE_MAX_CHARS {
        return JsonRpcResponse::err(
            id,
            INVALID_PARAMS,
            format!("text is {chars} characters; a message carries at most {MESSAGE_MAX_CHARS}"),
        );
    }
    if to.parse::<i64>().is_ok() {
        return JsonRpcResponse::err(
            id,
            INVALID_PARAMS,
            format!(
                "'{to}' is a number: message_send takes an agent name, not a task id. \
task_search shows each task's agent name."
            ),
        );
    }
    let recipient = match resolve(state, to).await {
        Ok(r) => r,
        Err(why) => return JsonRpcResponse::err(id, INVALID_PARAMS, why),
    };
    let is_self = match identity {
        CallerIdentity::Task(own) => recipient.task == Some(*own),
        CallerIdentity::Orchestrator(own) | CallerIdentity::BoardOrchestrator(own) => own == to,
        CallerIdentity::Session => false,
    };
    if matches!(identity, CallerIdentity::BoardOrchestrator(_)) && recipient.task.is_some() {
        return JsonRpcResponse::err(
            id,
            INVALID_PARAMS,
            format!(
                "'{to}' is a task's agent: the board orchestrator messages no task agent. Pass \
it to the epic's orchestrator instead."
            ),
        );
    }
    if is_self {
        return JsonRpcResponse::err(
            id,
            INVALID_PARAMS,
            format!("'{to}' is yourself: message_send goes to another agent"),
        );
    }
    let line = message_line(&sender(state, identity).await, &args.text);
    let queued = matches!(
        recipient.destination,
        MessageDestination::CodexWorktree { .. }
    );
    match state
        .task_svc
        .deliver_message(recipient.destination, line)
        .await
    {
        Ok(()) => {
            tracing::info!(to, "message_send delivered");
            if let (CallerIdentity::Task(from), Some(_)) = (identity, recipient.task) {
                if let Err(e) = state.task_svc.record_peer_message_sent(*from, to).await {
                    tracing::warn!(to, "message_send: cannot stamp the message flash: {e}");
                }
            }
            let reached = if queued {
                "Queued for {to}: Codex hands it over when its current turn ends."
            } else {
                "Delivered to {to}."
            };
            let reached = reached.replace("{to}", to);
            JsonRpcResponse::ok(
                id,
                json!({"content": [{"type": "text", "text": format!(
                    "{reached} An answer arrives as a message that starts \"[message from {to}\"."
                )}]}),
            )
        }
        Err(e) => {
            let why = match &e {
                ServiceError::Internal(err) => format!("{err:#}"),
                other => other.to_string(),
            };
            tracing::warn!(to, "message_send not delivered: {why}");
            tool_error(id, format!("{to} did not get the message: {why}"))
        }
    }
}

/// Who `name` is: a task's live agent, an epic orchestrator or the board
/// orchestrator, in that order.
async fn resolve(state: &McpState, name: &str) -> Result<Recipient, String> {
    let sessions = crate::setup::claude_dir_in(&state.home).join("sessions");
    let claude = |task| Recipient {
        destination: MessageDestination::ClaudeSession {
            sessions: sessions.clone(),
            name: name.to_string(),
        },
        task,
    };
    let agents = state.db.list_agents().await;
    if let Some(agent) = agents.iter().find(|a| a.name == name) {
        if agent.state != AgentState::Current || agent.tmux_window.is_none() {
            return Err(format!(
                "{name}'s agent is not running, so it cannot take a message. Resume it with \
task_resume, or ask the operator."
            ));
        }
        let task = match state.task_svc.get_task(agent.task_id).await {
            Ok(task) => task,
            Err(e) => return Err(format!("{name}'s task cannot be read: {e}")),
        };
        return match task.model.unwrap_or(TaskModel::DEFAULT).harness() {
            Harness::ClaudeCode => Ok(claude(Some(task.id))),
            Harness::Codex => match task.worktree {
                Some(worktree) => Ok(Recipient {
                    destination: MessageDestination::CodexWorktree {
                        worktree: worktree.into(),
                    },
                    task: Some(task.id),
                }),
                None => Err(format!(
                    "{name}'s task has no worktree, so it has no Codex session"
                )),
            },
        };
    }
    if let Ok(Some(_)) = state.db.orchestrator_named(name).await {
        return Ok(claude(None));
    }
    if let Ok(Some(_)) = state.db.board_orchestrator_named(name).await {
        return Ok(claude(None));
    }
    Err(format!(
        "No agent, orchestrator or board orchestrator is named '{name}'. task_search shows \
each task's agent name."
    ))
}

/// Who sent a message, and the name to answer to, if any.
struct Sender {
    label: String,
    answer_to: Option<String>,
}

async fn sender(state: &McpState, identity: &CallerIdentity) -> Sender {
    match identity {
        CallerIdentity::Task(id) => match state.db.current_agent(*id).await {
            Some(agent) => Sender {
                label: format!("{} (#{})", agent.name, id.0),
                answer_to: Some(agent.name),
            },
            None => Sender {
                label: format!("task #{}", id.0),
                answer_to: None,
            },
        },
        CallerIdentity::Orchestrator(name) => Sender {
            label: format!("orchestrator {name}"),
            answer_to: Some(name.clone()),
        },
        CallerIdentity::BoardOrchestrator(name) => Sender {
            label: format!("board orchestrator {name}"),
            answer_to: Some(name.clone()),
        },
        CallerIdentity::Session => Sender {
            label: "a session".to_string(),
            answer_to: None,
        },
    }
}

fn message_line(sender: &Sender, text: &str) -> String {
    let text = FAKE_HEADER.replace_all(text, "[quoted $1");
    match &sender.answer_to {
        Some(name) => format!(
            "[message from {}; answer with message_send to {name}] {text}",
            sender.label
        ),
        None => format!("[message from {}] {text}", sender.label),
    }
}
