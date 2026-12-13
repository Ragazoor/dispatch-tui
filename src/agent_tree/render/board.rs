//! The Agents view of the board orchestrator's pane: this machine's epic
//! orchestrators that hold a slot, under the free slots
//! (`docs/specs/epic-pane.allium`: `BoardAgentsViewLayout`,
//! `JumpFromBoardPane`).

use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

use crate::agent_tree::keys::KeyAction;
use crate::agent_tree::render::agents::{border_style, RowWindow};
use crate::hooks::wire::{BoardPaneOrchestrator, BoardPaneView};
use crate::list_cursor::ListCursor;
use crate::palette::{FG, MUTED, RED, YELLOW};

/// One row of the view, as it draws and acts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardRow {
    pub name: String,
    pub epic_title: String,
    pub state: String,
    pub waiting: usize,
    pub window: RowWindow,
}

impl From<BoardPaneOrchestrator> for BoardRow {
    fn from(o: BoardPaneOrchestrator) -> Self {
        Self {
            name: o.name,
            epic_title: o.epic_title,
            state: o.state,
            waiting: o.waiting,
            window: RowWindow::from_wire(o.tmux_window.as_deref()),
        }
    }
}

/// The view's rows, the slot count, the Decisions view's group headers and
/// the view's own cursor.
#[derive(Debug, Default)]
pub struct BoardSection {
    read_once: bool,
    rows: Vec<BoardRow>,
    slots_taken: usize,
    limit: usize,
    /// For each item of the Decisions view, its inbox group.
    pub(crate) groups: Vec<crate::models::InboxGroupLabel>,
    cursor: usize,
    offset: usize,
    viewport_rows: usize,
}

impl BoardSection {
    /// Adopt a successful read. The cursor follows the orchestrator it was
    /// on; when that one left, it keeps its index, clamped.
    pub fn adopt(&mut self, view: &BoardPaneView) {
        let selected = self.selected().map(|row| row.name.clone());
        self.read_once = true;
        self.rows = view.rows.iter().cloned().map(BoardRow::from).collect();
        self.slots_taken = view.slots_taken;
        self.limit = view.limit;
        self.groups = view.groups.clone();
        self.cursor = selected
            .and_then(|name| self.rows.iter().position(|row| row.name == name))
            .unwrap_or(self.cursor)
            .min(self.last());
    }

    pub fn rows(&self) -> &[BoardRow] {
        &self.rows
    }

    pub fn selected(&self) -> Option<&BoardRow> {
        self.rows.get(self.cursor)
    }

    /// Space or Enter: jump to a live orchestrator's window; nothing on a
    /// down one (`JumpFromBoardPane`).
    pub fn space_action(&self) -> Option<KeyAction> {
        match &self.selected()?.window {
            RowWindow::Live(window) => Some(KeyAction::JumpTo(window.clone())),
            RowWindow::Absent | RowWindow::Unusable => None,
        }
    }

    /// The first line: the free slots, and what is taken while the operator
    /// has gone over the limit.
    fn slots_line(&self) -> String {
        let free = self.limit.saturating_sub(self.slots_taken);
        if self.slots_taken > self.limit {
            format!(
                "{free} of {} slots free ({} taken)",
                self.limit, self.slots_taken
            )
        } else {
            format!("{free} of {} slots free", self.limit)
        }
    }
}

impl ListCursor for BoardSection {
    fn cursor_mut(&mut self) -> &mut usize {
        &mut self.cursor
    }

    fn last(&self) -> usize {
        self.rows.len().saturating_sub(1)
    }

    fn viewport_rows(&self) -> usize {
        self.viewport_rows
    }
}

fn row_line(row: &BoardRow, width: usize, selected: bool) -> Line<'static> {
    let (marker, marker_style) = match row.window {
        RowWindow::Live(_) => ("●", Style::default().fg(FG)),
        RowWindow::Absent | RowWindow::Unusable => ("✗", Style::default().fg(RED)),
    };
    let head = format!("{} {} ", row.name, row.state);
    let waiting = if row.waiting > 0 {
        format!("{} waiting ", row.waiting)
    } else {
        String::new()
    };
    let fixed = 2 + head.chars().count() + waiting.chars().count();
    let epic = crate::text::truncate(&row.epic_title, width.saturating_sub(fixed));
    let mut base = Style::default();
    if selected {
        base = base.add_modifier(Modifier::REVERSED);
    }
    Line::from(vec![
        Span::styled(marker.to_string(), marker_style.patch(base)),
        Span::styled(" ", base),
        Span::styled(head, base.fg(FG)),
        Span::styled(waiting, base.fg(YELLOW).add_modifier(Modifier::BOLD)),
        Span::styled(epic, base.fg(MUTED)),
    ])
}

/// The view's border title: its name and the key to the Decisions view.
fn title(table: &'static [crate::keybindings::KeyBinding]) -> String {
    let focus = crate::keybindings::first_key(
        table,
        crate::keybindings::KeyNamespace::AgentTreeBoard,
        "toggle_focus",
    );
    format!(" Orchestrators ({focus}: decisions) ")
}

/// Draw the view into `area`. `alert` reddens the border and `notice`
/// goes on its bottom edge (`BoardPaneNotice`).
pub fn render_board(
    frame: &mut Frame,
    area: Rect,
    table: &'static [crate::keybindings::KeyBinding],
    section: &mut BoardSection,
    alert: bool,
    notice: Option<&str>,
) {
    let mut block = Block::default()
        .borders(Borders::ALL)
        .border_style(border_style(true, alert))
        .title(title(table));
    if let Some(text) = notice {
        block = block.title_bottom(Line::from(Span::styled(
            format!(" {text} "),
            Style::default().fg(RED).add_modifier(Modifier::BOLD),
        )));
    }
    let muted = |text: String| Line::from(Span::styled(text, Style::default().fg(MUTED)));
    if !section.read_once {
        frame.render_widget(
            Paragraph::new(vec![muted("Waiting for the board…".to_string())]).block(block),
            area,
        );
        return;
    }
    let mut lines = vec![muted(section.slots_line())];
    if section.rows.is_empty() {
        lines.push(muted(
            "No epic orchestrator runs on this machine.".to_string(),
        ));
        frame.render_widget(Paragraph::new(lines).block(block), area);
        return;
    }
    let visible = usize::from(area.height.saturating_sub(3));
    section.viewport_rows = visible;
    let width = usize::from(area.width.saturating_sub(2));
    section.offset = crate::list_cursor::follow(section.cursor, section.offset, visible);
    lines.extend(
        section
            .rows
            .iter()
            .enumerate()
            .skip(section.offset)
            .take(visible)
            .map(|(index, row)| row_line(row, width, index == section.cursor)),
    );
    frame.render_widget(Paragraph::new(lines).block(block), area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_tree::pane::buffer_to_string;
    use crate::keybindings::KEY_BINDINGS;
    use crate::models::test_tmux_window;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    fn orchestrator(name: &str, state: &str, waiting: usize, live: bool) -> BoardPaneOrchestrator {
        BoardPaneOrchestrator {
            name: name.into(),
            epic_title: format!("Epic of {name}"),
            state: state.into(),
            waiting,
            tmux_window: live.then(|| name.to_string()),
        }
    }

    fn view(rows: Vec<BoardPaneOrchestrator>, slots_taken: usize) -> BoardPaneView {
        BoardPaneView {
            rows,
            slots_taken,
            limit: 4,
            ..BoardPaneView::default()
        }
    }

    fn draw(section: &mut BoardSection, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| render_board(frame, frame.area(), KEY_BINDINGS, section, false, None))
            .unwrap();
        buffer_to_string(terminal.backend().buffer())
    }

    /// BoardAgentsViewLayout: the free slots first, then a row per
    /// orchestrator: marker, name, state, waiting count, epic.
    #[test]
    fn the_view_shows_the_free_slots_then_each_orchestrator() {
        let mut section = BoardSection::default();
        section.adopt(&view(
            vec![
                orchestrator("ada", "working", 2, true),
                orchestrator("bo", "down", 0, false),
            ],
            3,
        ));

        let screen = draw(&mut section, 48, 6);

        assert_eq!(
            screen,
            [
                "┌ Orchestrators (s: decisions) ────────────────┐",
                "│1 of 4 slots free                             │",
                "│● ada working 2 waiting Epic of ada           │",
                "│✗ bo down Epic of bo                          │",
                "│                                              │",
                "└──────────────────────────────────────────────┘",
            ]
            .join("\n")
        );
    }

    /// FreeSlotsAreTheSegments: over the limit, no slot is free and the
    /// taken count shows.
    #[test]
    fn over_the_limit_no_slot_is_free() {
        let mut section = BoardSection::default();
        section.adopt(&view(vec![orchestrator("ada", "idle", 0, true)], 5));
        assert!(draw(&mut section, 48, 5).contains("0 of 4 slots free (5 taken)"));
    }

    #[test]
    fn the_empty_states_say_what_they_are() {
        let mut section = BoardSection::default();
        assert!(draw(&mut section, 48, 5).contains("Waiting for the board"));
        section.adopt(&view(vec![], 0));
        let screen = draw(&mut section, 48, 5);
        assert!(screen.contains("4 of 4 slots free"), "{screen}");
        assert!(
            screen.contains("No epic orchestrator runs on this machine."),
            "{screen}"
        );
    }

    /// JumpFromBoardPane: a live row jumps, a down row does nothing.
    #[test]
    fn space_jumps_to_a_live_orchestrator_and_skips_a_down_one() {
        let mut section = BoardSection::default();
        section.adopt(&view(
            vec![
                orchestrator("ada", "idle", 0, true),
                orchestrator("bo", "down", 0, false),
            ],
            2,
        ));
        assert_eq!(
            section.space_action(),
            Some(KeyAction::JumpTo(test_tmux_window("ada")))
        );
        section.down();
        assert_eq!(section.space_action(), None);
    }

    #[test]
    fn the_cursor_follows_its_orchestrator_across_reads() {
        let mut section = BoardSection::default();
        section.adopt(&view(
            vec![
                orchestrator("ada", "idle", 0, true),
                orchestrator("bo", "idle", 0, true),
            ],
            2,
        ));
        section.down();
        section.adopt(&view(
            vec![
                orchestrator("cy", "idle", 0, true),
                orchestrator("ada", "idle", 0, true),
                orchestrator("bo", "idle", 0, true),
            ],
            3,
        ));
        assert_eq!(section.selected().map(|r| r.name.as_str()), Some("bo"));
    }
}
