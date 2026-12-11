mod columns;
pub mod commands;
mod dispatcher;
mod inbox;
pub mod input;
pub(crate) mod key_editor;
pub mod messages;
mod search;
mod selection;
pub mod text_caret;
pub mod types;
pub mod ui;
pub mod update;
mod work_packages;

pub(in crate::tui) use search::*;
pub use types::*;
pub(crate) use update::keep_awake::KeepAwakeState;

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};

use crate::models::{
    section_sort_priority, ColumnSection, Epic, EpicId, SubStatus, Task, TaskId, TaskStatus,
    WorkPackageId,
};

// ---------------------------------------------------------------------------
// Constants
// ---------------------------------------------------------------------------

/// How long a transient status message stays visible before auto-clearing.
pub(in crate::tui) const STATUS_MESSAGE_TTL: Duration = Duration::from_secs(5);

/// Maximum gap between two `g` presses for them to count as the `gg` chord
/// (jump to top of column). A single `g` outside this window falls back to
/// its normal action (jump to tmux window / enter epic).
pub(in crate::tui) const CHORD_TIMEOUT: Duration = Duration::from_millis(150);

/// Interval between PR status polls for tasks in review.
pub(in crate::tui) const PR_POLL_INTERVAL: Duration = Duration::from_secs(30);

/// Consecutive permanent PR-read failures before polling gives up on a task and
/// marks it `pr_unreachable`.
///
/// Above one deliberately: a GitHub incident can briefly report a real
/// repository as unresolvable, and a single blip must not strand a task
/// (`core.allium`: `pr_poll_permanent_failure_threshold`).
pub(crate) const PR_POLL_PERMANENT_FAILURE_THRESHOLD: u32 = 3;

/// Ceiling on the transient-failure backoff. A PR whose reads keep failing for
/// a retryable reason is polled at a widening interval up to this cap, rather
/// than every `PR_POLL_INTERVAL` forever (`core.allium`:
/// `pr_poll_backoff_max`).
pub(in crate::tui) const PR_POLL_BACKOFF_MAX: Duration = Duration::from_secs(30 * 60);

/// How long a delivered message keeps flashing its task's card — warm fill,
/// envelope glyph, and a frame in the column's identity colour.
///
/// Long enough that a human whose attention is elsewhere still notices it; the
/// superseded 3-second window did not clear that bar (`board-visuals.allium`: "Message
/// flash").
///
/// This is the *single* home for the duration. It is read by both
/// `App::tick_message_flash`, which sweeps expired entries, and the card
/// renderer, which decides whether to draw the flash. Those two used to carry
/// the number independently and could silently disagree — leaving an entry in
/// the map that the card no longer drew, or the reverse.
pub(in crate::tui) const MESSAGE_FLASH_TTL: Duration = Duration::from_secs(30);

/// How long after asking to dispatch a due scheduled task this board waits
/// before it may ask again (`schedules.allium: FireDueTask`). Long enough to
/// cover the reducer round trip that moves the task out of backlog, so the
/// ticks in between do not repeat a request the store would refuse; short
/// enough that a task left due — a request refused for a skewed clock, a repo
/// missing on this machine — is tried again within a minute.
pub(in crate::tui) const SCHEDULE_REFIRE_AFTER: Duration = Duration::from_secs(30);

/// Number of ticks between budget-snapshot reads. At `TICK_INTERVAL` (2s) this
/// is 10s — mirrors config.budget_poll_interval (see docs/specs/core.allium
/// config and dispatch.allium: TokenBudgetIndicator).
pub(in crate::tui) const BUDGET_POLL_TICKS: u64 = 5;

/// Whether the stale-learning cleanup background job runs.
/// Mirrors config.stale_learning_cleanup_enabled (see docs/specs/core.allium config).
pub(crate) const STALE_LEARNING_CLEANUP_ENABLED: bool = true;

/// Age after which an approved, non-positively-scored learning (upvote_count <= 0)
/// becomes eligible for auto-archival. Mirrors config.stale_learning_threshold
/// (90 days; see docs/specs/core.allium config and learnings.allium: ArchiveStaleLearning).
pub(crate) const STALE_LEARNING_THRESHOLD: Duration = Duration::from_secs(90 * 24 * 60 * 60);

/// Minimum wall-clock spacing between stale-learning cleanup sweeps, so the sweep
/// does not run on every 2s tick. Not a spec config value — an implementation-level
/// cadence for the tick-driven job (see learnings.allium: ArchiveStaleLearning).
pub(crate) const STALE_CLEANUP_INTERVAL: Duration = Duration::from_secs(60 * 60);

/// Max character width for task titles shown in confirmation popups and status messages.
pub(in crate::tui) const TITLE_DISPLAY_LENGTH: usize = 30;

/// Number of braille spinner frames for the per-card "dispatching…" indicator.
/// Must match the length of `DISPATCHING_SPINNER` in `kanban.rs`.
pub(in crate::tui) const DISPATCH_SPINNER_FRAMES: u8 = 10;

/// The one phrasing of "another machine holds this task's worktree", shared by
/// every handler that refuses on `Task::is_locally_owned` — the activate key
/// (`src/tui/input.rs`) and both retry arms (`src/tui/update/retry.rs`), so
/// the one condition reads the same everywhere.
///
/// `verb` names the action being refused ("resume", "retry") and produces
/// `Cannot <verb>: …`; `None` is the bare statement, for a caller whose
/// refused action is the keypress itself and has no verb to name.
///
/// Does not name the owning host: the board does not resolve a foreign host id
/// to its label (`ActivateTask` in `docs/specs/split-pane.allium`).
pub(in crate::tui) fn foreign_worktree_refusal(verb: Option<&str>) -> String {
    const PHRASE: &str = "this task's worktree is on another machine";
    match verb {
        Some(verb) => format!("Cannot {verb}: {PHRASE}"),
        None => {
            let mut sentence = PHRASE.to_string();
            sentence[..1].make_ascii_uppercase();
            sentence
        }
    }
}

// ---------------------------------------------------------------------------
// ReparentPickerState
// ---------------------------------------------------------------------------

/// State for the reparent-epic tree picker overlay.
/// Lives on `App` directly (not inside `InputState`) because `RefCell<TreeState>`
/// does not implement `Clone`, and `InputState` derives `Clone`.
pub(in crate::tui) struct ReparentPickerState {
    pub(in crate::tui) epic_id: EpicId,
    pub(in crate::tui) tree_state: std::cell::RefCell<tui_tree_widget::TreeState<String>>,
    /// Pre-built tree items. Computed once when the picker opens so the render
    /// path never calls `reparent_target_epics` or `build_reparent_tree` per frame.
    pub(in crate::tui) items: Vec<tui_tree_widget::TreeItem<'static, String>>,
}

impl ReparentPickerState {
    /// The id of the tree row the cursor is on, `None` before any selection.
    pub(in crate::tui) fn selected_id(&self) -> Option<String> {
        self.tree_state.borrow().selected().last().cloned()
    }

    /// Move the cursor one step in `nav`'s direction.
    pub(in crate::tui) fn navigate(&self, nav: TreeNav) {
        crate::tui::types::apply_tree_nav(&mut self.tree_state.borrow_mut(), nav);
    }
}

/// State for the move-task-to-epic tree picker overlay (the `m` key on a task
/// card). Mirrors [`ReparentPickerState`] but targets a task instead of an epic.
pub(in crate::tui) struct MoveTaskPickerState {
    pub(in crate::tui) task_id: TaskId,
    /// The selected tasks when the picker opened with a selection
    /// (`tasks.allium: BatchMoveToEpic`), in board order; empty means only
    /// `task_id` moves.
    pub(in crate::tui) batch: Vec<TaskId>,
    pub(in crate::tui) tree_state: std::cell::RefCell<tui_tree_widget::TreeState<String>>,
    /// Pre-built tree items. Computed once when the picker opens so the render
    /// path never calls `move_task_target_epics` or `build_reparent_tree` per frame.
    pub(in crate::tui) items: Vec<tui_tree_widget::TreeItem<'static, String>>,
}

// ---------------------------------------------------------------------------
// InteractionState — transient overlay/picker state, one-at-a-time by construction
// ---------------------------------------------------------------------------

/// A pressed first half of a chord: which namespace it was pressed in, the
/// character, and when (`KeypressRunsItsRowsAction` in
/// `docs/specs/keybindings.allium`).
#[derive(Debug, Clone, Copy)]
pub(in crate::tui) struct PendingChord {
    pub(in crate::tui) namespace: crate::keybindings::KeyNamespace,
    pub(in crate::tui) first: char,
    pub(in crate::tui) started: Instant,
}

/// Transient overlay/picker UI state: at most one of these is meaningfully
/// active at a time (each is gated by a distinct `InputMode`). Grouped so `App`'s own field list only carries genuine
/// board/session state, not this long tail of "is some popup open" flags.
/// Not `Clone` (mirrors [`ReparentPickerState`]/[`MoveTaskPickerState`]:
/// their `RefCell<TreeState>` fields don't implement it).
#[derive(Default)]
pub(in crate::tui) struct InteractionState {
    pub(in crate::tui) reparent_picker: Option<ReparentPickerState>,
    pub(in crate::tui) move_task_picker: Option<MoveTaskPickerState>,
    /// The first half of a chord (`gg`, or any chord the table lists)
    /// awaiting its second key within [`CHORD_TIMEOUT`]. Resolved by the
    /// next keypress (`dispatch_key`) or, if the user goes idle, by
    /// `handle_tick` as a backstop.
    pub(in crate::tui) pending_chord: Option<PendingChord>,
    /// Scroll offset of the `?` help overlay: the body line shown at the top.
    /// Reset to 0 when the overlay opens; rendering clamps an offset past the
    /// end.
    pub(in crate::tui) help_scroll: usize,
    /// The largest offset the overlay can show, as the last render found it
    /// (`None` until it has rendered). Bounds scrolling down so `k` answers
    /// at once after reaching the end; a `Cell` because rendering reads `&App`.
    pub(in crate::tui) help_max_scroll: std::cell::Cell<Option<usize>>,
}

// ---------------------------------------------------------------------------
// DispatchRequestView — this host's dispatch request rows, as the App follows them
// ---------------------------------------------------------------------------

/// What the App keeps of this host's dispatch request rows (`store-split.allium: DispatchRequest`),
/// rebuilt from every `TaskMessage::DispatchRequestsRefreshed`.
#[derive(Debug, Default)]
pub(in crate::tui) struct DispatchRequestView {
    /// The open request of each task that has one: DispatchingFeedback's open
    /// membership.
    pub(in crate::tui) open: HashMap<TaskId, crate::models::DispatchRequestId>,
    /// Failed rows already reported, or already history at the baseline, so
    /// a redelivered failure raises nothing twice.
    pub(in crate::tui) reported: HashSet<crate::models::DispatchRequestId>,
    /// Whether the first delivery — the baseline — has arrived.
    pub(in crate::tui) baselined: bool,
}

// ---------------------------------------------------------------------------
// App
// ---------------------------------------------------------------------------

/// What the top row shows about the board's connection to the shared store
/// (sync.allium: ConnectionIndicator).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreConnectionState {
    pub status: StoreConnectionStatus,
    /// Why the connection is down; present while disconnected or failed.
    pub last_error: Option<String>,
    /// Consecutive failed attempts in the current outage.
    pub attempts: u32,
}

/// The connection's lifecycle state as the board draws it — sync.allium's
/// BoardConnection.status. The runtime maps the sync layer's own status onto
/// this, so the TUI does not depend on the sync layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreConnectionStatus {
    Connecting,
    Connected,
    Disconnected,
    Failed,
}

pub struct App {
    pub(in crate::tui) board: BoardState,
    pub(in crate::tui) status: StatusState,
    pub(in crate::tui) should_quit: bool,
    pub(in crate::tui) notifications_enabled: bool,
    pub(in crate::tui) input: InputState,
    pub(in crate::tui) agents: AgentTracking,
    pub(in crate::tui) select: SelectionState,
    pub(in crate::tui) filter: FilterState,
    /// The board-filter overlay's own UI state: tab, cursors, epic query.
    pub(in crate::tui) filter_overlay: FilterOverlayState,
    /// The inbox lens's list, cursor and answer being made.
    pub(in crate::tui) inbox: inbox::InboxState,
    pub(in crate::tui) search: SearchState,
    /// Which sub-status sections the user has folded. A persisted preference —
    /// see [`SectionFoldState`].
    pub(in crate::tui) folds: SectionFoldState,
    /// Which flattened epic groups the user has folded. A persisted
    /// preference, independent of `folds` — see [`EpicFoldState`].
    pub(in crate::tui) epic_folds: EpicFoldState,
    /// DispatchingFeedback's PENDING part (`docs/specs/dispatch.allium`): tasks
    /// this board has asked to dispatch whose request has not reached the App
    /// as an open row yet. Lasts one reducer round trip — an open row
    /// supersedes the entry, a refusal drains it. No watchdog: the request
    /// row's own deadline ends a stuck dispatch (`FailedRequestReported`).
    pub(in crate::tui) dispatching: HashSet<TaskId>,
    /// Tasks with a resume handed to the runtime and not yet answered by
    /// `Resumed` or `ResumeFailed`. The task's window is only recorded when
    /// `Resumed` returns, so without this a second ask in between would start a
    /// second `claude --continue` in the same worktree
    /// (`dispatch.allium: ResumeTaskOncePerTask`). The value is true for a
    /// resume Space started: `Resumed` then goes to the task, as a second
    /// Space would (`split-pane.allium: GoToTaskSpaceResumed`). The actor is
    /// who asked, which the resumed task's write names.
    pub(in crate::tui) resuming: HashMap<TaskId, (bool, crate::models::ChangeActor)>,
    /// DispatchingFeedback's OPEN part: this host's dispatch request rows as
    /// the last board reload delivered them. See [`DispatchRequestView`].
    pub(in crate::tui) dispatch_requests: DispatchRequestView,
    /// When this board last asked to dispatch each due scheduled task
    /// (`schedules.allium: FireDueTask`), so the ticks during the reducer round
    /// trip that moves the task out of backlog do not ask again. See
    /// [`SCHEDULE_REFIRE_AFTER`](crate::tui::SCHEDULE_REFIRE_AFTER).
    pub(in crate::tui) schedule_fired: HashMap<TaskId, std::time::Instant>,
    /// The due tasks, with their stored `~` repo path, this board has shown
    /// as never firing (`schedules.allium: FireDueTask`).
    pub(in crate::tui) schedule_unfireable_shown: HashSet<(TaskId, String)>,
    /// Spinner frame index (0..DISPATCH_SPINNER_FRAMES) for the per-card "dispatching…" indicator.
    /// Advanced by `Tick` only while `dispatching` is non-empty.
    pub(in crate::tui) spinner_tick: u8,
    /// Latest budget snapshot read from `<data_dir>/rate-limits.json`. `None`
    /// when absent or unreadable — the steady state for non-subscription auth.
    /// Derived live, never persisted (dispatch.allium: TokenBudgetIndicator).
    pub(in crate::tui) budget: Option<crate::models::budget::BudgetSnapshot>,
    /// The snapshot read's error last shown.
    pub(in crate::tui) budget_error: Option<String>,
    /// The address of the store this board is connected to, drawn on the top
    /// row in every state (sync.allium: ConnectionIndicator,
    /// `TheStoreIsAlwaysNamed`). `None` only before bootstrap sets it.
    pub(in crate::tui) store_server: Option<String>,
    /// The connection's state, as the sync loop last reported it
    /// (sync.allium: ConnectionIndicator). `None` until the first report.
    pub(in crate::tui) store_connection: Option<StoreConnectionState>,
    /// How many rows the board holds but cannot decode, drawn on the top row
    /// while non-zero (observability.allium: UnreadableRowsIndicator).
    pub(in crate::tui) unreadable_rows: usize,
    /// Why the board is leaving on its own: the store identified this install
    /// as somebody else (sync.allium: StopOnAUserIdentityConflict). Printed
    /// once the terminal is handed back.
    pub(in crate::tui) fatal_exit: Option<String>,
    pub(in crate::tui) ticks_since_budget_poll: u64,
    /// Derived layout state (epic stats, anchor cache, task index, and their
    /// fingerprints) computed from `board.tasks`/`board.epics`. See
    /// [`LayoutCache`] for coherence details.
    pub(in crate::tui) layout: LayoutCache,
    /// Set to `true` whenever state changes that should trigger a redraw.
    /// The runtime skips `terminal.draw` on consecutive events that leave
    /// `dirty` false (e.g. an idle tick whose DB refresh found no changes).
    pub dirty: bool,
    /// Set to `true` when a `Persist` or `BatchPatchSubStatus` command
    /// completes, cleared when `handle_tick` emits `RefreshFromDb`.
    /// Ensures the board re-reads from DB promptly after any write.
    pub dirty_since_refresh: bool,
    /// Ticks elapsed since the last `RefreshFromDb` was emitted. Reset to 0
    /// on each refresh; the fallback fires when this reaches 5 (= 10 s).
    pub(in crate::tui) ticks_since_last_refresh: u64,
    /// Transient overlay/picker state (pickers, in-progress popup edits, the
    /// one-shot pending action). See [`InteractionState`].
    pub(in crate::tui) interaction: InteractionState,
    /// The table key presses are looked up in: the default rows with the
    /// user's accepted overrides applied, installed once at startup
    /// ([`App::install_key_table`]). [`crate::keybindings::KEY_BINDINGS`]
    /// until then, and in tests that do not set one.
    pub(in crate::tui) key_table: &'static [crate::keybindings::KeyBinding],
    /// The override file the table was loaded from, which the key editor
    /// reads and writes. `None` until [`App::install_key_table`].
    pub(in crate::tui) key_override_file: Option<std::path::PathBuf>,
    /// Paths in `board.repo_paths` that do not exist on disk (`is_dir()` → false).
    /// Recomputed once in `handle_repo_paths_updated` so the render path is
    /// never blocked by filesystem syscalls on every frame.
    pub(in crate::tui) broken_repo_paths: HashSet<String>,
    /// Wall-clock of the last stale-learning cleanup sweep. `None` = never run.
    /// `handle_tick` emits `LearningCommand::ArchiveStale` at most once per
    /// [`STALE_CLEANUP_INTERVAL`] by consulting this. See
    /// docs/specs/learnings.allium: ArchiveStaleLearning.
    pub(crate) last_stale_cleanup_at: Option<Instant>,
    /// Done tasks whose build output this board run has already handed to the
    /// host for clearing (`tasks.allium: ClearBuildOutputOfDoneTask`). A task
    /// leaves the set when it leaves Done, so a later return clears it again.
    pub(in crate::tui) build_output_cleared: HashSet<TaskId>,
    /// Tasks and epics this board deleted, so a late single-row update does
    /// not put the card back (`tasks.allium: EachCardOnceAndNoneBack`). A full
    /// refresh that still holds one takes it off: the delete did not happen.
    pub(in crate::tui) deleted_here: DeletedHere,
    /// Whether the last board read had every row of the current
    /// subscription (`sync.allium: board_rows_complete`). While it is false a
    /// missing id says nothing, so nothing is pruned for it.
    pub(in crate::tui) rows_complete: bool,
    /// This install's opaque Host id (`core/Host.id` in `docs/specs/core.allium`),
    /// used to evaluate `Task::is_locally_owned` in board handlers that cannot
    /// reach the database (they act on `board.tasks` synchronously). `None`
    /// until `TuiRuntime::bootstrap` sets it via [`Self::set_local_host_id`],
    /// having minted or read the identity from `settings` (see host.allium:
    /// MintHostIdentity); a real launch aborts rather than drawing a board
    /// with it still unset (startup.allium:
    /// AbortWhenTheHostIdentityStoreIsUnusable), so `None` is the state an
    /// `App` built directly — as tests do — is in.
    pub(in crate::tui) local_host_id: Option<String>,
    /// The operator's home directory, which `~` in a typed repo path expands
    /// against. `None` until `TuiRuntime::bootstrap` sets it via
    /// [`Self::set_home`].
    pub(in crate::tui) home: Option<String>,
    /// The keep-awake toggle (docs/specs/keep-awake.allium). Starts off on
    /// every board start (KeepAwakeStartsOff).
    pub(in crate::tui) keep_awake: KeepAwakeState,
}

/// FNV-1a offset basis, used as the seed for the layout-cache fingerprints
/// (`BoardView::compute_layout_fingerprint`, `BoardView::compute_task_ids_fingerprint`).
/// These are internal, non-adversarial fingerprints — a cheap fold is
/// plenty and much cheaper than `DefaultHasher` (SipHash) on the hot render
/// path.
fn fnv_seed() -> u64 {
    0xcbf29ce484222325
}

/// Fold one `u64` field into an FNV-1a-style accumulator.
pub(in crate::tui) fn fnv_fold(acc: u64, v: u64) -> u64 {
    const FNV_PRIME: u64 = 0x100000001b3;
    (acc ^ v).wrapping_mul(FNV_PRIME)
}

/// Hash a byte string on its own, for folding into a larger accumulator as a
/// single value.
fn fnv_bytes(bytes: &[u8]) -> u64 {
    bytes
        .iter()
        .fold(fnv_seed(), |acc, b| fnv_fold(acc, *b as u64))
}

/// A card of a flattened column, decorated once with its sort keys:
/// (section, epic-group key, card key, task).
type FlatCard<'a> = (Option<ColumnSection>, CardOrderKey, CardOrderKey, &'a Task);

impl App {
    pub fn new(tasks: Vec<Task>) -> Self {
        let mut app = App {
            board: BoardState {
                tasks,
                epics: Vec::new(),
                view_mode: ViewMode::default(),
                repo_paths: Vec::new(),
                repo_base_branches: HashMap::new(),
                repo_wrap_up_defaults: HashMap::new(),
                split: SplitState::default(),
                work_packages: Vec::new(),
                work_package_links: Vec::new(),
                unseen_tasks: HashSet::new(),
                bookmarked_tasks: HashSet::new(),
                orchestration: crate::models::OrchestrationBoard::default(),
                items_seen: None,
            },
            status: StatusState::default(),
            should_quit: false,
            notifications_enabled: false,
            input: InputState::default(),
            agents: AgentTracking::new(),
            select: SelectionState::default(),
            filter: FilterState::default(),
            filter_overlay: FilterOverlayState::default(),
            search: SearchState::default(),
            folds: SectionFoldState::default(),
            epic_folds: EpicFoldState::default(),
            dispatching: HashSet::new(),
            resuming: HashMap::new(),
            dispatch_requests: DispatchRequestView::default(),
            schedule_fired: HashMap::new(),
            schedule_unfireable_shown: HashSet::new(),
            spinner_tick: 0,
            budget: None,
            budget_error: None,
            store_server: None,
            store_connection: None,
            unreadable_rows: 0,
            fatal_exit: None,
            ticks_since_budget_poll: 0,
            layout: LayoutCache::default(),
            dirty: true,
            dirty_since_refresh: true,
            ticks_since_last_refresh: 0,
            interaction: InteractionState::default(),
            key_table: crate::keybindings::KEY_BINDINGS,
            key_override_file: None,
            broken_repo_paths: HashSet::new(),
            last_stale_cleanup_at: None,
            build_output_cleared: HashSet::new(),
            deleted_here: DeletedHere::default(),
            rows_complete: true,
            local_host_id: None,
            home: None,
            keep_awake: KeepAwakeState::default(),
            inbox: inbox::InboxState::default(),
        };
        // Prime all caches so the first render is a cache hit instead of recomputing.
        let _ = app.cached_epic_stats();
        app.update_anchor_from_current();
        app
    }

    /// Set this install's local Host id, read from `settings` once at
    /// startup (see `TuiRuntime::bootstrap`). Board handlers that gate on
    /// `Task::is_locally_owned` (RetryResume, RetryFresh, split-pane.allium ActivateTask's
    /// priority-0 branch) read it back via [`Self::local_host_id`].
    pub fn set_local_host_id(&mut self, id: String) {
        self.local_host_id = Some(id);
    }

    /// Set the operator's home directory, from `StartupPaths`.
    pub fn set_home(&mut self, home: Option<String>) {
        self.home = home;
    }

    /// This install's local Host id, or `None` before bootstrap has read it.
    /// See [`Self::set_local_host_id`].
    pub(in crate::tui) fn local_host_id(&self) -> Option<&str> {
        self.local_host_id.as_deref()
    }

    /// Whether `id` is a DispatchingFeedback member: this board has asked and
    /// the request has not reached it yet (pending), or this host's
    /// subscription holds an open request for it — including MCP's and
    /// orchestrators' requests, and requests that survived a board restart. Not the whole "may be in flight" picture — see
    /// [`Self::dispatch_may_be_in_flight`].
    pub fn is_dispatching(&self, id: TaskId) -> bool {
        self.dispatching.contains(&id) || self.dispatch_requests.open.contains_key(&id)
    }

    /// Whether an unprovisioned task is unprovisioned because a dispatch is
    /// still running, rather than because one died
    /// (`dispatch.allium: UnprovisionedIndicator`).
    ///
    /// Membership first ([`Self::is_dispatching`]). A board sees only the
    /// request rows naming its own host, so a teammate's request for a task
    /// in a shared epic is invisible here; for that, fall back to the row
    /// itself: every claim seeds `last_pre_tool_use_at`, and a stamp younger
    /// than the request timeout (`DISPATCH_REQUEST_TIMEOUT`, the module's
    /// `config.dispatch_request_timeout`) may still belong to an open request.
    /// Past it, the module has failed that request and released the claim.
    ///
    /// A missing stamp counts as not-in-flight, so an unstamped row surfaces
    /// immediately rather than hiding for a minute.
    ///
    /// Only meaningful for `task.is_unprovisioned()`; a provisioned task has
    /// its stamp refreshed by agent hooks and would always look "fresh".
    pub fn dispatch_may_be_in_flight(&self, task: &Task, now: DateTime<Utc>) -> bool {
        if self.is_dispatching(task.id) {
            return true;
        }
        task.last_pre_tool_use_at.is_some_and(|stamp| {
            now.signed_duration_since(stamp)
                .to_std()
                .is_ok_and(|elapsed| elapsed < crate::models::DISPATCH_REQUEST_TIMEOUT)
        })
    }

    /// Get the current selection state (from whichever view mode is active).
    pub fn selection(&self) -> &BoardSelection {
        self.board.view_mode.selection()
    }

    /// Get mutable access to the current selection state.
    pub(in crate::tui) fn selection_mut(&mut self) -> &mut BoardSelection {
        self.board.view_mode.selection_mut()
    }

    // Read-only accessors for code outside the tui module
    pub fn tasks(&self) -> &[Task] {
        &self.board.tasks
    }
    pub fn should_quit(&self) -> bool {
        self.should_quit
    }
    pub fn selected_column(&self) -> usize {
        self.selection().column()
    }
    pub fn selected_row(&self) -> &[usize; TaskStatus::COLUMN_COUNT] {
        &self.selection().selected_row
    }
    pub fn view_mode(&self) -> &ViewMode {
        &self.board.view_mode
    }
    pub fn epics(&self) -> &[Epic] {
        &self.board.epics
    }
    pub fn work_packages(&self) -> &[crate::models::WorkPackage] {
        &self.board.work_packages
    }
    pub fn work_package_links(&self) -> &[crate::models::WorkPackageLink] {
        &self.board.work_package_links
    }
    pub fn mode(&self) -> &InputMode {
        &self.input.mode
    }
    pub fn split_active(&self) -> bool {
        self.board.split.active
    }
    pub fn split_focused(&self) -> bool {
        self.board.split.focused
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn status_message(&self) -> Option<&str> {
        self.status.message.as_deref()
    }
    pub fn input_mode(&self) -> &InputMode {
        &self.input.mode
    }
    /// The table this board looks keys up in.
    pub fn key_table(&self) -> &'static [crate::keybindings::KeyBinding] {
        self.key_table
    }
    /// The message the error popup shows: the latest error, else what the
    /// key-table load refused (`StatusState::key_load_notice`).
    pub fn error_popup(&self) -> Option<String> {
        self.status
            .error_text()
            .or_else(|| self.status.key_load_notice.clone())
    }
    pub fn repo_paths(&self) -> &[String] {
        &self.board.repo_paths
    }
    /// The most-recently-used base_branch history for `repo_path`, ordered
    /// most-recent-first. Empty when the repo has no recorded history.
    pub fn base_branches_for(&self, repo_path: &str) -> &[String] {
        self.board
            .repo_base_branches
            .get(repo_path)
            .map(|v| v.as_slice())
            .unwrap_or(&[])
    }

    /// The candidate slice for the picker rendered by the current
    /// `InputMode`, if any: `InputBaseBranch` scopes to the draft's
    /// repo_path's history; `InputMode::is_repo_picker()` modes use the
    /// global saved repo-path list. `None` when the current mode has no
    /// picker candidates (e.g. plain text fields).
    pub(in crate::tui) fn picker_candidates(&self) -> Option<&[String]> {
        if matches!(self.input.mode, InputMode::InputBaseBranch) {
            let repo_path = self
                .input
                .task_draft
                .as_ref()
                .map(|d| d.repo_path.as_str())
                .unwrap_or("");
            Some(self.base_branches_for(repo_path))
        } else if self.input.mode.is_repo_picker() {
            Some(&self.board.repo_paths)
        } else {
            None
        }
    }
    /// Rows the current picker lists: its matching candidates, plus the
    /// "new" entry when the query names none of them. `None` when the mode
    /// has no picker. The panel height and the cursor's range both read it.
    pub(in crate::tui) fn picker_row_count(&self) -> Option<usize> {
        let candidates = self.picker_candidates()?;
        let filtered = filtered_repos(candidates, &self.input.buffer);
        Some(filtered.len() + has_new_repo_option(&self.input.buffer, &filtered) as usize)
    }
    pub fn task_draft(&self) -> Option<&TaskDraft> {
        self.input.task_draft.as_ref()
    }
    pub fn is_stale(&self, id: TaskId) -> bool {
        self.board
            .find_task(id)
            .is_some_and(|t| t.sub_status == SubStatus::Stale)
    }
    pub fn is_crashed(&self, id: TaskId) -> bool {
        self.board
            .find_task(id)
            .is_some_and(|t| t.sub_status == SubStatus::Crashed)
    }
    pub fn selected_tasks(&self) -> &HashSet<TaskId> {
        &self.select.tasks
    }
    pub fn selected_epics(&self) -> &HashSet<EpicId> {
        &self.select.epics
    }
    pub fn on_select_all(&self) -> bool {
        self.selection().on_select_all
    }
    pub fn has_selection(&self) -> bool {
        self.select.has_selection()
    }

    pub fn notifications_enabled(&self) -> bool {
        self.notifications_enabled
    }
    pub fn repo_filter(&self) -> &HashSet<String> {
        &self.filter.repos
    }
    pub fn repo_filter_mode(&self) -> RepoFilterMode {
        self.filter.mode
    }

    /// Bootstrap-only carve-out: set during runtime startup from the saved
    /// `notifications_enabled` setting before the message loop begins. After
    /// bootstrap completes, this state is mutated only via Messages. See the
    /// "Visibility Convention" section in CLAUDE.md.
    pub fn set_notifications_enabled(&mut self, enabled: bool) {
        self.notifications_enabled = enabled;
    }

    /// Bootstrap-only carve-out, like [`Self::set_notifications_enabled`]:
    /// the store address is fixed for the board's lifetime.
    pub fn set_store_server(&mut self, server: Option<String>) {
        self.store_server = server;
    }

    /// The store address the top row names.
    pub fn store_server(&self) -> Option<&str> {
        self.store_server.as_deref()
    }

    /// Why the board quit on its own, when it did: the run loop's caller
    /// reports it after the terminal is restored.
    pub fn fatal_exit(&self) -> Option<&str> {
        self.fatal_exit.as_deref()
    }

    pub fn set_repo_filter(&mut self, filter: HashSet<String>) {
        self.filter.repos = filter;
        self.sync_board_selection();
    }

    pub fn set_repo_filter_mode(&mut self, mode: RepoFilterMode) {
        self.filter.mode = mode;
        self.sync_board_selection();
    }

    #[cfg(test)]
    pub fn hidden_epics(&self) -> &HashSet<EpicId> {
        &self.filter.hidden_epics
    }

    #[cfg(test)]
    pub fn hidden_packages(&self) -> &HashSet<WorkPackageId> {
        &self.filter.hidden_packages
    }

    /// How many hidden epics and packages name something on the board. An id
    /// left by a deleted epic or package is inert and the user cannot unhide
    /// it, so it must not show in a count.
    pub(in crate::tui) fn live_hidden_counts(&self) -> (usize, usize) {
        let epics = self
            .board
            .epics
            .iter()
            .filter(|e| self.filter.hidden_epics.contains(&e.id))
            .count();
        let packages = self
            .board
            .work_packages
            .iter()
            .filter(|p| self.filter.package_is_hidden(p.id))
            .count();
        (epics, packages)
    }

    /// The saved epic hide-list could not be read: the board starts with no
    /// epic hidden, and says so here and in the filter overlay.
    pub fn hide_list_was_unreadable(&mut self, unreadable: &crate::models::UnreadableHideList) {
        self.filter.hide_list_unreadable = true;
        self.status.show_error(format!(
            "{unreadable}: no epic is hidden and no orchestrator starts or stops here; {}",
            crate::models::UnreadableHideList::REPAIR
        ));
    }

    /// Restore the saved hide-lists at startup. Ids that name nothing on the
    /// board are kept and stay inert (`board-layout.allium`, "Hidden Epics and
    /// Work Packages").
    pub fn set_board_hides(&mut self, epics: HashSet<EpicId>, packages: HashSet<WorkPackageId>) {
        self.filter.hidden_epics = epics;
        self.filter.hidden_packages = packages;
        self.sync_board_selection();
    }

    /// Every DispatchingFeedback member: the pending asks and the open rows.
    pub(in crate::tui) fn dispatch_members(&self) -> std::collections::BTreeSet<TaskId> {
        self.dispatching
            .iter()
            .chain(self.dispatch_requests.open.keys())
            .copied()
            .collect()
    }

    /// Compute the sticky status text for the current DispatchingFeedback
    /// members. Returns `None` when no dispatch is in flight.
    pub(in crate::tui) fn dispatching_status_text(&self) -> Option<String> {
        let members = self.dispatch_members();
        let count = members.len();
        if count == 0 {
            return None;
        }
        if count == 1 {
            let id = *members.iter().next()?;
            let label = self
                .board
                .find_task(id)
                .map(|t| {
                    let trimmed = t.title.trim();
                    if trimmed.is_empty() {
                        t.lead().unwrap_or("a task").to_string()
                    } else if trimmed.chars().count() <= TITLE_DISPLAY_LENGTH {
                        format!("'{trimmed}'")
                    } else {
                        let truncated: String =
                            trimmed.chars().take(TITLE_DISPLAY_LENGTH - 1).collect();
                        format!("'{truncated}…'")
                    }
                })
                .unwrap_or_else(|| "a task".to_string());
            Some(format!("Dispatching {label}…"))
        } else {
            Some(format!("Dispatching {count} tasks…"))
        }
    }

    /// Mark a task as mid-dispatch and update the sticky status text.
    /// This is the single side-effect path for adding to `dispatching`.
    /// No-op if the task ID is not present in the task list.
    ///
    /// UI-only state update — does not perform dispatch. The caller (a
    /// `Command` handler) has already executed the side effect; this
    /// method only records the in-flight UI marker.
    /// Every production caller reaches this only for an unprovisioned task
    /// (`SpansTheClaim` in docs/specs/dispatch.allium) — the dispatch paths filter
    /// on Backlog, and retry-fresh clears the worktree first — but that is not
    /// asserted here. It is a property of the callers, not of this setter, and a
    /// `debug_assert` would fire on any test that drives the marker directly.
    pub(in crate::tui) fn mark_dispatching(&mut self, id: TaskId) {
        if self.board.find_task(id).is_none() {
            return;
        }
        self.dispatching.insert(id);
        if let Some(msg) = self.dispatching_status_text() {
            self.status.set_sticky(msg);
        }
    }

    /// Remove a task from the dispatching map and recompute the sticky status.
    pub(in crate::tui) fn unmark_dispatching(&mut self, id: TaskId) {
        self.dispatching.remove(&id);
        self.refresh_dispatching_status();
    }

    /// Recompute the sticky status text after the membership has changed.
    /// Clears the status if no dispatches remain.
    pub(in crate::tui) fn refresh_dispatching_status(&mut self) {
        match self.dispatching_status_text() {
            Some(msg) => self.status.set_sticky(msg),
            None => {
                if self.status.message_sticky {
                    self.status.clear();
                }
            }
        }
    }

    /// Replace the whole folded set, as the startup restore does. Not a
    /// toggle: it installs what storage held rather than editing it.
    pub fn set_section_folds(&mut self, folds: SectionFoldState) {
        self.folds = folds;
        self.invalidate_layout_cache();
    }

    /// Replace the whole folded-epic set, as the startup restore does. Not a
    /// toggle: it installs what storage held rather than editing it.
    pub fn set_epic_folds(&mut self, folds: EpicFoldState) {
        self.epic_folds = folds;
        self.invalidate_layout_cache();
    }

    /// The status of the column the cursor is in, or `None` on the select-all
    /// column.
    pub(in crate::tui) fn selected_column_status(&self) -> Option<TaskStatus> {
        let col = self.selection().column();
        TaskStatus::from_column_index(col.checked_sub(1)?)
    }

    /// Whether the cursor is in a column flattened whatever the query
    /// (`BoardView.flattens_without_search`): what Enter on a task card does
    /// follows this, so a search does not change it in Backlog.
    pub(in crate::tui) fn cursor_in_flattened_column(&self) -> bool {
        self.selected_column_status()
            .is_some_and(columns::BoardView::flattens_without_search)
    }

    pub(in crate::tui) fn find_task_mut(&mut self, id: TaskId) -> Option<&mut Task> {
        // Rebuild index if missing or stale (e.g. direct board.tasks mutation in
        // tests, or a wholesale same-length replacement of board.tasks with a
        // different id set — a length-only check would miss that).
        let fingerprint = self.view().compute_task_ids_fingerprint();
        if self.layout.task_index.is_none()
            || self.layout.task_index_fingerprint != Some(fingerprint)
        {
            self.layout.task_index = Some(
                self.board
                    .tasks
                    .iter()
                    .enumerate()
                    .map(|(i, t)| (t.id, i))
                    .collect(),
            );
            self.layout.task_index_fingerprint = Some(fingerprint);
        }
        let i = self.layout.task_index.as_ref()?.get(&id).copied()?;
        self.board.tasks.get_mut(i)
    }

    /// Remove all in-memory agent tracking state for a task.
    pub(in crate::tui) fn clear_agent_tracking(&mut self, id: TaskId) {
        self.agents.clear(id);
    }

    /// Take worktree/tmux fields from a task and build a Cleanup command.
    ///
    /// Returns `None` only for a task that owns **neither** a worktree nor a tmux
    /// window — there is nothing to tear down, so the caller's follow-up applies
    /// immediately instead. Anything else is queued, the window-only shape
    /// included: `TeardownIsOwedWheneverThereIsSomethingToRelease` in
    /// docs/specs/tasks.allium, whose gating on the worktree here is what leaked
    /// those windows on delete (#4096).
    ///
    /// Clearing the board's copy here is optimism, not the authority: the DB
    /// write that forgets the path is `follow_up`, applied only once the removal
    /// has succeeded (`WorktreeReleaseIsGated` in docs/specs/tasks.allium). A
    /// failed removal refreshes the board from the row it did not change.
    pub(in crate::tui) fn take_cleanup(
        task: &mut Task,
        follow_up: crate::tui::commands::CleanupFollowUp,
        guard: Option<crate::tui::commands::DeleteGuard>,
    ) -> Option<Command> {
        let worktree = task.worktree.take();
        let tmux_window = task.tmux_window.take();
        // Paired with `worktree` per core/Task's `HostTracksWorktree`
        // invariant (docs/specs/core.allium); the DB write that earns this
        // optimism is `clear_worktree_pointer` (src/runtime/tasks.rs).
        task.host = None;
        if worktree.is_none() && tmux_window.is_none() {
            return None;
        }
        Some(Command::Task(crate::tui::commands::TaskCommand::Cleanup {
            id: task.id,
            repo_path: task.repo_path.clone(),
            worktree,
            tmux_window,
            follow_up,
            guard,
        }))
    }

    /// Move a task's status on the board, in step with what the service layer
    /// will write for the same transition: `sub_status` resets to the new
    /// status's default, and a deferred Stop is voided when the card leaves
    /// Running (`clears_pending_stop`, mirroring `PendingStopOnlyWhileRunning`
    /// in `docs/specs/core.allium`).
    ///
    /// The `stop_pending` half is board coherence rather than correctness — the
    /// DB write `Persist` carries is the authority, and the tick reconciler's
    /// own write is conditional on the row. It exists so the board cannot show
    /// a state the row does not have between a move and the next refresh.
    ///
    /// Every board mutation that lands a task in a new status should go through
    /// here; the alternative is remembering two derived fields at each site.
    pub(in crate::tui) fn set_local_status(task: &mut Task, next: TaskStatus) {
        if crate::models::clears_pending_stop(task.status, next) {
            task.stop_pending = false;
        }
        task.status = next;
        task.sub_status = SubStatus::default_for(next);
    }

    /// Take the tmux_window from a task and build a KillTmuxWindow command.
    /// Leaves the worktree intact so the task can be resumed later.
    pub(in crate::tui) fn take_detach(task: &mut Task) -> Option<Command> {
        task.tmux_window.take().map(|window| {
            Command::Task(crate::tui::commands::TaskCommand::KillTmuxWindow { window })
        })
    }

    /// Process a message and return a list of side-effect commands.
    ///
    /// The routing match lives in `dispatcher.rs`; this method is a thin
    /// delegate so adding a `Message` variant is a two-file edit.
    ///
    /// Never marks the card under the cursor seen; see `see_selected_task`.
    pub fn update(&mut self, msg: Message) -> Vec<Command> {
        let mut cmds = dispatcher::dispatch(self, msg);
        cmds.extend(self.respawn_split_pane_if_pinned_window_gone());
        self.park_hidden_selection();
        cmds
    }

    // -----------------------------------------------------------------------
    // Per-message handlers
    // -----------------------------------------------------------------------

    pub(in crate::tui) fn handle_detach_tmux(&mut self, ids: Vec<TaskId>) -> Vec<Command> {
        let detachable: Vec<TaskId> = ids
            .iter()
            .filter(|&&id| {
                // Only the board that owns the task's host detaches it
                // (`DetachTmux`, `docs/specs/split-pane.allium`).
                self.board
                    .find_task(id)
                    .is_some_and(|t| t.detachable_here(self.local_host_id()))
            })
            .copied()
            .collect();

        if detachable.is_empty() {
            return vec![];
        }

        let count = detachable.len();
        let keys = self.yes_no(crate::keybindings::KeyNamespace::BoardConfirmDetachTmux);
        let msg = if count == 1 {
            format!("Detach tmux panel? {keys}")
        } else {
            format!("Detach {count} tmux panels? {keys}")
        };
        self.input.mode = InputMode::ConfirmDetachTmux {
            ids: detachable,
            spends_selection: true,
        };
        self.status.set(msg);
        vec![]
    }

    pub(in crate::tui) fn handle_confirm_detach_tmux(&mut self) -> Vec<Command> {
        let InputMode::ConfirmDetachTmux {
            ref ids,
            spends_selection,
        } = self.input.mode
        else {
            return vec![];
        };
        let ids = ids.clone();
        self.input.mode = InputMode::Normal;
        self.status.clear();
        self.detach_confirmed(ids, spends_selection)
    }

    /// A detach the prompt confirmed. `handle_key_detach` takes the selected
    /// tasks whenever there are any, so a selection there is the batch's and
    /// is spent (`split-pane.allium: DetachTmux`); the hide prompt's is not.
    pub(in crate::tui) fn detach_confirmed(
        &mut self,
        ids: Vec<TaskId>,
        spends_selection: bool,
    ) -> Vec<Command> {
        if spends_selection && !self.select.tasks.is_empty() {
            self.select.clear();
        }
        self.detach_tmux_panels(ids)
    }

    pub(in crate::tui) fn detach_tmux_panels(&mut self, ids: Vec<TaskId>) -> Vec<Command> {
        let mut cmds = Vec::new();
        let local_host_id = self.local_host_id.clone();
        for id in ids {
            // A task another host holds is not this board's to detach, however
            // the id got here (`DetachTmux`, `docs/specs/split-pane.allium`).
            if self
                .board
                .find_task(id)
                .is_some_and(|t| !t.is_locally_owned(local_host_id.as_deref()))
            {
                continue;
            }
            self.clear_agent_tracking(id);
            if let Some(task) = self.find_task_mut(id) {
                let mut released_window = false;
                if let Some(window) = task.tmux_window.take() {
                    released_window = true;
                    cmds.push(Command::Task(
                        crate::tui::commands::TaskCommand::KillTmuxWindow { window },
                    ));
                }
                // Reset sub_status when detaching (e.g. Stale/Crashed -> default)
                let reset =
                    task.sub_status == SubStatus::Stale || task.sub_status == SubStatus::Crashed;
                if reset {
                    task.sub_status = SubStatus::default_for(task.status);
                }
                // Only the window release and that reset are written: the
                // board's copy can be older than the store's.
                if released_window || reset {
                    let fields = crate::tui::commands::PersistFields::from_task(
                        task,
                        crate::models::ChangeActor::Operator,
                    )
                    .detaching(reset);
                    cmds.push(Command::Task(crate::tui::commands::TaskCommand::Persist(
                        fields,
                    )));
                }
            }
            // Drain: the detach ends the subagents and any background work
            // with the window, so a pending Stop lands as the Review flip.
            cmds.push(Command::Task(
                crate::tui::commands::TaskCommand::ClearSubagents { id },
            ));
        }
        cmds
    }
}

#[cfg(test)]
mod tests;
