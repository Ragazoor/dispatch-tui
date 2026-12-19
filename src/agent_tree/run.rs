//! `dispatch agent-tree <task_id>`'s loop — a small, standalone ratatui loop
//! that renders one task's changed-file tree (see `docs/specs/agent-tree.allium`'s
//! `AgentTreeCompanionPane` surface and `RefreshAgentTree` rule).
//!
//! Deliberately NOT part of the board TUI's `App`/message loop: this runs as its
//! own process in a tmux companion pane. This module owns the polling loop:
//! the tree's refresh, the background pollers for the commits and agents
//! sections, and keeping the diff pane below in step with the open set.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::Result;
use crossterm::event::{self, Event, KeyEventKind};
use ratatui::backend::Backend;
use ratatui::Terminal;

use crate::agent_tree::changes::{git_branch_commits, git_changes, BranchRead};
use crate::agent_tree::keys::{handle_key, KeyAction};
use crate::agent_tree::model::{build_tree, TreeNode};
use crate::agent_tree::pane::RefreshSchedule;
use crate::agent_tree::render::agents::{AgentList, AgentRow, AgentRowId, RowWindow};
use crate::agent_tree::render::render_pane;
use crate::agent_tree::state::{Notice, RenderState};
use crate::models::{TaskId, TmuxWindow};
use crate::process::{ProcessRunner, RealProcessRunner};

/// Redraw cadence — see `docs/specs/agent-tree.allium`'s
/// `config.agent_tree_refresh_interval`. Doubles as the crossterm event
/// poll timeout, so a key press and a plain timer tick share one wait.
pub(crate) const REFRESH_INTERVAL: Duration = Duration::from_secs(1);

/// The section's re-read cadence — `config.agent_tree_commits_refresh_interval`.
pub(crate) const COMMITS_REFRESH_INTERVAL: Duration = Duration::from_secs(1);

/// Select `window`, reporting a failure in the pane's notice — the spec's
/// `JumpToAgentWindow` and `AgentTreeAgentJumpFailureIsVisible`. The commonest
/// failure is a window that closed since the list was last read.
pub(crate) fn jump_to_agent(
    window: &TmuxWindow,
    state: &mut RenderState,
    runner: &dyn ProcessRunner,
) {
    if let Err(e) = crate::tmux::select_window(window, runner) {
        tracing::warn!(window = window.as_str(), error = %format!("{e:#}"), "agent-tree: jump failed");
        state.notice = Some(Notice::agent_jump(format!("{e:#}")));
    }
}

/// Everything the loop needs to keep the diff pane in step with the open set:
/// the worktree both panes read, and which database and task the pane below
/// should open.
///
/// Bundled because they travel together and none means anything without the
/// others — `root` alone cannot name the pane's task, and the task id alone
/// cannot say which database holds it.
pub(crate) struct DiffPaneContext<'a> {
    pub root: &'a Path,
    pub data_dir: &'a Path,
    pub task_id: TaskId,
    /// The tree's own pane, from `$TMUX_PANE` at start; `None` outside tmux.
    pub my_pane: Option<crate::models::PaneId>,
    /// The window that pane is in, read at start: the teardown looks the diff
    /// pane up through it, since tmux may have killed the tree's pane by then.
    pub my_window: Option<TmuxWindow>,
    /// The table the pane loaded from `data_dir` (keybindings.allium:
    /// PanesLoadTheirOwnTable): its keys, section titles and hints.
    pub key_table: &'static [crate::keybindings::KeyBinding],
}

/// Publish the open set and make the panes agree with it.
///
/// Both halves report through the pane's own notice, because both are the
/// direct answer to a keypress the user just made. The renderer keeps running
/// either way: a diff pane that will not open must not take the tree with it
/// (docs/specs/agent-tree.allium: `AgentTreeDiffPaneFailureIsVisible`).
///
/// The open set is left ALONE by a failure here. The user asked for a file to
/// be open and it is open; what failed is showing it, and the next toggle
/// retries rather than making them open it again.
fn publish_open_set(
    context: &DiffPaneContext<'_>,
    state: &mut RenderState,
    runner: &dyn ProcessRunner,
) {
    record_open_set(context.root, state);

    let Some(my_pane) = &context.my_pane else {
        state.notice = Some(Notice::diff(crate::agent_tree::diff_pane::NOT_IN_TMUX));
        return;
    };

    if let Err(e) = crate::agent_tree::diff_pane::reconcile_diff_pane(
        my_pane,
        context.data_dir,
        context.task_id,
        context.root,
        !state.open_diffs.is_empty(),
        runner,
    ) {
        tracing::warn!(error = %format!("{e:#}"), "failed to reconcile the diff pane");
        state.notice = Some(Notice::diff(format!("{e:#}")));
    }
}

/// Write the open set where the diff pane reads it, showing a failure in the
/// notice. The tick retries a write that did not land
/// ([`republish_stale_open_set`]).
fn record_open_set(root: &Path, state: &mut RenderState) {
    let open = state.open_diffs().iter().cloned().collect();
    if let Err(failure) = write_open_set_now(root, open, state) {
        tracing::warn!(root = %root.display(), error = %failure, "failed to record the open set");
        state.notice = Some(Notice::diff(failure.clone()));
        state.open_publish_failure = Some(failure);
    }
}

/// The refresh tick's retry of an open-set write that did not land. A
/// repeat failure is already on screen, so only a first one is shown.
pub(crate) fn republish_stale_open_set(root: &Path, state: &mut RenderState) {
    let open: Vec<PathBuf> = state.open_diffs().iter().cloned().collect();
    if state.published_open.as_ref() == Some(&open) {
        return;
    }
    if state.open_publish_failure.is_none() {
        record_open_set(root, state);
    } else if let Err(failure) = write_open_set_now(root, open, state) {
        tracing::debug!(root = %root.display(), error = %failure, "open set still not recorded");
    }
}

fn write_open_set_now(
    root: &Path,
    open: Vec<PathBuf>,
    state: &mut RenderState,
) -> Result<(), String> {
    crate::agent_tree::open_set::write_open_set(&root.to_string_lossy(), &open)
        .map_err(|e| format!("{e:#}"))?;
    state.published_open = Some(open);
    if let Some(failure) = state.open_publish_failure.take() {
        if state.notice == Some(Notice::diff(failure)) {
            state.notice = None;
        }
    }
    Ok(())
}

/// `v`: show one file in the user's editor in the lower pane, in place of
/// whatever it showed (`OpenAgentTreeFileInEditor`). Once the editor is up no
/// diff is showing, so the open set is emptied and published; the pane is now
/// marked as the editor, which an empty set leaves running. Returns whether the
/// editor is up.
fn open_in_editor(
    context: &DiffPaneContext<'_>,
    relative: &Path,
    state: &mut RenderState,
    runner: &dyn ProcessRunner,
) -> bool {
    let Some(my_pane) = &context.my_pane else {
        state.notice = Some(Notice::diff(crate::agent_tree::diff_pane::NOT_IN_TMUX));
        return false;
    };
    if let Err(e) = crate::agent_tree::diff_pane::show_in_editor(
        my_pane,
        context.root,
        relative,
        &crate::editor::editor_from_env(),
        crate::keybindings::hint_key(
            context.key_table,
            crate::keybindings::KeyNamespace::AgentTreeTree,
            Some(crate::keybindings::KeyContext::OnFile),
            "toggle_diff",
            "Space",
        ),
        runner,
    ) {
        tracing::warn!(error = %format!("{e:#}"), "failed to open the editor pane");
        state.notice = Some(Notice::diff(format!("{e:#}")));
        return false;
    }
    record_editor_took_over(context, state);
    true
}

/// Once the editor is up no diff is showing, so the open set is emptied and
/// written — but NOT reconciled. Emptying the set this way is not an
/// `AgentTreeDiffOpenSetChanged`: reconciling would take the close path, and a
/// pane whose content mark failed to stick reads as a diff and would be killed
/// with the editor in it (`OpenAgentTreeFileInEditor`).
pub(crate) fn record_editor_took_over(context: &DiffPaneContext<'_>, state: &mut RenderState) {
    if state.open_diffs.is_empty() {
        return;
    }
    state.open_diffs.clear();
    record_open_set(context.root, state);
}

/// Leave nothing behind on the way out: empty the open set, which retires the
/// diff pane with it. An editor pane is left running: it may hold unsaved
/// edits (`EditorPaneOutlivesItsTree`).
///
/// A diff pane outliving its tree is orphaned — nothing drives its open set,
/// nothing refreshes it, and the toggle that would bring the tree back does not
/// act on it. See `KillAgentTreeDiffPaneWithItsTree` in
/// docs/specs/agent-tree.allium.
///
/// Whatever notice this leaves behind goes unread, which is correct: the
/// renderer is already leaving and there is nowhere left to show one.
pub(crate) fn tear_down_diff_pane(
    context: &DiffPaneContext<'_>,
    state: &mut RenderState,
    runner: &dyn ProcessRunner,
    editor_took_over: bool,
) {
    // The editor took the pane over and the open set is already empty and
    // written. The close path reads the pane's content mark, and a mark that
    // failed to stick reads as a diff: it would kill the editor.
    if editor_took_over {
        return;
    }
    state.open_diffs.clear();
    retire_diff_pane(
        &context.root.to_string_lossy(),
        teardown_target(context),
        context.my_pane.as_ref(),
        runner,
    );
}

/// Retire this tree's diff pane in `target` and empty the recorded open set,
/// unless another tree has since taken the pane over: the one teardown both
/// ways out share, the loop's and a signal's. Failures are only logged: the
/// renderer is leaving and has nowhere to show them.
fn retire_diff_pane(
    root: &str,
    target: Option<&str>,
    tree: Option<&crate::models::PaneId>,
    runner: &dyn ProcessRunner,
) {
    let still_ours = match (target, tree) {
        (Some(target), Some(tree)) => close_diff_pane_logged(target, tree, runner),
        _ => true,
    };
    if !still_ours {
        return;
    }
    if let Err(e) = crate::agent_tree::open_set::write_open_set(root, &[]) {
        tracing::warn!(root, error = %format!("{e:#}"), "failed to record the emptied open set");
    }
}

/// Where the teardown looks for the diff pane: the window read at start, so
/// the lookup still works once tmux has killed the tree's own pane; else that
/// pane.
fn teardown_target<'a>(context: &'a DiffPaneContext<'_>) -> Option<&'a str> {
    match (&context.my_window, &context.my_pane) {
        (Some(window), _) => Some(window.as_str()),
        (None, Some(pane)) => Some(pane.as_str()),
        (None, None) => None,
    }
}

/// [`crate::agent_tree::diff_pane::close_diff_pane`], logging a failure and
/// counting it as a window still this tree's to tidy.
fn close_diff_pane_logged(
    target: &str,
    tree: &crate::models::PaneId,
    runner: &dyn ProcessRunner,
) -> bool {
    match crate::agent_tree::diff_pane::close_diff_pane(target, tree, runner) {
        Ok(still_ours) => still_ours,
        Err(e) => {
            // DEBUG: the commonest way here is the whole window closing, which
            // takes the diff pane with it and leaves nothing to look up.
            tracing::debug!(target, error = %format!("{e:#}"), "could not retire the diff pane");
            true
        }
    }
}

/// Runs [`tear_down_diff_pane`] when dropped, so a loop that leaves through a
/// `?` cannot orphan the diff pane (a signal has its own path,
/// [`tear_down_on_signal`]). Its state is a fresh one: nothing is open,
/// and the notice it might set goes unread.
struct DiffPaneTeardown<'a> {
    context: &'a DiffPaneContext<'a>,
    runner: &'a dyn ProcessRunner,
    /// Set while the lower pane runs the editor; cleared when a diff opens.
    editor_took_over: &'a std::sync::atomic::AtomicBool,
}

impl Drop for DiffPaneTeardown<'_> {
    fn drop(&mut self) {
        tear_down_diff_pane(
            self.context,
            &mut RenderState::new(self.context.key_table),
            self.runner,
            self.editor_took_over
                .load(std::sync::atomic::Ordering::Relaxed),
        );
    }
}

/// The loop's answer to [`KeyAction::SourceChanged`]: the tree switches now
/// and starts from nothing — the old source's tree is never drawn under the
/// new source's name — and the selection is published where the diff pane
/// reads it (`SelectAgentTreeSource`, `AgentTreeSourceIsOneSelection`).
pub(crate) fn adopt_selected_source(root: &Path, tree: &mut TreeNode, state: &mut RenderState) {
    *tree = build_tree(root, &[]);
    state.keep_cursor_on_a_row(tree);
    publish_selected_source(root, state);
}

/// Record the selection, resolved to its baseline, where the diff pane reads
/// it. A failure shows in the notice like a failed diff-pane split.
fn publish_selected_source(root: &Path, state: &mut RenderState) {
    if let Err(failure) = write_selected_source(root, state) {
        tracing::warn!(root = %root.display(), error = %failure, "failed to record the selected source");
        state.notice = Some(Notice::diff(failure.clone()));
        state.publish_failure = Some(failure);
    }
}

/// The refresh tick's retry of a write that did not land
/// (`AgentTreeSourceIsOneSelection`). A repeat failure is already on
/// screen, so it is not logged or shown again; a write that lands clears the
/// failure's notice.
pub(crate) fn republish_stale_source(root: &Path, state: &mut RenderState) {
    if state.published_source.as_ref() == Some(&state.change_source()) {
        return;
    }
    if state.publish_failure.is_none() {
        publish_selected_source(root, state);
    } else if let Err(failure) = write_selected_source(root, state) {
        tracing::debug!(root = %root.display(), error = %failure, "selected source still not recorded");
    }
}

fn write_selected_source(root: &Path, state: &mut RenderState) -> Result<(), String> {
    let source = state.change_source();
    crate::agent_tree::open_set::write_selected_source(&root.to_string_lossy(), &source)
        .map_err(|e| format!("{e:#}"))?;
    state.published_source = Some(source);
    if let Some(failure) = state.publish_failure.take() {
        if state.notice == Some(Notice::diff(failure)) {
            state.notice = None;
        }
    }
    Ok(())
}

/// Take a freshly built tree as the one on screen, re-syncing expansion only
/// when it actually differs.
///
/// Compared as TREES, not as change lists: the tree is what the user sees, so
/// it is the thing whose sameness matters — and two change lists that differ
/// only in a duplicate entry render identically, which a list comparison would
/// mistake for news.
///
/// Shared with the test rig, so a test's idea of "a refresh happened" is the
/// loop's idea of it, short-circuit included.
pub(super) fn adopt_tree(rebuilt: TreeNode, tree: &mut TreeNode, state: &mut RenderState) {
    if rebuilt == *tree {
        return;
    }
    *tree = rebuilt;
    state.sync_expansion(tree);
    state.keep_cursor_on_a_row(tree);
}

/// Reads of the board's task list for the agents section, one per
/// `AGENTS_REFRESH_INTERVAL`, produced off the render loop so a slow database
/// never delays a keypress or a git tick.
pub(crate) type AgentReads = crate::agent_tree::pane::Feed<Result<AgentList, String>>;

/// The agents section's re-read cadence — the spec's
/// `config.agent_tree_agents_refresh_interval`.
const AGENTS_REFRESH_INTERVAL: Duration = Duration::from_secs(1);

/// Take every read that has arrived since the last pass. Only the newest one
/// matters for the rows, but each is adopted in turn so a failure followed by
/// a recovery leaves no stale notice behind. A read that shows a resumed agent
/// attached jumps to its window (`RefreshAgentTreeAgentList`). A reader that
/// has stopped says so once.
pub(crate) fn drain_agent_reads(
    agent_reads: &AgentReads,
    state: &mut RenderState,
    runner: &dyn ProcessRunner,
) {
    let stopped = agent_reads.drain(|read| {
        if let Some(window) = state.adopt_agent_read(read) {
            jump_to_agent(&window, state, runner);
        }
    });
    if stopped {
        state.adopt_agent_read(Err(crate::agent_tree::pane::reader_stopped("agent list")));
    }
}

/// The agents section's resume requests and the board's answers to them
/// (`ResumeDetachedAgentFromThePane`). The requests go to a task beside the
/// render loop, as the list reads do, so a slow board never delays a key.
pub(crate) struct ResumeRequests {
    requests: tokio::sync::mpsc::UnboundedSender<TaskId>,
    answers: crate::agent_tree::pane::Feed<(
        TaskId,
        Result<crate::hooks::wire::PaneResumeAnswer, String>,
    )>,
    /// The worker has stopped and the pane has not said so yet.
    stop_unsaid: std::cell::Cell<bool>,
}

impl ResumeRequests {
    /// Ask for `task` to be resumed. A worker that has gone away is a board
    /// that cannot be asked, shown as such.
    pub(crate) fn request(&self, task: TaskId, state: &mut RenderState) {
        if self.requests.send(task).is_err() {
            state.adopt_resume_answer(task, Err("the resume worker has stopped".to_string()));
        }
    }

    /// Take every answer that has arrived since the last pass. A worker
    /// that has stopped says so once, as soon as no other notice is shown.
    /// Whether anything changed.
    pub(crate) fn drain(&self, state: &mut RenderState) -> bool {
        let mut any = false;
        if self.answers.drain(|(task, answer)| {
            state.adopt_resume_answer(task, answer);
            any = true;
        }) {
            self.stop_unsaid.set(true);
        }
        let say_stopped = self.stop_unsaid.get() && state.notice.is_none();
        if say_stopped {
            self.stop_unsaid.set(false);
            state.notice = Some(Notice::agent_jump("the resume worker has stopped"));
        }
        any || say_stopped
    }
}

/// Start the worker that sends resume requests to the board.
pub(crate) fn spawn_resume_worker(
    source: std::sync::Arc<dyn crate::agent_tree::pane::PaneViewSource>,
) -> (ResumeRequests, tokio::task::JoinHandle<()>) {
    let (requests, mut incoming) = tokio::sync::mpsc::unbounded_channel::<TaskId>();
    let (tx, answers) = std::sync::mpsc::channel();
    let handle = tokio::spawn(async move {
        while let Some(task) = incoming.recv().await {
            let answer = source.resume_agent(task).await.map_err(|e| {
                format!(
                    "could not ask the board at {} to resume that agent: {e:#}",
                    source.board_address()
                )
            });
            if tx.send((task, answer)).is_err() {
                return;
            }
        }
    });
    (
        ResumeRequests {
            requests,
            answers: crate::agent_tree::pane::Feed::new(answers),
            stop_unsaid: std::cell::Cell::new(false),
        },
        handle,
    )
}

/// Reads of the agent's commits for the commits section, one per
/// `COMMITS_REFRESH_INTERVAL`, produced off the render loop: resolving the fork
/// point runs up to four git commands, which must never delay a keypress.
pub(crate) type CommitReads = crate::agent_tree::pane::Feed<Result<BranchRead, String>>;

/// Take every read that has arrived since the last pass, each in turn so a
/// failure followed by a recovery leaves no stale notice behind. Returns
/// whether the comparison the tree shows moved, so the loop re-queries now:
/// when the selected commit left the branch the tree switches to the whole
/// branch exactly as for a keypress, and when the whole branch's fork point
/// moved the new one is published.
pub(crate) fn drain_commit_reads(
    commit_reads: &CommitReads,
    root: &Path,
    tree: &mut TreeNode,
    state: &mut RenderState,
) -> bool {
    let (source, compared) = (state.source.clone(), state.change_source());
    let stopped = commit_reads.drain(|read| state.adopt_commit_list(read));
    if stopped {
        state.adopt_commit_list(Err(crate::agent_tree::pane::reader_stopped("commit list")));
    }
    if state.source != source {
        adopt_selected_source(root, tree, state);
        return true;
    }
    if state.change_source() != compared {
        publish_selected_source(root, state);
        return true;
    }
    false
}

/// Read the agent's commits on their own timer from a worker thread and send
/// each read to the render loop. Only news is sent, and a failure always is.
/// The thread ends when the loop drops its receiver.
fn spawn_commit_list_poller(root: PathBuf, base_branch: String) -> CommitReads {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let runner = RealProcessRunner::default();
        let mut last_sent: Option<BranchRead> = None;
        loop {
            let news = match git_branch_commits(&root, &base_branch, &runner) {
                Ok(branch) if last_sent.as_ref() == Some(&branch) => None,
                Ok(branch) => {
                    last_sent = Some(branch.clone());
                    Some(Ok(branch))
                }
                Err(e) => {
                    last_sent = None;
                    Some(Err(format!("{e:#}")))
                }
            };
            if let Some(read) = news {
                if tx.send(read).is_err() {
                    return;
                }
            }
            std::thread::sleep(COMMITS_REFRESH_INTERVAL);
        }
    });
    crate::agent_tree::pane::Feed::new(rx)
}

/// What the workers beside the render loop send it, and the one it sends to.
struct Workers<'a> {
    agent_reads: &'a AgentReads,
    resumes: &'a ResumeRequests,
    commit_reads: &'a CommitReads,
}

fn run_loop<B: Backend>(
    terminal: &mut Terminal<B>,
    context: &DiffPaneContext<'_>,
    workers: &Workers<'_>,
    runner: &dyn ProcessRunner,
    usage: &mut crate::agent_tree::pane::PaneUsage,
    editor_took_over: &std::sync::atomic::AtomicBool,
) -> Result<()>
where
    B::Error: Send + Sync + 'static,
{
    let root = context.root;
    // Retires the diff pane on every way out, an error from a draw or a poll
    // included (`KillAgentTreeDiffPaneWithItsTree`).
    let _teardown = DiffPaneTeardown {
        context,
        runner,
        editor_took_over,
    };
    let mut state = RenderState::new(context.key_table);
    // Start from a clean slate: the empty open set and the whole branch, the
    // view state this renderer begins on. What a killed renderer left behind
    // describes nothing, and a failed write is shown and retried on the tick.
    republish_stale_open_set(root, &mut state);
    republish_stale_source(root, &mut state);
    let mut tree = build_tree(root, &[]);
    // `build_tree` names the root node after the worktree directory, which is
    // exactly the pane title — so there is one basename computation, not two.
    let title = tree.name.clone();

    // Draw the empty tree BEFORE the first query. git runs inline in this
    // single-threaded loop, so a slow first query — a cold index, a large repo
    // — is time the pane has painted nothing and still shows whatever tmux left
    // in that cell. One frame of an empty bordered pane is a better answer than
    // a stale one; the query below fills it in immediately after.
    terminal.draw(|frame| render_pane(frame, frame.area(), &tree, &mut state, &title))?;
    refresh(root, runner, &mut tree, &mut state);
    let mut schedule = RefreshSchedule::new(REFRESH_INTERVAL, Instant::now());

    loop {
        // Answers first: a read that shows a resumed agent attached must find
        // the jump it is waiting on already pending.
        workers.resumes.drain(&mut state);
        drain_agent_reads(workers.agent_reads, &mut state, runner);
        if drain_commit_reads(workers.commit_reads, root, &mut tree, &mut state) {
            refresh(root, runner, &mut tree, &mut state);
            schedule.mark(Instant::now());
        }
        terminal.draw(|frame| render_pane(frame, frame.area(), &tree, &mut state, &title))?;

        if event::poll(schedule.wait(Instant::now()))? {
            if let Event::Key(key) = event::read()? {
                if key.kind == KeyEventKind::Press {
                    let action = handle_key(&mut state, &tree, key);
                    usage.record(std::mem::take(&mut state.usage));
                    match action {
                        KeyAction::Exit => {
                            usage.flush();
                            return Ok(());
                        }
                        KeyAction::Continue => {}
                        KeyAction::DiffSetChanged => {
                            publish_open_set(context, &mut state, runner);
                            if !state.open_diffs.is_empty() {
                                editor_took_over.store(false, std::sync::atomic::Ordering::Relaxed);
                            }
                        }
                        KeyAction::OpenInEditor(path) => {
                            if open_in_editor(context, &path, &mut state, runner) {
                                editor_took_over.store(true, std::sync::atomic::Ordering::Relaxed);
                            }
                        }
                        KeyAction::JumpTo(window) => jump_to_agent(&window, &mut state, runner),
                        KeyAction::Resume(task) => workers.resumes.request(task, &mut state),
                        // A task's pane has no Decisions view.
                        KeyAction::AnswerItem(_) => {}
                        KeyAction::SourceChanged => {
                            adopt_selected_source(root, &mut tree, &mut state);
                            refresh(root, runner, &mut tree, &mut state);
                            schedule.mark(Instant::now());
                        }
                    }
                }
            }
        }

        // Due on elapsed time, key or no key: held keys must not starve the
        // refresh.
        if schedule.due(Instant::now()) {
            republish_stale_source(root, &mut state);
            republish_stale_open_set(root, &mut state);
            refresh(root, runner, &mut tree, &mut state);
            schedule.mark(Instant::now());
        }
    }
}

/// One refresh pass: ask git, and rebuild only if the answer moved.
///
/// A failed query leaves `changes` and `tree` untouched and sets a notice — the
/// spec's `AgentTreeGitFailureKeepsLastGoodTree`. The commonest failure is a
/// transient index lock taken by the agent's own git commands, and blanking the
/// tree on that would make the pane flicker empty exactly when the user most
/// wants to watch it.
///
/// The unchanged-result short-circuit is a performance optimisation with one
/// behavioural consequence worth stating: the user's manual expansion state
/// survives a tick precisely because nothing is rebuilt on it.
pub(super) fn refresh(
    root: &Path,
    runner: &dyn ProcessRunner,
    tree: &mut TreeNode,
    state: &mut RenderState,
) {
    match git_changes(root, &state.change_source(), runner) {
        Ok(fresh) => {
            state.clear_git_notice();
            // Compared as TREES, not as change lists. The tree is what the user
            // sees, so it is the thing whose sameness matters — and two change
            // lists that differ only in a duplicate entry render identically,
            // which a list comparison would mistake for news.
            adopt_tree(build_tree(root, &fresh), tree, state);
        }
        Err(e) => {
            // DEBUG, not WARN: the failure is expected (a deleted worktree, an
            // index lock, a timeout) and already reaches the user as the pane's
            // notice. A pane left open on a removed worktree retries every tick,
            // so WARN here wrote one line a second for as long as it stayed open.
            tracing::debug!(
                root = %root.display(),
                source = ?state.source,
                // `{e:#}` so the log carries the cause (timeout, spawn failure), not
                // just the outermost context.
                error = format_args!("{e:#}"),
                "agent-tree: git query failed, keeping the last good tree"
            );
            // `{:#}`, not `{}`: anyhow's plain Display prints only the outermost
            // context, so a git that could not be spawned at all — or that
            // overran GIT_TIMEOUT — would put the bare word "git" in the
            // border and nothing else. Those are the two failures the user can
            // least afford to have unexplained.
            state.notice = Some(Notice::git(format!("{e:#}")));
        }
    }
}

/// Entry point for `dispatch agent-tree <task_id>`. Standalone ratatui loop
/// — not part of the board TUI's `App`/message loop (see the module-level
/// doc comment). Resolves the task's worktree and base branch from the board once,
/// then re-queries git on a 1-second timer and lists the agent's commits on a
/// worker thread.
pub async fn run(data_dir: &Path, board_port: u16, task_id: TaskId) -> Result<()> {
    // The task and the live-agent list come from the running board, which
    // already holds them (`PanesReadThroughTheBoard`).
    let source = std::sync::Arc::new(crate::agent_tree::pane::BoardPaneSource { port: board_port });
    let (agent_reads, poller) =
        spawn_agent_list_poller(source.clone(), task_id, AGENTS_REFRESH_INTERVAL);
    let agent_reads = crate::agent_tree::pane::Feed::new(agent_reads);
    let (resumes, resume_worker) = spawn_resume_worker(source.clone());
    let mut usage = crate::agent_tree::pane::PaneUsage::new(board_port);
    // Before the startup screen, which already answers the exit keys
    // (keybindings.allium: PanesLoadTheirOwnTable).
    let key_table = crate::keybindings::load_key_table(
        data_dir,
        crate::keybindings::KeyTableReader::CompanionPane,
    )
    .table;

    let result = crate::agent_tree::pane::with_pane_task(
        &*source,
        task_id,
        key_table,
        crate::keybindings::KeyNamespace::AgentTreeTree,
        |terminal, root, base_branch| {
            let commit_reads = spawn_commit_list_poller(root.clone(), base_branch);
            let runner = RealProcessRunner::default();
            let my_pane = match crate::agent_tree::diff_pane::current_pane_from_env() {
                Ok(pane) => Some(pane),
                // Shown as the notice when a key needs the pane (NOT_IN_TMUX).
                Err(e) => {
                    tracing::debug!(error = %format!("{e:#}"), "agent-tree: no pane of its own");
                    None
                }
            };
            let context = DiffPaneContext {
                root: &root,
                data_dir,
                task_id,
                key_table,
                my_window: my_pane.as_ref().and_then(|pane| own_window(pane, &runner)),
                my_pane,
            };
            let editor_took_over = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            // Only once there is a diff pane to retire: during the task wait
            // a signal still ends the process on its default disposition.
            tear_down_on_signal(&context, editor_took_over.clone());
            run_loop(
                terminal,
                &context,
                &Workers {
                    agent_reads: &agent_reads,
                    resumes: &resumes,
                    commit_reads: &commit_reads,
                },
                &runner,
                &mut usage,
                &editor_took_over,
            )
        },
    );
    // An exit through an error path leaves sends outstanding.
    usage.flush();
    poller.abort();
    resume_worker.abort();
    result
}

/// The window `pane` is in, for the teardown to find the diff pane through
/// once tmux has killed `pane` itself. `None` when tmux cannot say, and the
/// teardown then looks through `pane`.
fn own_window(pane: &crate::models::PaneId, runner: &dyn ProcessRunner) -> Option<TmuxWindow> {
    match crate::tmux::current_window_context(Some(pane), runner) {
        Ok(context) => TmuxWindow::parse(&context.window_name),
        Err(e) => {
            tracing::warn!(%pane, error = %format!("{e:#}"), "agent-tree: could not read its window");
            None
        }
    }
}

/// How long a signalled tree waits to give the terminal back before it exits
/// regardless (`KillAgentTreeDiffPaneWithItsTree`).
const TERMINAL_GIVE_BACK_WAIT: Duration = Duration::from_millis(500);

/// On SIGHUP (what tmux sends when it kills the pane) or SIGTERM, empty the
/// open set, retire the diff pane, give the terminal back and exit with 128
/// plus the signal's number (`KillAgentTreeDiffPaneWithItsTree`).
/// Done from the signal's own task: the render loop may be blocked writing to
/// the terminal tmux took away, and never come round to a teardown of its own.
/// Without a handler either signal ends the process without unwinding.
fn tear_down_on_signal(
    context: &DiffPaneContext<'_>,
    editor_took_over: std::sync::Arc<std::sync::atomic::AtomicBool>,
) {
    use tokio::signal::unix::{signal, SignalKind};
    let (Ok(mut hangup), Ok(mut terminate)) = (
        signal(SignalKind::hangup()),
        signal(SignalKind::terminate()),
    ) else {
        tracing::warn!(
            "agent-tree: could not listen for SIGHUP/SIGTERM; a killed tree orphans its diff pane"
        );
        return;
    };
    let root = context.root.to_string_lossy().into_owned();
    let target = teardown_target(context).map(str::to_string);
    let tree = context.my_pane.clone();
    tokio::spawn(async move {
        let signal = tokio::select! {
            _ = hangup.recv() => libc::SIGHUP,
            _ = terminate.recv() => libc::SIGTERM,
        };
        // An editor in the pane may hold unsaved edits (EditorPaneOutlivesItsTree).
        if !editor_took_over.load(std::sync::atomic::Ordering::Relaxed) {
            retire_diff_pane(
                &root,
                target.as_deref(),
                tree.as_ref(),
                &RealProcessRunner::default(),
            );
        }
        crate::agent_tree::pane::give_terminal_back(TERMINAL_GIVE_BACK_WAIT);
        std::process::exit(128 + signal);
    });
}

/// One read of the agents section, from the running board
/// (agent-tree.allium: RefreshAgentTreeAgentList, `board_tasks()` =
/// BoardPaneView's `live_agents` and `detached_agents`, with its
/// `hidden_agents` count). `Err` carries the notice to show -- naming
/// the board -- and the loop keeps its last list
/// (AgentTreeAgentListFailureKeepsLastList).
pub(crate) async fn read_agent_list(
    source: &dyn crate::agent_tree::pane::PaneViewSource,
    own: TaskId,
) -> Result<AgentList, String> {
    let view = source.pane_view(own).await.map_err(|e| {
        format!(
            "could not read the agent list from the board at {}: {e:#}",
            source.board_address()
        )
    })?;
    Ok(agent_list_from(view, Some(AgentRowId::Task(own))))
}

/// The agents section's rows from one board answer. `own` is the row of the
/// pane's own session, a task's or an orchestrator's, dimmed and not jumpable.
pub(crate) fn agent_list_from(
    view: crate::hooks::wire::PaneView,
    own: Option<AgentRowId>,
) -> AgentList {
    let row = |agent: crate::hooks::wire::PaneAgent, window: RowWindow| AgentRow {
        id: AgentRowId::Task(agent.id),
        title: agent.title,
        agent_name: agent.agent_name,
        window,
        is_own: own == Some(AgentRowId::Task(agent.id)),
        epic: agent.epic,
    };
    let hidden = view.hidden_agents;
    let hidden_detached = view.hidden_detached_agents;
    let hide_list_unreadable = view.hide_list_unreadable;
    // A live agent without a usable window is kept, marked as such.
    let live = view.live_agents.into_iter().map(|agent| {
        let window = match RowWindow::from_wire(agent.tmux_window.as_deref()) {
            RowWindow::Absent => RowWindow::Unusable,
            window => window,
        };
        row(agent, window)
    });
    // A detached agent has no window; Space resumes it instead.
    let detached = view
        .detached_agents
        .into_iter()
        .map(|agent| row(agent, RowWindow::Absent));
    let orchestrators = view.orchestrators.into_iter().map(|orchestrator| {
        let is_own = own == Some(AgentRowId::Orchestrator(orchestrator.epic.id));
        crate::agent_tree::render::agents::orchestrator_row(orchestrator, is_own)
    });
    let mut rows: Vec<AgentRow> = live.chain(detached).chain(orchestrators).collect();
    // Grouped by epic and laid out as the compact epic tree; epicless last,
    // tasks by id inside a group (RefreshAgentTreeAgentList's grouped_by_epic).
    crate::agent_tree::render::agents::order_rows(&mut rows);
    AgentList {
        rows,
        hidden,
        hidden_detached,
        hide_list_unreadable,
    }
}

/// Read the board's task list on its own timer and send each read, reduced to
/// the agents section's rows, to the render loop. Read-only: reading writes
/// nothing to the board (`RefreshAgentTreeAgentList`).
///
/// A task rather than an inline read because the render loop is synchronous
/// and the board read is not; the loop runs on the runtime's calling thread, so
/// this runs on a worker beside it.
pub(crate) fn spawn_agent_list_poller(
    source: std::sync::Arc<dyn crate::agent_tree::pane::PaneViewSource>,
    own: TaskId,
    every: Duration,
) -> (
    std::sync::mpsc::Receiver<Result<AgentList, String>>,
    tokio::task::JoinHandle<()>,
) {
    spawn_board_poller(every, move || {
        let source = source.clone();
        async move { read_agent_list(&*source, own).await }
    })
}

/// Run `read` on a timer beside a pane's render loop and send every answer to
/// it; stops when the loop has gone.
pub(crate) fn spawn_board_poller<T, F, Fut>(
    every: Duration,
    read: F,
) -> (std::sync::mpsc::Receiver<T>, tokio::task::JoinHandle<()>)
where
    T: Send + 'static,
    F: Fn() -> Fut + Send + 'static,
    Fut: std::future::Future<Output = T> + Send,
{
    let (tx, rx) = std::sync::mpsc::channel();
    let handle = tokio::spawn(async move {
        // Every read is sent, changed or not: a pending resume jump counts
        // list reads (`ResumeJumpWaitEnds`), and a resumed agent whose launch
        // failed leaves the list exactly as it was. Re-adopting an identical
        // list is harmless — the cursor stays on its task.
        // `interval`'s first tick resolves immediately, so the read below still
        // fires right away on the first pass.
        let mut ticker = tokio::time::interval(every);
        loop {
            ticker.tick().await;
            if tx.send(read().await).is_err() {
                return;
            }
        }
    });
    (rx, handle)
}
