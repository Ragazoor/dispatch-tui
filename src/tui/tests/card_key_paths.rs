//! Every key that acts on a card kind keeps a board path to it: a change that
//! stops drawing a card type in some column must leave each of its keys a
//! card to act on.
use super::*;
use crate::models::{EpicId, TaskStatus, WorkPackageId, WorkPackageItem};
use crate::tui::commands::UsageCommand;
use crossterm::event::KeyCode;

/// A named board state and the board in it.
type Fixture = (&'static str, fn() -> App);

/// The epic's subtasks are in these statuses.
fn epic_board(statuses: &[TaskStatus]) -> App {
    let tasks = statuses
        .iter()
        .enumerate()
        .map(|(i, s)| epic_task(i as i64 + 1, 10, *s))
        .collect();
    let mut app = App::new(tasks);
    app.board.epics = vec![make_epic(10)];
    app
}

/// Package #7 links tasks in these statuses.
fn package_board(statuses: &[TaskStatus]) -> App {
    let tasks: Vec<_> = statuses
        .iter()
        .enumerate()
        .map(|(i, s)| make_task(i as i64 + 1, *s))
        .collect();
    let links = tasks
        .iter()
        .map(|t| crate::models::WorkPackageLink {
            work_package_id: WorkPackageId(7),
            item: WorkPackageItem::Task(t.id),
        })
        .collect();
    let mut app = App::new(tasks);
    app.board.work_packages = vec![make_package(7, "P")];
    app.board.work_package_links = links;
    app
}

fn is_epic(item: &ColumnItem) -> bool {
    matches!(item, ColumnItem::Epic(e) if e.id == EpicId(10))
}

fn is_package(item: &ColumnItem) -> bool {
    matches!(item, ColumnItem::WorkPackage(p) if p.id == WorkPackageId(7))
}

/// Where the card is drawn: (column, selectable row) for each column holding it.
fn card_places(app: &App, is_card: fn(&ColumnItem) -> bool) -> Vec<(usize, usize)> {
    TaskStatus::ALL
        .iter()
        .enumerate()
        .filter_map(|(i, status)| {
            app.view()
                .column_items_for_status(*status)
                .iter()
                .filter(|item| item.is_selectable())
                .position(is_card)
                .map(|row| (i + 1, row))
        })
        .collect()
}

/// Whether pressing `key` with the cursor on the card took effect, read from
/// the usage it records (`KeypressRecordsFeatureUsage`).
fn key_acts(
    mut app: App,
    (col, row): (usize, usize),
    is_card: fn(&ColumnItem) -> bool,
    key: char,
) -> bool {
    app.selection_mut().set_column(col);
    app.selection_mut().set_row(col, row);
    assert!(
        app.selected_column_item()
            .is_some_and(|item| is_card(&item)),
        "the cursor at column {col}, row {row} is not on the card"
    );
    let cmds = app.handle_key(make_key(KeyCode::Char(key)));
    cmds.iter()
        .any(|c| matches!(c, Command::Usage(UsageCommand::Record(_))))
}

/// For each fixture, a state in which `docs/specs/board-layout.allium` ("Epic
/// Card Placement", `PackageCardPlacement`) draws the card: its card is drawn, and the keys `every_state` names act on
/// it there. Across all fixtures, each key in `some_state` acts somewhere.
fn assert_key_paths(
    kind: &str,
    fixtures: &[Fixture],
    is_card: fn(&ColumnItem) -> bool,
    every_state: &[char],
    some_state: &[char],
) {
    let mut acted: Vec<char> = Vec::new();
    for (state, fixture) in fixtures {
        let places = card_places(&fixture(), is_card);
        assert!(
            !places.is_empty(),
            "{kind} card ({state}) is drawn in no column"
        );
        for &key in every_state.iter().chain(some_state) {
            let acts = places
                .iter()
                .any(|&place| key_acts(fixture(), place, is_card, key));
            if acts {
                acted.push(key);
            }
            assert!(
                acts || !every_state.contains(&key),
                "{key} does nothing on the {kind} card ({state})"
            );
        }
    }
    for key in some_state {
        assert!(
            acted.contains(key),
            "{key} acts on no {kind} card in any state"
        );
    }
}

#[test]
fn every_epic_card_key_has_a_board_path() {
    use TaskStatus::*;
    let fixtures: [Fixture; 3] = [
        ("not started", || epic_board(&[Backlog])),
        ("under way", || epic_board(&[Running, Review, Backlog])),
        ("finished", || epic_board(&[Done, Done])),
    ];
    assert_key_paths(
        "epic",
        &fixtures,
        is_epic,
        &['m', 'w', 'e'],
        &['x', 'H', 'L'],
    );
}

#[test]
fn a_finished_epic_card_can_be_deleted_and_moved_back() {
    let fixture = || epic_board(&[TaskStatus::Done]);
    let places = card_places(&fixture(), is_epic);
    for key in ['x', 'H'] {
        assert!(
            places
                .iter()
                .any(|&place| key_acts(fixture(), place, is_epic, key)),
            "{key} does nothing on a finished epic's card"
        );
    }
}

#[test]
fn every_work_package_card_key_has_a_board_path() {
    use TaskStatus::*;
    let fixtures: [Fixture; 2] = [
        ("under way", || package_board(&[Running, Backlog])),
        ("finished", || package_board(&[Done])),
    ];
    assert_key_paths("work package", &fixtures, is_package, &['x', 'e'], &[]);
}
