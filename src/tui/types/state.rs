//! The `*State` structs `App` is made of, and the view-mode and selection
//! types they hold.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use ratatui::widgets::ListState;

use super::{ColumnAnchor, EpicDraft, InputMode, Lens, RepoFilterMode, TaskDraft};
use crate::models::{
    Epic, EpicId, PaneId, Task, TaskId, TaskStatus, WorkPackage, WorkPackageId, WorkPackageItem,
    WorkPackageLink,
};

// BoardState — tasks, epics, view mode, and related board data
// ---------------------------------------------------------------------------

pub struct BoardState {
    pub(in crate::tui) tasks: Vec<Task>,
    pub(in crate::tui) epics: Vec<Epic>,
    pub(in crate::tui) view_mode: ViewMode,
    pub(in crate::tui) repo_paths: Vec<String>,
    /// Per-repo most-recently-used base_branch history, keyed by repo_path,
    /// each list ordered most-recent-first (see docs/specs/dispatch.allium:
    /// surface BaseBranchPicker).
    pub(in crate::tui) repo_base_branches: HashMap<String, Vec<String>>,
    /// Each saved repo path's default wrap-up mode, seeded into a new task's
    /// draft at the wrap-up step (`tasks.allium: WrapUpStepSeedsTheRepositoryDefault`).
    pub(in crate::tui) repo_wrap_up_defaults: HashMap<String, crate::models::WrapUpMode>,
    pub(in crate::tui) split: SplitState,
    /// This person's work packages, oldest first
    /// (`docs/specs/work-packages.allium`).
    pub(in crate::tui) work_packages: Vec<WorkPackage>,
    /// Every package link the board holds.
    pub(in crate::tui) work_package_links: Vec<WorkPackageLink>,
    /// The tasks this person has not yet seen (`core.allium: UnseenTask`), as
    /// the latest board reload read them. Drives the new-task signal
    /// (`board-visuals.allium`, "New-task signal"); an epic's mark is derived
    /// from it by [`BoardState::epic_marks`], never held.
    pub(in crate::tui) unseen_tasks: HashSet<TaskId>,
    /// The tasks this person has bookmarked (`core.allium: Bookmark`), as the
    /// latest board reload read them, plus the board's own toggles since.
    /// Drives the bookmark mark (`board-visuals.allium`, "Bookmark"); an
    /// epic's mark is derived by [`BoardState::epic_marks`].
    pub(in crate::tui) bookmarked_tasks: HashSet<TaskId>,
    /// The orchestrators and what they keep, as the latest board reload read
    /// them (`orchestrators.allium: OrchestratorInEpicView`).
    pub(in crate::tui) orchestration: crate::models::OrchestrationBoard,
    /// The waiting items this board has seen open, so each notifies once
    /// (`orchestrators.allium: EachOnItsOwnMachine`). `None` until the
    /// first reload, whose open items are the baseline.
    pub(in crate::tui) items_seen: Option<HashSet<i64>>,
}

/// The epics whose cards carry a derived mark, for one render pass
/// ([`BoardState::epic_marks`]).
#[derive(Debug, Default)]
pub(in crate::tui) struct EpicMarks {
    pub(in crate::tui) unseen: HashSet<EpicId>,
    pub(in crate::tui) bookmarked: HashSet<EpicId>,
}

impl BoardState {
    pub(in crate::tui) fn find_task(&self, id: TaskId) -> Option<&Task> {
        self.tasks.iter().find(|t| t.id == id)
    }

    /// Whether `id`'s card carries the new-task mark: a task in `id` or in any
    /// descendant epic is unseen. For one epic, in tests; a render pass asks
    /// [`Self::epic_marks`] once instead.
    #[cfg(test)]
    pub(in crate::tui) fn epic_has_unseen(&self, id: EpicId) -> bool {
        self.marked_epics(&self.unseen_tasks).contains(&id)
    }

    /// Whether `id`'s card carries the bookmark mark: a task in `id` or in any
    /// descendant epic is bookmarked by this person.
    #[cfg(test)]
    pub(in crate::tui) fn epic_has_bookmark(&self, id: EpicId) -> bool {
        self.marked_epics(&self.bookmarked_tasks).contains(&id)
    }

    /// Every epic card's derived marks, computed once for a render pass so
    /// each card is a set lookup (`board-visuals.allium`, "New-task signal"
    /// and "Bookmark").
    pub(in crate::tui) fn epic_marks(&self) -> EpicMarks {
        EpicMarks {
            unseen: self.marked_epics(&self.unseen_tasks),
            bookmarked: self.marked_epics(&self.bookmarked_tasks),
        }
    }

    /// The epics whose subtree holds a task of `marked`: each marked task's
    /// epic and every ancestor of it. Walks up from the few marked tasks
    /// rather than down from every epic.
    fn marked_epics(&self, marked: &HashSet<TaskId>) -> HashSet<EpicId> {
        let mut out = HashSet::new();
        if marked.is_empty() {
            return out;
        }
        let by_id = crate::models::epic_id_lookup(&self.epics);
        for task in self.tasks.iter().filter(|t| marked.contains(&t.id)) {
            let mut cursor = task.epic_id;
            // `insert` returning false stops the walk on an epic already
            // marked (its ancestors are too) and on a malformed cycle.
            while let Some(id) = cursor.filter(|id| out.insert(*id)) {
                cursor = by_id.get(&id).and_then(|e| e.parent_epic_id);
            }
        }
        out
    }

    pub(in crate::tui) fn find_epic(&self, id: EpicId) -> Option<&Epic> {
        self.epics.iter().find(|e| e.id == id)
    }

    /// Replace the card with `task`'s id; push it when there is none and
    /// `add_if_missing` holds.
    pub(in crate::tui) fn upsert_task(&mut self, task: Task, add_if_missing: bool) {
        match self.tasks.iter_mut().find(|t| t.id == task.id) {
            Some(slot) => *slot = task,
            None if add_if_missing => self.tasks.push(task),
            None => {}
        }
    }

    /// [`Self::upsert_task`] for epics.
    pub(in crate::tui) fn upsert_epic(&mut self, epic: Epic, add_if_missing: bool) {
        match self.epics.iter_mut().find(|e| e.id == epic.id) {
            Some(slot) => *slot = epic,
            None if add_if_missing => self.epics.push(epic),
            None => {}
        }
    }

    /// Whether every task anywhere in `id`'s subtree, at any depth, is done.
    /// An epic with no tasks at all (an empty subtree) qualifies vacuously.
    pub(in crate::tui) fn epic_subtree_all_done(&self, id: EpicId) -> bool {
        let (_, not_done) = self.epic_subtree_task_counts(id);
        not_done == 0
    }

    /// How many tasks `id`'s subtree holds, at any depth, and how many of
    /// them are not done (`epics.allium: ConfirmDeleteEpic`).
    pub(in crate::tui) fn epic_subtree_task_counts(&self, id: EpicId) -> (usize, usize) {
        let subtree = crate::models::descendant_epic_ids(id, &self.epics);
        self.tasks
            .iter()
            .filter(|t| t.epic_id.is_some_and(|eid| subtree.contains(&eid)))
            .fold((0, 0), |(all, not_done), t| {
                (
                    all + 1,
                    not_done + usize::from(t.status != TaskStatus::Done),
                )
            })
    }

    pub(in crate::tui) fn find_work_package(&self, id: WorkPackageId) -> Option<&WorkPackage> {
        self.work_packages.iter().find(|p| p.id == id)
    }

    /// How a message names a task: its display name, else its title, and
    /// `"the task"` once it has left the board
    /// (`agents.allium: BoardMessagesNameTasksAndEpics`).
    pub(in crate::tui) fn task_label(&self, id: TaskId) -> String {
        self.find_task(id)
            .map_or_else(|| "the task".to_string(), Task::label)
    }

    /// How a message names an epic: its title, and `"the epic"` once it has
    /// left the board.
    pub(in crate::tui) fn epic_label(&self, id: EpicId) -> String {
        self.epic_title(id).unwrap_or("the epic").to_string()
    }

    /// Look up the title of an epic by ID.
    pub(in crate::tui) fn epic_title(&self, id: EpicId) -> Option<&str> {
        self.find_epic(id).map(|e| e.title.as_str())
    }
}

// ---------------------------------------------------------------------------
// StatusState — transient status messages and error popups
// ---------------------------------------------------------------------------

#[derive(Default)]
pub struct StatusState {
    pub(in crate::tui) message: Option<String>,
    pub(in crate::tui) message_set_at: Option<Instant>,
    /// The errors the popup shows, oldest first.
    pub(in crate::tui) error_popup: Vec<String>,
    /// What the key-table load refused (keybindings.allium:
    /// BoardShowsKeyLoadErrors). Kept apart from `error_popup` so a later
    /// error cannot replace it unseen: the error popup shows `error_popup`
    /// first and this once that is dismissed.
    pub(in crate::tui) key_load_notice: Option<String>,
    /// When true, the status message survives the [`STATUS_MESSAGE_TTL`](crate::tui::STATUS_MESSAGE_TTL)
    /// auto-clear in `handle_tick`. Used for in-flight dispatch feedback —
    /// the message must persist for the multi-second `git fetch` window
    /// rather than vanish mid-flight.
    pub(in crate::tui) message_sticky: bool,
}

impl StatusState {
    /// Adds `msg` to the error popup below what it already shows.
    pub(in crate::tui) fn show_error(&mut self, msg: String) {
        const KEPT: usize = 3;
        let shown = &mut self.error_popup;
        shown.retain(|m| *m != msg);
        shown.push(msg);
        let skip = shown.len().saturating_sub(KEPT);
        shown.drain(..skip);
    }

    /// The popup's text: each error shown, a blank line between them.
    pub(in crate::tui) fn error_text(&self) -> Option<String> {
        (!self.error_popup.is_empty()).then(|| self.error_popup.join("\n\n"))
    }

    /// Set a transient status message with auto-clear timestamp.
    pub(in crate::tui) fn set(&mut self, msg: String) {
        self.show(msg, false);
    }

    /// Set a sticky status message that bypasses the 5-second TTL.
    /// The message persists until `clear` is called explicitly.
    pub(in crate::tui) fn set_sticky(&mut self, msg: String) {
        self.show(msg, true);
    }

    fn show(&mut self, msg: String, sticky: bool) {
        self.message = Some(msg);
        self.message_set_at = Some(Instant::now());
        self.message_sticky = sticky;
    }

    /// Clear the status message and its timestamp.
    pub(in crate::tui) fn clear(&mut self) {
        self.message = None;
        self.message_set_at = None;
        self.message_sticky = false;
    }
}

// ---------------------------------------------------------------------------
// AgentTracking — agent health state for dispatched agents
// ---------------------------------------------------------------------------

/// Per-agent health tracking for dispatched agents. Stale detection is derived
/// from `task.last_pre_tool_use_at` by `ClassifyAgentActivity` on each tick;
/// this struct retains state the classifier cannot reconstruct from the
/// database — notification de-duplication, PR poll cadence, and message-flash
/// decay.
#[derive(Debug, Default)]
pub struct AgentTracking {
    pub notified_review: HashSet<TaskId>,
    pub notified_needs_input: HashSet<TaskId>,
    pub last_pr_poll: HashMap<TaskId, Instant>,
    /// Per-task PR-poll failure bookkeeping. Absent until a task's first
    /// failure; see [`PrPollState`].
    pub pr_poll: HashMap<TaskId, PrPollState>,
    /// A task that just *received* a native peer message — envelope glyph.
    pub message_flash: HashMap<TaskId, Instant>,
    /// A task that just *sent* one — its own glyph, same TTL and fill as
    /// [`Self::message_flash`]. See `docs/specs/board-visuals.allium`'s "Message
    /// flash".
    pub message_flash_sent: HashMap<TaskId, Instant>,
}

impl AgentTracking {
    pub fn new() -> Self {
        Self::default()
    }

    /// Remove all tracking state for a task.
    pub fn clear(&mut self, id: TaskId) {
        self.notified_review.remove(&id);
        self.notified_needs_input.remove(&id);
        self.last_pr_poll.remove(&id);
        self.pr_poll.remove(&id);
        self.message_flash.remove(&id);
        self.message_flash_sent.remove(&id);
    }
}

/// Per-task PR-poll bookkeeping: how many times in a row reading this task's PR
/// failed permanently, when the next attempt is allowed, and whether polling has
/// given up altogether.
///
/// Session-scoped and never persisted, which is deliberate rather than an
/// oversight. `SubStatus::PrUnreachable` is the durable, user-visible shadow of
/// `gave_up`; this struct is the mechanism. Because it dies with the process, a
/// restart polls a `pr_unreachable` task once more — and that is the only
/// recovery path the user has for the failure that motivated it, since "no
/// account has access" is fixed on GitHub, not on the task. See `PrPollState`
/// in `docs/specs/core.allium`.
#[derive(Debug, Default, Clone)]
pub struct PrPollState {
    /// Reset to zero by any successful poll, and deliberately untouched by
    /// transient failures — a long GitHub outage must not strand the board.
    pub consecutive_permanent_failures: u32,
    /// Consecutive transient failures, counted separately so the backoff can
    /// widen without ever advancing the give-up counter above.
    pub consecutive_transient_failures: u32,
    /// Transient-failure backoff deadline. `None` means "eligible on the next
    /// tick that clears `PR_POLL_INTERVAL`", the unthrottled default.
    pub next_poll_at: Option<Instant>,
}

impl PrPollState {
    /// Whether polling has stopped for this task for the rest of the session.
    ///
    /// Derived rather than stored: it is always exactly
    /// `consecutive_permanent_failures >= PR_POLL_PERMANENT_FAILURE_THRESHOLD`,
    /// the only two places that touch either one (`clear_pr_poll_failures` and
    /// the permanent-failure branch of `handle_pr_check_failed`) already keep
    /// them in lockstep by hand. A stored bool alongside the counter it
    /// mirrors can only ever drift from it or duplicate it — and did let a
    /// test construct a `PrPollState` with `gave_up: true` but a zero counter,
    /// a state that should be unrepresentable.
    pub fn gave_up(&self) -> bool {
        self.consecutive_permanent_failures >= crate::tui::PR_POLL_PERMANENT_FAILURE_THRESHOLD
    }
}

// ---------------------------------------------------------------------------
// InputState — current input mode and draft
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct InputState {
    pub mode: InputMode,
    pub buffer: String,
    /// Text caret: a **character** index into `buffer` (count of chars left of
    /// the caret), invariant `0..=buffer.chars().count()`. All edits go through
    /// `crate::tui::text_caret` and all buffer writes through
    /// [`InputState::set_buffer`] / [`InputState::clear_buffer`] so the caret
    /// never drifts out of range or onto a non-char boundary.
    pub caret: usize,
    pub task_draft: Option<TaskDraft>,
    pub epic_draft: Option<EpicDraft>,
    /// The key editor; set while `mode` is `KeyEditor`, `KeyEditorSearch`,
    /// `KeyCapture` or `ConfirmDiscardKeyEdits`.
    pub key_editor: Option<Box<crate::tui::key_editor::KeyEditor>>,
    pub repo_cursor: usize,
    /// Tracks epic_id during quick-dispatch repo selection in epic view.
    pub pending_epic_id: Option<EpicId>,
    /// True while the draft came from `CopyTask` rather than the new-task form.
    ///
    /// Both flows run InputTag, but they leave it for different steps: a new
    /// task goes on to InputDescription, a copy straight to InputRepoPath
    /// (its description is copied outright). See CopyTask in
    /// `docs/specs/tasks.allium`.
    ///
    /// Set by `copy_task` and consumed — `mem::take` — by the one
    /// handler that reads it, so it cannot outlive the draft it describes. A
    /// stale `true` would silently skip the description editor on the next new
    /// task, which is a failure with no error to notice.
    pub copy_flow: bool,
}

impl Default for InputState {
    fn default() -> Self {
        Self {
            mode: InputMode::Normal,
            buffer: String::new(),
            caret: 0,
            task_draft: None,
            epic_draft: None,
            key_editor: None,
            repo_cursor: 0,
            pending_epic_id: None,
            copy_flow: false,
        }
    }
}

impl InputState {
    /// The wrap-up mode the new task's draft holds, if any.
    pub(in crate::tui) fn draft_wrap_up_mode(&self) -> Option<crate::models::WrapUpMode> {
        self.task_draft.as_ref().and_then(|d| d.wrap_up_mode)
    }

    /// Replace the buffer and land the caret at the end (natural for editing an
    /// existing value, e.g. a copied repo path or the default base branch).
    pub fn set_buffer(&mut self, s: String) {
        self.buffer = s;
        self.caret = self.buffer.chars().count();
    }

    /// Clear the buffer and reset the caret to the start.
    pub fn clear_buffer(&mut self) {
        self.buffer.clear();
        self.caret = 0;
    }

    /// Reset the picker's list cursor when the query is about to change.
    fn reset_picker_cursor(&mut self) {
        if self.mode.is_repo_picker() {
            self.repo_cursor = 0;
        }
    }

    /// Type `c` at the caret. In a repo picker every printable character
    /// filters (RepoPathPicker.NoPrintableShortcut) and the list cursor
    /// returns to 0.
    pub(in crate::tui) fn insert_char(&mut self, c: char) {
        self.reset_picker_cursor();
        self.caret = crate::tui::text_caret::insert(&mut self.buffer, self.caret, c);
    }

    pub(in crate::tui) fn backspace(&mut self) {
        self.reset_picker_cursor();
        self.caret = crate::tui::text_caret::delete_before(&mut self.buffer, self.caret);
    }

    pub(in crate::tui) fn delete_forward(&mut self) {
        self.reset_picker_cursor();
        self.caret = crate::tui::text_caret::delete_after(&mut self.buffer, self.caret);
    }

    pub(in crate::tui) fn cursor_left(&mut self) {
        self.caret = crate::tui::text_caret::move_left(self.caret);
    }

    pub(in crate::tui) fn cursor_right(&mut self) {
        self.caret = crate::tui::text_caret::move_right(&self.buffer, self.caret);
    }

    pub(in crate::tui) fn cursor_word_left(&mut self) {
        self.caret = crate::tui::text_caret::word_left(&self.buffer, self.caret);
    }

    pub(in crate::tui) fn cursor_word_right(&mut self) {
        self.caret = crate::tui::text_caret::word_right(&self.buffer, self.caret);
    }

    pub(in crate::tui) fn cursor_home(&mut self) {
        self.caret = crate::tui::text_caret::home();
    }

    pub(in crate::tui) fn cursor_end(&mut self) {
        self.caret = crate::tui::text_caret::end(&self.buffer);
    }

    /// Esc in the new-package title: back to the link picker with the cursor
    /// on the row a new package would occupy (`package_count`, since packages
    /// are listed oldest first). Nothing is created.
    pub(in crate::tui) fn reopen_link_picker(
        &mut self,
        item: WorkPackageItem,
        package_count: usize,
    ) {
        self.clear_buffer();
        self.mode = InputMode::LinkWorkPackage {
            item,
            cursor: package_count,
        };
    }

    /// Land a detected default base branch in the buffer, if the form still
    /// wants it: the mode must still be `InputBaseBranch` and the buffer must
    /// still hold `replacing` (the prefill the detection was started against).
    /// Otherwise the answer is dropped in silence.
    pub(in crate::tui) fn apply_default_branch(&mut self, branch: String, replacing: &str) {
        if self.mode == InputMode::InputBaseBranch && self.buffer == replacing {
            self.set_buffer(branch);
        }
    }

    /// The input side of entering InputRepoPath: prefill the buffer from the
    /// draft's `repo_path` (empty for a new task, the source's for a copy),
    /// reset the picker cursor and switch mode. The caller owns the prompt.
    pub(in crate::tui) fn enter_repo_path_step(&mut self) {
        let prefill = self
            .task_draft
            .as_ref()
            .map(|d| d.repo_path.clone())
            .unwrap_or_default();
        self.set_buffer(prefill);
        self.repo_cursor = 0;
        self.mode = InputMode::InputRepoPath;
    }

    /// Whether the in-flight draft has armed the phoenix flag.
    ///
    /// One accessor because four surfaces must agree on this bit — the tag
    /// picker's accepted key set, its two prompt surfaces, and the panel rows
    /// reserved for the step. A panel offering `[p]hoenix` under a status bar
    /// that has dropped it is exactly the drift `ui::tag_prompt` exists to
    /// prevent, and it would come straight back if each surface derived the
    /// selector itself. The flag lives on the draft (it has to reach
    /// creation); this only single-sources the projection.
    pub fn phoenix_armed(&self) -> bool {
        self.task_draft.as_ref().is_some_and(|d| d.phoenix)
    }
}

// ---------------------------------------------------------------------------
// SplitState — tmux split mode state
// ---------------------------------------------------------------------------

/// How a rearrangement ended, as its own producer reports it.
///
/// Carries the tag and the outcome together, so the two cannot disagree: an
/// entry's report can only describe an entry. `Some` means tmux produced a
/// pane; `None` is a failure, which settles the rearrangement all the same —
/// one left in flight would make `[s]` (or swapping) dead for the rest of the
/// session.
///
/// A swap's task is not optional, unlike an entry's: entry can open a bare,
/// unpinned shell pane, whereas a swap always names the task it swapped in.
///
/// See `SplitPaneEntrySettles` and `SplitPaneSwapSettles` in
/// `docs/specs/split-pane.allium`, which the spec has always modelled as two
/// events.
#[derive(Debug)]
pub(in crate::tui) enum Settled {
    Entry(Option<(PaneId, Option<TaskId>)>),
    Swap(Option<(PaneId, TaskId)>),
}

/// Which rearrangement is in flight, and what only that one can hold.
///
/// The spec's `kind` discriminator (`split-pane.allium`: `Rearrangement`, with
/// its `EntryInFlight` and `SwapInFlight` variants).
#[derive(Debug)]
pub(in crate::tui) enum Rearrangement {
    /// Split-mode entry: the gap between asking for a pane and having one.
    /// Runs while `active` is false, which is what distinguishes it from a
    /// swap.
    Entry,
    /// Exchanging which task's tmux window the existing pane shows. Requires
    /// `active`.
    Swap {
        /// The swap requested while this one was in flight, held until it
        /// settles. At most one: a further request replaces it, because each
        /// is the same instruction and only the newest reflects what the user
        /// wants.
        ///
        /// On this variant rather than beside the holds below because a swap
        /// request can only arrive while split mode is active, and an entry
        /// runs while it is not — so a swap held during an entry is a state
        /// the rules never produce. See `DeferSwapWhileSwapInFlight` in
        /// `docs/specs/split-pane.allium`.
        pending_swap: Option<TaskId>,
    },
}

/// A tmux rearrangement that has been started and has not yet settled, and the
/// requests held for it.
///
/// While this is `Some`, `SplitState`'s `active`, `right_pane_id` and
/// `pinned_task_id` describe the state BEFORE the rearrangement, so nothing new
/// may be started against them and anything the user asks for meanwhile is held
/// here instead. The settle ends the rearrangement by dropping this whole
/// value, which is what makes "each hold is acted on at most once" structural
/// rather than a list of clearing statements a later field could be left out
/// of.
///
/// Both holds sit here rather than on either variant: each is held for
/// whichever rearrangement is in flight, and both settles replay them the same
/// way. Tying either to the entry would drop it on the swap path, and a dropped
/// quit is one the user cannot notice, having already asked the application to
/// close. See `Rearrangement` in `docs/specs/split-pane.allium`.
#[derive(Debug)]
pub struct InFlight {
    pub(in crate::tui) kind: Rearrangement,
    /// A toggle press that arrived while this rearrangement was in flight,
    /// replayed by the settle as an exit.
    ///
    /// Held, not queued: a further press replaces it rather than accumulating,
    /// so any burst during one rearrangement settles as a single held toggle.
    pub(in crate::tui) pending_toggle: bool,
    /// A confirmed quit that arrived while this rearrangement was in flight.
    ///
    /// Quitting mid-entry would issue no restore at all; quitting mid-swap
    /// would tear the process down between the pane exchange and the rename,
    /// leaving two windows sharing a name. See
    /// `HoldQuitWhileRearrangementInFlight` in `docs/specs/split-pane.allium`.
    pub(in crate::tui) pending_quit: bool,
    /// The task whose window this rearrangement is moving: an entry's task,
    /// or a swap's incoming task. `None` for a bare-shell entry.
    ///
    /// Nothing else names it until the settle pins it, and its window is
    /// already gone from the standalone list by then, so the window liveness
    /// check skips it. See `PinnedWindowIsNotGone` in
    /// `docs/specs/agent-health.allium`.
    pub(in crate::tui) task: Option<TaskId>,
}

impl InFlight {
    /// A rearrangement just started, holding nothing yet.
    fn new(kind: Rearrangement) -> Self {
        Self {
            kind,
            pending_toggle: false,
            pending_quit: false,
            task: None,
        }
    }

    /// Name the task this rearrangement is moving.
    pub(in crate::tui) fn moving(mut self, task: Option<TaskId>) -> Self {
        self.task = task;
        self
    }

    /// A split-mode entry, holding nothing yet.
    pub(in crate::tui) fn entry() -> Self {
        Self::new(Rearrangement::Entry)
    }

    /// A swap, holding nothing yet.
    pub(in crate::tui) fn swap() -> Self {
        Self::new(Rearrangement::Swap { pending_swap: None })
    }

    /// Whether `settled` is this rearrangement's own report.
    ///
    /// An entry and a swap never overlap, so a report that does not match is
    /// unreachable; this is what makes the guard an assertion rather than the
    /// dispatch mechanism. See `HoldToggleWhileRearrangementInFlight` in
    /// `docs/specs/split-pane.allium`.
    pub(in crate::tui) fn settles(&self, settled: &Settled) -> bool {
        matches!(
            (&self.kind, settled),
            (Rearrangement::Entry, Settled::Entry(_))
                | (Rearrangement::Swap { .. }, Settled::Swap(_))
        )
    }

    /// What this rearrangement forgets when the split pane closes.
    ///
    /// A close says a pane went away, not that the tmux work already under way
    /// will not report back — so the rearrangement itself survives, holds and
    /// all. A held *swap* does not: it names an occupant the user asked to see,
    /// and there is no occupant. The rule lives here, beside the fields it
    /// governs, so a variant added later meets it rather than defaulting
    /// silently to "survives". See `SplitPaneClosedResets` in
    /// `docs/specs/split-pane.allium`.
    pub(in crate::tui) fn pane_closed(&mut self) {
        if let Rearrangement::Swap { pending_swap } = &mut self.kind {
            *pending_swap = None;
        }
    }
}

/// Split-pane mode's whole state: what the pane shows, and what tmux work is
/// outstanding against it.
#[derive(Debug)]
pub struct SplitState {
    pub(in crate::tui) active: bool,
    pub(in crate::tui) focused: bool,
    pub(in crate::tui) right_pane_id: Option<PaneId>,
    pub(in crate::tui) pinned_task_id: Option<TaskId>,
    /// The rearrangement in flight, if any.
    ///
    /// `None` means the pane is at rest: the four fields above describe what is
    /// actually there, and a fresh `[s]` press or swap request may start work
    /// against them. `Some` means they describe the previous state, nothing new
    /// may be started, and the requests that arrived meanwhile are held inside.
    ///
    /// Survives a pane close, unlike the rest of this state — a close says a
    /// pane went away, not that the tmux work already under way will not report
    /// back, and it is that report which ends the rearrangement and performs
    /// anything held for it. A held *swap* is the one part a close does clear,
    /// because it names an occupant rather than work in flight. See
    /// `SplitPaneClosedResets` in `docs/specs/split-pane.allium`.
    pub(in crate::tui) in_flight: Option<InFlight>,
}

impl Default for SplitState {
    fn default() -> Self {
        Self {
            active: false,
            focused: true,
            right_pane_id: None,
            pinned_task_id: None,
            in_flight: None,
        }
    }
}

/// What this board deleted; see `App::deleted_here`.
#[derive(Debug, Default)]
pub struct DeletedHere {
    pub tasks: HashSet<TaskId>,
    pub epics: HashSet<EpicId>,
}

/// A task the Done prompt names, with the status and window it read when the
/// prompt opened (`tasks.allium: ConfirmDoneActsOnlyOnWhatThePromptNamed`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingDone {
    pub id: TaskId,
    pub status: TaskStatus,
    pub window: Option<crate::models::TmuxWindow>,
}

// ---------------------------------------------------------------------------
// SelectionState — multi-select state for batch operations
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct SelectionState {
    pub tasks: HashSet<TaskId>,
    pub epics: HashSet<EpicId>,
    pub pending_done: Vec<PendingDone>,
    /// Selected cards the only-active filter hides, held apart from
    /// `tasks` and `epics` so no key acts on them; see
    /// `App::park_hidden_selection`.
    pub(in crate::tui) parked_tasks: HashSet<TaskId>,
    pub(in crate::tui) parked_epics: HashSet<EpicId>,
}

impl SelectionState {
    pub(in crate::tui) fn toggle_task(&mut self, id: TaskId) {
        if !self.tasks.remove(&id) {
            self.tasks.insert(id);
        }
    }

    pub(in crate::tui) fn toggle_epic(&mut self, id: EpicId) {
        if !self.epics.remove(&id) {
            self.epics.insert(id);
        }
    }

    /// Select-all for one column: if every given item is already selected,
    /// deselect exactly those; otherwise select them all. Items outside the
    /// column keep their state. Given nothing, changes nothing.
    pub(in crate::tui) fn toggle_all(&mut self, tasks: &[TaskId], epics: &[EpicId]) {
        if tasks.is_empty() && epics.is_empty() {
            return;
        }
        let all_selected = tasks.iter().all(|id| self.tasks.contains(id))
            && epics.iter().all(|id| self.epics.contains(id));
        if all_selected {
            for id in tasks {
                self.tasks.remove(id);
            }
            for id in epics {
                self.epics.remove(id);
            }
        } else {
            self.tasks.extend(tasks.iter().copied());
            self.epics.extend(epics.iter().copied());
        }
    }

    pub fn has_selection(&self) -> bool {
        !self.tasks.is_empty() || !self.epics.is_empty()
    }

    pub fn clear(&mut self) {
        self.tasks.clear();
        self.epics.clear();
        self.parked_tasks.clear();
        self.parked_epics.clear();
    }

    pub(in crate::tui) fn keep_only_tasks(&mut self, keep: &[TaskId]) {
        let tasks = std::mem::take(&mut self.tasks);
        self.clear();
        self.tasks = tasks.into_iter().filter(|id| keep.contains(id)).collect();
    }
}

// ---------------------------------------------------------------------------
// FilterState — repo filter for the task board
// ---------------------------------------------------------------------------

pub use crate::models::{HIDDEN_EPICS_KEY, HIDDEN_PACKAGES_KEY};

#[derive(Debug, Clone, Default)]
pub struct FilterState {
    pub repos: HashSet<String>,
    pub mode: RepoFilterMode,
    /// How the board is read; see [`Lens`]. Kept beside the filters because
    /// its only-active half narrows the same task set they do.
    pub lens: Lens,
    /// Epics the user hid; each hides its whole subtree. A hide-list, so new
    /// epics show (`board-layout.allium`, "Hidden Epics and Work Packages").
    pub hidden_epics: HashSet<EpicId>,
    /// Work packages the user hid; each hides its own card only.
    pub hidden_packages: HashSet<WorkPackageId>,
    /// The saved epic hide-list could not be read at startup, so
    /// `hidden_epics` started empty (`board-layout.allium: BoardHides`).
    pub hide_list_unreadable: bool,
}

impl FilterState {
    pub fn matches(&self, repo_path: &str) -> bool {
        crate::models::repo_filter_admits(&self.repos, self.mode, repo_path)
    }

    /// Whether the user hid this work package (its card only).
    pub fn package_is_hidden(&self, id: WorkPackageId) -> bool {
        self.hidden_packages.contains(&id)
    }

    /// Returns false when the lens shows only active tasks and the task has no
    /// tmux window.
    pub fn task_matches(&self, task: &crate::models::Task) -> bool {
        !self.lens.only_active() || task.tmux_window.is_some()
    }
}

// ---------------------------------------------------------------------------
// FilterOverlayState — the board-filter overlay's tabs, cursors and epic query
// ---------------------------------------------------------------------------

/// One tab of the board-filter overlay, in Tab order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FilterTab {
    #[default]
    Repos,
    Epics,
    Packages,
}

impl FilterTab {
    pub const ALL: [FilterTab; 3] = [FilterTab::Repos, FilterTab::Epics, FilterTab::Packages];

    pub fn label(self) -> &'static str {
        match self {
            FilterTab::Repos => "Repos",
            FilterTab::Epics => "Epics",
            FilterTab::Packages => "Work packages",
        }
    }

    pub fn next(self) -> Self {
        match self {
            FilterTab::Repos => FilterTab::Epics,
            FilterTab::Epics => FilterTab::Packages,
            FilterTab::Packages => FilterTab::Repos,
        }
    }

    pub fn previous(self) -> Self {
        match self {
            FilterTab::Repos => FilterTab::Packages,
            FilterTab::Epics => FilterTab::Repos,
            FilterTab::Packages => FilterTab::Epics,
        }
    }
}

/// How an epic row on the Epics tab is marked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterEpicMark {
    Shown,
    /// On the hide-list itself: Space shows it again.
    Hidden,
    /// Hidden because an ancestor is: Space on it cannot bring it back.
    HiddenByParent,
    /// Shown, but some sub-epic is on the hide-list: Space shows the whole
    /// subtree.
    PartlyHidden,
}

/// One row of the Epics tab's tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilterEpicRow {
    pub id: EpicId,
    pub depth: usize,
    pub title: String,
    pub mark: FilterEpicMark,
    /// Some child is listed under this row, so `z` can fold it.
    pub has_children: bool,
    /// The row's subtree is folded away.
    pub folded: bool,
}

/// The board-filter overlay's UI state. Reset each time the overlay opens; the
/// filters it edits live on [`FilterState`]. The Repos tab's cursor is
/// `InputState.repo_cursor`, shared with the repo pickers that also list repos.
#[derive(Debug, Clone, Default)]
pub struct FilterOverlayState {
    pub tab: FilterTab,
    pub epic_cursor: usize,
    pub package_cursor: usize,
    /// `d` on the Epics tab: list done epics too.
    pub show_done_epics: bool,
    /// `/` on the Epics tab: narrows the tree by title. The overlay's own, not
    /// the board search.
    pub epic_query: String,
    /// `z` on the Epics tab: epics whose subtree is unfolded. Every other
    /// epic starts folded. Ignored while a query stands.
    pub open_epics: std::collections::HashSet<EpicId>,
    /// The epic hide-list as it stood when the overlay opened
    /// (`board-layout.allium: RememberHidesAtOpen`).
    pub hidden_epics_at_open: std::collections::HashSet<EpicId>,
    /// Space was pressed on an epic row since the overlay opened
    /// (`board-layout.allium: SaveBoardFilterOnClose`).
    pub epic_hides_toggled: bool,
}

// ---------------------------------------------------------------------------
// SearchState — live title/id search over the task board
// ---------------------------------------------------------------------------

/// Task-search state: the query matches a task title (fuzzy subsequence) or a
/// task id (digit prefix, optional leading `#`). `query` empty = no filtering.
/// `saved` holds the query to restore if the user cancels the search bar with Esc.
#[derive(Debug, Clone, Default)]
pub struct SearchState {
    pub query: String,
    pub(in crate::tui) saved: Option<String>,
}

// ---------------------------------------------------------------------------
// BoardSelection — column + row selection state for a kanban view
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct BoardSelection {
    pub(in crate::tui) selected_column: usize,
    pub(in crate::tui) selected_row: [usize; TaskStatus::COLUMN_COUNT],
    pub(in crate::tui) on_select_all: bool,
    pub(in crate::tui) list_states: [ListState; TaskStatus::COLUMN_COUNT],
    pub(in crate::tui) anchor: Option<ColumnAnchor>,
}

impl BoardSelection {
    pub fn new() -> Self {
        Self {
            selected_column: 1,
            selected_row: [0; TaskStatus::COLUMN_COUNT],
            on_select_all: false,
            list_states: std::array::from_fn(|_| ListState::default()),
            anchor: None,
        }
    }

    pub fn new_for_board() -> Self {
        Self::new()
    }

    pub fn new_for_epic() -> Self {
        Self::new()
    }

    pub fn column(&self) -> usize {
        self.selected_column
    }

    /// Row cursor for the given navigation column (1–4; board-layout.allium).
    pub fn row(&self, col: usize) -> usize {
        match col {
            1..=4 => self.selected_row[col - 1],
            _ => 0,
        }
    }

    pub fn set_column(&mut self, col: usize) {
        self.selected_column = col;
    }

    pub fn set_row(&mut self, col: usize, row: usize) {
        if let 1..=4 = col {
            self.selected_row[col - 1] = row;
        }
    }

    /// Reset the cursor for `col` to the top row, clear the select-all
    /// toggle, and (for task columns) scroll that column's list back to the
    /// top. Used when the cursor enters a column and should never land on a
    /// row remembered from a prior visit.
    pub fn reset_to_top(&mut self, col: usize) {
        self.set_row(col, 0);
        self.on_select_all = false;
        if let 1..=4 = col {
            *self.list_states[col - 1].offset_mut() = 0;
        }
    }
}

impl Default for BoardSelection {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------------------
// ViewMode — board vs epic view with preserved selection state
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub enum ViewMode {
    Board(BoardSelection),
    Epic {
        epic_id: EpicId,
        selection: BoardSelection,
        /// The view to restore when exiting this epic.
        /// For a root epic entered from the board, this is `ViewMode::Board(...)`.
        /// For a nested sub-epic, this is `ViewMode::Epic { ... }` of the parent.
        parent: Box<ViewMode>,
    },
    /// A work package's view (`work-packages.allium: EnterPackage`): the
    /// board's columns holding the package's linked tasks and epics.
    Package {
        package_id: WorkPackageId,
        selection: BoardSelection,
        /// The view to restore on exit — always the main board, since package
        /// cards are drawn there only.
        parent: Box<ViewMode>,
    },
    TaskDetail {
        task_id: TaskId,
        scroll: u16,
        zoomed: bool,
        /// Scroll limit — updated by the renderer each frame from the actual wrapped line count.
        /// Do not treat this as authoritative input state; it is renderer-managed.
        max_scroll: u16,
        previous: Box<ViewMode>,
    },
}

impl ViewMode {
    pub(in crate::tui) fn selection(&self) -> &BoardSelection {
        match self {
            ViewMode::Board(sel) => sel,
            ViewMode::Epic { selection, .. } | ViewMode::Package { selection, .. } => selection,
            ViewMode::TaskDetail { previous, .. } => previous.selection(),
        }
    }

    pub(in crate::tui) fn selection_mut(&mut self) -> &mut BoardSelection {
        match self {
            ViewMode::Board(sel) => sel,
            ViewMode::Epic { selection, .. } | ViewMode::Package { selection, .. } => selection,
            ViewMode::TaskDetail { previous, .. } => previous.selection_mut(),
        }
    }
}

impl Default for ViewMode {
    fn default() -> Self {
        ViewMode::Board(BoardSelection::new_for_board())
    }
}

// ---------------------------------------------------------------------------
// BoardViewMode — the board-column-relevant subset of ViewMode
// ---------------------------------------------------------------------------

/// `ViewMode` narrowed to the two variants that carry board-column layout:
/// `Board` and `Epic`. Returned by `BoardView::effective_view_mode()`, which peels
/// away the `TaskDetail` overlay variant. Column-builder
/// callers match exhaustively on this with no `unreachable!` fallback.
pub(in crate::tui) enum BoardViewMode<'a> {
    Board(&'a BoardSelection),
    Epic {
        epic_id: EpicId,
        selection: &'a BoardSelection,
    },
    Package {
        package_id: WorkPackageId,
        selection: &'a BoardSelection,
    },
}

// ---------------------------------------------------------------------------
