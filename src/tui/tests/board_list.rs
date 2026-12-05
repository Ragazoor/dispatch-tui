//! The board's own list of cards (`tasks.allium: EachCardOnceAndNoneBack`,
//! `sync.allium: AnIncompleteReadPrunesNothing`): one card per id, a card
//! deleted here stays gone, and a read of rows that are not all in prunes no
//! selection or dispatching mark.
use super::*;
use crate::models::{EpicId, TaskId, TaskStatus};
use crate::tui::messages::{EpicMessage, SystemMessage, TaskMessage};

fn count(app: &App, id: TaskId) -> usize {
    app.board.tasks.iter().filter(|t| t.id == id).count()
}

#[test]
fn a_created_task_already_on_the_board_is_not_added_twice() {
    let mut app = App::new(vec![make_task(1, TaskStatus::Backlog)]);
    let mut again = make_task(1, TaskStatus::Backlog);
    again.title = "newer".into();

    app.update(Message::Task(TaskMessage::Created {
        task: Box::new(again),
    }));

    assert_eq!(count(&app, TaskId(1)), 1);
    assert_eq!(app.board.find_task(TaskId(1)).unwrap().title, "newer");
}

#[test]
fn a_created_epic_already_on_the_board_is_not_added_twice() {
    let mut app = App::new(vec![]);
    app.update(Message::Epic(EpicMessage::Created(Box::new(make_epic(1)))));
    app.update(Message::Epic(EpicMessage::Created(Box::new(
        make_epic_with_title(1, "newer"),
    ))));

    let epics: Vec<_> = app
        .board
        .epics
        .iter()
        .filter(|e| e.id == EpicId(1))
        .collect();
    assert_eq!(epics.len(), 1);
    assert_eq!(epics[0].title, "newer");
}

/// A targeted refresh read before the delete lands after it: the card must
/// not come back.
#[test]
fn a_late_update_does_not_bring_back_a_task_deleted_here() {
    let mut task = make_task(1, TaskStatus::Done);
    task.worktree = None;
    task.tmux_window = None;
    let mut app = App::new(vec![task.clone()]);

    app.handle_delete_task(TaskId(1));
    app.update(Message::Task(TaskMessage::Updated(Box::new(task))));

    assert_eq!(count(&app, TaskId(1)), 0);
}

#[test]
fn a_late_update_does_not_bring_back_a_subtask_of_an_epic_deleted_here() {
    let mut sub = make_task(2, TaskStatus::Done);
    sub.epic_id = Some(EpicId(1));
    sub.worktree = None;
    sub.tmux_window = None;
    let mut app = App::new(vec![sub.clone()]);
    app.board.epics.push(make_epic(1));

    app.handle_delete_epic(EpicId(1));
    app.update(Message::Task(TaskMessage::Updated(Box::new(sub))));
    app.update(Message::Epic(EpicMessage::Updated(Box::new(make_epic(1)))));

    assert_eq!(count(&app, TaskId(2)), 0);
    assert!(app.board.find_epic(EpicId(1)).is_none());
}

/// A refused delete pulls the card back with a full refresh; from then on
/// it is an ordinary card again.
#[test]
fn a_refresh_that_still_holds_a_deleted_task_brings_it_back() {
    let mut task = make_task(1, TaskStatus::Done);
    task.worktree = None;
    task.tmux_window = None;
    let mut app = App::new(vec![task.clone()]);
    app.handle_delete_task(TaskId(1));

    app.update(Message::Task(TaskMessage::Refresh(vec![task.clone()])));
    assert_eq!(count(&app, TaskId(1)), 1);

    let mut later = task;
    later.title = "renamed".into();
    app.update(Message::Task(TaskMessage::Updated(Box::new(later))));
    assert_eq!(app.board.find_task(TaskId(1)).unwrap().title, "renamed");
}

/// Right after a reconnect the rows are not all in: the board draws what it
/// has (nothing), but keeps the selection and the dispatching marks.
#[test]
fn a_read_of_rows_not_all_in_prunes_no_selection_or_dispatching_mark() {
    let mut app = App::new(vec![
        make_task(1, TaskStatus::Backlog),
        make_task(2, TaskStatus::Backlog),
    ]);
    app.board.epics.push(make_epic(5));
    app.select.tasks.insert(TaskId(1));
    app.select.epics.insert(EpicId(5));
    app.dispatching.insert(TaskId(2));

    app.update(Message::System(SystemMessage::BoardRowsComplete(false)));
    app.update(Message::Task(TaskMessage::Refresh(vec![])));
    app.update(Message::Epic(EpicMessage::Refresh(vec![])));
    app.update(Message::System(SystemMessage::Tick));

    assert!(
        app.board.tasks.is_empty(),
        "a disconnected board draws no cards"
    );
    assert!(app.select.tasks.contains(&TaskId(1)));
    assert!(app.select.epics.contains(&EpicId(5)));
    assert!(app.dispatching.contains(&TaskId(2)));
}

/// Once the rows are all in, an id that is truly gone is pruned.
#[test]
fn a_complete_read_prunes_what_is_gone() {
    let mut app = App::new(vec![make_task(1, TaskStatus::Backlog)]);
    app.select.tasks.insert(TaskId(1));

    app.update(Message::System(SystemMessage::BoardRowsComplete(true)));
    app.update(Message::Task(TaskMessage::Refresh(vec![])));

    assert!(!app.select.tasks.contains(&TaskId(1)));
}
