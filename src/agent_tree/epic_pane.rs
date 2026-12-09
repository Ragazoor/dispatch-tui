//! `dispatch epic-pane <epic_id>`'s loop: the side pane in an orchestrator's
//! window (`docs/specs/epic-pane.allium`). Two views: the Agents view, which is
//! the agent-tree pane's agents section, and the Epic view, which lists the
//! epic's open work by stage. Like the agent-tree pane it reads the running
//! board, never the store, and writes only a resume request.

use std::path::Path;
use std::time::Duration;

use anyhow::Result;
use crossterm::event::{self, Event, KeyEventKind};
use ratatui::backend::Backend;
use ratatui::Terminal;

use crate::agent_tree::keys::{handle_key, KeyAction};
use crate::agent_tree::model::build_tree;
use crate::agent_tree::render::epic::EpicSection;
use crate::agent_tree::run::{agent_list_from, jump_to_agent, spawn_resume_worker, ResumeRequests};
use crate::agent_tree::state::{Focus, Notice, RenderState};
use crate::hooks::wire::EpicPaneView;
use crate::models::{EpicId, PaneId, TmuxWindow};
use crate::process::{ProcessRunner, RealProcessRunner};

/// How often the pane re-reads the board (`config.epic_pane_refresh_interval`).
const REFRESH_INTERVAL: Duration = Duration::from_secs(1);

/// How long the loop waits for a key before it takes the reads that arrived.
const KEY_WAIT: Duration = Duration::from_millis(200);

type EpicReads = crate::agent_tree::pane::Feed<Result<EpicPaneView, String>>;

/// A fresh state for epic `epic`'s pane: on the Agents view, which flips to
/// the Epic view (`SplitEpicPaneOnOrchestratorLaunch`).
pub(crate) fn epic_pane_state(
    key_table: &'static [crate::keybindings::KeyBinding],
    epic: EpicId,
) -> RenderState {
    let mut state = RenderState::new(key_table);
    state.focus = Focus::Agents;
    state.browse_focus = Focus::Epic;
    state.epic = EpicSection::new(epic);
    state.agents.set_other_view("epic");
    state
}

/// Take one read of the board: the Epic view's rows and the Agents view's
/// list from the same answer (`RefreshEpicPaneRows`). A failed read keeps
/// both and says why (`EpicPaneReadFailureKeepsLastRows`). Returns the window
/// to jump to when the read shows a resumed agent attached.
pub(crate) fn adopt_epic_read(
    state: &mut RenderState,
    read: Result<EpicPaneView, String>,
) -> Option<TmuxWindow> {
    match read {
        Ok(view) => {
            state.epic.adopt(&view);
            state.adopt_agent_read(Ok(agent_list_from(view.agents, None)))
        }
        Err(reason) => state.adopt_agent_read(Err(reason)),
    }
}

/// `EpicPaneLeavesWithItsSession`: whether the orchestrator's own pane has
/// gone from the window `pane` is in, leaving this pane alone there. The
/// board reads a session as ended when its window closes, and tmux closes a
/// window only with its last pane, so this pane must not be that last pane.
/// A pane with no id cannot ask, and that is an error like a tmux that
/// cannot answer, so `session_gone` shows its notice.
pub(crate) fn alone_in_window(pane: Option<&PaneId>, runner: &dyn ProcessRunner) -> Result<bool> {
    let Some(pane) = pane else {
        anyhow::bail!("this pane has no tmux pane id to ask about its window");
    };
    Ok(crate::tmux::current_window_context(Some(pane), runner)?.window_panes <= 1)
}

/// One session check of the pane's loop: whether the pane should leave. A
/// tmux that cannot answer keeps the pane and says so in its notice.
pub(crate) fn session_gone(
    state: &mut RenderState,
    pane: Option<&PaneId>,
    runner: &dyn ProcessRunner,
) -> bool {
    match alone_in_window(pane, runner) {
        Ok(alone) => {
            state.clear_session_notice();
            alone
        }
        Err(e) => {
            state.notice = Some(Notice::Session(format!(
                "cannot tell whether the orchestrator's session is still here: {e:#}"
            )));
            false
        }
    }
}

/// Read the board on a timer beside the render loop and send each read to it.
fn spawn_epic_view_poller(
    port: u16,
    epic: EpicId,
    every: Duration,
) -> (EpicReads, tokio::task::JoinHandle<()>) {
    let (reads, poller) = crate::agent_tree::run::spawn_board_poller(every, move || async move {
        crate::hooks::fetch_epic_pane_view(port, epic)
            .await
            .map_err(|e| {
                format!("could not read the epic from the board at 127.0.0.1:{port}: {e:#}")
            })
    });
    (crate::agent_tree::pane::Feed::new(reads), poller)
}

/// Take every board read that has arrived since the last pass, jumping to a
/// resumed agent's window when a read shows it attached. A reader that has
/// stopped says so once. Whether anything arrived.
fn drain_epic_reads(
    reads: &EpicReads,
    state: &mut RenderState,
    runner: &dyn ProcessRunner,
) -> bool {
    let mut read_any = false;
    let stopped = reads.drain(|read| {
        read_any = true;
        if let Some(window) = adopt_epic_read(state, read) {
            jump_to_agent(&window, state, runner);
        }
    });
    if stopped {
        adopt_epic_read(state, Err(crate::agent_tree::pane::reader_stopped("epic")));
    }
    read_any || stopped
}

fn run_loop<B: Backend>(
    terminal: &mut Terminal<B>,
    state: &mut RenderState,
    reads: &EpicReads,
    resumes: &ResumeRequests,
    runner: &dyn ProcessRunner,
    usage: &mut crate::agent_tree::pane::PaneUsage,
) -> Result<()> {
    // The keys need a tree to consult; an orchestrator's pane never shows one.
    let no_tree = build_tree(Path::new(""), &[]);
    let own_pane = crate::tmux::self_pane_id();
    let mut dirty = true;
    let start = std::time::Instant::now();
    let mut session_check = crate::agent_tree::pane::RefreshSchedule::new(
        REFRESH_INTERVAL,
        start.checked_sub(REFRESH_INTERVAL).unwrap_or(start),
    );
    loop {
        dirty |= resumes.drain(state);
        let read_any = drain_epic_reads(reads, state, runner);
        let now = std::time::Instant::now();
        if session_check.due(now) {
            session_check.mark(now);
            let before = state.notice.clone();
            if session_gone(state, own_pane.as_ref(), runner) {
                return Ok(());
            }
            dirty |= state.notice != before;
        }
        // Drawn only when something changed: a read, a key, a resume answer
        // or a resize.
        if read_any || dirty {
            terminal.draw(|frame| {
                crate::agent_tree::render::render_epic_pane(frame, frame.area(), state)
            })?;
            dirty = false;
        }

        if event::poll(KEY_WAIT)? {
            let event = event::read()?;
            dirty |= matches!(event, Event::Resize(..));
            if let Event::Key(key) = event {
                if key.kind == KeyEventKind::Press {
                    dirty = true;
                    let action = handle_key(state, &no_tree, key);
                    usage.record(std::mem::take(&mut state.usage));
                    match action {
                        KeyAction::Exit => return Ok(()),
                        KeyAction::JumpTo(window) => jump_to_agent(&window, state, runner),
                        KeyAction::Resume(task) => resumes.request(task, state),
                        KeyAction::Continue
                        | KeyAction::DiffSetChanged
                        | KeyAction::SourceChanged
                        | KeyAction::OpenInEditor(_) => {}
                    }
                }
            }
        }
    }
}

/// Entry point for `dispatch epic-pane <epic_id>`.
pub async fn run(data_dir: &Path, board_port: u16, epic: EpicId) -> Result<()> {
    let source = std::sync::Arc::new(crate::agent_tree::pane::BoardPaneSource { port: board_port });
    let (reads, poller) = spawn_epic_view_poller(board_port, epic, REFRESH_INTERVAL);
    let (resumes, resume_worker) = spawn_resume_worker(source);
    let mut usage = crate::agent_tree::pane::PaneUsage::new(board_port);
    let key_table = crate::keybindings::load_key_table(
        data_dir,
        crate::keybindings::KeyTableReader::CompanionPane,
    )
    .table;
    let mut state = epic_pane_state(key_table, epic);
    let result = crate::agent_tree::pane::with_pane_terminal(|terminal| {
        run_loop(
            terminal,
            &mut state,
            &reads,
            &resumes,
            &RealProcessRunner::default(),
            &mut usage,
        )
    });
    usage.flush();
    poller.abort();
    resume_worker.abort();
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_tree::pane::test_key_event;
    use crate::hooks::wire::{EpicPaneTask, PaneAgent, PaneView};
    use crate::keybindings::KEY_BINDINGS;
    use crate::models::{test_tmux_window, EpicPaneStage, TaskId};

    fn view() -> EpicPaneView {
        EpicPaneView {
            epic_title: Some("Orchestration".into()),
            rows: vec![EpicPaneTask {
                id: TaskId(7),
                agent_name: "ada".into(),
                title: "Build it".into(),
                stage: EpicPaneStage::Running,
                sub_status: Some("active".into()),
                waiting: false,
                tmux_window: Some("task-7".into()),
                detached: false,
            }],
            agents: PaneView {
                live_agents: vec![PaneAgent {
                    id: TaskId(9),
                    title: "Elsewhere".into(),
                    tmux_window: Some("task-9".into()),
                    agent_name: "bo".into(),
                    epic: None,
                }],
                ..PaneView::default()
            },
        }
    }

    fn press(state: &mut RenderState, key: &str) -> KeyAction {
        handle_key(state, &build_tree(Path::new(""), &[]), test_key_event(key))
    }

    #[test]
    fn the_pane_opens_on_the_agents_view_and_s_flips_to_the_epic_view() {
        let mut state = epic_pane_state(KEY_BINDINGS, EpicId(1));
        adopt_epic_read(&mut state, Ok(view()));
        assert_eq!(state.focus, Focus::Agents);

        press(&mut state, "s");
        assert_eq!(state.focus, Focus::Epic);
        press(&mut state, "s");
        assert_eq!(state.focus, Focus::Agents);
    }

    #[test]
    fn one_read_fills_both_views_and_no_agent_is_the_panes_own() {
        let mut state = epic_pane_state(KEY_BINDINGS, EpicId(1));

        adopt_epic_read(&mut state, Ok(view()));

        assert_eq!(state.epic.rows().len(), 1);
        assert_eq!(state.agents.rows().len(), 1);
        assert!(state.agents.rows().iter().all(|row| !row.is_own));
        assert_eq!(
            press(&mut state, "Enter"),
            KeyAction::JumpTo(test_tmux_window("task-9"))
        );
    }

    #[test]
    fn space_in_the_epic_view_jumps_to_the_rows_window() {
        let mut state = epic_pane_state(KEY_BINDINGS, EpicId(1));
        adopt_epic_read(&mut state, Ok(view()));
        press(&mut state, "s");

        assert_eq!(
            press(&mut state, "Space"),
            KeyAction::JumpTo(test_tmux_window("task-7"))
        );
    }

    #[test]
    fn the_pane_is_alone_once_the_sessions_pane_is_gone() {
        use crate::models::test_pane_id;
        use crate::process::MockProcessRunner;
        let pane = test_pane_id("%4");

        let alone = MockProcessRunner::new(vec![MockProcessRunner::ok_with_stdout(
            b"1 dispatch epic-7\n",
        )]);
        assert!(alone_in_window(Some(&pane), &alone).unwrap());
        assert!(alone.recorded_calls()[0].1.contains(&"%4".to_string()));

        let beside = MockProcessRunner::new(vec![MockProcessRunner::ok_with_stdout(
            b"2 dispatch epic-7\n",
        )]);
        assert!(!alone_in_window(Some(&pane), &beside).unwrap());

        let failing = MockProcessRunner::new(vec![MockProcessRunner::fail("no server")]);
        assert!(alone_in_window(Some(&pane), &failing).is_err());

        let outside = MockProcessRunner::new(vec![]);
        assert!(alone_in_window(None, &outside).is_err());
        assert!(outside.recorded_calls().is_empty());
    }

    /// EpicPaneLeavesWithItsSession: a tmux that cannot tell keeps the pane
    /// and says so, and the next answer takes the notice back.
    #[test]
    fn a_tmux_that_cannot_tell_keeps_the_pane_and_says_so() {
        use crate::agent_tree::state::Notice;
        use crate::models::test_pane_id;
        use crate::process::MockProcessRunner;
        let pane = test_pane_id("%4");
        let mut state = epic_pane_state(KEY_BINDINGS, EpicId(1));

        let failing = MockProcessRunner::new(vec![MockProcessRunner::fail("no server")]);
        assert!(!session_gone(&mut state, Some(&pane), &failing));
        let Some(Notice::Session(text)) = &state.notice else {
            panic!("{:?}", state.notice);
        };
        assert!(text.contains("no server"), "{text}");

        adopt_epic_read(&mut state, Ok(view()));
        assert!(
            matches!(state.notice, Some(Notice::Session(_))),
            "a board read does not take it back"
        );

        let beside = MockProcessRunner::new(vec![MockProcessRunner::ok_with_stdout(
            b"2 dispatch epic-7\n",
        )]);
        assert!(!session_gone(&mut state, Some(&pane), &beside));
        assert!(state.notice.is_none());

        let alone = MockProcessRunner::new(vec![MockProcessRunner::ok_with_stdout(
            b"1 dispatch epic-7\n",
        )]);
        assert!(session_gone(&mut state, Some(&pane), &alone));
    }

    /// An epic reader that has stopped says so once, like the agents
    /// section's reader.
    #[test]
    fn a_stopped_epic_reader_raises_its_notice_once() {
        use crate::agent_tree::state::Notice;
        let mut state = epic_pane_state(KEY_BINDINGS, EpicId(1));
        let (tx, rx) = std::sync::mpsc::channel();
        let feed: EpicReads = crate::agent_tree::pane::Feed::new(rx);
        drop(tx);
        let runner = crate::process::MockProcessRunner::new(vec![]);

        assert!(drain_epic_reads(&feed, &mut state, &runner));
        let notice = state.notice.take().expect("a notice");
        assert!(matches!(notice, Notice::AgentList(_)), "{notice:?}");
        assert!(notice.text().contains("stopped"), "{notice:?}");

        assert!(!drain_epic_reads(&feed, &mut state, &runner));
        assert_eq!(state.notice, None);
    }

    #[test]
    fn a_failed_read_keeps_the_rows_and_says_why_until_a_read_succeeds() {
        let mut state = epic_pane_state(KEY_BINDINGS, EpicId(1));
        adopt_epic_read(&mut state, Ok(view()));

        adopt_epic_read(&mut state, Err("board gone".into()));
        assert_eq!(state.epic.rows().len(), 1);
        assert_eq!(state.notice.as_ref().map(|n| n.text()), Some("board gone"));

        adopt_epic_read(&mut state, Ok(view()));
        assert!(state.notice.is_none());
    }
}
