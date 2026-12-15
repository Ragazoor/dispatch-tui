use super::*;
use crate::models::{Epic, EpicBuilder, EpicId, SubStatus, TaskBuilder, TaskId, TaskStatus};
use crate::tui::commands::UsageCommand;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    backend::TestBackend,
    buffer::Buffer,
    style::{Color, Modifier},
    Terminal,
};

/// One row of a rendered buffer as a string. The single place that knows how a
/// row is reconstructed from cells, so the three matchers below stay consistent
/// if that ever changes (e.g. multi-width glyph handling).
pub(in crate::tui) fn buffer_line(buf: &Buffer, y: u16) -> String {
    let area = buf.area();
    (area.left()..area.right())
        .map(|x| buf[(x, y)].symbol())
        .collect()
}

/// Check whether a rendered buffer contains the given text anywhere.
pub(in crate::tui) fn buffer_contains(buf: &Buffer, text: &str) -> bool {
    buffer_find_row(buf, text).is_some()
}

/// Row index of the first line in a rendered buffer containing the given text,
/// or `None`. Use over [`buffer_contains`] when the assertion is about relative
/// vertical order (e.g. which section header renders above which).
pub(in crate::tui) fn buffer_find_row(buf: &Buffer, text: &str) -> Option<u16> {
    let area = buf.area();
    (area.top()..area.bottom()).find(|&y| buffer_line(buf, y).contains(text))
}

/// Case-insensitive [`buffer_contains`]. Use when the assertion is "this text
/// is on screen" rather than "this text is in this exact case" — column headers
/// are uppercased for presentation (board-visuals.allium: "Column header bar"), so a
/// case-sensitive match there asserts styling it does not mean to pin.
pub(in crate::tui) fn buffer_contains_ignore_case(buf: &Buffer, text: &str) -> bool {
    let needle = text.to_lowercase();
    let area = buf.area();
    (area.top()..area.bottom()).any(|y| buffer_line(buf, y).to_lowercase().contains(&needle))
}

/// Where `needle` starts in the buffer: `(x, y)` of its first cell.
pub(in crate::tui) fn find_text(buf: &ratatui::buffer::Buffer, needle: &str) -> Option<(u16, u16)> {
    let area = buf.area();
    (area.top()..area.bottom()).find_map(|y| {
        let row: String = (area.left()..area.right())
            .map(|x| buf[(x, y)].symbol().to_string())
            .collect();
        let at = row.find(needle)?;
        Some((row[..at].chars().count() as u16, y))
    })
}

/// Helper: render the app into a test terminal and return the buffer.
pub(in crate::tui) fn render_to_buffer(app: &mut App, width: u16, height: u16) -> Buffer {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| ui::render(f, app)).unwrap();
    terminal.backend().buffer().clone()
}

pub(in crate::tui) fn make_key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

/// Strip telemetry `UsageCommand::Record` entries from a `cmds` vec. Used by
/// tests that assert exact command counts and don't care about usage telemetry.
pub(in crate::tui) fn without_usage(cmds: Vec<Command>) -> Vec<Command> {
    cmds.into_iter()
        .filter(|c| !matches!(c, Command::Usage(UsageCommand::Record(_))))
        .collect()
}

/// Drop the base-branch detection probe a repo with no remembered branches
/// emits (`SettingsCommand::DetectDefaultBranch`, dispatch.allium:
/// `DefaultBaseBranchIsDetectedNotAssumed`).
///
/// For a test whose subject is some other part of the creation form and which
/// asserts the step produced no commands. Filtering rather than accepting a
/// non-empty list keeps that assertion meaning what it says.
pub(in crate::tui) fn without_branch_probe(cmds: Vec<Command>) -> Vec<Command> {
    cmds.into_iter()
        .filter(|c| {
            !matches!(
                c,
                Command::Settings(
                    crate::tui::commands::SettingsCommand::DetectDefaultBranch { .. }
                )
            )
        })
        .collect()
}

/// The string settings `cmds` persist, as (key, value), in order.
pub(in crate::tui) fn persisted_settings(cmds: &[Command]) -> Vec<(String, String)> {
    cmds.iter()
        .filter_map(|c| match c {
            Command::Settings(crate::tui::commands::SettingsCommand::PersistStringSetting {
                key,
                value,
            }) => Some((key.clone(), value.clone())),
            _ => None,
        })
        .collect()
}

/// The value `cmds` persist under `key`, if any.
pub(in crate::tui) fn persisted_setting(cmds: &[Command], key: &str) -> Option<String> {
    persisted_settings(cmds)
        .into_iter()
        .find_map(|(k, v)| (k == key).then_some(v))
}

/// A lone `g` press only starts the pending `gg`-chord window (see
/// `InteractionState::pending_chord`); this backdates it past
/// `CHORD_TIMEOUT` and ticks to simulate the user going idle, so tests can
/// assert the idle backstop clears the stale chord (with no action firing)
/// without a real sleep.
pub(in crate::tui) fn resolve_pending_g_via_idle_tick(app: &mut App) -> Vec<Command> {
    let pending = app
        .interaction
        .pending_chord
        .as_mut()
        .expect("a chord's first half is pending");
    pending.started = std::time::Instant::now()
        - crate::tui::CHORD_TIMEOUT
        - std::time::Duration::from_millis(50);
    app.handle_tick()
}

/// A task fixture. Running/Review tasks come provisioned — a dispatched task
/// has a worktree and a window, and leaving them null would make the default
/// fixture `is_unprovisioned` (rendering "⚠ no worktree" on every card). Tests
/// that want an unprovisioned or detached task clear the fields explicitly.
pub(in crate::tui) fn make_task(id: u128, status: TaskStatus) -> Task {
    let builder = TaskBuilder::new(id)
        .status(status)
        .sub_status(SubStatus::default_for(status));
    let mut task = if matches!(status, TaskStatus::Running | TaskStatus::Review) {
        builder.provisioned().build()
    } else {
        builder.build()
    };
    task.sort_order = Some(i64::try_from(id).unwrap());
    task
}

/// A Running/Review task with neither a worktree nor a window — the state
/// `UnprovisionedIndicator` in `docs/specs/dispatch.allium` covers. Also
/// carries no activity stamp, so `App::dispatch_may_be_in_flight` reads it as
/// a dead claim rather than one still provisioning.
pub(in crate::tui) fn make_unprovisioned_task(id: u128, status: TaskStatus) -> Task {
    Task {
        worktree: None,
        tmux_window: None,
        last_pre_tool_use_at: None,
        ..make_task(id, status)
    }
}

pub(in crate::tui) fn make_app() -> App {
    App::new(vec![
        make_task(1, TaskStatus::Backlog),
        make_task(2, TaskStatus::Backlog),
        make_task(3, TaskStatus::Running),
        make_task(4, TaskStatus::Done),
    ])
}

pub(in crate::tui) fn make_shift_key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::SHIFT)
}

/// Extract bold key spans (like "[d]", "[Tab]") from hint spans.
pub(in crate::tui) fn hint_keys<'a>(hints: &'a [ratatui::text::Span<'static>]) -> Vec<&'a str> {
    hints
        .iter()
        .filter(|s| s.style.add_modifier.contains(Modifier::BOLD))
        .map(|s| s.content.as_ref())
        .collect()
}

pub(in crate::tui) fn make_epic(id: u128) -> Epic {
    EpicBuilder::new(id)
        .sort_order(i64::try_from(id).ok())
        .build()
}

pub(in crate::tui) fn make_epic_with_title(id: u128, title: &str) -> Epic {
    EpicBuilder::new(id)
        .title(title)
        .sort_order(i64::try_from(id).ok())
        .build()
}

/// Ids of the epic cards the current view would render, ascending — the
/// view-pass path (`visible_epics_for_effective_view`), not the per-epic
/// predicate. Shared so a signature change to that pass touches one call site.
pub(in crate::tui) fn visible_epic_ids(app: &super::App) -> Vec<u128> {
    let pass = app.view().epic_search_pass();
    let mut ids: Vec<u128> = app
        .view()
        .visible_epics_for_effective_view(&pass)
        .map(|e| e.id.0)
        .collect();
    ids.sort_unstable();
    ids
}

/// Ids of the task cards the current view would render, as a set — the twin of
/// [`visible_epic_ids`] for `tasks_for_current_view`. A set rather than a sorted
/// list because callers ask about membership, not order.
pub(in crate::tui) fn visible_task_ids(app: &super::App) -> std::collections::HashSet<TaskId> {
    app.view()
        .tasks_for_current_view()
        .iter()
        .map(|t| t.id)
        .collect()
}

/// Helper: create an app with one task + one epic in Backlog, cursor on the epic.
pub(in crate::tui) fn make_app_with_epic_selected() -> App {
    let mut app = App::new(vec![make_task(1, TaskStatus::Backlog)]);
    app.board.epics = vec![make_epic(10)];
    // Same priority (5), task (id=1) at row 0, epic (id=10) at row 1
    app.selection_mut().set_column(1); // Backlog = nav col 1
    app.selection_mut().set_row(1, 1);
    app
}

/// Helper: create a `ReparentPickerState` for `epic_id` with a default tree state.
pub(in crate::tui) fn make_reparent_picker(epic_id: EpicId) -> crate::tui::ReparentPickerState {
    crate::tui::ReparentPickerState {
        epic_id,
        tree_state: std::cell::RefCell::new(tui_tree_widget::TreeState::default()),
        items: vec![],
    }
}

pub(in crate::tui) fn make_review_subtask(id: u128, epic_id: u128, sort_order: i64) -> Task {
    let mut task = make_task(id, TaskStatus::Review);
    task.epic_id = Some(EpicId(epic_id));
    task.worktree = Some(format!("/repo/.worktrees/{id}-task-{id}"));
    task.sort_order = Some(sort_order);
    task
}

/// Find a text span in the buffer and return the style of its first character.
pub(in crate::tui) fn find_style_of(buf: &Buffer, text: &str) -> Option<ratatui::style::Style> {
    let area = buf.area();
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            let remaining = (area.right() - x) as usize;
            if remaining < text.len() {
                break;
            }
            let segment: String = (0..text.len() as u16)
                .map(|dx| buf[(x + dx, y)].symbol().to_string())
                .collect();
            if segment == text {
                return Some(buf[(x, y)].style());
            }
        }
    }
    None
}

/// Extract the foreground color of the first `[` bracket in the given row.
pub(in crate::tui) fn first_bracket_fg(buf: &Buffer, row: u16) -> Option<Color> {
    let area = buf.area();
    for x in area.left()..area.right() {
        if buf[(x, row)].symbol() == "[" {
            return Some(buf[(x, row)].fg);
        }
    }
    None
}

/// Step the lens forward (the Tab path) until it is `target`.
pub(in crate::tui) fn cycle_lens_to(app: &mut App, target: crate::tui::types::Lens) {
    while app.filter.lens != target {
        app.update(Message::Task(crate::tui::messages::TaskMessage::CycleLens(
            crate::tui::types::MoveDirection::Forward,
        )));
    }
}

/// A work package with a fixed timestamp.
pub(in crate::tui) fn make_package(id: i64, title: &str) -> crate::models::WorkPackage {
    let at = chrono::DateTime::from_timestamp(1_700_000_000, 0).expect("valid timestamp");
    crate::models::WorkPackage {
        id: crate::models::WorkPackageId(id),
        title: title.to_string(),
        description: String::new(),
        sort_order: None,
        created_by: None,
        created_at: at,
        updated_at: at,
    }
}

/// Link `item` into package `package`.
pub(in crate::tui) fn link(
    package: i64,
    item: crate::models::WorkPackageItem,
) -> crate::models::WorkPackageLink {
    crate::models::WorkPackageLink {
        work_package_id: crate::models::WorkPackageId(package),
        item,
    }
}

/// A task of `status` under epic `epic_id`.
pub(in crate::tui) fn epic_task(id: u128, epic_id: u128, status: TaskStatus) -> Task {
    Task {
        epic_id: Some(EpicId(epic_id)),
        ..make_task(id, status)
    }
}

/// The epic views showing, innermost first; empty on the board.
pub(in crate::tui) fn trail(app: &App) -> Vec<EpicId> {
    let mut out = vec![];
    let mut view = &app.board.view_mode;
    while let ViewMode::Epic {
        epic_id, parent, ..
    } = view
    {
        out.push(*epic_id);
        view = parent;
    }
    out
}
