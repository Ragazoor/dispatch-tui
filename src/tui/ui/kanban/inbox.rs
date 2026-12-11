//! The inbox lens's band: the list on the left, the selected item and its
//! answer on the right (`board-layout.allium`, "Inbox").

use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};
use ratatui::Frame;

use crate::decisions::{answer_lines, detail_lines, item_line};
use crate::keybindings::{first_key, KeyNamespace as N};
use crate::palette::{BORDER, MUTED, PURPLE};
use crate::tui::App;

pub(super) fn render_inbox(frame: &mut Frame, app: &mut App, area: Rect) {
    let [list_area, detail_area] =
        Layout::horizontal([Constraint::Ratio(2, 5), Constraint::Ratio(3, 5)]).areas(area);
    render_list(frame, app, list_area);
    render_detail(frame, app, detail_area);
}

fn block(title: String) -> Block<'static> {
    Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(BORDER))
        .title(title)
}

fn render_list(frame: &mut Frame, app: &mut App, area: Rect) {
    let host = app.local_host_id.as_deref().unwrap_or_default();
    let waiting = crate::models::waits_on_operator(&app.board.orchestration.open_items, host).len();
    let block = block(format!(" Inbox · {waiting} waiting "));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let width = usize::from(inner.width);
    let section = &app.inbox.section;
    let mut lines = Vec::new();
    let mut cursor_line = 0;
    let mut group = None;
    for (index, (item, epic)) in section.items().iter().zip(&app.inbox.groups).enumerate() {
        if let Some(epic) = epic.filter(|e| group != Some(Some(*e))) {
            lines.push(Line::from(Span::styled(
                crate::text::truncate(
                    &app.board
                        .epic_title(epic)
                        .map_or_else(|| format!("epic #{}", epic.0), str::to_string),
                    width,
                ),
                Style::default().fg(PURPLE).add_modifier(Modifier::BOLD),
            )));
        }
        group = Some(*epic);
        let selected = index == section.cursor();
        if selected {
            cursor_line = lines.len();
        }
        lines.push(item_line(item, width, selected));
    }
    let visible = usize::from(inner.height);
    app.inbox.section.set_viewport_rows(visible);
    let offset = (cursor_line + 1).saturating_sub(visible);
    #[expect(
        clippy::disallowed_methods,
        reason = "the offset is below the list's line count, far below u16::MAX"
    )]
    let offset = u16::try_from(offset).unwrap_or(u16::MAX);
    frame.render_widget(Paragraph::new(lines).scroll((offset, 0)), inner);
}

fn render_detail(frame: &mut Frame, app: &App, area: Rect) {
    let section = &app.inbox.section;
    let Some(item) = section.selected() else {
        let block = block(" Answer ".to_string());
        let inner = block.inner(area);
        frame.render_widget(block, area);
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "Nothing waits for you.",
                Style::default().fg(MUTED),
            ))),
            inner,
        );
        return;
    };
    let block = block(format!(" #{} {} ", item.id, item.who));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let answer = answer_lines(section, item, usize::from(inner.width));
    #[expect(clippy::disallowed_methods, reason = "the answer is at most two rows")]
    let answer_rows = u16::try_from(answer.len()).unwrap_or(u16::MAX);
    let [detail_area, answer_area, keys_area] = Layout::vertical([
        Constraint::Min(0),
        Constraint::Length(answer_rows),
        Constraint::Length(1),
    ])
    .areas(inner);
    frame.render_widget(
        Paragraph::new(detail_lines(section, item)).wrap(Wrap { trim: false }),
        detail_area,
    );
    frame.render_widget(Paragraph::new(answer), answer_area);
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            keys_line(app),
            Style::default().fg(MUTED),
        ))),
        keys_area,
    );
}

/// The keys that act on the selected item, from this board's table.
fn keys_line(app: &App) -> String {
    let t = app.key_table;
    let section = &app.inbox.section;
    let Some(item) = section.selected().filter(|i| i.answer.is_none()) else {
        return String::new();
    };
    if section.writing() {
        return format!(
            "{} send · {} stop typing",
            first_key(t, N::BoardInboxAnswer, "send_answer"),
            first_key(t, N::BoardInboxAnswer, "stop_writing")
        );
    }
    let mut parts = Vec::new();
    if let Some(last) = item.options.len().checked_sub(1) {
        let first = first_key(t, N::BoardInbox, "pick_option_1");
        let last = first_key(t, N::BoardInbox, &format!("pick_option_{}", last + 1));
        parts.push(if first == last {
            format!("{first} pick")
        } else {
            format!("{first}-{last} pick")
        });
    }
    parts.push(format!(
        "{} type",
        first_key(t, N::BoardInbox, "write_answer")
    ));
    parts.push(format!(
        "{} send",
        first_key(t, N::BoardInbox, "send_answer")
    ));
    parts.join(" · ")
}
