//! The agent-tree pane's view state: the tree widget's cursor and manual
//! collapses, the open diffs, which section has focus, and the one-line notice
//! in the bottom border. Pure data plus the bookkeeping that keeps it coherent
//! across a rebuild; it runs no git and draws nothing.

use std::collections::{BTreeSet, HashSet};
use std::path::PathBuf;

use anyhow::Result;
use tui_tree_widget::TreeState;

use crate::agent_tree::changes::{BranchRead, ChangeSource};
use crate::agent_tree::model::{widget_id, TreeNode, TreeNodeKind};
use crate::agent_tree::render::agents::{AgentRow, AgentsSection, RowWindow};
use crate::agent_tree::render::commits::CommitsSection;
use crate::agent_tree::render::epic::EpicSection;

/// A one-line failure notice, tagged with which of its writers set it.
/// Rendered in the pane's bottom border, and while one is set the whole border
/// is drawn red — see `AgentTreeNoticeRedensBorder`.
///
/// The tag is what lets a recovering git query clear its own stale notice
/// without also wiping the answer to a keypress the user made half a second ago
/// (see [`RenderState::clear_git_notice`] and the spec's `NoticeSource`).
/// Modelled as a variant rather than a field beside the text because the two
/// are only ever meaningful together — which is exactly what the spec's
/// `notice_source: NoticeSource when error_notice != null` says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    Git(String),
    /// A diff pane that could not be opened. The direct answer to a keypress
    /// the user made moments ago, which is why a recovering git query must not
    /// clear it — see [`RenderState::clear_git_notice`].
    Diff(String),
    /// The board's task list could not be read for the agents section. The
    /// agents timer's own writer, like `Git` is the tree's: the next working
    /// read clears it (`RefreshAgentTreeAgentList`).
    AgentList(String),
    /// Another agent's window could not be selected. The answer to a keypress,
    /// like `Diff`, so no timer clears it (`AgentTreeAgentJumpFailureIsVisible`).
    AgentJump(String),
    /// The agent's commits could not be read for the commits section. The
    /// commits timer's own writer: the next working read clears it
    /// (`RefreshAgentTreeCommitList`, `AgentTreeCommitListFailureKeepsLastList`).
    CommitList(String),
    /// An epic pane could not ask tmux whether its orchestrator's session is
    /// still in the window. The session check's own writer: its next answer
    /// clears it (`epic-pane.allium: EpicPaneLeavesWithItsSession`).
    Session(String),
    /// The board refused an answer to a waiting item, or could not be asked.
    /// The answer to a keypress, like `Diff`, so no timer clears it
    /// (`epic-pane.allium: AnswerRefusedIsVisible`).
    Answer(String),
}

impl Notice {
    pub fn git(text: impl Into<String>) -> Self {
        Self::Git(text.into())
    }

    pub fn diff(text: impl Into<String>) -> Self {
        Self::Diff(text.into())
    }

    #[cfg(test)]
    pub fn agent_list(text: impl Into<String>) -> Self {
        Self::AgentList(text.into())
    }

    pub fn agent_jump(text: impl Into<String>) -> Self {
        Self::AgentJump(text.into())
    }

    #[cfg(test)]
    pub fn commit_list(text: impl Into<String>) -> Self {
        Self::CommitList(text.into())
    }

    pub fn text(&self) -> &str {
        match self {
            Self::Git(text)
            | Self::Diff(text)
            | Self::AgentList(text)
            | Self::AgentJump(text)
            | Self::Session(text)
            | Self::Answer(text)
            | Self::CommitList(text) => text,
        }
    }
}

/// Which of the pane's three sections the keys act on — the spec's
/// `AgentTreeFocus`. `s` flips between the browse view (tree and commits) and
/// the agents view (`SwitchAgentTreeView`); Tab moves between tree and commits
/// (`SwitchAgentTreeBrowseFocus`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Focus {
    #[default]
    Tree,
    Commits,
    Agents,
    /// An orchestrator's pane's Epic view (`epic-pane.allium`), its browse
    /// view in place of the tree and commits.
    Epic,
    /// An orchestrator's pane's Decisions view (`epic-pane.allium`).
    Decisions,
    /// The board orchestrator's pane's Agents view (`epic-pane.allium:
    /// BoardPane`).
    Board,
}

/// Which change the tree and the diff pane show — the spec's
/// `AgentTreeSource`, chosen in the commits section.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Source {
    /// Everything since the fork point, the working tree included.
    #[default]
    Branch,
    Unstaged,
    /// One listed commit, by its full id.
    Commit(String),
}

/// Independent of the one-shot notice, which a keypress can dismiss.
#[derive(Default)]
enum BoardRead {
    #[default]
    Initial,
    Unavailable,
    Current,
    Stale,
}

/// Tree-widget navigation/expansion state, plus the set of directories the
/// user has collapsed by hand.
///
/// `sync_expansion` opens every directory holding a change EXCEPT the ones in
/// that set, on every rebuild. Both halves of `RefreshAgentTree`'s expansion
/// rule fall out of it: a directory that appears is expanded, and a manual
/// collapse is never overwritten.
///
/// Recording what the user CLOSED, rather than what has already been opened
/// once, is what makes it survive a row being renamed. A chain-merged
/// directory's row is renamed whenever a sibling change merges or unmerges the
/// chain, and the two failure modes are mirror images: remember the opens by
/// row identity and a renamed row springs back open after a manual collapse;
/// remember them by path and a renamed row the user never touched comes back
/// COLLAPSED, hiding a badge. Only "did the user close this path" answers both.
pub struct RenderState {
    pub tree_state: TreeState<String>,
    /// Directories the user has collapsed by hand, keyed by the node's relative
    /// PATH rather than by the chain of widget identifiers — see the struct
    /// doc for why the path is the stable key.
    ///
    /// Written from the widget's own open set, diffed across each key press
    /// ([`RenderState::absorb_manual_expansion`]), because three separate keys
    /// move expansion and two of them are cursor motions as well: only the
    /// widget knows which of the two a press turned out to be.
    user_collapsed: HashSet<PathBuf>,
    /// A one-line failure notice, rendered in the pane's bottom border and
    /// cleared by the next key press. Two things set it: a failed git query
    /// and a failed diff-pane split. While it is set the border is drawn red —
    /// see `AgentTreeNoticeRedensBorder` in docs/specs/agent-tree.allium.
    pub notice: Option<Notice>,
    board_read: BoardRead,
    /// Which file's diff the user has opened, as a path relative to the pane
    /// root. Never more than one (`OneOpenFileAtATime` in
    /// docs/specs/agent-tree.allium): opening a file replaces the open one.
    /// It stays a set because the diff pane reads the open set as a list.
    ///
    /// The only state here the user builds up rather than git supplying:
    /// everything else the pane shows is re-derived from a git query every
    /// tick.
    ///
    /// It holds PATHS, not nodes, so it survives a refresh that rebuilds every
    /// node. A path whose file git stops reporting simply stops matching
    /// anything; it is not pruned, because the agent may change the file again
    /// and the user did not ask for it to be closed. See
    /// `OpenDiffPathsMaySurviveTheirFiles` in docs/specs/agent-tree.allium.
    pub(super) open_diffs: BTreeSet<PathBuf>,
    /// The first half of a chord (`g` of `gg`) waiting for its second key.
    /// Unlike the board's chord this one carries no deadline, so there is no
    /// timestamp beside it — see `AgentTreeGgChordNeverExpires` in
    /// docs/specs/agent-tree.allium for why a clock would buy nothing here.
    pub(super) pending_chord: Option<char>,
    /// The keybinding table the pane looks keys up in and builds its section
    /// titles from: the table this process loaded (`PanesLoadTheirOwnTable`
    /// in docs/specs/keybindings.allium). Tests install a remapped copy to
    /// show that a row alone decides what its keys do.
    pub(super) key_table: &'static [crate::keybindings::KeyBinding],
    /// Rows the tree had to draw into at the last render — the pane's height
    /// less its two borders. Recorded by [`render`](crate::agent_tree::render::render) because the half-page
    /// motions are defined against the *visible* height, which only the
    /// renderer knows, and `handle_key` never sees a `Rect`.
    pub(super) viewport_rows: usize,
    /// Which section the keys act on. Starts on the agents view.
    pub focus: Focus,
    /// The browse section that had focus when the user flipped to the agents
    /// view — where `s` flips back to. Always `Tree` or `Commits`.
    pub browse_focus: Focus,
    /// The agents section beneath the tree, with its own cursor.
    pub agents: AgentsSection,
    /// The commits section between the tree and the agents section, with its
    /// own cursor.
    pub commits: CommitsSection,
    /// An orchestrator's pane's Epic view, with its own cursor. Empty and
    /// never shown in a task's pane.
    pub epic: EpicSection,
    /// An orchestrator's pane's Decisions view, as `epic` is.
    pub decisions: crate::agent_tree::render::decisions::DecisionsSection,
    /// The board orchestrator's pane's Agents view, as `epic` is.
    pub board: crate::agent_tree::render::board::BoardSection,
    /// Whether the view has been chosen, by an orchestrator pane's first
    /// successful read or by the switch key (`epic-pane.allium`: E9).
    pub focus_chosen: bool,
    /// Which change the tree and the diff pane show.
    pub source: Source,
    /// The fork point the last working commits read resolved, the whole
    /// branch's baseline; `None` until one has.
    pub fork_point: Option<String>,
    /// Keypress usage events for presses that took effect, waiting for the
    /// loop to write them through the pane's store connection.
    pub usage: Vec<crate::models::UsageEvent>,
    /// The detached agent the board accepted a resume for, waiting for its
    /// window — the spec's `pane.pending_jump`. The list read that shows it
    /// attached jumps there; the cursor leaving its row, or the task leaving
    /// the list, drops it (`ForgetPendingResumeJump`).
    pub pending_jump: Option<crate::models::TaskId>,
    /// List reads that showed `pending_jump`'s row still detached; the wait
    /// ends at [`RESUME_JUMP_MAX_READS`] (`ResumeJumpWaitEnds`).
    pending_jump_reads: u32,
    /// The source last written where the diff pane reads it; `None` until a
    /// write lands. While it differs from [`Self::change_source`] the
    /// refresh tick writes again.
    pub(super) published_source: Option<ChangeSource>,
    /// The open set as last written where the diff pane reads it; `None`
    /// until a write lands. The tick rewrites it while it differs from
    /// `open_diffs` (`AgentTreeDiffPaneFailureIsVisible`).
    pub(super) published_open: Option<Vec<PathBuf>>,
    /// The notice text of a failed open-set write, cleared with the notice
    /// when a later write lands.
    pub(super) open_publish_failure: Option<String>,
    /// The notice text of the last failed write of the source, so the retry
    /// that lands can clear that notice and no other.
    pub(super) publish_failure: Option<String>,
}

/// How many list reads a resumed agent may stay detached before the pane stops
/// waiting for its window: about half a minute at the agents timer's one-second
/// pace. Counted in reads rather than read off a clock, so the deadline needs no
/// wall-clock time to test (`ResumeJumpWaitEnds` in docs/specs/agent-tree.allium).
pub const RESUME_JUMP_MAX_READS: u32 = 30;

impl RenderState {
    /// An orchestrator's pane's view on its first read (E13): Decisions when
    /// something waits for the operator, else `otherwise`. Later reads and
    /// a view the operator chose leave the focus alone.
    pub(crate) fn choose_first_focus(&mut self, waiting: bool, otherwise: Focus) {
        if !self.focus_chosen {
            self.focus_chosen = true;
            self.focus = if waiting { Focus::Decisions } else { otherwise };
        }
    }

    /// A fresh state that looks keys up in `key_table`.
    pub fn new(key_table: &'static [crate::keybindings::KeyBinding]) -> Self {
        Self {
            tree_state: TreeState::default(),
            user_collapsed: HashSet::new(),
            notice: None,
            board_read: BoardRead::Initial,
            open_diffs: BTreeSet::new(),
            pending_chord: None,
            key_table,
            viewport_rows: 0,
            focus: Focus::Agents,
            browse_focus: Focus::Tree,
            agents: AgentsSection::new(),
            commits: CommitsSection::new(),
            epic: EpicSection::default(),
            decisions: Default::default(),
            board: Default::default(),
            focus_chosen: false,
            source: Source::Branch,
            fork_point: None,
            usage: Vec::new(),
            pending_jump: None,
            pending_jump_reads: 0,
            published_source: None,
            published_open: None,
            open_publish_failure: None,
            publish_failure: None,
        }
    }

    /// How far `Ctrl-D`/`Ctrl-U` move: half the last-rendered visible height,
    /// floored at one row. A pane too short to show two rows would otherwise
    /// halve to zero and turn both motions into no-ops, which reads as a
    /// broken key rather than a small pane.
    pub(super) fn half_page(&self) -> usize {
        crate::list_cursor::half_page(self.viewport_rows)
    }

    /// The path whose diff is open, if any — a set of at most one.
    pub fn open_diffs(&self) -> &BTreeSet<PathBuf> {
        &self.open_diffs
    }

    #[cfg(test)]
    pub fn is_diff_open(&self, path: &std::path::Path) -> bool {
        self.open_diffs.contains(path)
    }

    /// Close `path`'s diff if it is the open one; otherwise open it in place
    /// of whatever was open (`OpenAgentTreeFileDiff`, `CloseAgentTreeFileDiff`).
    pub(super) fn toggle_diff(&mut self, path: PathBuf) {
        let was_open = self.open_diffs.contains(&path);
        self.open_diffs.clear();
        if !was_open {
            self.open_diffs.insert(path);
        }
    }

    /// Clear a notice left by a failed session check, leaving the others.
    pub(crate) fn clear_session_notice(&mut self) {
        if matches!(self.notice, Some(Notice::Session(_))) {
            self.notice = None;
        }
    }

    /// Clear a notice left by a failed git query, leaving a diff-open notice
    /// alone. Called after every SUCCESSFUL query: a working git retracts its
    /// own complaint, but must not swallow the answer to a keypress the user
    /// made moments ago (`RefreshAgentTree`'s clearing expression).
    pub(super) fn clear_git_notice(&mut self) {
        if matches!(self.notice, Some(Notice::Git(_))) {
            self.notice = None;
        }
    }

    pub(super) fn record_board_read(&mut self, success: bool) {
        self.board_read = match (&self.board_read, success) {
            (_, true) => BoardRead::Current,
            (BoardRead::Initial | BoardRead::Unavailable, false) => BoardRead::Unavailable,
            (_, false) => BoardRead::Stale,
        };
    }

    pub(super) fn board_notice(&self) -> Option<String> {
        let notice = self.notice.as_ref().map(Notice::text);
        let label = match self.board_read {
            BoardRead::Stale => "STALE",
            BoardRead::Unavailable => "Board unavailable",
            _ => return notice.map(str::to_owned),
        };
        Some(match notice {
            Some(reason) => format!("{label} · {reason}"),
            None => label.to_owned(),
        })
    }

    /// Take one read of the board's agent list, its hidden count with it. A
    /// failed read keeps the last count with the last rows.
    pub fn adopt_agent_read(
        &mut self,
        read: Result<crate::agent_tree::render::agents::AgentList, String>,
    ) -> Option<crate::models::TmuxWindow> {
        if let Ok(list) = &read {
            self.agents.set_hidden(list.hidden, list.hidden_detached);
            self.agents
                .set_hide_list_unreadable(list.hide_list_unreadable);
        }
        self.adopt_agent_list(read.map(|list| list.rows))
    }

    /// Take one read of the board's task list. A working read replaces the
    /// rows and clears the agents timer's own stale notice, nothing else; a
    /// failed one keeps the last rows and says why — the spec's
    /// `RefreshAgentTreeAgentList` and `AgentTreeAgentListFailureKeepsLastList`.
    ///
    /// Returns the window to jump to when this read shows the agent a resume
    /// is waiting on attached (`RefreshAgentTreeAgentList`'s pending jump).
    pub fn adopt_agent_list(
        &mut self,
        read: Result<Vec<AgentRow>, String>,
    ) -> Option<crate::models::TmuxWindow> {
        self.record_board_read(read.is_ok());
        match read {
            Ok(rows) => {
                self.agents.set_rows(rows);
                if matches!(self.notice, Some(Notice::AgentList(_))) {
                    self.notice = None;
                }
                let waiting = self.pending_jump?;
                // Judged against every listed agent, not the shown rows: the
                // agents filter hiding a detached row is not the task leaving.
                match self.agents.listed().iter().find(|row| row.id == waiting) {
                    // Still detached: keep waiting, for a bounded time. A launch
                    // can fail on the board after it accepted the request.
                    Some(row) if row.window == RowWindow::Absent => {
                        self.pending_jump_reads += 1;
                        if self.pending_jump_reads >= RESUME_JUMP_MAX_READS {
                            self.pending_jump = None;
                            self.notice = Some(Notice::agent_jump(format!(
                                "{} did not start after a resume; \
                                 press Space to try again",
                                row.label()
                            )));
                        }
                        None
                    }
                    // Attached now: jump, once. Gone: stop waiting.
                    row => {
                        let window = match row.map(|row| &row.window) {
                            Some(RowWindow::Live(window)) => Some(window.clone()),
                            _ => None,
                        };
                        self.pending_jump = None;
                        window
                    }
                }
            }
            Err(reason) => {
                self.notice = Some(Notice::AgentList(reason));
                None
            }
        }
    }

    /// Take the board's answer to a resume request for `task`
    /// (`AgentTreeResumeAccepted`, `AgentTreeResumeRefusedIsVisible`). `Err`
    /// is a board that could not be reached, shown like a refusal.
    pub fn adopt_resume_answer(
        &mut self,
        task: crate::models::TaskId,
        answer: Result<crate::hooks::wire::PaneResumeAnswer, String>,
    ) {
        use crate::hooks::wire::PaneResumeAnswer;
        match answer {
            // AgentTreeResumeAccepted: only while the cursor is still on the
            // row, since the answer can arrive after the user moved on — or
            // while the agents filter hides a row that is still listed.
            Ok(PaneResumeAnswer::Accepted) => {
                let on_row = self.focused_list().1 == Some(task);
                let listed = self.agents.listed().iter().any(|row| row.id == task);
                let shown = self.agents.rows().iter().any(|row| row.id == task);
                self.pending_jump = (on_row || (listed && !shown)).then_some(task);
                self.pending_jump_reads = 0;
            }
            Ok(PaneResumeAnswer::Refused { reason }) | Err(reason) => {
                self.notice = Some(Notice::AgentJump(reason));
            }
        }
    }

    /// The shown rows' tasks and the selected task of the focused list: the
    /// Epic view's when it has focus, the agents section's otherwise.
    fn focused_list(&self) -> (Vec<crate::models::TaskId>, Option<crate::models::TaskId>) {
        if self.focus == Focus::Epic {
            (
                self.epic.rows().iter().map(|row| row.id).collect(),
                self.epic.selected().map(|row| row.id),
            )
        } else {
            (
                self.agents
                    .rows()
                    .iter()
                    .filter_map(|row| row.id.task())
                    .collect(),
                self.agents.selected().and_then(|row| row.id.task()),
            )
        }
    }

    /// `ForgetPendingResumeJump`: the focused list's cursor is off the row a
    /// resume is waiting on, so the user stopped waiting. Only off a row the
    /// list shows: while the agents filter hides it, the cursor cannot be on
    /// it and the wait stands.
    pub fn forget_pending_jump_if_moved(&mut self) {
        let Some(waiting) = self.pending_jump else {
            return;
        };
        let (shown, selected) = self.focused_list();
        if shown.contains(&waiting) && selected != Some(waiting) {
            self.pending_jump = None;
        }
    }

    /// Take one read of the agent's commits — the spec's
    /// `RefreshAgentTreeCommitList` and `AgentTreeCommitListFailureKeepsLastList`.
    pub fn adopt_commit_list(&mut self, read: Result<BranchRead, String>) {
        match read {
            Ok(BranchRead {
                fork_point,
                commits,
            }) => {
                // Kept by id: a new commit above the selection leaves it on
                // the same commit, and one the branch no longer holds falls
                // back to the whole branch, silently.
                if let Source::Commit(id) = &self.source {
                    if !commits.iter().any(|c| &c.id == id) {
                        self.source = Source::Branch;
                    }
                }
                self.fork_point = Some(fork_point);
                self.commits.set_commits(commits);
                if matches!(self.notice, Some(Notice::CommitList(_))) {
                    self.notice = None;
                }
            }
            Err(reason) => self.notice = Some(Notice::CommitList(reason)),
        }
    }

    /// The selection resolved to the comparison git is asked for, and the
    /// form the tree publishes to the diff pane.
    pub fn change_source(&self) -> ChangeSource {
        match &self.source {
            Source::Branch => ChangeSource::Branch {
                fork_point: self.fork_point.clone(),
            },
            Source::Unstaged => ChangeSource::Unstaged,
            Source::Commit(id) => ChangeSource::Commit { id: id.clone() },
        }
    }

    /// `TreeCursorIsAlwaysOnARow`: a cursor follows its row's path through a
    /// rebuild, and one with no row the user can see there moves to the first
    /// row; an empty tree has none.
    pub fn keep_cursor_on_a_row(&mut self, root: &TreeNode) {
        let selected = self.tree_state.selected().to_vec();
        if self.is_visible_row(root, &selected) {
            return;
        }
        let path: Vec<&str> = selected
            .iter()
            .flat_map(|id| id.split('/'))
            .filter(|segment| !segment.is_empty())
            .collect();
        let target = root
            .row_at_path(&path, selected.last().map_or("", String::as_str))
            .filter(|ids| self.is_visible_row(root, ids))
            .or_else(|| {
                root.children
                    .first()
                    .map(|row| vec![widget_id(&root.children, row)])
            })
            .unwrap_or_default();
        self.tree_state.select(target);
    }

    /// Whether `ids` names a row of `root` with every directory above it open.
    fn is_visible_row(&self, root: &TreeNode, ids: &[String]) -> bool {
        let opened = self.tree_state.opened();
        !ids.is_empty()
            && root.node_at(ids).is_some()
            && (1..ids.len()).all(|depth| opened.contains(&ids[..depth].to_vec()))
    }

    /// Open every directory holding a change, except the ones the user has
    /// collapsed by hand — see the struct doc comment.
    ///
    /// Idempotent, and run on every rebuild rather than once per directory: the
    /// answer is a function of `user_collapsed` and the tree, so re-deriving it
    /// cannot drift from either.
    pub fn sync_expansion(&mut self, root: &TreeNode) {
        let mut represented = HashSet::new();
        self.sync_expansion_at(&root.children, &mut Vec::new(), &mut represented);
        // A path no row stands for any more cannot be collapsed, and forgetting
        // it is deliberate: the agent reverts its last edit under `src/`, the
        // row goes, and if it later edits there again that is news — the row
        // must open rather than come back closed from a collapse the user made
        // about a different state of the worktree.
        //
        // "Stands for", not "is the exact path of": a merged row stands for
        // every link it absorbed, so collapsing `a` and then watching `a` be
        // absorbed into `a/b` keeps the collapse rather than dropping it.
        self.user_collapsed
            .retain(|path| represented.contains(path));
    }

    /// Every directory path one row stands for: its own, and each intermediate
    /// one a chain-merged row absorbed. The row `a/b/c` stands for `a`, `a/b`
    /// and `a/b/c`, because collapsing it hides exactly what collapsing any of
    /// the three used to hide.
    ///
    /// Returned innermost-last, so the final entry is the row's own path.
    ///
    /// Takes the row's WIDGET KEY, which is how both callers already identify a
    /// row — `sync_expansion_at` accumulates it and a key press reads it off
    /// the selection. Its last element is the row's own name and the elements
    /// before it join to its parent's path, so no separate parent has to be
    /// threaded anywhere.
    ///
    /// Its ANCESTORS' paths are deliberately excluded: a row can only be
    /// pressed while it is visible, so a collapse on an ancestor is not
    /// something a press on this row could have meant to clear.
    fn represented_paths(key: &[String]) -> Vec<PathBuf> {
        let Some((name, ancestors)) = key.split_last() else {
            return Vec::new();
        };
        let mut prefix: PathBuf = ancestors.iter().collect();
        name.split('/')
            .map(|segment| {
                prefix.push(segment);
                prefix.clone()
            })
            .collect()
    }

    /// Fold whatever the last key press did to the widget's open set into
    /// [`RenderState::user_collapsed`], translated from widget identifiers to
    /// relative paths.
    ///
    /// Read as a diff rather than recorded key by key because the widget
    /// decides what a press meant: `h` collapses a directory OR steps out to
    /// the parent, and Space dispatches on the selected node's kind. The
    /// before/after difference is the only place that knows which happened.
    pub(super) fn absorb_manual_expansion(&mut self, before: &HashSet<Vec<String>>) {
        let after = self.tree_state.opened();
        if before == after {
            return;
        }
        // Collected before either loop mutates `user_collapsed`, which ends the
        // borrow of `after`.
        //
        // The two sides are deliberately asymmetric. A CLOSE records the row's
        // own path only: the user closed this row, and if the chain later
        // unmerges, the outer link has gained something of its own worth
        // seeing, so only the inner one stays closed. An OPEN clears every path
        // the row stands for, because a collapse recorded on a link this row
        // absorbed is exactly what would hide it again — and an explicit open
        // must not be weaker than an explicit close.
        let closed: Vec<PathBuf> = before
            .difference(after)
            .map(|key| key.iter().collect())
            .collect();
        let opened: Vec<PathBuf> = after
            .difference(before)
            .flat_map(|key| Self::represented_paths(key))
            .collect();
        for path in closed {
            self.user_collapsed.insert(path);
        }
        for path in opened {
            self.user_collapsed.remove(&path);
        }
    }

    /// `path` doubles as the widget's open-set key: it looks a node up by
    /// the chain of its ancestors' identifiers, and `node_to_item` identifies
    /// each node by its own `name`, so the two coincide — merged names
    /// included, since the widget only requires sibling uniqueness.
    fn sync_expansion_at(
        &mut self,
        children: &[TreeNode],
        path: &mut Vec<String>,
        represented: &mut HashSet<PathBuf>,
    ) {
        for child in children {
            if child.kind != TreeNodeKind::Directory {
                continue;
            }
            path.push(widget_id(children, child));
            // `path` is the widget's key, and joining its elements gives the
            // row's relative path — which is the stable key, see
            // `user_collapsed`. A merged name contributes several components,
            // so the keys `["a/b"]` and `["a", "b"]` both name the path `a/b`.
            let stands_for = Self::represented_paths(path);
            let closed = stands_for
                .iter()
                .any(|candidate| self.user_collapsed.contains(candidate));
            if child.expanded && !closed {
                self.tree_state.open(path.clone());
            }
            represented.extend(stands_for);
            self.sync_expansion_at(&child.children, path, represented);
            path.pop();
        }
    }
}

#[cfg(test)]
impl Default for RenderState {
    fn default() -> Self {
        Self::new(crate::keybindings::KEY_BINDINGS)
    }
}
