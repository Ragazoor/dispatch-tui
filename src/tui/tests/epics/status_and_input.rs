use super::*;

#[test]
// obligation: rule-success.MoveEpicForward
fn move_epic_status_forward() {
    let mut app = App::new(vec![]);
    app.board.epics = vec![make_epic(10)]; // starts as Backlog
    let cmds = app.update(Message::Epic(
        crate::tui::messages::EpicMessage::MoveStatus(EpicId(10), MoveDirection::Forward),
    ));
    assert_eq!(app.board.epics[0].status, TaskStatus::Done);
    assert!(cmds.iter().any(|c| matches!(
        c,
        Command::Epic(crate::tui::commands::EpicCommand::Persist {
            id: EpicId(10),
            status: Some(TaskStatus::Done),
            ..
        })
    )));
}

#[test]
// obligation: rule-success.MoveEpicBackward
fn move_epic_status_backward() {
    let mut app = App::new(vec![]);
    let mut epic = make_epic(10);
    epic.status = TaskStatus::Done;
    app.board.epics = vec![epic];
    let cmds = app.update(Message::Epic(
        crate::tui::messages::EpicMessage::MoveStatus(EpicId(10), MoveDirection::Backward),
    ));
    assert_eq!(app.board.epics[0].status, TaskStatus::Backlog);
    assert!(cmds.iter().any(|c| matches!(
        c,
        Command::Epic(crate::tui::commands::EpicCommand::Persist {
            id: EpicId(10),
            status: Some(TaskStatus::Backlog),
            ..
        })
    )));
}

#[test]
fn shift_l_key_on_epic_moves_status_forward() {
    let mut app = make_app_with_epic_selected();
    let cmds = app.handle_key(make_key(KeyCode::Char('L')));
    assert_eq!(app.board.epics[0].status, TaskStatus::Done);
    assert!(cmds.iter().any(|c| matches!(
        c,
        Command::Epic(crate::tui::commands::EpicCommand::Persist { .. })
    )));
}

#[test]
fn shift_h_key_on_backlog_epic_stays_backlog() {
    let mut app = make_app_with_epic_selected();
    let cmds = without_usage(app.handle_key(make_key(KeyCode::Char('H'))));
    // Already at Backlog, can't go backward
    assert_eq!(app.board.epics[0].status, TaskStatus::Backlog);
    assert!(cmds.is_empty());
}

#[test]
fn shift_h_on_done_epic_moves_to_backlog() {
    let mut app = App::new(vec![{
        let mut t = make_task(1, TaskStatus::Done);
        t.epic_id = Some(EpicId(10));
        t.completed_at = Some(chrono::Utc::now());
        t
    }]);
    let mut epic = make_epic(10);
    epic.status = TaskStatus::Done;
    app.board.epics = vec![epic];
    // Done epic → column 4
    app.selection_mut().set_column(4);
    app.selection_mut().set_row(4, 0);
    let cmds = app.handle_key(make_key(KeyCode::Char('H')));
    assert_eq!(app.board.epics[0].status, TaskStatus::Backlog);
    assert!(cmds.iter().any(|c| matches!(
        c,
        Command::Epic(crate::tui::commands::EpicCommand::Persist {
            id: EpicId(10),
            status: Some(TaskStatus::Backlog),
            ..
        })
    )));
}

#[test]
fn shift_e_key_starts_new_epic() {
    let mut app = make_app();
    let cmds = without_usage(app.handle_key(make_key(KeyCode::Char('E'))));
    assert!(cmds.is_empty(), "{cmds:?}");
    assert_eq!(app.input.mode, InputMode::InputEpicTitle);
}

#[test]
fn space_key_on_epic_from_board_enters_epic_view() {
    let mut app = make_app_with_epic_selected();
    app.handle_key(make_key(KeyCode::Char(' ')));
    assert!(matches!(
        app.board.view_mode,
        ViewMode::Epic {
            epic_id: EpicId(10),
            ..
        }
    ));
}

#[test]
fn e_key_in_epic_view_edits_epic() {
    let mut app = App::new(vec![]);
    app.board.epics = vec![make_epic(10)];
    app.board.view_mode = ViewMode::Epic {
        epic_id: EpicId(10),
        selection: BoardSelection::new_for_epic(),
        parent: Box::new(ViewMode::Board(BoardSelection::new())),
    };
    let cmds = without_usage(app.handle_key(make_key(KeyCode::Char('e'))));
    assert_eq!(cmds.len(), 1);
    assert!(
        matches!(&cmds[0], Command::Editor(crate::tui::commands::EditorCommand::PopOut(EditKind::EpicEdit(e, _))) if e.id == EpicId(10))
    );
}

#[test]
fn e_key_on_task_in_epic_view_edits_task_not_epic() {
    let mut app = App::new(vec![]);
    app.board.epics = vec![make_epic(10)];
    let mut subtask = make_task(1, TaskStatus::Backlog);
    subtask.epic_id = Some(EpicId(10));
    app.board.tasks = vec![subtask];
    app.update(Message::Epic(crate::tui::messages::EpicMessage::Enter(
        EpicId(10),
    )));

    // Cursor on the subtask in the Backlog column (col 1, row 0)
    app.selection_mut().set_column(1);
    app.selection_mut().set_row(1, 0);

    let cmds = without_usage(app.handle_key(make_key(KeyCode::Char('e'))));
    assert_eq!(cmds.len(), 1, "expected exactly one command");
    assert!(
        matches!(&cmds[0], Command::Editor(crate::tui::commands::EditorCommand::PopOut(EditKind::TaskEdit(t))) if t.id == TaskId(1)),
        "expected PopOutEditor(TaskEdit(task 1), got {:?}",
        cmds
    );
    assert_eq!(app.input.mode, InputMode::Normal);
}

#[test]
fn esc_in_epic_view_exits_to_board() {
    let mut app = App::new(vec![]);
    app.board.view_mode = ViewMode::Epic {
        epic_id: EpicId(10),
        selection: BoardSelection::new_for_epic(),
        parent: Box::new(ViewMode::Board(BoardSelection::new())),
    };
    app.handle_key(make_key(KeyCode::Esc));
    assert!(matches!(app.board.view_mode, ViewMode::Board(_)));
}

#[test]
fn epic_title_esc_cancels() {
    let mut app = App::new(vec![]);
    app.input.mode = InputMode::InputEpicTitle;
    app.input.set_buffer("partial".to_string());
    app.handle_key(make_key(KeyCode::Esc));
    assert_eq!(app.input.mode, InputMode::Normal);
    assert!(app.input.buffer.is_empty());
}

#[test]
fn epic_title_enter_with_text_advances_to_description() {
    let mut app = App::new(vec![]);
    app.input.mode = InputMode::InputEpicTitle;
    app.input.set_buffer("My Epic".to_string());
    app.handle_key(make_key(KeyCode::Enter));
    assert_eq!(app.input.mode, InputMode::InputEpicDescription);
    assert!(app.input.buffer.is_empty());
    assert_eq!(app.input.epic_draft.as_ref().unwrap().title, "My Epic");
}

#[test]
fn epic_title_enter_empty_cancels() {
    let mut app = App::new(vec![]);
    app.input.mode = InputMode::InputEpicTitle;
    app.input.buffer.clear();
    app.handle_key(make_key(KeyCode::Enter));
    assert_eq!(app.input.mode, InputMode::Normal);
}

#[test]
fn epic_description_submit_completes_creation() {
    let mut app = make_app();
    app.input.mode = InputMode::InputEpicDescription;
    app.input.epic_draft = Some(EpicDraft {
        title: "My Epic".to_string(),
        description: String::new(),
        parent_epic_id: None,
    });
    let cmds = app.update(Message::Editor(
        crate::tui::messages::EditorMessage::DescriptionResult("Some description".to_string()),
    ));
    // The description emits the Insert command
    assert!(cmds.iter().any(|c| matches!(
        c,
        Command::Epic(crate::tui::commands::EpicCommand::Insert(d))
            if d.title == "My Epic" && d.description == "Some description"
    )));
    // Mode should be reset to Normal
    assert_eq!(app.input.mode, InputMode::Normal);
}

#[test]
fn epic_text_input_char_appends() {
    let mut app = App::new(vec![]);
    app.input.mode = InputMode::InputEpicTitle;
    app.handle_key(make_key(KeyCode::Char('A')));
    app.handle_key(make_key(KeyCode::Char('b')));
    assert_eq!(app.input.buffer, "Ab");
}

#[test]
fn epic_text_input_backspace_removes() {
    let mut app = App::new(vec![]);
    app.input.mode = InputMode::InputEpicTitle;
    app.input.set_buffer("abc".to_string());
    app.handle_key(make_key(KeyCode::Backspace));
    assert_eq!(app.input.buffer, "ab");
}

#[test]
fn epic_text_input_unrecognized_key_is_noop() {
    let mut app = App::new(vec![]);
    app.input.mode = InputMode::InputEpicTitle;
    app.input.set_buffer("x".to_string());
    let cmds = app.handle_key(make_key(KeyCode::Tab));
    assert!(cmds.is_empty());
    assert_eq!(app.input.buffer, "x");
    assert_eq!(app.input.mode, InputMode::InputEpicTitle);
}

fn make_app_confirm_delete_epic() -> App {
    let mut app = make_app_with_epic_selected();
    app.input.mode = InputMode::ConfirmDeleteEpic(EpicId(10));
    app.status.message = Some("Delete epic \"Epic 10\"? [y/n]".to_string());
    app
}

#[test]
fn confirm_delete_epic_enters_mode_with_title() {
    let mut app = make_app_with_epic_selected();
    app.update(Message::Epic(
        crate::tui::messages::EpicMessage::ConfirmDelete,
    ));
    assert_eq!(app.input.mode, InputMode::ConfirmDeleteEpic(EpicId(10)));
    assert_eq!(
        app.status.message.as_deref(),
        Some("Delete epic \"Epic 10\"? [y/n]")
    );
}

#[test]
fn confirm_delete_epic_y_deletes() {
    let mut app = make_app_confirm_delete_epic();
    let cmds = app.handle_key(make_key(KeyCode::Char('y')));
    assert_eq!(app.input.mode, InputMode::Normal);
    assert!(app.status.message.is_none());
    assert!(app.board.epics.is_empty());
    assert!(cmds
        .iter()
        .any(|c| matches!(c, Command::Epic(crate::tui::commands::EpicCommand::Delete { id, .. }) if *id == EpicId(10))));
}

#[test]
fn confirm_delete_epic_uppercase_y_deletes() {
    let mut app = make_app_confirm_delete_epic();
    let cmds = app.handle_key(make_key(KeyCode::Char('Y')));
    assert_eq!(app.input.mode, InputMode::Normal);
    assert!(app.board.epics.is_empty());
    assert!(cmds
        .iter()
        .any(|c| matches!(c, Command::Epic(crate::tui::commands::EpicCommand::Delete { id, .. }) if *id == EpicId(10))));
}

#[test]
fn confirm_delete_epic_other_key_cancels() {
    let mut app = make_app_confirm_delete_epic();
    let cmds = without_usage(app.handle_key(make_key(KeyCode::Char('n'))));
    assert_eq!(app.input.mode, InputMode::Normal);
    assert!(app.status.message.is_none());
    assert_eq!(app.board.epics.len(), 1); // not deleted
    assert!(cmds.is_empty());
}

#[test]
fn confirm_delete_epic_for_an_epic_gone_from_the_board_deletes_nothing() {
    let mut app = App::new(vec![make_task(1, TaskStatus::Backlog)]);
    app.selection_mut().set_column(1);
    app.input.mode = InputMode::ConfirmDeleteEpic(EpicId(10));
    let cmds = without_usage(app.handle_key(make_key(KeyCode::Char('y'))));
    assert_eq!(app.input.mode, InputMode::Normal);
    assert!(cmds.is_empty());
    assert!(
        app.status
            .message
            .as_deref()
            .is_some_and(|m| m.contains("no longer on the board")),
        "got {:?}",
        app.status.message
    );
}

// obligation: rule-failure.MoveEpicForward.2
#[test]
fn explicit_close_needs_yes_to_stop_direct_agents() {
    for cancel in [KeyCode::Char('n'), KeyCode::Esc] {
        let mut task = make_task(5, TaskStatus::Running);
        task.epic_id = Some(EpicId(10));
        let mut app = App::new(vec![task]);
        app.board.epics = vec![make_epic(10)];
        let before = app.input.mode.clone();
        let ask = |app: &mut App| app.handle_move_epic_status(EpicId(10), MoveDirection::Forward);
        assert!(ask(&mut app).is_empty());
        assert_ne!(app.input.mode, before);
        for key in [KeyCode::Enter, KeyCode::Char('x'), KeyCode::Char('Y')] {
            app.handle_key(make_key(key));
            assert_ne!(app.input.mode, before);
            assert!(app.board.tasks[0].tmux_window.is_some());
        }
        app.handle_key(make_key(cancel));
        assert_eq!(app.input.mode, before);
        assert_eq!(app.board.epics[0].status, TaskStatus::Backlog);
        assert!(ask(&mut app).is_empty());
        app.handle_key(make_key(KeyCode::Char('y')));
        assert_eq!(app.board.epics[0].status, TaskStatus::Done);
        assert!(app.board.tasks[0].tmux_window.is_none());
    }
}

#[test]
fn explicit_close_alone_places_the_card_in_done() {
    let mut task = make_task(1, TaskStatus::Done);
    task.epic_id = Some(EpicId(10));
    let mut app = App::new(vec![task]);
    app.board.epics = vec![make_epic(10)];
    assert!(app.view().compute_epic_placements()[&EpicId(10)].appears_in(TaskStatus::Backlog));
    app.board.tasks.clear();
    app.board.epics[0].status = TaskStatus::Done;
    assert!(app.view().compute_epic_placements()[&EpicId(10)].appears_in(TaskStatus::Done));
}

// obligation: rule-failure.MoveEpicForward.1
// obligation: rule-failure.MoveEpicBackward.1
#[test]
fn moving_past_either_epic_column_does_nothing_even_with_a_live_agent() {
    let mut task = make_task(5, TaskStatus::Running);
    task.epic_id = Some(EpicId(10));
    let mut app = App::new(vec![task]);
    app.board.epics = vec![make_epic(10)];
    for (status, direction) in [
        (TaskStatus::Backlog, MoveDirection::Backward),
        (TaskStatus::Done, MoveDirection::Forward),
    ] {
        app.board.epics[0].status = status;
        let before = app.input.mode.clone();
        assert!(app
            .handle_move_epic_status(EpicId(10), direction)
            .is_empty());
        assert_eq!(app.input.mode, before);
        assert!(app.board.tasks[0].tmux_window.is_some());
    }
}
