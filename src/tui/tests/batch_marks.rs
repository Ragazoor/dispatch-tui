//! The ready and bookmark keys on a multi-selection (`tasks.allium`, "Batch
//! Marks": BatchToggleReady, BatchToggleBookmark), and the selection a
//! confirmed batch detach spends (`split-pane.allium`: DetachTmux).

use super::*;
use crate::models::{ReadyMark, ReadyMarker};
use crate::tui::commands::{EpicCommand, TaskCommand};
use crossterm::event::KeyCode;

fn key(app: &mut App, c: char) -> Vec<Command> {
    without_usage(app.handle_key(make_key(KeyCode::Char(c))))
}

fn select(app: &mut App, ids: &[i64]) {
    for &id in ids {
        app.update(Message::Task(
            crate::tui::messages::TaskMessage::ToggleSelect(TaskId(id)),
        ));
    }
}

/// The cursor on the Backlog column's select-all row, where `a` and Enter
/// leave it after selecting the column.
fn cursor_on_backlog_header(app: &mut App) {
    app.selection_mut().set_column(1);
    app.selection_mut().on_select_all = true;
}

fn ready_writes(cmds: &[Command]) -> Vec<(TaskId, bool)> {
    let mut out: Vec<_> = cmds
        .iter()
        .filter_map(|c| match c {
            Command::Epic(EpicCommand::SetReady { task, ready }) => Some((*task, *ready)),
            _ => None,
        })
        .collect();
    out.sort_by_key(|(id, _)| id.0);
    out
}

fn bookmark_writes(cmds: &[Command]) -> Vec<(TaskId, bool)> {
    let mut out: Vec<_> = cmds
        .iter()
        .filter_map(|c| match c {
            Command::Task(TaskCommand::SetBookmark { id, bookmarked }) => Some((*id, *bookmarked)),
            _ => None,
        })
        .collect();
    out.sort_by_key(|(id, _)| id.0);
    out
}

fn mark_ready(app: &mut App, id: i64) {
    app.board.orchestration.ready_marks.push(ReadyMark {
        task_id: TaskId(id),
        marked_by: ReadyMarker::Operator,
        agent_name: None,
        marked_at: chrono::Utc::now(),
    });
}

fn status_text(app: &App) -> String {
    app.status.message.clone().unwrap_or_default()
}

// ---- R on a selection ----

#[test]
fn r_on_a_selection_marks_every_selected_backlog_task_and_clears_the_selection() {
    let mut app = App::new(vec![
        make_task(1, TaskStatus::Backlog),
        make_task(2, TaskStatus::Backlog),
        make_task(3, TaskStatus::Running),
    ]);
    mark_ready(&mut app, 2);
    select(&mut app, &[1, 2, 3]);
    cursor_on_backlog_header(&mut app);

    let cmds = key(&mut app, 'R');

    assert_eq!(
        ready_writes(&cmds),
        vec![(TaskId(1), true)],
        "the not-yet-ready backlog task is marked; the ready one already is"
    );
    assert!(app.board.orchestration.ready_mark(TaskId(1)).is_some());
    assert!(app.board.orchestration.ready_mark(TaskId(2)).is_some());
    assert!(app.board.orchestration.ready_mark(TaskId(3)).is_none());
    assert!(!app.has_selection(), "the selection is spent");
    assert!(
        status_text(&app).contains("1 skipped"),
        "{}",
        status_text(&app)
    );
}

#[test]
fn r_on_a_selection_that_is_all_ready_clears_every_mark() {
    let mut app = App::new(vec![
        make_task(1, TaskStatus::Backlog),
        make_task(2, TaskStatus::Backlog),
    ]);
    mark_ready(&mut app, 1);
    mark_ready(&mut app, 2);
    select(&mut app, &[1, 2]);
    cursor_on_backlog_header(&mut app);

    let cmds = key(&mut app, 'R');

    assert_eq!(
        ready_writes(&cmds),
        vec![(TaskId(1), false), (TaskId(2), false)]
    );
    assert!(app.board.orchestration.ready_marks.is_empty());
    assert!(!app.has_selection());
}

#[test]
fn r_acts_on_the_selection_not_on_the_card_under_the_cursor() {
    let mut app = App::new(vec![
        make_task(1, TaskStatus::Backlog),
        make_task(2, TaskStatus::Backlog),
    ]);
    select(&mut app, &[2]);
    app.selection_mut().set_column(1);
    app.selection_mut().set_row(1, 0);
    assert_eq!(app.selected_task().map(|t| t.id), Some(TaskId(1)));

    let cmds = key(&mut app, 'R');

    assert_eq!(ready_writes(&cmds), vec![(TaskId(2), true)]);
    assert!(app.board.orchestration.ready_mark(TaskId(1)).is_none());
}

#[test]
fn r_on_a_selection_with_no_backlog_task_changes_nothing_and_keeps_it() {
    let mut app = App::new(vec![
        make_task(1, TaskStatus::Backlog),
        make_task(3, TaskStatus::Running),
    ]);
    select(&mut app, &[3]);
    app.selection_mut().set_column(1);
    app.selection_mut().set_row(1, 0);

    let cmds = key(&mut app, 'R');

    assert!(ready_writes(&cmds).is_empty(), "{cmds:?}");
    assert!(app.board.orchestration.ready_mark(TaskId(1)).is_none());
    assert!(app.has_selection());
    assert!(
        status_text(&app).contains("Only a backlog task"),
        "{}",
        status_text(&app)
    );
}

#[test]
fn r_on_an_epics_only_selection_leaves_the_card_under_the_cursor_alone() {
    let mut app = App::new(vec![make_task(1, TaskStatus::Backlog)]);
    app.board.epics = vec![make_epic(10)];
    app.update(Message::Epic(
        crate::tui::messages::EpicMessage::ToggleSelect(EpicId(10)),
    ));
    app.selection_mut().set_column(1);
    app.selection_mut().set_row(1, 0);

    let cmds = key(&mut app, 'R');

    assert!(ready_writes(&cmds).is_empty(), "{cmds:?}");
    assert!(app.board.orchestration.ready_mark(TaskId(1)).is_none());
    assert!(app.has_selection());
}

// ---- b on a selection ----

#[test]
fn b_on_a_selection_bookmarks_every_selected_task_but_the_done_ones() {
    let mut app = App::new(vec![
        make_task(1, TaskStatus::Backlog),
        make_task(2, TaskStatus::Running),
        make_task(3, TaskStatus::Done),
    ]);
    app.board.bookmarked_tasks.insert(TaskId(2));
    select(&mut app, &[1, 2, 3]);
    cursor_on_backlog_header(&mut app);

    let cmds = key(&mut app, 'b');

    assert_eq!(
        bookmark_writes(&cmds),
        vec![(TaskId(1), true)],
        "the one not yet bookmarked is set; the other already is"
    );
    assert!(app.board.bookmarked_tasks.contains(&TaskId(1)));
    assert!(app.board.bookmarked_tasks.contains(&TaskId(2)));
    assert!(!app.board.bookmarked_tasks.contains(&TaskId(3)));
    assert!(!app.has_selection());
    assert!(
        status_text(&app).contains("1 skipped"),
        "{}",
        status_text(&app)
    );
}

#[test]
fn b_on_a_selection_that_is_all_bookmarked_removes_every_bookmark() {
    let mut app = App::new(vec![
        make_task(1, TaskStatus::Backlog),
        make_task(2, TaskStatus::Running),
    ]);
    app.board.bookmarked_tasks.insert(TaskId(1));
    app.board.bookmarked_tasks.insert(TaskId(2));
    select(&mut app, &[1, 2]);
    cursor_on_backlog_header(&mut app);

    let cmds = key(&mut app, 'b');

    assert_eq!(
        bookmark_writes(&cmds),
        vec![(TaskId(1), false), (TaskId(2), false)]
    );
    assert!(app.board.bookmarked_tasks.is_empty());
    assert!(!app.has_selection());
}

#[test]
fn b_on_a_selection_of_done_tasks_changes_nothing_and_keeps_it() {
    let mut app = App::new(vec![
        make_task(1, TaskStatus::Backlog),
        make_task(3, TaskStatus::Done),
    ]);
    select(&mut app, &[3]);
    app.selection_mut().set_column(1);
    app.selection_mut().set_row(1, 0);

    let cmds = key(&mut app, 'b');

    assert!(bookmark_writes(&cmds).is_empty(), "{cmds:?}");
    assert!(app.board.bookmarked_tasks.is_empty());
    assert!(app.has_selection());
}

#[test]
fn b_on_an_epics_only_selection_leaves_the_card_under_the_cursor_alone() {
    let mut app = App::new(vec![make_task(1, TaskStatus::Backlog)]);
    app.board.epics = vec![make_epic(10)];
    app.update(Message::Epic(
        crate::tui::messages::EpicMessage::ToggleSelect(EpicId(10)),
    ));
    app.selection_mut().set_column(1);
    app.selection_mut().set_row(1, 0);

    let cmds = key(&mut app, 'b');

    assert!(bookmark_writes(&cmds).is_empty(), "{cmds:?}");
    assert!(app.board.bookmarked_tasks.is_empty());
    assert!(app.has_selection());
    assert!(
        status_text(&app).contains("Only a task"),
        "{}",
        status_text(&app)
    );
}

// ---- T on a selection ----

fn two_review_tasks_selected() -> App {
    let mut app = App::new(vec![
        make_task(1, TaskStatus::Review),
        make_task(2, TaskStatus::Review),
    ]);
    select(&mut app, &[1, 2]);
    app.selection_mut().set_column(3);
    app
}

#[test]
fn a_confirmed_batch_detach_clears_the_selection() {
    let mut app = two_review_tasks_selected();

    key(&mut app, 'T');
    assert!(matches!(app.input.mode, InputMode::ConfirmDetachTmux(_)));
    key(&mut app, 'y');

    assert!(!app.has_selection());
}

#[test]
fn a_declined_batch_detach_keeps_the_selection() {
    let mut app = two_review_tasks_selected();

    key(&mut app, 'T');
    key(&mut app, 'n');

    assert!(app.has_selection());
}
