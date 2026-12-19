//! `dispatch epic-pane <epic_id>`'s loop: the side pane in an orchestrator's
//! window (`docs/specs/epic-pane.allium`). The pane lists agents in the
//! epic's subtree and takes answers to waiting items in Decisions. It
//! reads the running board and sends resume requests and answers through it.

use std::path::Path;
use std::time::Duration;

use anyhow::Result;
use crossterm::event::{self, Event, KeyEventKind};
use ratatui::backend::Backend;
use ratatui::Terminal;

use crate::agent_tree::keys::{handle_key, KeyAction};
use crate::agent_tree::model::build_tree;
use crate::agent_tree::render::agents::AgentRowId;
use crate::agent_tree::run::{agent_list_from, jump_to_agent, spawn_resume_worker};
use crate::agent_tree::state::{Focus, Notice, RenderState};
use crate::hooks::wire::{EpicPaneAnswerRequest, EpicPaneView, PaneItemAnswer};
use crate::models::{EpicId, PaneId, TmuxWindow};
use crate::process::{ProcessRunner, RealProcessRunner};

/// How often the pane re-reads the board (`config.epic_pane_refresh_interval`).
pub(crate) const REFRESH_INTERVAL: Duration = Duration::from_secs(1);

/// How long the loop waits for a key before it takes the reads that arrived.
const KEY_WAIT: Duration = Duration::from_millis(200);

type EpicReads = crate::agent_tree::pane::Feed<Result<EpicPaneView, String>>;

/// Start on Agents until the first successful read or switch key (E9).
pub(crate) fn epic_pane_state(
    key_table: &'static [crate::keybindings::KeyBinding],
    epic: EpicId,
) -> RenderState {
    let mut state = RenderState::new(key_table);
    state.agents.orchestrator_epic = Some(epic);
    state
}

/// Refresh Agents and Decisions together (`RefreshEpicPaneRows`). A failed read keeps
/// both and says why (`EpicPaneReadFailureKeepsLastRows`). Returns the window
/// to jump to when the read shows a resumed agent attached.
pub(crate) fn adopt_epic_read(
    state: &mut RenderState,
    read: Result<EpicPaneView, String>,
) -> Option<TmuxWindow> {
    match read {
        Ok(view) => {
            state.decisions.adopt(view.items);
            let waiting = state.decisions.any_waiting();
            state.choose_orchestrator_focus(view.decisions_request, waiting, Focus::Agents);
            let own = state.agents.orchestrator_epic.map(AgentRowId::Orchestrator);
            state.adopt_agent_read(Ok(agent_list_from(view.agents, own)))
        }
        Err(reason) => state.adopt_agent_read(Err(reason)),
    }
}

/// The board's reply to an answer the pane sent for `item` (`AnswerTaken`,
/// `AnswerRefusedIsVisible`). A board that could not be asked is a refusal.
pub(crate) fn adopt_item_answer(
    state: &mut RenderState,
    item: i64,
    answer: Result<PaneItemAnswer, String>,
) {
    match answer {
        Ok(PaneItemAnswer::Accepted) => state.decisions.replied(item, true),
        Ok(PaneItemAnswer::Refused { reason }) | Err(reason) => {
            state.decisions.replied(item, false);
            state.notice = Some(Notice::Answer(reason));
        }
    }
}

/// Answers on their way to the board and the board's replies. Sent beside
/// the render loop, as resume requests are, so a slow board never delays a
/// key (`SendAnswer`).
pub(crate) struct AnswerRequests {
    requests: tokio::sync::mpsc::UnboundedSender<EpicPaneAnswerRequest>,
    replies: crate::agent_tree::pane::Feed<(i64, Result<PaneItemAnswer, String>)>,
}

impl AnswerRequests {
    pub(crate) fn send(&self, request: EpicPaneAnswerRequest, state: &mut RenderState) {
        let item = request.item_id;
        if self.requests.send(request).is_err() {
            adopt_item_answer(
                state,
                item,
                Err("the answer sender has stopped".to_string()),
            );
        }
    }

    /// Take every reply that has arrived. Whether any did.
    pub(crate) fn drain(&self, state: &mut RenderState) -> bool {
        let mut any = false;
        let stopped = self.replies.drain(|(item, answer)| {
            adopt_item_answer(state, item, answer);
            any = true;
        });
        if stopped && state.notice.is_none() {
            state.notice = Some(Notice::Answer("the answer sender has stopped".to_string()));
            any = true;
        }
        any
    }
}

pub(crate) fn spawn_answer_sender(port: u16) -> (AnswerRequests, tokio::task::JoinHandle<()>) {
    let (requests, mut incoming) = tokio::sync::mpsc::unbounded_channel::<EpicPaneAnswerRequest>();
    let (tx, replies) = std::sync::mpsc::channel();
    let handle = tokio::spawn(async move {
        while let Some(request) = incoming.recv().await {
            let item = request.item_id;
            let reply = crate::hooks::send_item_answer(port, &request)
                .await
                .map_err(|e| {
                    format!("could not send the answer to the board at 127.0.0.1:{port}: {e:#}")
                });
            if tx.send((item, reply)).is_err() {
                return;
            }
        }
    });
    (
        AnswerRequests {
            requests,
            replies: crate::agent_tree::pane::Feed::new(replies),
        },
        handle,
    )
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
    pane: Option<PaneId>,
    epic: EpicId,
    every: Duration,
) -> (EpicReads, tokio::task::JoinHandle<()>) {
    let (reads, poller) = crate::agent_tree::run::spawn_board_poller(every, move || {
        let pane = pane.as_ref().map(ToString::to_string);
        async move {
            crate::hooks::fetch_epic_pane_view(port, epic, pane)
                .await
                .map_err(|e| {
                    format!("could not read the epic from the board at 127.0.0.1:{port}: {e:#}")
                })
        }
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

/// What sets one orchestrator's pane apart in the shared loop.
pub(crate) struct OrchestratorPane<D, S> {
    /// Takes what arrived since the last pass, given the runner; whether
    /// anything did.
    pub drain: D,
    pub render: fn(&mut ratatui::Frame, ratatui::layout::Rect, &mut RenderState),
    /// Takes a resume key; a pane with no resume ignores it.
    pub resume: S,
}

/// The loop an orchestrator's side pane runs, the epic's or the board's:
/// it takes what arrived, leaves with its session, draws when something
/// changed and acts on keys.
pub(crate) fn run_orchestrator_pane<B, D, S>(
    terminal: &mut Terminal<B>,
    state: &mut RenderState,
    answers: &AnswerRequests,
    runner: &dyn ProcessRunner,
    usage: &mut crate::agent_tree::pane::PaneUsage,
    pane: OrchestratorPane<D, S>,
) -> Result<()>
where
    B: Backend,
    B::Error: Send + Sync + 'static,
    D: FnMut(&mut RenderState, &dyn ProcessRunner) -> bool,
    S: FnMut(crate::models::TaskId, &mut RenderState),
{
    let OrchestratorPane {
        mut drain,
        render,
        mut resume,
    } = pane;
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
        dirty |= answers.drain(state);
        dirty |= drain(state, runner);
        let now = std::time::Instant::now();
        if session_check.due(now) {
            session_check.mark(now);
            let before = state.notice.clone();
            if session_gone(state, own_pane.as_ref(), runner) {
                return Ok(());
            }
            dirty |= state.notice != before;
        }
        if dirty {
            terminal.draw(|frame| render(frame, frame.area(), state))?;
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
                        KeyAction::Resume(task) => resume(task, state),
                        KeyAction::AnswerItem(request) => answers.send(request, state),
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
    let (reads, poller) = spawn_epic_view_poller(
        board_port,
        crate::tmux::self_pane_id(),
        epic,
        REFRESH_INTERVAL,
    );
    let (resumes, resume_worker) = spawn_resume_worker(source);
    let (answers, answer_sender) = spawn_answer_sender(board_port);
    let mut usage = crate::agent_tree::pane::PaneUsage::new(board_port);
    let key_table = crate::keybindings::load_key_table(
        data_dir,
        crate::keybindings::KeyTableReader::CompanionPane,
    )
    .table;
    let mut state = epic_pane_state(key_table, epic);
    let result = crate::agent_tree::pane::with_pane_terminal(|terminal| {
        run_orchestrator_pane(
            terminal,
            &mut state,
            &answers,
            &RealProcessRunner::default(),
            &mut usage,
            OrchestratorPane {
                drain: |state: &mut RenderState, runner: &dyn ProcessRunner| {
                    let resumed = resumes.drain(state);
                    drain_epic_reads(&reads, state, runner) || resumed
                },
                render: crate::agent_tree::render::render_epic_pane,
                resume: |task, state: &mut RenderState| resumes.request(task, state),
            },
        )
    });
    usage.flush();
    poller.abort();
    resume_worker.abort();
    answer_sender.abort();
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_tree::pane::test_key_event;
    use crate::hooks::wire::{
        EpicPaneAnswerRequest, EpicPaneItem, EpicPaneItemAnswer, PaneAgent, PaneItemAnswer,
        PaneView,
    };
    use crate::keybindings::KEY_BINDINGS;
    use crate::models::{test_tmux_window, TaskId};

    fn view() -> EpicPaneView {
        EpicPaneView {
            decisions_request: None,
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
            items: vec![],
        }
    }

    fn press(state: &mut RenderState, key: &str) -> KeyAction {
        handle_key(state, &build_tree(Path::new(""), &[]), test_key_event(key))
    }

    fn pane_item(id: i64, options: usize, answered: bool) -> EpicPaneItem {
        EpicPaneItem {
            id,
            who: "ada".into(),
            about: format!("question {id}"),
            tried: "read it".into(),
            options: (1..=options)
                .map(|n| crate::models::ItemOption {
                    label: format!("choice {n}"),
                    leads_to: format!("outcome {n}"),
                    recommended: n == 1,
                })
                .collect(),
            recommendation: if options == 0 {
                "keep it".into()
            } else {
                String::new()
            },
            answer: answered.then_some(EpicPaneItemAnswer {
                option: Some(1),
                text: None,
                by_board: None,
                in_board_chat: false,
            }),
            passed_on: None,
        }
    }

    // obligation: rule-success.OpenEpicDecisions
    #[test]
    fn d_focuses_empty_decisions_once_per_visit() {
        let mut state = epic_pane_state(KEY_BINDINGS, EpicId(10));
        let reply = |request: &str| {
            Ok(EpicPaneView {
                decisions_request: Some(request.into()),
                ..Default::default()
            })
        };
        adopt_epic_read(&mut state, reply("first"));
        assert_eq!(state.focus, Focus::Decisions);
        press(&mut state, "s");
        adopt_epic_read(&mut state, reply("first"));
        assert_eq!(state.focus, Focus::Agents);
        adopt_epic_read(&mut state, reply("second"));
        assert_eq!(state.focus, Focus::Decisions);
    }

    fn view_with(items: Vec<EpicPaneItem>) -> EpicPaneView {
        EpicPaneView { items, ..view() }
    }

    /// A pane on the Decisions view over items 1 (two options) and 2 (none).
    fn deciding() -> RenderState {
        let mut state = epic_pane_state(KEY_BINDINGS, EpicId(1));
        adopt_epic_read(
            &mut state,
            Ok(view_with(vec![
                pane_item(1, 2, false),
                pane_item(2, 0, false),
            ])),
        );
        assert_eq!(state.focus, Focus::Decisions);
        state
    }

    fn typed(state: &mut RenderState, text: &str) {
        for c in text.chars() {
            let key = if c == ' ' {
                "Space".to_string()
            } else {
                c.to_string()
            };
            press(state, &key);
        }
    }

    fn request(item_id: i64, option: Option<u32>, text: Option<&str>) -> KeyAction {
        KeyAction::AnswerItem(EpicPaneAnswerRequest {
            item_id,
            option,
            text: text.map(str::to_string),
        })
    }

    // obligation: rule-success.SwitchEpicPaneView
    // obligation: surface-exposure.EpicPaneSurface
    // obligation: enum-comparable.EpicPaneFocus
    #[test]
    fn s_toggles_directly_between_agents_and_decisions() {
        let mut state = epic_pane_state(KEY_BINDINGS, EpicId(1));
        adopt_epic_read(&mut state, Ok(view_with(vec![pane_item(1, 2, true)])));
        assert_eq!(state.focus, Focus::Agents);
        assert!(screen(&mut state).contains("s: decisions"));

        press(&mut state, "s");
        assert_eq!(state.focus, Focus::Decisions);
        assert!(screen(&mut state).contains("Decisions (s: agents)"));
        press(&mut state, "s");
        assert_eq!(state.focus, Focus::Agents);
        assert_eq!(
            press(&mut state, "Space"),
            KeyAction::JumpTo(test_tmux_window("task-9"))
        );
    }

    /// E9: the first read opens the Decisions view when an item waits, and
    /// no later read moves the pane.
    #[test]
    fn the_first_read_opens_the_decisions_view_and_later_reads_leave_it() {
        let mut state = deciding();
        press(&mut state, "s");
        assert_eq!(state.focus, Focus::Agents);

        adopt_epic_read(&mut state, Ok(view_with(vec![pane_item(3, 2, false)])));
        assert_eq!(state.focus, Focus::Agents);
    }

    /// E9: `s` before the first read chooses the view, even with no items.
    // obligation: rule-success.SwitchEpicPaneView
    #[test]
    fn a_view_chosen_before_the_first_read_stays() {
        let mut state = epic_pane_state(KEY_BINDINGS, EpicId(1));
        press(&mut state, "s");
        adopt_epic_read(&mut state, Err("board gone".into()));
        assert_eq!(state.focus, Focus::Decisions);
        adopt_epic_read(&mut state, Ok(view()));
        assert_eq!(state.focus, Focus::Decisions);
        assert!(screen(&mut state).contains("Nothing waits for you."));
    }

    /// The Decisions view as drawn, for what the operator sees of an answer
    /// in progress.
    fn screen(state: &mut RenderState) -> String {
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;
        let mut terminal = Terminal::new(TestBackend::new(60, 20)).unwrap();
        terminal
            .draw(|frame| crate::agent_tree::render::render_epic_pane(frame, frame.area(), state))
            .unwrap();
        crate::agent_tree::pane::buffer_to_string(terminal.backend().buffer())
    }

    fn notice(state: &RenderState) -> String {
        state
            .notice
            .as_ref()
            .map(|n| n.text().to_string())
            .unwrap_or_default()
    }

    /// PickOption, StartWritingAnAnswer, TypeIntoTheAnswer, SendAnswer:
    /// while writing every typed key is text, and Enter sends the pick and
    /// the text. Typing records no usage.
    // obligation: rule-failure.SwitchEpicPaneView.2
    #[test]
    fn a_digit_picks_t_types_and_enter_sends_both() {
        let mut state = deciding();
        press(&mut state, "2");
        press(&mut state, "t");
        state.usage.clear();
        typed(&mut state, "qs jk t1");
        press(&mut state, "Backspace");
        assert!(state.usage.is_empty(), "{:?}", state.usage);
        assert_eq!(state.focus, Focus::Decisions);

        assert_eq!(
            press(&mut state, "Enter"),
            request(1, Some(2), Some("qs jk t"))
        );
        assert!(!state.decisions.writing());
    }

    /// StopWritingAnAnswer keeps the draft; `t` goes on from it. A cursor
    /// move drops it (MoveDecisionsCursor). The draft alone is an answer.
    #[test]
    fn esc_stops_writing_and_keeps_the_draft() {
        let mut state = deciding();
        press(&mut state, "t");
        typed(&mut state, "drop");
        press(&mut state, "Esc");
        assert!(!state.decisions.writing());
        assert!(screen(&mut state).contains("Your answer: drop"));
        press(&mut state, "j");
        press(&mut state, "k");

        press(&mut state, "t");
        typed(&mut state, " it ");
        press(&mut state, "Esc");
        press(&mut state, "t");
        typed(&mut state, "now");
        assert_eq!(press(&mut state, "Enter"), request(1, None, Some("it now")));
    }

    /// PickOption: a digit with no option of that number does nothing; an
    /// item with no options takes only a typed answer. SendAnswer: Enter
    /// with neither says so.
    #[test]
    fn a_missing_option_does_nothing_and_an_empty_answer_says_so() {
        let mut state = deciding();
        press(&mut state, "3");
        assert!(state.usage.is_empty(), "{:?}", state.usage);
        assert_eq!(press(&mut state, "Enter"), KeyAction::Continue);
        assert!(
            notice(&state).contains("an option or a text"),
            "{}",
            notice(&state)
        );

        press(&mut state, "j");
        press(&mut state, "1");
        assert_eq!(press(&mut state, "Enter"), KeyAction::Continue);
        assert!(
            notice(&state).contains("an option or a text"),
            "{}",
            notice(&state)
        );
    }

    /// An answered item takes no keys but the cursor's.
    #[test]
    fn an_answered_item_takes_no_answer() {
        let mut state = epic_pane_state(KEY_BINDINGS, EpicId(1));
        adopt_epic_read(
            &mut state,
            Ok(view_with(vec![
                pane_item(1, 2, false),
                pane_item(2, 2, true),
            ])),
        );
        press(&mut state, "j");
        press(&mut state, "1");
        press(&mut state, "t");
        assert!(!state.decisions.writing());
        assert_eq!(press(&mut state, "Enter"), KeyAction::Continue);
        assert_eq!(notice(&state), "");
    }

    /// RefreshEpicPaneRows: a read that still lists the item unanswered
    /// keeps the pick, the draft and the writing; a read that shows it
    /// answered drops them; a read without it moves the cursor and drops
    /// them.
    #[test]
    fn reads_keep_an_answer_in_progress_only_while_its_item_waits() {
        let mut state = deciding();
        press(&mut state, "2");
        press(&mut state, "t");
        typed(&mut state, "so");
        adopt_epic_read(
            &mut state,
            Ok(view_with(vec![
                pane_item(1, 2, false),
                pane_item(2, 0, false),
            ])),
        );
        assert!(screen(&mut state).contains("Your answer: so▏"));
        assert_eq!(press(&mut state, "Enter"), request(1, Some(2), Some("so")));
        adopt_item_answer(&mut state, 1, Err("board gone".into()));

        adopt_epic_read(
            &mut state,
            Ok(view_with(vec![
                pane_item(2, 0, false),
                pane_item(1, 2, true),
            ])),
        );
        assert_eq!(state.decisions.selected().map(|i| i.id), Some(1));
        let shown = screen(&mut state);
        assert!(shown.contains("waiting for the orchestrator"), "{shown}");

        press(&mut state, "k");
        press(&mut state, "t");
        typed(&mut state, "x");
        adopt_epic_read(&mut state, Ok(view_with(vec![pane_item(1, 2, false)])));
        assert_eq!(state.decisions.selected().map(|i| i.id), Some(1));
        assert!(!state.decisions.writing());
        assert_eq!(press(&mut state, "Enter"), KeyAction::Continue);
        assert!(
            notice(&state).contains("an option or a text"),
            "{}",
            notice(&state)
        );
    }

    /// AnswerTaken and AnswerRefusedIsVisible. Enter while the answer is
    /// on its way does nothing.
    #[test]
    fn the_boards_reply_clears_the_answer_or_shows_the_refusal() {
        let mut state = deciding();
        press(&mut state, "1");
        assert_eq!(press(&mut state, "Enter"), request(1, Some(1), None));
        assert_eq!(press(&mut state, "Enter"), KeyAction::Continue);

        adopt_item_answer(
            &mut state,
            1,
            Ok(PaneItemAnswer::Refused {
                reason: "waiting item 1 is already resolved".into(),
            }),
        );
        adopt_epic_read(&mut state, Ok(view_with(vec![pane_item(1, 2, false)])));
        assert_eq!(
            notice(&state),
            "waiting item 1 is already resolved",
            "a read does not take the refusal back"
        );

        assert_eq!(press(&mut state, "Enter"), request(1, Some(1), None));
        adopt_item_answer(&mut state, 1, Ok(PaneItemAnswer::Accepted));
        assert_eq!(press(&mut state, "Enter"), KeyAction::Continue);
        assert!(
            notice(&state).contains("an option or a text"),
            "{}",
            notice(&state)
        );
    }

    /// Items 1 to n, each with two options; `answered` lists the answered ones.
    fn pane_of(n: i64, answered: &[i64]) -> RenderState {
        let mut state = epic_pane_state(KEY_BINDINGS, EpicId(1));
        adopt_epic_read(
            &mut state,
            Ok(view_with(
                (1..=n)
                    .map(|id| pane_item(id, 2, answered.contains(&id)))
                    .collect(),
            )),
        );
        state.focus = Focus::Decisions;
        state
    }

    fn selected(state: &RenderState) -> Option<i64> {
        state.decisions.selected().map(|i| i.id)
    }

    /// Moves the cursor `down` rows, answers the item there with option 1
    /// and lets the board take it.
    fn answer_taken_at(state: &mut RenderState, down: usize) {
        for _ in 0..down {
            press(state, "j");
        }
        let item = selected(state).expect("an item under the cursor");
        press(state, "1");
        assert_eq!(press(state, "Enter"), request(item, Some(1), None));
        adopt_item_answer(state, item, Ok(PaneItemAnswer::Accepted));
    }

    #[test]
    fn pending_answers_keep_their_own_destinations_in_either_reply_order() {
        for first in [1, 2] {
            let mut state = pane_of(3, &[]);
            for id in [1, 2] {
                press(&mut state, "1");
                assert_eq!(press(&mut state, "Enter"), request(id, Some(1), None));
                if id == 1 {
                    press(&mut state, "j");
                }
            }
            press(&mut state, "k");
            press(&mut state, "1");
            assert_eq!(press(&mut state, "Enter"), KeyAction::Continue);
            adopt_item_answer(&mut state, first, Ok(PaneItemAnswer::Accepted));
            assert_eq!(selected(&state), Some(if first == 1 { 2 } else { 1 }));
            adopt_item_answer(&mut state, 3 - first, Ok(PaneItemAnswer::Accepted));
            assert_eq!(selected(&state), Some(if first == 1 { 3 } else { 2 }));
        }
    }

    /// AnswerTaken: the cursor moves on to the next item that waits.
    #[test]
    fn a_taken_answer_moves_the_cursor_to_the_next_waiting_item() {
        let mut state = pane_of(3, &[]);
        answer_taken_at(&mut state, 1);
        assert_eq!(selected(&state), Some(3));

        let mut state = pane_of(4, &[2, 3]);
        answer_taken_at(&mut state, 0);
        assert_eq!(selected(&state), Some(4), "answered items are stepped over");
    }

    /// AnswerTaken: with no waiting item below, the nearest waiting one
    /// above; with none waiting, the row after, else the row before; a
    /// lone item keeps the cursor.
    #[test]
    fn a_taken_answer_falls_back_upward_then_to_any_neighbour() {
        let mut state = pane_of(4, &[3]);
        answer_taken_at(&mut state, 3);
        assert_eq!(selected(&state), Some(2));

        let mut state = pane_of(3, &[1, 3]);
        answer_taken_at(&mut state, 1);
        assert_eq!(selected(&state), Some(3));

        let mut state = pane_of(2, &[1]);
        answer_taken_at(&mut state, 1);
        assert_eq!(selected(&state), Some(1));

        let mut state = pane_of(1, &[]);
        answer_taken_at(&mut state, 0);
        assert_eq!(selected(&state), Some(1));
    }

    /// AnswerRefusedIsVisible keeps the cursor; a cursor the operator moved
    /// before the reply stays where they put it.
    #[test]
    fn a_refused_answer_or_a_moved_cursor_keeps_the_cursor() {
        let mut state = pane_of(3, &[]);
        press(&mut state, "1");
        assert_eq!(press(&mut state, "Enter"), request(1, Some(1), None));
        adopt_item_answer(&mut state, 1, Err("board gone".into()));
        assert_eq!(selected(&state), Some(1));

        let mut state = pane_of(3, &[]);
        press(&mut state, "1");
        assert_eq!(press(&mut state, "Enter"), request(1, Some(1), None));
        press(&mut state, "j");
        press(&mut state, "j");
        adopt_item_answer(&mut state, 1, Ok(PaneItemAnswer::Accepted));
        assert_eq!(selected(&state), Some(3));
    }

    // obligation: entity-fields.EpicPane
    #[test]
    fn one_read_fills_both_views_and_no_task_agent_is_the_panes_own() {
        let mut state = epic_pane_state(KEY_BINDINGS, EpicId(1));

        adopt_epic_read(&mut state, Ok(view_with(vec![pane_item(1, 2, true)])));

        assert_eq!(selected(&state), Some(1));
        assert_eq!(state.agents.rows().len(), 1);
        assert!(state.agents.rows().iter().all(|row| !row.is_own));
        assert_eq!(
            press(&mut state, "Enter"),
            KeyAction::JumpTo(test_tmux_window("task-9"))
        );
    }

    /// EpicPaneAgentsViewIsTheAgentsSection (E14): only the pane's own
    /// orchestrator is the own row, and Space on it does nothing.
    #[test]
    fn the_panes_own_orchestrator_is_its_own_row_and_inert() {
        use crate::agent_tree::render::agents::test_pane_epic;
        let orchestrator = |epic: u128| crate::hooks::wire::PaneOrchestrator {
            name: format!("orch {epic}"),
            tmux_window: format!("epic-{epic}"),
            epic: test_pane_epic(epic, &["Epic"]),
        };
        let mut state = epic_pane_state(KEY_BINDINGS, EpicId(1));
        let mut read = view();
        read.agents.orchestrators = vec![orchestrator(1), orchestrator(2)];

        adopt_epic_read(&mut state, Ok(read));

        let own: Vec<AgentRowId> = state
            .agents
            .rows()
            .iter()
            .filter(|row| row.is_own)
            .map(|row| row.id)
            .collect();
        assert_eq!(own, vec![AgentRowId::Orchestrator(EpicId(1))]);
        press(&mut state, "g");
        press(&mut state, "g");
        assert_eq!(
            state.agents.selected().map(|row| row.id),
            Some(AgentRowId::Orchestrator(EpicId(1)))
        );
        assert_eq!(press(&mut state, "Space"), KeyAction::Continue);
        assert_eq!(press(&mut state, "Enter"), KeyAction::Continue);
    }

    // obligation: rule-success.SwitchEpicPaneView
    #[test]
    fn switching_views_keeps_the_decision_and_draft() {
        let mut state = deciding();
        press(&mut state, "j");
        press(&mut state, "t");
        typed(&mut state, "yes");
        press(&mut state, "Esc");
        press(&mut state, "s");
        assert_eq!(state.focus, Focus::Agents);
        press(&mut state, "s");
        assert_eq!(press(&mut state, "Enter"), request(2, None, Some("yes")));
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
        adopt_epic_read(&mut state, Ok(view_with(vec![pane_item(1, 2, true)])));

        adopt_epic_read(&mut state, Err("board gone".into()));
        assert_eq!(state.agents.rows().len(), 1);
        assert_eq!(selected(&state), Some(1));
        assert_eq!(state.notice.as_ref().map(|n| n.text()), Some("board gone"));

        assert!(screen(&mut state).contains("STALE"));
        press(&mut state, "s");
        assert!(screen(&mut state).contains("STALE"));
        adopt_epic_read(&mut state, Ok(view()));
        assert!(state.notice.is_none());
        assert!(!screen(&mut state).contains("STALE"));
    }
}
