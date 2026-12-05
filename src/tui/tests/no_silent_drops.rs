//! The board's unexpected cases say so instead of doing nothing or acting on
//! a default: a missing draft, a key with no handler, a second error.

use super::*;

fn inserts(cmds: &[Command]) -> usize {
    cmds.iter()
        .filter(|c| {
            matches!(
                c,
                Command::Task(crate::tui::commands::TaskCommand::Insert { .. })
                    | Command::Epic(crate::tui::commands::EpicCommand::Insert(_))
            )
        })
        .count()
}

#[test]
fn finishing_a_task_with_no_draft_creates_nothing_and_says_so() {
    let mut app = App::new(vec![]);
    app.input.task_draft = None;

    let cmds = app.finish_task_creation();

    assert_eq!(inserts(&cmds), 0, "{cmds:?}");
    assert!(app.status.message.is_some());
}

#[test]
fn an_epic_description_with_no_draft_creates_nothing_and_says_so() {
    let mut app = App::new(vec![]);
    app.input.mode = InputMode::InputEpicDescription;
    app.input.epic_draft = None;

    let cmds = app.handle_description_editor_result("about".to_string());

    assert_eq!(inserts(&cmds), 0, "{cmds:?}");
    assert_eq!(app.input.mode, InputMode::Normal);
    assert!(app.status.message.is_some());
}

#[test]
fn a_board_key_with_no_handler_says_so() {
    let mut app = App::new(vec![]);
    let binding = crate::keybindings::KeyBinding {
        namespace: crate::keybindings::KeyNamespace::BoardNormal,
        keys: &["F12"],
        context: None,
        action: "no_such_action",
        description: "",
        note: None,
        records_usage: false,
    };

    app.run_normal(&binding, "F12");

    assert!(
        app.status
            .message
            .as_deref()
            .is_some_and(|m| m.contains("no_such_action")),
        "got {:?}",
        app.status.message
    );
}

#[test]
fn a_second_error_does_not_hide_the_first() {
    let mut app = App::new(vec![]);
    app.update(Message::System(crate::tui::messages::SystemMessage::Error(
        "first".to_string(),
    )));
    app.update(Message::System(crate::tui::messages::SystemMessage::Error(
        "second".to_string(),
    )));

    let shown = app.error_popup().unwrap_or_default();
    assert!(
        shown.contains("first") && shown.contains("second"),
        "{shown}"
    );
    let buf = render_to_buffer(&mut app, 100, 30);
    assert!(buffer_contains(&buf, "first") && buffer_contains(&buf, "second"));
}

#[test]
fn the_error_popup_keeps_the_three_newest_distinct_errors() {
    let mut app = App::new(vec![]);
    for msg in ["a1", "b2", "b2", "c3", "d4", "d4"] {
        app.update(Message::System(crate::tui::messages::SystemMessage::Error(
            msg.to_string(),
        )));
    }
    assert_eq!(app.error_popup().as_deref(), Some("b2\n\nc3\n\nd4"));
}

/// An error whose own text holds a blank line is still one of the three.
#[test]
fn an_error_with_a_blank_line_in_it_counts_as_one_error() {
    let mut app = App::new(vec![]);
    for msg in ["first\n\nmore of first", "second", "third"] {
        app.update(Message::System(crate::tui::messages::SystemMessage::Error(
            msg.to_string(),
        )));
    }
    assert_eq!(
        app.error_popup().as_deref(),
        Some("first\n\nmore of first\n\nsecond\n\nthird")
    );
}
