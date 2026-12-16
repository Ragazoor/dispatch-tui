//! The board search also matches a task's agent name, and while a query is
//! live the Backlog column flattens like Running and Review: matching tasks
//! under nested epic headers, no epic cards.
//!
//! See "Flattened Mode" and board_search_filter in
//! `docs/specs/board-layout.allium` (task #99440).
use super::*;
use crate::models::{EpicId, TaskStatus};
use crate::tui::messages::EpicMessage;
use crossterm::event::KeyCode;

fn backlog_task(id: u128, title: &str, epic_id: Option<u128>) -> Task {
    let mut t = make_task(id, TaskStatus::Backlog);
    t.title = title.to_string();
    t.epic_id = epic_id.map(EpicId);
    t
}

fn epic(id: u128, title: &str, parent: Option<u128>) -> Epic {
    let mut e = make_epic_with_title(id, title);
    e.parent_epic_id = parent.map(EpicId);
    e
}

fn app_with(tasks: Vec<Task>, epics: Vec<Epic>, query: &str) -> App {
    let mut app = App::new(tasks);
    app.board.epics = epics;
    app.search.query = query.to_string();
    app
}

/// A column as `(kind, id, depth)`: `H` an epic header, `E` an epic card,
/// `T` a task card, `-` the orphan separator.
fn layout(app: &App, status: TaskStatus) -> Vec<(char, u128, usize)> {
    app.view()
        .column_items_for_status(status)
        .iter()
        .filter_map(|i| match i {
            ColumnItem::EpicHeader(h) => Some(('H', h.epic.id.0, h.depth)),
            ColumnItem::Epic(e) => Some(('E', e.id.0, 0)),
            ColumnItem::Task(t) => Some(('T', t.id.0, 0)),
            ColumnItem::OrphanSeparator => Some(('-', 0, 0)),
            _ => None,
        })
        .collect()
}

#[test]
fn search_matches_a_task_by_its_agent_name() {
    let mut named = backlog_task(1, "alpha", None);
    named.agent_name = Some("katrin2".to_string());
    let mut other = backlog_task(2, "beta", None);
    other.agent_name = Some("olof".to_string());
    let app = app_with(
        vec![named, other, backlog_task(3, "gamma", None)],
        vec![],
        "kat",
    );
    let ids: Vec<u128> = app
        .view()
        .tasks_for_current_view()
        .iter()
        .map(|t| t.id.0)
        .collect();
    assert_eq!(ids, vec![1]);
}

#[test]
fn an_agent_name_match_keeps_a_finished_epics_card_in_done() {
    let mut done = make_task(1, TaskStatus::Done);
    done.title = "alpha".to_string();
    done.epic_id = Some(EpicId(10));
    done.agent_name = Some("katrin2".to_string());
    let app = app_with(
        vec![done],
        vec![crate::models::Epic {
            status: TaskStatus::Done,
            ..epic(10, "zzz", None)
        }],
        "kat",
    );
    assert!(layout(&app, TaskStatus::Done).contains(&('E', 10, 0)));
}

#[test]
fn backlog_keeps_epic_cards_without_a_query() {
    let app = app_with(
        vec![
            backlog_task(1, "alpha", Some(10)),
            backlog_task(2, "standalone", None),
        ],
        vec![epic(10, "Epic ten", None)],
        "",
    );
    let mut items = layout(&app, TaskStatus::Backlog);
    items.sort_unstable();
    assert_eq!(items, vec![('E', 10, 0), ('T', 2, 0)]);
}

#[test]
fn backlog_flattens_under_nested_epic_headers_while_searching() {
    let app = app_with(
        vec![
            backlog_task(1, "fix one", Some(10)),
            backlog_task(2, "fix two", Some(20)),
            backlog_task(3, "fix three", Some(30)),
            backlog_task(4, "fix standalone", None),
            backlog_task(5, "unrelated", Some(10)),
        ],
        vec![
            epic(10, "Ten", None),
            epic(20, "Twenty", None),
            epic(30, "Thirty", Some(10)),
        ],
        "fix",
    );
    assert_eq!(
        layout(&app, TaskStatus::Backlog),
        vec![
            ('H', 20, 0),
            ('T', 2, 0),
            ('H', 10, 0),
            ('T', 1, 0),
            ('H', 30, 1),
            ('T', 3, 0),
            ('-', 0, 0),
            ('T', 4, 0),
        ]
    );
}

/// A search for an epic's own title lists every task in its subtree, in
/// every column, under its headers.
#[test]
fn an_epic_matching_by_its_own_title_lists_its_whole_subtree() {
    let mut running = make_task(4, TaskStatus::Running);
    running.title = "beta".to_string();
    running.epic_id = Some(EpicId(10));
    let app = app_with(
        vec![
            backlog_task(1, "alpha", Some(10)),
            backlog_task(2, "gamma", Some(30)),
            backlog_task(3, "other", Some(20)),
            running,
        ],
        vec![
            epic(10, "zebra", None),
            epic(20, "Twenty", None),
            epic(30, "Thirty", Some(10)),
        ],
        "zebra",
    );
    assert_eq!(
        layout(&app, TaskStatus::Backlog),
        vec![('H', 10, 0), ('T', 1, 0), ('H', 30, 1), ('T', 2, 0)]
    );
    assert!(layout(&app, TaskStatus::Running).contains(&('T', 4, 0)));
}

/// An exact epic id match lists its tasks too.
#[test]
fn an_epic_matching_by_its_id_lists_its_tasks() {
    let app = app_with(
        vec![
            backlog_task(1, "alpha", Some(0x0194ed5b_f38a_71a7_93fe_7d246f20004d)),
            backlog_task(2, "beta", None),
        ],
        vec![epic(
            0x0194ed5b_f38a_71a7_93fe_7d246f20004d,
            "Seventy-seven",
            None,
        )],
        "#0194ed5b-f38a-71a7-93fe-7d246f20004d",
    );
    assert_eq!(
        layout(&app, TaskStatus::Backlog),
        vec![
            ('H', 0x0194ed5b_f38a_71a7_93fe_7d246f20004d, 0),
            ('T', 1, 0)
        ]
    );
}

/// A search does not change what Enter does in Backlog: it opens the task.
#[test]
fn enter_in_the_searching_backlog_opens_the_task() {
    let mut app = app_with(
        vec![backlog_task(1, "fix one", Some(10))],
        vec![epic(10, "Ten", None)],
        "fix",
    );
    app.selection_mut().set_column(1);
    app.selection_mut().set_row(1, 0);

    app.handle_key(crossterm::event::KeyEvent::new(
        KeyCode::Enter,
        crossterm::event::KeyModifiers::NONE,
    ));

    assert!(matches!(app.board.view_mode, ViewMode::TaskDetail { .. }));
}

/// The searching Backlog draws epic headers but has no section to record a
/// fold in (`tasks.allium`: ToggleEpicFold requires
/// `BoardView.epic_groups_fold`): `Z` on a card there saves nothing.
#[test]
fn shift_z_in_the_searching_backlog_records_no_fold() {
    let mut app = app_with(
        vec![backlog_task(1, "fix one", Some(10))],
        vec![epic(10, "Ten", None)],
        "fix",
    );
    app.selection_mut().set_column(1); // Backlog = nav col 1
    app.selection_mut().set_row(1, 0);

    let folds_before = app.epic_folds.clone();
    let cmds = without_usage(app.handle_key(make_shift_key(KeyCode::Char('Z'))));

    assert_eq!(app.epic_folds, folds_before);
    assert!(cmds.is_empty(), "nothing is saved: {cmds:?}");
}

/// The count the cursor is clamped to agrees with the items drawn: the
/// searching Backlog draws no epic card, so it counts none.
#[test]
fn the_searching_backlog_counts_only_what_it_draws() {
    let app = app_with(
        vec![
            backlog_task(1, "fix one", Some(10)),
            backlog_task(2, "fix two", None),
        ],
        vec![epic(10, "Ten", None), epic(20, "fix epic", None)],
        "fix",
    );
    let selectable = app
        .view()
        .column_items_for_status(TaskStatus::Backlog)
        .iter()
        .filter(|i| i.is_selectable())
        .count();
    assert_eq!(selectable, 2);
    assert_eq!(
        app.view().column_item_count(TaskStatus::Backlog),
        selectable
    );
}

/// Inside an epic view the searching Backlog reaches the whole subtree, as
/// Running and Review do, and draws no sub-epic card.
#[test]
fn the_searching_backlog_in_an_epic_view_reaches_the_subtree() {
    let mut app = app_with(
        vec![
            backlog_task(1, "fix own", Some(10)),
            backlog_task(2, "fix deep", Some(30)),
            backlog_task(3, "other", Some(30)),
        ],
        vec![epic(10, "Ten", None), epic(30, "Thirty", Some(10))],
        "",
    );
    app.update(Message::Epic(EpicMessage::Enter(EpicId(10))));
    assert_eq!(
        layout(&app, TaskStatus::Backlog),
        vec![('T', 1, 0), ('E', 30, 0)]
    );

    app.search.query = "fix".to_string();
    let items = layout(&app, TaskStatus::Backlog);
    assert!(
        items.contains(&('T', 1, 0)) && items.contains(&('T', 2, 0)),
        "{items:?}"
    );
    assert!(!items.iter().any(|(kind, _, _)| *kind == 'E'), "{items:?}");
}

#[test]
fn clearing_the_query_restores_the_hierarchical_backlog() {
    let mut app = app_with(
        vec![backlog_task(1, "fix one", Some(10))],
        vec![epic(10, "Ten", None)],
        "fix",
    );
    assert_eq!(
        layout(&app, TaskStatus::Backlog),
        vec![('H', 10, 0), ('T', 1, 0)]
    );
    app.search.query.clear();
    assert_eq!(layout(&app, TaskStatus::Backlog), vec![('E', 10, 0)]);
}
