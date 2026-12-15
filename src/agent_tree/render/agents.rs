//! The agents section of the agent-tree pane: the band beneath the file tree
//! that lists every task with an attached or detached agent, jumps to the
//! selected attached one and resumes a detached one (see
//! `docs/specs/agent-tree.allium`'s
//! `RefreshAgentTreeAgentList`, `JumpToAgentWindow` and
//! `ResumeDetachedAgentFromThePane` rules, and the `TwoViewsShareThePane`,
//! `AgentRowShowsAgentName` and `AgentKeysFollowFocus` guarantees).
//!
//! Pure view state and rendering only. Reading the board's task list and
//! selecting a tmux window both belong to the loop in [`crate::agent_tree::run`].

use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

use crate::agent_tree::keys::KeyAction;
use crate::hooks::wire::PaneEpic;
use crate::list_cursor::ListCursor;
use crate::models::{EpicId, TaskId, TmuxWindow};

/// What a row is the agent of, and what the cursor follows it by: a task, or
/// the orchestrator of an epic, which has no task id
/// (`OrchestratorLeadsItsEpicGroup`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentRowId {
    Task(TaskId),
    Orchestrator(EpicId),
}

impl AgentRowId {
    /// The task, for a task agent's row.
    pub fn task(self) -> Option<TaskId> {
        match self {
            Self::Task(id) => Some(id),
            Self::Orchestrator(_) => None,
        }
    }
}

/// A task id matches only a task agent's row.
impl PartialEq<TaskId> for AgentRowId {
    fn eq(&self, other: &TaskId) -> bool {
        self.task() == Some(*other)
    }
}

/// Where Space on a row goes, from the window name the board sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowWindow {
    Live(TmuxWindow),
    /// The board sent a name dispatch cannot use (empty, or a pane id): the
    /// row is kept and marked, and Space does nothing on it.
    Unusable,
    /// No window: a detached agent, or a task with no agent.
    Absent,
}

impl RowWindow {
    pub fn from_wire(name: Option<&str>) -> Self {
        match name.map(TmuxWindow::parse) {
            None => Self::Absent,
            Some(Some(window)) => Self::Live(window),
            Some(None) => Self::Unusable,
        }
    }

    /// The window an agent runs in, as far as anyone can tell: a live one,
    /// or one listed with an unusable name.
    pub fn is_running(&self) -> bool {
        !matches!(self, Self::Absent)
    }
}

/// One listed agent, as its row draws it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentRow {
    pub id: AgentRowId,
    pub title: String,
    /// The word the row leads with, the task's display name; empty before the
    /// backfill has named it, and the row then leads with its title alone.
    pub agent_name: String,
    /// The agent's window; `Absent` for a detached agent, which has none and
    /// which Space resumes instead (`ResumeDetachedAgentFromThePane`).
    pub window: RowWindow,
    /// Whether this is the pane's own task or orchestrator — dimmed, and not
    /// jumpable.
    pub is_own: bool,
    /// The task's own epic, which the row is grouped under; `None` for an
    /// epicless task (`AgentListGroupsByEpic`).
    pub epic: Option<PaneEpic>,
}

impl AgentRow {
    /// What the row leads with: the display name, or nothing
    /// (`agent-tree.allium: AgentRowShowsAgentName`).
    pub fn label(&self) -> &str {
        self.lead().unwrap_or(&self.title)
    }

    /// The display name alone; see [`AgentRow::label`] for the name-or-title
    /// word a message uses.
    pub fn lead(&self) -> Option<&str> {
        crate::models::task_lead(Some(self.agent_name.as_str()))
    }
}

/// One successful read of the board's agent list: the rows to show and how
/// many agents the board's filter left out of them
/// (`agent-tree.allium: ListsFollowTheBoardFilter`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgentList {
    pub rows: Vec<AgentRow>,
    pub hidden: usize,
    /// How many of `hidden` are detached.
    pub hidden_detached: usize,
    /// The board could not read its epic hide-list, so it hid no epic.
    pub hide_list_unreadable: bool,
}

/// Which listed agents the section shows — the spec's `AgentListFilter`
/// (`CycleAgentListFilter`). `Running` is the attached agents alone: a live
/// window, the board's `is_live_agent`. A fresh pane starts on `Running`
/// (`ShowAgentTreePane`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AgentFilter {
    All,
    #[default]
    Running,
}

impl AgentFilter {
    fn admits(self, row: &AgentRow) -> bool {
        match self {
            Self::All => true,
            Self::Running => row.window.is_running(),
        }
    }

    /// Of `hidden` agents the board left out, `detached` of them, how many
    /// this filter would draw: the spec's `shown_hidden_count`.
    fn shown_hidden(self, hidden: usize, detached: usize) -> usize {
        match self {
            Self::All => hidden,
            Self::Running => hidden.saturating_sub(detached),
        }
    }
}

/// The section's rows and its own cursor. Kept apart from the tree's cursor so
/// Switching back and forth returns the user to where they were in each.
#[derive(Debug, Default)]
pub struct AgentsSection {
    /// Every agent the last good read listed — the spec's `listed_agents`.
    /// The resume wait is judged against these, never against `rows`.
    listed: Vec<AgentRow>,
    /// The rows drawn and under the cursor: `listed` narrowed by `filter`
    /// (the spec's `shown_agents`).
    rows: Vec<AgentRow>,
    filter: AgentFilter,
    cursor: usize,
    /// First drawn line shown, headers counted, so the cursor stays in view
    /// in a short pane.
    offset: usize,
    /// Rows drawn at the last render — the half-page motions' page.
    viewport_rows: usize,
    /// Agents the board's filter left out, and how many of them are
    /// detached; `shown_hidden` names the part the filter would draw
    /// (`AgentListNamesHiddenAgents`).
    hidden: usize,
    hidden_detached: usize,
    hide_list_unreadable: bool,
    /// What the title calls the pane's other view: an orchestrator's pane
    /// flips to its Epic view, a task's to browsing. `None` is a task's.
    other_view: Option<&'static str>,
}

impl AgentsSection {
    pub fn new() -> Self {
        Self::default()
    }

    /// The rows the section shows: the listed agents the filter admits.
    pub fn rows(&self) -> &[AgentRow] {
        &self.rows
    }

    /// Every agent the last good read listed, whatever the filter.
    pub fn listed(&self) -> &[AgentRow] {
        &self.listed
    }

    pub fn filter(&self) -> AgentFilter {
        self.filter
    }

    /// Put the section on `filter`, as `cycle_filter` would land it. Tests
    /// written against one filter set it here rather than counting flips
    /// from the default.
    #[cfg(test)]
    pub fn set_filter(&mut self, filter: AgentFilter) {
        self.filter = filter;
        self.reshow();
    }

    /// Adopt a fresh read. The cursor follows the task it was on, not the
    /// index: an agent starting above it must not move the selection to a
    /// different agent. A task that left the shown rows clamps the cursor
    /// instead.
    pub fn set_rows(&mut self, rows: Vec<AgentRow>) {
        self.listed = rows;
        self.reshow();
    }

    /// `CycleAgentListFilter`: flip between every listed agent and the
    /// running ones alone. The cursor stays on its task when it is still
    /// shown and otherwise keeps its row index, clamped.
    pub fn cycle_filter(&mut self) {
        self.filter = match self.filter {
            AgentFilter::All => AgentFilter::Running,
            AgentFilter::Running => AgentFilter::All,
        };
        self.reshow();
    }

    /// Re-derive the shown rows from `listed` and `filter`, keeping the
    /// cursor on its task or, failing that, at its index clamped.
    fn reshow(&mut self) {
        let selected = self.selected().map(|row| row.id);
        self.rows = self
            .listed
            .iter()
            .filter(|row| self.filter.admits(row))
            .cloned()
            .collect();
        self.cursor = selected
            .and_then(|id| self.rows.iter().position(|row| row.id == id))
            .unwrap_or(self.cursor)
            .min(self.last());
    }

    pub fn set_hidden(&mut self, hidden: usize, detached: usize) {
        self.hidden = hidden;
        self.hidden_detached = detached;
    }

    pub fn set_hide_list_unreadable(&mut self, unreadable: bool) {
        self.hide_list_unreadable = unreadable;
    }

    fn shown_hidden(&self) -> usize {
        self.filter.shown_hidden(self.hidden, self.hidden_detached)
    }

    /// Name the pane's other view in the title (an orchestrator's pane).
    pub fn set_other_view(&mut self, name: &'static str) {
        self.other_view = Some(name);
    }

    pub fn selected(&self) -> Option<&AgentRow> {
        self.rows.get(self.cursor)
    }

    /// What Space or Enter does on the selected row: jump to an attached
    /// agent's window, resume a detached one, or nothing on the pane's own
    /// row or an empty list.
    pub fn space_action(&self) -> Option<KeyAction> {
        let row = self.selected().filter(|row| !row.is_own)?;
        match &row.window {
            RowWindow::Live(window) => Some(KeyAction::JumpTo(window.clone())),
            RowWindow::Unusable => None,
            RowWindow::Absent => Some(KeyAction::Resume(row.id.task()?)),
        }
    }
}

impl ListCursor for AgentsSection {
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

/// The Agents section's border title. Its keys come from `table`'s
/// agent_tree.agents rows (keybindings.allium: PaneTitlesNameTheirOwnKeys).
pub(crate) fn agents_title(
    table: &'static [crate::keybindings::KeyBinding],
    filter: AgentFilter,
    other_view: Option<&str>,
) -> String {
    use crate::keybindings::{first_key, KeyNamespace as N};
    let cycle = first_key(table, N::AgentTreeAgents, "cycle_agent_filter");
    let focus = first_key(table, N::AgentTreeAgents, "toggle_focus");
    let other = other_view.unwrap_or("browse");
    match filter {
        AgentFilter::All => format!(" Agents ({cycle}: running, {focus}: {other}) "),
        AgentFilter::Running => format!(" Agents [running] ({cycle}: all, {focus}: {other}) "),
    }
}

/// A group's epic ids from the root down to its own: its full path, which
/// [`compact_paths`] reduces to the headers it draws (`AgentListGroupsByEpic`).
pub(crate) fn pane_epic_path(epic: &PaneEpic) -> Vec<crate::models::EpicId> {
    epic.ancestors
        .iter()
        .map(|a| a.id)
        .chain(std::iter::once(epic.id))
        .collect()
}

/// Each row's compact path (`AgentListGroupsByEpic`): the drawn epics from
/// the top down to its own, `None` for an epicless row. A header draws only
/// for an epic an agent sits in, or where two branches meet
/// (`crate::epic_tree::CompactTree`).
pub(crate) fn compact_paths(rows: &[AgentRow]) -> Vec<Option<Vec<crate::models::EpicId>>> {
    let (groups, full) = epic_groups(rows);
    let tree = crate::epic_tree::CompactTree::build(&full, |e| e.0);
    rows.iter()
        .map(|row| {
            let epic = row.epic.as_ref()?;
            let at = groups.iter().position(|&id| id == epic.id)?;
            tree.paths.get(at).cloned()
        })
        .collect()
}

/// The distinct epics `rows` sit in, first seen first, and each one's full
/// path from the root.
fn epic_groups(rows: &[AgentRow]) -> (Vec<crate::models::EpicId>, Vec<Vec<crate::models::EpicId>>) {
    let mut ids = Vec::new();
    let mut paths = Vec::new();
    for epic in rows.iter().filter_map(|row| row.epic.as_ref()) {
        if !ids.contains(&epic.id) {
            ids.push(epic.id);
            paths.push(pane_epic_path(epic));
        }
    }
    (ids, paths)
}

/// Order `rows` as the section draws them: the epic groups in compact tree
/// order, siblings by epic id, each group's orchestrator first and then its
/// agents by task id, then the epicless agents by task id
/// (RefreshAgentTreeAgentList's grouped_by_epic, OrchestratorLeadsItsEpicGroup).
pub(crate) fn order_rows(rows: &mut [AgentRow]) {
    let (ids, full) = epic_groups(rows);
    let tree = crate::epic_tree::CompactTree::build(&full, |e| e.0);
    let mut rank = std::collections::HashMap::with_capacity(ids.len());
    for (place, &group) in tree.order.iter().enumerate() {
        if let Some(&id) = ids.get(group) {
            rank.insert(id, place);
        }
    }
    rows.sort_by_key(|row| {
        let place = row.epic.as_ref().and_then(|e| rank.get(&e.id).copied());
        (place.is_none(), place, row.id.task())
    });
}

/// One line the section draws (`AgentListGroupsByEpic`). Only an agent line
/// holds the cursor; the other two are decoration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DrawnLine {
    /// A header over the group that starts at `row`: the epic at `level` on
    /// that row's compact path ([`compact_paths`]), the last its own epic.
    /// `level` is its depth.
    EpicHeader {
        row: usize,
        level: usize,
    },
    /// The rule between the last epic group and the epicless agents.
    EndOfEpics,
    Agent(usize),
    /// The muted count of agents the board's filter hides, after every other
    /// line (`AgentListNamesHiddenAgents`).
    HiddenByFilter,
}

/// The text of the hidden-agents line.
pub(crate) fn hidden_agents_text(hidden: usize) -> String {
    let noun = if hidden == 1 { "agent" } else { "agents" };
    format!("{hidden} {noun} hidden by board filter")
}

/// The muted last line: the hidden count, led by the unreadable hide-list.
fn hidden_line_text(hidden: usize, hide_list_unreadable: bool) -> String {
    let unreadable = "board hide-list unreadable: no epic hidden";
    match (hide_list_unreadable, hidden) {
        (false, _) => hidden_agents_text(hidden),
        (true, 0) => unreadable.to_string(),
        (true, _) => format!("{unreadable} · {}", hidden_agents_text(hidden)),
    }
}

/// The lines `rows` draw as: a header wherever a new epic's group starts, and
/// the end-of-epics rule where the epicless agents follow an epic group.
/// `rows` arrive already grouped (`read_agent_list`).
#[cfg(test)]
pub(crate) fn drawn_lines(rows: &[AgentRow]) -> Vec<DrawnLine> {
    drawn_lines_with(rows, compact_paths(rows))
}

/// `drawn_lines` over paths the caller already has from [`compact_paths`].
fn drawn_lines_with(
    rows: &[AgentRow],
    paths: Vec<Option<Vec<crate::models::EpicId>>>,
) -> Vec<DrawnLine> {
    let mut lines = Vec::with_capacity(rows.len());
    // The headers the previous row sat under, root first: a new group draws
    // only the part of its path it does not share with them.
    let mut open: Vec<crate::models::EpicId> = Vec::new();
    for (index, path) in paths.into_iter().enumerate() {
        match path {
            Some(path) => {
                if path != open {
                    let shared = open.iter().zip(&path).take_while(|(a, b)| a == b).count();
                    // The group's own header always draws, even when the
                    // previous group was its ancestor.
                    let from = shared.min(path.len() - 1);
                    for level in from..path.len() {
                        lines.push(DrawnLine::EpicHeader { row: index, level });
                    }
                    open = path;
                }
            }
            None => {
                if !open.is_empty() {
                    lines.push(DrawnLine::EndOfEpics);
                    open.clear();
                }
            }
        }
        lines.push(DrawnLine::Agent(index));
    }
    lines
}

/// A section's border: red while a notice is up, whatever has focus
/// (`AgentTreeNoticeRedensBorder`), else the focus colour on the focused
/// section, else the ordinary border. One rule for both of the pane's sections.
pub(crate) fn border_style(focused: bool, alert: bool) -> Style {
    use crate::palette::{CYAN, RED};
    if alert {
        Style::default().fg(RED)
    } else if focused {
        Style::default().fg(CYAN)
    } else {
        Style::default()
    }
}

/// The word an orchestrator's row carries after its name
/// (`OrchestratorLeadsItsEpicGroup`).
pub(crate) const ORCHESTRATOR_MARK: &str = "orchestrator";

/// An orchestrator's row: it has a window, never a title, and sits in its
/// epic's group.
pub(crate) fn orchestrator_row(
    orchestrator: crate::hooks::wire::PaneOrchestrator,
    is_own: bool,
) -> AgentRow {
    AgentRow {
        id: AgentRowId::Orchestrator(orchestrator.epic.id),
        title: String::new(),
        window: RowWindow::from_wire(Some(&orchestrator.tmux_window)),
        agent_name: orchestrator.name,
        is_own,
        epic: Some(orchestrator.epic),
    }
}

/// A listed agent for tests: `#<id> task <id>`, window `task-<id>`.
#[cfg(test)]
pub(crate) fn test_row(id: u128, own: bool) -> AgentRow {
    AgentRow {
        id: AgentRowId::Task(TaskId(id)),
        title: format!("task {id}"),
        agent_name: String::new(),
        window: RowWindow::Live(crate::models::test_tmux_window(&format!("task-{id}"))),
        is_own: own,
        epic: None,
    }
}

/// A detached agent for tests: `#<id> task <id>`, no window.
#[cfg(test)]
pub(crate) fn test_detached_row(id: u128) -> AgentRow {
    AgentRow {
        window: RowWindow::Absent,
        ..test_row(id, false)
    }
}

/// A [`PaneEpic`] for tests, from its id and breadcrumb.
#[cfg(test)]
pub(crate) fn test_pane_epic(id: u128, breadcrumb: &[&str]) -> PaneEpic {
    PaneEpic {
        id: crate::models::EpicId(id),
        breadcrumb: breadcrumb.iter().map(|s| s.to_string()).collect(),
        ancestors: Vec::new(),
    }
}

/// Draw the section into `area`. `focused` decides the border colour and
/// whether the cursor highlight is drawn; `alert` reddens the border, and wins
/// over focus (`AgentTreeNoticeRedensBorder`). The title's keys come from
/// `table`, the pane's loaded table.
pub fn render_agents(
    frame: &mut Frame,
    area: Rect,
    table: &'static [crate::keybindings::KeyBinding],
    section: &mut AgentsSection,
    focused: bool,
    alert: bool,
    notice: Option<&str>,
) {
    use crate::palette::{MUTED, RED};

    let visible = usize::from(area.height.saturating_sub(2));
    section.viewport_rows = visible;
    let paths = compact_paths(&section.rows);
    let mut drawn = drawn_lines_with(&section.rows, paths.clone());
    let hidden = section.shown_hidden();
    if hidden > 0 || section.hide_list_unreadable {
        drawn.push(DrawnLine::HiddenByFilter);
    }
    if let Some(cursor_line) = drawn
        .iter()
        .position(|line| *line == DrawnLine::Agent(section.cursor))
    {
        // On a group's first agent, every header line above it (a nested
        // group's ancestors too) or the rule comes into view with it
        // (AgentListGroupsByEpic).
        let mut top_line = cursor_line;
        while top_line > 0
            && matches!(
                drawn[top_line - 1],
                DrawnLine::EpicHeader { .. } | DrawnLine::EndOfEpics
            )
        {
            top_line -= 1;
        }
        if top_line < section.offset {
            section.offset = top_line;
        }
        // Then the cursor's own row, which wins in a pane too short for both
        // — on the last agent, with the hidden-agents line below it where the
        // pane has room for both (AgentListNamesHiddenAgents).
        let bottom_line = match drawn.get(cursor_line + 1) {
            Some(DrawnLine::HiddenByFilter) if visible > 1 => cursor_line + 1,
            _ => cursor_line,
        };
        if visible > 0 && bottom_line >= section.offset + visible {
            section.offset = bottom_line + 1 - visible;
        }
    }

    let border = border_style(focused, alert);
    let mut block = Block::default()
        .borders(Borders::ALL)
        .border_style(border)
        .title(agents_title(table, section.filter, section.other_view));
    // The agents view is the whole pane, so a notice has no tree border to sit
    // on: it goes on this one (TwoViewsShareThePane).
    if let Some(text) = notice {
        block = block.title_bottom(Line::from(Span::styled(
            format!(" {text} "),
            Style::default().fg(RED).add_modifier(Modifier::BOLD),
        )));
    }

    let width = area.width.saturating_sub(2);
    let lines: Vec<Line> = drawn
        .iter()
        .skip(section.offset)
        .take(visible)
        .filter_map(|line| {
            let index = match *line {
                DrawnLine::Agent(index) => index,
                DrawnLine::EpicHeader { row, level } => {
                    let epic = section.rows.get(row)?.epic.as_ref()?;
                    let id = *paths.get(row)?.as_ref()?.get(level)?;
                    let title = if id == epic.id {
                        epic.breadcrumb.last().map_or("", String::as_str)
                    } else {
                        epic.ancestors
                            .iter()
                            .find(|a| a.id == id)
                            .map_or("", |a| a.title.as_str())
                    };
                    return Some(crate::epic_header::epic_header_line(title, width, level));
                }
                DrawnLine::EndOfEpics => return Some(crate::epic_header::end_of_epics_line(width)),
                DrawnLine::HiddenByFilter => {
                    return Some(Line::from(Span::styled(
                        hidden_line_text(hidden, section.hide_list_unreadable),
                        Style::default().fg(MUTED),
                    )))
                }
            };
            let row = section.rows.get(index)?;
            let mut style = Style::default();
            if row.is_own {
                style = style.fg(MUTED);
            }
            if focused && index == section.cursor {
                style = style.add_modifier(Modifier::REVERSED);
            }
            // The dot leads every row so it lines up and the edge never
            // clips it: attached or detached (AgentRowShowsAgentName).
            let dot = match row.window {
                RowWindow::Live(_) => '●',
                RowWindow::Unusable => '✗',
                RowWindow::Absent => '○',
            };
            // An agent steps in with its group's header; the epicless do not.
            let indent = paths.get(index).and_then(Option::as_ref).map_or(0, |p| {
                crate::epic_header::epic_indent(p.len().saturating_sub(1))
            });
            if let AgentRowId::Orchestrator(_) = row.id {
                return Some(Line::from(vec![
                    Span::styled(format!("{:indent$}{dot} {} ", "", row.agent_name), style),
                    Span::styled(ORCHESTRATOR_MARK, style.fg(MUTED)),
                ]));
            }
            let text = match row.lead() {
                Some(name) => format!("{:indent$}{dot} {name} {}", "", row.title),
                None => format!("{:indent$}{dot} {}", "", row.title),
            };
            Some(Line::from(Span::styled(text, style)))
        })
        .collect();

    frame.render_widget(Paragraph::new(lines).block(block), area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keybindings::KEY_BINDINGS;
    use crate::models::test_tmux_window;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    fn row(id: u128, own: bool) -> AgentRow {
        test_row(id, own)
    }

    fn rendered(section: &mut AgentsSection, focused: bool, height: u16) -> String {
        rendered_at(section, focused, 30, height)
    }

    fn rendered_at(section: &mut AgentsSection, focused: bool, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("terminal");
        terminal
            .draw(|frame| {
                render_agents(
                    frame,
                    frame.area(),
                    KEY_BINDINGS,
                    section,
                    focused,
                    false,
                    None,
                )
            })
            .expect("draw");
        crate::agent_tree::pane::buffer_to_string(terminal.backend().buffer())
    }

    /// A section on the `all` filter, as these tests were written: they draw
    /// detached rows, flip to `running` themselves, or check the `all`
    /// title, rather than the fresh pane's `running` default.
    fn on_all() -> AgentsSection {
        let mut section = AgentsSection::new();
        section.set_filter(AgentFilter::All);
        section
    }

    fn in_epic(id: u128, epic: u128, breadcrumb: &[&str]) -> AgentRow {
        AgentRow {
            epic: Some(test_pane_epic(epic, breadcrumb)),
            ..row(id, false)
        }
    }

    /// The drawn line each text fragment first appears on.
    fn line_of(out: &str, needle: &str) -> usize {
        out.lines()
            .position(|line| line.contains(needle))
            .unwrap_or_else(|| panic!("{needle:?} not drawn:\n{out}"))
    }

    // ---- AgentListNamesHiddenAgents --------------------------------------

    #[test]
    fn hidden_agents_are_named_on_a_muted_last_line() {
        let mut section = on_all();
        section.set_rows(vec![in_epic(7, 3, &["Three"]), row(4, false)]);
        section.set_hidden(3, 0);
        let out = rendered(&mut section, true, 8);
        let hint = line_of(&out, "3 agents hidden by board");
        assert!(hint > line_of(&out, "task 4"), "{out}");
        assert!(hint > line_of(&out, "╌"), "{out}");
    }

    /// ListsFollowTheBoardFilter: a board whose hide-list cannot be read
    /// hides no epic's agents, and the muted last line says so.
    #[test]
    fn an_unreadable_hide_list_is_named_on_the_muted_last_line() {
        let mut section = AgentsSection::new();
        section.set_rows(vec![row(4, false)]);
        section.set_hide_list_unreadable(true);
        let out = rendered_at(&mut section, true, 60, 6);
        let hint = line_of(&out, "board hide-list unreadable: no epic hidden");
        assert!(hint > line_of(&out, "task 4"), "{out}");

        section.set_hidden(2, 0);
        let out = rendered_at(&mut section, true, 80, 6);
        assert!(
            out.contains(
                "board hide-list unreadable: no epic hidden · 2 agents hidden by board filter"
            ),
            "{out}"
        );
    }

    #[test]
    fn under_running_the_hint_counts_only_the_hidden_attached_agents() {
        let mut section = AgentsSection::new();
        section.set_rows(vec![row(4, false)]);
        section.set_hidden(18, 17);
        let out = rendered_at(&mut section, true, 40, 6);
        assert!(out.contains("1 agent hidden by board filter"), "{out}");
    }

    #[test]
    fn under_running_only_hidden_detached_agents_draw_no_hint() {
        let mut section = AgentsSection::new();
        section.set_rows(vec![row(4, false)]);
        section.set_hidden(3, 3);
        let out = rendered_at(&mut section, true, 40, 6);
        assert!(!out.contains("hidden by board"), "{out}");
    }

    /// A board that predates the detached count sends zero for it.
    #[test]
    fn under_running_a_board_without_the_detached_count_has_every_hidden_agent_named() {
        let mut section = AgentsSection::new();
        section.set_rows(vec![row(4, false)]);
        section.set_hidden(3, 0);
        let out = rendered_at(&mut section, true, 40, 6);
        assert!(out.contains("3 agents hidden by board filter"), "{out}");
    }

    #[test]
    fn under_all_the_hint_counts_every_hidden_agent() {
        let mut section = on_all();
        section.set_rows(vec![row(4, false)]);
        section.set_hidden(18, 17);
        let out = rendered_at(&mut section, true, 40, 6);
        assert!(out.contains("18 agents hidden by board filter"), "{out}");
    }

    #[test]
    fn one_hidden_agent_reads_singular() {
        assert_eq!(hidden_agents_text(1), "1 agent hidden by board filter");
    }

    #[test]
    fn nothing_hidden_draws_no_hint_line() {
        let mut section = on_all();
        section.set_rows(vec![row(4, false)]);
        let out = rendered(&mut section, true, 6);
        assert!(!out.contains("hidden by board"), "{out}");
    }

    #[test]
    fn a_list_whose_every_agent_is_hidden_shows_the_hint_alone() {
        let mut section = on_all();
        section.set_hidden(2, 0);
        let out = rendered(&mut section, true, 5);
        assert!(out.contains("2 agents hidden by board"), "{out}");
        assert_eq!(section.space_action(), None);
    }

    #[test]
    fn the_cursor_on_the_last_agent_brings_the_hint_into_view() {
        let mut section = on_all();
        section.set_rows((1..=6).map(|id| row(id, false)).collect());
        section.set_hidden(1, 0);
        rendered(&mut section, true, 5);
        section.bottom();
        let out = rendered(&mut section, true, 5);
        assert!(out.contains("task 6"), "{out}");
        assert!(out.contains("1 agent hidden"), "{out}");
    }

    // ---- AgentListGroupsByEpic -------------------------------------------

    #[test]
    fn the_drawn_lines_put_a_header_over_each_epic_and_a_rule_before_the_epicless() {
        let rows = vec![
            in_epic(7, 3, &["Three"]),
            in_epic(2, 5, &["Five"]),
            in_epic(9, 5, &["Five"]),
            row(4, false),
        ];
        assert_eq!(
            drawn_lines(&rows),
            vec![
                DrawnLine::EpicHeader { row: 0, level: 0 },
                DrawnLine::Agent(0),
                DrawnLine::EpicHeader { row: 1, level: 0 },
                DrawnLine::Agent(1),
                DrawnLine::Agent(2),
                DrawnLine::EndOfEpics,
                DrawnLine::Agent(3),
            ]
        );
    }

    #[test]
    fn a_list_with_no_epic_agents_draws_no_header_and_no_rule() {
        let rows = vec![row(1, false), row(2, false)];
        assert_eq!(
            drawn_lines(&rows),
            vec![DrawnLine::Agent(0), DrawnLine::Agent(1)]
        );
    }

    #[test]
    fn a_list_of_only_epic_agents_draws_no_rule() {
        let rows = vec![in_epic(1, 3, &["Three"]), in_epic(2, 3, &["Three"])];
        assert_eq!(
            drawn_lines(&rows),
            vec![
                DrawnLine::EpicHeader { row: 0, level: 0 },
                DrawnLine::Agent(0),
                DrawnLine::Agent(1)
            ]
        );
    }

    #[test]
    fn an_epic_header_reads_id_then_own_title_above_its_agents() {
        let mut section = on_all();
        section.set_rows(vec![
            in_epic(41, 314, &["Dispatch"]),
            in_epic(42, 320, &["Dispatch", "Pane"]),
            row(43, false),
        ]);
        let out = rendered(&mut section, true, 10);
        let first = line_of(&out, "Dispatch ──");
        let nested = line_of(&out, "Pane ──");
        assert!(!out.contains("Dispatch › Pane"), "ancestor drawn:\n{out}");
        let rule = line_of(&out, "╌╌ · ╌╌");
        assert_eq!(line_of(&out, "task 41"), first + 1, "{out}");
        assert_eq!(line_of(&out, "task 42"), nested + 1, "{out}");
        assert_eq!(line_of(&out, "task 43"), rule + 1, "{out}");
    }

    /// An agent in `epic` (own title `title`) whose ancestors, root first,
    /// are `ancestors`.
    fn nested(id: u128, epic: u128, title: &str, ancestors: &[(u128, &str)]) -> AgentRow {
        let mut pane_epic = test_pane_epic(epic, &[title]);
        pane_epic.ancestors = ancestors
            .iter()
            .map(|&(id, title)| crate::hooks::wire::PaneEpicRef {
                id: crate::models::EpicId(id),
                title: title.to_string(),
            })
            .collect();
        AgentRow {
            epic: Some(pane_epic),
            ..row(id, false)
        }
    }

    /// The compact tree: a header for an epic an agent sits in, and for an
    /// epic where two branches meet; an ancestor only one branch passes
    /// through draws none and adds no level (AgentListGroupsByEpic). Here
    /// 10 owns an agent and 30 sits under it; 40 has a single branch, so 50
    /// draws flush.
    #[test]
    fn a_nested_group_draws_headers_only_where_branches_meet() {
        let rows = vec![
            nested(1, 10, "Ten", &[]),
            nested(2, 30, "Thirty", &[(10, "Ten")]),
            nested(3, 50, "Fifty", &[(40, "Forty")]),
        ];
        assert_eq!(
            drawn_lines(&rows),
            vec![
                DrawnLine::EpicHeader { row: 0, level: 0 },
                DrawnLine::Agent(0),
                DrawnLine::EpicHeader { row: 1, level: 1 },
                DrawnLine::Agent(1),
                DrawnLine::EpicHeader { row: 2, level: 0 },
                DrawnLine::Agent(2),
            ]
        );
    }

    /// The elicitation example, rows as the read orders them: E (a leaf)
    /// under A, then C and D meeting at B. X sits between B and C with one
    /// branch, so C is one level under B.
    #[test]
    fn headers_meet_at_the_nearest_shared_parent() {
        let rows = vec![
            nested(3, 6, "E", &[(1, "A")]),
            nested(1, 4, "C", &[(1, "A"), (2, "B"), (3, "X")]),
            nested(2, 5, "D", &[(1, "A"), (2, "B")]),
        ];
        assert_eq!(
            drawn_lines(&rows),
            vec![
                DrawnLine::EpicHeader { row: 0, level: 0 },
                DrawnLine::EpicHeader { row: 0, level: 1 },
                DrawnLine::Agent(0),
                DrawnLine::EpicHeader { row: 1, level: 1 },
                DrawnLine::EpicHeader { row: 1, level: 2 },
                DrawnLine::Agent(1),
                DrawnLine::EpicHeader { row: 2, level: 2 },
                DrawnLine::Agent(2),
            ]
        );
        let mut section = on_all();
        section.set_rows(rows);
        let out = rendered(&mut section, true, 14);
        let lines: Vec<&str> = out.lines().collect();
        let at = |needle: &str| lines[line_of(&out, needle)];
        assert!(at("A ").starts_with("│A "), "{out}");
        assert!(at("B ").starts_with("│  B "), "{out}");
        assert!(at("C ").starts_with("│    C "), "{out}");
        assert!(!out.contains("X ─"), "{out}");
        assert!(at("task 1").starts_with("│    ● task 1"), "{out}");
    }

    /// Headers and agent rows of a nested group step in together, two columns
    /// per level; the epicless agents below the rule do not.
    #[test]
    fn a_nested_groups_header_and_agents_are_indented() {
        let mut section = on_all();
        section.set_rows(vec![
            nested(2, 30, "Thirty", &[(10, "Ten")]),
            nested(3, 40, "Forty", &[(10, "Ten")]),
            row(4, false),
        ]);
        let out = rendered(&mut section, true, 12);
        let lines: Vec<&str> = out.lines().collect();
        let at = |needle: &str| lines[line_of(&out, needle)];
        assert!(at("Ten").starts_with("│Ten"), "{out}");
        assert!(at("Thirty").starts_with("│  Thirty"), "{out}");
        assert!(at("task 2").starts_with("│  ● task 2"), "{out}");
        assert!(at("task 4").starts_with("│● task 4"), "{out}");
    }

    #[test]
    fn the_cursor_steps_over_headers_from_agent_to_agent() {
        let mut section = on_all();
        section.set_rows(vec![in_epic(1, 3, &["Three"]), in_epic(2, 5, &["Five"])]);
        section.down();
        assert_eq!(section.selected().unwrap().id, TaskId(2));
    }

    #[test]
    fn with_headers_a_short_pane_still_scrolls_the_last_agent_into_view() {
        let mut section = on_all();
        section.set_rows(
            (1..=20)
                .map(|id| in_epic(id, id, &[&format!("E{id}")]))
                .collect(),
        );
        section.bottom();
        let out = rendered(&mut section, true, 10);
        assert!(out.contains("task 20"), "{out}");
    }

    #[test]
    fn scrolling_up_onto_a_groups_first_agent_brings_its_header_into_view() {
        let mut section = on_all();
        let mut rows: Vec<AgentRow> = (1..=10).map(|id| in_epic(id, 3, &["Three"])).collect();
        rows.extend((11..=20).map(|id| in_epic(id, 5, &["Five"])));
        section.set_rows(rows);
        section.bottom();
        rendered(&mut section, true, 10);
        for _ in 0..9 {
            section.up();
        }
        assert_eq!(section.selected().unwrap().id, TaskId(11));
        let out = rendered(&mut section, true, 10);
        assert_eq!(line_of(&out, "task 11"), line_of(&out, "Five") + 1, "{out}");
    }

    #[test]
    fn in_a_one_line_pane_the_cursors_row_wins_over_its_header() {
        let mut section = on_all();
        section.set_rows(vec![in_epic(1, 3, &["Three"]), in_epic(2, 5, &["Five"])]);
        section.down();
        for _ in 0..2 {
            let out = rendered(&mut section, true, 3);
            assert!(out.contains("task 2"), "{out}");
        }
    }

    #[test]
    fn at_the_top_the_first_groups_header_is_in_view() {
        let mut section = on_all();
        let mut rows: Vec<AgentRow> = (1..=10).map(|id| in_epic(id, 3, &["Three"])).collect();
        rows.extend((11..=20).map(|id| in_epic(id, 5, &["Five"])));
        section.set_rows(rows);
        section.bottom();
        rendered(&mut section, true, 10);
        section.top();
        let out = rendered(&mut section, true, 10);
        assert!(out.contains("Three"), "{out}");
    }

    // ---- label -----------------------------------------------------------

    #[test]
    fn a_row_with_an_agent_name_leads_with_it_and_not_the_id() {
        let mut section = on_all();
        section.set_rows(vec![AgentRow {
            agent_name: "scar".into(),
            ..row(4941, false)
        }]);
        let out = rendered(&mut section, true, 6);
        assert!(out.contains("scar task 4941"), "{out}");
        assert!(!out.contains("#4941"), "{out}");
    }

    #[test]
    fn a_row_without_an_agent_name_leads_with_its_title_alone() {
        let mut section = on_all();
        section.set_rows(vec![row(4941, false)]);
        let out = rendered(&mut section, true, 6);
        assert!(out.contains("● task 4941"), "{out}");
        assert!(!out.contains("#4941"), "{out}");
    }

    // ---- cursor ----------------------------------------------------------

    #[test]
    fn the_cursor_follows_its_task_when_an_agent_starts_above_it() {
        let mut section = on_all();
        section.set_rows(vec![row(5, false), row(9, false)]);
        section.down();
        assert_eq!(section.selected().unwrap().id, TaskId(9));

        section.set_rows(vec![row(2, false), row(5, false), row(9, false)]);
        assert_eq!(section.selected().unwrap().id, TaskId(9));
    }

    #[test]
    fn the_cursor_clamps_when_its_task_leaves_the_list() {
        let mut section = on_all();
        section.set_rows(vec![row(1, false), row(2, false), row(3, false)]);
        section.bottom();
        section.set_rows(vec![row(1, false)]);
        assert_eq!(section.selected().unwrap().id, TaskId(1));
    }

    #[test]
    fn motions_clamp_at_both_ends() {
        let mut section = on_all();
        section.set_rows(vec![row(1, false), row(2, false)]);
        section.up();
        assert_eq!(section.selected().unwrap().id, TaskId(1));
        section.down();
        section.down();
        assert_eq!(section.selected().unwrap().id, TaskId(2));
        section.top();
        assert_eq!(section.selected().unwrap().id, TaskId(1));
    }

    #[test]
    fn motions_on_an_empty_section_are_no_ops() {
        let mut section = on_all();
        section.down();
        section.bottom();
        section.half_page_down();
        assert!(section.selected().is_none());
    }

    // ---- OrchestratorLeadsItsEpicGroup / JumpToOrchestratorWindow --------

    fn orchestrator_in(epic: u128, breadcrumb: &[&str]) -> AgentRow {
        orchestrator_row(
            crate::hooks::wire::PaneOrchestrator {
                name: "maple".into(),
                tmux_window: format!("epic-{epic}"),
                epic: test_pane_epic(epic, breadcrumb),
            },
            false,
        )
    }

    #[test]
    fn an_orchestrator_row_leads_its_group_above_lower_task_ids() {
        let mut rows = vec![in_epic(1, 3, &["Three"]), orchestrator_in(3, &["Three"])];
        order_rows(&mut rows);
        let mut section = on_all();
        section.set_rows(rows);
        let out = rendered(&mut section, true, 6);
        assert!(line_of(&out, "Three") < line_of(&out, "maple"), "{out}");
        assert!(line_of(&out, "maple") < line_of(&out, "task 1"), "{out}");
        assert!(out.contains("● maple orchestrator"), "{out}");
    }

    #[test]
    fn an_orchestrator_alone_still_draws_its_group() {
        let mut section = on_all();
        section.set_rows(vec![orchestrator_in(3, &["Three"])]);
        let out = rendered(&mut section, true, 5);
        assert!(line_of(&out, "Three") < line_of(&out, "maple"), "{out}");
    }

    #[test]
    fn the_orchestrator_mark_is_muted_and_its_name_is_not() {
        use crate::palette::MUTED;
        let mut section = on_all();
        section.set_rows(vec![orchestrator_in(3, &["Three"])]);
        let mut terminal = Terminal::new(TestBackend::new(40, 5)).expect("terminal");
        terminal
            .draw(|frame| {
                render_agents(
                    frame,
                    frame.area(),
                    KEY_BINDINGS,
                    &mut section,
                    false,
                    false,
                    None,
                )
            })
            .expect("draw");
        let buffer = terminal.backend().buffer();
        let out = crate::agent_tree::pane::buffer_to_string(buffer);
        let line = out.lines().nth(2).expect("row line");
        let name = line.find("maple").expect("name drawn") as u16;
        let mark = line.find("orchestrator").expect("mark drawn") as u16;
        assert_ne!(buffer[(name, 2)].fg, MUTED);
        assert_eq!(buffer[(mark, 2)].fg, MUTED);
    }

    #[test]
    fn the_panes_own_orchestrator_row_is_muted_whole() {
        use crate::palette::MUTED;
        let mut section = on_all();
        section.set_rows(vec![AgentRow {
            is_own: true,
            ..orchestrator_in(3, &["Three"])
        }]);
        let mut terminal = Terminal::new(TestBackend::new(40, 5)).expect("terminal");
        terminal
            .draw(|frame| {
                render_agents(
                    frame,
                    frame.area(),
                    KEY_BINDINGS,
                    &mut section,
                    false,
                    false,
                    None,
                )
            })
            .expect("draw");
        let buffer = terminal.backend().buffer();
        let row = "● maple orchestrator";
        let start = (0..40)
            .find(|x| buffer[(*x, 2)].symbol() == "●")
            .expect("dot drawn");
        for x in start..start + row.chars().count() as u16 {
            assert_eq!(buffer[(x, 2)].fg, MUTED, "column {x}");
        }
    }

    #[test]
    fn the_running_filter_shows_an_orchestrator() {
        let mut section = AgentsSection::new();
        section.set_rows(vec![orchestrator_in(3, &["Three"])]);
        assert_eq!(section.rows().len(), 1);
    }

    #[test]
    fn space_on_an_orchestrator_jumps_to_its_window() {
        let mut section = on_all();
        section.set_rows(vec![orchestrator_in(3, &["Three"])]);
        assert_eq!(
            section.space_action(),
            Some(KeyAction::JumpTo(test_tmux_window("epic-3")))
        );
    }

    #[test]
    fn the_cursor_stays_on_an_orchestrator_when_an_agent_starts_above_it() {
        let mut section = on_all();
        section.set_rows(vec![row(5, false), orchestrator_in(3, &["Three"])]);
        section.down();
        section.set_rows(vec![
            row(1, false),
            row(5, false),
            orchestrator_in(3, &["Three"]),
        ]);
        assert_eq!(
            section.selected().map(|r| r.id),
            Some(AgentRowId::Orchestrator(crate::models::EpicId(3)))
        );
    }

    #[test]
    fn a_task_id_never_matches_an_orchestrator_row() {
        assert_ne!(
            AgentRowId::Orchestrator(crate::models::EpicId(3)),
            TaskId(3)
        );
    }

    // ---- JumpToAgentWindow / ResumeDetachedAgentFromThePane --------------

    #[test]
    fn space_on_an_attached_agent_jumps_to_its_window() {
        let mut section = on_all();
        section.set_rows(vec![row(1, false), row(2, true)]);
        assert_eq!(
            section.space_action(),
            Some(KeyAction::JumpTo(test_tmux_window("task-1")))
        );
    }

    #[test]
    fn the_own_task_has_no_space_action() {
        let mut section = on_all();
        section.set_rows(vec![row(1, false), row(2, true)]);
        section.down();
        assert_eq!(section.space_action(), None);
    }

    #[test]
    fn space_on_a_detached_agent_resumes_it() {
        let mut section = on_all();
        section.set_rows(vec![test_detached_row(3)]);
        assert_eq!(section.space_action(), Some(KeyAction::Resume(TaskId(3))));
    }

    // ---- TwoViewsShareThePane / AgentRowShowsAgentName ----------

    /// The board listed it as running, so leaving it out would read as the
    /// agent not running. It is kept, marked, and Space does nothing on it:
    /// there is no window to jump to and nothing to resume.
    #[test]
    fn a_row_whose_window_is_unusable_is_kept_marked_and_inert() {
        let mut section = AgentsSection::default();
        section.set_rows(vec![AgentRow {
            window: RowWindow::Unusable,
            ..row(7, false)
        }]);

        let out = rendered(&mut section, true, 4);

        assert!(out.contains("✗ task 7"), "{out}");
        assert_eq!(section.space_action(), None);
    }

    #[test]
    fn every_row_leads_with_its_dot_and_the_own_task_has_no_trailing_mark() {
        let mut section = on_all();
        section.set_rows(vec![
            row(4941, false),
            row(4942, true),
            test_detached_row(4943),
        ]);
        let out = rendered(&mut section, true, 5);
        assert!(out.contains("Agents"), "{out}");
        assert!(out.contains("● task 4941"), "{out}");
        assert!(out.contains("● task 4942"), "{out}");
        assert!(!out.contains("task 4942 ●"), "{out}");
        assert!(out.contains("○ task 4943"), "{out}");
    }

    #[test]
    fn a_detached_row_is_drawn_in_the_ordinary_colour_and_the_own_row_dimmed() {
        use crate::palette::MUTED;
        let mut section = on_all();
        section.set_rows(vec![row(1, true), test_detached_row(2)]);
        let mut terminal = Terminal::new(TestBackend::new(30, 4)).expect("terminal");
        terminal
            .draw(|frame| {
                render_agents(
                    frame,
                    frame.area(),
                    KEY_BINDINGS,
                    &mut section,
                    false,
                    false,
                    None,
                )
            })
            .expect("draw");
        let buffer = terminal.backend().buffer();
        // Row 1 (inside the border) is the own task, row 2 the detached one;
        // column 3 is past the dot, on the label.
        assert_eq!(buffer[(3, 1)].fg, MUTED);
        assert_ne!(buffer[(3, 2)].fg, MUTED);
    }

    #[test]
    fn the_title_names_tab_and_s_whichever_section_has_focus() {
        // TwoViewsShareThePane: the hints name the filter Tab moves to and
        // the key that leaves the view.
        let mut section = on_all();
        for focused in [true, false] {
            let out = rendered_at(&mut section, focused, 50, 6);
            assert!(
                out.contains("Agents (Tab: running, s: browse)"),
                "focused={focused}: {out}"
            );
        }
    }

    #[test]
    fn under_running_the_title_carries_the_badge_and_names_all() {
        let mut section = AgentsSection::new();
        let out = rendered_at(&mut section, true, 50, 6);
        assert!(
            out.contains("Agents [running] (Tab: all, s: browse)"),
            "{out}"
        );
    }

    #[test]
    fn a_narrow_border_clips_the_hints_and_keeps_the_badge() {
        let mut section = AgentsSection::new();
        let out = rendered(&mut section, true, 3);
        assert!(out.contains("Agents [running]"), "{out}");
    }

    // ---- CycleAgentListFilter --------------------------------------------

    #[test]
    fn under_running_an_epic_of_only_detached_agents_draws_no_header() {
        let mut section = on_all();
        let detached_in_epic = AgentRow {
            window: RowWindow::Absent,
            ..in_epic(2, 5, &["Five"])
        };
        section.set_rows(vec![in_epic(1, 3, &["Three"]), detached_in_epic]);
        section.cycle_filter();
        let out = rendered(&mut section, true, 8);
        assert!(out.contains("Three"), "{out}");
        assert!(!out.contains("Five"), "{out}");
        assert!(!out.contains("task 2"), "{out}");
    }

    #[test]
    fn a_filter_that_shrinks_the_list_scrolls_the_shown_rows_back_into_view() {
        let mut section = on_all();
        let mut rows: Vec<AgentRow> = (1..=10).map(test_detached_row).collect();
        rows.insert(0, row(100, false));
        section.set_rows(rows);
        section.bottom();
        rendered(&mut section, true, 5);
        section.cycle_filter();
        let out = rendered(&mut section, true, 5);
        assert!(out.contains("task 100"), "{out}");
    }

    #[test]
    fn a_fresh_section_starts_on_running() {
        let mut section = AgentsSection::new();
        let out = rendered_at(&mut section, true, 50, 6);
        assert!(
            out.contains("Agents [running] (Tab: all, s: browse)"),
            "{out}"
        );
    }

    #[test]
    fn the_filter_shows_attached_agents_and_keeps_every_listed_one() {
        let mut section = on_all();
        section.set_rows(vec![row(1, true), test_detached_row(2), row(3, false)]);
        section.cycle_filter();
        assert_eq!(section.filter(), AgentFilter::Running);
        let shown: Vec<u128> = section
            .rows()
            .iter()
            .filter_map(|r| r.id.task())
            .map(|t| t.0)
            .collect();
        assert_eq!(shown, vec![1, 3]);
        assert_eq!(section.listed().len(), 3);
        section.cycle_filter();
        assert_eq!(section.filter(), AgentFilter::All);
        assert_eq!(section.rows().len(), 3);
    }

    #[test]
    fn in_a_short_pane_the_section_scrolls_to_keep_the_cursor_in_view() {
        let mut section = on_all();
        section.set_rows((1..=20).map(|id| row(id, false)).collect());
        section.bottom();
        let out = rendered(&mut section, true, 10);
        assert!(out.contains("task 20"), "{out}");
        assert!(!out.contains("task 1 "), "{out}");
    }

    #[test]
    fn scrolling_up_to_a_nested_groups_first_agent_shows_every_header_above_it() {
        let mut nested = test_pane_epic(30, &["Thirty"]);
        nested.ancestors = vec![crate::hooks::wire::PaneEpicRef {
            id: crate::models::EpicId(10),
            title: "Ten".into(),
        }];
        // A second branch under 10, so 10 draws (two branches meet there).
        let mut sibling = test_pane_epic(40, &["Forty"]);
        sibling.ancestors = nested.ancestors.clone();
        let mut section = on_all();
        section.set_rows(vec![
            in_epic(1, 5, &["Five"]),
            in_epic(2, 5, &["Five"]),
            in_epic(3, 5, &["Five"]),
            AgentRow {
                epic: Some(nested),
                ..row(4, false)
            },
            AgentRow {
                epic: Some(sibling),
                ..row(6, false)
            },
        ]);
        section.bottom();
        section.up();
        // Scrolled past the nested group's headers: lines 0..=6 are above.
        section.offset = 7;
        let out = rendered(&mut section, true, 6);
        assert!(out.contains("Ten"), "root header hidden:\n{out}");
        assert!(out.contains("Thirty"), "{out}");
        assert!(out.contains("task 4"), "{out}");
    }

    #[test]
    fn half_a_page_is_half_the_sections_visible_height() {
        let mut section = on_all();
        section.set_rows((1..=20).map(|id| row(id, false)).collect());
        rendered(&mut section, true, 10);
        section.half_page_down();
        assert_eq!(section.selected().unwrap().id, TaskId(5));
        section.half_page_up();
        assert_eq!(section.selected().unwrap().id, TaskId(1));
    }
}
