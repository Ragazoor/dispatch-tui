//! The hook delivery payload, shared by the hook process that sends it and
//! the board handler that applies it.
//!
//! One tagged request rather than one endpoint per hook kind: the hook side
//! has exactly one place that builds a request and one that sends it, and the
//! board side has one handler. See `HookDelivery` in
//! `docs/specs/agent-health.allium`.
//!
//! The top-level split is the one distinction that matters to every layer: a
//! hook either **observes** something that already happened, or **asks** a
//! question whose answer the agent's tool call is waiting on. They differ in
//! what an unreachable board costs — an observation is dropped, a question
//! has to be decided anyway — so keeping them apart in the types means no
//! layer carries an arm for an answer it cannot receive.

use serde::{Deserialize, Serialize};

use crate::models::{BackgroundWork, EpicId, HookEventKind, SubagentEvent, TaskId};

/// The path the board serves hook deliveries on, beside `/mcp`.
pub const HOOK_PATH: &str = "/hook";

/// One hook delivery, already parsed. Every field the board needs is decided
/// in the hook process, which does no I/O of its own to decide them — an
/// unparseable argument fails there, before delivery.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "hook", rename_all = "snake_case")]
pub enum HookRequest {
    /// Something happened; record it. The tool call does not wait on this.
    Observe(ObservedEvent),
    /// Something needs deciding before the tool call may proceed.
    Ask(Question),
    /// Something happened in an orchestrator's session (`OrchestratorHooks`
    /// in `docs/specs/agent-health.allium`). Kept apart from [`Observe`]
    /// because an orchestrator is no task: every [`ObservedEvent`] names one.
    ///
    /// [`Observe`]: HookRequest::Observe
    ObserveOrchestrator(OrchestratorEvent),
}

/// An orchestrator session's hook event. Answered as an observation is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum OrchestratorEvent {
    /// `dispatch hook-orchestrator <name> stop`: its session completed a turn.
    Stop { name: String },
}

/// A hook event the board records. Nothing the agent does depends on the
/// answer, which is what lets an unreachable board drop one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum ObservedEvent {
    /// `dispatch hook <id> <kind>`: a timestamp-or-status signal.
    Event {
        task_id: TaskId,
        kind: HookEventKind,
        /// Hook entry time, before parsing or waiting for the board.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        occurred_at: Option<chrono::DateTime<chrono::Utc>>,
        /// Launch identity for a busy/idle report.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<crate::models::DispatchSessionId>,
        /// A Stop's background work, counted by kind (`--shells` and the rest).
        /// Left off the wire when nothing is listed, so a Stop with none reads
        /// exactly as it did before the field: a board on an older build
        /// still accepts it, and this board reads an older hook's Stop as one
        /// with nothing listed.
        #[serde(default, skip_serializing_if = "BackgroundWork::is_none")]
        background: BackgroundWork,
        /// The hook script could not read the Stop's background list
        /// (`--counts-unknown`; `agent-health.allium: HookStop`). Left off the
        /// wire when false, like `background`.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        counts_unknown: bool,
    },
    /// `dispatch hook-subagent <id> start|stop`.
    ///
    /// Carries the identifiers rather than a [`SubagentEvent`], which also has
    /// a `Clear` variant that only ever arises in-process (from detach) and so
    /// must not be representable on the wire. The board builds the
    /// [`SubagentEvent`] from these.
    Subagent {
        task_id: TaskId,
        agent_id: String,
        session_id: String,
        /// `false` is a start, `true` a stop. The two differ in nothing but
        /// which end of the subagent's life they mark.
        stop: bool,
    },
    /// `dispatch hook-subagent <id> clear` — the non-draining clear that
    /// `SessionStart` produces. A different event from a subagent stopping,
    /// not a third value of one: it voids a deferred Stop where a stop would
    /// apply it.
    SubagentClear { task_id: TaskId },
    /// `dispatch hook-peer-message <id> --target <to> --body <body>`.
    PeerMessage {
        task_id: TaskId,
        target: String,
        body: String,
    },
    /// A key pressed in an agent-tree, diff or orchestrator's pane that took
    /// effect: the row's action id and the key as the board records it. The
    /// pane has no store connection, so the board records the usage event
    /// (`PanesRecordUsageLikeTheBoard` in `docs/specs/keybindings.allium`).
    /// It names no task: usage is recorded per key, and an orchestrator's
    /// pane has none.
    PaneKey { action: String, key: String },
}

impl ObservedEvent {
    /// The task the observation is about; `None` for a pane keypress.
    pub fn task_id(&self) -> Option<TaskId> {
        match self {
            Self::Event { task_id, .. }
            | Self::Subagent { task_id, .. }
            | Self::SubagentClear { task_id }
            | Self::PeerMessage { task_id, .. } => Some(*task_id),
            Self::PaneKey { .. } => None,
        }
    }

    /// The board-side event this records, for the two kinds that carry one.
    pub fn subagent_event(agent_id: String, session_id: String, stop: bool) -> SubagentEvent {
        if stop {
            SubagentEvent::Stop {
                agent_id,
                session_id,
            }
        } else {
            SubagentEvent::Start {
                agent_id,
                session_id,
            }
        }
    }
}

/// A hook the agent's tool call is blocked on. See `PrLearningsGate` in
/// `docs/specs/pr-workflow.allium`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "question", rename_all = "snake_case")]
pub enum Question {
    /// `dispatch pr-gate <id>`: may this task create its PR yet?
    PrGate { task_id: TaskId },
    /// `dispatch hook-peer-message <id> --target <to> --body <body>
    /// --undelivered`: the task's `SendMessage` reached nobody. What should
    /// the sender be told? See `UndeliveredPeerMessage` in
    /// `docs/specs/agent-health.allium`. Asked rather than observed because
    /// the sender reads the answer; the board still records the send, as it
    /// does for [`ObservedEvent::PeerMessage`].
    UndeliveredPeerMessage {
        task_id: TaskId,
        target: String,
        body: String,
    },
}

impl Question {
    pub fn task_id(&self) -> TaskId {
        match self {
            Self::PrGate { task_id } | Self::UndeliveredPeerMessage { task_id, .. } => *task_id,
        }
    }
}

/// What the board did with a delivery. Mirrors [`HookRequest`], so a caller
/// that sent one kind cannot be handed the other's answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum HookResponse {
    Observed(ObserveOutcome),
    Answer(Answer),
}

/// What became of an observed event. Every variant is a successful delivery:
/// the board answered. Only a board that answered nothing at all is a failure,
/// and that is the caller's own verdict, not one of these.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum ObserveOutcome {
    /// Quiet acknowledgement. Includes a task observation dropped while
    /// rows are incomplete (IncompleteTaskReadIsQuiet).
    Applied,
    /// The store accepted a busy/idle report for the current session.
    SessionStateApplied,
    /// The task named by the event does not exist on this board. Not an error
    /// the agent can act on — see `MissingTaskSucceeds` in
    /// `docs/specs/agent-health.allium`.
    TaskNotFound,
    /// The board could not record it. Carries the reason to report.
    Failed { reason: String },
}

// ---------------------------------------------------------------------------
// BoardPaneView (agent-tree.allium): what the board answers a companion pane.
// ---------------------------------------------------------------------------

/// The path the board answers a companion pane's read on, beside `/mcp` and
/// [`HOOK_PATH`]. POST, with a [`PaneViewRequest`] body; the answer is a
/// [`PaneView`].
pub const PANE_VIEW_PATH: &str = "/pane-view";

/// A pane renderer's question: what does the board hold for this task?
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneViewRequest {
    pub task_id: TaskId,
}

/// `agent-tree.allium`'s `PaneView`: the pane's task, when the board's rows
/// hold it, every task with a live agent window, and every task whose agent is
/// detached.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneView {
    /// Null until the board's rows hold the task -- "not arrived yet", which
    /// is not the same answer as "arrived without a worktree".
    pub task: Option<PaneTask>,
    /// Exactly the tasks `Task::is_live_agent` holds for in the board's rows,
    /// narrowed by the board filter (`LiveIsTheBoardsOwnDefinition`,
    /// `ListsFollowTheBoardFilter`).
    pub live_agents: Vec<PaneAgent>,
    /// Exactly the tasks `Task::is_detached` holds for in the board's rows
    /// (`DetachedIsTheBoardsOwnDefinition`), each with no `tmux_window`.
    /// A separate list rather than a flag on [`PaneAgent`] so a pane that
    /// predates it ignores it, and lists the attached agents as before;
    /// absent from a board that predates it.
    #[serde(default)]
    pub detached_agents: Vec<PaneAgent>,
    /// How many attached and detached agents the board's repo filter and epic
    /// hide-list left out of the two lists (`ListsFollowTheBoardFilter`).
    /// Zero from a board that predates the filter, which left none out.
    #[serde(default)]
    pub hidden_agents: usize,
    /// How many of `hidden_agents` are detached (`ListsFollowTheBoardFilter`).
    /// Zero from a board that predates it, so such a pane names every hidden
    /// agent under either agents filter.
    #[serde(default)]
    pub hidden_detached_agents: usize,
    /// The live orchestrators the epic hide-list admits
    /// (`OrchestratorsAreTheLiveOnes`). Empty from a board that
    /// predates them, and ignored by a pane that does.
    #[serde(default)]
    pub orchestrators: Vec<PaneOrchestrator>,
    /// The board's saved epic hide-list cannot be read, so the lists are
    /// narrowed by the repo filter alone (`ListsFollowTheBoardFilter`).
    /// False from a board that predates it.
    #[serde(default)]
    pub hide_list_unreadable: bool,
}

/// One listed orchestrator, as much as its row draws and jumps to
/// (`agent-tree.allium: OrchestratorLeadsItsEpicGroup`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneOrchestrator {
    pub name: String,
    pub tmux_window: String,
    /// The orchestrated epic, whose group the row leads.
    pub epic: PaneEpic,
}

/// `agent-tree.allium`'s `PaneTask`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneTask {
    pub worktree: Option<String>,
    pub base_branch: String,
}

/// One listed agent, as much of the task as the agents section draws and
/// jumps to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneAgent {
    pub id: TaskId,
    pub title: String,
    /// The task's recorded tmux window: always present for a live agent, and
    /// absent for a detached one, which has none. Only ever absent in
    /// `detached_agents`, a list a pane that predates it ignores.
    #[serde(default)]
    pub tmux_window: Option<String>,
    /// The name of the task's current agent, the word the section shows in
    /// place of its id (`agent-tree.allium: AgentRowShowsAgentName`). Empty
    /// from a board that predates agent names, or for a task with no current
    /// agent.
    #[serde(default)]
    pub agent_name: String,
    /// The task's own epic, which the section groups agents under
    /// (`agent-tree.allium: AgentListGroupsByEpic`). Absent for a task with
    /// no epic, and from a board that predates grouping.
    #[serde(default)]
    pub epic: Option<PaneEpic>,
}

/// The epic a [`PaneAgent`] belongs to, as its group header draws it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneEpic {
    pub id: EpicId,
    /// The epic's own title, as the one segment. The header names only the
    /// epic itself (`agent-tree.allium`, `AgentListGroupsByEpic`). The field
    /// keeps its name and list shape from when it carried the ancestor path,
    /// and the pane draws its last segment, so a pane and board of different
    /// builds still agree.
    pub breadcrumb: Vec<String>,
    /// The epic's ancestors, root first, so the section can lay its groups
    /// out as the epic tree (`agent-tree.allium`, `AgentListGroupsByEpic`).
    /// Empty for a root epic, and from a board that predates the tree
    /// layout: every group then reads as top-level.
    #[serde(default)]
    pub ancestors: Vec<PaneEpicRef>,
}

/// One ancestor of a [`PaneEpic`]: enough to draw its header.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneEpicRef {
    pub id: EpicId,
    pub title: String,
}

// ---------------------------------------------------------------------------
// BoardEpicPaneView (epic-pane.allium): what the board answers an
// orchestrator's pane.
// ---------------------------------------------------------------------------

/// The path the board answers an orchestrator's pane on, beside
/// [`PANE_VIEW_PATH`]. POST, with an [`EpicPaneViewRequest`] body; the answer
/// is an [`EpicPaneView`].
pub const EPIC_PANE_VIEW_PATH: &str = "/epic-pane-view";

/// An orchestrator's pane's question: what is open in this epic?
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EpicPaneViewRequest {
    pub epic_id: EpicId,
}

/// `epic-pane.allium`'s `EpicPaneView`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EpicPaneView {
    /// The epic's title; absent when the board does not hold the epic.
    pub epic_title: Option<String>,
    /// The Epic view's rows, grouped by stage and in the board's card order.
    pub rows: Vec<EpicPaneTask>,
    /// The Agents view's answer, as a task's pane gets it, with no task.
    pub agents: PaneView,
    /// The Decisions view's items. Absent from a board older than the pane.
    #[serde(default)]
    pub items: Vec<EpicPaneItem>,
}

pub use crate::models::{EpicPaneAnswerRequest, EpicPaneItem, EpicPaneItemAnswer};

// ---------------------------------------------------------------------------
// BoardBoardPaneView (epic-pane.allium): what the board answers the board
// orchestrator's pane. Its answers go to [`EPIC_PANE_ANSWER_PATH`].
// ---------------------------------------------------------------------------

/// The path the board answers the board orchestrator's pane on. POST, with
/// a [`BoardPaneViewRequest`] body; the answer is a [`BoardPaneView`].
pub const BOARD_PANE_VIEW_PATH: &str = "/board-pane-view";

/// The pane identifies itself so a replacement never acts on an old I press.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoardPaneViewRequest {
    pub pane: Option<String>,
}

/// `epic-pane.allium`'s `BoardPaneView`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoardPaneView {
    /// Latest I press for this pane. Repeated reads must not override a manual switch.
    pub decisions_request: Option<String>,
    pub rows: Vec<BoardPaneOrchestrator>,
    pub slots_taken: usize,
    pub limit: usize,
    /// The inbox's items, in its order.
    pub items: Vec<EpicPaneItem>,
    /// For each item, the inbox group that holds it.
    pub groups: Vec<crate::models::InboxGroupLabel>,
    /// `waits_on_operator`'s count: the view the pane opens on.
    pub waiting: usize,
}

/// One row of the board orchestrator's pane's Agents view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoardPaneOrchestrator {
    pub name: String,
    pub epic_title: String,
    pub state: String,
    pub waiting: usize,
    /// Its window while it is live; a down one has none.
    pub tmux_window: Option<String>,
}

/// The path an orchestrator's pane sends the operator's answer to an item
/// on, beside [`EPIC_PANE_VIEW_PATH`]. POST, with an
/// [`EpicPaneAnswerRequest`] body; the answer is a [`PaneItemAnswer`]
/// (`BoardEpicPaneView.answer_item` in `docs/specs/epic-pane.allium`).
pub const EPIC_PANE_ANSWER_PATH: &str = "/epic-pane-answer";

/// `epic-pane.allium`'s `PaneItemAnswer`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "answer", rename_all = "snake_case")]
pub enum PaneItemAnswer {
    Accepted,
    /// `reason` is worded for the pane's notice.
    Refused {
        reason: String,
    },
}

/// One row of the Epic view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EpicPaneTask {
    pub id: TaskId,
    pub agent_name: String,
    pub title: String,
    pub stage: crate::models::EpicPaneStage,
    /// The board's word for the sub-status; absent for a ready row.
    pub sub_status: Option<String>,
    pub waiting: bool,
    /// The agent's window when it has one.
    pub tmux_window: Option<String>,
    /// Running or in review with a worktree and no window: Space resumes it.
    pub detached: bool,
}

/// The path a companion pane asks the board to resume a detached agent on,
/// beside [`PANE_VIEW_PATH`]. POST, with a [`PaneResumeRequest`] body; the
/// answer is a [`PaneResumeAnswer`]. See `BoardPaneView.resume_agent` and
/// `ResumeIsTheBoardsOwnResume` in `docs/specs/agent-tree.allium`.
pub const PANE_RESUME_PATH: &str = "/pane-resume";

/// A pane's request: resume this detached agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneResumeRequest {
    pub task_id: TaskId,
}

/// `agent-tree.allium`'s `PaneResumeAnswer`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "answer", rename_all = "snake_case")]
pub enum PaneResumeAnswer {
    /// The board raised `ResumeTask`; the launch is its to finish.
    Accepted,
    /// The board refused. `reason` is worded for the pane's notice.
    Refused { reason: String },
}

/// The board's answer to a [`Question`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "answer", rename_all = "snake_case")]
pub enum Answer {
    /// The PR gate's verdict. `reminder` carries the text to show when this is
    /// the first attempt, and is absent when the attempt may simply proceed.
    ///
    /// The **board** supplies the wording, not the hook process: the hook
    /// binary is whichever `dispatch` is on `PATH`, which need not be the
    /// build the board is running, so a reminder composed by the courier
    /// would let a stale installed binary silently override the deciding
    /// board's text.
    PrGate { reminder: Option<String> },
    /// What to tell an agent whose `SendMessage` reached nobody: how to wake
    /// the target, or why it cannot be woken. Absent when `to` names no task
    /// on this board, so Claude Code's own error stands alone. Worded by the
    /// board for the reason [`Answer::PrGate`] is.
    UndeliveredPeerMessage { hint: Option<String> },
    /// The board could not decide. The gate treats this as permission to
    /// proceed — see `PrLearningsGate` in `docs/specs/pr-workflow.allium`.
    Failed { reason: String },
}

#[cfg(test)]
mod pane_epic_tests {
    use super::*;

    /// A board that predates the tree layout sends no ancestors; the pane
    /// then reads every group as top-level (agent-tree.allium:
    /// AgentListGroupsByEpic).
    #[test]
    fn a_pane_view_without_orchestrators_reads_as_none() {
        let view: PaneView =
            serde_json::from_str(r#"{"task":null,"live_agents":[]}"#).expect("parse");
        assert!(view.orchestrators.is_empty());
    }

    /// A task pane started before the keypress stopped naming its task still
    /// sends `task_id`; the board reads it all the same.
    #[test]
    fn a_pane_keypress_that_still_names_its_task_reads() {
        let event: ObservedEvent = serde_json::from_str(
            r#"{"event":"pane_key","task_id":4,"action":"exit_pane","key":"q"}"#,
        )
        .expect("parse");
        assert_eq!(
            event,
            ObservedEvent::PaneKey {
                action: "exit_pane".into(),
                key: "q".into()
            }
        );
    }

    #[test]
    fn a_pane_epic_without_ancestors_reads_as_top_level() {
        let epic: PaneEpic = serde_json::from_str(
            r#"{"id":"0194ed5b-f38a-71a7-93fe-7d246f200003","breadcrumb":["Three"]}"#,
        )
        .expect("parse");
        assert!(epic.ancestors.is_empty());
    }
}
