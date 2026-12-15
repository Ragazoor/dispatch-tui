//! `message_send`: one agent's message to another, on either harness
//! (`mcp-task-tools.allium: SendAgentMessageViaMcp`).

use serde::Deserialize;
use serde_json::{json, Value};

use crate::codex_server::{self, CodexSession};
use crate::mcp::identity::CallerIdentity;
use crate::mcp::McpState;
use crate::models::{Harness, MessageDestination, TaskId};
use crate::service::{ServiceError, WaitingMessage};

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
    name: String,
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
    let to = args.to.as_str();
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
        CallerIdentity::Orchestrator(own) | CallerIdentity::BoardOrchestrator(own) => {
            *own == recipient.name
        }
        CallerIdentity::Session => false,
    };
    if is_self {
        return JsonRpcResponse::err(
            id,
            INVALID_PARAMS,
            format!("'{to}' is yourself: message_send goes to another agent"),
        );
    }
    let sender = match sender(state, identity).await {
        Ok(sender) => sender,
        Err(e) => return tool_error(id, format!("cannot resolve message sender: {e}")),
    };
    let line = message_line(&sender, &args.text);
    match state
        .task_svc
        .deliver_message(recipient.destination, line.clone())
        .await
    {
        Ok(waiting) => {
            tracing::info!(to, waiting = waiting.is_some(), "message_send accepted");
            if let (CallerIdentity::Task(from), Some(_)) = (identity, recipient.task) {
                if let Err(e) = state
                    .task_svc
                    .record_peer_message_sent(*from, &recipient.name)
                    .await
                {
                    tracing::warn!(to, "message_send: cannot stamp the message flash: {e}");
                }
            }
            let reached = if let Some(waiting) = waiting {
                watch_handoff(
                    state,
                    waiting,
                    recipient.task,
                    to.to_owned(),
                    sender.label,
                    line,
                );
                format!("Waiting for {to}'s current turn. The message starts a turn of its own after it.")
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

/// Resolve one Dispatch conversation before using its harness transport.
async fn resolve(state: &McpState, address: &str) -> Result<Recipient, String> {
    let key = address.parse::<crate::models::DispatchSessionId>()?;
    let ((agents, orchestrators, board), complete) = crate::store::read_whole(&*state.db, async {
        (
            state.db.list_agents().await,
            state.db.list_orchestrators().await,
            state.db.board_orchestrator().await,
        )
    })
    .await;
    if !complete {
        return Err("session list incomplete".into());
    }
    let board = board.map_err(|e| e.to_string())?;
    let candidates = agents
        .iter()
        .filter(|a| a.dispatch_session_id == Some(key) && a.is_live())
        .map(|a| (a.name.as_str(), Some(a.task_id)))
        .chain(
            orchestrators
                .iter()
                .filter(|o| o.dispatch_session_id == Some(key) && o.is_live())
                .map(|o| (o.name.as_str(), None)),
        )
        .chain(
            board
                .iter()
                .filter(|o| o.dispatch_session_id == Some(key) && o.is_live())
                .map(|o| (o.name.as_str(), None)),
        );
    let (name, task_id) = super::task_refs::unique_session(candidates)?;
    let conversation = crate::models::message::binding(&state.home, key)?;
    let sessions = crate::setup::claude_dir_in(&state.home).join("sessions");
    let claude = |task| Recipient {
        name: name.to_owned(),
        destination: MessageDestination::ClaudeSession {
            sessions: sessions.clone(),
            conversation: conversation.clone(),
            name: name.to_string(),
        },
        task,
    };
    if let Some(task_id) = task_id {
        let task = match state.task_svc.get_task(task_id).await {
            Ok(task) => task,
            Err(e) => return Err(format!("{name}'s task cannot be read: {e}")),
        };
        let harness = crate::models::message::launched_harness(&state.home, key)?;
        return match harness {
            Harness::ClaudeCode => Ok(claude(Some(task.id))),
            Harness::Codex => match task.worktree {
                Some(worktree) => Ok(Recipient {
                    name: name.to_owned(),
                    destination: MessageDestination::CodexWorktree {
                        worktree: worktree.into(),
                        session: CodexSession {
                            socket: codex_server::socket(&state.home, key),
                            thread: conversation,
                        },
                    },
                    task: Some(task.id),
                }),
                None => Err(format!(
                    "{name}'s task has no worktree, so it has no Codex session"
                )),
            },
        };
    }
    if let Some(row) = orchestrators
        .iter()
        .find(|o| o.dispatch_session_id == Some(key) && o.is_live())
    {
        if let Some(worktree) = crate::dispatch::codex_orchestrator_dir(&state.data_dir, row)
            .map_err(|e| format!("{e:#}"))?
        {
            return Ok(Recipient {
                name: name.to_owned(),
                destination: MessageDestination::CodexWorktree {
                    worktree,
                    session: CodexSession {
                        socket: codex_server::socket(&state.home, key),
                        thread: conversation,
                    },
                },
                task: None,
            });
        }
    }
    Ok(claude(None))
}

/// Who sent a message, and the name to answer to, if any.
struct Sender {
    label: String,
    answer_to: Option<String>,
}

async fn sender(state: &McpState, identity: &CallerIdentity) -> Result<Sender, String> {
    Ok(match identity {
        CallerIdentity::Task(id) => match state.db.current_agent(*id).await {
            Some(agent) => Sender {
                label: format!("{} (#{})", agent.name, id),
                answer_to: agent.dispatch_session_id.map(|id| id.to_string()),
            },
            None => Sender {
                label: format!("task #{id}"),
                answer_to: None,
            },
        },
        CallerIdentity::Orchestrator(name) => Sender {
            label: format!("orchestrator {name}"),
            answer_to: state
                .db
                .orchestrator_named(name)
                .await
                .map_err(|e| e.to_string())?
                .and_then(|o| o.dispatch_session_id)
                .map(|id| id.to_string()),
        },
        CallerIdentity::BoardOrchestrator(name) => Sender {
            label: format!("board orchestrator {name}"),
            answer_to: state
                .db
                .board_orchestrator_named(name)
                .await
                .map_err(|e| e.to_string())?
                .and_then(|o| o.dispatch_session_id)
                .map(|id| id.to_string()),
        },
        CallerIdentity::Session => Sender {
            label: "a session".to_string(),
            answer_to: None,
        },
    })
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
    waiting: WaitingMessage,
    task: Option<TaskId>,
    to: String,
    from: String,
    line: String,
) {
    let db = state.db.clone();
    let tx = state.notify_tx.clone();
    tokio::spawn(async move {
        let WaitingMessage { rollout, session } = waiting;
        let start = || async {
            let session = session.clone();
            tokio::task::spawn_blocking(move || codex_server::start_queue(&session)).await?
        };
        let live = || async {
            let Some(task) = task else {
                return db.list_orchestrators().await.iter().any(|o| {
                    o.is_live() && o.dispatch_session_id.is_some_and(|id| id.to_string() == to)
                });
            };
            db.current_agent(task).await.is_some_and(|agent| {
                agent.is_live()
                    && agent
                        .dispatch_session_id
                        .is_some_and(|id| id.to_string() == to)
            })
        };
        if let Err(reason) = confirm_handoff(rollout, &line, live, start).await {
            let label = task.map(|id| format!(" (#{id})")).unwrap_or_default();
            let error =
                format!("Message from {from} to {to}{label}: delivery unconfirmed ({reason:#}).");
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

/// Watch the rollout until `line` starts a turn. An interrupted turn pauses
/// the queue, so `start` then runs on every check until a turn starts
/// (`mcp-task-tools.allium: WaitingMessageSurvivesAnInterrupt`).
async fn confirm_handoff<L, S>(
    file: std::fs::File,
    line: &str,
    live: impl Fn() -> L,
    start: impl Fn() -> S,
) -> anyhow::Result<()>
where
    L: std::future::Future<Output = bool> + Send,
    S: std::future::Future<Output = anyhow::Result<()>> + Send,
{
    use tokio::io::{AsyncBufReadExt, BufReader};
    const CHECK_INTERVAL: std::time::Duration = std::time::Duration::from_secs(1);
    let mut reader = BufReader::new(tokio::fs::File::from_std(file));
    // A write can split a line, even in the middle of a UTF-8 character.
    let mut record = Vec::new();
    let mut interrupted = false;
    loop {
        while reader.read_until(b'\n', &mut record).await? != 0 {
            if !record.ends_with(b"\n") {
                break;
            }
            let event: Value = serde_json::from_slice(&record)?;
            record.clear();
            let payload = &event["payload"];
            if event["type"] == "event_msg" && payload["type"] == "turn_aborted" {
                interrupted = true;
            }
            if event["type"] == "event_msg" && payload["type"] == "task_started" {
                interrupted = false;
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
        if interrupted {
            start().await?;
        }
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
            let result =
                confirm_handoff(file, "ping", || async { false }, || async { Ok(()) }).await;
            if role == "user" {
                result.unwrap();
            } else {
                assert_eq!(result.unwrap_err().to_string(), "agent exited");
            }
        }
    }
}
