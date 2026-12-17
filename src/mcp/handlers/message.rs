//! `message_send`: one agent's message to another, on either harness
//! (`mcp-task-tools.allium: SendAgentMessageViaMcp`).

use serde::Deserialize;
use serde_json::{json, Value};

use crate::codex_server::{self, CodexSession};
use crate::mcp::identity::CallerIdentity;
use crate::mcp::McpState;
use crate::models::{DispatchSessionId, Harness, MessageDestination, TaskId};
use crate::service::{orchestrator_is_live, ServiceError, WaitingMessage};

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
    session: DispatchSessionId,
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
    let key = match to.parse::<DispatchSessionId>() {
        Ok(key) => key,
        Err(why) => return JsonRpcResponse::err(id, INVALID_PARAMS, why),
    };
    // Resolve only after a concurrent session_exit has applied its close.
    let _guard = state.lock_session(key).await;
    let recipient = match resolve(state, key).await {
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
        .deliver_message(recipient.destination, line)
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
                    recipient.session,
                    sender.label,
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
            let unknown = matches!(&e, ServiceError::Internal(err)
                if err.downcast_ref::<codex_server::OutcomeUnknown>().is_some());
            let what = if unknown {
                "may not get"
            } else {
                "did not get"
            };
            tool_error(id, format!("{to} {what} the message: {why}"))
        }
    }
}

/// Resolve one Dispatch conversation before using its harness transport.
async fn resolve(state: &McpState, key: DispatchSessionId) -> Result<Recipient, String> {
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
        .map(|a| (a.name.as_str(), Some(a)))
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
    let (name, agent) = super::task_refs::unique_session(candidates)?;
    let conversation = crate::models::message::binding(&state.home, key)?;
    let sessions = crate::setup::claude_dir_in(&state.home).join("sessions");
    let claude = |task| Recipient {
        name: name.to_owned(),
        session: key,
        destination: MessageDestination::ClaudeSession {
            sessions: sessions.clone(),
            conversation: conversation.clone(),
            name: name.to_string(),
            // Take the window from the same live agent that matched the UUID.
            task_window: agent.and_then(|a| a.tmux_window.clone()),
        },
        task,
    };
    let codex = |worktree, task| Recipient {
        name: name.to_owned(),
        session: key,
        destination: MessageDestination::CodexWorktree {
            worktree,
            session: CodexSession::new(&state.home, key, conversation.clone()),
        },
        task,
    };
    if let Some(agent) = agent {
        let task = match state.task_svc.get_task(agent.task_id).await {
            Ok(task) => task,
            Err(e) => return Err(format!("{name}'s task cannot be read: {e}")),
        };
        let harness = crate::models::message::launched_harness(&state.home, key)?;
        return match harness {
            Harness::ClaudeCode => Ok(claude(Some(task.id))),
            Harness::Codex => match task.worktree {
                Some(worktree) => Ok(codex(worktree.into(), Some(task.id))),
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
            return Ok(codex(worktree, None));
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

const MESSAGE_PREFIX: &str = "[message from ";
const ANSWER_TO: &str = "; answer with message_send to ";

fn message_line(sender: &Sender, text: &str) -> String {
    let text = FAKE_HEADER.replace_all(text, "[quoted $1");
    match &sender.answer_to {
        Some(name) => format!("{MESSAGE_PREFIX}{}{ANSWER_TO}{name}] {text}", sender.label),
        None => format!("{MESSAGE_PREFIX}{}] {text}", sender.label),
    }
}

/// Read the queue itself. A rollout watch can lag behind the next turn or
/// have ended with a previous board process.
pub(super) fn waiting_senders(
    home: &std::path::Path,
    key: DispatchSessionId,
) -> anyhow::Result<Vec<String>> {
    // A Claude session or a Codex window from before per-session servers
    // has no socket. A dangling socket link is a failed check.
    match std::fs::symlink_metadata(codex_server::socket(home, key)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        other => other?,
    };
    let thread = crate::models::message::binding(home, key).map_err(anyhow::Error::msg)?;
    let session = CodexSession::new(home, key, thread);
    Ok(codex_server::queued_text(&session)?
        .iter()
        .filter_map(|line| {
            let (header, _) = line.strip_prefix(MESSAGE_PREFIX)?.split_once("] ")?;
            let label = header
                .split_once(ANSWER_TO)
                .map_or(header, |(label, _)| label);
            Some(label.to_owned())
        })
        .collect())
}

fn watch_handoff(
    state: &McpState,
    waiting: WaitingMessage,
    task: Option<TaskId>,
    to: DispatchSessionId,
    from: String,
) {
    let db = state.db.clone();
    let tx = state.notify_tx.clone();
    tokio::spawn(async move {
        let live = || async {
            match task {
                None => orchestrator_is_live(&*db, to).await,
                Some(task) => db
                    .current_agent(task)
                    .await
                    .is_some_and(|agent| agent.is_live() && agent.dispatch_session_id == Some(to)),
            }
        };
        if let Err(reason) = waiting.arrive(live).await {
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
