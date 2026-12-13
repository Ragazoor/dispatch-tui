//! The inbox lens's band: the list on the left, the selected item and its
//! answer on the right (`board-layout.allium`, "Inbox").

use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};
use ratatui::Frame;

use crate::decisions::{answer_lines, detail_lines, item_line, keys_line};
use crate::keybindings::KeyNamespace as N;
use crate::models::InboxGroupKind;
use crate::palette::{BORDER, MUTED, PURPLE};
use crate::tui::ui::shared::scroll_offset;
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

fn render_list(frame: &mut Frame, app: &App, area: Rect) {
    let host = app.local_host_id().unwrap_or_default();
    let waiting = crate::models::waits_on_operator(&app.board.orchestration.open_items, host).len();
    let block = block(format!(" Inbox · {waiting} waiting "));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let width = usize::from(inner.width);
    let section = &app.inbox.section;
    let mut lines = Vec::new();
    let mut cursor_line = 0;
    let mut group = None;
    for (index, (item, kind)) in section.items().iter().zip(&app.inbox.groups).enumerate() {
        let header = match kind {
            _ if group == Some(*kind) => None,
            InboxGroupKind::Own => None,
            InboxGroupKind::Epic(epic) => Some(
                app.board
                    .epic_title(*epic)
                    .map_or_else(|| format!("epic #{}", epic.0), str::to_string),
            ),
            InboxGroupKind::AnsweredByBoard => Some(format!(
                "Answered by {}",
                app.board
                    .orchestration
                    .board_orchestrator
                    .as_ref()
                    .map_or("the board orchestrator", |b| b.name.as_str())
            )),
        };
        if let Some(header) = header {
            lines.push(Line::from(Span::styled(
                crate::text::truncate(&header, width),
                Style::default().fg(PURPLE).add_modifier(Modifier::BOLD),
            )));
        }
        group = Some(*kind);
        let selected = index == section.cursor();
        if selected {
            cursor_line = lines.len();
        }
        lines.push(item_line(item, width, selected));
    }
    let visible = usize::from(inner.height);
    let offset = scroll_offset(cursor_line, lines.len(), visible);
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
            keys_line(app.key_table, N::BoardInbox, N::BoardInboxAnswer, section),
            Style::default().fg(MUTED),
        ))),
        keys_area,
    );
}
