/// Sentinel identifier for the "no parent" option in the reparent tree picker.
pub(in crate::tui) const REPARENT_NO_PARENT_SENTINEL: &str = "__no_parent__";

use crate::models::{
    DispatchMode, Epic, EpicId, Task, TaskId, TaskModel, TaskStatus, TaskTag, WorkPackageId,
    WrapUpMode, DEFAULT_BASE_BRANCH,
};

mod fold;
mod layout;
mod state;
pub use fold::*;
pub use layout::*;
pub use state::*;

/// Where to land when opening the board orchestrator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoardOrchestratorTarget {
    Window,
    Decisions,
}

/// What the board should do once a resume succeeds.
pub(in crate::tui) enum ResumeFollowUp {
    Stay,
    GoTo,
    Retry,
}

// ---------------------------------------------------------------------------
// MoveDirection
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveDirection {
    Forward,
    Backward,
}

// ---------------------------------------------------------------------------
// RepoFilterMode
// ---------------------------------------------------------------------------

pub use crate::models::RepoFilterMode;

// ---------------------------------------------------------------------------
// Lens — how the board is read (`board-layout.allium`, "Board Lens")
// ---------------------------------------------------------------------------

/// The board's reading mode. The only state behind the only-active filter,
/// flattening and the orchestrator view: each is derived from it, never set
/// on its own. Tab steps it forward, BackTab back. Session-scoped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Lens {
    #[default]
    Flat,
    FlatActive,
    /// Global orchestrator cards on the board and in epics, flat in packages.
    Orchestrators,
}

impl Lens {
    /// Whether only tasks with a live session are shown.
    pub fn only_active(self) -> bool {
        self == Lens::FlatActive
    }

    pub fn next(self) -> Self {
        match self {
            Lens::Flat => Lens::FlatActive,
            Lens::FlatActive => Lens::Orchestrators,
            Lens::Orchestrators => Lens::Flat,
        }
    }

    pub fn previous(self) -> Self {
        match self {
            Lens::Flat => Lens::Orchestrators,
            Lens::FlatActive => Lens::Flat,
            Lens::Orchestrators => Lens::FlatActive,
        }
    }
}

// ---------------------------------------------------------------------------
// EditKind / EditorOutcome — tags for the pop-out editor flow
// ---------------------------------------------------------------------------

/// Identifies what the user is editing and how to finalize the edit when
/// the pop-out editor closes. One variant per existing $EDITOR call-site.
#[derive(Debug, Clone)]
/// Both entity payloads are boxed. `Task` (~470 bytes) and `Epic` (~180) each
/// dwarf `Description`, and because this type is reached through
/// `EditorMessage`/`EditorCommand` from the `Message`/`Command` bus, an inline
/// entity here is paid for by every variant of all four enums.
pub enum EditKind {
    /// Full task editor (title/description/repo_path/status/plan/tag/base_branch).
    TaskEdit(Box<Task>),
    /// Full epic editor (title/description/repo_path).
    /// The epic and its own orchestrator switch as the editor opened them
    /// (`epics.allium: EditEpic`, "The orchestrator section").
    EpicEdit(Box<Epic>, Option<Box<crate::models::EpicOrchestration>>),
    /// Description-only editor used during task/epic creation.
    /// `is_epic` distinguishes the epic-create flow from the task-create flow.
    Description { is_epic: bool },
}

/// Result of a pop-out editor session. `Saved` carries the final tempfile
/// contents; `Cancelled` means the editor closed without a readable result
/// (e.g. the tempfile disappeared, or the tmux window was killed while the
/// editor buffer was empty).
#[derive(Debug, Clone)]
pub enum EditorOutcome {
    Saved(String),
    Cancelled,
}

// ---------------------------------------------------------------------------
// TreeNav — directional navigation within the tree view
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
pub enum TreeNav {
    Up,
    Down,
    Left,
    Right,
}

/// Apply a `TreeNav` direction to a `TreeState`. Used by the reparent-epic
/// picker and the move-to-epic tree picker.
pub(in crate::tui) fn apply_tree_nav<Id: Clone + PartialEq + Eq + std::hash::Hash>(
    state: &mut tui_tree_widget::TreeState<Id>,
    nav: TreeNav,
) {
    match nav {
        TreeNav::Up => {
            state.key_up();
        }
        TreeNav::Down => {
            state.key_down();
        }
        TreeNav::Left => {
            state.key_left();
        }
        TreeNav::Right => {
            state.key_right();
        }
    }
}

// ---------------------------------------------------------------------------
// Message
// ---------------------------------------------------------------------------

/// Everything the update loop reacts to, routed to a per-domain inner enum.
///
/// Moved by value on every keystroke, async result and loop iteration, so no
/// variant may carry a domain entity inline. Guard-railed by the
/// `assert_no_entity_inline` tests at the bottom of this file.
#[derive(Debug, Clone)]
pub enum Message {
    /// System-level messages — see [`crate::tui::messages::SystemMessage`].
    System(crate::tui::messages::SystemMessage),
    /// Task-domain messages — see [`crate::tui::messages::TaskMessage`].
    Task(crate::tui::messages::TaskMessage),
    NavigateColumn(isize),
    NavigateRow(isize),
    NavigateRowFirst,
    NavigateRowLast,
    RepoPathsUpdated(Vec<String>),
    /// Full-board reload of per-repo base_branch history, keyed by repo_path
    /// (see docs/specs/dispatch.allium: surface BaseBranchPicker).
    BaseBranchesUpdated(std::collections::HashMap<String, Vec<String>>),
    /// Each saved repo path's default wrap-up mode, for those that have one
    /// (`core.allium: SavedRepoPath.default_wrap_up_mode`).
    RepoWrapUpDefaultsUpdated(std::collections::HashMap<String, crate::models::WrapUpMode>),
    ClearSelection,
    SelectAllColumn,
    /// Fold or unfold the sub-status section the cursor is in
    /// (tasks.allium: ToggleSectionCollapse).
    ToggleSectionCollapse,
    /// Fold or unfold the flattened epic group the cursor is in
    /// (tasks.allium: ToggleEpicFold).
    ToggleEpicFold,
    /// Form-input flow messages — see [`crate::tui::messages::InputMessage`].
    Input(crate::tui::messages::InputMessage),
    /// Pop-out `$EDITOR` flow messages — see
    /// [`crate::tui::messages::EditorMessage`].
    Editor(crate::tui::messages::EditorMessage),
    /// Split-pane mode messages — see [`crate::tui::messages::SplitMessage`].
    Split(crate::tui::messages::SplitMessage),
    /// Epic-domain messages — see [`crate::tui::messages::EpicMessage`].
    Epic(crate::tui::messages::EpicMessage),
    /// PR flow messages — see [`crate::tui::messages::PrMessage`].
    Pr(crate::tui::messages::PrMessage),
    /// Repo-filter overlay messages — see [`crate::tui::messages::BoardFilterMessage`].
    BoardFilter(crate::tui::messages::BoardFilterMessage),
    /// Feed-epic refresh messages — see [`crate::tui::messages::FeedMessage`].
    Feed(crate::tui::messages::FeedMessage),
    /// Budget-indicator messages — see [`crate::tui::messages::BudgetMessage`].
    Budget(crate::tui::messages::BudgetMessage),
    /// Keep-awake toggle messages — see
    /// [`crate::tui::messages::KeepAwakeMessage`].
    KeepAwake(crate::tui::messages::KeepAwakeMessage),
    /// Work-package messages — see
    /// [`crate::tui::messages::WorkPackageMessage`].
    WorkPackage(crate::tui::messages::WorkPackageMessage),
    /// Key-editor messages — see [`crate::tui::messages::KeyEditorMessage`].
    KeyEditor(crate::tui::messages::KeyEditorMessage),
}

// ---------------------------------------------------------------------------
// Command
// ---------------------------------------------------------------------------

/// Side effects the runtime executes on the update loop's behalf.
///
/// A pure router: every variant wraps exactly one per-domain inner enum from
/// [`crate::tui::commands`], with no payload of its own. The migration that
/// established that shape is complete — adding a new inline variant here
/// instead of a variant on (or a new module beside) one of the inner enums
/// reintroduces the half-done split it was done to remove.
///
/// Same size constraint as [`Message`]: moved by value, so no variant reachable
/// from here may carry a domain entity inline.
#[derive(Debug, Clone)]
pub enum Command {
    /// Task-domain side-effect commands — see
    /// [`crate::tui::commands::TaskCommand`].
    Task(crate::tui::commands::TaskCommand),
    /// Split-pane mode side-effect commands — see [`crate::tui::commands::SplitCommand`].
    Split(crate::tui::commands::SplitCommand),
    /// Pop-out `$EDITOR` flow side-effect commands — see
    /// [`crate::tui::commands::EditorCommand`].
    Editor(crate::tui::commands::EditorCommand),
    /// Settings/preference-persistence side-effect commands — see
    /// [`crate::tui::commands::SettingsCommand`].
    Settings(crate::tui::commands::SettingsCommand),
    /// Epic-domain side-effect commands — see
    /// [`crate::tui::commands::EpicCommand`].
    Epic(crate::tui::commands::EpicCommand),
    /// Feed-epic refresh side-effect commands — see
    /// [`crate::tui::commands::FeedCommand`].
    Feed(crate::tui::commands::FeedCommand),
    /// System-level side-effect commands — see
    /// [`crate::tui::commands::SystemCommand`].
    System(crate::tui::commands::SystemCommand),
    /// Repo-filter overlay side-effect commands — see [`crate::tui::commands::RepoFilterCommand`].
    RepoFilter(crate::tui::commands::RepoFilterCommand),
    /// PR flow side-effect commands — see [`crate::tui::commands::PrCommand`].
    Pr(crate::tui::commands::PrCommand),
    /// Background learning-maintenance side-effect commands — see
    /// [`crate::tui::commands::LearningCommand`].
    Learning(crate::tui::commands::LearningCommand),
    /// Usage-telemetry side-effect commands — see
    /// [`crate::tui::commands::UsageCommand`].
    Usage(crate::tui::commands::UsageCommand),
    /// Budget-indicator side-effect commands — see
    /// [`crate::tui::commands::BudgetCommand`].
    Budget(crate::tui::commands::BudgetCommand),
    /// Keep-awake hold side-effect commands — see
    /// [`crate::tui::commands::KeepAwakeCommand`].
    KeepAwake(crate::tui::commands::KeepAwakeCommand),
    /// Work-package side-effect commands — see
    /// [`crate::tui::commands::WorkPackageCommand`].
    WorkPackage(crate::tui::commands::WorkPackageCommand),
    /// People side-effect commands — see
    /// [`crate::tui::commands::PeopleCommand`].
    People(crate::tui::commands::PeopleCommand),
}

// ---------------------------------------------------------------------------
// InputMode
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputMode {
    Normal,
    /// Live task-search bar (title or task id). The board filters in place as
    /// the user types.
    SearchTasks,
    InputTitle,
    InputDescription,
    InputRepoPath,
    /// Tag picker. Also where phoenix is armed: `p` sets the flag and re-opens
    /// this same step with `p` dropped from the accepted set, so the real tag
    /// is still picked (CreateTask: PhoenixArming, in `docs/specs/tasks.allium`).
    InputTag,
    /// Single-task permanent delete (`tasks.allium: DeleteTask`,
    /// `DeleteKeyRouting`). The id is captured when 'x' was pressed, so a
    /// cursor drift before 'y' cannot redirect the delete to a different card.
    ConfirmDeleteTask(TaskId),
    QuickDispatch,
    ConfirmRetry(TaskId),
    /// Batch permanent delete (`tasks.allium: BatchDelete`) — a multi-selection
    /// of tasks (all Done) and/or epics (whole subtree done). Reads the
    /// current `select.tasks`/`select.epics` at confirm time, which is why the
    /// variant carries no payload.
    ConfirmBatchDelete,
    /// Review → Done confirmation. The tasks awaiting confirmation live in
    /// `select.pending_done` (one entry for a single move, N for a batch),
    /// which is why the variant carries no payload.
    ConfirmDone,
    /// Tasks awaiting confirmation of a manual `T` detach.
    ConfirmDetachTmux {
        ids: Vec<TaskId>,
    },
    // Epic input modes
    InputEpicTitle,
    InputEpicDescription,
    /// Single-epic permanent delete (`epics.allium: ConfirmDeleteEpic`),
    /// guarded on the epic's whole subtree being done.
    ConfirmDeleteEpic(EpicId),
    ConfirmCloseEpic(EpicId),
    ReparentEpic(EpicId),
    ConfirmReparentEpic {
        epic_id: EpicId,
        new_parent: Option<EpicId>,
    },
    // Move-task-to-epic tree picker (the `m` key on a task card)
    MoveTaskToEpic(TaskId),
    ConfirmMoveTaskToEpic {
        task_id: TaskId,
        new_epic: Option<EpicId>,
    },
    // Overlay modes
    Help,
    BoardFilter,
    /// Typing the Epics tab's `/` title search inside the board filter.
    BoardFilterSearch,
    ConfirmDeleteRepoPath(String),
    ConfirmQuit,
    ConfirmTrustRepo {
        task_id: TaskId,
        mode: DispatchMode,
    },
    /// Quick-dispatch's equivalent of `ConfirmTrustRepo`: entered when
    /// `TaskCommand::QuickDispatch`'s trust check finds the repo untrusted.
    /// No `Task`/`TaskId` exists yet at this point, so the pending draft is
    /// carried directly instead.
    ConfirmTrustRepoQuickDispatch {
        draft: TaskDraft,
        epic_id: Option<EpicId>,
    },
    InputBaseBranch,
    /// The wrap-up picker. phoenix has no step of its own — it is armed at
    /// [`InputMode::InputTag`] (CreateTask: PhoenixArming, in
    /// `docs/specs/tasks.allium`).
    InputWrapUpMode,
    /// The creation form's last step: the model picker (CreateTask:
    /// ModelPicker). Answering it creates the task.
    InputModel,
    /// The work-package link picker (`w` on a task or epic card —
    /// `work-packages.allium: WorkPackageLinkPicker`). `cursor` indexes the
    /// board's packages in order, then the final "new package" row.
    LinkWorkPackage {
        item: crate::models::WorkPackageItem,
        cursor: usize,
    },
    /// The picker's "new package" title input. Carries the item the new
    /// package will be linked to, and returns to the picker either way.
    InputWorkPackageTitle(crate::models::WorkPackageItem),
    /// `e` on a package card: the one-line rename input.
    RenameWorkPackage(crate::models::WorkPackageId),
    /// `u`: the one-line input for the person's own display name
    /// (`people.allium: SetOwnNameFromBoard`).
    InputDisplayName,
    /// `x` on a package card: delete the package (its links only).
    ConfirmDeleteWorkPackage(crate::models::WorkPackageId),
    /// The open or toggle key offered to start this epic's orchestrator.
    ConfirmStartOrchestrator(EpicId),
    /// The toggle key offered to stop this epic's own orchestrator.
    ConfirmStopOrchestrator(EpicId),
    /// The key editor (`keybindings.allium: KeyEditor`). Its state is
    /// `InputState::key_editor`, which the next three modes keep too.
    KeyEditor,
    /// Typing the key editor's row search.
    KeyEditorSearch,
    /// The key editor waiting for the press to stage
    /// (`CaptureTakesThePress`).
    KeyCapture,
    /// Closing the key editor with edits staged: drop them?
    ConfirmDiscardKeyEdits,
}

impl InputMode {
    /// The repo-picker modes whose filtered list depends on the query, so any
    /// query edit must reset the list cursor to 0 (per RepoPathPicker in
    /// dispatch.allium). `InputBaseBranch` shares this cursor-reset-on-type
    /// contract (per BaseBranchPicker) even though its candidate list is a
    /// per-repo branch history rather than the global repo-path set — see
    /// `handle_move_repo_cursor` and the Enter-selection branch in
    /// `submit_text_input`, which special-case it for candidate lookup.
    pub fn is_repo_picker(&self) -> bool {
        matches!(
            self,
            InputMode::InputRepoPath | InputMode::QuickDispatch | InputMode::InputBaseBranch
        )
    }
}

// ---------------------------------------------------------------------------
// TaskDraft
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskDraft {
    pub title: String,
    pub description: String,
    pub repo_path: String,
    pub tag: Option<TaskTag>,
    pub base_branch: String,
    pub wrap_up_mode: Option<WrapUpMode>,
    /// `None` launches on the default model (`core.allium: TaskModel`).
    pub model: Option<TaskModel>,
    /// Seeded from the source by the copy flow; no step of the form sets it.
    pub code_mode_off: bool,
    pub phoenix: bool,
    /// The package view the task was drafted in: the new task is linked to it
    /// once created (`work-packages.allium: CreateTaskInPackageView`). Set
    /// when the task is submitted, so it names the view at that moment.
    pub work_package: Option<WorkPackageId>,
}

impl Default for TaskDraft {
    fn default() -> Self {
        Self {
            title: String::new(),
            description: String::new(),
            repo_path: String::new(),
            tag: None,
            base_branch: DEFAULT_BASE_BRANCH.to_string(),
            wrap_up_mode: None,
            model: None,
            code_mode_off: false,
            phoenix: false,
            work_package: None,
        }
    }
}

// ---------------------------------------------------------------------------
// TaskEdit / EpicEdit — the fields an accepted editor save sent
// ---------------------------------------------------------------------------

/// What an accepted task-editor save changed. `None` leaves the board's row
/// as it is, so newer data that arrived while the editor was open stays
/// (tasks.allium: EditTask); `Some(v)` writes `v`, which for a nullable
/// field may itself be `None` (a clear).
#[derive(Debug, Clone)]
pub struct TaskEdit {
    pub id: TaskId,
    pub title: Option<String>,
    pub description: Option<String>,
    pub repo_path: Option<String>,
    pub status: Option<TaskStatus>,
    pub plan_path: Option<Option<String>>,
    pub tag: Option<Option<TaskTag>>,
    pub base_branch: Option<String>,
    pub wrap_up_mode: Option<Option<crate::models::WrapUpMode>>,
    pub model: Option<Option<crate::models::TaskModel>>,
    /// The resolved post-edit url.
    pub url: Option<Option<crate::models::TaskUrl>>,
    pub code_mode_off: Option<bool>,
    pub phoenix: Option<bool>,
}

impl TaskEdit {
    /// An edit of `id` that changes nothing yet.
    pub fn for_task(id: TaskId) -> Self {
        Self {
            id,
            title: None,
            description: None,
            repo_path: None,
            status: None,
            plan_path: None,
            tag: None,
            base_branch: None,
            wrap_up_mode: None,
            model: None,
            url: None,
            code_mode_off: None,
            phoenix: None,
        }
    }
}

/// What an accepted epic-editor save changed, on the same terms as
/// [`TaskEdit`] (epics.allium: EditEpic).
#[derive(Debug, Clone)]
pub struct EpicEdit {
    pub id: EpicId,
    pub title: Option<String>,
    pub description: Option<String>,
    pub feed_command: Option<Option<String>>,
    pub feed_interval_secs: Option<Option<i64>>,
    pub orchestrator_model: Option<Option<TaskModel>>,
    pub default_task_model: Option<Option<TaskModel>>,
}

impl EpicEdit {
    /// An edit of `id` that changes nothing yet.
    pub fn for_epic(id: EpicId) -> Self {
        Self {
            id,
            title: None,
            description: None,
            feed_command: None,
            feed_interval_secs: None,
            orchestrator_model: None,
            default_task_model: None,
        }
    }
}

// ---------------------------------------------------------------------------
// EpicDraft — fields collected during epic creation
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct EpicDraft {
    pub title: String,
    pub description: String,
    pub parent_epic_id: Option<EpicId>,
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests;
