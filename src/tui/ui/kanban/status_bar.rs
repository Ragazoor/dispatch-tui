//! Status bar at the bottom of the kanban board.
//!
//! Renders one of two flavours depending on app state:
//! * a transient status message, or
//! * mode-specific hints (Normal mode delegates to `action_hints` /
//!   `epic_action_hints` / `batch_action_hints`).

use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
    Frame,
};

use super::super::shared::{text_field_hint, HintBar};
use super::{action_hints, epic_action_hints};
use crate::keybindings::{
    hint_key, hint_keys, hint_row_keys, keys_of, yes_no_hint, KeyContext as C, KeyNamespace as N,
};
use crate::palette::{CYAN, GREEN, MUTED, PURPLE, RED, YELLOW};
use crate::tui::{App, ColumnItem, InputMode};

pub(super) fn render_status_bar(frame: &mut Frame, app: &App, area: Rect) {
    let (line, style) = status_line(app);
    // In board.normal the hints give way to the segment; a prompt or a
    // status message keeps its room and the segment takes what is left.
    let hints_yield = app.status.message.is_none() && app.input.mode == InputMode::Normal;
    let width = usize::from(area.width);
    let room = if hints_yield {
        width
    } else {
        width.saturating_sub(line.width() + 1)
    };
    let segment = board_segment(app, room);
    #[expect(
        clippy::disallowed_methods,
        reason = "the segment is cut to the bar's u16 width"
    )]
    let segment_width = u16::try_from(segment.width()).unwrap_or(u16::MAX);
    let [left, _, right] = Layout::horizontal([
        Constraint::Min(0),
        Constraint::Length(u16::from(segment_width > 0)),
        Constraint::Length(segment_width),
    ])
    .areas(area);
    frame.render_widget(Paragraph::new(line).style(style), left);
    frame.render_widget(Paragraph::new(segment), right);
}

/// The board orchestrator's segment (`board-layout.allium`, "Status Bar
/// Segment"): "N waiting · M down · running/limit", a part at zero left
/// out but running/limit, and parts dropped from the left until it fits
/// `room`.
pub(in crate::tui) fn board_segment(app: &App, room: usize) -> Line<'static> {
    let host = app.local_host_id().unwrap_or_default();
    let board = &app.board.orchestration;
    let hidden_here = |epic| {
        crate::models::hiding_epic(&app.filter.hidden_epics, &app.board.epics, epic).is_some()
    };
    let waiting = crate::models::waits_on_operator(&board.open_items, host).len();
    let down = crate::models::down_here(
        board,
        &app.board.epics,
        &app.board.tasks,
        host,
        &hidden_here,
    );
    let running = crate::models::slots_taken(
        board,
        &app.board.epics,
        &app.board.tasks,
        host,
        &hidden_here,
    );
    let mut parts: Vec<Span<'static>> = Vec::new();
    if let Some(b) = &board.board_orchestrator {
        parts.push(Span::styled(
            format!("{} {}", b.name, b.state()),
            Style::default().fg(MUTED),
        ));
    }
    if waiting > 0 {
        parts.push(Span::styled(
            format!("{waiting} waiting"),
            Style::default().fg(YELLOW).add_modifier(Modifier::BOLD),
        ));
    }
    if down > 0 {
        parts.push(Span::styled(
            format!("{down} down"),
            Style::default().fg(RED).add_modifier(Modifier::BOLD),
        ));
    }
    parts.push(Span::styled(
        format!("{running}/{}", crate::models::BOARD_MAX_ORCHESTRATORS),
        Style::default().fg(MUTED),
    ));
    let joined = |parts: &[Span<'static>]| {
        let mut spans = Vec::new();
        for (i, part) in parts.iter().enumerate() {
            if i > 0 {
                spans.push(Span::styled(" · ", Style::default().fg(MUTED)));
            }
            spans.push(part.clone());
        }
        Line::from(spans)
    };
    let mut from = 0;
    while from < parts.len() && joined(&parts[from..]).width() > room {
        from += 1;
    }
    joined(&parts[from..])
}

/// Prepend `prefix` spans to `spans` in place, preserving order.
fn prepend(spans: &mut Vec<Span<'static>>, mut prefix: Vec<Span<'static>>) {
    prefix.append(spans);
    *spans = prefix;
}

/// A simple text status line with a single foreground colour, falling back to
/// `app.status.message` when set. (`app.status.message` being `Some` is already
/// short-circuited by `status_line`, so this always resolves to `default`; the
/// override arms retain this shape for clarity.)
fn hint_text(app: &App, default: &str, color: Color) -> (Line<'static>, Style) {
    let text = app.status.message.as_deref().unwrap_or(default).to_string();
    (Line::from(text), Style::default().fg(color))
}

/// A fixed text status line with a single foreground colour. Accepts anything
/// that converts into a `Line<'static>`, so string literals borrow without an
/// allocation while owned `String`s (e.g. a formatted search prompt) move in.
fn hint(text: impl Into<Line<'static>>, color: Color) -> (Line<'static>, Style) {
    (text.into(), Style::default().fg(color))
}

/// Compute the status bar content (a styled `Line` plus a base paragraph style)
/// for the current app state. Rendering happens once, in `render_status_bar`.
///
/// The composed Normal-mode hint line is the one structurally-heavier flavour;
/// it lives in its own builder (`normal_status_line`), and everything else is
/// a fixed per-mode hint.
pub(in crate::tui) fn status_line(app: &App) -> (Line<'static>, Style) {
    if let Some(msg) = &app.status.message {
        return (Line::from(msg.clone()), Style::default().fg(YELLOW));
    }

    let t = app.key_table;
    let key = |ns, action, shown| hint_key(t, ns, None, action, shown);
    let yes_no = |ns| yes_no_hint(t, ns);
    let text_keys = |verb: &str| text_field_hint(t, verb, "cancel");
    let editor_cancel = || key(N::BoardDescriptionEditor, "cancel_input", "Esc");
    match &app.input.mode {
        InputMode::Normal => normal_status_line(app),
        InputMode::SearchTasks => hint(
            format!(
                "Search board: {}_   [{}] keep  [{}] cancel",
                app.search.query,
                key(N::BoardSearch, "search_commit", "Enter"),
                key(N::BoardSearch, "search_cancel", "Esc"),
            ),
            CYAN,
        ),
        InputMode::InputTitle => hint("Creating task: enter title", YELLOW),
        InputMode::InputDescription => hint(
            format!(
                "Creating task: opening $EDITOR for description  [{}] cancel",
                editor_cancel()
            ),
            YELLOW,
        ),
        InputMode::InputRepoPath => hint("Creating task: enter repo path", YELLOW),
        InputMode::InputTag => hint_text(
            app,
            &crate::tui::ui::tag_prompt(t, app.input.phoenix_armed()),
            YELLOW,
        ),
        InputMode::ConfirmDeleteTask(_) => hint_text(
            app,
            &format!("Delete? {}", yes_no(N::BoardConfirmDeleteTask)),
            RED,
        ),
        InputMode::QuickDispatch => hint("Quick dispatch: select repo path", YELLOW),
        InputMode::ConfirmRetry(_) => hint(crate::tui::ui::retry_keys(t, true), RED),
        InputMode::ConfirmBatchDelete => hint_text(
            app,
            &format!("Delete items? {}", yes_no(N::BoardConfirmBatchDelete)),
            RED,
        ),
        InputMode::ConfirmDone => hint_text(
            app,
            &format!("Move to Done? {}", yes_no(N::BoardConfirmDone)),
            YELLOW,
        ),
        InputMode::InputEpicTitle => hint("Creating epic: enter title", PURPLE),
        InputMode::InputEpicDescription => hint(
            format!(
                "Creating epic: opening $EDITOR for description  [{}] cancel",
                editor_cancel()
            ),
            PURPLE,
        ),
        InputMode::ConfirmDeleteEpic(_) => hint_text(
            app,
            &format!("Delete epic? {}", yes_no(N::BoardConfirmDeleteEpic)),
            RED,
        ),
        InputMode::Help => {
            let keys: Vec<String> = keys_of(t, N::BoardHelp, "close_help")
                .iter()
                .map(|k| format!("[{k}]"))
                .collect();
            hint(format!("{} to close help", keys.join(" or ")), CYAN)
        }
        InputMode::BoardFilter => hint(
            format!(
                "Board filter: [{}] next tab  [{}] toggle  [{}] close",
                key(N::BoardFilter, "filter_next_tab", "Tab"),
                key(N::BoardFilter, "filter_toggle_row", "Space"),
                hint_keys(
                    t,
                    N::BoardFilter,
                    &[("filter_close", "q"), ("filter_back", "Esc")]
                ),
            ),
            CYAN,
        ),
        InputMode::BoardFilterSearch => hint(
            format!(
                "Search epics: {}_   [{}] keep  [{}] clear",
                app.filter_overlay.epic_query,
                key(N::BoardFilterSearch, "filter_search_commit", "Enter"),
                key(N::BoardFilterSearch, "filter_search_cancel", "Esc"),
            ),
            CYAN,
        ),
        InputMode::ConfirmDeleteRepoPath(path) => hint(
            format!(
                "Delete repo path {path}? {} to confirm, any key to cancel",
                key(
                    N::BoardConfirmDeleteRepoPath,
                    "confirm_delete_repo_path_yes",
                    "y"
                )
            ),
            YELLOW,
        ),
        InputMode::ConfirmDetachTmux { .. } => hint_text(
            app,
            &format!("Detach tmux panel? {}", yes_no(N::BoardConfirmDetachTmux)),
            YELLOW,
        ),
        InputMode::ConfirmOverrideFeedOwner { .. } => hint_text(
            app,
            &format!(
                "Take over polling for this feed? {}",
                yes_no(N::BoardConfirmOverrideFeedOwner)
            ),
            YELLOW,
        ),
        InputMode::ConfirmQuit => hint(
            format!("Quit dispatch? {}", yes_no(N::BoardConfirmQuit)),
            YELLOW,
        ),
        InputMode::InputBaseBranch => hint_text(app, "Base branch: ", YELLOW),
        InputMode::InputWrapUpMode => hint_text(
            app,
            &crate::tui::ui::wrap_up_prompt(t, app.input.draft_wrap_up_mode()),
            YELLOW,
        ),
        InputMode::InputModel => {
            let seeded = app.input.task_draft.as_ref().and_then(|d| d.model);
            hint_text(app, &crate::tui::ui::model_prompt(t, seeded), YELLOW)
        }
        InputMode::ReparentEpic(_) => hint(
            format!(
                "Select new parent: navigate tree above, {} to select",
                key(
                    N::BoardPickerReparentEpic,
                    "reparent_picker_confirm",
                    "Enter"
                )
            ),
            PURPLE,
        ),
        InputMode::ConfirmReparentEpic { .. } => hint_text(
            app,
            &format!("Reparent epic? {}", yes_no(N::BoardConfirmReparentEpic)),
            PURPLE,
        ),
        InputMode::MoveTaskToEpic(_) => hint(
            format!(
                "Select target epic: navigate tree above, {} to select",
                key(
                    N::BoardPickerMoveToEpic,
                    "move_to_epic_picker_confirm",
                    "Enter"
                )
            ),
            PURPLE,
        ),
        InputMode::ConfirmMoveTaskToEpic { .. } => hint_text(
            app,
            &format!("Move task to epic? {}", yes_no(N::BoardConfirmMoveToEpic)),
            PURPLE,
        ),
        InputMode::ConfirmTrustRepo { .. } | InputMode::ConfirmTrustRepoQuickDispatch { .. } => {
            let ns = if matches!(app.input.mode, InputMode::ConfirmTrustRepo { .. }) {
                N::BoardConfirmTrustRepo
            } else {
                N::BoardConfirmTrustRepoQuickDispatch
            };
            hint_text(
                app,
                &format!("Repo not trusted — trust it? {}", yes_no(ns)),
                YELLOW,
            )
        }
        InputMode::LinkWorkPackage { .. } => {
            let ns = N::BoardPickerWorkPackage;
            hint(
                format!(
                    "Link to work package: [{}] move  [{}] toggle  [{}] close",
                    hint_keys(
                        t,
                        ns,
                        &[
                            ("work_package_picker_down", "j"),
                            ("work_package_picker_up", "k")
                        ]
                    ),
                    hint_row_keys(t, ns, "work_package_picker_toggle", &["Space", "Enter"]),
                    key(ns, "work_package_picker_close", "Esc"),
                ),
                CYAN,
            )
        }
        InputMode::InputWorkPackageTitle(_) => hint(
            format!(
                "New work package: type a title  {}",
                text_field_hint(t, "create", "back")
            ),
            CYAN,
        ),
        InputMode::KeyEditor => hint(
            "Key editor: its keys are listed at the foot of the editor".to_string(),
            CYAN,
        ),
        InputMode::KeyEditorSearch => hint(
            format!(
                "Search keys: {}_   [{}] keep  [{}] clear",
                app.input
                    .key_editor
                    .as_ref()
                    .map_or("", |e| e.query.as_str()),
                key(N::BoardKeyEditorSearch, "key_editor_search_commit", "Enter"),
                key(N::BoardKeyEditorSearch, "key_editor_search_cancel", "Esc"),
            ),
            CYAN,
        ),
        InputMode::KeyCapture => {
            let chord =
                app.input.key_editor.as_ref().is_some_and(|e| {
                    e.capture == Some(crate::tui::key_editor::CaptureKind::AddChord)
                });
            let what = if chord {
                "Press the two characters of the chord"
            } else {
                "Press the key"
            };
            hint(
                format!(
                    "{what}  [{}] cancel",
                    key(N::BoardKeyCapture, "cancel_key_capture", "Esc")
                ),
                YELLOW,
            )
        }
        InputMode::ConfirmDiscardKeyEdits => hint_text(
            app,
            &format!(
                "Drop the staged key changes? {}",
                yes_no(N::BoardConfirmDiscardKeyEdits)
            ),
            YELLOW,
        ),
        InputMode::InputDisplayName => hint(
            format!("Display name: type a name  {}", text_keys("save")),
            CYAN,
        ),
        InputMode::RenameWorkPackage(_) => {
            hint(format!("Rename work package: {}", text_keys("save")), CYAN)
        }
        InputMode::ConfirmDeleteWorkPackage(id) => {
            // The status message auto-clears after STATUS_MESSAGE_TTL while
            // the mode lives on, so rebuild the titled prompt.
            let fallback = app.board.find_work_package(*id).map_or_else(
                || {
                    format!(
                        "Delete work package? Its tasks and epics are kept {}",
                        yes_no(N::BoardConfirmDeleteWorkPackage)
                    )
                },
                |package| crate::tui::update::delete_work_package_prompt(t, package),
            );
            hint_text(app, &fallback, RED)
        }
        InputMode::ConfirmStartOrchestrator(_) => hint_text(
            app,
            &crate::tui::update::start_orchestrator_prompt(t),
            YELLOW,
        ),
    }
}

/// Normal-mode status bar: the base action hints (batch / epic / task) with the
/// active-mode badges (split, flat, active-filter, search) composed around
/// them.
fn normal_status_line(app: &App) -> (Line<'static>, Style) {
    let key_color = CYAN;
    let t = app.key_table;
    if matches!(app.board.view_mode, crate::tui::ViewMode::TaskDetail { .. }) {
        // The detail answers board.detail's keys, not the board's.
        let mut bar = HintBar::new(t, N::BoardDetail, key_color);
        bar.push_keys(
            &[("scroll_detail_down", "j"), ("scroll_detail_up", "k")],
            "scroll",
        );
        bar.push(None, "zoom_detail", "z", "zoom");
        bar.push(None, "close_detail", "q", "close");
        return (Line::from(bar.spans), Style::default());
    }
    let mut spans = if app.view().inbox_view() {
        inbox_hints(app, key_color)
    } else if app.has_selection() {
        let count = app.selected_tasks().len() + app.selected_epics().len();
        let has_tasks = !app.selected_tasks().is_empty();
        batch_action_hints(t, count, key_color, has_tasks)
    } else {
        // One column build for the cursor's item, not one per question asked
        // of it.
        match app.selected_column_item() {
            Some(ColumnItem::Epic(epic)) => epic_action_hints(t, epic, key_color),
            Some(ColumnItem::Orchestrator(_)) => super::orchestrator_action_hints(t, key_color),
            Some(ColumnItem::WorkPackage(_)) => super::package_action_hints(t, key_color),
            item => {
                let task = match item {
                    Some(ColumnItem::Task(task)) => Some(task),
                    _ => None,
                };
                let now = chrono::Utc::now();
                let in_flight = task.is_some_and(|t| app.dispatch_may_be_in_flight(t, now));
                action_hints(
                    t,
                    app.activation_context(),
                    task,
                    in_flight,
                    app.cursor_in_flattened_column(),
                    key_color,
                )
            }
        }
    };
    if !app.has_selection() {
        // orchestrators.allium: OrchestratorKey, where it acts.
        let mut orch = HintBar::new(t, N::BoardNormal, key_color);
        let on_covered_task = app
            .selected_task()
            .and_then(|task| app.covering_epic(task.epic_id))
            .is_some();
        if on_covered_task || app.current_epic_id().is_some() {
            orch.push(None, "open_orchestrator", "O", "orchestrator");
        }
        prepend(&mut spans, orch.spans);
    }
    if app.split_active() {
        let mut split = HintBar::new(t, N::BoardNormal, GREEN);
        split.push_styled(
            None,
            "toggle_split_mode",
            "s",
            "split",
            Style::default().fg(GREEN),
        );
        prepend(&mut spans, split.spans);
    }
    let (hidden_epics, hidden_packages) = app.live_hidden_counts();
    if let Some(badge) = hidden_badge(hidden_epics, hidden_packages) {
        prepend(
            &mut spans,
            vec![Span::styled(
                badge,
                Style::default().fg(YELLOW).add_modifier(Modifier::BOLD),
            )],
        );
    }
    {
        let badge = match app.filter.lens {
            crate::tui::types::Lens::Orchestrators => "[orch] ",
            crate::tui::types::Lens::Inbox => "[inbox] ",
            crate::tui::types::Lens::Flat | crate::tui::types::Lens::FlatActive => "[flat] ",
        };
        prepend(
            &mut spans,
            vec![Span::styled(
                badge,
                Style::default().fg(MUTED).add_modifier(Modifier::BOLD),
            )],
        );
    }
    if app.filter.lens.only_active() {
        prepend(
            &mut spans,
            vec![Span::styled(
                "[active] ",
                Style::default().fg(CYAN).add_modifier(Modifier::BOLD),
            )],
        );
    }
    if app.view().search_active() {
        prepend(
            &mut spans,
            vec![Span::styled(
                format!("[/{}] ", app.search.query),
                Style::default().fg(CYAN).add_modifier(Modifier::BOLD),
            )],
        );
    }
    (Line::from(spans), Style::default())
}

/// The inbox's hints: typing an answer, or moving over the items,
/// answering the selected one and the board keys that lead away.
fn inbox_hints(app: &App, key_color: Color) -> Vec<Span<'static>> {
    let t = app.key_table;
    if app.inbox.section.writing() {
        let mut bar = HintBar::new(t, N::BoardInboxAnswer, key_color);
        bar.push(None, "send_answer", "Enter", "send");
        bar.push(None, "stop_writing", "Esc", "stop typing");
        return bar.spans;
    }
    let mut bar = HintBar::new(t, N::BoardInbox, key_color);
    bar.push_keys(
        &[("navigate_row_down", "j"), ("navigate_row_up", "k")],
        "move",
    );
    bar.push(None, "write_answer", "t", "type");
    bar.push(None, "send_answer", "Enter", "send");
    let mut normal = HintBar::new(t, N::BoardNormal, key_color);
    normal.push(None, "cycle_lens_forward", "Tab", "lens");
    normal.push(None, "toggle_help", "?", "help");
    bar.spans.extend(normal.spans);
    bar.spans
}

/// `[hidden: 2 epics, 1 package] `, or `None` when nothing is hidden. Keeps a
/// forgotten hide from reading as missing work (`board-layout.allium`, "Hidden
/// Epics and Work Packages").
fn hidden_badge(epics: usize, packages: usize) -> Option<String> {
    let count = |n: usize, one: &str| match n {
        0 => None,
        1 => Some(format!("1 {one}")),
        n => Some(format!("{n} {one}s")),
    };
    let parts: Vec<String> = [count(epics, "epic"), count(packages, "package")]
        .into_iter()
        .flatten()
        .collect();
    (!parts.is_empty()).then(|| format!("[hidden: {}] ", parts.join(", ")))
}

/// Build status bar hints when tasks are batch-selected.
pub(in crate::tui) fn batch_action_hints(
    table: &'static [crate::keybindings::KeyBinding],
    count: usize,
    key_color: Color,
    has_tasks: bool,
) -> Vec<Span<'static>> {
    let count_style = Style::default().fg(YELLOW).add_modifier(Modifier::BOLD);

    let mut bar = HintBar::new(table, N::BoardNormal, key_color);
    bar.spans
        .push(Span::styled(format!("{count} selected  "), count_style));

    if has_tasks {
        bar.push(Some(C::OffEpicCard), "move_task_forward", "L", "move");
        bar.push(Some(C::OffEpicCard), "move_task_backward", "H", "back");
        bar.push(None, "toggle_ready", "R", "ready");
        bar.push(None, "toggle_bookmark", "b", "bookmark");
    }
    // 'x' completes tasks that aren't Done yet and deletes the rest, so with
    // tasks selected the label can't commit to one verb. An epics-only
    // selection always deletes.
    bar.push(
        None,
        "delete_task",
        "x",
        if has_tasks { "done/delete" } else { "delete" },
    );
    bar.push(None, "select_all", "a", "select all");
    bar.push(None, "cycle_lens_forward", "Tab", "lens");
    bar.push(None, "toggle_select", "v", "toggle");
    bar.push(Some(C::WithSelection), "clear_selection", "Esc", "clear");
    bar.spans
}
