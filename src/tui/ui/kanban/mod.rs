//! Kanban board rendering: top-level entry point, summary/status bar, and
//! shared color helpers. Card, column, popup, and project-panel rendering
//! live in sibling sub-modules.

mod cards;
mod columns;
mod inbox;
mod orchestrator_header;
mod popups;
mod status_bar;

pub(in crate::tui) use popups::{build_reparent_tree, tree_state_at};

#[cfg(test)]
mod tests;

use super::input_form::{
    confirm_retry_lines, input_base_branch_lines, input_description_lines,
    input_epic_description_lines, input_epic_title_lines, input_model_lines, input_repo_path_lines,
    input_tag_lines, input_title_lines, input_wrap_up_mode_lines, quick_dispatch_lines, FormStyles,
    MODEL_STEP_LINES, PHOENIX_ARMED_TAG_STEP_LINES, WRAP_UP_STEP_LINES,
};
use super::shared::{render_top_indicators, rounded_block, HintBar};
use crate::keybindings::{KeyBinding, KeyContext, KeyContext as C, KeyNamespace};
use crate::palette::{
    header_label_focused, header_label_unfocused, mix, BLUE, BOARD_GROUND, BOARD_GROUND_FOCUSED,
    BORDER, CARD_BORDER, CARD_SURFACE, CURSOR_BORDER, CYAN, FG, GREEN, HEADER_BG,
    HEADER_BG_FOCUSED, MUTED, PURPLE, RED, SELECT_ALL_HIGHLIGHT_BG, YELLOW,
};

use crate::models::{Epic, Task, TaskStatus};
use crate::tui::{App, ColumnItem, ColumnLayout, InputMode};
use chrono::Utc;
use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph, Wrap},
    Frame,
};

use columns::{compute_columns_data, render_columns};
use popups::{
    render_board_filter_overlay, render_error_popup, render_help_overlay,
    render_key_editor_overlay, render_move_task_overlay, render_reparent_epic_overlay,
    render_task_detail_overlay, render_work_package_picker_overlay,
    render_work_package_rename_overlay,
};
#[cfg(test)]
pub(in crate::tui) use status_bar::batch_action_hints;
use status_bar::render_status_bar;

/// A column's identity colour — the single source of truth for it.
///
/// `const` so that everything derived from a hue (the header labels, chiefly)
/// can be computed from this at compile time rather than pasted in as literals.
pub(in crate::tui) const fn column_color(status: TaskStatus) -> Color {
    match status {
        TaskStatus::Backlog => BLUE,
        TaskStatus::Running => YELLOW,
        TaskStatus::Review => PURPLE,
        TaskStatus::Done => GREEN,
    }
}

/// Highlight fill for the select-all checkbox in a focused column header.
///
/// One neutral value rather than a per-column ramp. It was a third hued ramp
/// derived from the column identity; with the header fill and the card surface
/// both neutral, a hued checkbox would be the only hued *fill* on the board
/// (`board-visuals.allium`: "Column header bar"). It takes no `TaskStatus` for that
/// reason — there is nothing per-column left to vary.
pub(in crate::tui) fn select_all_highlight_bg() -> Color {
    SELECT_ALL_HIGHLIGHT_BG
}

/// Neutral ground for a column, uniform across every column.
///
/// The `status` parameter is deliberately unused: `board-visuals.allium` ("Column ground
/// and card surface") makes the ground *the same colour in every column* at a
/// given focus state. The underscore records that intent — it does not enforce
/// it, since nothing stops a later edit renaming the binding and matching on it.
/// What enforces it is `board_ground_is_uniform_across_columns` in
/// `src/tui/tests/rendering.rs`, which is also why the parameter is retained:
/// the test needs something to vary, and the signature stays symmetric with
/// `column_header_fg`, which does use its status.
///
/// Focus raises the ground's lightness without tinting it
/// (`NeutralRampIsStrictlyAscending`).
pub(in crate::tui) fn column_bg_color(_status: TaskStatus, is_focused: bool) -> Color {
    if is_focused {
        BOARD_GROUND_FOCUSED
    } else {
        BOARD_GROUND
    }
}

/// The fill every card is drawn on — the top of the neutral ramp.
pub(in crate::tui) fn card_surface_color() -> Color {
    CARD_SURFACE
}

/// The fill a *selected* card is drawn on.
///
/// Equal to [`card_surface_color`] by design (`board-visuals.allium` invariant
/// `SelectionDoesNotLiftTheFill`): selection is carried by frame hue and title
/// weight, not by a lighter fill. Kept as its own function so the equality is
/// something a test can assert rather than something a reader has to infer.
pub(in crate::tui) fn selected_card_surface_color() -> Color {
    CARD_SURFACE
}

/// A healthy resting card's frame colour.
///
/// Neutral because the frame is a *state* channel: a card with nothing to report
/// says nothing (`board-visuals.allium`: "Selection").
pub(in crate::tui) fn card_border_color() -> Color {
    CARD_BORDER
}

/// The selected card's frame colour — a near-white owned by nothing else.
///
/// The cursor is deliberately outside the hue vocabulary. The frame carries
/// state, so a cursor drawn in any hue would be competing with the alarm colours
/// it sits among; on the Running column it would have been the same amber that
/// means needs-input.
pub(in crate::tui) fn cursor_border_color() -> Color {
    CURSOR_BORDER
}

/// Neutral fill for a column's header bar, uniform across every column.
///
/// The bar carries no hue: identity lives in the *label* (see
/// [`column_header_fg`]), and the fill only steps lighter when the column is
/// focused (`board-visuals.allium`: "Column header bar"). The superseded fill was a
/// per-column darkened wash of the identity colour, tuned to sit on the
/// per-column tinted grounds that no longer exist.
///
/// `status` is deliberately unused, same as in [`column_bg_color`]: the
/// underscore records the intent rather than enforcing it. `header_fill_is_
/// uniform_across_columns` in `src/tui/tests/rendering.rs` is what actually
/// catches a hue re-entering the fill.
pub(in crate::tui) fn column_header_bg(_status: TaskStatus, is_focused: bool) -> Color {
    if is_focused {
        HEADER_BG_FOCUSED
    } else {
        HEADER_BG
    }
}

/// Label colour for a column's header bar — the column's identity surface.
///
/// With the fill neutral, the label is where the column's hue lives and the only
/// place focus can be read as colour intensity. It carries the hue at *both*
/// focus states and only its brightness moves ("Focus is intensity, not
/// colour-vs-absence"): unfocused is the hue dimmed toward the fill, focused is
/// the hue brightened toward white.
///
/// Neither state is the literal palette token: unfocused is the hue mixed 30%
/// into [`HEADER_BG`], focused is the hue mixed 25% toward white. Both are
/// *derived* from [`column_color`] at compile time rather than written out, so
/// changing a hue moves its header labels with it. Hardcoding them left a gap no
/// test could close — four literals that happened to be distinct and correctly
/// ordered would satisfy every assertion while having nothing to do with the
/// column's actual hue.
pub(in crate::tui) const fn column_header_fg(status: TaskStatus, is_focused: bool) -> Color {
    let hue = column_color(status);
    if is_focused {
        header_label_focused(hue)
    } else {
        header_label_unfocused(hue)
    }
}

/// Unicode status icon for the metadata line of each card.
pub(super) fn status_icon(status: TaskStatus) -> &'static str {
    match status {
        TaskStatus::Backlog => "◦",
        TaskStatus::Running => "◉",
        TaskStatus::Review => "◎",
        TaskStatus::Done => "✓",
    }
}

/// Compute how tall the detail/input panel should be based on the current input mode.
/// Expands when a repo list is being shown so all repos (plus cursor) are visible.
///
/// Zero for any mode whose prompt is not drawn in this panel — the default
/// `Normal` mode, but also every mode whose UI lives elsewhere (a y/n
/// confirmation in the status bar, the live search bar, the help/repo-filter
/// overlays, an epic/task picker overlay). Reserving rows for those left an
/// empty bordered box under the columns (board-layout.allium: "Board Vertical
/// Layout"). The list here must stay the mirror image of [`render_input_form`]'s
/// match — a mode added to one belongs in the other.
fn input_panel_height(app: &App, area_height: u16) -> u16 {
    // Fixed overhead: indicators(1) + summary(1) + kanban_min(6) + status_bar(1) = 9
    let overhead: u16 = 9;
    let max_height = area_height.saturating_sub(overhead).max(8);
    match &app.input.mode {
        // The candidate pickers: one row per listed candidate plus the rows
        // their form spends around the list (input_form's *_FORM_ROWS), so
        // the hint row under the list is never clipped.
        InputMode::QuickDispatch | InputMode::InputRepoPath | InputMode::InputBaseBranch => {
            use crate::tui::ui::input_form::{
                BASE_BRANCH_FORM_ROWS, QUICK_DISPATCH_FORM_ROWS, REPO_PATH_FORM_ROWS,
            };
            let form_rows = match app.input.mode {
                InputMode::QuickDispatch => QUICK_DISPATCH_FORM_ROWS,
                InputMode::InputRepoPath => REPO_PATH_FORM_ROWS,
                _ => BASE_BRANCH_FORM_ROWS,
            };
            let listed = app.picker_row_count().unwrap_or_default() as u16;
            (listed + form_rows).clamp(8, max_height)
        }
        // PhoenixArming's second pass (docs/specs/tasks.allium: CreateTask)
        // adds a settled "Phoenix: yes" line above the picker, so this step
        // renders one line more than its siblings. Same `lines + borders`
        // arithmetic as the arms above, taken from the render's own exported
        // count rather than restating it, and still without building the `Vec`
        // on this per-frame path. It lands back on 8 once clamped — the point
        // is that it is derived, so a step that grows another line raises the
        // reservation with it instead of silently overflowing the border.
        //
        // The clamp is load-bearing here in a way it is not for the bare `8`
        // arms: `max_height` floors at 8, so those can never exceed it, and
        // this is the first arm whose formula can. Unclamped, a short terminal
        // would get a panel taller than the layout has to give and the solver
        // would take the row off the board's stated minimum.
        InputMode::InputTag if app.input.phoenix_armed() => {
            (PHOENIX_ARMED_TAG_STEP_LINES + 2).clamp(8, max_height)
        }
        InputMode::InputModel => (MODEL_STEP_LINES + 2).clamp(8, max_height),
        InputMode::InputWrapUpMode => (WRAP_UP_STEP_LINES + 2).clamp(8, max_height),
        InputMode::InputTitle
        | InputMode::InputTag
        | InputMode::InputDescription
        | InputMode::ConfirmRetry(_)
        | InputMode::InputEpicTitle
        | InputMode::InputEpicDescription => 8,
        _ => 0,
    }
}

/// Top-level render function.
pub fn render(frame: &mut Frame, app: &mut App) {
    let full_area = frame.area();
    let now = Utc::now();

    // When split mode is active, wrap everything in a focus border.
    let area = if app.split_active() {
        let border_color = if app.split_focused() { CYAN } else { BORDER };
        let block = rounded_block(border_color);
        frame.render_widget(block, full_area);
        Rect {
            x: full_area.x + 1,
            y: full_area.y + 1,
            width: full_area.width.saturating_sub(2),
            height: full_area.height.saturating_sub(2),
        }
    } else {
        full_area
    };

    let panel_h = input_panel_height(app, area.height);
    // epics.allium: OrchestratorHeader, at most a third of the board's rows.
    let board_rows = area.height.saturating_sub(3 + panel_h);
    // The columns keep their minimum of 6 rows.
    let header_rows = (board_rows / 3).min(board_rows.saturating_sub(6));
    let header =
        orchestrator_header::orchestrator_header_lines(app, area.width, usize::from(header_rows));
    #[expect(
        clippy::disallowed_methods,
        reason = "the header is capped at header_rows, far below u16::MAX"
    )]
    let header_h = u16::try_from(header.len()).unwrap_or(0);
    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .constraints(vec![
            Constraint::Length(1),        // top indicator bar
            Constraint::Length(1),        // summary row
            Constraint::Length(header_h), // orchestrator header
            Constraint::Min(6),           // kanban board
            Constraint::Length(panel_h),  // input form
            Constraint::Length(1),        // status bar
        ])
        .split(area);

    if app.view().inbox_view() {
        // "Inbox": the summary row and the columns are one band.
        let band = vertical[1].union(vertical[3]);
        render_top_indicators(frame, app, vertical[0]);
        inbox::render_inbox(frame, app, band);
        render_input_form_panel(frame, app, vertical[4]);
        render_status_bar(frame, app, vertical[5]);
        render_overlays(frame, app, area);
        return;
    }
    let epic_stats = app.cached_epic_stats();
    // Build the ColumnLayout once per frame (4 sorts total) so both
    // render_summary and the column-item building can share the result.
    let layout = ColumnLayout::build(app);
    render_top_indicators(frame, app, vertical[0]);
    render_summary(frame, app, &layout, vertical[1]);
    frame.render_widget(Paragraph::new(header), vertical[2]);
    // Immutable phase: compute all column rendering data while `layout` is alive.
    // Both `app` (&App reborrow) and `layout` (&ColumnLayout, which holds &App)
    // are immutable borrows — Rust allows multiple simultaneous immutable borrows.
    let cols_data = compute_columns_data(app, &layout, &epic_stats, vertical[3], now);
    // `layout` is last used above; its borrow on `app` ends here (NLL),
    // allowing the mutable list-state updates in render_columns.
    render_columns(frame, app, cols_data);
    render_input_form_panel(frame, app, vertical[4]);
    render_status_bar(frame, app, vertical[5]);
    render_overlays(frame, app, area);
}

/// The overlays every board view can open over its bands.
fn render_overlays(frame: &mut Frame, app: &mut App, area: Rect) {
    render_help_overlay(frame, app, area);
    render_board_filter_overlay(frame, app, area);
    render_task_detail_overlay(frame, app, area);
    render_reparent_epic_overlay(frame, app, area);
    render_move_task_overlay(frame, app, area);
    render_work_package_picker_overlay(frame, app, area);
    render_work_package_rename_overlay(frame, app, area);
    render_key_editor_overlay(frame, app, area);
    // Last, so a refusal is never hidden under an overlay.
    render_error_popup(frame, app, area);
}

/// Layout constraints for the kanban board: content columns interleaved with
/// 1-char separator columns. Separators are at odd indices, content at even.
/// Returns 7 constraints for the 4 task columns (board-layout.allium:
/// "Navigation column layout" — there is no fifth, edge column any more).
pub(super) fn board_column_constraints() -> Vec<Constraint> {
    let n = TaskStatus::COLUMN_COUNT as u32;
    let mut constraints = Vec::with_capacity((n * 2 - 1) as usize);
    for i in 0..n {
        if i > 0 {
            constraints.push(Constraint::Length(1));
        }
        constraints.push(Constraint::Ratio(1, n));
    }
    constraints
}

pub(super) fn render_column_separator(frame: &mut Frame, area: Rect) {
    if area.width == 0 {
        return;
    }
    let buf = frame.buffer_mut();
    for y in area.top()..area.bottom() {
        buf[(area.x, y)]
            .set_symbol("\u{2502}") // │
            .set_style(Style::default().fg(BORDER));
    }
}

struct SummarySegment {
    label: String,
    /// Card count (task and epic cards, folded ones included), rendered after
    /// the label at reduced emphasis.
    count: String,
    /// Header-bar fill and label colors, resolved per column identity + focus
    /// (`board-visuals.allium`: "Column header bar").
    header_bg: Color,
    header_fg: Color,
    is_focused: bool,
    checkbox: CheckboxInfo,
}

enum CheckboxInfo {
    Task {
        all_selected: bool,
        on_select_all: bool,
    },
    None,
}

fn render_summary(frame: &mut Frame, app: &App, layout: &ColumnLayout, area: Rect) {
    let sel = app.selected_column();
    // The board's own constraints, separator columns included, so the summary row
    // is split on exactly the same grid as the columns beneath it. These used to be
    // a separate `Ratio(1, n)` split with no separators, which divided the width
    // differently and left every header bar drifting out of line with its column —
    // a fill bleeding past the separator into its neighbour. Two splits of one
    // width cannot be kept in step by hand, so there is only one split now.
    let all_areas = Layout::default()
        .direction(Direction::Horizontal)
        .constraints(board_column_constraints())
        .split(area);

    // The split interleaves content and separator columns; take the even indices,
    // exactly as `compute_columns_data` does for the board. The separator cells on
    // this row are left unpainted, so a header bar ends where its column ends.
    let col_segments: Vec<Rect> = (0..all_areas.len())
        .step_by(2)
        .map(|i| all_areas[i])
        .collect();

    let segments = build_summary_segments(app, layout, sel);

    debug_assert_eq!(
        segments.len(),
        col_segments.len(),
        "summary segment count must match the content-column count"
    );
    for (i, seg) in segments.iter().enumerate() {
        render_summary_segment(frame, seg, col_segments[i]);
    }
}

fn build_summary_segments(app: &App, layout: &ColumnLayout, sel: usize) -> Vec<SummarySegment> {
    let mut segments: Vec<SummarySegment> = Vec::new();

    for (idx, &status) in TaskStatus::ALL.iter().enumerate() {
        let is_focused = sel == idx + 1;
        segments.push(task_column_segment(app, layout, status, is_focused));
    }

    segments
}

fn task_column_segment(
    app: &App,
    layout: &ColumnLayout,
    status: TaskStatus,
    is_focused: bool,
) -> SummarySegment {
    let items = layout.get(status);
    // Cards, hidden ones included, and never a section header. The number
    // answers how much work is in the column, and folding is a choice about
    // screen space rather than about the work (board-layout.allium: "Collapsed
    // Sections"), so it must not move when a section folds.
    let count: usize = items
        .iter()
        .map(|i| match i {
            ColumnItem::Task(_) | ColumnItem::Epic(_) | ColumnItem::Orchestrator(_) => 1,
            ColumnItem::FoldedSection(h) => h.hidden,
            ColumnItem::FoldedEpic(h) => h.hidden,
            // A package card is a view onto work counted elsewhere, not work.
            ColumnItem::WorkPackage(_)
            | ColumnItem::SubstatusLabel(_)
            | ColumnItem::EpicHeader(_)
            | ColumnItem::OrphanSeparator => 0,
        })
        .sum();
    let prefix = if is_focused { "\u{25b8} " } else { "\u{25e6} " };
    // Label uppercased, count carried separately so it can render at reduced
    // emphasis (board-visuals.allium: "Column header bar").
    let label = format!("{}{}", prefix, status.as_str().to_uppercase());

    let checkbox = if is_focused && !app.view().orchestrator_view() {
        // The checkbox is about the cards select-all acts on, so anything that
        // is not a card is skipped rather than counted — a folded section's
        // header included, even though it is selectable.
        let (n, all_selected) = items.iter().fold((0usize, true), |(n, all), item| {
            let selected = match item {
                ColumnItem::Task(t) => app.selected_tasks().contains(&t.id),
                ColumnItem::Epic(e) => app.selected_epics().contains(&e.id),
                ColumnItem::WorkPackage(_)
                | ColumnItem::Orchestrator(_)
                | ColumnItem::FoldedSection(_)
                | ColumnItem::FoldedEpic(_)
                | ColumnItem::EpicHeader(_)
                | ColumnItem::SubstatusLabel(_)
                | ColumnItem::OrphanSeparator => return (n, all),
            };
            (n + 1, all && selected)
        });
        CheckboxInfo::Task {
            all_selected: n > 0 && all_selected,
            on_select_all: app.on_select_all(),
        }
    } else {
        CheckboxInfo::None
    };

    SummarySegment {
        label,
        count: format!(" {count}"),
        header_bg: column_header_bg(status, is_focused),
        header_fg: column_header_fg(status, is_focused),
        is_focused,
        checkbox,
    }
}

fn render_summary_segment(frame: &mut Frame, seg: &SummarySegment, area: Rect) {
    // The header is a filled bar in the column's identity color; focus is
    // carried by the fill/label intensity and bold, never by dropping the hue
    // (board-visuals.allium: "Focus is intensity, not colour-vs-absence").
    let bar_style = Style::default().bg(seg.header_bg);
    let mut label_style = bar_style.fg(seg.header_fg);
    if seg.is_focused {
        label_style = label_style.add_modifier(Modifier::BOLD);
    }
    // Count sits at reduced emphasis against the same fill.
    let count_style = bar_style.fg(dim_against(seg.header_fg, seg.header_bg));

    let mut spans = vec![
        Span::styled(seg.label.clone(), label_style),
        Span::styled(seg.count.clone(), count_style),
    ];
    if let CheckboxInfo::Task {
        all_selected,
        on_select_all,
    } = &seg.checkbox
    {
        let checkbox = if *all_selected { " [x]" } else { " [ ]" };
        let checkbox_style = if *on_select_all {
            bar_style
                .bg(select_all_highlight_bg())
                .fg(FG)
                .add_modifier(Modifier::BOLD)
        } else {
            count_style
        };
        spans.push(Span::styled(checkbox, checkbox_style));
    }

    // Paint the whole segment with the bar fill first so the tint runs edge to
    // edge, then draw the centred label over it.
    frame.render_widget(Block::default().style(bar_style), area);
    let paragraph = Paragraph::new(Line::from(spans))
        .style(bar_style)
        .alignment(Alignment::Center);
    frame.render_widget(paragraph, area);
}

/// Midpoint between a label color and its background — used for the header's
/// item count, which must read as secondary to the label without losing the
/// column's hue.
fn dim_against(fg: Color, bg: Color) -> Color {
    match (fg, bg) {
        // The midpoint, via the palette's blend rather than a second copy of the
        // arithmetic. Guarded on both being Rgb so the non-Rgb fallback stays a
        // fallback: `mix` panics on anything else, and a render function must not.
        (Color::Rgb(..), Color::Rgb(..)) => mix(fg, bg, 50),
        _ => MUTED,
    }
}

fn render_input_form_panel(frame: &mut Frame, app: &App, area: Rect) {
    if render_input_form(frame, app, area) {
        return;
    }
    // Empty panel — just a top border separator when no input form is active
    let block = Block::default()
        .borders(Borders::TOP)
        .border_style(Style::default().fg(BORDER));
    frame.render_widget(Paragraph::new("").block(block), area);
}

/// Rows `text` occupies when rendered by a `Paragraph` with `Wrap { trim: false }`.
///
/// Asks ratatui itself, so display cells and word-boundary wrapping match the
/// widget that draws the text.
pub(super) fn wrapped_line_count(text: &str, width: usize) -> usize {
    let Ok(width) = u16::try_from(width) else {
        return text.lines().count();
    };
    if width == 0 {
        return 0;
    }
    let lines: Vec<Line> = text.lines().map(Line::from).collect();
    Paragraph::new(lines)
        .wrap(Wrap { trim: false })
        .line_count(width)
}

fn render_input_form(frame: &mut Frame, app: &App, area: Rect) -> bool {
    let styles = FormStyles {
        completed: Style::default().fg(FG),
        active: Style::default().fg(YELLOW).add_modifier(Modifier::BOLD),
        hint: Style::default().fg(MUTED),
    };

    let lines: Vec<Line> = match &app.input.mode {
        InputMode::InputTitle => input_title_lines(app, area, &styles),
        InputMode::InputTag => input_tag_lines(app, area, &styles),
        InputMode::InputDescription => input_description_lines(app, area, &styles),
        InputMode::InputRepoPath => input_repo_path_lines(app, area, &styles),
        InputMode::InputBaseBranch => input_base_branch_lines(app, area, &styles),
        InputMode::InputWrapUpMode => input_wrap_up_mode_lines(app, area, &styles),
        InputMode::InputModel => input_model_lines(app, area, &styles),
        InputMode::QuickDispatch => quick_dispatch_lines(app, area, &styles),
        InputMode::ConfirmRetry(id) => confirm_retry_lines(app, *id),
        InputMode::InputEpicTitle => input_epic_title_lines(app, area, &styles),
        InputMode::InputEpicDescription => input_epic_description_lines(app, area, &styles),
        _ => return false,
    };

    let is_epic_input = matches!(
        app.input.mode,
        InputMode::InputEpicTitle | InputMode::InputEpicDescription
    );

    let block_title = match &app.input.mode {
        InputMode::QuickDispatch => " Quick Dispatch ",
        InputMode::ConfirmRetry(_) => " Retry Agent ",
        _ if is_epic_input => " New Epic ",
        _ => " New Task ",
    };

    let border_color = match &app.input.mode {
        InputMode::ConfirmRetry(_) => RED,
        _ if is_epic_input => PURPLE,
        _ => YELLOW,
    };

    let block = rounded_block(border_color).title(block_title);

    let paragraph = Paragraph::new(lines)
        .block(block)
        .wrap(Wrap { trim: false });
    frame.render_widget(paragraph, area);
    true
}

/// Build context-sensitive keybinding hint spans for the status bar.
/// Returns styled spans showing available actions for the selected task.
/// Each hint names the key of the board.normal row it stands for in `table`
/// (`HintsNameOnlyTableKeys` in `docs/specs/keybindings.allium`).
///
/// `space` is the activation rung the cursor's card is on
/// ([`crate::tui::App::activation_context`]); Space's hint names the key of
/// that rung's row, so a split pane's `swap_split_pane` row is the one shown
/// when it is the one that answers. `None` reads each label's usual row.
///
/// `dispatch_in_flight` comes from [`crate::tui::App::dispatch_may_be_in_flight`].
/// It is not cosmetic: an unprovisioned task is indistinguishable from one
/// mid-provisioning, and advertising retry on the latter invites a second
/// dispatch. See `RetryReachableInPlace` in `docs/specs/dispatch.allium`.
pub(in crate::tui) fn action_hints(
    table: &'static [KeyBinding],
    space: Option<KeyContext>,
    task: Option<&Task>,
    dispatch_in_flight: bool,
    enter_jumps_to_epic: bool,
    key_color: Color,
) -> Vec<Span<'static>> {
    let mut bar = HintBar::new(table, KeyNamespace::BoardNormal, key_color);
    // The row Space runs on this card: the rung's own row, else `default`.
    let space_row = |default: KeyContext, action: &'static str| {
        space
            .and_then(|c| {
                crate::keybindings::bindings_in(table, KeyNamespace::BoardNormal)
                    .find(|b| b.context == Some(c))
                    .map(|b| (Some(c), b.action))
            })
            .unwrap_or((Some(default), action))
    };

    if let Some(task) = task {
        let off_epic = Some(C::OffEpicCard);
        match task.status {
            TaskStatus::Backlog => {
                // One name for starting a task, whether or not a plan is
                // attached. The no-plan case used to read "brainstorm", naming
                // a design step the dispatch prompt no longer has (#4366) —
                // and the plan's presence changes what the agent is told to do
                // first, not what the user is doing by pressing Space.
                let (context, action) = space_row(C::BacklogTask, "dispatch_task");
                bar.push(context, action, "Space", "dispatch");
                bar.push(None, "toggle_ready", "R", "ready");
                bar.push(None, "edit_task", "e", "edit");
                bar.push(off_epic, "move_task_forward", "L", "move");
                bar.push(None, "delete_task", "x", "done");
            }
            TaskStatus::Running => {
                if task.tmux_window.is_some() {
                    let (context, action) = space_row(C::TaskWithWindow, "jump_to_tmux");
                    bar.push(context, action, "Space", "session");
                } else if task.worktree.is_some() {
                    if space != Some(C::TaskDispatching) {
                        let (context, action) = space_row(C::TaskWithWorktree, "resume_task");
                        bar.push(context, action, "Space", "resume");
                    }
                } else if !dispatch_in_flight {
                    // Unprovisioned: nothing to jump to or resume, but Space
                    // opens the kill-and-retry dialog. See RetryReachableInPlace
                    // in docs/specs/dispatch.allium.
                    let (context, action) = space_row(C::StuckTask, "open_retry_dialog");
                    bar.push(context, action, "Space", "retry");
                }
                bar.push(None, "edit_task", "e", "edit");
                bar.push(off_epic, "move_task_forward", "L", "move");
                bar.push(off_epic, "move_task_backward", "H", "back");
                bar.push(None, "delete_task", "x", "done");
            }
            TaskStatus::Review => {
                if task.tmux_window.is_some() {
                    let (context, action) = space_row(C::TaskWithWindow, "jump_to_tmux");
                    bar.push(context, action, "Space", "session");
                    bar.push(None, "detach_tmux", "T", "detach");
                } else if task.worktree.is_some() {
                    let (context, action) = space_row(C::TaskWithWorktree, "resume_task");
                    bar.push(context, action, "Space", "resume");
                }
                bar.push(None, "edit_task", "e", "edit");
                bar.push(off_epic, "move_task_forward", "L", "move");
                bar.push(off_epic, "move_task_backward", "H", "back");
                bar.push(None, "delete_task", "x", "done");
            }
            TaskStatus::Done => {
                bar.push(None, "edit_task", "e", "edit");
                bar.push(off_epic, "move_task_backward", "H", "back");
                bar.push(None, "delete_task", "x", "delete");
            }
        }
        if task.url.is_some() {
            bar.push(None, "open_pr_url", "p", "open URL");
        }
    }

    if let Some(task) = task {
        // `Enter` on a task card in a flattened column jumps to the task's
        // epic (and does nothing for a task with no epic); elsewhere it opens
        // the detail (`jump_to_task_epic` / `open_task_detail`).
        match (enter_jumps_to_epic, task.epic_id) {
            (false, _) => bar.push(
                Some(C::OnUnflattenedTaskCard),
                "open_task_detail",
                "Enter",
                "detail",
            ),
            (true, Some(_)) => bar.push(
                Some(C::OnFlattenedTaskCard),
                "jump_to_task_epic",
                "Enter",
                "epic",
            ),
            (true, None) => {}
        }
        bar.push(None, "copy_task", "c", "copy");
    }
    bar.push(None, "select_all", "a", "select all");
    bar.push(None, "create_task", "n", "new");
    bar.push(None, "create_epic", "E", "epic");
    bar.push(None, "quick_dispatch", "D", "quick");
    bar.push(None, "toggle_split_mode", "s", "split");
    bar.push(None, "cycle_lens_forward", "Tab", "lens");
    bar.push(None, "open_board_filter", "f", "filter");
    bar.push(None, "search_tasks", "/", "search");
    bar.push(None, "toggle_help", "?", "help");

    bar.spans
}

/// Status bar hints for a work package card (`work-packages.allium`). A
/// package has no status, so there is nothing to move.
pub(in crate::tui) fn package_action_hints(
    table: &'static [KeyBinding],
    key_color: Color,
) -> Vec<Span<'static>> {
    let mut bar = HintBar::new(table, KeyNamespace::BoardNormal, key_color);
    bar.push(
        Some(C::OnWorkPackageCard),
        "enter_work_package",
        "Space",
        "open",
    );
    bar.push(None, "edit_task", "e", "rename");
    bar.push(None, "delete_task", "x", "delete");
    bar.push(None, "create_task", "n", "new");
    bar.push(None, "create_epic", "E", "epic");
    bar.push(None, "search_tasks", "/", "search");
    bar.push(None, "toggle_help", "?", "help");
    bar.spans
}

/// Status bar hints for an orchestrator card (`orchestrators.allium:
/// KeysOnTheCard`): only the keys that act on it.
pub(in crate::tui) fn orchestrator_action_hints(
    table: &'static [KeyBinding],
    key_color: Color,
) -> Vec<Span<'static>> {
    let mut bar = HintBar::new(table, KeyNamespace::BoardNormal, key_color);
    bar.push(Some(C::OnOrchestratorCard), "enter_epic", "Enter", "open");
    bar.push(
        Some(C::OnOrchestratorCard),
        "open_orchestrator",
        "Space",
        "orchestrator",
    );
    bar.push(None, "edit_task", "e", "edit");
    bar.push(None, "delete_task", "x", "delete");
    bar.push(None, "cycle_lens_forward", "Tab", "lens");
    bar.push(None, "open_board_filter", "f", "filter");
    bar.push(None, "search_tasks", "/", "search");
    bar.push(None, "toggle_help", "?", "help");
    bar.spans
}

/// Build context-sensitive keybinding hints for a selected epic.
pub(in crate::tui) fn epic_action_hints(
    table: &'static [KeyBinding],
    epic: &Epic,
    key_color: Color,
) -> Vec<Span<'static>> {
    let mut bar = HintBar::new(table, KeyNamespace::BoardNormal, key_color);
    let on_epic = Some(C::OnEpicCard);

    // `Space` on an epic card enters the epic (`EpicMessage::Enter`). `U` is deliberately
    // absent: it needs `current_epic_id()`, so it only works from inside the epic view,
    // where the header badge advertises it instead.
    bar.push(on_epic, "enter_epic", "Space", "enter");
    bar.push(on_epic, "jump_to_deepest_epic", "Enter", "deepest");
    bar.push(None, "edit_task", "e", "edit");
    if epic.feed_command.is_some() {
        bar.push(None, "refresh_feed", "r", "refresh");
    }
    bar.push(on_epic, "move_task_forward", "L", "status \u{2192}");
    bar.push(on_epic, "move_task_backward", "H", "status \u{2190}");
    bar.push(None, "delete_task", "x", "delete");

    bar.push(None, "select_all", "a", "select all");
    bar.push(None, "create_task", "n", "new");
    bar.push(None, "create_epic", "E", "epic");
    bar.push(None, "quick_dispatch", "D", "quick");
    bar.push(None, "cycle_lens_forward", "Tab", "lens");
    bar.push(None, "open_board_filter", "f", "filter");
    bar.push(None, "search_tasks", "/", "search");
    bar.push(None, "toggle_help", "?", "help");

    bar.spans
}
