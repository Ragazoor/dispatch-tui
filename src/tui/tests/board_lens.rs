//! The board lens (`board-layout.allium`, "Board Lens"). Its order and the
//! orchestrator view are in `orchestrator_view.rs`.

use super::*;
use crate::tui::types::Lens;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

fn tab() -> KeyEvent {
    KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)
}

#[test]
fn shift_a_and_shift_f_no_longer_change_the_lens() {
    let mut app = App::new(vec![]);
    app.handle_key(KeyEvent::new(KeyCode::Char('A'), KeyModifiers::SHIFT));
    app.handle_key(KeyEvent::new(KeyCode::Char('F'), KeyModifiers::SHIFT));
    assert_eq!(app.filter.lens, Lens::Flat);
}

#[test]
fn tab_cycles_the_lens_inside_an_epic_view_and_the_lens_survives_leaving_it() {
    let mut app = App::new(vec![]);
    app.board.epics = vec![make_epic(10)];
    app.update(Message::Epic(crate::tui::messages::EpicMessage::Enter(
        EpicId(10),
    )));
    app.handle_key(tab());
    assert_eq!(app.filter.lens, Lens::FlatActive);
    app.update(Message::Epic(crate::tui::messages::EpicMessage::Exit));
    assert_eq!(app.filter.lens, Lens::FlatActive);
}

#[test]
fn the_flat_active_lens_hides_tasks_without_a_session() {
    let mut idle = make_task(1, TaskStatus::Running);
    idle.tmux_window = None;
    let mut live = make_task(2, TaskStatus::Running);
    live.tmux_window = Some(crate::models::test_tmux_window("task-2"));
    let mut app = App::new(vec![idle, live]);
    cycle_lens_to(&mut app, Lens::FlatActive);
    let ids: Vec<_> = app
        .view()
        .tasks_for_current_view()
        .iter()
        .map(|t| t.id)
        .collect();
    assert_eq!(ids, vec![TaskId(2)]);
}

fn live_done(id: i64) -> Task {
    let mut t = make_task(id, TaskStatus::Done);
    t.tmux_window = Some(crate::models::test_tmux_window(&format!("task-{id}")));
    t
}

fn idle_done(id: i64) -> Task {
    let mut t = make_task(id, TaskStatus::Done);
    t.tmux_window = None;
    t
}

fn press(app: &mut App, c: char) {
    let mods = if c.is_ascii_uppercase() {
        KeyModifiers::SHIFT
    } else {
        KeyModifiers::NONE
    };
    app.handle_key(KeyEvent::new(KeyCode::Char(c), mods));
}

fn select(app: &mut App, id: i64) {
    app.update(Message::Task(
        crate::tui::messages::TaskMessage::ToggleSelect(TaskId(id)),
    ));
}

fn on_done_column(app: &mut App) {
    let col = TaskStatus::Done.column_index() + 1;
    app.selection_mut().set_column(col);
    app.selection_mut().set_row(col, 0);
}

#[test]
fn flat_active_acts_only_on_the_selected_cards_it_shows() {
    let mut app = App::new(vec![idle_done(1), live_done(2)]);
    select(&mut app, 1);
    select(&mut app, 2);
    cycle_lens_to(&mut app, Lens::FlatActive);
    on_done_column(&mut app);

    press(&mut app, 'x');

    assert!(matches!(app.input.mode, InputMode::ConfirmBatchDelete));
    assert_eq!(app.status.message.as_deref(), Some("Delete 1 items? [y/n]"));
}

#[test]
fn a_selected_card_flat_active_hides_outlives_a_cleared_selection() {
    let mut app = App::new(vec![idle_done(1), live_done(2)]);
    select(&mut app, 1);
    select(&mut app, 2);
    cycle_lens_to(&mut app, Lens::FlatActive);

    app.update(Message::Task(
        crate::tui::messages::TaskMessage::BatchDeleted,
    ));
    app.update(Message::ClearSelection);
    cycle_lens_to(&mut app, Lens::Flat);

    assert!(app.selected_tasks().contains(&TaskId(1)));
    assert!(!app.selected_tasks().contains(&TaskId(2)));
}

#[test]
fn with_only_hidden_cards_selected_flat_active_keys_act_on_the_cursor_card() {
    let mut app = App::new(vec![idle_done(1), live_done(2)]);
    select(&mut app, 1);
    cycle_lens_to(&mut app, Lens::FlatActive);
    on_done_column(&mut app);

    press(&mut app, 'x');

    assert!(
        matches!(app.input.mode, InputMode::ConfirmDeleteTask(TaskId(2))),
        "{:?}",
        app.input.mode
    );
}

#[test]
fn a_selected_card_whose_session_ends_under_flat_active_leaves_the_selection_until_shown() {
    let mut app = App::new(vec![live_done(1), live_done(2)]);
    cycle_lens_to(&mut app, Lens::FlatActive);
    select(&mut app, 1);

    app.update(Message::Task(crate::tui::messages::TaskMessage::Refresh(
        vec![idle_done(1), live_done(2)],
    )));
    assert!(!app.selected_tasks().contains(&TaskId(1)));

    app.update(Message::Task(crate::tui::messages::TaskMessage::Refresh(
        vec![live_done(1), live_done(2)],
    )));
    assert!(app.selected_tasks().contains(&TaskId(1)));
}

#[test]
fn a_selected_card_whose_window_goes_under_flat_active_leaves_the_selection() {
    let mut app = App::new(vec![live_done(1), live_done(2)]);
    cycle_lens_to(&mut app, Lens::FlatActive);
    select(&mut app, 1);

    app.update(Message::Task(
        crate::tui::messages::TaskMessage::WindowGone(TaskId(1)),
    ));
    assert!(!app.selected_tasks().contains(&TaskId(1)));

    cycle_lens_to(&mut app, Lens::Flat);
    assert!(app.selected_tasks().contains(&TaskId(1)));
}

#[test]
fn a_selected_epic_flat_active_hides_leaves_the_selection_until_shown() {
    let mut task = idle_done(1);
    task.epic_id = Some(EpicId(10));
    let mut app = App::new(vec![task]);
    app.board.epics = vec![make_epic(10)];
    app.update(Message::Epic(
        crate::tui::messages::EpicMessage::ToggleSelect(EpicId(10)),
    ));
    assert!(app.selected_epics().contains(&EpicId(10)));

    cycle_lens_to(&mut app, Lens::FlatActive);
    assert!(
        !app.view().epic_matches(EpicId(10)),
        "the lens hides the epic"
    );
    assert!(!app.selected_epics().contains(&EpicId(10)));

    cycle_lens_to(&mut app, Lens::Flat);
    assert!(app.selected_epics().contains(&EpicId(10)));
}
