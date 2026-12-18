//! JumpToInbox and the status bar segment (board-layout.allium).

use super::*;
use crate::models::{ItemAnswer, ItemOption, OrchestrationBoard, WaitingItem};
use crate::tui::commands::EpicCommand;
use crate::tui::messages::EpicMessage;
use crate::tui::types::Lens;
use chrono::TimeZone;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

const HERE: &str = "here";

fn item(id: i64, epic: Option<u128>, minute: u32) -> WaitingItem {
    WaitingItem {
        id,
        epic_id: epic.map(EpicId),
        host: HERE.to_string(),
        task_id: None,
        about: format!("question {id}"),
        tried: format!("tried {id}"),
        recommendation: String::new(),
        options: vec![
            ItemOption {
                label: "rebase".into(),
                leads_to: "it lands today".into(),
                recommended: true,
            },
            ItemOption {
                label: "wait".into(),
                leads_to: "it waits a day".into(),
                recommended: false,
            },
        ],
        answer: None,
        raised_at: chrono::Utc
            .with_ymd_and_hms(2026, 12, 11, 9, minute, 0)
            .unwrap(),
        notified_at: Some(
            chrono::Utc
                .with_ymd_and_hms(2026, 12, 11, 9, minute, 0)
                .unwrap(),
        ),
        resolved_at: None,
    }
}

fn answered(mut i: WaitingItem) -> WaitingItem {
    i.answer = Some(ItemAnswer {
        at: i.raised_at,
        option: Some(2),
        text: None,
        by: crate::models::AnsweredBy::Operator,
        rule: None,
    });
    i
}

fn refresh(app: &mut App, board: OrchestrationBoard) {
    app.update(Message::Epic(EpicMessage::OrchestrationRefreshed(
        Box::new(board),
    )));
}

// obligation: rule-success.JumpToInbox
#[test]
fn i_requests_decisions_from_every_lens_without_leaving_the_epic() {
    let mut app = App::new(vec![]);
    app.board.epics = vec![make_epic(10)];
    for nested in [false, true] {
        if nested {
            app.update(Message::Epic(EpicMessage::Enter(EpicId(10))));
        }
        for lens in [Lens::Flat, Lens::FlatActive, Lens::Orchestrators] {
            cycle_lens_to(&mut app, lens);
            let cmds = without_usage(
                app.handle_key(KeyEvent::new(KeyCode::Char('I'), KeyModifiers::SHIFT)),
            );
            assert_eq!(app.current_epic_id(), nested.then_some(EpicId(10)));
            assert_eq!(app.filter.lens, lens);
            assert!(matches!(
                cmds.as_slice(),
                [Command::Epic(EpicCommand::OpenBoardOrchestrator(
                    crate::tui::BoardOrchestratorTarget::Decisions
                ))]
            ));
        }
    }
}

fn status_row(app: &mut App, width: u16) -> String {
    let buf = render_to_buffer(app, width, 12);
    buffer_line(&buf, buf.area.bottom() - 1)
        .trim_end()
        .to_owned()
}

/// OnEveryView: "N waiting · M down · running/limit", waiting yellow bold
/// and down red bold, at the right end of the bar on the flat board.
#[test]
fn the_segment_counts_waiting_down_and_slots() {
    let mut app = App::new(vec![
        epic_task(1, 10, TaskStatus::Backlog),
        epic_task(2, 20, TaskStatus::Backlog),
    ]);
    app.board.epics = vec![make_epic(10), make_epic(20)];
    refresh(
        &mut app,
        OrchestrationBoard {
            orchestrations: vec![
                super::orchestrator_view::switch(10),
                super::orchestrator_view::switch(20),
            ],
            orchestrators: vec![
                super::orchestrator_view::orchestrator(10, true),
                super::orchestrator_view::orchestrator(20, false),
            ],
            open_items: vec![
                item(1, Some(10), 0),
                item(2, None, 1),
                answered(item(3, Some(10), 2)),
            ],
            ..OrchestrationBoard::default()
        },
    );
    let row = status_row(&mut app, 140);
    assert!(row.ends_with("2 waiting · 1 down · 2/4"), "{row}");
    let buf = render_to_buffer(&mut app, 140, 12);
    let y = buf.area.bottom() - 1;
    let x = (0..140)
        .find(|x| {
            buf[(*x, y)].symbol() == "2"
                && buf[(*x + 1, y)].symbol() == " "
                && buf[(*x + 2, y)].symbol() == "w"
        })
        .unwrap();
    assert_eq!(buf[(x, y)].fg, crate::palette::YELLOW);
    assert!(buf[(x, y)]
        .modifier
        .contains(ratatui::style::Modifier::BOLD));
    let x = (0..140)
        .find(|x| buf[(*x, y)].symbol() == "1" && buf[(*x + 2, y)].symbol() == "d")
        .unwrap();
    assert_eq!(buf[(x, y)].fg, crate::palette::RED);
}

/// "Status Bar Segment": the board orchestrator's name and state open the
/// segment, muted.
#[test]
fn the_segment_opens_with_the_board_orchestrators_name_and_state() {
    let mut app = App::new(vec![]);
    refresh(
        &mut app,
        OrchestrationBoard {
            board_orchestrator: Some(crate::models::BoardOrchestrator {
                dispatch_session_id: None,
                id: 1,
                host: HERE.to_string(),
                name: "ines".into(),
                tmux_window: None,
                started_at: None,
                restarted_once: false,
                session_died: false,
                last_turn_at: None,
                restart_asked_at: None,
                operator_opened: false,
            }),
            ..OrchestrationBoard::default()
        },
    );
    let row = status_row(&mut app, 120);
    assert!(row.ends_with("ines resting · 0/4"), "{row}");
    let buf = render_to_buffer(&mut app, 120, 12);
    let y = buf.area.bottom() - 1;
    let x = (0..120)
        .find(|x| buf[(*x, y)].symbol() == "i" && buf[(*x + 1, y)].symbol() == "n")
        .unwrap();
    assert_eq!(buf[(x, y)].fg, crate::palette::MUTED);
}

/// A part at zero is left out; running/limit always shows.
#[test]
fn the_segment_leaves_out_parts_at_zero() {
    let mut app = App::new(vec![]);
    let row = status_row(&mut app, 120);
    assert!(row.ends_with(" 0/4"), "{row}");
    assert!(!row.contains("waiting") && !row.contains("down"), "{row}");
}

/// OnEveryView in a dialog: the prompt keeps its room, and on a narrow
/// line the segment gives way from its left.
#[test]
fn a_dialog_prompt_wins_over_the_segment() {
    let mut app = App::new(vec![]);
    refresh(
        &mut app,
        OrchestrationBoard {
            open_items: vec![item(1, Some(10), 0)],
            ..OrchestrationBoard::default()
        },
    );
    app.input.mode = InputMode::ConfirmQuit;
    let wide = status_row(&mut app, 120);
    assert!(wide.starts_with("Quit dispatch?"), "{wide}");
    assert!(wide.ends_with("1 waiting · 0/4"), "{wide}");
    let prompt = wide
        .split("  ")
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_string();
    let narrow = status_row(&mut app, u16::try_from(prompt.chars().count() + 6).unwrap());
    assert!(narrow.starts_with(&prompt), "{narrow}");
    assert!(narrow.ends_with("0/4"), "{narrow}");
    assert!(!narrow.contains("waiting"), "{narrow}");
}
