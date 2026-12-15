//! Tests for the move-task-to-epic tree picker (the `m` key on a task card).

use super::*;
use crate::models::{EpicId, TaskId, TaskStatus};
use crate::tui::messages::TaskMessage;
use crossterm::event::KeyCode;

/// Build a `MoveTaskPickerState` for `task_id` with a default tree state.
fn make_move_task_picker(task_id: TaskId) -> crate::tui::MoveTaskPickerState {
    crate::tui::MoveTaskPickerState {
        task_id,
        batch: vec![],
        tree_state: std::cell::RefCell::new(tui_tree_widget::TreeState::default()),
        items: vec![],
    }
}

#[test]
fn start_move_to_epic_sets_mode_and_picker() {
    let mut app = App::new(vec![make_task(1, TaskStatus::Backlog)]);
    app.board.epics = vec![make_epic(10)];

    app.update(Message::Task(TaskMessage::StartMoveToEpic(TaskId(1))));

    assert_eq!(app.input.mode, InputMode::MoveTaskToEpic(TaskId(1)));
    assert!(app.interaction.move_task_picker.is_some());
    assert_eq!(
        app.interaction.move_task_picker.as_ref().unwrap().task_id,
        TaskId(1)
    );
}

#[test]
fn move_to_epic_navigate_does_not_panic() {
    let mut app = App::new(vec![make_task(1, TaskStatus::Backlog)]);
    app.board.epics = vec![make_epic(10), make_epic(20)];
    app.update(Message::Task(TaskMessage::StartMoveToEpic(TaskId(1))));

    app.update(Message::Task(TaskMessage::MoveToEpicNavigate(
        crate::tui::types::TreeNav::Down,
    )));
    app.update(Message::Task(TaskMessage::MoveToEpicNavigate(
        crate::tui::types::TreeNav::Up,
    )));
}

#[test]
fn move_to_epic_confirm_with_no_parent_selected_detaches() {
    let mut app = App::new(vec![make_task(1, TaskStatus::Backlog)]);
    app.board.epics = vec![make_epic(10), make_epic(20)];
    app.update(Message::Task(TaskMessage::StartMoveToEpic(TaskId(1))));

    app.update(Message::Task(TaskMessage::MoveToEpicConfirm));

    assert!(
        matches!(
            app.input.mode,
            InputMode::ConfirmMoveTaskToEpic {
                task_id: TaskId(1),
                new_epic: None
            }
        ),
        "expected ConfirmMoveTaskToEpic with no epic, got {:?}",
        app.input.mode
    );
    assert!(app.status.message.is_some());
}

#[test]
fn move_to_epic_execute_emits_command_and_resets_state() {
    let mut app = App::new(vec![make_task(1, TaskStatus::Backlog)]);
    app.board.epics = vec![make_epic(20)];
    app.input.mode = InputMode::ConfirmMoveTaskToEpic {
        task_id: TaskId(1),
        new_epic: Some(EpicId(20)),
    };
    app.interaction.move_task_picker = Some(make_move_task_picker(TaskId(1)));

    let cmds = app.update(Message::Task(TaskMessage::MoveToEpicExecute));

    assert_eq!(app.input.mode, InputMode::Normal);
    assert!(app.interaction.move_task_picker.is_none());
    assert!(cmds.iter().any(|c| matches!(
        c,
        Command::Task(crate::tui::commands::TaskCommand::MoveToEpic {
            id: TaskId(1),
            new_epic: Some(EpicId(20)),
        })
    )));
}

#[test]
fn move_to_epic_execute_with_detach_emits_none() {
    let mut app = App::new(vec![make_task(1, TaskStatus::Backlog)]);
    app.input.mode = InputMode::ConfirmMoveTaskToEpic {
        task_id: TaskId(1),
        new_epic: None,
    };
    app.interaction.move_task_picker = Some(make_move_task_picker(TaskId(1)));

    let cmds = app.update(Message::Task(TaskMessage::MoveToEpicExecute));

    assert!(cmds.iter().any(|c| matches!(
        c,
        Command::Task(crate::tui::commands::TaskCommand::MoveToEpic {
            id: TaskId(1),
            new_epic: None,
        })
    )));
}

#[test]
fn move_to_epic_cancel_from_confirm_returns_to_picker() {
    let mut app = App::new(vec![make_task(1, TaskStatus::Backlog)]);
    app.input.mode = InputMode::ConfirmMoveTaskToEpic {
        task_id: TaskId(1),
        new_epic: None,
    };
    app.interaction.move_task_picker = Some(make_move_task_picker(TaskId(1)));

    app.update(Message::Task(TaskMessage::MoveToEpicCancel));

    assert_eq!(app.input.mode, InputMode::MoveTaskToEpic(TaskId(1)));
    assert!(app.interaction.move_task_picker.is_some());
}

#[test]
fn move_to_epic_cancel_from_picker_clears_state() {
    let mut app = App::new(vec![make_task(1, TaskStatus::Backlog)]);
    app.input.mode = InputMode::MoveTaskToEpic(TaskId(1));
    app.interaction.move_task_picker = Some(make_move_task_picker(TaskId(1)));

    app.update(Message::Task(TaskMessage::MoveToEpicCancel));

    assert_eq!(app.input.mode, InputMode::Normal);
    assert!(app.interaction.move_task_picker.is_none());
}

#[test]
fn move_to_epic_cancel_all_from_confirm_clears_state() {
    let mut app = App::new(vec![make_task(1, TaskStatus::Backlog)]);
    app.input.mode = InputMode::ConfirmMoveTaskToEpic {
        task_id: TaskId(1),
        new_epic: None,
    };
    app.interaction.move_task_picker = Some(make_move_task_picker(TaskId(1)));

    app.update(Message::Task(TaskMessage::MoveToEpicCancelAll));

    assert_eq!(app.input.mode, InputMode::Normal);
    assert!(app.interaction.move_task_picker.is_none());
}

#[test]
fn m_key_on_task_card_opens_move_picker() {
    let mut app = App::new(vec![make_task(1, TaskStatus::Backlog)]);
    app.board.epics = vec![make_epic(10)];
    app.selection_mut().set_column(1); // Backlog column
    app.selection_mut().set_row(1, 0); // first row — the standalone task

    // Sanity: cursor is on the task, not an epic.
    assert!(app.selected_task().is_some());

    app.handle_key(make_key(KeyCode::Char('m')));

    assert_eq!(app.input.mode, InputMode::MoveTaskToEpic(TaskId(1)));
    assert!(app.interaction.move_task_picker.is_some());
}

#[test]
fn start_move_to_epic_puts_cursor_on_the_tasks_current_epic() {
    let mut task = make_task(1, TaskStatus::Backlog);
    task.epic_id = Some(EpicId(20));
    let mut app = App::new(vec![task]);
    let mut child = make_epic(20);
    child.parent_epic_id = Some(EpicId(10));
    app.board.epics = vec![make_epic(10), child, make_epic(30)];

    app.update(Message::Task(TaskMessage::StartMoveToEpic(TaskId(1))));

    let picker = app.interaction.move_task_picker.as_ref().unwrap();
    assert_eq!(
        picker.tree_state.borrow().selected(),
        vec![
            "epic:00000000-0000-0000-0000-00000000000a".to_string(),
            "epic:00000000-0000-0000-0000-000000000014".to_string()
        ]
    );
}

#[test]
fn start_move_to_epic_without_current_epic_starts_on_no_parent() {
    let mut app = App::new(vec![make_task(1, TaskStatus::Backlog)]);
    app.board.epics = vec![make_epic(10)];

    app.update(Message::Task(TaskMessage::StartMoveToEpic(TaskId(1))));

    let picker = app.interaction.move_task_picker.as_ref().unwrap();
    assert_eq!(
        picker.tree_state.borrow().selected(),
        vec![crate::tui::types::REPARENT_NO_PARENT_SENTINEL.to_string()]
    );
}

/// Opens the picker for task 1 with epic 10 on the board, sets the picker's
/// selection to `selected` and presses confirm.
fn confirm_move_with_selection(selected: Option<&str>) -> App {
    let mut app = App::new(vec![make_task(1, TaskStatus::Backlog)]);
    app.board.epics = vec![make_epic(10)];
    app.update(Message::Task(TaskMessage::StartMoveToEpic(TaskId(1))));
    let picker = app.interaction.move_task_picker.as_ref().unwrap();
    let mut state = picker.tree_state.borrow_mut();
    match selected {
        Some(id) => {
            state.select(vec![id.to_string()]);
        }
        None => {
            state.select(vec![]);
        }
    }
    drop(state);
    app.update(Message::Task(TaskMessage::MoveToEpicConfirm));
    app
}

#[test]
fn a_move_picker_without_a_readable_target_opens_no_confirmation() {
    for selected in [None, Some("epic:abc"), Some("bogus"), Some("epic:99")] {
        let app = confirm_move_with_selection(selected);
        assert_eq!(
            app.input.mode,
            InputMode::MoveTaskToEpic(TaskId(1)),
            "{selected:?}"
        );
        let said = app.status.message.clone().unwrap_or_default();
        assert!(!said.is_empty(), "{selected:?}: the refusal is shown");
        let mut app = app;
        let buf = render_to_buffer(&mut app, 160, 40);
        assert!(
            buffer_contains(&buf, &said),
            "{selected:?}: {said:?} is drawn"
        );
    }
}

#[test]
fn only_the_no_parent_row_asks_to_detach() {
    let app = confirm_move_with_selection(Some(crate::tui::types::REPARENT_NO_PARENT_SENTINEL));
    assert_eq!(
        app.input.mode,
        InputMode::ConfirmMoveTaskToEpic {
            task_id: TaskId(1),
            new_epic: None
        }
    );
}

#[test]
fn a_move_picker_for_a_task_gone_from_the_board_opens_no_confirmation() {
    let mut app = App::new(vec![make_task(1, TaskStatus::Backlog)]);
    app.board.epics = vec![make_epic(10)];
    app.update(Message::Task(TaskMessage::StartMoveToEpic(TaskId(1))));
    app.board.tasks.clear();
    app.update(Message::Task(TaskMessage::MoveToEpicConfirm));
    assert_eq!(app.input.mode, InputMode::MoveTaskToEpic(TaskId(1)));
    assert!(app.status.message.is_some());
}

#[test]
fn space_confirms_in_move_to_epic_picker_and_does_not_expand() {
    let mut app = App::new(vec![make_task(1, TaskStatus::Backlog)]);
    let mut child = make_epic(20);
    child.parent_epic_id = Some(EpicId(0x0194ed5b_f38a_71a7_93fe_7d246f20000a));
    app.board.epics = vec![make_epic(0x0194ed5b_f38a_71a7_93fe_7d246f20000a), child];
    app.update(Message::Task(TaskMessage::StartMoveToEpic(TaskId(1))));
    // Keys move the cursor over the last rendered rows, so set it directly.
    app.interaction
        .move_task_picker
        .as_ref()
        .unwrap()
        .tree_state
        .borrow_mut()
        .select(vec!["epic:0194ed5b-f38a-71a7-93fe-7d246f20000a".to_string()]);

    app.handle_key(make_key(KeyCode::Char(' ')));

    assert!(
        matches!(
            app.input.mode,
            InputMode::ConfirmMoveTaskToEpic {
                new_epic: Some(EpicId(0x0194ed5b_f38a_71a7_93fe_7d246f20000a)),
                ..
            }
        ),
        "got {:?}",
        app.input.mode
    );
}

// ---- BatchMoveToEpic (tasks.allium): `m` with tasks selected moves them all ----

#[test]
fn move_to_epic_with_selection_moves_every_selected_task() {
    let mut app = App::new(vec![
        make_task(1, TaskStatus::Backlog),
        make_task(2, TaskStatus::Backlog),
        make_task(3, TaskStatus::Backlog),
    ]);
    app.board.epics = vec![make_epic(20)];
    app.select.tasks.insert(TaskId(1));
    app.select.tasks.insert(TaskId(3));

    app.update(Message::Task(TaskMessage::StartMoveToEpic(TaskId(1))));
    app.update(Message::Task(TaskMessage::MoveToEpicConfirm));
    let msg = app.status.message.clone().unwrap_or_default();
    assert!(
        msg.contains("2 tasks"),
        "prompt should name the count: {msg}"
    );

    let cmds = app.update(Message::Task(TaskMessage::MoveToEpicExecute));

    // One command for the whole selection: one refresh after the last move.
    let moved: Vec<TaskId> = cmds
        .iter()
        .filter_map(|c| match c {
            Command::Task(crate::tui::commands::TaskCommand::BatchMoveToEpic {
                ids,
                new_epic: None,
            }) => Some(ids.clone()),
            _ => None,
        })
        .flatten()
        .collect();
    assert_eq!(moved.len(), 2);
    assert!(moved.contains(&TaskId(1)) && moved.contains(&TaskId(3)));
    assert_eq!(
        app.select.tasks.len(),
        2,
        "the selection stays until the moves have answered"
    );
    // The store refused task 3: only it stays selected.
    app.update(Message::Task(TaskMessage::BatchMoved {
        refused: vec![TaskId(3)],
    }));
    assert_eq!(
        app.select.tasks,
        std::collections::HashSet::from([TaskId(3)])
    );
    assert_eq!(app.input.mode, InputMode::Normal);
}

#[test]
fn move_to_epic_without_selection_moves_only_the_cursor_task() {
    let mut app = App::new(vec![
        make_task(1, TaskStatus::Backlog),
        make_task(2, TaskStatus::Backlog),
    ]);
    app.update(Message::Task(TaskMessage::StartMoveToEpic(TaskId(2))));
    app.update(Message::Task(TaskMessage::MoveToEpicConfirm));
    let cmds = app.update(Message::Task(TaskMessage::MoveToEpicExecute));

    let n = cmds
        .iter()
        .filter(|c| {
            matches!(
                c,
                Command::Task(crate::tui::commands::TaskCommand::MoveToEpic { .. })
            )
        })
        .count();
    assert_eq!(n, 1);
}

#[test]
fn move_to_epic_says_when_selected_epics_were_skipped() {
    let mut app = App::new(vec![
        make_task(1, TaskStatus::Backlog),
        make_task(2, TaskStatus::Backlog),
    ]);
    app.select.tasks.insert(TaskId(1));
    app.select.tasks.insert(TaskId(2));
    app.select.epics.insert(crate::models::EpicId(9));
    app.update(Message::Task(TaskMessage::StartMoveToEpic(TaskId(1))));
    app.update(Message::Task(TaskMessage::MoveToEpicConfirm));
    app.update(Message::Task(TaskMessage::MoveToEpicExecute));

    let msg = app.status.message.clone().unwrap_or_default();
    assert!(msg.contains("1 selected epic not moved"), "got: {msg}");
}
