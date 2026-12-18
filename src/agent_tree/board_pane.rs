//! `dispatch board-pane`'s loop: the side pane in the board orchestrator's
//! window (`docs/specs/epic-pane.allium`, E10-E13). Two views: the Agents
//! view, this machine's epic orchestrators that hold a slot, and the
//! Decisions view, the inbox. It reads the running board and writes only an
//! answer through it.

use std::path::Path;
use std::time::Duration;

use anyhow::Result;

use crate::agent_tree::epic_pane::{
    run_orchestrator_pane, spawn_answer_sender, OrchestratorPane, REFRESH_INTERVAL,
};
use crate::agent_tree::state::{Focus, Notice, RenderState};
use crate::hooks::wire::BoardPaneView;
use crate::process::RealProcessRunner;

type BoardReads = crate::agent_tree::pane::Feed<Result<BoardPaneView, String>>;

/// A fresh state for the board orchestrator's pane, on its Agents view
/// (`SplitBoardPaneOnLaunch`), whose switch key flips to Decisions and back.
pub(crate) fn board_pane_state(
    key_table: &'static [crate::keybindings::KeyBinding],
) -> RenderState {
    let mut state = RenderState::new(key_table);
    state.focus = Focus::Board;
    state.browse_focus = Focus::Board;
    state
}

/// Take one read of the board (`RefreshBoardPane`). A failed read keeps the
/// rows and the items and says why (`BoardPaneReadFailureKeepsLastRows`);
/// the next good read takes that notice back.
pub(crate) fn adopt_board_read(state: &mut RenderState, read: Result<BoardPaneView, String>) {
    state.record_board_read(read.is_ok());
    match read {
        Ok(view) => {
            state.board.adopt(&view);
            state.decisions.adopt(view.items);
            if view.decisions_request.is_some()
                && state.board.last_decisions_request != view.decisions_request
            {
                state.board.last_decisions_request = view.decisions_request;
                state.focus = Focus::Decisions;
                state.focus_chosen = true;
                state.pending_chord = None;
            } else {
                state.choose_first_focus(view.waiting > 0, Focus::Board);
            }
            if matches!(state.notice, Some(Notice::AgentList(_))) {
                state.notice = None;
            }
        }
        Err(reason) => state.notice = Some(Notice::AgentList(reason)),
    }
}

fn spawn_board_view_poller(
    port: u16,
    pane: Option<crate::models::PaneId>,
    every: Duration,
) -> (BoardReads, tokio::task::JoinHandle<()>) {
    let pane = pane.map(|p| p.to_string());
    let (reads, poller) = crate::agent_tree::run::spawn_board_poller(every, move || {
        let pane = pane.clone();
        async move {
            crate::hooks::fetch_board_pane_view(port, pane)
                .await
                .map_err(|e| format!("could not read the board at 127.0.0.1:{port}: {e:#}"))
        }
    });
    (crate::agent_tree::pane::Feed::new(reads), poller)
}

/// Take every board read that arrived since the last pass. A reader that
/// has stopped says so once. Whether anything arrived.
fn drain_board_reads(reads: &BoardReads, state: &mut RenderState) -> bool {
    let mut read_any = false;
    let stopped = reads.drain(|read| {
        read_any = true;
        adopt_board_read(state, read);
    });
    if stopped {
        adopt_board_read(state, Err(crate::agent_tree::pane::reader_stopped("board")));
    }
    read_any || stopped
}

/// Entry point for `dispatch board-pane`.
pub async fn run(data_dir: &Path, board_port: u16) -> Result<()> {
    let (reads, poller) =
        spawn_board_view_poller(board_port, crate::tmux::self_pane_id(), REFRESH_INTERVAL);
    let (answers, answer_sender) = spawn_answer_sender(board_port);
    let mut usage = crate::agent_tree::pane::PaneUsage::new(board_port);
    let key_table = crate::keybindings::load_key_table(
        data_dir,
        crate::keybindings::KeyTableReader::CompanionPane,
    )
    .table;
    let mut state = board_pane_state(key_table);
    let result = crate::agent_tree::pane::with_pane_terminal(|terminal| {
        run_orchestrator_pane(
            terminal,
            &mut state,
            &answers,
            &RealProcessRunner::default(),
            &mut usage,
            OrchestratorPane {
                drain: |state: &mut RenderState, _: &dyn crate::process::ProcessRunner| {
                    drain_board_reads(&reads, state)
                },
                render: crate::agent_tree::render::render_board_pane,
                resume: |_, _: &mut RenderState| {},
            },
        )
    });
    usage.flush();
    poller.abort();
    answer_sender.abort();
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_tree::keys::{handle_key, KeyAction};
    use crate::agent_tree::model::build_tree;
    use crate::agent_tree::pane::test_key_event;
    use crate::hooks::wire::{BoardPaneOrchestrator, EpicPaneAnswerRequest, EpicPaneItem};
    use crate::keybindings::KEY_BINDINGS;
    use crate::models::{test_tmux_window, EpicId};
    use ratatui::Terminal;

    fn item(id: i64) -> EpicPaneItem {
        EpicPaneItem {
            id,
            who: "ada".into(),
            about: format!("question {id}"),
            tried: "read it".into(),
            options: (1..=2)
                .map(|n| crate::models::ItemOption {
                    label: format!("choice {n}"),
                    leads_to: format!("outcome {n}"),
                    recommended: n == 1,
                })
                .collect(),
            recommendation: String::new(),
            answer: None,
            passed_on: None,
        }
    }

    fn view(waiting: usize) -> BoardPaneView {
        BoardPaneView {
            decisions_request: None,
            rows: vec![
                BoardPaneOrchestrator {
                    name: "ada".into(),
                    epic_title: "Payments".into(),
                    state: "working".into(),
                    waiting: 1,
                    tmux_window: Some("ada".into()),
                },
                BoardPaneOrchestrator {
                    name: "bo".into(),
                    epic_title: "Search".into(),
                    state: "down".into(),
                    waiting: 0,
                    tmux_window: None,
                },
            ],
            slots_taken: 2,
            limit: 4,
            items: vec![item(1)],
            groups: vec![crate::models::InboxGroupLabel {
                kind: crate::models::InboxGroupKind::Epic(EpicId(1)),
                header: Some("Payments".into()),
            }],
            waiting,
        }
    }

    fn press(state: &mut RenderState, key: &str) -> KeyAction {
        handle_key(state, &build_tree(Path::new(""), &[]), test_key_event(key))
    }

    /// E13: an item that waits on the operator opens the Decisions view; an
    /// open item the board orchestrator has yet to pass on does not.
    #[test]
    fn the_pane_opens_on_decisions_only_when_an_item_waits_on_the_operator() {
        let mut state = board_pane_state(KEY_BINDINGS);
        adopt_board_read(&mut state, Ok(view(1)));
        assert_eq!(state.focus, Focus::Decisions);

        let mut state = board_pane_state(KEY_BINDINGS);
        adopt_board_read(&mut state, Ok(view(0)));
        assert_eq!(state.focus, Focus::Board);
        adopt_board_read(&mut state, Ok(view(1)));
        assert_eq!(state.focus, Focus::Board, "a later read never moves it");
    }

    // obligation: rule-success.OpenBoardDecisions
    #[test]
    fn inbox_requests_choose_decisions_once_each_even_when_empty() {
        let mut state = board_pane_state(KEY_BINDINGS);
        let request = |id: &str| {
            Ok(BoardPaneView {
                decisions_request: Some(id.into()),
                ..Default::default()
            })
        };
        adopt_board_read(&mut state, request("first"));
        assert_eq!(state.focus, Focus::Decisions);
        press(&mut state, "s");
        adopt_board_read(&mut state, request("first"));
        assert_eq!(state.focus, Focus::Board);
        adopt_board_read(&mut state, request("again"));
        assert_eq!(state.focus, Focus::Decisions);
    }

    /// SwitchBoardPaneView: `s` flips between the two views; there is no
    /// Epic view.
    #[test]
    fn s_flips_between_the_two_views() {
        let mut state = board_pane_state(KEY_BINDINGS);
        adopt_board_read(&mut state, Ok(view(0)));
        press(&mut state, "s");
        assert_eq!(state.focus, Focus::Decisions);
        press(&mut state, "s");
        assert_eq!(state.focus, Focus::Board);
    }

    /// JumpFromBoardPane: Space on a live row jumps; on a down row it does
    /// nothing and records nothing.
    #[test]
    fn space_jumps_to_a_live_orchestrator_only() {
        let mut state = board_pane_state(KEY_BINDINGS);
        adopt_board_read(&mut state, Ok(view(0)));
        assert_eq!(
            press(&mut state, "Space"),
            KeyAction::JumpTo(test_tmux_window("ada"))
        );
        press(&mut state, "j");
        state.usage.clear();
        assert_eq!(press(&mut state, "Space"), KeyAction::Continue);
        assert!(state.usage.is_empty(), "{:?}", state.usage);
    }

    /// BoardDecisionsViewIsTheInbox: the Decisions view's keys answer as the
    /// operator.
    #[test]
    fn the_decisions_view_sends_the_operators_answer() {
        let mut state = board_pane_state(KEY_BINDINGS);
        adopt_board_read(&mut state, Ok(view(1)));
        press(&mut state, "2");
        assert_eq!(
            press(&mut state, "Enter"),
            KeyAction::AnswerItem(EpicPaneAnswerRequest {
                item_id: 1,
                option: Some(2),
                text: None,
            })
        );
    }

    /// BoardPaneReadFailureKeepsLastRows.
    #[test]
    fn a_failed_read_keeps_the_rows_and_says_why_until_a_read_succeeds() {
        let mut state = board_pane_state(KEY_BINDINGS);
        adopt_board_read(&mut state, Ok(view(0)));
        adopt_board_read(&mut state, Err("board gone".into()));
        assert_eq!(state.board.rows().len(), 2);
        assert_eq!(state.notice.as_ref().map(|n| n.text()), Some("board gone"));
        adopt_board_read(&mut state, Ok(view(0)));
        assert!(state.notice.is_none());
    }

    /// The pane as drawn on each view.
    #[test]
    fn each_view_draws_in_the_pane() {
        use ratatui::backend::TestBackend;
        let mut state = board_pane_state(KEY_BINDINGS);
        adopt_board_read(&mut state, Ok(view(0)));
        let draw = |state: &mut RenderState| {
            let mut terminal = Terminal::new(TestBackend::new(48, 16)).unwrap();
            terminal
                .draw(|frame| {
                    crate::agent_tree::render::render_board_pane(frame, frame.area(), state)
                })
                .unwrap();
            crate::agent_tree::pane::buffer_to_string(terminal.backend().buffer())
        };
        let agents = draw(&mut state);
        assert!(agents.contains("2 of 4 slots free"), "{agents}");
        press(&mut state, "s");
        let decisions = draw(&mut state);
        assert!(decisions.contains("│Payments"), "{decisions}");
        assert!(decisions.contains("! #1 ada question 1"), "{decisions}");
        adopt_board_read(&mut state, Err("board gone".into()));
        assert!(draw(&mut state).contains("STALE"));
        press(&mut state, "s");
        assert!(draw(&mut state).contains("STALE"));
        adopt_board_read(&mut state, Ok(view(0)));
        assert!(!draw(&mut state).contains("STALE"));
    }
}
