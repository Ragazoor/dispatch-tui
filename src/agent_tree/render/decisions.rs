//! The Decisions view of an orchestrator's pane: this machine's open waiting
//! items of the epic, and the operator's answer to the selected one
//! (`docs/specs/epic-pane.allium`: `DecisionsViewLayout`,
//! `DecisionsViewEmptyStates`, `PickOption`, `SendAnswer`).

use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};
use ratatui::Frame;

use crate::agent_tree::list_cursor::ListCursor;
use crate::agent_tree::render::agents::border_style;
use crate::hooks::wire::{EpicPaneAnswerRequest, EpicPaneItem};
use crate::keybindings::{first_key, KeyBinding, KeyNamespace};
use crate::palette::{FG, GREEN, MUTED, RED, YELLOW};

/// The Decisions view's items, its cursor and the answer being made.
#[derive(Debug, Default)]
pub struct DecisionsSection {
    read_once: bool,
    items: Vec<EpicPaneItem>,
    cursor: usize,
    offset: usize,
    viewport_rows: usize,
    picked: Option<u32>,
    draft: String,
    writing: bool,
    /// The item whose answer went to the board and has no reply yet.
    sending: Option<i64>,
}

impl DecisionsSection {
    /// Adopt a successful read (`RefreshEpicPaneRows`). The cursor follows
    /// its item, else keeps its index, clamped. The answer being made goes
    /// when its item leaves the cursor or is answered.
    pub fn adopt(&mut self, items: Vec<EpicPaneItem>) {
        let selected = self.selected().map(|item| item.id);
        self.read_once = true;
        self.items = items;
        self.cursor = selected
            .and_then(|id| self.items.iter().position(|item| item.id == id))
            .unwrap_or(self.cursor)
            .min(self.last());
        let kept = self
            .selected()
            .is_some_and(|item| Some(item.id) == selected && item.answer.is_none());
        if !kept {
            self.forget_answer();
        }
    }

    pub fn any_waiting(&self) -> bool {
        self.items.iter().any(|item| item.answer.is_none())
    }

    pub fn selected(&self) -> Option<&EpicPaneItem> {
        self.items.get(self.cursor)
    }

    pub fn writing(&self) -> bool {
        self.writing
    }

    /// The selected item, when it still waits for the operator.
    fn waiting(&self) -> Option<&EpicPaneItem> {
        self.selected().filter(|item| item.answer.is_none())
    }

    /// `MoveDecisionsCursor`: called after a cursor motion; a move to
    /// another item drops the answer being made.
    pub fn moved_from(&mut self, before: Option<i64>) {
        if self.selected().map(|item| item.id) != before {
            self.forget_answer();
        }
    }

    fn forget_answer(&mut self) {
        self.picked = None;
        self.draft.clear();
        self.writing = false;
    }

    /// `PickOption`: whether the selected item has option `number`.
    pub fn pick(&mut self, number: u32) -> bool {
        let has = self
            .waiting()
            .is_some_and(|item| (1..=item.options.len()).contains(&(number as usize)));
        if has {
            self.picked = Some(number);
        }
        has
    }

    /// `StartWritingAnAnswer`.
    pub fn start_writing(&mut self) -> bool {
        if self.writing || self.waiting().is_none() {
            return false;
        }
        self.writing = true;
        true
    }

    /// `StopWritingAnAnswer`.
    pub fn stop_writing(&mut self) -> bool {
        std::mem::replace(&mut self.writing, false)
    }

    /// `TypeIntoTheAnswer`.
    pub fn type_char(&mut self, c: char) {
        if self.writing {
            self.draft.push(c);
        }
    }

    pub fn backspace(&mut self) {
        if self.writing {
            self.draft.pop();
        }
    }

    /// `SendAnswer`: the request for the board, `Ok(None)` when there is
    /// nothing to send it for (no waiting item, or its answer is on its
    /// way), and an `Err` worded for the notice when the answer is empty.
    pub fn send(&mut self) -> Result<Option<EpicPaneAnswerRequest>, &'static str> {
        let Some(item) = self.waiting().map(|item| item.id) else {
            return Ok(None);
        };
        if self.sending == Some(item) {
            return Ok(None);
        }
        let text = self.draft.trim();
        if self.picked.is_none() && text.is_empty() {
            return Err("an answer needs an option or a text: press a digit or t");
        }
        let request = EpicPaneAnswerRequest {
            item_id: item,
            option: self.picked,
            text: (!text.is_empty()).then(|| text.to_string()),
        };
        self.writing = false;
        self.sending = Some(item);
        Ok(Some(request))
    }

    /// `AnswerTaken` (`taken`) or `AnswerRefusedIsVisible`: the board's
    /// reply about `item`. A refusal keeps the answer so it can be sent
    /// again.
    pub fn replied(&mut self, item: i64, taken: bool) {
        if self.sending == Some(item) {
            self.sending = None;
        }
        if taken && self.selected().is_some_and(|i| i.id == item) {
            self.forget_answer();
        }
    }
}

impl ListCursor for DecisionsSection {
    fn cursor_mut(&mut self) -> &mut usize {
        &mut self.cursor
    }

    fn last(&self) -> usize {
        self.items.len().saturating_sub(1)
    }

    fn viewport_rows(&self) -> usize {
        self.viewport_rows
    }
}

fn key(table: &'static [KeyBinding], ns: KeyNamespace, action: &str) -> &'static str {
    first_key(table, ns, action)
}

/// The view's border title: its name and the key to the next view.
fn title(table: &'static [KeyBinding]) -> String {
    format!(
        " Decisions ({}: agents) ",
        key(table, KeyNamespace::AgentTreeDecisions, "toggle_focus")
    )
}

fn item_line(item: &EpicPaneItem, width: usize, selected: bool) -> Line<'static> {
    let (marker, marker_style) = if item.answer.is_none() {
        (
            "!",
            Style::default().fg(YELLOW).add_modifier(Modifier::BOLD),
        )
    } else {
        ("✓", Style::default().fg(GREEN))
    };
    let who = format!("{} ", item.who);
    let about = crate::text::truncate(&item.about, width.saturating_sub(2 + who.chars().count()));
    let mut base = Style::default();
    if selected {
        base = base.add_modifier(Modifier::REVERSED);
    }
    Line::from(vec![
        Span::styled(marker.to_string(), marker_style.patch(base)),
        Span::styled(" ", base),
        Span::styled(who, base.fg(FG)),
        Span::styled(about, base),
    ])
}

fn answer_words(item: &EpicPaneItem, option: Option<u32>, text: Option<&str>) -> String {
    let chosen = option.map(|n| {
        let label = (n as usize)
            .checked_sub(1)
            .and_then(|i| item.options.get(i))
            .map(|o| format!(" ({})", o.label))
            .unwrap_or_default();
        format!("option {n}{label}")
    });
    let typed = text.map(|t| format!("\"{t}\""));
    [chosen, typed]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(", ")
}

fn detail_lines(section: &DecisionsSection, item: &EpicPaneItem) -> Vec<Line<'static>> {
    let bold = Style::default().add_modifier(Modifier::BOLD);
    let muted = Style::default().fg(MUTED);
    let mut lines = vec![
        Line::from(Span::styled(item.about.clone(), bold)),
        Line::from(vec![
            Span::styled("Why: ", muted),
            Span::raw(item.tried.clone()),
        ]),
    ];
    if item.options.is_empty() {
        lines.push(Line::from(vec![
            Span::styled("Recommendation: ", muted),
            Span::raw(item.recommendation.clone()),
        ]));
    }
    for (n, option) in (1u32..).zip(&item.options) {
        let style = if item.answer.is_none() && section.picked == Some(n) {
            Style::default().add_modifier(Modifier::REVERSED)
        } else {
            Style::default()
        };
        let star = if option.recommended { " ★" } else { "" };
        lines.push(Line::from(vec![
            Span::styled(format!("{n}. {}{star}", option.label), style.patch(bold)),
            Span::styled(format!(": {}", option.leads_to), style),
        ]));
    }
    lines
}

/// The answer's rows, kept below the details so a long item never pushes
/// them out of a short pane. A draft wider than the row shows its end.
fn answer_lines(
    section: &DecisionsSection,
    item: &EpicPaneItem,
    width: usize,
) -> Vec<Line<'static>> {
    let muted = Style::default().fg(MUTED);
    match &item.answer {
        Some(answer) => vec![
            Line::from(vec![
                Span::styled("Answered: ", muted),
                Span::raw(answer_words(item, answer.option, answer.text.as_deref())),
            ]),
            Line::from(Span::styled("waiting for the orchestrator", muted)),
        ],
        None => {
            const LABEL: &str = "Your answer: ";
            let caret = if section.writing { "▏" } else { "" };
            let room = width.saturating_sub(LABEL.chars().count() + caret.chars().count());
            let skip = section.draft.chars().count().saturating_sub(room);
            let shown: String = section.draft.chars().skip(skip).collect();
            vec![Line::from(vec![
                Span::styled(LABEL, muted),
                Span::raw(format!("{shown}{caret}")),
            ])]
        }
    }
}

/// The bottom line: the keys that act on the selected item.
fn keys_line(table: &'static [KeyBinding], section: &DecisionsSection) -> String {
    let Some(item) = section.waiting() else {
        return String::new();
    };
    if section.writing {
        let ns = KeyNamespace::AgentTreeAnswer;
        return format!(
            "{} send · {} stop typing",
            key(table, ns, "send_answer"),
            key(table, ns, "stop_writing")
        );
    }
    let ns = KeyNamespace::AgentTreeDecisions;
    let mut parts = Vec::new();
    if let Some(last) = item.options.len().checked_sub(1) {
        let first = key(table, ns, "pick_option_1");
        let last = key(table, ns, &format!("pick_option_{}", last + 1));
        parts.push(if first == last {
            format!("{first} pick")
        } else {
            format!("{first}-{last} pick")
        });
    }
    parts.push(format!("{} type", key(table, ns, "write_answer")));
    parts.push(format!("{} send", key(table, ns, "send_answer")));
    parts.join(" · ")
}

/// Draw the Decisions view into `area`. `alert` reddens the border and
/// `notice` goes on its bottom edge (`EpicPaneNotice`).
pub fn render_decisions(
    frame: &mut Frame,
    area: Rect,
    table: &'static [KeyBinding],
    section: &mut DecisionsSection,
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
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let empty = if !section.read_once {
        Some("Waiting for the board…")
    } else if section.items.is_empty() {
        Some("Nothing waits for you.")
    } else {
        None
    };
    if let Some(text) = empty {
        let line = Line::from(Span::styled(text, Style::default().fg(MUTED)));
        frame.render_widget(Paragraph::new(vec![line]), inner);
        return;
    }

    let list_rows = section
        .items
        .len()
        .min(usize::from(inner.height / 3).max(1));
    #[expect(
        clippy::disallowed_methods,
        reason = "list_rows is at most a third of the pane's u16 height"
    )]
    let list_rows = u16::try_from(list_rows).unwrap_or(u16::MAX);
    let width = usize::from(inner.width);
    let answer = section
        .selected()
        .map(|item| answer_lines(section, item, width))
        .unwrap_or_default();
    #[expect(clippy::disallowed_methods, reason = "the answer is at most two rows")]
    let answer_rows = u16::try_from(answer.len()).unwrap_or(u16::MAX);
    let [list_area, rule_area, detail_area, answer_area, keys_area] = Layout::vertical([
        Constraint::Length(list_rows),
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(answer_rows),
        Constraint::Length(1),
    ])
    .areas(inner);

    let visible = usize::from(list_area.height);
    section.viewport_rows = visible;
    if section.cursor < section.offset {
        section.offset = section.cursor;
    }
    if visible > 0 && section.cursor >= section.offset + visible {
        section.offset = section.cursor + 1 - visible;
    }
    let lines: Vec<Line> = section
        .items
        .iter()
        .enumerate()
        .skip(section.offset)
        .take(visible)
        .map(|(index, item)| item_line(item, width, index == section.cursor))
        .collect();
    frame.render_widget(Paragraph::new(lines), list_area);
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            "─".repeat(width),
            Style::default().fg(MUTED),
        ))),
        rule_area,
    );
    if let Some(item) = section.selected() {
        frame.render_widget(
            Paragraph::new(detail_lines(section, item)).wrap(Wrap { trim: false }),
            detail_area,
        );
    }
    frame.render_widget(Paragraph::new(answer), answer_area);
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            keys_line(table, section),
            Style::default().fg(MUTED),
        ))),
        keys_area,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_tree::pane::buffer_to_string;
    use crate::hooks::wire::EpicPaneItemAnswer;
    use crate::keybindings::KEY_BINDINGS;
    use crate::models::ItemOption;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    fn item(id: i64, who: &str, options: &[(&str, &str, bool)]) -> EpicPaneItem {
        EpicPaneItem {
            id,
            who: who.into(),
            about: format!("question {id}"),
            tried: "the tests fail on main".into(),
            options: options
                .iter()
                .map(|(label, leads_to, recommended)| ItemOption {
                    label: (*label).into(),
                    leads_to: (*leads_to).into(),
                    recommended: *recommended,
                })
                .collect(),
            recommendation: if options.is_empty() {
                "restart it".into()
            } else {
                String::new()
            },
            answer: None,
        }
    }

    fn draw(section: &mut DecisionsSection, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| render_decisions(frame, frame.area(), KEY_BINDINGS, section, false, None))
            .unwrap();
        buffer_to_string(terminal.backend().buffer())
    }

    /// DecisionsViewLayout: the list, then the selected item with its
    /// options, the recommended one starred, and the keys that act on it.
    #[test]
    fn the_view_lists_the_items_and_details_the_selected_one() {
        let mut section = DecisionsSection::default();
        section.adopt(vec![
            item(
                1,
                "ada",
                &[
                    ("rebase", "the branch lands today", true),
                    ("wait", "it waits a day", false),
                ],
            ),
            item(2, "epic", &[]),
        ]);
        section.pick(2);
        let screen = draw(&mut section, 48, 14);

        assert!(screen.contains(" Decisions (s: agents) "), "{screen}");
        assert!(screen.contains("! ada question 1"), "{screen}");
        assert!(screen.contains("! epic question 2"), "{screen}");
        assert!(screen.contains("Why: the tests fail on main"), "{screen}");
        assert!(
            screen.contains("1. rebase ★: the branch lands today"),
            "{screen}"
        );
        assert!(screen.contains("2. wait: it waits a day"), "{screen}");
        assert!(screen.contains("Your answer:"), "{screen}");
        assert!(
            screen.contains("1-2 pick · t type · Enter send"),
            "{screen}"
        );

        section.start_writing();
        section.type_char('n');
        let screen = draw(&mut section, 48, 14);
        assert!(screen.contains("Your answer: n▏"), "{screen}");
        assert!(screen.contains("Enter send · Esc stop typing"), "{screen}");
    }

    /// E7 and E8: an item without options shows its recommendation; an
    /// answered one shows its answer and waits for the orchestrator.
    #[test]
    fn an_item_without_options_or_with_an_answer_says_so() {
        let mut section = DecisionsSection::default();
        let mut answered = item(
            1,
            "ada",
            &[("rebase", "lands", true), ("wait", "waits", false)],
        );
        answered.answer = Some(EpicPaneItemAnswer {
            option: Some(2),
            text: Some("after lunch".into()),
        });
        section.adopt(vec![item(2, "epic", &[]), answered]);

        let screen = draw(&mut section, 48, 12);
        assert!(screen.contains("Recommendation: restart it"), "{screen}");
        assert!(screen.contains("t type · Enter send"), "{screen}");
        assert!(!screen.contains("pick"), "{screen}");

        section.down();
        let screen = draw(&mut section, 48, 12);
        assert!(screen.contains("✓ ada question 1"), "{screen}");
        assert!(
            screen.contains("Answered: option 2 (wait), \"after lunch\""),
            "{screen}"
        );
        assert!(screen.contains("waiting for the orchestrator"), "{screen}");
        assert!(!screen.contains("Your answer"), "{screen}");
    }

    /// DecisionsViewEmptyStates.
    #[test]
    fn the_empty_view_says_why() {
        let mut section = DecisionsSection::default();
        assert!(draw(&mut section, 40, 5).contains("Waiting for the board"));
        section.adopt(vec![]);
        assert!(draw(&mut section, 40, 5).contains("Nothing waits for you."));
    }

    /// A long item in a short pane still shows the answer row and the keys,
    /// and a long draft shows its end.
    #[test]
    fn a_long_item_in_a_short_pane_keeps_the_answer_row() {
        let long = "the reason this came up, what was tried and what it blocks ".repeat(6);
        let mut big = item(1, "ada", &[]);
        big.tried = long.clone();
        big.options = (1..=4)
            .map(|n| ItemOption {
                label: format!("choice {n}"),
                leads_to: long.clone(),
                recommended: n == 1,
            })
            .collect();
        let mut section = DecisionsSection::default();
        section.adopt(vec![big]);
        section.start_writing();
        for c in "a very long answer that is wider than the pane itself, ending here".chars() {
            section.type_char(c);
        }

        let screen = draw(&mut section, 40, 20);
        assert!(screen.contains("ending here▏"), "{screen}");
        assert!(screen.contains("Enter send · Esc stop typing"), "{screen}");
    }

    /// A pane too small for the layout still draws.
    #[test]
    fn a_tiny_pane_draws_without_panicking() {
        let mut section = DecisionsSection::default();
        section.adopt(vec![item(
            1,
            "ada",
            &[("rebase", "lands", true), ("wait", "waits", false)],
        )]);
        for (width, height) in [(5, 3), (1, 1), (0, 0), (12, 4)] {
            draw(&mut section, width, height);
        }
    }
}
