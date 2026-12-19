//! The board's orchestrator runner (`orchestrators.allium:
//! BoardRunsItsOrchestrators`, `OrchestratorWindowGone`,
//! `StartOrchestratorSession`, `OrchestratorThatKeepsDyingWaitsForTheOperator`,
//! `EndOrchestratorSession`).
//!
//! On every board tick it reads the switches, the tasks, the orchestrator
//! rows and what the wakes need, in one snapshot, asks tmux which windows exist, and decides what this machine's
//! orchestrators need ([`plan_orchestrators`], pure). The store decides each
//! change to a row; this runner only opens and closes windows around it.

use crate::notify::notify;
use crate::tui::OrchestratorTarget;
use crate::unpoisoned::Unpoisoned;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use super::orchestrator_wake::{self as wake, SummaryAsk, SummaryStep};
use super::*;
use crate::models::{
    DispatchSessionId, Epic, EpicId, EpicOrchestration, Orchestrator, OrchestratorLogEntry, Task,
    TaskStatus, TmuxWindow, WaitingItem,
};

mod board;

/// What this board remembers of one live orchestrator between ticks
/// (`agent-health.allium: WakeTheOrchestrator`).
#[derive(Default)]
struct WakeState {
    /// An explicit open keeps this session through quiet ticks.
    visit: Option<Visit>,
    /// The subtree at the last tick; `None` until the first one.
    seen: Option<wake::Subtree>,
    woken: wake::Woken,
    /// This board started the session, so its prompt shows the board.
    started_here: bool,
    /// This board's ask for the closing summary.
    summary_ask: Option<SummaryAsk>,
    /// An ask from an earlier closure cannot finish a later one.
    summary_request: String,
    /// The wake line the session last held, while no later send went
    /// through (`agent-health.allium: WakeTheOrchestrator`).
    held: Option<HeldWake>,
    /// Shared only with this run's watches, even if a resume reuses the UUID.
    retired: Arc<tokio::sync::Mutex<Option<DispatchSessionId>>>,
}

impl WakeState {
    fn summary_for(&self, request: &str) -> Option<SummaryAsk> {
        self.summary_ask.filter(|_| self.summary_request == request)
    }
}

/// `orchestrators.allium: config.orchestrator_visit_idle`.
const VISIT_IDLE: Duration = Duration::from_secs(5 * 60);

#[derive(Default)]
struct Visit {
    away_since: Option<Instant>,
    last_turn: Option<chrono::DateTime<chrono::Utc>>,
}

impl Visit {
    fn keep(
        &mut self,
        now: Instant,
        selected_or_busy: bool,
        turn: Option<chrono::DateTime<chrono::Utc>>,
    ) -> bool {
        if selected_or_busy || self.last_turn != turn {
            self.last_turn = turn;
            self.away_since = None;
        }
        selected_or_busy || now.duration_since(*self.away_since.get_or_insert(now)) < VISIT_IDLE
    }
}

/// What became of one line sent to an orchestrator's inbox.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sent {
    Yes,
    /// Held, or taken without an answer (`WakeGoesToTheInbox`).
    MayStillArrive,
    No,
}

struct HeldWake {
    line: String,
    at: chrono::DateTime<chrono::Utc>,
}

/// The log entries of `epic` in the tick's snapshot, oldest first.
fn log_of(snapshot: &store::OrchestratorTickInputs, epic: EpicId) -> &[OrchestratorLogEntry] {
    snapshot.log.get(&epic).map_or(&[], Vec::as_slice)
}

/// The errors the last tick told the board, and the ones this tick has.
#[derive(Default)]
struct ShownErrors {
    last_tick: HashSet<String>,
    this_tick: HashSet<String>,
}

impl ShownErrors {
    fn rotate(&mut self) {
        self.last_tick = std::mem::take(&mut self.this_tick);
    }

    /// Whether `text` is new since the last tick; it counts for this one.
    fn first_time(&mut self, text: &str) -> bool {
        self.this_tick.insert(text.to_string());
        !self.last_tick.contains(text)
    }
}

/// Run blocking work off the async runtime, a worker that died counting as
/// its error.
async fn run_blocking<T: Send + 'static>(
    work: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
) -> anyhow::Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| anyhow::anyhow!("the worker died: {e}"))?
}

/// What one tick saw of an orchestrator's subtree, kept once its wake is sent.
struct Seen {
    current: wake::Subtree,
    woken: wake::Woken,
}

/// What one tick does for this machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum OrchestratorAction {
    /// Create the row of an orchestrated epic that needs a session.
    Ensure(EpicId),
    /// The recorded window is gone: the session died.
    WindowLost(Orchestrator),
    /// Start a session for a wanted orchestrator.
    Start(Orchestrator),
    /// End the session of an orchestrator that is no longer wanted.
    End(Orchestrator),
    /// A wanted orchestrator died twice in a row and waits for the operator.
    GiveUp(Orchestrator),
    /// A running session whose asked-for restart is due: end it and start it
    /// again (`RestartARunningOrchestratorAfterItsTurn`).
    Restart(Orchestrator),
    /// The window of a row this board saw on this machine that has gone (its
    /// switch went off).
    CloseGone(EpicId, TmuxWindow),
}

/// Sessions needed for work in the subtree or a waiting item of the epic.
fn sessions_needed(epics: &[Epic], tasks: &[Task], items: &[WaitingItem]) -> HashSet<EpicId> {
    let parent: std::collections::HashMap<EpicId, Option<EpicId>> =
        epics.iter().map(|e| (e.id, e.parent_epic_id)).collect();
    let mut open = HashSet::new();
    for task in tasks.iter().filter(|t| t.status != TaskStatus::Done) {
        let mut next = task.epic_id;
        while let Some(id) = next {
            if !open.insert(id) {
                break;
            }
            next = parent.get(&id).copied().flatten();
        }
    }
    open.extend(
        items
            .iter()
            .filter(|i| i.is_open())
            .filter_map(|i| i.epic_id),
    );
    open
}

/// Decide this tick's actions. `windows` is every tmux window
/// name on this machine, or `None` when tmux could not be asked: then no
/// window counts as lost. `seen_here` is the epics of the rows this board
/// saw at its last tick or still owes a close, so the window of one that has gone is
/// closed (`SwitchOrchestratorOff`); a window this board never saw a row for
/// is not its to close. `hidden` is this machine's hidden-epic closure: an
/// epic in it has no session wanted here (`wanted`).
fn plan_orchestrators(
    needed: &HashSet<EpicId>,
    opening: &BTreeSet<EpicId>,
    orchestrations: &[EpicOrchestration],
    orchestrators: &[Orchestrator],
    windows: Option<&HashSet<String>>,
    seen_here: &BTreeMap<EpicId, Option<TmuxWindow>>,
    hidden: &HashSet<EpicId>,
) -> Vec<OrchestratorAction> {
    let needs = |epic: EpicId| needed.contains(&epic) || opening.contains(&epic);
    let closing: HashSet<_> = orchestrations
        .iter()
        .filter(|s| !s.closing_requested_at.is_empty() && !hidden.contains(&s.epic_id))
        .map(|s| s.epic_id)
        .collect();
    let mut lowest: BTreeMap<EpicId, &Orchestrator> = BTreeMap::new();
    for o in orchestrators {
        let kept = lowest.entry(o.epic_id).or_insert(o);
        if o.id < kept.id {
            *kept = o;
        }
    }
    let mut actions = Vec::new();
    for on in orchestrations {
        if !lowest.contains_key(&on.epic_id) && (needs(on.epic_id) || closing.contains(&on.epic_id))
        {
            actions.push(OrchestratorAction::Ensure(on.epic_id));
        }
    }
    for &o in lowest.values() {
        let lost = match (&o.tmux_window, windows) {
            (Some(w), Some(names)) => !names.contains(w.as_str()),
            _ => false,
        };
        let live = o.is_live() && !lost;
        let died = o.session_died || lost;
        if lost {
            actions.push(OrchestratorAction::WindowLost(o.clone()));
        }
        // A pending close starts a resting session. Once live it follows
        // the normal End path, which asks for and awaits the summary.
        let wanted = (needs(o.epic_id) || (!live && closing.contains(&o.epic_id)))
            && !hidden.contains(&o.epic_id);
        if wanted && !live {
            if o.restarted_once && died && !opening.contains(&o.epic_id) {
                actions.push(OrchestratorAction::GiveUp(o.clone()));
            } else {
                // The start sees the death this tick found, so it can start
                // fresh after one.
                actions.push(OrchestratorAction::Start(Orchestrator {
                    session_died: died,
                    ..o.clone()
                }));
            }
        } else if !wanted && live {
            actions.push(OrchestratorAction::End(o.clone()));
        } else if live && o.restart_due() {
            actions.push(OrchestratorAction::Restart(o.clone()));
        }
    }
    for (epic, window) in seen_here {
        if !lowest.contains_key(epic) {
            // The window the row recorded: one opened under an older name
            // keeps it.
            let window = window
                .clone()
                .unwrap_or_else(|| TmuxWindow::legacy_for_orchestrator(*epic));
            actions.push(OrchestratorAction::CloseGone(*epic, window));
        }
    }
    actions
}

/// The runner, cloned into its own background task.
#[derive(Clone)]
pub(super) struct OrchestratorRunner {
    database: Arc<dyn store::TaskReadStore>,
    runner: Arc<dyn ProcessRunner>,
    data_dir: PathBuf,
    claude_json: PathBuf,
    /// Claude Code's session registry (`<claude dir>/sessions`), where each
    /// orchestrator's inbox is found (`WakeGoesToTheInbox`).
    sessions: PathBuf,
    /// The operator's rules folder (`orchestrator-rules.allium:
    /// FolderComesFromTheEnvironment`).
    rules_folder: PathBuf,
    /// The epics of the rows at the last tick and any outstanding closes
    /// (`plan_orchestrators`' `seen_here`).
    seen_here: Arc<std::sync::Mutex<BTreeMap<EpicId, Option<TmuxWindow>>>>,
    wakes: Arc<std::sync::Mutex<std::collections::HashMap<EpicId, WakeState>>>,
    /// What this board remembers of its board orchestrator between ticks.
    board_wake: Arc<std::sync::Mutex<board::BoardWakeState>>,
    /// Where the board hears what a tick did (`NotifyEpicFinished`, an
    /// open that found nothing to start). `None` in tests that do not
    /// listen.
    board: Option<tokio::sync::mpsc::UnboundedSender<crate::tui::Message>>,
    opener: OrchestratorOpener,
    errors: Arc<std::sync::Mutex<ShownErrors>>,
}

/// A wake waiting on a busy Codex orchestrator's turn (`mcp-task-tools.allium:
/// WaitingMessageSurvivesAnInterrupt`).
async fn watch_wake(
    waiting: crate::service::WaitingMessage,
    database: Arc<dyn store::TaskReadStore>,
    board: Option<tokio::sync::mpsc::UnboundedSender<crate::tui::Message>>,
    name: String,
    id: DispatchSessionId,
    retired: Arc<tokio::sync::Mutex<Option<DispatchSessionId>>>,
) {
    let live = || async {
        if *retired.lock().await == Some(id) {
            return crate::service::RecipientState::Exited;
        }
        crate::service::recipient_state(&*database, None, id).await
    };
    if let Err(why) = waiting.arrive(live).await {
        if why.is::<crate::service::tasks::AgentExited>() && *retired.lock().await == Some(id) {
            tracing::debug!(orchestrator = %name, session = %id, "retired queued wake at normal session end");
            return;
        }
        tracing::error!(orchestrator = %name, "wake unconfirmed: {why:#}");
        if let Some(board) = board {
            let text = format!("Wake of orchestrator {name}: delivery unconfirmed ({why:#}).");
            notify(
                &board,
                crate::tui::Message::System(crate::tui::messages::SystemMessage::Error(text)),
            );
        }
    }
}

/// The board's handle on the runner: the orchestrator key asks for a
/// session and its window now (`OrchestratorKey`), not at the next check.
#[derive(Clone, Default)]
pub(super) struct OrchestratorOpener {
    now: Arc<tokio::sync::Notify>,
    /// Epics the operator wants to enter, whether live or resting.
    open: Arc<std::sync::Mutex<BTreeMap<EpicId, OrchestratorTarget>>>,
    /// The opens the running tick took at its start. An open asked while a
    /// tick runs waits in `open` for the next tick.
    taken: Arc<std::sync::Mutex<BTreeMap<EpicId, OrchestratorTarget>>>,
    /// The board orchestrator's key asked for its window
    /// (`board-orchestrator.allium: OperatorOpensTheBoardOrchestrator`), and
    /// whether the running tick took that ask.
    board: Arc<std::sync::Mutex<BoardOpens>>,
    pub(super) decisions: crate::hooks::DecisionsRequests,
}

#[derive(Default)]
struct BoardOpens {
    pending: Option<OrchestratorTarget>,
    taken: Option<OrchestratorTarget>,
}

impl OrchestratorOpener {
    /// Run the next check now and enter `epic`'s session, starting it if needed.
    pub(super) fn open_epic(&self, epic: EpicId, target: OrchestratorTarget) {
        self.pending().insert(epic, target);
        self.now.notify_one();
    }

    /// Run the next check now, and switch to the board orchestrator's window
    /// once it runs. Called after the open is written, so the tick reads it.
    pub(super) fn open_board_after_start(&self, target: OrchestratorTarget) {
        self.board.lock_unpoisoned().pending = Some(target);
        self.now.notify_one();
    }

    /// Claim this tick's board open once.
    fn board_taken(&self) -> Option<OrchestratorTarget> {
        self.board.lock_unpoisoned().taken.take()
    }

    fn pending(&self) -> std::sync::MutexGuard<'_, BTreeMap<EpicId, OrchestratorTarget>> {
        self.open.lock_unpoisoned()
    }

    fn this_tick(&self) -> std::sync::MutexGuard<'_, BTreeMap<EpicId, OrchestratorTarget>> {
        self.taken.lock_unpoisoned()
    }

    /// A tick begins: it serves the opens asked before it.
    fn take_for_tick(&self) {
        let asked = std::mem::take(&mut *self.pending());
        *self.this_tick() = asked;
        let mut board = self.board.lock_unpoisoned();
        board.taken = board.pending.take();
    }

    /// Claim this tick's request once, for a start or a live window.
    fn take_open(&self, epic: EpicId) -> Option<OrchestratorTarget> {
        self.this_tick().remove(&epic)
    }

    /// The opens this tick took and did not start.
    fn unopened(&self) -> BTreeMap<EpicId, OrchestratorTarget> {
        std::mem::take(&mut *self.this_tick())
    }
}

impl OrchestratorRunner {
    pub(super) fn new(
        database: Arc<dyn store::TaskReadStore>,
        runner: Arc<dyn ProcessRunner>,
        data_dir: PathBuf,
        claude_json: PathBuf,
        sessions: PathBuf,
        rules_folder: PathBuf,
    ) -> Self {
        Self {
            database,
            runner,
            data_dir,
            claude_json,
            sessions,
            rules_folder,
            seen_here: Arc::new(std::sync::Mutex::new(BTreeMap::new())),
            wakes: Arc::default(),
            board_wake: Arc::default(),
            board: None,
            opener: OrchestratorOpener::default(),
            errors: Arc::default(),
        }
    }

    /// Tell the board what the ticks do.
    pub(super) fn reporting_to(
        mut self,
        board: tokio::sync::mpsc::UnboundedSender<crate::tui::Message>,
    ) -> Self {
        self.board = Some(board);
        self
    }

    pub(super) fn opener(&self) -> OrchestratorOpener {
        self.opener.clone()
    }

    fn tell_board(&self, message: crate::tui::Message) {
        if let Some(board) = &self.board {
            notify(board, message);
        }
    }

    /// An error on the board, unless the last tick already showed it.
    fn tell_error(&self, text: String) {
        let first = self.errors.lock_unpoisoned().first_time(&text);
        if first {
            self.tell_board(crate::tui::Message::System(
                crate::tui::messages::SystemMessage::Error(text),
            ));
        }
    }

    /// Run [`Self::tick`] every `every`, one tick at a time, for as long as
    /// the board runs.
    pub(super) fn start(self, every: Duration) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            let mut clock = tokio::time::interval(every);
            let now = self.opener.now.clone();
            loop {
                tokio::select! {
                    _ = clock.tick() => {}
                    () = now.notified() => {}
                }
                self.tick().await;
            }
        })
    }

    /// One `BoardRunsItsOrchestrators` check.
    pub(super) async fn tick(&self) {
        self.tick_at(Instant::now()).await;
    }

    async fn tick_at(&self, checked_at: Instant) {
        self.opener.take_for_tick();
        self.errors.lock_unpoisoned().rotate();
        let db = &self.database;
        let snapshot = match db.orchestrator_tick_reads().await {
            store::OrchestratorTickReads::Ready(rows) => *rows,
            store::OrchestratorTickReads::Incomplete => {
                tracing::debug!(
                    "holding the orchestrator tick: this board's rows are not complete"
                );
                self.report_unopened(|epic| {
                    format!(
                        "The orchestrator of epic {} did not start: this board is not connected to the store, or its rows have not all arrived",
                        epic
                    )
                });
                return;
            }
            store::OrchestratorTickReads::Held(held) => {
                let first = &held[0];
                tracing::warn!(
                    count = held.len(),
                    "holding the orchestrator tick: this board cannot decode {} {} ({})",
                    first.kind,
                    first.key,
                    first.reason
                );
                self.report_unopened(|epic| {
                    format!(
                        "The orchestrator of epic {} did not start: this board cannot decode {} {}",
                        epic, first.kind, first.key
                    )
                });
                return;
            }
        };
        let store::OrchestratorTickInputs {
            orchestrations,
            orchestrators,
            epics,
            tasks,
            items,
            hidden_epics,
            ..
        } = &snapshot;
        let listed = match crate::models::parse_hide_list(hidden_epics.as_deref()) {
            Ok(listed) => listed,
            Err(unreadable) => {
                self.failed(format!(
                    "No orchestrator starts or ends on this board: {unreadable}; {}",
                    crate::models::UnreadableHideList::REPAIR
                ));
                self.report_unopened(|epic| {
                    format!(
                        "The orchestrator of epic {} did not start: {unreadable}",
                        epic
                    )
                });
                return;
            }
        };
        let hidden = crate::models::hidden_epic_closure(&listed, epics);
        let mine: BTreeMap<EpicId, Option<TmuxWindow>> = orchestrators
            .iter()
            .map(|o| (o.epic_id, o.tmux_window.clone()))
            .collect();
        self.wake_states().retain(|epic, _| mine.contains_key(epic));
        let seen_here = std::mem::replace(&mut *self.seen_here.lock_unpoisoned(), mine);
        self.tick_board(&snapshot, &hidden).await;
        if orchestrations.is_empty() && orchestrators.is_empty() && seen_here.is_empty() {
            self.report_not_started(epics, &hidden);
            return;
        }
        let runner = self.runner.clone();
        let windows = match run_blocking(move || tmux::session_windows(&*runner)).await {
            Ok(names) => Some(names),
            Err(e) => {
                self.failed(format!(
                    "Cannot list the tmux windows, so no orchestrator window counts as gone: {e:#}"
                ));
                None
            }
        };
        let mut opening: BTreeSet<_> = self.opener.this_tick().keys().copied().collect();
        opening
            .retain(|id| !hidden.contains(id) && orchestrations.iter().any(|s| s.epic_id == *id));
        let mut needed = sessions_needed(epics, tasks, items);
        self.keep_visits(&mut needed, &snapshot, windows.as_ref(), checked_at);
        let actions = plan_orchestrators(
            &needed,
            &opening,
            orchestrations,
            orchestrators,
            windows.as_ref().map(|w| &w.names),
            &seen_here,
            &hidden,
        );
        let now = chrono::Utc::now();
        let mut acted_on = HashSet::new();
        for action in actions {
            match &action {
                OrchestratorAction::Restart(o) | OrchestratorAction::Start(o) => {
                    acted_on.insert(o.epic_id);
                }
                OrchestratorAction::WindowLost(o) | OrchestratorAction::GiveUp(o) => {
                    acted_on.insert(o.epic_id);
                    self.wake_states().remove(&o.epic_id);
                }
                OrchestratorAction::End(o) => {
                    acted_on.insert(o.epic_id);
                    if !hidden.contains(&o.epic_id)
                        && !self.summary_lets_it_end(o, &snapshot, now).await
                    {
                        continue;
                    }
                }
                OrchestratorAction::Ensure(_) | OrchestratorAction::CloseGone(..) => {}
            }
            self.apply(action, &snapshot, &hidden).await;
        }
        let live: Vec<&Orchestrator> = orchestrators
            .iter()
            .filter(|o| o.is_live() && !acted_on.contains(&o.epic_id))
            .collect();
        for o in &live {
            if opening.contains(&o.epic_id) {
                if let (Some(target), Some(window)) =
                    (self.opener.take_open(o.epic_id), &o.tmux_window)
                {
                    self.enter(o, window.clone(), target).await;
                }
            }
        }
        if !live.is_empty() {
            self.wake_live(&live, &snapshot, now).await;
        }
        self.report_not_started(epics, &hidden);
    }

    /// An operator visit is local to this board run. A lost session cannot
    /// be restarted by the visit alone, and a pending close takes priority.
    fn keep_visits(
        &self,
        needed: &mut HashSet<EpicId>,
        snapshot: &store::OrchestratorTickInputs,
        windows: Option<&tmux::SessionWindows>,
        now: Instant,
    ) {
        let mut states = self.wake_states();
        for o in &snapshot.orchestrators {
            let Some(state) = states.get_mut(&o.epic_id) else {
                continue;
            };
            let Some(visit) = state.visit.as_mut() else {
                continue;
            };
            let Some(window) = &o.tmux_window else {
                state.visit = None;
                continue;
            };
            let closing = snapshot
                .orchestrations
                .iter()
                .any(|s| s.epic_id == o.epic_id && !s.closing_requested_at.is_empty());
            let lost = windows.is_some_and(|w| !w.names.contains(window.as_str()));
            let selected = windows.is_none_or(|w| w.selected.contains(window.as_str()));
            if closing
                || lost
                || !visit.keep(now, selected || needed.contains(&o.epic_id), o.last_turn_at)
            {
                state.visit = None;
            } else {
                needed.insert(o.epic_id);
            }
        }
    }

    /// Tell the board of each open this tick took and did not start.
    fn report_unopened(&self, why: impl Fn(EpicId) -> String) {
        if let Some(target) = self.opener.board_taken() {
            self.board_open_failed(
                target,
                "The board orchestrator did not start: this board cannot read its rows yet",
            );
        }
        for epic in self.opener.unopened().into_keys() {
            self.tell_board(crate::tui::Message::System(
                crate::tui::messages::SystemMessage::StatusInfo(why(epic)),
            ));
        }
    }

    /// The opens a full tick did not start: `hidden` is the tick's
    /// hidden-epic closure. A switch may have gone since the key press.
    fn report_not_started(&self, epics: &[Epic], hidden: &HashSet<EpicId>) {
        self.report_unopened(|epic| {
            let title = epics
                .iter()
                .find(|e| e.id == epic)
                .map_or_else(|| format!("epic {}", epic), |e| e.title.clone());
            let why = if hidden.contains(&epic) {
                "its epic is hidden on this board"
            } else {
                "its epic no longer has an orchestrator"
            };
            format!("The orchestrator of {title} did not start: {why}")
        });
    }

    fn wake_states(
        &self,
    ) -> std::sync::MutexGuard<'_, std::collections::HashMap<EpicId, WakeState>> {
        self.wakes.lock_unpoisoned()
    }

    /// `BoardWaitsForTheSummary`: on a finished epic, ask for the closing
    /// summary and keep the window until it is recorded or the wait passes.
    /// `true` when the session may end now.
    async fn summary_lets_it_end(
        &self,
        o: &Orchestrator,
        snapshot: &store::OrchestratorTickInputs,
        now: chrono::DateTime<chrono::Utc>,
    ) -> bool {
        let done = snapshot
            .epics
            .iter()
            .any(|e| e.id == o.epic_id && e.status == TaskStatus::Done);
        if !done {
            return true;
        }
        let request = snapshot
            .orchestrations
            .iter()
            .find(|s| s.epic_id == o.epic_id)
            .map_or("", |s| s.closing_requested_at.as_str());
        if request.is_empty() {
            return true;
        }
        let asked = self
            .wake_states()
            .get(&o.epic_id)
            .and_then(|s| s.summary_for(request));
        let log = log_of(snapshot, o.epic_id);
        match wake::summary_step(asked, log, now) {
            SummaryStep::End => true,
            SummaryStep::Wait => false,
            SummaryStep::Ask => {
                let line = wake::wake_line(o.epic_id, &[wake::summary_event(o.epic_id)]);
                if self.send_wake(o, line).await == Sent::No {
                    return true;
                }
                let mut wakes = self.wake_states();
                let state = wakes.entry(o.epic_id).or_default();
                request.clone_into(&mut state.summary_request);
                state.summary_ask = Some(SummaryAsk {
                    at: now,
                    log_then: wake::newest_entry(log),
                });
                false
            }
        }
    }

    /// `WakeTheOrchestrator` for the live orchestrators.
    async fn wake_live(
        &self,
        live: &[&Orchestrator],
        snapshot: &store::OrchestratorTickInputs,
        now: chrono::DateTime<chrono::Utc>,
    ) {
        let store::OrchestratorTickInputs {
            epics,
            tasks,
            items,
            ready: ready_ids,
            changes: all_changes,
            requests,
            ..
        } = snapshot;
        let mut sends = Vec::new();
        for o in live {
            let ids = crate::models::epics::descendant_epic_ids(o.epic_id, epics);
            let mine: Vec<&Task> = tasks
                .iter()
                .filter(|t| t.epic_id.is_some_and(|e| ids.contains(&e)))
                .collect();
            let ready = mine
                .iter()
                .map(|t| t.id)
                .filter(|id| ready_ids.contains(id))
                .collect();
            let log = log_of(snapshot, o.epic_id);
            let changes: Vec<_> = all_changes
                .iter()
                .filter(|c| mine.iter().any(|t| t.id == c.task_id))
                .cloned()
                .collect();
            let reads = wake::EpicReads {
                tasks: mine,
                ready,
                items: items
                    .iter()
                    .filter(|i| i.epic_id == Some(o.epic_id))
                    .collect(),
                log,
                requests,
                changes: &changes,
            };
            let current = wake::subtree(&reads);
            let (events, woken) = {
                let mut states = self.wake_states();
                let state = states.entry(o.epic_id).or_default();
                let mut events = match &state.seen {
                    Some(prev) => wake::changes(prev, &current, &reads),
                    None if state.started_here => Vec::new(),
                    None => vec![wake::restart_event()],
                };
                let mut woken = state.woken.clone();
                events.extend(wake::due(&reads, now, &mut woken));
                events.extend(wake::restart_asked(o.restart_asked_at, &mut woken));
                (events, woken)
            };
            let seen = Seen { current, woken };
            if events.is_empty() {
                self.commit_seen(o.epic_id, seen);
                continue;
            }
            let line = wake::wake_line(o.epic_id, &events);
            let held_at = self.held_at(o.epic_id, &line);
            if held_at.is_some_and(|at| now < at + wake::held_wake_retry_wait()) {
                continue;
            }
            let held_before = held_at.is_some();
            let sent = self.start_send(o, line.clone());
            sends.push((o, seen, line, held_before, sent));
        }
        for (o, seen, line, held_before, sent) in sends {
            match self.report_send(o, sent.await) {
                Sent::Yes => self.commit_seen(o.epic_id, seen),
                outcome => {
                    let held = held_before || outcome == Sent::MayStillArrive;
                    self.wake_states().entry(o.epic_id).or_default().held =
                        held.then_some(HeldWake { line, at: now });
                }
            }
        }
    }

    /// When the session held `line`, if it is the line it last held.
    fn held_at(&self, epic: EpicId, line: &str) -> Option<chrono::DateTime<chrono::Utc>> {
        self.wake_states()
            .get(&epic)
            .and_then(|s| s.held.as_ref())
            .filter(|h| h.line == line)
            .map(|h| h.at)
    }

    fn commit_seen(&self, epic: EpicId, seen: Seen) {
        let mut states = self.wake_states();
        let state = states.entry(epic).or_default();
        state.seen = Some(seen.current);
        state.woken = seen.woken;
        state.held = None;
    }

    /// Send one line to an orchestrator's inbox (`WakeGoesToTheInbox`); a
    /// failure is an error on the board.
    async fn send_wake(&self, o: &Orchestrator, line: String) -> Sent {
        let sent = self.start_send(o, line).await;
        self.report_send(o, sent)
    }

    /// Start sending one line to an orchestrator's inbox off the async
    /// runtime, so the wakes of one tick go out together.
    fn start_send(
        &self,
        o: &Orchestrator,
        line: String,
    ) -> tokio::task::JoinHandle<anyhow::Result<()>> {
        self.send_to_session(o.dispatch_session_id, o.name.clone(), line, Some(o.clone()))
    }

    fn send_to_session(
        &self,
        id: Option<crate::models::DispatchSessionId>,
        name: String,
        line: String,
        epic: Option<Orchestrator>,
    ) -> tokio::task::JoinHandle<anyhow::Result<()>> {
        let data = self.data_dir.clone();
        let wakes = self.wakes.clone();
        let database = self.database.clone();
        let board = self.board.clone();
        let runner = self.runner.clone();
        let sessions = self.sessions.clone();
        let config = self.claude_json.clone();
        tokio::task::spawn_blocking(move || {
            let home = config
                .parent()
                .ok_or_else(|| anyhow::anyhow!("missing home"))?;
            let id = id.ok_or_else(|| anyhow::anyhow!("missing Dispatch session UUID"))?;
            let conversation =
                crate::models::message::binding(home, id).map_err(anyhow::Error::msg)?;
            if let Some(row) = epic {
                if let Some(worktree) = crate::dispatch::codex_orchestrator_dir(&data, &row)? {
                    let target = crate::models::MessageDestination::CodexWorktree {
                        worktree,
                        session: crate::codex_server::CodexSession::new(home, id, conversation),
                    };
                    if let Some(waiting) =
                        crate::service::tasks::push_message(runner.as_ref(), target, &line)?
                    {
                        let retired = wakes
                            .lock_unpoisoned()
                            .entry(row.epic_id)
                            .or_default()
                            .retired
                            .clone();
                        tokio::spawn(watch_wake(waiting, database, board, name, id, retired));
                    }
                    return Ok(());
                }
            }
            crate::claude_inbox::send_bound(&sessions, &name, &conversation, &line, None)
        })
    }

    /// Turn a send's outcome into an error on the board.
    fn report_send(
        &self,
        o: &Orchestrator,
        sent: Result<anyhow::Result<()>, tokio::task::JoinError>,
    ) -> Sent {
        match sent.map_err(anyhow::Error::from).and_then(|r| r) {
            Ok(()) => Sent::Yes,
            Err(e) => {
                tracing::error!(orchestrator = %o.name, "could not wake the orchestrator: {e:#}");
                self.tell_error(format!("Could not wake orchestrator {}: {e:#}", o.name));
                if crate::claude_inbox::may_still_arrive(&e)
                    || e.downcast_ref::<crate::codex_server::OutcomeUnknown>()
                        .is_some()
                {
                    Sent::MayStillArrive
                } else {
                    Sent::No
                }
            }
        }
    }

    async fn apply(
        &self,
        action: OrchestratorAction,
        snapshot: &store::OrchestratorTickInputs,
        hidden: &HashSet<EpicId>,
    ) {
        let db = &self.database;
        let store::OrchestratorTickInputs {
            epics,
            orchestrations,
            ..
        } = snapshot;
        match action {
            OrchestratorAction::Ensure(epic) => {
                let opening = if hidden.contains(&epic) {
                    None
                } else {
                    self.opener.take_open(epic)
                };
                if let Err(e) = db.ensure_orchestrator(epic).await {
                    self.failed(format!(
                        "Could not create the orchestrator of epic {}: {e:#}",
                        epic
                    ));
                } else if let Some(target) = opening {
                    // Only the result of this write is new. All other inputs
                    // still come from the complete tick snapshot.
                    let Some(row) = db
                        .list_orchestrators()
                        .await
                        .into_iter()
                        .filter(|o| o.epic_id == epic)
                        .min_by_key(|o| o.id)
                    else {
                        self.failed(format!(
                            "Could not read the new orchestrator of epic {epic}"
                        ));
                        return;
                    };
                    if let Some(window) = &row.tmux_window {
                        self.enter(&row, window.clone(), target).await;
                    } else {
                        self.start_and_select(&row, snapshot, hidden, Some(target), None)
                            .await;
                    }
                }
            }
            OrchestratorAction::WindowLost(o) => {
                tracing::info!(orchestrator = %o.name, epic = o.epic_id.0, "orchestrator window gone");
                if let Err(e) = db.end_orchestrator_session(o.id, true).await {
                    self.failed(format!(
                        "Could not record that orchestrator {}'s window went: {e:#}",
                        o.name
                    ));
                }
            }
            OrchestratorAction::Start(o) => {
                let opening = self.opener.take_open(o.epic_id);
                self.start_and_select(&o, snapshot, hidden, opening, None)
                    .await;
            }
            OrchestratorAction::End(o) => {
                let visible = orchestrations
                    .iter()
                    .find(|s| s.epic_id == o.epic_id && !hidden.contains(&s.epic_id));
                let request = visible.map_or("", |s| s.closing_requested_at.as_str());
                // A watch can observe the row change before the end returns.
                // Let it see the outcome of our write before reporting an exit.
                let retirement = visible.and_then(|_| {
                    let states = self.wake_states();
                    let state = states.get(&o.epic_id)?;
                    if !request.is_empty()
                        && !state
                            .summary_for(request)?
                            .answered(log_of(snapshot, o.epic_id))
                    {
                        return None;
                    }
                    Some(state.retired.clone())
                });
                let guard = match retirement {
                    Some(retired) => Some(retired.lock_owned().await),
                    None => None,
                };
                if !self.end_session(&o, "", request).await {
                    return;
                }
                if let Some(mut retired) = guard {
                    *retired = o.dispatch_session_id;
                }
                self.wake_states().remove(&o.epic_id);
                let done = epics
                    .iter()
                    .any(|e| e.id == o.epic_id && e.status == TaskStatus::Done);
                if done && !request.is_empty() {
                    self.tell_board(crate::tui::Message::Epic(
                        crate::tui::messages::EpicMessage::EpicFinished(o.epic_id),
                    ));
                }
            }
            OrchestratorAction::Restart(o) => {
                let opening = self.opener.take_open(o.epic_id);
                if !self.end_session(&o, " to restart it", "").await {
                    return;
                }
                tracing::info!(orchestrator = %o.name, epic = o.epic_id.0, "restarting the orchestrator, as asked");
                let ended = Orchestrator {
                    tmux_window: None,
                    session_died: false,
                    restart_asked_at: None,
                    ..o
                };
                // keep_visits already discarded expired visits. All other
                // state, especially the retirement marker, belongs to the old run.
                let visit = self
                    .wake_states()
                    .remove(&ended.epic_id)
                    .and_then(|state| state.visit);
                self.start_and_select(&ended, snapshot, hidden, opening, visit)
                    .await;
            }
            OrchestratorAction::GiveUp(o) => {
                // The store raises the item once per bout, and again if it was
                // resolved meanwhile; a tick that already holds it asks nothing.
                let held = snapshot
                    .items
                    .iter()
                    .any(|i| i.epic_id == Some(o.epic_id) && i.task_id.is_none() && i.is_open());
                if held {
                    return;
                }
                if let Err(e) = db.raise_orchestrator_down_item(o.id).await {
                    self.failed(format!(
                        "Could not raise the item for orchestrator {}, which is down: {e:#}",
                        o.name
                    ));
                }
            }
            OrchestratorAction::CloseGone(epic, window) => {
                let runner = self.runner.clone();
                let target = window.clone();
                let result = run_blocking(move || {
                    tmux::close_orphaned_orchestrator(epic, &target, &*runner)
                })
                .await;
                if let Err(e) = result {
                    // The switch row is gone. Keep its last window until a
                    // complete tick can establish that it no longer needs us.
                    self.seen_here
                        .lock_unpoisoned()
                        .insert(epic, Some(window.clone()));
                    self.failed(format!(
                        "Could not close {window}, the window of an orchestrator that was switched off: {e:#}"
                    ));
                }
            }
        }
    }

    /// Close a live session's window, then record an end that is no death.
    /// `false`, with an error on the board, when either fails; `why` ends the
    /// error's first clause.
    async fn end_session(&self, o: &Orchestrator, why: &str, request: &str) -> bool {
        if let Some(window) = o.tmux_window.clone() {
            if let Err(e) = self.close_window(window).await {
                self.failed(format!(
                    "Could not close orchestrator {}'s window{why}: {e:#}",
                    o.name
                ));
                return false;
            }
        }
        if let Err(e) = self
            .database
            .end_orchestrator_run(o.id, false, request)
            .await
        {
            self.failed(format!(
                "Could not end orchestrator {}'s session{why}: {e:#}",
                o.name
            ));
            return false;
        }
        true
    }

    /// Switch the operator to `window`, `whose` naming it in an error.
    async fn switch_to(&self, window: TmuxWindow, whose: &str) {
        let runner = self.runner.clone();
        if let Err(e) = run_blocking(move || tmux::select_window(&window, &*runner)).await {
            self.failed(format!("Could not switch to {whose}'s window: {e:#}"));
        }
    }

    /// Show Decisions in the companion for this orchestrator visit.
    async fn select_decisions(&self, window: TmuxWindow, epic: Option<EpicId>) {
        let runner = self.runner.clone();
        match run_blocking(move || crate::dispatch::focus_decisions(&window, epic, &*runner)).await
        {
            Ok(pane) => self.opener.decisions.request(epic, pane),
            Err(e) => self.failed(format!("Could not open Decisions: {e:#}")),
        }
    }

    /// Close an orchestrator's window off the async runtime; `Ok` when it is
    /// gone.
    async fn close_window(&self, window: TmuxWindow) -> anyhow::Result<()> {
        let runner = self.runner.clone();
        run_blocking(move || crate::dispatch::end_orchestrator(&window, &*runner)).await
    }

    async fn enter(&self, o: &Orchestrator, window: TmuxWindow, target: OrchestratorTarget) {
        match target {
            OrchestratorTarget::Window => {
                self.switch_to(window, &format!("orchestrator {}", o.name))
                    .await
            }
            OrchestratorTarget::Decisions => self.select_decisions(window, Some(o.epic_id)).await,
        }
        self.wake_states().entry(o.epic_id).or_default().visit = Some(Visit::default());
    }

    async fn start_and_select(
        &self,
        o: &Orchestrator,
        snapshot: &store::OrchestratorTickInputs,
        hidden: &HashSet<EpicId>,
        opening: Option<OrchestratorTarget>,
        visit: Option<Visit>,
    ) {
        if opening.is_some() {
            if let Err(e) = self.database.restart_orchestrator(o.id).await {
                self.failed(format!("Could not start orchestrator {}: {e:#}", o.name));
                return;
            }
        }
        if let Some(window) = self.start_session(o, snapshot, hidden).await {
            self.seen_here
                .lock_unpoisoned()
                .insert(o.epic_id, Some(window.clone()));
            self.wake_states().insert(
                o.epic_id,
                WakeState {
                    visit,
                    started_here: true,
                    ..WakeState::default()
                },
            );
            if let Some(target) = opening {
                self.enter(o, window, target).await;
            }
        }
    }

    // A start write can span a reconnect, even when its UUID is visible
    // afterwards. Check again at handoff before launching either harness.
    async fn launch_session_id(
        &self,
        snapshot: &store::OrchestratorTickInputs,
        session: anyhow::Result<Option<DispatchSessionId>>,
    ) -> anyhow::Result<DispatchSessionId> {
        self.check_launch_subscription(snapshot).await?;
        session?.ok_or_else(|| anyhow::anyhow!("missing orchestrator session UUID"))
    }

    async fn check_launch_subscription(
        &self,
        snapshot: &store::OrchestratorTickInputs,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.database.still_seeded(Some(snapshot.seeding)).await,
            "launch deferred because the store subscription disconnected or changed"
        );
        Ok(())
    }

    /// Prompt-only reads must belong to the tick that chose this launch.
    /// Bulk reads otherwise silently omit rows on a disconnect or decode error.
    async fn check_launch_reads(
        &self,
        snapshot: &store::OrchestratorTickInputs,
        extra_kinds: &[&str],
    ) -> anyhow::Result<()> {
        let unreadable = self.database.unreadable_rows().await;
        self.check_launch_subscription(snapshot).await?;
        if let Some(row) = unreadable.iter().find(|row| {
            extra_kinds.contains(&row.kind)
                || crate::models::ORCHESTRATOR_TICK_KINDS.contains(&row.kind)
        }) {
            anyhow::bail!(
                "launch deferred because this board cannot decode {} {}: {}",
                row.kind,
                row.key,
                row.reason
            );
        }
        Ok(())
    }

    async fn start_session(
        &self,
        o: &Orchestrator,
        snapshot: &store::OrchestratorTickInputs,
        hidden: &HashSet<EpicId>,
    ) -> Option<TmuxWindow> {
        let store::OrchestratorTickInputs {
            epics,
            orchestrations,
            ..
        } = snapshot;
        let db = &self.database;
        let (Some(epic), Some(on)) = (
            epics.iter().find(|e| e.id == o.epic_id),
            orchestrations.iter().find(|on| on.epic_id == o.epic_id),
        ) else {
            self.start_failed(
                o,
                &format!(
                    "epic {} or its orchestrator switch is not on the board",
                    o.epic_id
                ),
            );
            return None;
        };
        // The store records the session under the orchestrator's name
        // (`orchestrators.allium: StartOrchestratorSession`).
        let Some(window) = TmuxWindow::parse(&o.name) else {
            self.start_failed(o, "its name cannot name a tmux window");
            return None;
        };
        let dir = match crate::dispatch::conversation_dir(
            &self.data_dir,
            o.epic_id,
            &o.migrated_directory,
        ) {
            Ok(dir) => dir,
            Err(e) => {
                self.start_failed(o, &e.to_string());
                return None;
            }
        };
        // A session that died may have died of its conversation; the next one
        // starts fresh, and the prompt carries what it needs (O13).
        let resume = match crate::dispatch::resume_orchestrator(
            &self.claude_json,
            &dir,
            o,
            epic.orchestrator_model,
        ) {
            Ok(resume) => resume,
            Err(e) => {
                self.start_failed(o, &format!("{e:#}"));
                return None;
            }
        };
        let prompt = match self.prompt(o, epic, on, snapshot, hidden).await {
            Ok(prompt) => prompt,
            Err(e) => {
                self.start_failed(o, &format!("{e:#}"));
                return None;
            }
        };
        if let Err(e) = db.start_orchestrator_session(o.id, resume).await {
            self.start_failed(o, &format!("the store refused the start: {e:#}"));
            return None;
        }
        let session = db
            .list_orchestrators()
            .await
            .into_iter()
            .find(|row| row.id == o.id)
            .and_then(|row| row.dispatch_session_id);
        let session = match self.launch_session_id(snapshot, Ok(session)).await {
            Ok(session) => session,
            Err(e) => {
                self.start_failed(o, &format!("{e:#}"));
                if let Err(e) = db.end_orchestrator_session(o.id, true).await {
                    self.start_failed(o, &format!("cannot close session: {e}"));
                }
                return None;
            }
        };
        let prompt = format!("{prompt}\nYour Dispatch session UUID is {session}.\n");
        let runner = self.runner.clone();
        let claude_json = self.claude_json.clone();
        let name = o.name.clone();
        let epic_id = o.epic_id;
        let model = epic.orchestrator_model;
        let opened = window.clone();
        let launched = run_blocking(move || {
            crate::dispatch::launch_orchestrator(
                &crate::dispatch::OrchestratorLaunch {
                    session,
                    name: &name,
                    epic: epic_id,
                    window: &window,
                    dir: &dir,
                    prompt: &prompt,
                    claude_json: &claude_json,
                    resume,
                    model,
                },
                &*runner,
            )
        })
        .await;
        let Err(e) = launched else {
            return Some(opened);
        };
        self.start_failed(o, &format!("{e:#}"));
        if let Err(e) = db.end_orchestrator_session(o.id, true).await {
            self.failed(format!(
                "Could not record that orchestrator {}'s start failed: {e:#}",
                o.name
            ));
        }
        None
    }

    fn failed(&self, text: String) {
        tracing::error!("the orchestrator runner failed: {text}");
        self.tell_error(text);
    }

    /// A start that did not happen, as an error on the board.
    fn start_failed(&self, o: &Orchestrator, why: &str) {
        self.failed(format!(
            "Orchestrator {} of epic {} did not start: {why}",
            o.name, o.epic_id
        ));
    }

    async fn prompt(
        &self,
        o: &Orchestrator,
        epic: &Epic,
        on: &EpicOrchestration,
        snapshot: &store::OrchestratorTickInputs,
        hidden: &HashSet<EpicId>,
    ) -> anyhow::Result<String> {
        use crate::models::row_kind;
        let store::OrchestratorTickInputs { epics, tasks, .. } = snapshot;
        let ids = crate::models::epics::descendant_epic_ids(o.epic_id, epics);
        let mut mine: Vec<&Task> = tasks
            .iter()
            .filter(|t| t.epic_id.is_some_and(|e| ids.contains(&e)))
            .collect();
        mine.sort_by_key(|t| (t.sort_order.unwrap_or(i64::MAX), t.id.0));
        let mut listed = Vec::with_capacity(mine.len());
        for t in mine {
            let ready = self.database.ready_mark(t.id).await?.map(|m| m.marked_by);
            listed.push(crate::dispatch::OrchestratorPromptTask {
                id: t.id,
                title: t.title.clone(),
                status: t.status,
                sub_status: t.sub_status,
                ready,
                agent: t.agent_name.clone(),
                hidden: crate::models::task_hidden_by_epics(hidden, t),
            });
        }
        let (notes, github) = tokio::join!(
            self.database.list_epic_notes(),
            self.database.list_repo_github_paths()
        );
        let github_paths = crate::dispatch::subtree_github_paths(epic.id, epics, tasks, &github);
        let memory = crate::dispatch::OrchestratorMemory {
            notes,
            open_items: snapshot.items.clone(),
            log: log_of(snapshot, epic.id).to_vec(),
            rules: crate::dispatch::epic_orchestrator_rules_text(
                &self.rules_folder,
                o.epic_id,
                &github_paths,
            ),
        };
        let prompt =
            crate::dispatch::build_orchestrator_prompt(&o.name, epic, on, &listed, &memory);
        self.check_launch_reads(snapshot, &[row_kind::EPIC_NOTE, row_kind::REPO_PATH])
            .await?;
        Ok(prompt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::test_tmux_window;
    use crate::models::{EpicBuilder, StartRule, TaskBuilder};
    use OrchestratorAction::*;

    /// This machine's board orchestrator down, its restart spent, so a test of
    /// epic orchestrators scripts no tmux call for it.
    async fn board_orchestrator_down(db: &crate::store::Store) {
        db.ensure_board_orchestrator().await.unwrap();
        for _ in 0..2 {
            db.start_board_orchestrator_session(false).await.unwrap();
            db.end_board_orchestrator_session(true).await.unwrap();
        }
    }

    const HOST: &str = "host-a";

    fn switch(epic: u128) -> EpicOrchestration {
        EpicOrchestration {
            epic_id: EpicId(epic),
            host: HOST.into(),
            start_rule: StartRule::MarkedOnly,
            max_parallel: None,
            switched_on_at: chrono::Utc::now(),
            closing_requested_at: String::new(),
        }
    }

    fn task(id: u128, epic: u128, status: TaskStatus) -> Task {
        TaskBuilder::new(id).epic(Some(epic)).status(status).build()
    }

    fn row(id: i64, epic: u128, host: &str) -> Orchestrator {
        Orchestrator {
            dispatch_session_id: None,
            migrated_directory: String::new(),
            id,
            epic_id: EpicId(epic),
            host: host.into(),
            name: format!("o{id}"),
            tmux_window: None,
            started_at: None,
            restarted_once: false,
            session_died: false,
            last_turn_at: None,
            restart_asked_at: None,
        }
    }

    fn live(mut o: Orchestrator) -> Orchestrator {
        o.tmux_window = TmuxWindow::parse(&o.name);
        o
    }

    /// The window the store records for `epic`'s orchestrator on this board's
    /// host: the orchestrator's name, which the store picks when it creates
    /// the row, so the row is created here.
    async fn orchestrator_window(
        db: &std::sync::Arc<crate::store::Store>,
        epic: EpicId,
    ) -> TmuxWindow {
        crate::store::OrchestratorStore::ensure_orchestrator(&**db, epic)
            .await
            .unwrap();
        let row = crate::store::OrchestratorStore::list_orchestrators(&**db)
            .await
            .into_iter()
            .find(|o| o.epic_id == epic)
            .unwrap();
        TmuxWindow::parse(&row.name).unwrap()
    }

    fn windows(names: &[&str]) -> HashSet<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    fn plan(
        epics: &[Epic],
        switches: &[EpicOrchestration],
        tasks: &[Task],
        rows: &[Orchestrator],
        names: Option<&HashSet<String>>,
    ) -> Vec<OrchestratorAction> {
        plan_hiding(epics, switches, tasks, rows, names, &[])
    }

    fn plan_hiding(
        epics: &[Epic],
        switches: &[EpicOrchestration],
        tasks: &[Task],
        rows: &[Orchestrator],
        names: Option<&HashSet<String>>,
        hidden: &[u128],
    ) -> Vec<OrchestratorAction> {
        plan_full(epics, switches, tasks, &[], rows, names, hidden)
    }

    fn plan_full(
        epics: &[Epic],
        switches: &[EpicOrchestration],
        tasks: &[Task],
        items: &[WaitingItem],
        rows: &[Orchestrator],
        names: Option<&HashSet<String>>,
        hidden: &[u128],
    ) -> Vec<OrchestratorAction> {
        let hidden: HashSet<EpicId> = hidden.iter().map(|&e| EpicId(e)).collect();
        plan_orchestrators(
            &sessions_needed(epics, tasks, items),
            &BTreeSet::new(),
            switches,
            rows,
            names,
            &BTreeMap::new(),
            &crate::models::hidden_epic_closure(&hidden, epics),
        )
    }

    fn item(epic: u128, host: &str, task: Option<u128>) -> WaitingItem {
        WaitingItem {
            id: 1,
            epic_id: Some(EpicId(epic)),
            host: host.into(),
            task_id: task.map(crate::models::TaskId),
            about: "which way?".into(),
            tried: "asked".into(),
            recommendation: "left".into(),
            options: vec![],
            answer: None,
            raised_at: chrono::Utc::now(),
            notified_at: None,
            resolved_at: None,
        }
    }

    /// orchestrators.allium: OneOrchestratorPerEpic, read at the lowest id.
    #[test]
    fn two_rows_of_one_epic_start_only_the_lowest_id() {
        let epics = [EpicBuilder::new(1).build()];
        let tasks = [task(10, 1, TaskStatus::Running)];
        let rows = [row(7, 1, "host-b"), row(5, 1, HOST)];

        let actions = plan_full(&epics, &[switch(1)], &tasks, &[], &rows, None, &[]);

        let started: Vec<i64> = actions
            .iter()
            .filter_map(|a| match a {
                OrchestratorAction::Start(o) => Some(o.id),
                _ => None,
            })
            .collect();
        assert_eq!(started, vec![5]);
    }

    /// orchestrators.allium: needs_session. An open item of this machine
    /// keeps the session after the last task is done.
    #[test]
    fn an_open_item_here_keeps_a_finished_epics_session() {
        let epics = [EpicBuilder::new(1).build()];
        let tasks = [task(10, 1, TaskStatus::Done)];
        let items = [item(1, HOST, None)];
        let rows = [live(row(5, 1, HOST))];

        let kept = plan_full(
            &epics,
            &[switch(1)],
            &tasks,
            &items,
            &rows,
            Some(&windows(&["o5"])),
            &[],
        );
        assert!(kept.is_empty(), "{kept:?}");

        let down = [row(5, 1, HOST)];
        let started = plan_full(
            &epics,
            &[switch(1)],
            &tasks,
            &items,
            &down,
            Some(&windows(&[])),
            &[],
        );
        assert_eq!(started, vec![Start(down[0].clone())]);
    }

    #[test]
    fn an_open_item_here_creates_the_row() {
        let epics = [EpicBuilder::new(1).build()];
        let tasks = [task(10, 1, TaskStatus::Done)];
        let items = [item(1, HOST, None)];

        let actions = plan_full(
            &epics,
            &[switch(1)],
            &tasks,
            &items,
            &[],
            Some(&windows(&[])),
            &[],
        );

        assert_eq!(actions, vec![Ensure(EpicId(1))]);
    }

    #[test]
    fn another_epics_item_or_a_resolved_one_does_not_keep_the_session() {
        let epics = [EpicBuilder::new(1).build()];
        let tasks = [task(10, 1, TaskStatus::Done)];
        let mut resolved = item(1, HOST, None);
        resolved.resolved_at = Some(chrono::Utc::now());
        let rows = [live(row(5, 1, HOST))];

        let kept = plan_full(
            &epics,
            &[switch(1)],
            &tasks,
            &[item(1, "host-b", None)],
            &rows,
            Some(&windows(&["o5"])),
            &[],
        );
        assert_eq!(
            kept,
            vec![],
            "an open item keeps it, whatever host it names"
        );
        for items in [vec![resolved], vec![item(2, HOST, None)]] {
            let actions = plan_full(
                &epics,
                &[switch(1)],
                &tasks,
                &items,
                &rows,
                Some(&windows(&["o5"])),
                &[],
            );
            assert_eq!(actions, vec![End(rows[0].clone())], "{items:?}");
        }
    }

    /// orchestrators.allium: OrchestratorThatKeepsDyingWaitsForTheOperator.
    /// Its own item keeps the session wanted, but never restarts a session
    /// that died after its one restart.
    #[test]
    fn the_down_item_on_a_finished_epic_gives_up_and_never_starts() {
        let epics = [EpicBuilder::new(1).build()];
        let tasks = [task(10, 1, TaskStatus::Done)];
        let items = [item(1, HOST, None)];
        let mut down = row(5, 1, HOST);
        down.restarted_once = true;
        down.session_died = true;

        let actions = plan_full(
            &epics,
            &[switch(1)],
            &tasks,
            &items,
            &[down.clone()],
            Some(&windows(&[])),
            &[],
        );

        assert_eq!(actions, vec![GiveUp(down)]);
    }

    #[test]
    fn a_hidden_epic_with_an_open_item_starts_nothing() {
        let epics = [EpicBuilder::new(1).build()];
        let tasks = [task(10, 1, TaskStatus::Done)];
        let items = [item(1, HOST, None)];
        let rows = [row(5, 1, HOST)];

        let actions = plan_full(
            &epics,
            &[switch(1)],
            &tasks,
            &items,
            &rows,
            Some(&windows(&[])),
            &[1],
        );

        assert!(actions.is_empty(), "{actions:?}");
    }

    /// board-layout.allium: "Hiding stops the hidden work".
    #[test]
    fn a_hidden_epics_live_session_is_ended() {
        let epics = [EpicBuilder::new(1).build()];
        let tasks = [task(10, 1, TaskStatus::Running)];
        let rows = [live(row(5, 1, HOST))];

        let actions = plan_hiding(
            &epics,
            &[switch(1)],
            &tasks,
            &rows,
            Some(&windows(&["o5"])),
            &[1],
        );

        assert_eq!(actions, vec![End(rows[0].clone())]);
    }

    #[test]
    fn a_hidden_epic_starts_no_session_and_never_gives_up() {
        let epics = [EpicBuilder::new(1).build()];
        let tasks = [task(10, 1, TaskStatus::Backlog)];
        let mut down = row(5, 1, HOST);
        down.restarted_once = true;
        down.session_died = true;

        for rows in [vec![row(5, 1, HOST)], vec![down]] {
            let actions = plan_hiding(
                &epics,
                &[switch(1)],
                &tasks,
                &rows,
                Some(&windows(&[])),
                &[1],
            );
            assert!(actions.is_empty(), "{actions:?}");
        }
    }

    #[test]
    fn an_ancestor_on_the_hide_list_pauses_a_sub_epics_orchestrator() {
        let epics = [
            EpicBuilder::new(1).build(),
            EpicBuilder::new(2).parent(Some(1)).build(),
        ];
        let tasks = [task(10, 2, TaskStatus::Backlog)];
        let rows = [row(5, 2, HOST)];

        let actions = plan_hiding(
            &epics,
            &[switch(2)],
            &tasks,
            &rows,
            Some(&windows(&[])),
            &[1],
        );

        assert!(actions.is_empty(), "{actions:?}");
    }

    #[test]
    fn a_hidden_sub_epic_leaves_its_parents_orchestrator_running() {
        let epics = [
            EpicBuilder::new(1).build(),
            EpicBuilder::new(2).parent(Some(1)).build(),
        ];
        let tasks = [task(10, 2, TaskStatus::Backlog)];
        let rows = [row(5, 1, HOST)];

        let actions = plan_hiding(
            &epics,
            &[switch(1)],
            &tasks,
            &rows,
            Some(&windows(&[])),
            &[2],
        );

        assert_eq!(actions, vec![Start(rows[0].clone())]);
    }

    #[test]
    fn an_orchestrated_epic_with_open_work_gets_a_row() {
        let epics = [EpicBuilder::new(1).build()];
        let tasks = [task(10, 1, TaskStatus::Backlog)];

        let actions = plan(&epics, &[switch(1)], &tasks, &[], Some(&windows(&[])));

        assert_eq!(actions, vec![Ensure(EpicId(1))]);
    }

    #[test]
    fn no_open_work_wants_no_row_and_no_session() {
        let epics = [EpicBuilder::new(1).build()];
        let done = [task(10, 1, TaskStatus::Done)];
        assert!(plan(&epics, &[switch(1)], &done, &[], Some(&windows(&[]))).is_empty());
        assert!(plan(&epics, &[switch(1)], &[], &[], Some(&windows(&[]))).is_empty());
    }

    #[test]
    fn open_work_in_a_sub_epic_counts() {
        let epics = [
            EpicBuilder::new(1).build(),
            EpicBuilder::new(2).parent(Some(1)).build(),
        ];
        let tasks = [task(10, 2, TaskStatus::Review)];
        let rows = [row(5, 1, HOST)];

        let actions = plan(&epics, &[switch(1)], &tasks, &rows, Some(&windows(&[])));

        assert_eq!(actions, vec![Start(rows[0].clone())]);
    }

    #[test]
    fn a_live_wanted_session_is_left_alone() {
        let epics = [EpicBuilder::new(1).build()];
        let tasks = [task(10, 1, TaskStatus::Running)];
        let rows = [live(row(5, 1, HOST))];

        let actions = plan(
            &epics,
            &[switch(1)],
            &tasks,
            &rows,
            Some(&windows(&["o5", "TUI"])),
        );

        assert!(actions.is_empty(), "{actions:?}");
    }

    #[test]
    fn a_live_session_with_nothing_open_is_ended() {
        let epics = [EpicBuilder::new(1).build()];
        let tasks = [task(10, 1, TaskStatus::Done)];
        let rows = [live(row(5, 1, HOST))];

        let actions = plan(&epics, &[switch(1)], &tasks, &rows, Some(&windows(&["o5"])));

        assert_eq!(actions, vec![End(rows[0].clone())]);
    }

    fn at(minute: u32) -> chrono::DateTime<chrono::Utc> {
        use chrono::TimeZone;
        chrono::Utc
            .with_ymd_and_hms(2026, 12, 15, 10, minute, 0)
            .unwrap()
    }

    fn asked(mut o: Orchestrator, asked: u32, turn: Option<u32>) -> Orchestrator {
        o.restart_asked_at = Some(at(asked));
        o.last_turn_at = turn.map(at);
        o
    }

    #[test]
    fn a_session_whose_turn_ended_after_a_restart_ask_is_restarted() {
        let epics = [EpicBuilder::new(1).build()];
        let tasks = [task(10, 1, TaskStatus::Running)];
        let rows = [asked(live(row(5, 1, HOST)), 1, Some(2))];

        let actions = plan(&epics, &[switch(1)], &tasks, &rows, Some(&windows(&["o5"])));

        assert_eq!(actions, vec![Restart(rows[0].clone())]);
    }

    #[test]
    fn a_restart_ask_waits_for_a_turn_that_ends_after_it() {
        let epics = [EpicBuilder::new(1).build()];
        let tasks = [task(10, 1, TaskStatus::Running)];
        for turn in [None, Some(1), Some(2)] {
            let rows = [asked(live(row(5, 1, HOST)), 2, turn)];

            let actions = plan(&epics, &[switch(1)], &tasks, &rows, Some(&windows(&["o5"])));

            assert!(actions.is_empty(), "turn {turn:?}: {actions:?}");
        }
    }

    #[test]
    fn a_due_restart_of_a_session_no_longer_wanted_only_ends_it() {
        let epics = [EpicBuilder::new(1).build()];
        let tasks = [task(10, 1, TaskStatus::Done)];
        let rows = [asked(live(row(5, 1, HOST)), 1, Some(2))];

        let actions = plan(&epics, &[switch(1)], &tasks, &rows, Some(&windows(&["o5"])));

        assert_eq!(actions, vec![End(rows[0].clone())]);
    }

    #[test]
    fn a_lost_window_is_recorded_and_the_session_restarted() {
        let epics = [EpicBuilder::new(1).build()];
        let tasks = [task(10, 1, TaskStatus::Backlog)];
        let rows = [live(row(5, 1, HOST))];

        let actions = plan(&epics, &[switch(1)], &tasks, &rows, Some(&windows(&[])));

        let died = Orchestrator {
            session_died: true,
            ..rows[0].clone()
        };
        assert_eq!(actions, vec![WindowLost(rows[0].clone()), Start(died)]);
    }

    #[test]
    fn a_second_death_in_a_row_waits_for_the_operator() {
        let epics = [EpicBuilder::new(1).build()];
        let tasks = [task(10, 1, TaskStatus::Backlog)];
        let mut restarted = live(row(5, 1, HOST));
        restarted.restarted_once = true;

        let actions = plan(
            &epics,
            &[switch(1)],
            &tasks,
            &[restarted.clone()],
            Some(&windows(&[])),
        );
        assert_eq!(
            actions,
            vec![WindowLost(restarted.clone()), GiveUp(restarted)]
        );

        let mut down = row(5, 1, HOST);
        down.restarted_once = true;
        down.session_died = true;
        let actions = plan(
            &epics,
            &[switch(1)],
            &tasks,
            &[down.clone()],
            Some(&windows(&[])),
        );
        assert_eq!(actions, vec![GiveUp(down)]);
    }

    #[test]
    fn an_unreadable_tmux_loses_no_window_and_closes_none() {
        let epics = [EpicBuilder::new(1).build()];
        let tasks = [task(10, 1, TaskStatus::Backlog)];
        let rows = [live(row(5, 1, HOST))];

        assert!(plan(&epics, &[switch(1)], &tasks, &rows, None).is_empty());
    }

    #[test]
    fn a_row_naming_another_host_is_this_boards() {
        let epics = [EpicBuilder::new(1).build()];
        let tasks = [task(10, 1, TaskStatus::Backlog)];
        let rows = [row(6, 1, "host-b")];

        let actions = plan(&epics, &[switch(1)], &tasks, &rows, Some(&windows(&[])));

        assert_eq!(actions, vec![Start(rows[0].clone())]);
    }

    #[test]
    fn the_window_of_a_row_seen_here_that_went_is_closed() {
        let names = windows(&["epic-7", "o5"]);
        let epics = [EpicBuilder::new(1).build()];
        let tasks = [task(10, 1, TaskStatus::Running)];
        let rows = [live(row(5, 1, HOST))];
        let seen = BTreeMap::from([(EpicId(1), None), (EpicId(7), None)]);

        let actions = plan_orchestrators(
            &sessions_needed(&epics, &tasks, &[]),
            &BTreeSet::new(),
            &[switch(1)],
            &rows,
            Some(&names),
            &seen,
            &HashSet::new(),
        );

        assert_eq!(
            actions,
            vec![CloseGone(
                EpicId(7),
                TmuxWindow::legacy_for_orchestrator(EpicId(7))
            )]
        );
    }

    /// A session started before the window was named after its epic keeps
    /// its old window, and switching it off closes that one.
    #[test]
    fn the_window_closed_is_the_one_the_row_recorded() {
        let names = windows(&["orch-7"]);
        let seen = BTreeMap::from([(EpicId(7), Some(test_tmux_window("orch-7")))]);

        let actions = plan_orchestrators(
            &HashSet::new(),
            &BTreeSet::new(),
            &[],
            &[],
            Some(&names),
            &seen,
            &HashSet::new(),
        );

        assert_eq!(
            actions,
            vec![CloseGone(EpicId(7), test_tmux_window("orch-7"))]
        );
    }

    /// Another board on the same tmux server, or this board before its rows
    /// arrive, sees windows it never saw a row for: it closes none of them.
    #[test]
    fn a_window_this_board_never_saw_a_row_for_is_left_alone() {
        let names = windows(&["epic-7", "o5"]);
        let epics = [EpicBuilder::new(1).build()];

        assert!(plan(&epics, &[], &[], &[], Some(&names)).is_empty());
    }

    // -- One tick after another, over the in-memory store --------------------

    use crate::process::MockProcessRunner;
    use crate::store::{EpicCrud, OrchestratorStore, TaskCrud};

    fn listing(names: &str) -> anyhow::Result<std::process::Output> {
        MockProcessRunner::ok_with_stdout(names.as_bytes())
    }

    /// An inbox socket registered in `sessions` under `name`, as Claude
    /// Code registers a live session.
    use crate::claude_inbox::fake::{self, Inbox};

    fn bind(home: &std::path::Path, row: &Orchestrator) {
        fake::bind(home, row.dispatch_session_id.unwrap(), &row.name);
    }

    fn inbox(home: &std::path::Path, row: &Orchestrator) -> Inbox {
        bind(home, row);
        fake::session(&home.join("sessions"), &row.name)
    }

    fn assert_nothing_typed(runner: &MockProcessRunner) {
        assert!(
            !runner
                .flattened_calls()
                .iter()
                .any(|c| c.contains("send-keys")),
            "nothing is typed into the window"
        );
    }

    /// The message lines the inbox has received since the last call.
    fn received(inbox: &Inbox) -> Vec<String> {
        std::mem::take(&mut *inbox.lock().unwrap())
    }

    // obligation: rule-failure.EpicCloseRequestsOneSession.1
    #[test]
    fn only_a_new_visible_close_wakes_a_resting_orchestrator_and_counts_a_slot() {
        let mut epics = [EpicBuilder::new(1).build()];
        let tasks = [task(1, 1, TaskStatus::Done)];
        let rows = [row(1, 1, HOST)];
        let mut switches = [switch(1)];
        let slots = |epics: &[Epic], switches: &[EpicOrchestration], hidden| {
            let board = crate::models::OrchestrationBoard {
                orchestrations: switches.to_vec(),
                orchestrators: rows.to_vec(),
                ..Default::default()
            };
            crate::models::slots_taken(&board, epics, &tasks, &|_| hidden)
        };
        assert_eq!(slots(&epics, &switches, false), 0);
        assert!(plan(&epics, &switches, &tasks, &rows, None).is_empty());
        epics[0].status = TaskStatus::Done;
        assert!(plan(&epics, &[], &tasks, &[], None).is_empty());
        assert!(
            plan(&epics, &switches, &tasks, &rows, None).is_empty(),
            "old Done row"
        );
        switches[0].closing_requested_at = "new close".into();
        assert!(plan_hiding(&epics, &switches, &tasks, &rows, None, &[1]).is_empty());
        assert_eq!(slots(&epics, &switches, true), 0);
        assert_eq!(slots(&epics, &switches, false), 1);
        assert_eq!(
            plan(&epics, &switches, &tasks, &rows, None),
            vec![OrchestratorAction::Start(rows[0].clone())]
        );
    }

    // obligation: rule-success.EpicCloseRequestsOneSession
    #[tokio::test]
    async fn explicit_close_starts_one_closing_session_even_for_a_switch_that_never_ran() {
        let db = crate::runtime::tests::test_db().await;
        board_orchestrator_down(&db).await;
        let epic = db.create_epic("E", "", None).await.unwrap();
        db.switch_orchestrator_on(epic.id, None, None)
            .await
            .unwrap();
        let task = db
            .create_task(
                crate::models::CreateTaskRequest {
                    epic_id: Some(epic.id),
                    ..crate::models::CreateTaskRequest::fixture("t", "/repo")
                },
                &crate::models::ChangeActor::Operator,
            )
            .await
            .unwrap();
        db.patch_task(
            task,
            &crate::models::TaskPatch::new().status(TaskStatus::Done),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
        assert_eq!(snapshot(&db).await.epics[0].status, TaskStatus::Backlog);
        assert!(db.list_waiting_items().await.is_empty());
        db.patch_epic(
            epic.id,
            &crate::models::EpicPatch::new().status(TaskStatus::Done),
        )
        .await
        .unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let claude_json = crate::dispatch::tests::claude_json_with_dispatch_entry(tmp.path());

        // Tick 1, on a host of its own: the plan's listing; the row is
        // created, and its name is the window the session will open under.
        let first = OrchestratorRunner::new(
            db.clone(),
            Arc::new(MockProcessRunner::new(vec![listing("")])),
            tmp.path().join("data"),
            claude_json.clone(),
            tmp.path().join("sessions"),
            tmp.path().join("rules"),
        );
        first.tick().await;
        let rows = db.list_orchestrators().await;
        assert_eq!(rows.len(), 1);
        assert!(!rows[0].is_live());
        let window = TmuxWindow::parse(&rows[0].name).unwrap();
        let shown = format!("{}\n", window.as_str());

        let runner = Arc::new(
            MockProcessRunner::new(vec![
                // Tick 2: the plan's listing, the launch's two window checks,
                // the new window, its owner tag and hide, and the epic pane's
                // split and role mark.
                listing(""),
                listing(""),
                listing(""),
                MockProcessRunner::ok(),
                MockProcessRunner::ok(),
                MockProcessRunner::ok(),
                MockProcessRunner::ok_with_stdout(b"%9\n"),
                MockProcessRunner::ok(),
                // Tick 3: the plan's listing; the epic is done, so the summary
                // ask goes to the inbox.
                listing(&shown),
                // Tick 4: the plan's listing, the end's window check, the kill.
                listing(&shown),
                listing(&shown),
                MockProcessRunner::ok(),
            ])
            .with_windows(&[window.as_str()]),
        );
        let (board, mut heard) = tokio::sync::mpsc::unbounded_channel();
        let host = OrchestratorRunner::new(
            db.clone(),
            runner.clone(),
            tmp.path().join("data"),
            claude_json,
            tmp.path().join("sessions"),
            tmp.path().join("rules"),
        )
        .reporting_to(board);
        let finished = |heard: &mut tokio::sync::mpsc::UnboundedReceiver<crate::tui::Message>| {
            std::iter::from_fn(|| heard.try_recv().ok())
                .filter(|m| {
                    matches!(
                        m,
                        crate::tui::Message::Epic(crate::tui::messages::EpicMessage::EpicFinished(
                            _
                        ))
                    )
                })
                .count()
        };

        host.tick().await;
        let row = db.list_orchestrators().await.remove(0);
        assert_eq!(row.tmux_window.as_ref(), Some(&window));
        assert_eq!(
            window.as_str(),
            row.name,
            "the window is the orchestrator's name"
        );
        assert!(
            runner
                .flattened_calls()
                .iter()
                .any(|c| c.ends_with(&format!("@dispatch_owner epic:{}", epic.id))),
            "the orchestrator's pane is tagged with its epic"
        );
        assert!(row.started_at.is_some());
        let opened = runner.flattened_calls();
        assert!(
            opened
                .iter()
                .any(|c| c.contains("new-window") && c.contains(window.as_str())),
            "{opened:?}"
        );

        let orchestrator_inbox = inbox(tmp.path(), &row);
        host.tick().await;
        let row = db.list_orchestrators().await.remove(0);
        assert!(row.is_live(), "it waits for the closing summary");
        let asked = received(&orchestrator_inbox);
        assert!(
            asked
                .iter()
                .any(|c| c.contains("record your closing summary")),
            "{asked:?}"
        );
        assert_nothing_typed(&runner);

        assert_eq!(finished(&mut heard), 0, "not before the session ends");
        db.record_orchestrator_summary(&row.name, "delivered the step")
            .await
            .unwrap();
        host.tick().await;
        // NotifyEpicFinished: the board hears of the finish once.
        assert_eq!(finished(&mut heard), 1);
        let row = db.list_orchestrators().await.remove(0);
        assert!(!row.is_live());
        assert!(snapshot(&db).await.orchestrations[0]
            .closing_requested_at
            .is_empty());
        assert!(!row.session_died, "the board ended it");
        assert!(runner
            .flattened_calls()
            .iter()
            .any(|c| c.contains("kill-window")));
    }

    /// orchestrators.allium: needs_session and EndOrchestratorSession. An
    /// open item keeps a finished epic's session, and the summary ask waits
    /// until it is resolved.
    #[tokio::test]
    async fn an_open_item_holds_a_finished_epics_session_and_its_summary_ask() {
        let db = crate::runtime::tests::test_db().await;
        board_orchestrator_down(&db).await;
        let epic = db.create_epic("E", "", None).await.unwrap();
        db.switch_orchestrator_on(epic.id, None, None)
            .await
            .unwrap();
        let task = db
            .create_task(
                crate::models::CreateTaskRequest {
                    epic_id: Some(epic.id),
                    ..crate::models::CreateTaskRequest::fixture("t", "/repo")
                },
                &crate::models::ChangeActor::Operator,
            )
            .await
            .unwrap();
        let window = orchestrator_window(&db, epic.id).await;
        let shown = format!("{}\n", window.as_str());
        let runner = Arc::new(
            MockProcessRunner::new(vec![
                // Tick 1: the row is created.
                listing(""),
                // Tick 2: the start, as in the test above.
                listing(""),
                listing(""),
                listing(""),
                MockProcessRunner::ok(),
                MockProcessRunner::ok_with_stdout(b"%9\n"),
                MockProcessRunner::ok(),
                // Tick 3: the epic is done but an item is open: nothing.
                listing(&shown),
                // Tick 4: the item is resolved: the summary ask.
                listing(&shown),
                // Tick 5: the end's window check and the kill.
                listing(&shown),
                listing(&shown),
                MockProcessRunner::ok(),
            ])
            .with_windows(&[window.as_str()]),
        );
        let tmp = tempfile::tempdir().unwrap();
        let claude_json = crate::dispatch::tests::claude_json_with_dispatch_entry(tmp.path());
        let (board, mut heard) = tokio::sync::mpsc::unbounded_channel();
        let host = OrchestratorRunner::new(
            db.clone(),
            runner.clone(),
            tmp.path().join("data"),
            claude_json,
            tmp.path().join("sessions"),
            tmp.path().join("rules"),
        )
        .reporting_to(board);
        let finished = |heard: &mut tokio::sync::mpsc::UnboundedReceiver<crate::tui::Message>| {
            std::iter::from_fn(|| heard.try_recv().ok())
                .filter(|m| {
                    matches!(
                        m,
                        crate::tui::Message::Epic(crate::tui::messages::EpicMessage::EpicFinished(
                            _
                        ))
                    )
                })
                .count()
        };
        host.tick().await;
        host.tick().await;
        let row = db.list_orchestrators().await.remove(0);
        assert!(row.is_live());
        let orchestrator_inbox = inbox(tmp.path(), &row);
        let item = db
            .raise_waiting_item(
                &row.name,
                None,
                "which way?",
                "asked",
                &[
                    crate::models::ItemOption {
                        label: "left".into(),
                        leads_to: "the short road".into(),
                        recommended: true,
                    },
                    crate::models::ItemOption {
                        label: "right".into(),
                        leads_to: "the long road".into(),
                        recommended: false,
                    },
                ],
            )
            .await
            .unwrap();
        db.patch_task(
            task,
            &crate::models::TaskPatch::new().status(TaskStatus::Done),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
        db.patch_epic(
            epic.id,
            &crate::models::EpicPatch::new().status(TaskStatus::Done),
        )
        .await
        .unwrap();

        host.tick().await;
        assert!(db.list_orchestrators().await.remove(0).is_live());
        let asked = received(&orchestrator_inbox);
        assert!(
            !asked
                .iter()
                .any(|c| c.contains("record your closing summary")),
            "no summary ask while the item is open: {asked:?}"
        );

        db.resolve_waiting_item(item).await.unwrap();
        host.tick().await;
        assert!(db.list_orchestrators().await.remove(0).is_live());
        let asked = received(&orchestrator_inbox);
        assert!(
            asked
                .iter()
                .any(|c| c.contains("record your closing summary")),
            "{asked:?}"
        );
        assert_eq!(finished(&mut heard), 0, "not before the session ends");

        db.record_orchestrator_summary(&row.name, "delivered the step")
            .await
            .unwrap();
        host.tick().await;
        assert_eq!(finished(&mut heard), 1);
        assert!(!db.list_orchestrators().await.remove(0).is_live());
    }

    /// orchestrators.allium: OrchestratorLaunchesOnItsEpicsModel, through the
    /// host: the start reads the epic's model as it stands.
    #[tokio::test]
    async fn the_session_starts_on_the_epics_orchestrator_model() {
        // obligation: rule-success.StartOrchestratorSession
        for alias in ["sonnet", "gpt-6.3-astra", "gpt-6.2-astra"] {
            check_model_launch(alias).await;
        }
    }

    async fn check_model_launch(alias: &str) {
        let model = crate::models::TaskModel::parse(alias).unwrap();
        let db = crate::runtime::tests::test_db().await;
        board_orchestrator_down(&db).await;
        let epic = db.create_epic("E", "", None).await.unwrap();
        db.update_epic(
            epic.id,
            &crate::models::EpicPatch::new().orchestrator_model(Some(model)),
        )
        .await
        .unwrap();
        db.switch_orchestrator_on(epic.id, None, None)
            .await
            .unwrap();
        db.create_task(
            crate::models::CreateTaskRequest {
                epic_id: Some(epic.id),
                ..crate::models::CreateTaskRequest::fixture("t", "/repo")
            },
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
        let window = orchestrator_window(&db, epic.id).await;
        let tmp = tempfile::tempdir().unwrap();
        crate::setup::codex_skills::install_fixture(tmp.path());
        let runner = Arc::new(
            MockProcessRunner::new(vec![
                listing(""),
                listing(""),
                listing(""),
                MockProcessRunner::ok(),
                MockProcessRunner::ok(),
                MockProcessRunner::ok(),
                MockProcessRunner::ok_with_stdout(b"%9\n"),
                MockProcessRunner::ok(),
            ])
            .with_codex_home(tmp.path())
            .with_windows(&[window.as_str()]),
        );
        let claude_json = crate::dispatch::tests::claude_json_with_dispatch_entry(tmp.path());
        let host = OrchestratorRunner::new(
            db.clone(),
            runner.clone(),
            tmp.path().join("data"),
            claude_json,
            tmp.path().join("sessions"),
            tmp.path().join("rules"),
        );

        host.tick().await;
        assert!(db.list_orchestrators().await[0].is_live());
        let opened = runner.flattened_calls();
        if alias != "sonnet" {
            let cmd = opened.iter().find(|c| c.contains("new-window")).unwrap();
            assert!(
                cmd.contains("codex")
                    && cmd.contains(&format!(" -m {alias} "))
                    && cmd.contains(&format!(r#"model="{alias}""#))
                    && cmd.contains("mcp_servers.dispatch.http_headers"),
                "{cmd}"
            );
            // obligation: surface-exposure.OrchestratorSessionPrompt
            let prompt = std::fs::read_to_string(
                crate::dispatch::orchestrator_dir(&tmp.path().join("data"), epic.id)
                    .join(".claude-prompt"),
            )
            .unwrap();
            assert!(
                prompt.contains("dispatch:curate-knowledge")
                    && !prompt.contains("skill://")
                    && cmd.contains("plugins.dispatch@dispatch-local.enabled=true")
                    && prompt.contains("waiting-item_create")
            );
            return;
        }
        assert!(
            opened
                .iter()
                .any(|c| c.contains("new-window") && c.contains(" --model sonnet ")),
            "{opened:?}"
        );
    }

    /// observability.allium: AnUnreadableRowDrivesNoDestructiveAction. A row
    /// seen on this machine that stops decoding has not gone: the tick plans
    /// nothing, and still remembers the row, so its real removal later closes
    /// the window.
    #[tokio::test]
    async fn an_orchestrator_row_that_stops_decoding_does_not_close_its_window() {
        let db = crate::runtime::tests::test_db().await;
        let epic = db.create_epic("E", "", None).await.unwrap();
        db.switch_orchestrator_on(epic.id, None, None)
            .await
            .unwrap();
        let task = db
            .create_task(
                crate::models::CreateTaskRequest {
                    epic_id: Some(epic.id),
                    ..crate::models::CreateTaskRequest::fixture("t", "/repo")
                },
                &crate::models::ChangeActor::Operator,
            )
            .await
            .unwrap();
        db.ensure_orchestrator(epic.id).await.unwrap();
        // No open work and no session: a tick has nothing to start or end.
        db.patch_task(
            task,
            &crate::models::TaskPatch::new().status(TaskStatus::Done),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
        db.patch_epic(
            epic.id,
            &crate::models::EpicPatch::new().status(TaskStatus::Done),
        )
        .await
        .unwrap();
        // The row never started here, so it records no window: the close
        // falls back to the older name.
        let window = TmuxWindow::legacy_for_orchestrator(epic.id);
        let runner = Arc::new(
            MockProcessRunner::new(vec![
                // Tick 1: the plan's listing.
                listing(""),
                // Tick 3: the plan's listing, the close's window check, the
                // kill.
                listing(""),
                listing(&format!("@7\t%4\t\t\t{window}\n")),
                MockProcessRunner::ok(),
            ])
            .with_windows(&[window.as_str()]),
        );
        let tmp = tempfile::tempdir().unwrap();
        let host = OrchestratorRunner::new(
            db.clone(),
            runner.clone(),
            tmp.path().join("data"),
            tmp.path().join(".claude.json"),
            tmp.path().join("sessions"),
            tmp.path().join("rules"),
        );

        host.tick().await;
        let before = runner.flattened_calls().len();
        db.corrupt_orchestrator_rows();
        host.tick().await;
        assert_eq!(
            runner.flattened_calls().len(),
            before,
            "a held tick asks tmux nothing and closes nothing: {:?}",
            runner.flattened_calls()
        );

        db.switch_orchestrator_off(epic.id).await.unwrap();
        host.tick().await;
        assert!(
            runner
                .flattened_calls()
                .iter()
                .any(|c| c.contains("kill-window")),
            "{:?}",
            runner.flattened_calls()
        );
    }

    /// board-layout.allium: "Hiding stops the hidden work". A
    /// hide on this machine's saved filter ends the live session as a pause:
    /// no death, no finished notice. Showing the epic again starts it.
    #[tokio::test]
    async fn a_saved_hide_pauses_the_session_and_showing_the_epic_starts_it_again() {
        use crate::store::SettingsStore;
        let db = crate::runtime::tests::test_db().await;
        board_orchestrator_down(&db).await;
        let epic = db.create_epic("E", "", None).await.unwrap();
        db.switch_orchestrator_on(epic.id, None, None)
            .await
            .unwrap();
        db.create_task(
            crate::models::CreateTaskRequest {
                epic_id: Some(epic.id),
                ..crate::models::CreateTaskRequest::fixture("t", "/repo")
            },
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
        let window = orchestrator_window(&db, epic.id).await;
        let shown = format!("{}\n", window.as_str());
        let start = || {
            vec![
                listing(""),
                listing(""),
                listing(""),
                MockProcessRunner::ok(),
                MockProcessRunner::ok(),
                MockProcessRunner::ok(),
                MockProcessRunner::ok_with_stdout(b"%9\n"),
                MockProcessRunner::ok(),
            ]
        };
        let mut script = start();
        // The hidden tick: the plan's listing, the end's window check, the kill.
        script.extend([listing(&shown), listing(&shown), MockProcessRunner::ok()]);
        script.extend(start());
        let runner = Arc::new(MockProcessRunner::new(script).with_windows(&[window.as_str()]));
        let tmp = tempfile::tempdir().unwrap();
        let claude_json = crate::dispatch::tests::claude_json_with_dispatch_entry(tmp.path());
        let (board, mut heard) = tokio::sync::mpsc::unbounded_channel();
        let host = OrchestratorRunner::new(
            db.clone(),
            runner.clone(),
            tmp.path().join("data"),
            claude_json,
            tmp.path().join("sessions"),
            tmp.path().join("rules"),
        )
        .reporting_to(board);
        host.tick().await;
        assert!(db.list_orchestrators().await[0].is_live());

        db.set_setting_string(
            crate::models::HIDDEN_EPICS_KEY,
            &serde_json::json!([epic.id]).to_string(),
        )
        .await
        .unwrap();
        host.tick().await;

        let row = &db.list_orchestrators().await[0];
        assert!(!row.is_live(), "the hide ends the session");
        assert!(!row.session_died, "a pause is not a death");
        assert!(
            runner
                .flattened_calls()
                .iter()
                .any(|c| c.contains("kill-window")),
            "{:?}",
            runner.flattened_calls()
        );
        assert!(
            !std::iter::from_fn(|| heard.try_recv().ok()).any(|m| matches!(
                m,
                crate::tui::Message::Epic(crate::tui::messages::EpicMessage::EpicFinished(_))
            ))
        );

        db.set_setting_string(crate::models::HIDDEN_EPICS_KEY, "[]")
            .await
            .unwrap();
        host.tick().await;

        assert!(
            db.list_orchestrators().await[0].is_live(),
            "shown again, it starts"
        );
    }

    /// orchestrators.allium: RestartARunningOrchestratorAfterItsTurn. The
    /// board closes the window, records an end that is no death, and starts
    /// the session again at once.
    #[tokio::test]
    async fn a_due_restart_closes_the_window_and_starts_the_session_again() {
        let db = crate::runtime::tests::test_db().await;
        board_orchestrator_down(&db).await;
        let epic = db.create_epic("E", "", None).await.unwrap();
        db.switch_orchestrator_on(epic.id, None, None)
            .await
            .unwrap();
        db.create_task(
            crate::models::CreateTaskRequest {
                epic_id: Some(epic.id),
                ..crate::models::CreateTaskRequest::fixture("t", "/repo")
            },
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
        let window = orchestrator_window(&db, epic.id).await;
        let shown = format!("{}\n", window.as_str());
        let start = || {
            vec![
                listing(""),
                listing(""),
                MockProcessRunner::ok(),
                MockProcessRunner::ok(),
                MockProcessRunner::ok(),
                MockProcessRunner::ok_with_stdout(b"%9\n"),
                MockProcessRunner::ok(),
            ]
        };
        let mut script = vec![listing("")];
        script.extend(start());
        // The restart: the end's window check and the kill, then the start.
        script.extend([listing(&shown), MockProcessRunner::ok()]);
        script.extend(start());
        let runner = Arc::new(MockProcessRunner::new(script).with_windows(&[window.as_str()]));
        let tmp = tempfile::tempdir().unwrap();
        let claude_json = crate::dispatch::tests::claude_json_with_dispatch_entry(tmp.path());
        let host = OrchestratorRunner::new(
            db.clone(),
            runner.clone(),
            tmp.path().join("data"),
            claude_json,
            tmp.path().join("sessions"),
            tmp.path().join("rules"),
        );
        host.tick().await;
        let id = db.list_orchestrators().await[0].id;
        db.ask_orchestrator_restart(id).await.unwrap();
        let asked = db.list_orchestrators().await[0].clone();
        assert!(asked.is_live() && asked.restart_asked_at.is_some());

        host.apply(
            OrchestratorAction::Restart(asked),
            &snapshot(&db).await,
            &HashSet::new(),
        )
        .await;

        let row = &db.list_orchestrators().await[0];
        assert!(row.is_live(), "started again");
        assert!(
            !row.session_died && !row.restarted_once,
            "a restart is no death"
        );
        assert_eq!(row.restart_asked_at, None);
        assert!(
            runner
                .flattened_calls()
                .iter()
                .any(|c| c.contains("kill-window")),
            "{:?}",
            runner.flattened_calls()
        );
        let texts: Vec<String> = snapshot(&db)
            .await
            .log
            .get(&epic.id)
            .into_iter()
            .flatten()
            .map(|e| e.text.clone())
            .collect();
        let tail: Vec<&str> = texts
            .iter()
            .rev()
            .take(3)
            .rev()
            .map(String::as_str)
            .collect();
        assert_eq!(tail, ["restart asked", "session ended", "session started"]);
    }

    #[tokio::test]
    async fn a_deliberate_restart_carries_only_the_still_active_visit() {
        for (selected, elapsed) in [(true, 0), (false, 299), (false, 300)] {
            let db = crate::runtime::tests::test_db().await;
            let epic = db.create_epic("Quiet", "", None).await.unwrap();
            db.switch_orchestrator_on(epic.id, None, None)
                .await
                .unwrap();
            let window = orchestrator_window(&db, epic.id).await;
            let id = db.list_orchestrators().await[0].id;
            db.start_orchestrator_session(id, false).await.unwrap();
            let rows = snapshot(&db).await;
            let mut script = vec![listing(window.as_str()), MockProcessRunner::ok()];
            script.extend(open_script().into_iter().skip(1).take(7));
            let runner = Arc::new(MockProcessRunner::new(script).with_windows(&[window.as_str()]));
            let tmp = tempfile::tempdir().unwrap();
            let host = OrchestratorRunner::new(
                db.clone(),
                runner,
                tmp.path().join("data"),
                crate::dispatch::tests::claude_json_with_dispatch_entry(tmp.path()),
                tmp.path().join("sessions"),
                tmp.path().join("rules"),
            );
            let start = Instant::now();
            let state = WakeState {
                visit: Some(Visit {
                    away_since: Some(start),
                    last_turn: None,
                }),
                summary_request: "old".into(),
                ..WakeState::default()
            };
            let marker = state.retired.clone();
            host.wake_states().insert(epic.id, state);
            let shown = tmux::SessionWindows {
                names: windows(&[window.as_str()]),
                selected: if selected {
                    windows(&[window.as_str()])
                } else {
                    HashSet::new()
                },
            };
            let mut needed = HashSet::new();
            host.keep_visits(
                &mut needed,
                &rows,
                Some(&shown),
                start + Duration::from_secs(elapsed),
            );
            assert_eq!(needed.contains(&epic.id), elapsed < 300);
            host.apply(
                Restart(rows.orchestrators[0].clone()),
                &rows,
                &HashSet::new(),
            )
            .await;
            assert!(db.list_orchestrators().await[0].is_live());
            let states = host.wake_states();
            let state = &states[&epic.id];
            assert!(!Arc::ptr_eq(&state.retired, &marker));
            assert!(state.summary_request.is_empty());
            assert_eq!(state.visit.is_some(), elapsed < 300);
            assert_eq!(
                state.visit.as_ref().and_then(|v| v.away_since),
                (!selected && elapsed < 300).then_some(start)
            );
        }
    }

    /// agent-health.allium: WokenByItsSubtreeOnly, the restart ask, then
    /// orchestrators.allium: RestartARunningOrchestratorAfterItsTurn at the
    /// first tick after a turn ends. The new session is told nothing its
    /// prompt shows.
    #[tokio::test]
    async fn a_restart_ask_wakes_the_session_once_and_its_next_turn_restarts_it() {
        let db = crate::runtime::tests::test_db().await;
        board_orchestrator_down(&db).await;
        let epic = db.create_epic("E", "", None).await.unwrap();
        db.switch_orchestrator_on(epic.id, None, None)
            .await
            .unwrap();
        db.create_task(
            crate::models::CreateTaskRequest {
                epic_id: Some(epic.id),
                ..crate::models::CreateTaskRequest::fixture("t", "/repo")
            },
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
        db.ensure_orchestrator(epic.id).await.unwrap();
        let id = db.list_orchestrators().await[0].id;
        db.start_orchestrator_session(id, false).await.unwrap();
        let window = orchestrator_window(&db, epic.id).await;
        let shown = format!("{}\n", window.as_str());
        let mut script = vec![
            // Ticks 1 to 3: the plan's listing; the wakes go to the inbox.
            listing(&shown),
            listing(&shown),
            listing(&shown),
            // Tick 4: the plan's listing, the end's window check and the
            // kill, then the start.
            listing(&shown),
            listing(&shown),
            MockProcessRunner::ok(),
            listing(""),
            listing(""),
            MockProcessRunner::ok(),
            MockProcessRunner::ok(),
            MockProcessRunner::ok(),
            MockProcessRunner::ok_with_stdout(b"%9\n"),
            MockProcessRunner::ok(),
        ];
        // Tick 5: the plan's listing only.
        script.push(listing(&shown));
        let runner = Arc::new(MockProcessRunner::new(script).with_windows(&[window.as_str()]));
        let tmp = tempfile::tempdir().unwrap();
        let host = OrchestratorRunner::new(
            db.clone(),
            runner.clone(),
            tmp.path().join("data"),
            crate::dispatch::tests::claude_json_with_dispatch_entry(tmp.path()),
            tmp.path().join("sessions"),
            tmp.path().join("rules"),
        );
        let row = db.list_orchestrators().await.remove(0);
        let first_inbox = inbox(tmp.path(), &row);
        host.tick().await;
        assert!(received(&first_inbox)[0].contains("the board restarted"));

        db.ask_orchestrator_restart(id).await.unwrap();
        host.tick().await;
        let lines = received(&first_inbox);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains("end your turn now"), "{lines:?}");
        host.tick().await;
        assert!(received(&first_inbox).is_empty(), "the ask wakes once");
        assert!(
            db.list_orchestrators().await[0].is_live(),
            "no turn ended yet"
        );

        // A turn stamped in the ask's own microsecond is not after it.
        while !db.list_orchestrators().await[0].restart_due() {
            db.orchestrator_turn_completed(&row.name).await.unwrap();
        }
        host.tick().await;

        let restarted = db.list_orchestrators().await.remove(0);
        assert!(restarted.is_live() && !restarted.session_died);
        assert_eq!(restarted.restart_asked_at, None);
        assert!(runner
            .flattened_calls()
            .iter()
            .any(|c| c.contains("kill-window")));
        bind(tmp.path(), &restarted);
        host.tick().await;
        assert!(
            received(&first_inbox).is_empty(),
            "the new session's prompt shows the board"
        );
        assert_nothing_typed(&runner);
    }

    /// The same hold for a task the board cannot decode: its epic would
    /// otherwise read as done and the session be ended.
    #[tokio::test]
    async fn an_undecodable_task_holds_the_tick() {
        let db = crate::runtime::tests::test_db().await;
        let epic = db.create_epic("E", "", None).await.unwrap();
        db.switch_orchestrator_on(epic.id, None, None)
            .await
            .unwrap();
        db.plant_undecodable_task_in_epic(99, epic.id.0);
        let runner = Arc::new(MockProcessRunner::new(vec![]));
        let tmp = tempfile::tempdir().unwrap();
        let host = OrchestratorRunner::new(
            db.clone(),
            runner.clone(),
            tmp.path().join("data"),
            tmp.path().join(".claude.json"),
            tmp.path().join("sessions"),
            tmp.path().join("rules"),
        );
        host.tick().await;
        assert!(runner.flattened_calls().is_empty());
        assert!(db.list_orchestrators().await.is_empty(), "no row created");
    }

    /// The wakes read waiting items, task changes and log entries: one the
    /// board cannot decode holds the tick too, or a wake would act on a read
    /// that left it out (a reminder for an item that is open).
    #[tokio::test]
    async fn undecodable_rows_the_wakes_read_hold_the_tick() {
        let db = crate::runtime::tests::test_db().await;
        let epic = db.create_epic("E", "", None).await.unwrap();
        db.switch_orchestrator_on(epic.id, None, None)
            .await
            .unwrap();
        db.plant_undecodable_wake_rows(epic.id.0);

        let store::OrchestratorTickReads::Held(held) = db.orchestrator_tick_reads().await else {
            panic!("expected the tick to be held");
        };
        let mut kinds: Vec<&str> = held.iter().map(|r| r.kind).collect();
        kinds.sort_unstable();
        assert_eq!(
            kinds,
            ["orchestrator log entry", "task change", "waiting item"]
        );
    }

    /// An open the operator asks for during a held tick is answered, not lost.
    #[tokio::test]
    async fn an_open_asked_during_a_held_tick_is_answered() {
        let db = crate::runtime::tests::test_db().await;
        let epic = db.create_epic("E", "", None).await.unwrap();
        db.switch_orchestrator_on(epic.id, None, None)
            .await
            .unwrap();
        db.plant_undecodable_task_in_epic(99, epic.id.0);
        let tmp = tempfile::tempdir().unwrap();
        let (board, mut heard) = tokio::sync::mpsc::unbounded_channel();
        let host = OrchestratorRunner::new(
            db.clone(),
            Arc::new(MockProcessRunner::new(vec![])),
            tmp.path().join("data"),
            tmp.path().join(".claude.json"),
            tmp.path().join("sessions"),
            tmp.path().join("rules"),
        )
        .reporting_to(board);
        host.opener().open_epic(epic.id, OrchestratorTarget::Window);
        host.tick().await;
        let said = status_lines(&mut heard);
        assert!(
            said.iter().any(|t| t.contains("cannot decode task 99")),
            "{said:?}"
        );
    }

    /// observability.allium: an outage leaves the board with no rows, which
    /// is not every row gone. The tick holds, still remembers the windows it
    /// saw, and the first complete tick closes the window of a row that went
    /// meanwhile.
    #[tokio::test]
    async fn an_outage_closes_no_window_and_the_first_complete_tick_closes_a_gone_one() {
        let db = crate::runtime::tests::test_db().await;
        let epic = db.create_epic("E", "", None).await.unwrap();
        db.switch_orchestrator_on(epic.id, None, None)
            .await
            .unwrap();
        db.ensure_orchestrator(epic.id).await.unwrap();
        // The row never started here, so it records no window: the close
        // falls back to the older name.
        let window = TmuxWindow::legacy_for_orchestrator(epic.id);
        let runner = Arc::new(
            MockProcessRunner::new(vec![
                // Tick 1: the plan's listing.
                listing(""),
                // Tick 3: the plan's listing, the close's window check, the
                // kill.
                listing(""),
                listing(&format!("@7\t%4\t\t\t{window}\n")),
                MockProcessRunner::ok(),
            ])
            .with_windows(&[window.as_str()]),
        );
        let tmp = tempfile::tempdir().unwrap();
        let host = OrchestratorRunner::new(
            db.clone(),
            runner.clone(),
            tmp.path().join("data"),
            tmp.path().join(".claude.json"),
            tmp.path().join("sessions"),
            tmp.path().join("rules"),
        );

        host.tick().await;
        let before = runner.flattened_calls().len();
        db.lose_the_connection();
        host.tick().await;
        assert_eq!(
            runner.flattened_calls().len(),
            before,
            "a tick without its rows asks tmux nothing and closes nothing: {:?}",
            runner.flattened_calls()
        );

        db.switch_orchestrator_off(epic.id).await.unwrap();
        db.finish_the_reseed(&[]);
        host.tick().await;
        assert!(
            runner
                .flattened_calls()
                .iter()
                .any(|c| c.contains("kill-window")),
            "{:?}",
            runner.flattened_calls()
        );
    }

    #[tokio::test]
    async fn switched_off_close_retries_after_outage_unless_the_owner_changed() {
        use crate::models::WindowOwner;
        for replaced in [false, true] {
            let db = crate::runtime::tests::test_db().await;
            board_orchestrator_down(&db).await;
            let epic = db.create_epic("E", "", None).await.unwrap();
            db.switch_orchestrator_on(epic.id, None, None)
                .await
                .unwrap();
            let window = orchestrator_window(&db, epic.id).await;
            let owner = WindowOwner::Epic(epic.id);
            let panes = |who: WindowOwner| listing(&format!("@7\t%4\t\t{}\t{window}\n", who.tag()));
            let mut script = vec![
                listing(""),
                MockProcessRunner::fail("lookup failed"),
                listing(""),
                panes(owner),
                MockProcessRunner::fail("kill failed"),
                listing(""),
                panes(if replaced {
                    WindowOwner::BoardOrchestrator
                } else {
                    owner
                }),
            ];
            if !replaced {
                script.push(MockProcessRunner::ok());
            }
            let runner = Arc::new(MockProcessRunner::new(script));
            let tmp = tempfile::tempdir().unwrap();
            let host = OrchestratorRunner::new(
                db.clone(),
                runner.clone(),
                tmp.path().join("data"),
                tmp.path().join(".claude.json"),
                tmp.path().join("sessions"),
                tmp.path().join("rules"),
            );
            host.seen_here
                .lock_unpoisoned()
                .insert(epic.id, Some(window));
            db.switch_orchestrator_off(epic.id).await.unwrap();
            host.tick().await;
            db.notice_the_drop();
            host.tick().await;
            db.finish_the_reseed(&[]);
            host.tick().await;
            host.tick().await;
            let calls = runner.flattened_calls();
            assert_eq!(
                calls
                    .iter()
                    .filter(|c| c.contains("kill-window -t @7"))
                    .count(),
                if replaced { 1 } else { 2 },
                "{calls:?}"
            );
            host.tick().await;
            assert_eq!(calls, runner.flattened_calls(), "the close is settled");
        }
    }

    /// A row the reconnect delivers again keeps its window.
    #[tokio::test]
    async fn a_row_the_reseed_delivers_again_keeps_its_window() {
        let db = crate::runtime::tests::test_db().await;
        let epic = db.create_epic("E", "", None).await.unwrap();
        db.switch_orchestrator_on(epic.id, None, None)
            .await
            .unwrap();
        db.ensure_orchestrator(epic.id).await.unwrap();
        let window = orchestrator_window(&db, epic.id).await;
        let runner = Arc::new(
            MockProcessRunner::new(vec![listing(""), listing(""), listing("")])
                .with_windows(&[window.as_str()]),
        );
        let tmp = tempfile::tempdir().unwrap();
        let host = OrchestratorRunner::new(
            db.clone(),
            runner.clone(),
            tmp.path().join("data"),
            tmp.path().join(".claude.json"),
            tmp.path().join("sessions"),
            tmp.path().join("rules"),
        );

        host.tick().await;
        let held = db.lose_the_connection();
        host.tick().await;
        db.finish_the_reseed(&held);
        host.tick().await;

        assert!(
            !runner
                .flattened_calls()
                .iter()
                .any(|c| c.contains("kill-window")),
            "{:?}",
            runner.flattened_calls()
        );
    }

    /// The opens of a tick that holds for want of rows are answered.
    #[tokio::test]
    async fn an_open_asked_while_the_rows_are_missing_is_answered() {
        let db = crate::runtime::tests::test_db().await;
        let epic = db.create_epic("E", "", None).await.unwrap();
        db.lose_the_connection();
        let tmp = tempfile::tempdir().unwrap();
        let (board, mut heard) = tokio::sync::mpsc::unbounded_channel();
        let runner = Arc::new(MockProcessRunner::new(vec![]));
        let host = OrchestratorRunner::new(
            db.clone(),
            runner.clone(),
            tmp.path().join("data"),
            tmp.path().join(".claude.json"),
            tmp.path().join("sessions"),
            tmp.path().join("rules"),
        )
        .reporting_to(board);
        host.opener().open_epic(epic.id, OrchestratorTarget::Window);
        host.tick().await;
        assert!(runner.flattened_calls().is_empty());
        let said = status_lines(&mut heard);
        assert!(
            said.iter()
                .any(|t| t.contains("did not start") && t.contains("not connected")),
            "{said:?}"
        );
    }

    /// The open of an epic with no switch, on a board that orchestrates
    /// nothing, is answered too.
    #[tokio::test]
    async fn an_open_on_a_board_that_orchestrates_nothing_is_answered() {
        let db = crate::runtime::tests::test_db().await;
        let epic = db.create_epic("E", "", None).await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let (board, mut heard) = tokio::sync::mpsc::unbounded_channel();
        let host = OrchestratorRunner::new(
            db.clone(),
            Arc::new(MockProcessRunner::new(vec![])),
            tmp.path().join("data"),
            tmp.path().join(".claude.json"),
            tmp.path().join("sessions"),
            tmp.path().join("rules"),
        )
        .reporting_to(board);
        host.opener().open_epic(epic.id, OrchestratorTarget::Window);
        host.tick().await;
        let said = status_lines(&mut heard);
        assert!(said.iter().any(|t| t.contains("did not start")), "{said:?}");
    }

    fn status_lines(
        heard: &mut tokio::sync::mpsc::UnboundedReceiver<crate::tui::Message>,
    ) -> Vec<String> {
        std::iter::from_fn(|| heard.try_recv().ok())
            .filter_map(|m| match m {
                crate::tui::Message::System(crate::tui::messages::SystemMessage::StatusInfo(
                    text,
                )) => Some(text),
                _ => None,
            })
            .collect()
    }

    /// orchestrators.allium: EndOrchestratorSession — a window check that
    /// cannot tell whether the window is there leaves the session live, and
    /// the next check ends it.
    #[tokio::test]
    async fn an_end_that_cannot_tell_whether_the_window_is_there_ends_nothing() {
        let db = crate::runtime::tests::test_db().await;
        board_orchestrator_down(&db).await;
        let epic = db.create_epic("E", "", None).await.unwrap();
        db.switch_orchestrator_on(epic.id, None, None)
            .await
            .unwrap();
        let task = db
            .create_task(
                crate::models::CreateTaskRequest {
                    epic_id: Some(epic.id),
                    ..crate::models::CreateTaskRequest::fixture("t", "/repo")
                },
                &crate::models::ChangeActor::Operator,
            )
            .await
            .unwrap();
        let window = orchestrator_window(&db, epic.id).await;
        let shown = format!("{}\n", window.as_str());
        let runner = Arc::new(
            MockProcessRunner::new(vec![
                // Tick 1: the session starts.
                listing(""),
                listing(""),
                listing(""),
                MockProcessRunner::ok(),
                MockProcessRunner::ok(),
                MockProcessRunner::ok(),
                MockProcessRunner::ok_with_stdout(b"%9\n"),
                MockProcessRunner::ok(),
                // Tick 3: the summary ask.
                listing(&shown),
                // Tick 4: the end's window check fails.
                listing(&shown),
                MockProcessRunner::fail("permission denied"),
                // Tick 5: the end's window check answers, and the kill.
                listing(&shown),
                listing(&shown),
                MockProcessRunner::ok(),
            ])
            .with_windows(&[window.as_str()]),
        );
        let tmp = tempfile::tempdir().unwrap();
        let (board, mut heard) = tokio::sync::mpsc::unbounded_channel();
        let host = OrchestratorRunner::new(
            db.clone(),
            runner.clone(),
            tmp.path().join("data"),
            crate::dispatch::tests::claude_json_with_dispatch_entry(tmp.path()),
            tmp.path().join("sessions"),
            tmp.path().join("rules"),
        )
        .reporting_to(board);
        host.tick().await;
        let row = db.list_orchestrators().await.remove(0);
        let _orchestrator_inbox = inbox(tmp.path(), &row);
        db.patch_task(
            task,
            &crate::models::TaskPatch::new().status(TaskStatus::Done),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
        db.patch_epic(
            epic.id,
            &crate::models::EpicPatch::new().status(TaskStatus::Done),
        )
        .await
        .unwrap();
        host.tick().await;
        db.record_orchestrator_summary(&row.name, "delivered the step")
            .await
            .unwrap();

        host.tick().await;
        let row = db.list_orchestrators().await.remove(0);
        assert!(row.is_live(), "the window may still run the session");
        let said = errors(&mut heard);
        assert!(
            said.iter()
                .any(|e| e.contains(&row.name) && e.contains("permission denied")),
            "{said:?}"
        );
        let killed = |runner: &MockProcessRunner| {
            runner
                .flattened_calls()
                .iter()
                .any(|c| c.contains("kill-window"))
        };
        assert!(!killed(&runner));

        host.tick().await;
        let row = db.list_orchestrators().await.remove(0);
        assert!(!row.is_live(), "{:?}", runner.flattened_calls());
        assert!(killed(&runner));
    }

    /// agent-health.allium: WakeTheOrchestrator. A live window the board did
    /// not start is told the board restarted; after that, what changed.
    #[tokio::test]
    async fn an_adopted_session_is_told_of_the_restart_then_of_what_changed() {
        let db = crate::runtime::tests::test_db().await;
        let epic = db.create_epic("E", "", None).await.unwrap();
        db.switch_orchestrator_on(epic.id, None, None)
            .await
            .unwrap();
        let task = db
            .create_task(
                crate::models::CreateTaskRequest {
                    epic_id: Some(epic.id),
                    ..crate::models::CreateTaskRequest::fixture("t", "/repo")
                },
                &crate::models::ChangeActor::Operator,
            )
            .await
            .unwrap();
        db.ensure_orchestrator(epic.id).await.unwrap();
        let id = db.list_orchestrators().await[0].id;
        db.start_orchestrator_session(id, false).await.unwrap();
        let window = orchestrator_window(&db, epic.id).await;
        let shown = format!("{}\n", window.as_str());
        let runner = Arc::new(
            MockProcessRunner::new(vec![
                // Each tick: the plan's listing; the wakes go to the inbox.
                listing(&shown),
                listing(&shown),
                // Tick 3: the plan's listing only: nothing changed.
                listing(&shown),
            ])
            .with_windows(&[window.as_str()]),
        );
        let tmp = tempfile::tempdir().unwrap();
        let host = OrchestratorRunner::new(
            db.clone(),
            runner.clone(),
            tmp.path().join("data"),
            crate::dispatch::tests::claude_json_with_dispatch_entry(tmp.path()),
            tmp.path().join("sessions"),
            tmp.path().join("rules"),
        );
        let row = db.list_orchestrators().await.remove(0);
        let orchestrator_inbox = inbox(tmp.path(), &row);

        host.tick().await;
        let mut lines = received(&orchestrator_inbox);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].starts_with("[dispatch] "), "{lines:?}");
        assert!(lines[0].contains("the board restarted"), "{lines:?}");

        db.mark_task_ready(task, crate::models::ReadyMarker::Operator, None)
            .await
            .unwrap();
        host.tick().await;
        lines.extend(received(&orchestrator_inbox));
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(
            lines[1].contains(&format!("task #{} was marked ready", task)),
            "{lines:?}"
        );

        host.tick().await;
        assert!(
            received(&orchestrator_inbox).is_empty(),
            "a quiet tick sends nothing"
        );
        assert_nothing_typed(&runner);
    }

    fn bind_codex(tmp: &std::path::Path, host: &OrchestratorRunner, row: &Orchestrator) -> PathBuf {
        let key = row.dispatch_session_id.unwrap();
        let dir = crate::dispatch::orchestrator_dir(&host.data_dir, row.epic_id);
        let bindings = tmp.join(".local/state/dispatch/bindings");
        let rollouts = tmp.join("sessions/2026/12/14");
        for path in [&dir, &bindings, &rollouts] {
            std::fs::create_dir_all(path).unwrap();
        }
        std::fs::write(bindings.join(key.to_string()), "thread").unwrap();
        let marker = dir.join(".dispatch-session");
        std::fs::write(&marker, format!("codex {key}")).unwrap();
        let rollout = rollouts.join("rollout-2026-12-14T10-00-00-thread.jsonl");
        std::fs::write(
            &rollout,
            format!(
                "{}\n",
                serde_json::json!({"type":"session_meta","payload":{"id":"thread","cwd":dir}})
            ),
        )
        .unwrap();
        crate::setup::codex_skills::install_fixture(tmp);
        rollout
    }

    #[tokio::test]
    async fn a_wake_watch_survives_cleared_rows_and_restarts_the_reseeded_queue() {
        let tmp = tempfile::tempdir().unwrap();
        let (db, epic, row, host, _) = reviewed_epic_host(tmp.path()).await;
        let key = row.dispatch_session_id.unwrap();
        let path = bind_codex(tmp.path(), &host, &row);
        let session = crate::codex_server::CodexSession::new(tmp.path(), key, "thread".into());
        use crate::codex_server::fake::{serve, Turn};
        let server = serve(&session.socket, Turn::Running, &[]);
        let mut waiting = crate::service::tasks::push_message(
            &MockProcessRunner::new(vec![]).with_codex_home(tmp.path()),
            crate::models::MessageDestination::CodexWorktree {
                worktree: crate::dispatch::orchestrator_dir(&host.data_dir, epic),
                session,
            },
            "wake",
        )
        .unwrap()
        .unwrap();
        let live = || crate::service::recipient_state(&*db, None, key);
        let held = db.lose_the_connection();
        assert!(!waiting.check(live().await).unwrap());
        db.finish_the_reseed(&held);
        server.lock().unwrap().turn = Turn::Interrupted;
        let mut file = std::fs::OpenOptions::new().append(true).open(path).unwrap();
        use std::io::Write;
        writeln!(
            file,
            "{}",
            serde_json::json!({"type":"event_msg","payload":{"type":"turn_aborted"}})
        )
        .unwrap();
        assert!(!waiting.check(live().await).unwrap());
        assert_eq!(server.lock().unwrap().started, ["wake"]);
        db.lose_the_connection();
        db.finish_the_reseed(&[]);
        assert_eq!(
            waiting.check(live().await).unwrap_err().to_string(),
            "agent exited"
        );
    }

    #[derive(Debug, Clone, Copy)]
    enum Close {
        Rest,
        Summary,
        Timeout,
        Lost,
        Hidden,
        Elsewhere,
        BrokenRollout,
    }

    // obligation: rule-success.WaitingMessageSurvivesAnInterrupt
    // obligation: rule-success.EndOrchestratorSession
    // obligation: rule-success.BoardWaitsForTheSummary
    #[tokio::test]
    async fn only_a_normal_end_retires_queued_codex_wakes() {
        for close in [
            Close::Lost,
            Close::Hidden,
            Close::Elsewhere,
            Close::BrokenRollout,
            Close::Timeout,
            Close::Rest,
            Close::Summary,
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let (db, epic, row, mut host, mut heard) = reviewed_epic_host(tmp.path()).await;
            board_orchestrator_down(&db).await;
            let rollout = bind_codex(tmp.path(), &host, &row);
            let name = row.tmux_window.as_ref().unwrap().as_str();
            host.runner = Arc::new(
                MockProcessRunner::new(vec![listing(name), listing(name), MockProcessRunner::ok()])
                    .with_windows(&[name])
                    .with_codex_home(tmp.path()),
            );
            let server = crate::codex_server::fake::serve(
                &crate::codex_server::socket(tmp.path(), row.dispatch_session_id.unwrap()),
                crate::codex_server::fake::Turn::Running,
                &[],
            );
            host.start_send(&row, "review".into())
                .await
                .unwrap()
                .unwrap();
            match close {
                Close::Lost => db.end_orchestrator_session(row.id, true).await.unwrap(),
                Close::Elsewhere => db.end_orchestrator_session(row.id, false).await.unwrap(),
                Close::Hidden => {
                    host.apply(
                        End(row.clone()),
                        &snapshot(&db).await,
                        &HashSet::from([epic]),
                    )
                    .await;
                }
                Close::BrokenRollout => {
                    // Keep the session live so an exit cannot race the read.
                    use std::io::Write;
                    let mut file = std::fs::OpenOptions::new()
                        .append(true)
                        .open(rollout)
                        .unwrap();
                    writeln!(file, "invalid JSON").unwrap();
                }
                Close::Rest => {
                    let task = snapshot(&db).await.tasks[0].id;
                    db.patch_task(
                        task,
                        &crate::models::TaskPatch::new().status(TaskStatus::Done),
                        &crate::models::ChangeActor::Operator,
                    )
                    .await
                    .unwrap();
                    host.tick().await;
                }
                Close::Summary | Close::Timeout => {
                    finish_all(&db).await;
                    let reads = snapshot(&db).await;
                    let at = chrono::Utc::now() - crate::models::orchestrator_summary_wait();
                    assert!(!host.summary_lets_it_end(&row, &reads, at).await);
                    if matches!(close, Close::Summary) {
                        db.record_orchestrator_summary(&row.name, "done")
                            .await
                            .unwrap();
                    }
                    host.tick().await;
                }
            }
            assert_eq!(
                db.list_orchestrators().await[0].is_live(),
                matches!(close, Close::BrokenRollout),
                "{close:?}"
            );
            // The watches own the last senders. Wait for every result, even silence.
            drop(host);
            let mut alerts = Vec::new();
            tokio::time::timeout(Duration::from_secs(5), async {
                while let Some(message) = heard.recv().await {
                    if let crate::tui::Message::System(
                        crate::tui::messages::SystemMessage::Error(e),
                    ) = message
                    {
                        alerts.push(e);
                    }
                }
            })
            .await
            .unwrap();
            let queued = 1 + usize::from(matches!(close, Close::Summary | Close::Timeout));
            assert_eq!(server.lock().unwrap().queue.len(), queued);
            let expected = if matches!(close, Close::Rest | Close::Summary) {
                0
            } else {
                queued
            };
            assert_eq!(alerts.len(), expected, "{close:?}: {alerts:?}");
            if matches!(close, Close::BrokenRollout) {
                assert!(
                    alerts[0].contains("delivery unconfirmed (expected value"),
                    "{alerts:?}"
                );
            } else {
                assert!(alerts
                    .iter()
                    .all(|e| e.contains("delivery unconfirmed (agent exited)")));
            }
        }
    }

    // obligation: rule-success.WakeGoesToTheInbox
    #[tokio::test]
    async fn codex_orchestrator_wakes_and_resumes_only_its_last_bound_thread() {
        let tmp = tempfile::tempdir().unwrap();
        let (_, epic, row, mut host, _) = reviewed_epic_host(tmp.path()).await;
        let key = row.dispatch_session_id.unwrap();
        let dir = crate::dispatch::orchestrator_dir(&host.data_dir, epic);
        let marker = dir.join(".dispatch-session");
        let rollout = bind_codex(tmp.path(), &host, &row);
        host.runner = Arc::new(MockProcessRunner::new(vec![]).with_codex_home(tmp.path()));
        let server = crate::codex_server::fake::serve(
            &crate::codex_server::socket(tmp.path(), key),
            crate::codex_server::fake::Turn::Interrupted,
            &[],
        );
        host.start_send(&row, "summary".into())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(server.lock().unwrap().started, ["summary"]);
        // obligation: rule-success.WaitingMessageSurvivesAnInterrupt
        host.start_send(&row, "later".into())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(server.lock().unwrap().queue.len(), 1);
        server.lock().unwrap().turn = crate::codex_server::fake::Turn::Interrupted;
        let aborted = serde_json::json!({"type":"event_msg","payload":{"type":"turn_aborted"}});
        let mut rollout = std::fs::OpenOptions::new()
            .append(true)
            .open(rollout)
            .unwrap();
        std::io::Write::write_all(&mut rollout, format!("{aborted}\n").as_bytes()).unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            while server.lock().unwrap().started.len() < 2 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the waiting wake starts a turn");
        assert_eq!(server.lock().unwrap().started, ["summary", "later"]);
        let astra = Some(crate::models::TaskModel::Gpt63Astra);
        assert!(
            crate::dispatch::resume_orchestrator(&host.claude_json, &dir, &row, astra).unwrap()
        );
        assert!(
            !crate::dispatch::resume_orchestrator(&host.claude_json, &dir, &row, None).unwrap()
        );
        std::fs::write(&marker, format!("claude {key}")).unwrap();
        assert!(
            !crate::dispatch::resume_orchestrator(&host.claude_json, &dir, &row, astra).unwrap()
        );
        std::fs::write(&marker, "broken").unwrap();
        assert!(
            crate::dispatch::resume_orchestrator(&host.claude_json, &dir, &row, astra).is_err()
        );
    }

    #[tokio::test]
    async fn a_matching_name_does_not_authorise_a_wake_without_a_binding() {
        let tmp = tempfile::tempdir().unwrap();
        let (_, _, row, host, _) = reviewed_epic_host(tmp.path()).await;
        let other = fake::session(&tmp.path().join("sessions"), &row.name);
        let sent = host.start_send(&row, "private wake".into()).await.unwrap();
        assert!(sent
            .unwrap_err()
            .to_string()
            .contains("unknown session binding"));
        assert!(received(&other).is_empty());
    }

    /// agent-health.allium: WakeGoesToTheInbox — no session in the registry
    /// is an error the board shows, and nothing is typed into the window.
    #[tokio::test]
    async fn a_wake_with_no_inbox_is_an_error_on_the_board() {
        let db = crate::runtime::tests::test_db().await;
        let epic = db.create_epic("E", "", None).await.unwrap();
        db.switch_orchestrator_on(epic.id, None, None)
            .await
            .unwrap();
        db.create_task(
            crate::models::CreateTaskRequest {
                epic_id: Some(epic.id),
                ..crate::models::CreateTaskRequest::fixture("t", "/repo")
            },
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
        db.ensure_orchestrator(epic.id).await.unwrap();
        let row = db.list_orchestrators().await.remove(0);
        db.start_orchestrator_session(row.id, false).await.unwrap();
        let window = orchestrator_window(&db, epic.id).await;
        let shown = format!("{}\n", window.as_str());
        let runner = Arc::new(
            MockProcessRunner::new(vec![listing(&shown)]).with_windows(&[window.as_str()]),
        );
        let tmp = tempfile::tempdir().unwrap();
        let (board, mut heard) = tokio::sync::mpsc::unbounded_channel();
        let host = OrchestratorRunner::new(
            db.clone(),
            runner.clone(),
            tmp.path().join("data"),
            crate::dispatch::tests::claude_json_with_dispatch_entry(tmp.path()),
            tmp.path().join("sessions"),
            tmp.path().join("rules"),
        )
        .reporting_to(board);

        host.tick().await;

        let errors: Vec<String> = std::iter::from_fn(|| heard.try_recv().ok())
            .filter_map(|m| match m {
                crate::tui::Message::System(crate::tui::messages::SystemMessage::Error(text)) => {
                    Some(text)
                }
                _ => None,
            })
            .collect();
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].contains(&row.name), "{errors:?}");
        assert_nothing_typed(&runner);
    }

    /// agent-health.allium: WakeTheOrchestrator — a failed send keeps its
    /// events, and the next tick sends them.
    #[tokio::test]
    async fn a_wake_that_failed_is_sent_at_the_next_tick() {
        let db = crate::runtime::tests::test_db().await;
        board_orchestrator_down(&db).await;
        let epic = db.create_epic("E", "", None).await.unwrap();
        db.switch_orchestrator_on(epic.id, None, None)
            .await
            .unwrap();
        db.create_task(
            crate::models::CreateTaskRequest {
                epic_id: Some(epic.id),
                ..crate::models::CreateTaskRequest::fixture("t", "/repo")
            },
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
        db.ensure_orchestrator(epic.id).await.unwrap();
        let row = db.list_orchestrators().await.remove(0);
        db.start_orchestrator_session(row.id, false).await.unwrap();
        let window = orchestrator_window(&db, epic.id).await;
        let shown = format!("{}\n", window.as_str());
        let runner = Arc::new(
            MockProcessRunner::new(vec![listing(&shown), listing(&shown)])
                .with_windows(&[window.as_str()]),
        );
        let tmp = tempfile::tempdir().unwrap();
        let (board, mut heard) = tokio::sync::mpsc::unbounded_channel();
        let host = OrchestratorRunner::new(
            db.clone(),
            runner.clone(),
            tmp.path().join("data"),
            crate::dispatch::tests::claude_json_with_dispatch_entry(tmp.path()),
            tmp.path().join("sessions"),
            tmp.path().join("rules"),
        )
        .reporting_to(board);

        host.tick().await;
        assert_eq!(errors(&mut heard).len(), 1);

        let row = db.list_orchestrators().await.remove(0);
        let orchestrator_inbox = inbox(tmp.path(), &row);
        host.tick().await;

        let woken = received(&orchestrator_inbox);
        assert!(
            woken.iter().any(|w| w.contains("the board restarted")),
            "{woken:?}"
        );
        assert!(errors(&mut heard).is_empty());
    }

    /// orchestrators.allium: BoardRunsItsOrchestrators — a window left with
    /// only its side pane counts as gone, so the session is recorded dead.
    #[tokio::test]
    async fn a_window_left_with_only_its_side_pane_is_lost() {
        let db = crate::runtime::tests::test_db().await;
        let epic = db.create_epic("E", "", None).await.unwrap();
        db.switch_orchestrator_on(epic.id, None, None)
            .await
            .unwrap();
        db.ensure_orchestrator(epic.id).await.unwrap();
        let row = db.list_orchestrators().await.remove(0);
        db.start_orchestrator_session(row.id, false).await.unwrap();
        let window = orchestrator_window(&db, epic.id).await;
        let runner = Arc::new(MockProcessRunner::new(vec![listing(&format!(
            "board\t\n{}\tagent_tree\n",
            window.as_str()
        ))]));
        let tmp = tempfile::tempdir().unwrap();
        let host = OrchestratorRunner::new(
            db.clone(),
            runner.clone(),
            tmp.path().join("data"),
            crate::dispatch::tests::claude_json_with_dispatch_entry(tmp.path()),
            tmp.path().join("sessions"),
            tmp.path().join("rules"),
        );

        host.tick().await;

        assert_eq!(runner.recorded_calls()[0].1[0], "list-panes");
        let row = db.list_orchestrators().await.remove(0);
        assert!(!row.is_live());
        assert!(row.session_died);
    }

    /// orchestrators.allium: BoardRunsItsOrchestrators — a window listing
    /// that fails loses no window, and is an error on the board.
    #[tokio::test]
    async fn a_failed_window_listing_is_an_error_on_the_board() {
        let db = crate::runtime::tests::test_db().await;
        board_orchestrator_down(&db).await;
        let epic = db.create_epic("E", "", None).await.unwrap();
        db.switch_orchestrator_on(epic.id, None, None)
            .await
            .unwrap();
        db.create_task(
            crate::models::CreateTaskRequest {
                epic_id: Some(epic.id),
                ..crate::models::CreateTaskRequest::fixture("t", "/repo")
            },
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
        db.ensure_orchestrator(epic.id).await.unwrap();
        let row = db.list_orchestrators().await.remove(0);
        db.start_orchestrator_session(row.id, false).await.unwrap();
        let runner = Arc::new(MockProcessRunner::new(vec![
            MockProcessRunner::fail("server exited unexpectedly"),
            MockProcessRunner::fail("server exited unexpectedly"),
        ]));
        let tmp = tempfile::tempdir().unwrap();
        let (board, mut heard) = tokio::sync::mpsc::unbounded_channel();
        let host = OrchestratorRunner::new(
            db.clone(),
            runner,
            tmp.path().join("data"),
            crate::dispatch::tests::claude_json_with_dispatch_entry(tmp.path()),
            tmp.path().join("sessions"),
            tmp.path().join("rules"),
        )
        .reporting_to(board);

        host.tick().await;

        assert!(db.list_orchestrators().await[0].is_live());
        let said = errors(&mut heard);
        assert!(
            said.iter()
                .any(|e| e.contains("server exited unexpectedly")),
            "{said:?}"
        );

        host.tick().await;
        assert!(
            errors(&mut heard).is_empty(),
            "an error the last tick showed is not shown again"
        );
    }

    /// agent-health.allium: WakeTheOrchestrator — a one-shot timer whose wake
    /// could not be sent wakes again at the next tick.
    #[tokio::test]
    async fn a_review_reminder_that_could_not_be_sent_is_sent_later() {
        let tmp = tempfile::tempdir().unwrap();
        let (db, _, row, host, mut heard) = reviewed_epic_host(tmp.path()).await;
        let reads = snapshot(&db).await;
        let later = chrono::Utc::now() + chrono::Duration::hours(25);

        host.wake_live(&[&row], &reads, later).await;
        assert_eq!(errors(&mut heard).len(), 1);

        let orchestrator_inbox = inbox(tmp.path(), &row);
        host.wake_live(&[&row], &reads, later).await;

        let woken = received(&orchestrator_inbox);
        assert!(
            woken.iter().any(|w| w.contains("has waited in review")),
            "{woken:?}"
        );
    }

    /// Tick listing, launch checks, new window, tag, hide, side pane and
    /// its role, then the operator's select-window.
    fn open_script() -> Vec<anyhow::Result<std::process::Output>> {
        vec![
            listing(""),
            listing(""),
            listing(""),
            MockProcessRunner::ok(),
            MockProcessRunner::ok(),
            MockProcessRunner::ok(),
            listing("%9"),
            MockProcessRunner::ok(),
            MockProcessRunner::ok(),
        ]
    }

    /// orchestrators.allium: OrchestratorKey — the board asks for the session
    /// now, and its window is switched to once it starts.
    #[tokio::test]
    async fn an_open_starts_the_session_and_switches_to_its_window() {
        let db = crate::runtime::tests::test_db().await;
        let epic = db.create_epic("E", "", None).await.unwrap();
        db.switch_orchestrator_on(epic.id, None, None)
            .await
            .unwrap();
        db.create_task(
            crate::models::CreateTaskRequest {
                epic_id: Some(epic.id),
                ..crate::models::CreateTaskRequest::fixture("t", "/repo")
            },
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
        db.ensure_orchestrator(epic.id).await.unwrap();
        // An explicit open also restores an exhausted restart budget.
        let id = db.list_orchestrators().await[0].id;
        for _ in 0..2 {
            db.start_orchestrator_session(id, false).await.unwrap();
            db.end_orchestrator_session(id, true).await.unwrap();
        }
        let runner = Arc::new(MockProcessRunner::new(open_script()));
        let tmp = tempfile::tempdir().unwrap();
        let host = OrchestratorRunner::new(
            db.clone(),
            runner.clone(),
            tmp.path().join("data"),
            crate::dispatch::tests::claude_json_with_dispatch_entry(tmp.path()),
            tmp.path().join("sessions"),
            tmp.path().join("rules"),
        );

        host.opener().open_epic(epic.id, OrchestratorTarget::Window);
        host.tick().await;

        assert!(db.list_orchestrators().await[0].is_live());
        let calls = runner.flattened_calls();
        assert!(
            calls.iter().any(|c| c.contains("select-window")),
            "{calls:?}"
        );
        assert!(host.opener().pending().is_empty());
        assert!(host.opener().unopened().is_empty());
    }

    /// An open asked while a tick runs is served by the next tick.
    /// The running tick neither starts it nor reports it.
    #[test]
    fn an_open_asked_during_a_tick_waits_for_the_next() {
        let opener = OrchestratorOpener::default();
        opener.open_epic(EpicId(1), OrchestratorTarget::Window);
        opener.take_for_tick();
        opener.open_epic(EpicId(2), OrchestratorTarget::Window);

        assert!(opener.take_open(EpicId(2)).is_none());
        assert_eq!(
            opener.unopened(),
            BTreeMap::from([(EpicId(1), OrchestratorTarget::Window)])
        );
        opener.take_for_tick();
        assert_eq!(
            opener.take_open(EpicId(2)),
            Some(OrchestratorTarget::Window)
        );
    }

    // obligation: rule-success.BoardRunsItsOrchestrators
    #[tokio::test]
    async fn opening_a_resting_epic_creates_and_selects_one_session() {
        for target in [OrchestratorTarget::Window, OrchestratorTarget::Decisions] {
            let db = crate::runtime::tests::test_db().await;
            board_orchestrator_down(&db).await;
            let epic = db.create_epic("Quiet", "", None).await.unwrap();
            db.switch_orchestrator_on(epic.id, None, None)
                .await
                .unwrap();
            let mut script = open_script();
            if target == OrchestratorTarget::Decisions {
                script.pop(); // Replace ordinary window selection with companion lookup and selection.
                script.extend([
                    listing(&format!("%1 \t\tepic:{}\n%9 agent_tree\t\t\n", epic.id)),
                    MockProcessRunner::ok(),
                    MockProcessRunner::ok(),
                ]);
            }
            let runner = Arc::new(MockProcessRunner::new(script));
            let tmp = tempfile::tempdir().unwrap();
            let host = OrchestratorRunner::new(
                db.clone(),
                runner.clone(),
                tmp.path().join("data"),
                crate::dispatch::tests::claude_json_with_dispatch_entry(tmp.path()),
                tmp.path().join("sessions"),
                tmp.path().join("rules"),
            );

            host.opener().open_epic(epic.id, target);
            host.opener().open_epic(epic.id, target);
            host.tick().await;
            let rows = db.list_orchestrators().await;
            assert_eq!(rows.len(), 1);
            assert!(rows[0].is_live());
            let calls = runner.flattened_calls();
            for command in ["new-window", "select-window"] {
                assert_eq!(
                    calls.iter().filter(|c| c.contains(command)).count(),
                    1,
                    "{calls:?}"
                );
            }
            assert_eq!(
                host.opener()
                    .decisions
                    .for_pane(Some(epic.id), Some("%9"))
                    .is_some(),
                target == OrchestratorTarget::Decisions,
                "{calls:?}"
            );
        }
    }

    // obligation: config-default.orchestrator_visit_idle
    #[tokio::test]
    async fn a_visit_keeps_the_window_until_five_quiet_minutes_away() {
        let db = crate::runtime::tests::test_db().await;
        board_orchestrator_down(&db).await;
        let epic = db.create_epic("Quiet", "", None).await.unwrap();
        db.switch_orchestrator_on(epic.id, None, None)
            .await
            .unwrap();
        let window = orchestrator_window(&db, epic.id).await;
        let name = window.as_str();
        let away = || listing(&format!("{name}\t\t0\t1"));
        let selected = || listing(&format!("{name}\t\t1\t1"));
        let mut script = open_script();
        script.extend([
            away(),
            selected(),
            away(),
            // Reopen the live session just as it would have expired.
            away(),
            MockProcessRunner::ok(),
            away(),
            away(),
            away(),
            away(),
            listing(name),
            MockProcessRunner::ok(),
        ]);
        let runner = Arc::new(MockProcessRunner::new(script).with_windows(&[name]));
        let tmp = tempfile::tempdir().unwrap();
        let host = OrchestratorRunner::new(
            db.clone(),
            runner.clone(),
            tmp.path().join("data"),
            crate::dispatch::tests::claude_json_with_dispatch_entry(tmp.path()),
            tmp.path().join("sessions"),
            tmp.path().join("rules"),
        );
        let start = std::time::Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        host.opener().open_epic(epic.id, OrchestratorTarget::Window);
        for seconds in [0, 1, 301, 302] {
            host.tick_at(at(seconds)).await;
            assert!(db.list_orchestrators().await[0].is_live(), "at {seconds}");
        }
        host.opener().open_epic(epic.id, OrchestratorTarget::Window);
        host.tick_at(at(602)).await;
        host.tick_at(at(603)).await;
        db.orchestrator_turn_completed(name).await.unwrap();
        host.tick_at(at(903)).await;
        host.tick_at(at(1202)).await;
        assert!(db.list_orchestrators().await[0].is_live());
        host.tick_at(at(1203)).await;
        assert!(!db.list_orchestrators().await[0].is_live());
        assert_eq!(snapshot(&db).await.orchestrations.len(), 1);
        let calls = runner.flattened_calls();
        assert_eq!(
            calls.iter().filter(|c| c.contains("select-window")).count(),
            2
        );
        assert_eq!(calls.iter().filter(|c| c.contains("new-window")).count(), 1);
    }

    // obligation: rule-success.EndOrchestratorSession
    #[tokio::test]
    async fn a_visit_after_a_consumed_close_does_not_repeat_the_summary() {
        let tmp = tempfile::tempdir().unwrap();
        let (_, row, host, mut reads) = finished_epic_host(tmp.path()).await;
        reads.orchestrations[0].closing_requested_at.clear();
        let inbox = inbox(tmp.path(), &row);
        assert!(
            host.summary_lets_it_end(&row, &reads, chrono::Utc::now())
                .await
        );
        assert!(received(&inbox).is_empty());
    }

    /// An open of an epic this board hides says so, not that the epic has no
    /// open work (orchestrators.allium: BoardRunsItsOrchestrators).
    #[tokio::test]
    async fn an_open_of_a_hidden_epic_says_it_is_hidden() {
        use crate::store::SettingsStore;
        let db = crate::runtime::tests::test_db().await;
        let epic = db.create_epic("Shelved", "", None).await.unwrap();
        db.switch_orchestrator_on(epic.id, None, None)
            .await
            .unwrap();
        db.create_task(
            crate::models::CreateTaskRequest {
                epic_id: Some(epic.id),
                ..crate::models::CreateTaskRequest::fixture("t", "/repo")
            },
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
        db.set_setting_string(
            crate::models::HIDDEN_EPICS_KEY,
            &serde_json::json!([epic.id]).to_string(),
        )
        .await
        .unwrap();
        let runner = Arc::new(MockProcessRunner::new(vec![listing(""), listing("")]));
        let tmp = tempfile::tempdir().unwrap();
        let (board, mut heard) = tokio::sync::mpsc::unbounded_channel();
        let host = OrchestratorRunner::new(
            db.clone(),
            runner,
            tmp.path().join("data"),
            crate::dispatch::tests::claude_json_with_dispatch_entry(tmp.path()),
            tmp.path().join("sessions"),
            tmp.path().join("rules"),
        )
        .reporting_to(board);
        host.tick().await;

        host.opener().open_epic(epic.id, OrchestratorTarget::Window);
        host.tick().await;

        let said = status_lines(&mut heard);
        assert!(
            said.iter().any(|s| s
                == "The orchestrator of Shelved did not start: its epic is hidden on this board"),
            "{said:?}"
        );
    }

    /// A saved hide-list this board cannot parse holds the tick: no session
    /// starts, and the board is told why (board-layout.allium: "Hiding stops
    /// the hidden work").
    #[tokio::test]
    async fn an_unreadable_hide_list_holds_the_tick() {
        use crate::store::SettingsStore;
        let db = crate::runtime::tests::test_db().await;
        let epic = db.create_epic("E", "", None).await.unwrap();
        db.switch_orchestrator_on(epic.id, None, None)
            .await
            .unwrap();
        db.create_task(
            crate::models::CreateTaskRequest {
                epic_id: Some(epic.id),
                ..crate::models::CreateTaskRequest::fixture("t", "/repo")
            },
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
        db.set_setting_string(crate::models::HIDDEN_EPICS_KEY, "{")
            .await
            .unwrap();
        let runner = Arc::new(MockProcessRunner::new(vec![]));
        let tmp = tempfile::tempdir().unwrap();
        let (board, mut heard) = tokio::sync::mpsc::unbounded_channel();
        let host = OrchestratorRunner::new(
            db.clone(),
            runner.clone(),
            tmp.path().join("data"),
            crate::dispatch::tests::claude_json_with_dispatch_entry(tmp.path()),
            tmp.path().join("sessions"),
            tmp.path().join("rules"),
        )
        .reporting_to(board);

        host.opener().open_epic(epic.id, OrchestratorTarget::Window);
        host.tick().await;
        host.tick().await;

        assert!(
            runner.flattened_calls().is_empty(),
            "{:?}",
            runner.flattened_calls()
        );
        assert!(db.list_orchestrators().await.is_empty(), "not even the row");
        let heard: Vec<_> = std::iter::from_fn(|| heard.try_recv().ok()).collect();
        assert!(
            heard.iter().any(|m| matches!(
                m,
                crate::tui::Message::System(crate::tui::messages::SystemMessage::Error(text))
                    if text.contains("hide-list cannot be read")
            )),
            "{heard:?}"
        );
        assert!(
            heard.iter().any(|m| matches!(
                m,
                crate::tui::Message::System(crate::tui::messages::SystemMessage::StatusInfo(text))
                    if text.contains("did not start") && text.contains("hide-list cannot be read")
            )),
            "{heard:?}"
        );
    }

    /// orchestrators.allium: OrchestratorThatKeepsDyingWaitsForTheOperator.
    /// Every tick that finds the orchestrator down asks, and the store raises
    /// one item for the bout.
    #[tokio::test]
    async fn a_down_orchestrator_raises_one_item_however_many_ticks_see_it() {
        let db = crate::runtime::tests::test_db().await;
        let epic = db.create_epic("E", "", None).await.unwrap();
        db.switch_orchestrator_on(epic.id, None, None)
            .await
            .unwrap();
        db.create_task(
            crate::models::CreateTaskRequest {
                epic_id: Some(epic.id),
                ..crate::models::CreateTaskRequest::fixture("t", "/repo")
            },
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
        db.ensure_orchestrator(epic.id).await.unwrap();
        let id = db.list_orchestrators().await[0].id;
        for _ in 0..2 {
            db.start_orchestrator_session(id, false).await.unwrap();
            db.end_orchestrator_session(id, true).await.unwrap();
        }
        let runner = Arc::new(MockProcessRunner::new(vec![listing(""), listing("")]));
        let tmp = tempfile::tempdir().unwrap();
        let host = OrchestratorRunner::new(
            db.clone(),
            runner,
            tmp.path().join("data"),
            crate::dispatch::tests::claude_json_with_dispatch_entry(tmp.path()),
            tmp.path().join("sessions"),
            tmp.path().join("rules"),
        );

        host.tick().await;
        host.tick().await;

        let items = db.list_waiting_items().await;
        assert_eq!(items.len(), 1, "{items:?}");
        assert!(items[0].is_open() && items[0].task_id.is_none());
        assert_eq!(items[0].about, dispatch_spacetime_module::DOWN_ABOUT);
    }

    /// The tick's one read of the board's rows.
    async fn snapshot(db: &crate::store::Store) -> store::OrchestratorTickInputs {
        match db.orchestrator_tick_reads().await {
            store::OrchestratorTickReads::Ready(rows) => *rows,
            _ => panic!("the test board's rows are complete and readable"),
        }
    }

    /// A live orchestrator of a new epic, with one task in review, and the
    /// host that runs it, whose session this board started.
    async fn reviewed_epic_host(
        tmp: &std::path::Path,
    ) -> (
        Arc<crate::store::Store>,
        EpicId,
        Orchestrator,
        OrchestratorRunner,
        tokio::sync::mpsc::UnboundedReceiver<crate::tui::Message>,
    ) {
        let db = crate::runtime::tests::test_db().await;
        let epic = db.create_epic("E", "", None).await.unwrap();
        db.switch_orchestrator_on(epic.id, None, None)
            .await
            .unwrap();
        let task = db
            .create_task(
                crate::models::CreateTaskRequest {
                    epic_id: Some(epic.id),
                    ..crate::models::CreateTaskRequest::fixture("t", "/repo")
                },
                &crate::models::ChangeActor::Operator,
            )
            .await
            .unwrap();
        db.patch_task(
            task,
            &crate::models::TaskPatch::new().status(TaskStatus::Review),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
        db.ensure_orchestrator(epic.id).await.unwrap();
        let row = db.list_orchestrators().await.remove(0);
        db.start_orchestrator_session(row.id, false).await.unwrap();
        let row = db.list_orchestrators().await.remove(0);
        let (board, heard) = tokio::sync::mpsc::unbounded_channel();
        let host = OrchestratorRunner::new(
            db.clone(),
            Arc::new(MockProcessRunner::new(vec![])),
            tmp.join("data"),
            crate::dispatch::tests::claude_json_with_dispatch_entry(tmp),
            tmp.join("sessions"),
            tmp.join("rules"),
        )
        .reporting_to(board);
        host.wake_states().insert(
            epic.id,
            WakeState {
                started_here: true,
                ..WakeState::default()
            },
        );
        (db, epic.id, row, host, heard)
    }

    #[tokio::test]
    async fn a_drop_during_the_start_write_stops_the_launch_even_with_a_session_id() {
        // The memory reducer timestamps the start before publishing its row.
        #[derive(Default)]
        struct DropAtStart(std::sync::Mutex<std::sync::Weak<store::Store>>);
        impl crate::clock::Clock for DropAtStart {
            fn now(&self) -> chrono::DateTime<chrono::Utc> {
                if let Some(db) = std::mem::take(&mut *self.0.lock().unwrap()).upgrade() {
                    db.notice_the_drop();
                }
                chrono::Utc::now()
            }
        }
        for board in [false, true] {
            let tmp = tempfile::tempdir().unwrap();
            let clock = Arc::new(DropAtStart::default());
            let db = Arc::new(store::Store::in_memory_with_clock(
                tmp.path(),
                clock.clone(),
            ));
            db.ensure_board_orchestrator().await.unwrap();
            db.open_board_orchestrator().await.unwrap();
            let epic = db.create_epic("E", "", None).await.unwrap();
            db.switch_orchestrator_on(epic.id, None, None)
                .await
                .unwrap();
            db.ensure_orchestrator(epic.id).await.unwrap();
            let runner = Arc::new(MockProcessRunner::new(vec![]));
            let host = OrchestratorRunner::new(
                db.clone(),
                runner.clone(),
                tmp.path().join("data"),
                crate::dispatch::tests::claude_json_with_dispatch_entry(tmp.path()),
                tmp.path().join("sessions"),
                tmp.path().join("rules"),
            );
            let rows = snapshot(&db).await;
            *clock.0.lock().unwrap() = Arc::downgrade(&db);
            if board {
                host.tick_board(&rows, &HashSet::new()).await;
            } else {
                host.apply(Start(rows.orchestrators[0].clone()), &rows, &HashSet::new())
                    .await;
            }
            assert!(runner.flattened_calls().is_empty(), "board={board}");
            assert!(!db.list_orchestrators().await[0].is_live());
            assert!(!db.board_orchestrator().await.unwrap().unwrap().is_live());
        }
    }

    #[tokio::test]
    async fn an_epic_launch_defers_if_the_tick_lost_its_subscription() {
        let tmp = tempfile::tempdir().unwrap();
        let (db, _, row, host, mut heard) = reviewed_epic_host(tmp.path()).await;
        db.end_orchestrator_session(row.id, false).await.unwrap();
        let rows = snapshot(&db).await;
        let before = db.orchestrator_log_of_epic(row.epic_id).await.len();
        db.notice_the_drop();
        for _ in 0..2 {
            assert!(host
                .start_session(&rows.orchestrators[0], &rows, &HashSet::new())
                .await
                .is_none());
            assert!(!db.list_orchestrators().await[0].is_live());
            db.finish_the_reseed(&[]);
        }
        assert_eq!(db.orchestrator_log_of_epic(row.epic_id).await.len(), before);
        assert!(errors(&mut heard)
            .iter()
            .any(|e| e.contains("subscription")));
    }

    /// orchestrator-rules.allium: ThePromptAndTheReadAgree — the start prompt
    /// carries the operator's rules as the folder holds them at the start.
    // obligation: surface-actor.OrchestratorRulesLoading
    #[tokio::test]
    async fn the_start_prompt_carries_the_operators_rules() {
        let tmp = tempfile::tempdir().unwrap();
        let (db, epic_id, row, host, _heard) = reviewed_epic_host(tmp.path()).await;
        let files = tmp.path().join("rules/epics");
        std::fs::create_dir_all(&files).unwrap();
        std::fs::write(files.join(format!("{epic_id}.md")), "\nOnly here\n").unwrap();
        std::fs::write(files.join(format!("{}.md", EpicId(42))), "Other epic\n").unwrap();
        std::fs::write(
            tmp.path().join("rules/general.md"),
            "- Answer wrap-up with rebase\n",
        )
        .unwrap();
        std::fs::write(tmp.path().join("rules/board.md"), "- board only\n").unwrap();
        let rows = snapshot(&db).await;
        let epic = rows.epics.iter().find(|e| e.id == epic_id).unwrap();
        let prompt = host
            .prompt(&row, epic, &switch(epic_id.0), &rows, &HashSet::new())
            .await
            .unwrap();

        assert!(
            prompt.contains("\ngeneral.md\n1: - Answer wrap-up with rebase\n"),
            "{prompt}"
        );
        assert!(
            prompt.contains(&format!("\nepics/{epic_id}.md\n2: Only here\n")),
            "{prompt}"
        );
        assert!(!prompt.contains("Other epic"), "{prompt}");
        assert!(!prompt.contains("board only"), "{prompt}");
    }

    // obligation: rule-success.WakeGoesToTheInbox
    // obligation: rule-success.WakeTheOrchestrator
    #[tokio::test]
    async fn a_parked_orchestrators_wake_remains_due_until_restored() {
        let tmp = tempfile::tempdir().unwrap();
        let (db, _, row, host, mut heard) = reviewed_epic_host(tmp.path()).await;
        let inbox = inbox(tmp.path(), &row);
        let sessions = tmp.path().join("sessions");
        fake::set_parked_job(&sessions, Some("ab123456"));
        let reads = snapshot(&db).await;
        let due = chrono::Utc::now() + chrono::Duration::hours(25);

        host.wake_live(&[&row], &reads, due).await;
        assert!(received(&inbox).is_empty());
        let errors = errors(&mut heard);
        assert!(
            errors.iter().any(|e| e.contains(&row.name)
                && e.contains("ab123456")
                && e.contains("foreground")),
            "{errors:?}"
        );

        fake::set_parked_job(&sessions, None);
        host.wake_live(&[&row], &reads, due).await;
        let lines = received(&inbox);
        assert_eq!(lines.len(), 1);
        assert!(lines[0].contains("has waited in review"));
        host.wake_live(&[&row], &reads, due).await;
        assert!(received(&inbox).is_empty());
    }

    /// agent-health.allium: WakeTheOrchestrator — a wake the session holds is
    /// not sent again every tick, only once the retry wait has passed.
    #[tokio::test]
    async fn a_held_wake_is_sent_again_only_after_the_retry_wait() {
        let tmp = tempfile::tempdir().unwrap();
        let (db, _, row, host, mut heard) = reviewed_epic_host(tmp.path()).await;
        bind(tmp.path(), &row);
        let parked = fake::holding_session(&tmp.path().join("sessions"), &row.name);
        let reads = snapshot(&db).await;
        let due = chrono::Utc::now() + chrono::Duration::hours(25);

        host.wake_live(&[&row], &reads, due).await;
        assert_eq!(received(&parked).len(), 1);
        assert!(errors(&mut heard).iter().any(|e| e.contains("held")));

        host.wake_live(&[&row], &reads, due + chrono::Duration::minutes(4))
            .await;
        assert!(received(&parked).is_empty(), "no copy inside the wait");

        host.wake_live(&[&row], &reads, due + chrono::Duration::minutes(5))
            .await;
        let again = received(&parked);
        assert_eq!(again.len(), 1, "{again:?}");
        assert!(again[0].contains("has waited in review"), "{again:?}");
    }

    /// agent-health.allium: WakeTheOrchestrator — a resend of a held line
    /// that fails another way, here with no session to take it, keeps the
    /// wait.
    #[tokio::test]
    async fn a_held_line_whose_resend_fails_keeps_its_wait() {
        let tmp = tempfile::tempdir().unwrap();
        let (db, epic, row, host, _heard) = reviewed_epic_host(tmp.path()).await;
        let reads = snapshot(&db).await;
        let due = chrono::Utc::now() + chrono::Duration::hours(25);
        let sessions = tmp.path().join("sessions");
        bind(tmp.path(), &row);
        let parked = fake::holding_session(&sessions, &row.name);
        host.wake_live(&[&row], &reads, due).await;
        assert_eq!(received(&parked).len(), 1);
        std::fs::remove_dir_all(&sessions).unwrap();

        let retry = due + chrono::Duration::minutes(5);
        host.wake_live(&[&row], &reads, retry).await;

        assert!(host.wake_states()[&epic].held.is_some());
        bind(tmp.path(), &row);
        let parked = fake::holding_session(&sessions, &row.name);
        host.wake_live(&[&row], &reads, retry + chrono::Duration::minutes(1))
            .await;
        assert!(
            received(&parked).is_empty(),
            "the failed resend started the wait again"
        );
    }

    /// agent-health.allium: WakeTheOrchestrator — while a wake is held, a
    /// line with other events goes out at once.
    #[tokio::test]
    async fn a_held_wake_with_new_events_is_sent_at_once() {
        let tmp = tempfile::tempdir().unwrap();
        let (db, epic, row, host, _heard) = reviewed_epic_host(tmp.path()).await;
        bind(tmp.path(), &row);
        let parked = fake::holding_session(&tmp.path().join("sessions"), &row.name);
        let now = chrono::Utc::now();
        host.wake_live(&[&row], &snapshot(&db).await, now).await;
        let due = now + chrono::Duration::hours(25);
        host.wake_live(&[&row], &snapshot(&db).await, due).await;
        assert_eq!(received(&parked).len(), 1);

        let added = db
            .create_task(
                crate::models::CreateTaskRequest {
                    epic_id: Some(epic),
                    ..crate::models::CreateTaskRequest::fixture("u", "/repo")
                },
                &crate::models::ChangeActor::Operator,
            )
            .await
            .unwrap();
        host.wake_live(
            &[&row],
            &snapshot(&db).await,
            due + chrono::Duration::minutes(1),
        )
        .await;

        let woken = received(&parked);
        assert_eq!(woken.len(), 1, "{woken:?}");
        assert!(woken[0].contains(&format!("#{}", added)), "{woken:?}");
    }

    /// orchestrators.allium: BoardRunsItsOrchestrators — a wake reads only
    /// the tick's one snapshot, so a connection lost mid-tick sends no false
    /// event (here: a ready mark cleared).
    #[tokio::test]
    async fn a_connection_lost_mid_tick_sends_no_false_wake() {
        let tmp = tempfile::tempdir().unwrap();
        let (db, epic, row, host, _heard) = reviewed_epic_host(tmp.path()).await;
        let marked = db
            .create_task(
                crate::models::CreateTaskRequest {
                    epic_id: Some(epic),
                    ..crate::models::CreateTaskRequest::fixture("u", "/repo")
                },
                &crate::models::ChangeActor::Operator,
            )
            .await
            .unwrap();
        db.mark_task_ready(marked, crate::models::ReadyMarker::Operator, None)
            .await
            .unwrap();
        let orchestrator_inbox = inbox(tmp.path(), &row);
        let reads = snapshot(&db).await;
        let now = chrono::Utc::now();
        host.wake_live(&[&row], &reads, now).await;

        db.lose_the_connection();
        host.wake_live(&[&row], &reads, now).await;

        assert!(received(&orchestrator_inbox).is_empty());
    }

    /// orchestrators.allium: BoardRunsItsOrchestrators — the summary wait
    /// reads the log from the tick's snapshot, so a connection lost mid-tick
    /// does not hide the summary that lets the session end.
    #[tokio::test]
    async fn a_connection_lost_mid_tick_still_sees_the_summary() {
        let tmp = tempfile::tempdir().unwrap();
        let (db, epic, row, host, _heard) = reviewed_epic_host(tmp.path()).await;
        let now = chrono::Utc::now();
        host.wake_states().entry(epic).or_default().summary_ask = Some(SummaryAsk {
            at: now,
            log_then: 0,
        });
        finish_all(&db).await;
        db.record_orchestrator_summary(&row.name, "all done")
            .await
            .unwrap();
        let reads = snapshot(&db).await;
        host.wake_states().entry(epic).or_default().summary_request =
            reads.orchestrations[0].closing_requested_at.clone();

        db.lose_the_connection();

        assert!(host.summary_lets_it_end(&row, &reads, now).await);
    }

    /// Finish the tasks and explicitly close their epics.
    async fn finish_all(db: &crate::store::Store) {
        for t in snapshot(db).await.tasks {
            db.patch_task(
                t.id,
                &crate::models::TaskPatch::new().status(TaskStatus::Done),
                &crate::models::ChangeActor::Operator,
            )
            .await
            .unwrap();
        }
        for epic in snapshot(db).await.epics {
            db.patch_epic(
                epic.id,
                &crate::models::EpicPatch::new().status(TaskStatus::Done),
            )
            .await
            .unwrap();
        }
    }

    /// The host of a live orchestrator whose epic is done, with no summary
    /// asked for yet, and a snapshot of it.
    async fn finished_epic_host(
        tmp: &std::path::Path,
    ) -> (
        EpicId,
        Orchestrator,
        OrchestratorRunner,
        store::OrchestratorTickInputs,
    ) {
        let (db, epic, row, host, _heard) = reviewed_epic_host(tmp).await;
        finish_all(&db).await;
        let reads = snapshot(&db).await;
        (epic, row, host, reads)
    }

    /// orchestrators.allium: BoardWaitsForTheSummary — an ask the session
    /// holds may still arrive, so the board keeps the window and waits.
    #[tokio::test]
    async fn a_held_summary_ask_keeps_the_session_waiting() {
        let tmp = tempfile::tempdir().unwrap();
        let (epic, row, host, reads) = finished_epic_host(tmp.path()).await;
        bind(tmp.path(), &row);
        let parked = fake::holding_session(&tmp.path().join("sessions"), &row.name);
        let now = chrono::Utc::now();

        assert!(!host.summary_lets_it_end(&row, &reads, now).await);

        assert_eq!(received(&parked).len(), 1);
        assert!(host.wake_states()[&epic].summary_ask.is_some());
        assert!(!host.summary_lets_it_end(&row, &reads, now).await);
        assert!(received(&parked).is_empty(), "the ask is not sent again");
    }

    /// orchestrators.allium: BoardWaitsForTheSummary — an ask the session
    /// takes without an answer may still arrive, as a held one may.
    #[tokio::test]
    async fn an_unanswered_summary_ask_keeps_the_session_waiting() {
        let tmp = tempfile::tempdir().unwrap();
        let (epic, row, host, reads) = finished_epic_host(tmp.path()).await;
        bind(tmp.path(), &row);
        let silent = fake::silent_session(&tmp.path().join("sessions"), &row.name);

        assert!(
            !host
                .summary_lets_it_end(&row, &reads, chrono::Utc::now())
                .await
        );

        assert_eq!(received(&silent).len(), 1);
        assert!(host.wake_states()[&epic].summary_ask.is_some());
    }

    /// orchestrators.allium: BoardWaitsForTheSummary — an ask that cannot
    /// reach the session at all ends it without a summary.
    #[tokio::test]
    async fn a_summary_ask_with_no_session_to_take_it_ends_the_session() {
        let tmp = tempfile::tempdir().unwrap();
        let (epic, row, host, reads) = finished_epic_host(tmp.path()).await;

        assert!(
            host.summary_lets_it_end(&row, &reads, chrono::Utc::now())
                .await
        );
        assert!(host.wake_states()[&epic].summary_ask.is_none());
    }

    /// agent-health.allium: WakeTheOrchestrator — a wake the session takes
    /// without an answer is not counted as seen: it goes again once the
    /// retry wait has passed, as a held one does.
    #[tokio::test]
    async fn an_unanswered_wake_is_sent_again_after_the_retry_wait() {
        let tmp = tempfile::tempdir().unwrap();
        let (db, epic, row, host, mut heard) = reviewed_epic_host(tmp.path()).await;
        bind(tmp.path(), &row);
        let silent = fake::silent_session(&tmp.path().join("sessions"), &row.name);
        let reads = snapshot(&db).await;
        let due = chrono::Utc::now() + chrono::Duration::hours(25);

        host.wake_live(&[&row], &reads, due).await;
        assert_eq!(received(&silent).len(), 1);
        assert!(errors(&mut heard).iter().any(|e| e.contains("no answer")));
        assert!(host.wake_states()[&epic].held.is_some());

        host.wake_live(&[&row], &reads, due + chrono::Duration::minutes(4))
            .await;
        assert!(received(&silent).is_empty(), "no copy inside the wait");

        host.wake_live(&[&row], &reads, due + chrono::Duration::minutes(5))
            .await;
        let again = received(&silent);
        assert_eq!(again.len(), 1, "{again:?}");
        assert!(again[0].contains("has waited in review"), "{again:?}");
    }

    /// The errors a tick told the board.
    pub(super) fn errors(
        heard: &mut tokio::sync::mpsc::UnboundedReceiver<crate::tui::Message>,
    ) -> Vec<String> {
        std::iter::from_fn(|| heard.try_recv().ok())
            .filter_map(|m| match m {
                crate::tui::Message::System(crate::tui::messages::SystemMessage::Error(e)) => {
                    Some(e)
                }
                _ => None,
            })
            .collect()
    }

    /// orchestrators.allium: StartOrchestratorSession — a launch that cannot
    /// give the session its caller identity fails, records a death, and says
    /// why on the board.
    #[tokio::test]
    async fn a_launch_without_its_caller_identity_is_an_error_on_the_board() {
        let db = crate::runtime::tests::test_db().await;
        let epic = db.create_epic("E", "", None).await.unwrap();
        db.switch_orchestrator_on(epic.id, None, None)
            .await
            .unwrap();
        db.create_task(
            crate::models::CreateTaskRequest {
                epic_id: Some(epic.id),
                ..crate::models::CreateTaskRequest::fixture("t", "/repo")
            },
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
        let runner = Arc::new(MockProcessRunner::new(vec![listing(""), listing("")]));
        let tmp = tempfile::tempdir().unwrap();
        let (board, mut heard) = tokio::sync::mpsc::unbounded_channel();
        let host = OrchestratorRunner::new(
            db.clone(),
            runner.clone(),
            tmp.path().join("data"),
            tmp.path().join(".claude.json"),
            tmp.path().join("sessions"),
            tmp.path().join("rules"),
        )
        .reporting_to(board);

        host.tick().await;
        host.opener().open_epic(epic.id, OrchestratorTarget::Window);
        host.tick().await;

        let row = db.list_orchestrators().await.remove(0);
        assert!(!row.is_live());
        assert!(row.session_died, "a failed launch ends as a death");
        assert!(!runner
            .flattened_calls()
            .iter()
            .any(|c| c.contains("new-window") || c.contains("select-window")));
        let said = errors(&mut heard);
        assert!(
            said.iter()
                .any(|e| e.contains(&row.name) && e.contains("no dispatch MCP entry")),
            "{said:?}"
        );
    }

    /// orchestrators.allium: StartOrchestratorSession — a start with no epic
    /// or no switch row to start from is an error on the board.
    #[tokio::test]
    async fn a_start_with_no_epic_row_is_an_error_on_the_board() {
        let db = crate::runtime::tests::test_db().await;
        let runner = Arc::new(MockProcessRunner::new(vec![]));
        let tmp = tempfile::tempdir().unwrap();
        let (board, mut heard) = tokio::sync::mpsc::unbounded_channel();
        let host = OrchestratorRunner::new(
            db.clone(),
            runner,
            tmp.path().join("data"),
            crate::dispatch::tests::claude_json_with_dispatch_entry(tmp.path()),
            tmp.path().join("sessions"),
            tmp.path().join("rules"),
        )
        .reporting_to(board);

        host.apply(
            Start(row(1, 7, HOST)),
            &snapshot(&db).await,
            &HashSet::new(),
        )
        .await;

        let said = errors(&mut heard);
        assert!(
            said.iter()
                .any(|e| e.contains("epic 00000000-0000-0000-0000-000000000007")),
            "{said:?}"
        );
    }
}
