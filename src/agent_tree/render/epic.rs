//! The Epic view of an orchestrator's pane: its epic's open work, grouped by
//! stage (`docs/specs/epic-pane.allium`: `EpicViewLayout`,
//! `EpicRowShowsNameTitleAndState`, `EpicViewEmptyStates`).

use crate::agent_tree::render::agents::RowWindow;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

use crate::agent_tree::keys::KeyAction;
use crate::agent_tree::render::agents::border_style;
use crate::hooks::wire::{EpicPaneTask, EpicPaneView};
use crate::list_cursor::ListCursor;
use crate::models::{EpicId, EpicPaneStage, TaskId};
use crate::palette::{FG, MUTED, RED, YELLOW};

/// One row of the Epic view, as it draws and acts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EpicRow {
    pub id: TaskId,
    pub agent_name: String,
    pub title: String,
    pub stage: EpicPaneStage,
    pub sub_status: Option<String>,
    pub waiting: bool,
    pub window: RowWindow,
    pub detached: bool,
}

impl From<EpicPaneTask> for EpicRow {
    fn from(task: EpicPaneTask) -> Self {
        Self {
            id: task.id,
            agent_name: task.agent_name,
            title: task.title,
            stage: task.stage,
            sub_status: task.sub_status,
            waiting: task.waiting,
            window: RowWindow::from_wire(task.tmux_window.as_deref()),
            detached: task.detached,
        }
    }
}

/// What the last successful read said about the epic.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
enum EpicRead {
    #[default]
    NotYet,
    Missing,
    Found(String),
}

/// The Epic view's rows and its own cursor.
#[derive(Debug, Default)]
pub struct EpicSection {
    /// `None` only in a task's pane, which never shows the view.
    epic: Option<EpicId>,
    read: EpicRead,
    rows: Vec<EpicRow>,
    cursor: usize,
    offset: usize,
    viewport_rows: usize,
}

impl EpicSection {
    pub fn new(epic: EpicId) -> Self {
        Self {
            epic: Some(epic),
            ..Self::default()
        }
    }

    /// Adopt a successful read. The cursor follows the task it was on; when
    /// that task left, it keeps its index, clamped (`RefreshEpicPaneRows`).
    pub fn adopt(&mut self, view: &EpicPaneView) {
        let selected = self.selected().map(|row| row.id);
        self.read = match &view.epic_title {
            Some(title) => EpicRead::Found(title.clone()),
            None => EpicRead::Missing,
        };
        self.rows = view.rows.iter().cloned().map(EpicRow::from).collect();
        self.cursor = selected
            .and_then(|id| self.rows.iter().position(|row| row.id == id))
            .unwrap_or(self.cursor)
            .min(self.last());
    }

    pub fn epic(&self) -> Option<EpicId> {
        self.epic
    }

    pub fn rows(&self) -> &[EpicRow] {
        &self.rows
    }

    pub fn selected(&self) -> Option<&EpicRow> {
        self.rows.get(self.cursor)
    }

    /// Space or Enter: jump to a row's window, resume a detached row, or
    /// nothing (`JumpFromEpicView`, `ResumeFromEpicView`).
    pub fn space_action(&self) -> Option<KeyAction> {
        let row = self.selected()?;
        match &row.window {
            RowWindow::Live(window) => Some(KeyAction::JumpTo(window.clone())),
            RowWindow::Absent if row.detached => Some(KeyAction::Resume(row.id)),
            RowWindow::Absent | RowWindow::Unusable => None,
        }
    }
}

impl ListCursor for EpicSection {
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

/// A drawn line: a stage's header or one row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DrawnLine {
    Header(EpicPaneStage, usize),
    Row(usize),
}

fn drawn_lines(rows: &[EpicRow]) -> Vec<DrawnLine> {
    let mut lines = Vec::new();
    let mut stage = None;
    for (index, row) in rows.iter().enumerate() {
        if stage != Some(row.stage) {
            stage = Some(row.stage);
            let count = rows.iter().filter(|r| r.stage == row.stage).count();
            lines.push(DrawnLine::Header(row.stage, count));
        }
        lines.push(DrawnLine::Row(index));
    }
    lines
}

/// The view's border title: the epic's title and the key to the Decisions
/// view.
fn epic_title(table: &'static [crate::keybindings::KeyBinding], read: &EpicRead) -> String {
    let focus = crate::keybindings::first_key(
        table,
        crate::keybindings::KeyNamespace::AgentTreeEpic,
        "toggle_focus",
    );
    match read {
        EpicRead::Found(title) => format!(" {title} ({focus}: decisions) "),
        EpicRead::NotYet | EpicRead::Missing => format!(" Epic ({focus}: decisions) "),
    }
}

fn row_line(row: &EpicRow, width: usize, selected: bool) -> Line<'static> {
    let (marker, marker_style) = if row.waiting {
        (
            "!",
            Style::default().fg(YELLOW).add_modifier(Modifier::BOLD),
        )
    } else if let RowWindow::Live(_) = row.window {
        ("●", Style::default().fg(FG))
    } else if row.window == RowWindow::Unusable {
        ("✗", Style::default().fg(RED))
    } else if row.detached {
        ("○", Style::default().fg(FG))
    } else {
        (" ", Style::default())
    };
    let name = if row.agent_name.is_empty() {
        String::new()
    } else {
        format!("{} ", row.agent_name)
    };
    let sub = row
        .sub_status
        .as_ref()
        .map(|s| format!("  {s}"))
        .unwrap_or_default();
    let fixed = 2 + name.chars().count() + sub.chars().count();
    let title = crate::text::truncate(&row.title, width.saturating_sub(fixed));
    let mut base = Style::default();
    if selected {
        base = base.add_modifier(Modifier::REVERSED);
    }
    Line::from(vec![
        Span::styled(marker.to_string(), marker_style.patch(base)),
        Span::styled(" ", base),
        Span::styled(name, base.fg(FG)),
        Span::styled(title, base),
        Span::styled(sub, base.fg(MUTED)),
    ])
}

/// Draw the Epic view into `area`. `alert` reddens the border and `notice`
/// goes on its bottom edge (`EpicPaneNotice`).
pub fn render_epic(
    frame: &mut Frame,
    area: Rect,
    table: &'static [crate::keybindings::KeyBinding],
    section: &mut EpicSection,
    alert: bool,
    notice: Option<&str>,
) {
    let visible = usize::from(area.height.saturating_sub(2));
    section.viewport_rows = visible;
    let width = usize::from(area.width.saturating_sub(2));
    let mut block = Block::default()
        .borders(Borders::ALL)
        .border_style(border_style(true, alert))
        .title(epic_title(table, &section.read));
    if let Some(text) = notice {
        block = block.title_bottom(Line::from(Span::styled(
            format!(" {text} "),
            Style::default().fg(RED).add_modifier(Modifier::BOLD),
        )));
    }

    let empty = match section.read {
        EpicRead::NotYet => Some("Waiting for the board…".to_string()),
        EpicRead::Missing => Some(match section.epic {
            Some(epic) => format!("The board does not hold epic {}.", epic),
            None => "The board does not hold this epic.".to_string(),
        }),
        EpicRead::Found(_) if section.rows.is_empty() => Some("No open tasks.".to_string()),
        EpicRead::Found(_) => None,
    };
    if let Some(text) = empty {
        let line = Line::from(Span::styled(text, Style::default().fg(MUTED)));
        frame.render_widget(Paragraph::new(vec![line]).block(block), area);
        return;
    }

    let drawn = drawn_lines(&section.rows);
    if let Some(cursor_line) = drawn
        .iter()
        .position(|line| *line == DrawnLine::Row(section.cursor))
    {
        // A group's first row brings its header into view with it.
        let top = match cursor_line.checked_sub(1).map(|i| drawn[i]) {
            Some(DrawnLine::Header(..)) => cursor_line - 1,
            _ => cursor_line,
        };
        if top < section.offset {
            section.offset = top;
        }
        if visible > 0 && cursor_line >= section.offset + visible {
            section.offset = cursor_line + 1 - visible;
        }
    }

    let lines: Vec<Line> = drawn
        .iter()
        .skip(section.offset)
        .take(visible)
        .filter_map(|line| match *line {
            DrawnLine::Header(stage, count) => Some(Line::from(Span::styled(
                format!("{} ({count})", stage.label()),
                Style::default().fg(MUTED).add_modifier(Modifier::BOLD),
            ))),
            DrawnLine::Row(index) => section
                .rows
                .get(index)
                .map(|row| row_line(row, width, index == section.cursor)),
        })
        .collect();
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

    fn task(id: u128, name: &str, stage: EpicPaneStage) -> EpicPaneTask {
        EpicPaneTask {
            id: TaskId(id),
            agent_name: name.into(),
            title: format!("Task {id}"),
            stage,
            sub_status: (stage != EpicPaneStage::Ready).then(|| "active".to_string()),
            waiting: false,
            tmux_window: None,
            detached: false,
        }
    }

    /// A row whose window dispatch cannot use keeps a mark of its own and
    /// does nothing on Space, rather than reading as a task with no agent.
    #[test]
    fn a_row_whose_window_is_unusable_is_marked_and_inert() {
        let row = EpicRow::from(EpicPaneTask {
            tmux_window: Some("%3".into()),
            ..task(1, "ada", EpicPaneStage::Running)
        });
        assert_eq!(row.window, RowWindow::Unusable);
        let line: String = row_line(&row, 40, false)
            .spans
            .iter()
            .map(|s| s.content.as_ref())
            .collect();
        assert!(line.starts_with('✗'), "{line}");
    }

    fn view(rows: Vec<EpicPaneTask>) -> EpicPaneView {
        EpicPaneView {
            epic_title: Some("Orchestration".into()),
            rows,
            agents: Default::default(),
            items: vec![],
        }
    }

    fn draw(section: &mut EpicSection, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| render_epic(frame, frame.area(), KEY_BINDINGS, section, false, None))
            .unwrap();
        buffer_to_string(terminal.backend().buffer())
    }

    #[test]
    fn rows_are_grouped_under_stage_headers_by_agent_name_never_id() {
        let mut running = task(7, "ada", EpicPaneStage::Running);
        running.tmux_window = Some("task-7".into());
        let mut review = task(8, "bo", EpicPaneStage::Review);
        review.sub_status = Some("awaiting review".into());
        review.waiting = true;
        let mut section = EpicSection::new(EpicId(1));
        section.adopt(&view(vec![
            running,
            review,
            task(9, "cy", EpicPaneStage::Ready),
        ]));

        let screen = draw(&mut section, 48, 9);

        assert_eq!(
            screen,
            [
                "┌ Orchestration (s: decisions) ────────────────┐",
                "│Running (1)                                   │",
                "│● ada Task 7  active                          │",
                "│Review (1)                                    │",
                "│! bo Task 8  awaiting review                  │",
                "│Ready (1)                                     │",
                "│  cy Task 9                                   │",
                "│                                              │",
                "└──────────────────────────────────────────────┘",
            ]
            .join("\n")
        );
    }

    #[test]
    fn a_long_title_is_cut_and_the_state_stays() {
        let mut row = task(7, "ada", EpicPaneStage::Running);
        row.title = "A very long task title that cannot fit".into();
        let mut section = EpicSection::new(EpicId(1));
        section.adopt(&view(vec![row]));

        let screen = draw(&mut section, 30, 4);

        assert!(
            screen.contains("│  ada A very long t…  active│"),
            "{screen}"
        );
    }

    #[test]
    fn the_empty_states_say_what_they_are() {
        let mut section = EpicSection::new(EpicId(4));
        assert!(draw(&mut section, 40, 4).contains("Waiting for the board"));

        section.adopt(&EpicPaneView::default());
        assert!(draw(&mut section, 100, 4)
            .contains("does not hold epic 00000000-0000-0000-0000-000000000004"));

        section.adopt(&view(Vec::new()));
        assert!(draw(&mut section, 40, 4).contains("No open tasks."));
    }

    #[test]
    fn space_jumps_to_a_window_resumes_a_detached_row_and_skips_a_ready_one() {
        let mut live = task(1, "a", EpicPaneStage::Running);
        live.tmux_window = Some("task-1".into());
        let mut detached = task(2, "b", EpicPaneStage::Review);
        detached.detached = true;
        let ready = task(3, "c", EpicPaneStage::Ready);
        let mut section = EpicSection::new(EpicId(1));
        section.adopt(&view(vec![live, detached, ready]));

        assert_eq!(
            section.space_action(),
            Some(KeyAction::JumpTo(test_tmux_window("task-1")))
        );
        section.down();
        assert_eq!(section.space_action(), Some(KeyAction::Resume(TaskId(2))));
        section.down();
        assert_eq!(section.space_action(), None);
    }

    #[test]
    fn the_cursor_follows_its_task_across_reads() {
        let mut section = EpicSection::new(EpicId(1));
        section.adopt(&view(vec![
            task(1, "a", EpicPaneStage::Running),
            task(2, "b", EpicPaneStage::Running),
        ]));
        section.down();

        section.adopt(&view(vec![
            task(5, "e", EpicPaneStage::Running),
            task(1, "a", EpicPaneStage::Running),
            task(2, "b", EpicPaneStage::Running),
        ]));

        assert_eq!(section.selected().map(|r| r.id), Some(TaskId(2)));
    }
}
