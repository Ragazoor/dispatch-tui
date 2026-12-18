//! Domain model.
//!
//! Types are split per concern into submodules and re-exported here, so
//! external code continues to use flat paths (`models::Task`, `models::Epic`,
//! `models::expand_tilde`, …) regardless of which submodule owns a type.
//!
//! - [`ids`] — numeric keys and UUIDv7 identities
//! - [`string_enum`] — the `define_str_enum!` macro behind status/tag/mode string conversions
//! - [`paths`] — path utilities (`expand_tilde`) and the repo-grouping family
//!   (`repo_name_from_path`/`repo_name_from_url`/`extract_github_repo`)
//! - [`tmux_window`] — [`TmuxWindow`], the `task-<id>` window/session naming convention
//! - [`tasks`] — tasks, statuses, tags, dispatch mode, slugify, age formatting
//! - [`dispatch_request`] — the dispatch request row (`store-split.allium: DispatchRequest`) and its vocabulary
//! - [`feed_request`] — a request one host makes of another for a feed epic
//! - [`session_request`] — the wrap-up, exit-session and close request row (`store-split.allium: SessionRequest`)
//! - [`agents`] — the agents A1 agent row and its vocabulary
//! - [`epics`] — epics, epic sub-status, descendant traversal
//! - [`review`] — review decisions, PR-URL parsing
//! - [`learnings`] — knowledge-base entries
//! - [`usage`] — usage events
//! - [`budget`] — Claude subscription rate-limit windows
//! - [`columns`] — `ColumnSection`, the sub-status sections inside a board column
//! - [`interval`] — the interval literal (`10m`, `600`) every cadence field takes
//! - [`url`] — typed task URLs

// `define_id_newtype!` is `#[macro_export]`ed (crate root); consuming modules
// bring it into scope with `use crate::define_id_newtype;`.
mod ids;
mod short_uuid;
pub use ids::DispatchSessionId;
pub use short_uuid::unique_suffix;

// `define_str_enum!` is `#[macro_export]`ed (crate root); consuming modules
// bring it into scope with `use crate::define_str_enum;`.
mod string_enum;

pub mod hex;

pub(crate) mod message;
pub use message::MessageDestination;

mod paths;
pub use paths::{
    expand_tilde, extract_github_repo, repo_name_from_path, repo_name_from_url,
    unexpanded_stored_path, validate_repo_path, UNKNOWN_REPO_GROUP,
};

mod tmux_window;
pub(crate) use tmux_window::is_pane_id;
#[cfg(any(test, feature = "test-support"))]
pub use tmux_window::{test_pane_id, test_tmux_window, test_window_seen};
pub use tmux_window::{PaneId, TmuxWindow, WindowOwner};

#[cfg(any(test, feature = "test-support"))]
mod epic_builder;
#[cfg(any(test, feature = "test-support"))]
pub use epic_builder::EpicBuilder;
#[cfg(any(test, feature = "test-support"))]
mod task_builder;
#[cfg(any(test, feature = "test-support"))]
pub use task_builder::TaskBuilder;

pub mod learnings;
pub use learnings::*;

pub mod review;
pub use review::*;
pub mod archived;
pub use archived::ArchivedTask;
pub mod tasks;
pub use tasks::*;

pub mod dispatch_request;
pub use dispatch_request::*;
pub mod agents;
pub use agents::*;
pub mod orchestration;
pub use orchestration::*;
pub mod board_orchestrator;
pub use board_orchestrator::{
    board_pane_rows, down_orchestrators, inbox_group_header, inbox_groups, inbox_items,
    pass_on_reasons, slots_taken, waits_on_operator, BoardPaneRow, InboxGroup, InboxGroupKind,
    InboxGroupLabel, BOARD_MAX_ORCHESTRATORS,
};

mod board_agent;
pub use board_agent::{
    candidate_epics, is_candidate, BoardLogEntry, BoardLogKind, BoardOrchestrator,
};
pub mod epic_pane;
pub use epic_pane::{
    epic_pane_rows, EpicPaneAnswerRequest, EpicPaneItem, EpicPaneItemAnswer, EpicPaneRow,
    EpicPaneStage,
};
pub mod feed_request;
pub use feed_request::*;
pub mod session_request;
pub use session_request::*;
pub mod task_change;
pub use task_change::*;
pub mod unreadable;
pub use unreadable::{
    cannot_decode, row_kind, unreadable_rows_note, UnreadableRow, ORCHESTRATOR_TICK_KINDS,
};

pub mod agent_events;
pub use agent_events::*;

pub mod board_filter;
pub use board_filter::{
    epic_subtree_closure, hidden_epic_closure, hiding_epic, parse_hide_list, repo_filter_admits,
    task_admitted, task_hidden_by_epics, RepoFilterMode, SavedBoardFilter, UnreadableHideList,
    HIDDEN_EPICS_KEY, HIDDEN_PACKAGES_KEY, REPO_FILTER_KEY, REPO_FILTER_MODE_KEY,
};

/// The settings key of `core.allium`'s `config.learning_reflection_enabled`.
pub const LEARNING_REFLECTION_KEY: &str = "learning_reflection_enabled";
pub mod epics;
pub use epics::*;

pub mod people;
pub use people::shown_name;
pub mod work_packages;
pub use work_packages::*;

pub mod usage;
pub use usage::*;

pub mod budget;
pub use budget::*;

mod columns;
pub use columns::{section_sort_priority, ColumnSection};

mod interval;
pub use interval::{parse_interval_secs, INTERVAL_EXAMPLES, MIN_FEED_INTERVAL_SECS};

mod url;
pub use url::{TaskUrl, UrlType};

mod patches;
pub use patches::{
    CreateLearningRow, CreateTaskRequest, EpicPatch, LearningFilter, LearningPatch, TaskPatch,
    UsageQuery,
};

/// Whether `query` matches an item with this `title` and `description`.
///
/// The query splits on whitespace into words; every word must be a
/// case-insensitive substring of the title or the description. A blank query
/// has no words and matches everything. See `ListTasksViaMcp` in
/// `docs/specs/mcp-task-tools.allium`.
pub fn text_query_matches(query: &str, title: &str, description: &str) -> bool {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    if words.is_empty() {
        return true;
    }
    let title = title.to_lowercase();
    let description = description.to_lowercase();
    words
        .iter()
        .all(|w| title.contains(w.as_str()) || description.contains(w.as_str()))
}

/// One confirmed target of an epic or batch delete, even without resources.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeardownTarget {
    pub id: TaskId,
    pub repo_path: String,
    pub worktree: Option<String>,
    pub tmux_window: Option<TmuxWindow>,
}

impl From<&Task> for TeardownTarget {
    fn from(task: &Task) -> Self {
        Self {
            id: task.id,
            repo_path: task.repo_path.clone(),
            worktree: task.worktree.clone(),
            tmux_window: task.tmux_window.clone(),
        }
    }
}

impl TeardownTarget {
    pub fn snapshot<'a>(tasks: impl IntoIterator<Item = &'a Task>) -> Vec<Self> {
        tasks.into_iter().map(Self::from).collect()
    }
}
