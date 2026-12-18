//! The orchestrator switch on an epic and the ready mark on a backlog task
//! (`core.allium: EpicOrchestration`, `ReadyMark`).

use chrono::{DateTime, Utc};

use crate::define_str_enum;

use super::{EpicId, TaskId};

/// `orchestrators.allium: config.orchestrator_summary_wait`.
pub fn orchestrator_summary_wait() -> chrono::Duration {
    chrono::Duration::minutes(30)
}

/// `core.allium: LogEntryKind`: what an orchestrator's log entry records.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogEntryKind {
    StartedTask,
    ClosedTask,
    Answered,
    PassedOn,
    ActedOnTrouble,
    Session,
    Summary,
    Review,
}

define_str_enum!(LogEntryKind, "log entry kind" {
    StartedTask => "started_task",
    ClosedTask => "closed_task",
    Answered => "answered",
    PassedOn => "passed_on",
    ActedOnTrouble => "acted_on_trouble",
    Session => "session",
    Summary => "summary",
    Review => "review",
});

/// `core.allium: OrchestratorLogEntry`: one line of an orchestrated epic's
/// log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrchestratorLogEntry {
    pub id: i64,
    pub epic_id: EpicId,
    pub host: String,
    pub at: DateTime<Utc>,
    pub kind: LogEntryKind,
    pub task_id: Option<TaskId>,
    pub text: String,
    pub question: Option<String>,
    pub trouble: Option<String>,
}

/// `core.allium: EpicNote`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EpicNote {
    pub id: i64,
    pub epic_id: EpicId,
    /// Written, never compared (ADR 0007).
    pub host: String,
    pub text: String,
    pub done: bool,
    pub written_at: DateTime<Utc>,
}

/// `core.allium: WaitingItem`: something that waits for the operator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaitingItem {
    pub id: i64,
    /// `None` on the board orchestrator's own item (`is_own_item`).
    pub epic_id: Option<EpicId>,
    pub host: String,
    pub task_id: Option<TaskId>,
    pub about: String,
    pub tried: String,
    /// Empty on an item with no options.
    pub options: Vec<ItemOption>,
    /// Empty on an item with options.
    pub recommendation: String,
    pub raised_at: DateTime<Utc>,
    pub answer: Option<ItemAnswer>,
    /// When the item notified the operator.
    pub notified_at: Option<DateTime<Utc>>,
    pub resolved_at: Option<DateTime<Utc>>,
}

/// `core.allium: WaitingItemOption`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ItemOption {
    pub label: String,
    pub leads_to: String,
    pub recommended: bool,
}

/// The answer to an item (`orchestrators.allium:
/// OperatorAnswersAWaitingItem`): an option, counted from 1, a text, or
/// both, who gave it and the rule a board orchestrator's answer cites.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemAnswer {
    pub at: DateTime<Utc>,
    pub option: Option<u32>,
    pub text: Option<String>,
    pub by: AnsweredBy,
    pub rule: Option<String>,
}

/// `core.allium: AnsweredBy`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnsweredBy {
    Operator,
    BoardOrchestrator,
    OperatorInBoardChat,
}

define_str_enum!(AnsweredBy, "answerer" {
    Operator => "operator",
    BoardOrchestrator => "board_orchestrator",
    OperatorInBoardChat => "operator_in_board_chat",
});

/// The about text the store gives an orchestrator's keeps-dying item.
pub const KEEPS_DYING_ABOUT: &str = "the orchestrator's session died twice in a row";

impl WaitingItem {
    pub fn is_open(&self) -> bool {
        self.resolved_at.is_none()
    }

    /// `core.allium: WaitingItem.waits_for_operator`.
    pub fn waits_for_operator(&self) -> bool {
        self.is_open() && self.answer.is_none()
    }

    /// `core.allium: WaitingItem.is_own_item`: the board orchestrator's own.
    pub fn is_own_item(&self) -> bool {
        self.epic_id.is_none()
    }

    /// `orchestrators.allium: OrchestratorThatKeepsDyingWaitsForTheOperator`'s
    /// item: epic-wide, about [`KEEPS_DYING_ABOUT`].
    pub fn is_keeps_dying_item(&self) -> bool {
        self.epic_id.is_some() && self.task_id.is_none() && self.about == KEEPS_DYING_ABOUT
    }

    /// The option numbered `number`, counted from 1.
    pub fn option(&self, number: u32) -> Option<&ItemOption> {
        option_at(&self.options, number)
    }
}

/// The option numbered `number` of `options`, counted from 1.
pub fn option_at(options: &[ItemOption], number: u32) -> Option<&ItemOption> {
    (number as usize)
        .checked_sub(1)
        .and_then(|i| options.get(i))
}

/// `core.allium: StartRule`: whether orchestrators may mark tasks ready.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartRule {
    MarkedOnly,
    MayMarkReady,
}

define_str_enum!(StartRule, "start rule" {
    MarkedOnly => "marked_only",
    MayMarkReady => "may_mark_ready",
});

impl StartRule {
    pub const ALL: &'static [StartRule] = &[StartRule::MarkedOnly, StartRule::MayMarkReady];
}

/// `core.allium: ReadyMarker`: who set a ready mark.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadyMarker {
    Operator,
    Agent,
}

define_str_enum!(ReadyMarker, "ready marker" {
    Operator => "operator",
    Agent => "agent",
});

/// `core.allium: config.orchestrator_max_parallel`, the limit of an epic that
/// sets none: the store's, which refuses a start past it.
pub const DEFAULT_ORCHESTRATOR_LIMIT: i64 = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EpicOrchestration {
    pub epic_id: EpicId,
    /// Written, never compared (ADR 0007).
    pub host: String,
    pub start_rule: StartRule,
    /// `None` follows [`DEFAULT_ORCHESTRATOR_LIMIT`].
    pub max_parallel: Option<i64>,
    pub switched_on_at: DateTime<Utc>,
    /// Opaque request token from the store, empty when no close is pending.
    pub closing_requested_at: String,
}

impl EpicOrchestration {
    pub fn limit(&self) -> i64 {
        self.max_parallel.unwrap_or(DEFAULT_ORCHESTRATOR_LIMIT)
    }
}

/// `core.allium: Orchestrator`: an orchestrated epic's orchestrator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Orchestrator {
    pub migrated_directory: String,
    pub dispatch_session_id: Option<super::DispatchSessionId>,
    pub id: i64,
    pub epic_id: EpicId,
    pub host: String,
    pub name: String,
    pub tmux_window: Option<super::TmuxWindow>,
    pub started_at: Option<DateTime<Utc>>,
    pub restarted_once: bool,
    pub session_died: bool,
    pub last_turn_at: Option<DateTime<Utc>>,
    pub restart_asked_at: Option<DateTime<Utc>>,
}

impl Orchestrator {
    pub fn is_live(&self) -> bool {
        self.tmux_window.is_some()
    }

    /// `orchestrators.allium: restart_due`.
    pub fn restart_due(&self) -> bool {
        matches!((self.restart_asked_at, self.last_turn_at), (Some(asked), Some(turn)) if turn > asked)
    }

    /// Down for good: its one restart is spent, so nothing starts it until
    /// someone does (`orchestrators.allium:
    /// OrchestratorThatKeepsDyingWaitsForTheOperator`).
    pub fn is_down(&self) -> bool {
        !self.is_live() && self.restarted_once && self.session_died
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadyMark {
    pub task_id: TaskId,
    pub marked_by: ReadyMarker,
    /// The marking agent's name when `marked_by` is [`ReadyMarker::Agent`].
    pub agent_name: Option<String>,
    pub marked_at: DateTime<Utc>,
}

impl ReadyMark {
    pub fn by_operator(task_id: TaskId, marked_at: DateTime<Utc>) -> Self {
        Self {
            task_id,
            marked_by: ReadyMarker::Operator,
            agent_name: None,
            marked_at,
        }
    }
}

/// What the board draws of the orchestrators, read in one go with the rest
/// of the board (`orchestrators.allium: OrchestratorInEpicView`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OrchestrationBoard {
    /// One per orchestrated epic (`core.allium: OneOrchestrationPerEpic`).
    pub orchestrations: Vec<EpicOrchestration>,
    /// One per orchestrated epic.
    pub orchestrators: Vec<Orchestrator>,
    /// Every epic's, and the board orchestrator's own, oldest first.
    pub open_items: Vec<WaitingItem>,
    /// The newest [`ORCHESTRATOR_LOG_SHOWN`] entries of each
    /// orchestrated epic, newest first.
    pub log: Vec<OrchestratorLogEntry>,
    pub ready_marks: Vec<ReadyMark>,
    /// None before the board's first check.
    pub board_orchestrator: Option<super::BoardOrchestrator>,
    /// The reason of each item's newest pass-on, by item id, from the board
    /// orchestrator log.
    pub passed_on: std::collections::BTreeMap<i64, String>,
}

impl OrchestrationBoard {
    pub fn orchestration_of(&self, epic: EpicId) -> Option<&EpicOrchestration> {
        self.orchestrations.iter().find(|o| o.epic_id == epic)
    }

    /// `covering(epic)`: the switch on `epic` or on its nearest ancestor.
    pub fn covering(
        &self,
        epic: Option<EpicId>,
        epics: &[super::Epic],
    ) -> Option<&EpicOrchestration> {
        super::epic_path(epic?, epics)
            .iter()
            .rev()
            .find_map(|id| self.orchestration_of(*id))
    }

    /// The orchestrator of `epic`: the lowest id when the rows hold more
    /// than one.
    pub fn orchestrator_of(&self, epic: EpicId) -> Option<&Orchestrator> {
        self.orchestrators
            .iter()
            .filter(|o| o.epic_id == epic)
            .min_by_key(|o| o.id)
    }

    pub fn ready_mark(&self, task: TaskId) -> Option<&ReadyMark> {
        self.ready_marks.iter().find(|m| m.task_id == task)
    }

    /// The items of `epic` that wait for the operator, oldest first: open
    /// and not answered (`WaitingItem.waits_for_operator`).
    pub fn waiting_items_of(&self, epic: EpicId) -> Vec<&WaitingItem> {
        open_items(&self.open_items, epic)
            .into_iter()
            .filter(|i| i.waits_for_operator())
            .collect()
    }

    pub fn has_waiting_items(&self, epic: EpicId) -> bool {
        self.open_items
            .iter()
            .any(|i| i.epic_id == Some(epic) && i.waits_for_operator())
    }

    /// The log entries of `epic` this board read, newest first.
    pub fn log_of(&self, epic: EpicId) -> Vec<&OrchestratorLogEntry> {
        newest_first(&self.log, |e| e.epic_id == epic)
    }
}

/// Whether `task` holds one of its epic's slots: running with an agent
/// that is not detached (`orchestrators.allium: running_tasks`, as far as
/// the board's rows show it).
pub fn holds_slot(task: &super::Task) -> bool {
    task.status == super::TaskStatus::Running && !task.is_detached()
}

/// `orchestrators.allium: EpicCardInOrchestratorView`: the column of an
/// orchestrated epic's card, first match.
pub fn orchestrator_column(
    status: super::TaskStatus,
    has_open_item: bool,
    subtree_tasks: &[&super::Task],
) -> super::TaskStatus {
    use super::TaskStatus;
    if has_open_item {
        TaskStatus::Review
    } else if subtree_tasks.iter().any(|t| holds_slot(t)) {
        TaskStatus::Running
    } else if status == TaskStatus::Done {
        TaskStatus::Done
    } else {
        TaskStatus::Backlog
    }
}

/// `orchestrators.allium: needs_session`: `epic` has open work, or an open
/// item.
pub fn needs_session(has_open_work: bool, items: &[WaitingItem], epic: EpicId) -> bool {
    has_open_work || items.iter().any(|i| i.epic_id == Some(epic) && i.is_open())
}

/// `orchestrators.allium: orchestrator_state`. `epic_hidden`: the board hides
/// the orchestrator's epic (`wanted`), so a missing session is a pause.
pub fn orchestrator_state(
    o: &Orchestrator,
    subtree_tasks: &[&super::Task],
    items: &[WaitingItem],
    epic_hidden: bool,
) -> &'static str {
    let open_work = subtree_tasks
        .iter()
        .any(|t| t.status != super::TaskStatus::Done);
    let open = needs_session(open_work, items, o.epic_id);
    let running_tasks = subtree_tasks.iter().any(|t| holds_slot(t));
    match (o.is_live(), open, running_tasks) {
        (true, _, true) => "working",
        (true, _, false) => "idle",
        (false, false, _) => "resting",
        (false, true, _) if epic_hidden => "hidden",
        (false, true, _) => "down",
    }
}

/// `orchestrators.allium: config.orchestrator_log_shown`: how many log
/// entries a read and the orchestrator's prompt show, newest first.
pub const ORCHESTRATOR_LOG_SHOWN: usize = 10;

/// One log entry as every read renders it.
pub fn log_line(e: &OrchestratorLogEntry) -> String {
    let mut line = format!(
        "#{} {} {} {}",
        e.id,
        e.at.format("%Y-%m-%dT%H:%M:%SZ"),
        e.host,
        e.kind
    );
    if let Some(task) = e.task_id {
        line.push_str(&format!(" task #{}", task));
    }
    if let Some(trouble) = &e.trouble {
        line.push_str(&format!(" ({trouble})"));
    }
    if let Some(q) = &e.question {
        line.push_str(&format!(" — asked: {q}"));
    }
    line.push_str(&format!(" — {}", e.text));
    line
}

/// One open item as the epic read and the prompt render it.
pub fn item_line(i: &WaitingItem) -> String {
    let about = match i.task_id {
        Some(task) => format!("task #{}: {}", task, i.about),
        None => format!("the epic: {}", i.about),
    };
    let advice = if i.options.is_empty() {
        format!("recommends: {}", i.recommendation)
    } else {
        format!("options: {}", options_line(&i.options))
    };
    let answer = i
        .answer
        .as_ref()
        .map(|a| {
            format!(
                " — answered: {}; waiting for the orchestrator to act on it",
                answer_words(&i.options, a.option, a.text.as_deref())
            )
        })
        .unwrap_or_default();
    format!(
        "#{} {about} — tried: {} — {advice}{answer} (raised {}, {})",
        i.id,
        i.tried,
        i.raised_at.format("%Y-%m-%dT%H:%M:%SZ"),
        i.host
    )
}

/// An item's options on one line, numbered from 1, the recommended one marked.
fn options_line(options: &[ItemOption]) -> String {
    options
        .iter()
        .enumerate()
        .map(|(n, o)| {
            let mark = if o.recommended { " (recommended)" } else { "" };
            format!("{}. {}: {}{mark}", n + 1, o.label, o.leads_to)
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// The operator's answer in words: the chosen option with its label, and
/// the typed text in quotes.
pub fn answer_words(options: &[ItemOption], option: Option<u32>, text: Option<&str>) -> String {
    let option = option.map(|n| {
        let label = option_at(options, n)
            .map(|o| format!(" ({})", o.label))
            .unwrap_or_default();
        format!("option {n}{label}")
    });
    let text = text.map(|t| format!("\"{t}\""));
    [option, text]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(", ")
}

/// One note as the epic read and the prompt render it.
pub fn note_line(n: &EpicNote) -> String {
    let done = if n.done { " [done]" } else { "" };
    format!("#{}{done} {}", n.id, n.text)
}

/// The notes of `epic`, open ones first, each group by id.
pub fn notes_in_order(notes: &[EpicNote], epic: EpicId) -> Vec<&EpicNote> {
    let mut mine: Vec<&EpicNote> = notes.iter().filter(|n| n.epic_id == epic).collect();
    mine.sort_by_key(|n| (n.done, n.id));
    mine
}

/// The open items of `epic`, oldest first.
pub fn open_items(items: &[WaitingItem], epic: EpicId) -> Vec<&WaitingItem> {
    let mut open: Vec<&WaitingItem> = items
        .iter()
        .filter(|i| i.epic_id == Some(epic) && i.is_open())
        .collect();
    open.sort_by_key(|i| i.id);
    open
}

/// The log entries that pass `keep`, newest first.
pub fn newest_first(
    log: &[OrchestratorLogEntry],
    keep: impl Fn(&OrchestratorLogEntry) -> bool,
) -> Vec<&OrchestratorLogEntry> {
    let mut kept: Vec<&OrchestratorLogEntry> = log.iter().filter(|e| keep(e)).collect();
    kept.sort_by_key(|e| std::cmp::Reverse(e.id));
    kept
}

/// The switch write an epic editor save makes (`epics.allium: EditEpic`,
/// "The orchestrator section").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrchestrationChange {
    On {
        start_rule: Option<StartRule>,
        max_parallel: Option<i64>,
    },
    Off,
    /// A limit of `Some(0)` sets it back to the default.
    Settings {
        start_rule: Option<StartRule>,
        max_parallel: Option<i64>,
    },
}
