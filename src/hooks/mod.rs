//! The Claude Code hook side of `HookDelivery` (`docs/specs/agent-health.allium`).
//!
//! Every hook fires as its own short-lived process, many times a second
//! across every live agent session. Such a process does exactly two things
//! here: turn its arguments into a [`wire::HookRequest`], and hand that to the
//! running board. It opens no store of its own — that is the whole point of
//! this module, and the entry-point tests in `tests/hooks.rs` hold the line so
//! a new hook kind cannot quietly reopen one.

pub mod wire;

use crate::unpoisoned::Unpoisoned;
use std::time::Duration;

use anyhow::{Context, Result};
use http_body_util::BodyExt;
use hyper_util::rt::TokioIo;

use crate::models::{BackgroundWork, EpicId, HookEventKind, NotificationKind, TaskId};
use wire::{
    Answer, HookRequest, HookResponse, ObserveOutcome, ObservedEvent, OrchestratorEvent, Question,
    HOOK_PATH,
};

/// How long a hook waits on the board before giving up on it.
///
/// A hook runs inside the agent's own tool call, which does not proceed until
/// the hook returns, so an unbounded wait would let one stalled board hang
/// every session on the machine. Before hooks went over HTTP the equivalent
/// bound was the local database's own busy timeout; this is what replaces it. The budget
/// covers the whole exchange — connect, request and response — because a
/// board that has accepted the connection but cannot answer is the case worth
/// bounding, and it is generous relative to the work (a loopback round trip
/// and one small row write) so that only a genuinely stuck board hits it.
const DELIVERY_TIMEOUT: Duration = Duration::from_secs(10);

/// The port a board with no port of its own claims, and the one a hook
/// assumes when nothing told it otherwise.
///
/// Declared beside the client that consumes it so the CLI surface states the
/// board-address contract once rather than per subcommand.
#[derive(Debug, Clone, Copy, clap::Args)]
pub struct BoardAddress {
    /// Port the running board serves its hook endpoint on. Matches the port
    /// `dispatch tui` was started with, which the board records in the
    /// settings its sessions are launched with.
    #[arg(long, env = "DISPATCH_PORT", default_value_t = crate::DEFAULT_PORT)]
    pub port: u16,
}

/// Deliver an observed event and report the outcome the way a hook must: a
/// delivery the board answered succeeds, whatever it answered; a board that
/// is not there fails, and the event is gone.
pub async fn deliver(port: u16, event: ObservedEvent) -> Result<()> {
    let task_id = event.task_id();
    match send(port, &HookRequest::Observe(event)).await? {
        HookResponse::Observed(ObserveOutcome::Applied) => Ok(()),
        HookResponse::Observed(ObserveOutcome::SessionStateApplied) => {
            // The mod suppresses repeats only with this explicit receipt.
            println!("applied");
            Ok(())
        }
        // A task that no longer exists still succeeds. The hook fires from a
        // session whose task may since have been deleted, and a
        // non-zero exit there would surface in the agent's own terminal for
        // something it cannot act on. It is named rather than skipped in
        // silence: reaching this arm means the board looked the row up before
        // it could decide anything, which is the half of `MissingTaskSucceeds`
        // that reports. The events that decide inside their own write never
        // produce this answer, so they stay quiet without a branch here.
        HookResponse::Observed(ObserveOutcome::TaskNotFound) => {
            if let Some(task_id) = task_id {
                eprintln!("Task {task_id} not found, skipping");
            }
            Ok(())
        }
        HookResponse::Observed(ObserveOutcome::Failed { reason }) => Err(anyhow::anyhow!(
            "the dispatch board rejected the hook: {reason}"
        )),
        other => Err(unexpected_answer(other)),
    }
}

/// `dispatch hook-orchestrator <name> <event>`'s event, parsed by clap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum OrchestratorHookEvent {
    /// Stop: the session completed a turn.
    Stop,
}

/// `dispatch hook-orchestrator <name> stop` (`OrchestratorHooks` in
/// `docs/specs/agent-health.allium`): an orchestrator's session completed a
/// turn. Delivered and judged as an observed event is.
pub async fn run_orchestrator_stop(port: u16, name: String) -> Result<()> {
    let request = HookRequest::ObserveOrchestrator(OrchestratorEvent::Stop { name });
    match send(port, &request).await? {
        HookResponse::Observed(ObserveOutcome::Applied | ObserveOutcome::TaskNotFound) => Ok(()),
        HookResponse::Observed(ObserveOutcome::Failed { reason }) => Err(anyhow::anyhow!(
            "the dispatch board rejected the hook: {reason}"
        )),
        other => Err(unexpected_answer(other)),
    }
}

fn unexpected_answer(response: HookResponse) -> anyhow::Error {
    anyhow::anyhow!("the dispatch board answered with {response:?}, which does not fit the request")
}

/// POST the request to the board and decode its answer.
///
/// Every error is "no board answered": unreachable, too slow, or answering
/// something this version cannot read. An answer the board *did* give travels
/// back intact for the caller to interpret, because the two kinds of hook act
/// on those answers differently.
async fn send(port: u16, request: &HookRequest) -> Result<HookResponse> {
    #[expect(
        clippy::disallowed_methods,
        reason = "the timeout becomes the error returned"
    )]
    tokio::time::timeout(DELIVERY_TIMEOUT, exchange(port, request))
        .await
        .unwrap_or_else(|_| {
            Err(anyhow::anyhow!(
                "the dispatch board on port {port} did not answer within {DELIVERY_TIMEOUT:?}"
            ))
        })
        .with_context(|| {
            format!(
                "could not reach the dispatch board on port {port} — \
                 the hook event was dropped. Is the board running?"
            )
        })
}

async fn exchange(port: u16, request: &HookRequest) -> Result<HookResponse> {
    post_json(port, HOOK_PATH, request).await
}

/// POST `request` as JSON to `path` on the board and decode the answer.
async fn post_json<Req, Resp>(port: u16, path: &str, request: &Req) -> Result<Resp>
where
    Req: serde::Serialize,
    Resp: serde::de::DeserializeOwned,
{
    let stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .with_context(|| format!("connecting to 127.0.0.1:{port}"))?;
    let (mut sender, connection) =
        hyper::client::conn::http1::handshake(TokioIo::new(stream)).await?;
    // The connection task drives the exchange; it ends when the response is
    // complete, which is why its result is not the one we report.
    tokio::spawn(async move {
        #[expect(
            clippy::let_underscore_must_use,
            reason = "the response, not the connection task, carries the outcome reported"
        )]
        let _ = connection.await;
    });

    let body = serde_json::to_vec(request)?;
    let http_request = hyper::Request::builder()
        .method(hyper::Method::POST)
        .uri(path)
        .header(hyper::header::HOST, "127.0.0.1")
        .header(hyper::header::CONTENT_TYPE, "application/json")
        .body(http_body_util::Full::new(hyper::body::Bytes::from(body)))?;

    let response = sender.send_request(http_request).await?;
    let status = response.status();
    let bytes = response.into_body().collect().await?.to_bytes();
    if !status.is_success() {
        anyhow::bail!(
            "the board answered {status}: {}",
            String::from_utf8_lossy(&bytes)
        );
    }
    serde_json::from_slice(&bytes).with_context(|| {
        format!(
            "decoding the board's answer: {}",
            String::from_utf8_lossy(&bytes)
        )
    })
}

/// A Stop payload's background work as `dispatch hook <id> stop` takes it:
/// one count per kind the hook script counts (`core.allium: BackgroundWork`).
/// Each defaults to zero, so a hook script that sends none, or a Claude Code
/// whose payload has no list, reads as nothing listed.
#[derive(Debug, Clone, Copy, Default, clap::Args)]
pub struct BackgroundArgs {
    /// Background shells in flight (a backgrounded Bash call, and `Monitor`).
    #[arg(long, default_value_t = 0)]
    pub shells: i64,
    /// Workflows in flight.
    #[arg(long, default_value_t = 0)]
    pub workflows: i64,
    /// MCP monitors in flight.
    #[arg(long, default_value_t = 0)]
    pub monitors: i64,
    /// MCP tasks (long MCP tool calls run as jobs) in flight.
    #[arg(long = "mcp-tasks", default_value_t = 0)]
    pub mcp_tasks: i64,
}

impl From<BackgroundArgs> for BackgroundWork {
    fn from(args: BackgroundArgs) -> Self {
        BackgroundWork {
            shells: args.shells.max(0),
            workflows: args.workflows.max(0),
            monitors: args.monitors.max(0),
            mcp_tasks: args.mcp_tasks.max(0),
        }
    }
}

/// `dispatch hook <id> <kind> [--kind <notification_kind>] [--shells N ...]`.
pub async fn run_event(
    port: u16,
    id: TaskId,
    kind: &str,
    notification_kind: Option<&str>,
    background: BackgroundWork,
    counts_unknown: bool,
) -> Result<()> {
    // The notification subtype (from `--kind`) is only meaningful for the
    // `notification` event; build it directly instead of parsing then
    // overwriting. An absent or unrecognised value stays `None`, which the
    // board maps to the raise/`needs_input` path for backward compatibility.
    let parsed = if kind == "notification" {
        HookEventKind::Notification(notification_kind.and_then(NotificationKind::parse))
    } else {
        HookEventKind::parse(kind).ok_or_else(|| {
            anyhow::anyhow!(
                "Invalid hook kind: {kind}. Valid: pre_tool_use, notification, stop, user_prompt_submit, session_busy, session_idle"
            )
        })?
    };
    let session = if matches!(parsed, HookEventKind::SessionState(_)) {
        Some(
            std::env::var("DISPATCH_SESSION_ID")?
                .parse()
                .map_err(anyhow::Error::msg)?,
        )
    } else {
        None
    };
    let occurred_at = match std::env::var("DISPATCH_HOOK_TIME_MS") {
        Ok(value) => {
            let millis = value.parse().context("invalid DISPATCH_HOOK_TIME_MS")?;
            Some(
                chrono::DateTime::from_timestamp_millis(millis)
                    .context("DISPATCH_HOOK_TIME_MS is out of range")?,
            )
        }
        Err(std::env::VarError::NotPresent) => None,
        Err(e) => return Err(e).context("invalid DISPATCH_HOOK_TIME_MS"),
    };
    deliver(
        port,
        ObservedEvent::Event {
            occurred_at,
            session,
            task_id: id,
            kind: parsed,
            // Only a Stop reads them; the board ignores them on any other kind.
            background,
            counts_unknown,
        },
    )
    .await
}

/// `dispatch hook-subagent <id> <action>`'s action, parsed at the boundary by
/// clap so `--help` enumerates the valid values and an unrecognised one is
/// rejected before anything is delivered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum SubagentAction {
    /// SubagentStart
    Start,
    /// SubagentStop
    Stop,
    /// SessionStart — drop every entry for the task without draining a
    /// deferred Stop.
    Clear,
}

/// `dispatch hook-subagent <id> start|stop|clear`.
pub async fn run_subagent(
    port: u16,
    id: TaskId,
    action: SubagentAction,
    agent_id: Option<String>,
    session_id: Option<String>,
) -> Result<()> {
    // `clear` (SessionStart) is deliberately the *non-draining* clear. A new,
    // resumed or cleared session means the previous turn is over, so a Stop
    // deferred by that turn is stale and must be voided rather than applied:
    // resume in particular keeps the task Running on purpose (see
    // `handle_retry_resume`), and draining here would strand it in Review
    // with a live agent and no UserPromptSubmit coming. The draining clear is
    // reached only from detach, whose rule owns no status of its own, and
    // never travels over the wire at all. See `ClearSubagentsOnSessionStart`
    // in `docs/specs/agent-health.allium`.
    if action == SubagentAction::Clear {
        return deliver(port, ObservedEvent::SubagentClear { task_id: id }).await;
    }
    // A start/stop with no agent_id/session_id carries no information — the
    // hook script already guards this, but a bare CLI call must not deliver a
    // half-formed event. It is dropped here, before any delivery is
    // attempted, so it neither reaches the board nor fails when none is
    // running.
    let (Some(agent_id), Some(session_id)) = (agent_id, session_id) else {
        return Ok(());
    };
    deliver(
        port,
        ObservedEvent::Subagent {
            task_id: id,
            agent_id,
            session_id,
            stop: action == SubagentAction::Stop,
        },
    )
    .await
}

/// `dispatch hook-peer-message <id> --target <to> --body <body>`: an observed
/// native `SendMessage` tool call (task #4098). The board stamps the sender's
/// (and, when resolvable, the target's) row and appends the sender's
/// trajectory entry — the only audit record a native `SendMessage` gets,
/// since it never reaches dispatch's own MCP server.
pub async fn run_peer_message(port: u16, id: TaskId, target: String, body: String) -> Result<()> {
    deliver(
        port,
        ObservedEvent::PeerMessage {
            task_id: id,
            target,
            body,
        },
    )
    .await
}

/// `dispatch hook-peer-message <id> … --undelivered`: the task's
/// `SendMessage` reached nobody. Records the send and returns what the board
/// says to tell the sender, if anything (`docs/specs/agent-health.allium`'s
/// `UndeliveredPeerMessage`). An unreachable board is an error, as for every
/// observer; a board that could not decide is one too, and the failed send
/// stands as Claude Code reported it.
pub async fn run_undelivered_peer_message(
    port: u16,
    id: TaskId,
    target: String,
    body: String,
) -> Result<Option<String>> {
    let question = Question::UndeliveredPeerMessage {
        task_id: id,
        target,
        body,
    };
    match send(port, &HookRequest::Ask(question)).await? {
        HookResponse::Answer(Answer::UndeliveredPeerMessage { hint }) => Ok(hint),
        HookResponse::Answer(Answer::Failed { reason }) => Err(anyhow::anyhow!(
            "the dispatch board could not record the undelivered message: {reason}"
        )),
        other => Err(unexpected_answer(other)),
    }
}

/// The JSON a `PostToolUse` hook prints on stdout to add `context` to the
/// tool result Claude reads.
pub fn post_tool_use_context(context: &str) -> String {
    serde_json::json!({
        "hookSpecificOutput": {
            "hookEventName": "PostToolUse",
            "additionalContext": context,
        }
    })
    .to_string()
}

/// Ask the running board on `port` for task `task_id`'s [`wire::PaneView`]
/// (agent-tree.allium: BoardPaneView). Every failure -- unreachable, too slow,
/// refused, an answer this version cannot read -- is an `Err` naming the
/// address tried, never an empty view.
pub async fn fetch_pane_view(port: u16, task_id: TaskId) -> Result<wire::PaneView> {
    ask_board(
        port,
        wire::PANE_VIEW_PATH,
        &wire::PaneViewRequest { task_id },
    )
    .await
}

/// Ask the running board on `port` for epic `epic_id`'s
/// [`wire::EpicPaneView`] (epic-pane.allium: BoardEpicPaneView). Every failure
/// is an `Err` naming the address tried, never an empty view.
pub async fn fetch_epic_pane_view(
    port: u16,
    epic_id: EpicId,
    pane: Option<String>,
) -> Result<wire::EpicPaneView> {
    ask_board(
        port,
        wire::EPIC_PANE_VIEW_PATH,
        &wire::EpicPaneViewRequest { epic_id, pane },
    )
    .await
}

/// Latest request to focus Decisions, shared by this board's runner and
/// pane endpoint. Keep it across failed reads and dropped replies. A new
/// board process generates fresh request ids even if the pane survives.
#[derive(Clone, Default)]
pub struct DecisionsRequests(
    std::sync::Arc<std::sync::Mutex<std::collections::BTreeMap<Option<EpicId>, DecisionsRequest>>>,
);

struct DecisionsRequest {
    pane: crate::models::PaneId,
    id: String,
}

impl DecisionsRequests {
    pub(crate) fn request(&self, epic: Option<EpicId>, pane: crate::models::PaneId) {
        self.0.lock_unpoisoned().insert(
            epic,
            DecisionsRequest {
                pane,
                id: uuid::Uuid::now_v7().to_string(),
            },
        );
    }

    pub(crate) fn for_pane(&self, epic: Option<EpicId>, pane: Option<&str>) -> Option<String> {
        self.0
            .lock_unpoisoned()
            .get(&epic)
            .filter(|request| Some(request.pane.as_str()) == pane)
            .map(|request| request.id.clone())
    }
}

/// Ask the running board on `port` for its board orchestrator's pane's
/// [`wire::BoardPaneView`] (epic-pane.allium: BoardBoardPaneView). Every
/// failure is an `Err` naming the address tried, never an empty view.
pub async fn fetch_board_pane_view(port: u16, pane: Option<String>) -> Result<wire::BoardPaneView> {
    ask_board(
        port,
        wire::BOARD_PANE_VIEW_PATH,
        &wire::BoardPaneViewRequest { pane },
    )
    .await
}

/// One companion-pane call to the board on `port`, bounded by
/// [`DELIVERY_TIMEOUT`]. Every failure names the address tried.
async fn ask_board<Req, Resp>(port: u16, path: &str, request: &Req) -> Result<Resp>
where
    Req: serde::Serialize,
    Resp: serde::de::DeserializeOwned,
{
    #[expect(
        clippy::disallowed_methods,
        reason = "the timeout becomes the error returned"
    )]
    tokio::time::timeout(DELIVERY_TIMEOUT, post_json(port, path, request))
        .await
        .unwrap_or_else(|_| Err(anyhow::anyhow!("no answer within {DELIVERY_TIMEOUT:?}")))
        .with_context(|| format!("could not reach the dispatch board on 127.0.0.1:{port}"))
}

/// Ask the running board on `port` to resume task `task_id`'s detached agent
/// (agent-tree.allium: BoardPaneView.resume_agent). A refusal is an answer;
/// only a board that could not be reached or read is an `Err`.
pub async fn request_pane_resume(port: u16, task_id: TaskId) -> Result<wire::PaneResumeAnswer> {
    ask_board(
        port,
        wire::PANE_RESUME_PATH,
        &wire::PaneResumeRequest { task_id },
    )
    .await
}

/// Send the operator's answer to waiting item `request.item_id` to the
/// board on `port` (epic-pane.allium: BoardEpicPaneView.answer_item). A
/// refusal is an answer; only a board that could not be reached or read is
/// an `Err`.
pub async fn send_item_answer(
    port: u16,
    request: &wire::EpicPaneAnswerRequest,
) -> Result<wire::PaneItemAnswer> {
    ask_board(port, wire::EPIC_PANE_ANSWER_PATH, request).await
}

/// What the PR gate decided. Returned rather than acted on, so the exit code
/// stays the caller's to choose — see `run_pr_gate`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GateVerdict {
    /// First attempt for this task: show the reminder, block the tool call.
    Block(String),
    /// Let the attempt through.
    Allow,
}

/// `dispatch pr-gate <id>`: the one hook whose answer the tool call waits on.
///
/// Unlike the observers it cannot simply drop its delivery when no board
/// answers, because its job *is* to answer. It **fails open**: only a
/// first-attempt verdict blocks. An unreachable board, a board that could not
/// decide and an answer this version cannot read all return `Err`, which the
/// caller reports and exits with a code Claude Code treats as allow; what it
/// must not do is stand between an agent and its submission. The gate is a one-time reminder
/// rather than enforcement, which is what makes that trade the right way
/// round. See `PrLearningsGate` in `docs/specs/pr-workflow.allium`.
pub async fn run_pr_gate(port: u16, id: TaskId) -> Result<GateVerdict> {
    match send(port, &HookRequest::Ask(Question::PrGate { task_id: id })).await? {
        HookResponse::Answer(Answer::PrGate { reminder }) => Ok(match reminder {
            Some(text) => GateVerdict::Block(text),
            None => GateVerdict::Allow,
        }),
        HookResponse::Answer(Answer::Failed { reason }) => Err(anyhow::anyhow!(
            "the dispatch board could not decide the PR gate: {reason}"
        )),
        other => Err(unexpected_answer(other)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The payload must survive a round-trip through JSON with its subtype
    /// intact: the board decides `needs_input` from it, and a subtype lost in
    /// transit would look exactly like an older Claude Code that never sent
    /// one.
    #[test]
    fn a_notification_subtype_survives_the_wire() {
        let request = HookRequest::Observe(ObservedEvent::Event {
            occurred_at: None,
            session: None,
            task_id: TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f200007),
            kind: HookEventKind::Notification(Some(NotificationKind::AuthSuccess)),
            background: crate::models::BackgroundWork::default(),
            counts_unknown: false,
        });
        let json = serde_json::to_string(&request).unwrap();
        assert_eq!(
            serde_json::from_str::<HookRequest>(&json).unwrap(),
            request,
            "json was: {json}"
        );
    }

    /// A Stop's background work survives the wire, and a Stop with none is
    /// sent exactly as before the field existed, so a board on an older build
    /// still accepts it and this board reads an older hook's Stop as one with
    /// nothing listed.
    #[test]
    fn a_stops_background_work_is_on_the_wire_only_when_there_is_some() {
        let with = HookRequest::Observe(ObservedEvent::Event {
            occurred_at: None,
            session: None,
            task_id: TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f200007),
            kind: HookEventKind::Stop,
            background: BackgroundWork {
                shells: 2,
                ..BackgroundWork::default()
            },
            counts_unknown: false,
        });
        let json = serde_json::to_string(&with).unwrap();
        assert_eq!(serde_json::from_str::<HookRequest>(&json).unwrap(), with);

        let without = HookRequest::Observe(ObservedEvent::Event {
            occurred_at: None,
            session: None,
            task_id: TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f200007),
            kind: HookEventKind::Stop,
            background: BackgroundWork::default(),
            counts_unknown: false,
        });
        let json = serde_json::to_string(&without).unwrap();
        assert!(!json.contains("background"), "json was: {json}");
        assert_eq!(serde_json::from_str::<HookRequest>(&json).unwrap(), without);
    }

    /// A Stop marked counts-unknown keeps its mark across the wire, and an
    /// unmarked one leaves the field off, so an older board still accepts it.
    #[test]
    fn a_stops_counts_unknown_mark_is_on_the_wire_only_when_set() {
        let marked = HookRequest::Observe(ObservedEvent::Event {
            occurred_at: None,
            session: None,
            task_id: TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f200007),
            kind: HookEventKind::Stop,
            background: BackgroundWork::default(),
            counts_unknown: true,
        });
        let json = serde_json::to_string(&marked).unwrap();
        assert_eq!(serde_json::from_str::<HookRequest>(&json).unwrap(), marked);

        let plain = HookRequest::Observe(ObservedEvent::Event {
            occurred_at: None,
            session: None,
            task_id: TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f200007),
            kind: HookEventKind::Stop,
            background: BackgroundWork::default(),
            counts_unknown: false,
        });
        let json = serde_json::to_string(&plain).unwrap();
        assert!(!json.contains("counts_unknown"), "json was: {json}");
        assert_eq!(serde_json::from_str::<HookRequest>(&json).unwrap(), plain);
    }

    /// Counts below zero read as zero.
    #[test]
    fn background_args_parse_into_counts_and_never_go_negative() {
        let work = BackgroundWork::from(BackgroundArgs {
            shells: 2,
            workflows: -1,
            monitors: 0,
            mcp_tasks: 3,
        });
        assert_eq!(
            work,
            BackgroundWork {
                shells: 2,
                workflows: 0,
                monitors: 0,
                mcp_tasks: 3,
            }
        );
    }

    /// An observation and a question are different deliveries on the wire, so
    /// the board cannot mistake one for the other.
    #[test]
    fn an_observation_and_a_question_are_distinct_on_the_wire() {
        let observed = serde_json::to_string(&HookRequest::Observe(ObservedEvent::SubagentClear {
            task_id: TaskId(1),
        }))
        .unwrap();
        let asked =
            serde_json::to_string(&HookRequest::Ask(Question::PrGate { task_id: TaskId(1) }))
                .unwrap();
        assert_ne!(observed, asked);
    }

    /// A task id is a bare number on the wire. The hook binary on `PATH` need
    /// not be the build the board runs, so the JSON shape must not change
    /// with the Rust type that carries the id.
    #[test]
    fn a_task_id_is_a_uuid_string_on_the_wire() {
        let observed = HookRequest::Observe(ObservedEvent::SubagentClear {
            task_id: TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f200007),
        });
        let json = r#"{"hook":"observe","event":"subagent_clear","task_id":"0194ed5b-f38a-71a7-93fe-7d246f200007"}"#;
        assert_eq!(serde_json::to_string(&observed).unwrap(), json);
        assert_eq!(serde_json::from_str::<HookRequest>(json).unwrap(), observed);

        let pane = wire::PaneViewRequest {
            task_id: TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f200009),
        };
        let json = r#"{"task_id":"0194ed5b-f38a-71a7-93fe-7d246f200009"}"#;
        assert_eq!(serde_json::to_string(&pane).unwrap(), json);
        assert_eq!(
            serde_json::from_str::<wire::PaneViewRequest>(json).unwrap(),
            pane
        );
    }

    #[test]
    fn every_observation_reports_its_task() {
        assert_eq!(
            ObservedEvent::PeerMessage {
                task_id: TaskId(42),
                target: "task-1".into(),
                body: "x".into(),
            }
            .task_id(),
            Some(TaskId(42))
        );
    }
}
