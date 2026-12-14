//! `message_send`: one agent's message to another, on either harness
//! (`mcp-task-tools.allium: SendAgentMessageViaMcp`).

use serde::Deserialize;
use serde_json::{json, Value};

use crate::mcp::identity::CallerIdentity;
use crate::mcp::McpState;
use crate::models::{Harness, MessageDestination, TaskId, TaskModel};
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
    if super::task_refs::is_id(to) {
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
    let is_self = match identity {
        CallerIdentity::Task(own) => recipient.task == Some(*own),
        CallerIdentity::Orchestrator(own) | CallerIdentity::BoardOrchestrator(own) => own == to,
        CallerIdentity::Session => false,
    };
    if is_self {
        return JsonRpcResponse::err(
            id,
            INVALID_PARAMS,
            format!("'{to}' is yourself: message_send goes to another agent"),
        );
    }
    let sender = sender(state, identity).await;
    let line = message_line(&sender, &args.text);
    match state
        .task_svc
        .deliver_message(recipient.destination, line.clone())
        .await
    {
        Ok(rollout) => {
            tracing::info!(to, queued = rollout.is_some(), "message_send accepted");
            if let (CallerIdentity::Task(from), Some(_)) = (identity, recipient.task) {
                if let Err(e) = state.task_svc.record_peer_message_sent(*from, to).await {
                    tracing::warn!(to, "message_send: cannot stamp the message flash: {e}");
                }
            }
            let reached = if let (Some(file), Some(task)) = (rollout, recipient.task) {
                watch_handoff(state, file, task, to.to_owned(), sender.label, line);
                format!("Queued for {to}. Codex must complete its current turn to receive it. Until then delivery is unconfirmed.")
            } else {
                format!("Delivered to {to}.")
            };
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
        if !agent.is_live() {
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
    if matches!(state.db.orchestrator_named(name).await, Ok(Some(_)))
        || matches!(state.db.board_orchestrator_named(name).await, Ok(Some(_)))
    {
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

fn watch_handoff(
    state: &McpState,
    file: std::fs::File,
    task: TaskId,
    to: String,
    from: String,
    line: String,
) {
    let db = state.db.clone();
    let tx = state.notify_tx.clone();
    tokio::spawn(async move {
        if let Err(reason) = confirm_handoff(file, &line, || async {
            db.current_agent(task)
                .await
                .is_some_and(|agent| agent.is_live() && agent.name == to)
        })
        .await
        {
            let error =
                format!("Message from {from} to {to} (#{task}): delivery unconfirmed ({reason}).");
            tracing::warn!("message_send unconfirmed: {error}");
            if let Some(tx) = tx {
                crate::notify::notify(
                    &tx,
                    crate::board_event::BoardEvent::MessageUnconfirmed(error),
                );
            }
        }
    });
}

async fn confirm_handoff<F: std::future::Future<Output = bool> + Send>(
    file: std::fs::File,
    line: &str,
    live: impl Fn() -> F,
) -> anyhow::Result<()> {
    use tokio::io::{AsyncBufReadExt, BufReader};
    const CHECK_INTERVAL: std::time::Duration = std::time::Duration::from_secs(1);
    let mut reader = BufReader::new(tokio::fs::File::from_std(file));
    // A write can split a line, even in the middle of a UTF-8 character.
    let mut record = Vec::new();
    loop {
        while reader.read_until(b'\n', &mut record).await? != 0 {
            if !record.ends_with(b"\n") {
                break;
            }
            let event: Value = serde_json::from_slice(&record)?;
            record.clear();
            let payload = &event["payload"];
            if event["type"] == "event_msg" && payload["type"] == "turn_aborted" {
                anyhow::bail!("turn aborted");
            }
            if event["type"] == "response_item"
                && payload["role"] == "user"
                && payload["content"].as_array().is_some_and(|parts| {
                    parts
                        .iter()
                        .any(|part| part["type"] == "input_text" && part["text"] == line)
                })
            {
                return Ok(());
            }
        }
        anyhow::ensure!(live().await, "agent exited");
        tokio::time::sleep(CHECK_INTERVAL).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Seek, Write};

    #[tokio::test]
    async fn only_user_input_confirms_handoff_after_turn_completion() {
        for role in ["assistant", "user"] {
            let mut file = tempfile::tempfile().unwrap();
            writeln!(
                file,
                "{}",
                json!({"type":"event_msg","payload":{"type":"task_complete"}})
            )
            .unwrap();
            writeln!(file,"{}",json!({"type":"response_item","payload":{"role":role,"content":[{"type":"input_text","text":"ping"}]}})).unwrap();
            file.rewind().unwrap();
            let result = confirm_handoff(file, "ping", || async { false }).await;
            if role == "user" {
                result.unwrap();
            } else {
                assert_eq!(result.unwrap_err().to_string(), "agent exited");
            }
        }
    }
}
