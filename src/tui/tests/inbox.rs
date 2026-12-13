//! The inbox lens and the status bar segment (`board-layout.allium`,
//! "Inbox", "Status Bar Segment", JumpToInbox; `board-orchestrator.allium:
//! InboxLens`, `BoardOrchestratorStatusSegment`).

use super::*;
use crate::models::{ItemAnswer, ItemOption, OrchestrationBoard, WaitingItem};
use crate::tui::commands::EpicCommand;
use crate::tui::messages::EpicMessage;
use crate::tui::types::Lens;
use chrono::TimeZone;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

const HERE: &str = "here";

fn item(id: i64, epic: Option<i64>, minute: u32) -> WaitingItem {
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

fn key(app: &mut App, code: KeyCode) -> Vec<Command> {
    let mods = match code {
        KeyCode::Char(c) if c.is_ascii_uppercase() => KeyModifiers::SHIFT,
        KeyCode::BackTab => KeyModifiers::SHIFT,
        _ => KeyModifiers::NONE,
    };
    without_usage(app.handle_key(KeyEvent::new(code, mods)))
}

fn type_text(app: &mut App, text: &str) {
    for c in text.chars() {
        key(app, KeyCode::Char(c));
    }
}

fn refresh(app: &mut App, board: OrchestrationBoard) {
    app.update(Message::Epic(EpicMessage::OrchestrationRefreshed(
        Box::new(board),
    )));
}

fn inbox_app(items: Vec<WaitingItem>) -> App {
    let mut app = App::new(vec![]);
    app.board.epics = vec![
        make_epic_with_title(10, "Payments"),
        make_epic_with_title(20, "Search"),
    ];
    app.set_local_host_id(HERE.to_string());
    refresh(
        &mut app,
        OrchestrationBoard {
            open_items: items,
            ..OrchestrationBoard::default()
        },
    );
    key(&mut app, KeyCode::Char('I'));
    app
}

fn listed(app: &App) -> Vec<i64> {
    app.inbox.section.items().iter().map(|i| i.id).collect()
}

fn screen(app: &mut App, width: u16, height: u16) -> String {
    let buf = render_to_buffer(app, width, height);
    let area = buf.area;
    (area.top()..area.bottom())
        .map(|y| {
            let line: String = (area.left()..area.right())
                .map(|x| buf[(x, y)].symbol())
                .collect();
            line.trim_end().to_string()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// FourthLens: Tab steps flat, flat active, orchestrators, inbox, and
/// wraps; BackTab steps back.
#[test]
fn the_inbox_is_the_fourth_stop_of_tab() {
    let mut app = App::new(vec![]);
    let mut seen = vec![app.filter.lens];
    for _ in 0..4 {
        key(&mut app, KeyCode::Tab);
        seen.push(app.filter.lens);
    }
    assert_eq!(
        seen,
        vec![
            Lens::Flat,
            Lens::FlatActive,
            Lens::Orchestrators,
            Lens::Inbox,
            Lens::Flat
        ]
    );
    key(&mut app, KeyCode::BackTab);
    assert_eq!(app.filter.lens, Lens::Inbox);
}

/// JumpToInbox: I leaves an epic view for the main board on the inbox lens.
#[test]
fn i_jumps_to_the_inbox_from_an_epic_view() {
    let mut app = App::new(vec![]);
    app.board.epics = vec![make_epic(10)];
    app.update(Message::Epic(EpicMessage::Enter(EpicId(10))));
    key(&mut app, KeyCode::Char('I'));
    assert_eq!(app.filter.lens, Lens::Inbox);
    assert!(app.current_epic_id().is_none());
    assert!(app.view().inbox_view());
}

/// FourthLens: inside an epic view the inbox lens reads as flat.
#[test]
fn inside_an_epic_view_the_inbox_lens_reads_as_flat() {
    let mut app = App::new(vec![epic_task(1, 10, TaskStatus::Backlog)]);
    app.board.epics = vec![make_epic(10)];
    cycle_lens_to(&mut app, Lens::Inbox);
    app.update(Message::Epic(EpicMessage::Enter(EpicId(10))));
    assert!(!app.view().inbox_view());
    assert_eq!(app.view().tasks_for_current_view().len(), 1);
}

/// "Inbox": own items first, then each epic's, the epics by their oldest
/// item, waiting items before answered ones.
#[test]
fn the_inbox_lists_own_items_then_epics_by_their_oldest_item() {
    let app = inbox_app(vec![
        item(1, Some(20), 5),
        answered(item(2, Some(10), 1)),
        item(3, Some(10), 7),
        item(4, None, 30),
    ]);
    assert_eq!(listed(&app), vec![4, 3, 2, 1]);
}

/// "Inbox": the lens draws no cards, and a key that acts on the selection
/// does nothing there, the selection kept.
#[test]
fn the_inbox_draws_no_cards_and_keeps_the_selection() {
    let mut app = App::new(vec![make_task(1, TaskStatus::Backlog)]);
    app.update(Message::Task(
        crate::tui::messages::TaskMessage::ToggleSelect(TaskId(1)),
    ));
    key(&mut app, KeyCode::Char('I'));
    assert!(app.view().tasks_for_current_view().is_empty());
    assert!(TaskStatus::ALL
        .iter()
        .all(|s| app.view().column_items_for_status(*s).is_empty()));
    let cmds = key(&mut app, KeyCode::Char('L'));
    assert!(cmds.is_empty(), "{cmds:?}");
    assert_eq!(app.select.tasks.len(), 1);
}

/// PickOption and SendAnswer, in the inbox: a digit picks, t types, Enter sends
/// the operator's answer.
#[test]
fn a_picked_option_and_a_typed_text_are_sent_as_the_answer() {
    let mut app = inbox_app(vec![item(1, Some(10), 0), item(2, Some(10), 1)]);
    key(&mut app, KeyCode::Char('j'));
    key(&mut app, KeyCode::Char('2'));
    key(&mut app, KeyCode::Char('t'));
    type_text(&mut app, "after lunch");
    key(&mut app, KeyCode::Backspace);
    let cmds = key(&mut app, KeyCode::Enter);
    assert!(
        matches!(
            cmds.as_slice(),
            [Command::Epic(EpicCommand::AnswerItem {
                item: 2,
                option: Some(2),
                text: Some(t),
            })] if t == "after lunc"
        ),
        "{cmds:?}"
    );
}

/// Typing takes every character, I and q included, until Esc stops it.
#[test]
fn typing_takes_board_keys_as_text_until_esc() {
    let mut app = inbox_app(vec![item(1, Some(10), 0)]);
    key(&mut app, KeyCode::Char('t'));
    type_text(&mut app, "Iq");
    assert_eq!(app.filter.lens, Lens::Inbox);
    assert!(!app.should_quit);
    key(&mut app, KeyCode::Esc);
    assert!(!app.inbox.section.writing());
    let cmds = key(&mut app, KeyCode::Enter);
    assert!(
        matches!(
            cmds.as_slice(),
            [Command::Epic(EpicCommand::AnswerItem {
                item: 1,
                option: None,
                text: Some(t),
            })] if t == "Iq"
        ),
        "{cmds:?}"
    );
}

/// SendAnswer's refusals, in the inbox: no option and no text sends nothing and says
/// why; an answered item takes no pick and no send.
#[test]
fn an_empty_answer_or_an_answered_item_sends_nothing() {
    let mut app = inbox_app(vec![item(1, Some(10), 0), answered(item(2, Some(10), 1))]);
    assert!(key(&mut app, KeyCode::Enter).is_empty());
    assert!(app
        .status
        .message
        .as_deref()
        .is_some_and(|m| m.contains("an answer needs an option or a text")));
    key(&mut app, KeyCode::Char('j'));
    key(&mut app, KeyCode::Char('1'));
    assert!(key(&mut app, KeyCode::Enter).is_empty());
}

/// A refused write keeps the answer, so it can be sent again; a taken one
/// clears it.
#[test]
fn a_refused_answer_is_kept_for_another_send() {
    let mut app = inbox_app(vec![item(1, Some(10), 0)]);
    key(&mut app, KeyCode::Char('1'));
    assert_eq!(key(&mut app, KeyCode::Enter).len(), 1);
    app.update(Message::Epic(EpicMessage::InboxAnswered {
        item: 1,
        error: Some("refused".into()),
    }));
    // Any key closes the error popup.
    key(&mut app, KeyCode::Esc);
    assert_eq!(key(&mut app, KeyCode::Enter).len(), 1);
}

fn inbox_cursor(app: &App) -> Option<i64> {
    app.inbox.section.selected().map(|i| i.id)
}

/// AnswerTaken in the inbox: the cursor moves on to the next waiting item,
/// whether the read that sorts the answered item last in its group lands
/// before the store's reply or after it.
#[test]
fn a_taken_answer_moves_the_inbox_cursor_to_the_next_waiting_item() {
    for read_first in [true, false] {
        let items = || {
            vec![
                item(1, Some(10), 0),
                item(2, Some(10), 1),
                item(3, Some(10), 2),
            ]
        };
        let mut app = inbox_app(items());
        assert_eq!(inbox_cursor(&app), Some(1));
        key(&mut app, KeyCode::Char('1'));
        assert_eq!(key(&mut app, KeyCode::Enter).len(), 1);
        let mut read = items();
        read[0] = answered(read[0].clone());
        let read = OrchestrationBoard {
            open_items: read,
            ..OrchestrationBoard::default()
        };
        if read_first {
            refresh(&mut app, read.clone());
            assert_eq!(listed(&app), vec![2, 3, 1]);
        }
        app.update(Message::Epic(EpicMessage::InboxAnswered {
            item: 1,
            error: None,
        }));
        refresh(&mut app, read);
        assert_eq!(inbox_cursor(&app), Some(2), "read first: {read_first}");
    }
}

/// AnswerTaken in the inbox, on the last waiting item: the cursor goes to
/// the nearest waiting item above it.
#[test]
fn the_last_answer_in_the_inbox_moves_the_cursor_up() {
    let mut app = inbox_app(vec![item(1, Some(10), 0), item(2, Some(10), 1)]);
    key(&mut app, KeyCode::Char('j'));
    key(&mut app, KeyCode::Char('1'));
    assert_eq!(key(&mut app, KeyCode::Enter).len(), 1);
    app.update(Message::Epic(EpicMessage::InboxAnswered {
        item: 2,
        error: None,
    }));
    assert_eq!(inbox_cursor(&app), Some(1));
}

/// ListAndDetail: the list with its groups on the left, the selected item,
/// its options and the answer row on the right; the segment and the badge
/// in the status bar.
#[test]
fn snapshot_inbox_lens() {
    let mut own = item(4, None, 30);
    own.options.clear();
    own.recommendation = "raise the limit to 5".into();
    own.about = "the limit is full".into();
    let mut app = inbox_app(vec![
        item(1, Some(20), 5),
        answered(item(2, Some(10), 1)),
        item(3, Some(10), 7),
        own,
    ]);
    key(&mut app, KeyCode::Char('j'));
    key(&mut app, KeyCode::Char('1'));
    insta::assert_snapshot!(screen(&mut app, 100, 18));
}

/// WorksWithoutItsSession, DecisionsViewEmptyStates: no items, no session.
#[test]
fn snapshot_empty_inbox() {
    let mut app = inbox_app(vec![]);
    insta::assert_snapshot!(screen(&mut app, 80, 10));
}

fn status_row(app: &mut App, width: u16) -> String {
    screen(app, width, 12)
        .lines()
        .last()
        .unwrap_or_default()
        .to_string()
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
    app.set_local_host_id(HERE.to_string());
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
    app.set_local_host_id(HERE.to_string());
    refresh(
        &mut app,
        OrchestrationBoard {
            board_orchestrator: Some(crate::models::BoardOrchestrator {
                id: 1,
                host: HERE.to_string(),
                name: "ines".into(),
                tmux_window: None,
                started_at: None,
                restarted_once: false,
                session_died: false,
                last_turn_at: None,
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
    app.set_local_host_id(HERE.to_string());
    let row = status_row(&mut app, 120);
    assert!(row.ends_with(" 0/4"), "{row}");
    assert!(!row.contains("waiting") && !row.contains("down"), "{row}");
}

/// OnEveryView in a dialog: the prompt keeps its room, and on a narrow
/// line the segment gives way from its left.
#[test]
fn a_dialog_prompt_wins_over_the_segment() {
    let mut app = App::new(vec![]);
    app.set_local_host_id(HERE.to_string());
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

/// The segment on the inbox shows on the inbox too, beside the [inbox]
/// badge.
#[test]
fn the_inbox_badge_names_the_lens() {
    let mut app = inbox_app(vec![]);
    let row = status_row(&mut app, 120);
    assert!(row.contains("[inbox]"), "{row}");
}

/// The render-panic policy: the inbox draws at any size.
#[test]
fn a_tiny_board_draws_the_inbox_without_panicking() {
    let mut app = inbox_app(vec![item(1, Some(10), 0), item(2, None, 1)]);
    key(&mut app, KeyCode::Char('t'));
    type_text(&mut app, "a long answer");
    for (width, height) in [(0, 0), (1, 1), (5, 3), (12, 4), (30, 8)] {
        render_to_buffer(&mut app, width, height);
    }
}

/// The list follows the reload even when only a task changed: the item
/// names its task's agent.
#[test]
fn the_inbox_follows_a_reload_that_names_the_agent() {
    let mut task_item = item(1, Some(10), 0);
    task_item.task_id = Some(TaskId(7));
    let mut app = inbox_app(vec![task_item.clone()]);
    assert_eq!(app.inbox.section.items()[0].who, "#7");
    let mut task = epic_task(7, 10, TaskStatus::Running);
    task.agent_name = Some("ada".into());
    app.board.tasks = vec![task];
    refresh(
        &mut app,
        OrchestrationBoard {
            open_items: vec![task_item],
            ..OrchestrationBoard::default()
        },
    );
    assert_eq!(app.inbox.section.items()[0].who, "ada");
}

fn answered_by_board(mut i: WaitingItem, rule: &str) -> WaitingItem {
    i = answered(i);
    if let Some(a) = i.answer.as_mut() {
        a.by = crate::models::AnsweredBy::BoardOrchestrator;
        a.rule = Some(rule.to_string());
    }
    i
}

/// "Inbox": the board orchestrator's answers come last under "Answered by
/// <name>", each with its rule; its detail says who answered under which
/// rule.
#[test]
fn the_board_orchestrators_answers_are_listed_last_with_their_rule() {
    let mut app = App::new(vec![]);
    app.board.epics = vec![make_epic_with_title(10, "Payments")];
    app.set_local_host_id(HERE.to_string());
    refresh(
        &mut app,
        OrchestrationBoard {
            open_items: vec![
                answered_by_board(item(1, Some(10), 1), "board.md:3 \"rebase\""),
                item(2, Some(10), 5),
            ],
            board_orchestrator: Some(crate::models::BoardOrchestrator {
                id: 1,
                host: HERE.into(),
                name: "ines".into(),
                tmux_window: None,
                started_at: None,
                restarted_once: false,
                session_died: false,
                last_turn_at: None,
                operator_opened: false,
            }),
            ..OrchestrationBoard::default()
        },
    );
    key(&mut app, KeyCode::Char('I'));

    assert_eq!(listed(&app), vec![2, 1]);
    key(&mut app, KeyCode::Char('j'));
    let s = screen(&mut app, 140, 18);
    let answered_at = s.find("Answered by ines").expect(&s);
    assert!(s.find("Payments").expect(&s) < answered_at, "{s}");
    assert!(s.contains("question 1 · board.md:3"), "{s}");
    assert!(
        s.contains("Answered by the board orchestrator under board.md:3"),
        "{s}"
    );
}

/// "Inbox": before the board orchestrator's row exists the header names it
/// by its role.
#[test]
fn the_answered_group_has_a_header_before_the_row_exists() {
    let mut app = inbox_app(vec![answered_by_board(
        item(1, Some(10), 1),
        "general.md:1",
    )]);

    let s = screen(&mut app, 120, 14);

    assert!(s.contains("Answered by the board orchestrator"), "{s}");
}

/// "Inbox": a passed-on item shows the reason of its pass-on.
#[test]
fn a_passed_on_item_shows_its_reason() {
    let mut app = App::new(vec![]);
    app.board.epics = vec![make_epic_with_title(10, "Payments")];
    app.set_local_host_id(HERE.to_string());
    refresh(
        &mut app,
        OrchestrationBoard {
            open_items: vec![item(1, Some(10), 1)],
            passed_on: [(1, "no rule covers dropping a column".to_string())].into(),
            ..OrchestrationBoard::default()
        },
    );
    key(&mut app, KeyCode::Char('I'));

    let s = screen(&mut app, 140, 18);

    assert!(
        s.contains("Passed on: no rule covers dropping a column"),
        "{s}"
    );
}

/// "Inbox": an answer recorded from the board orchestrator's chat stays in
/// its epic's group and says where it was given.
#[test]
fn a_dialog_answer_says_it_came_from_the_chat() {
    let mut chat = answered(item(1, Some(10), 1));
    if let Some(a) = chat.answer.as_mut() {
        a.by = crate::models::AnsweredBy::OperatorInBoardChat;
    }
    let mut app = inbox_app(vec![chat]);

    let s = screen(&mut app, 140, 14);

    assert!(
        s.contains("Answered by you in the board orchestrator's chat"),
        "{s}"
    );
    assert!(!s.contains("Answered by the board orchestrator"), "{s}");
}
