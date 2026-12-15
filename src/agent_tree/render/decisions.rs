//! The Decisions view of an orchestrator's pane: this machine's open waiting
//! items of the epic, and the operator's answer to the selected one
//! (`docs/specs/epic-pane.allium`: `DecisionsViewLayout`,
//! `DecisionsViewEmptyStates`, `PickOption`, `SendAnswer`).

use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};
use ratatui::Frame;

use crate::agent_tree::render::agents::border_style;
pub use crate::decisions::DecisionsSection;
use crate::decisions::{answer_lines, detail_lines, item_line, keys_line, ItemNumber};

use crate::keybindings::{first_key, KeyBinding, KeyNamespace};
use crate::models::InboxGroupLabel;
use crate::palette::{MUTED, PURPLE, RED};

fn key(table: &'static [KeyBinding], ns: KeyNamespace, action: &str) -> &'static str {
    first_key(table, ns, action)
}

/// The view's border title: its name and the key to `other_view`.
fn title(table: &'static [KeyBinding], other_view: &str) -> String {
    format!(
        " Decisions ({}: {other_view}) ",
        key(table, KeyNamespace::AgentTreeDecisions, "toggle_focus")
    )
}

/// One line of the list: a group's header or an item, by its index.
enum ListLine {
    Header(String),
    Item(usize),
}

/// The list's lines: each item, after its group's header when the group
/// changes. `groups` holds each item's group; an epic pane's list has
/// none.
fn list_lines(items: usize, groups: &[InboxGroupLabel]) -> Vec<ListLine> {
    let mut lines = Vec::new();
    let mut previous = None;
    for index in 0..items {
        let group = groups.get(index);
        let kind = group.map(|g| g.kind);
        if let Some(header) = group.and_then(|g| g.header.as_ref()) {
            if previous != kind {
                lines.push(ListLine::Header(header.clone()));
            }
        }
        previous = kind;
        lines.push(ListLine::Item(index));
    }
    lines
}

/// What sets one pane's Decisions view apart: the view its switch key goes
/// to, and each item's inbox group (`BoardDecisionsViewIsTheInbox`); an
/// epic pane's list has none.
pub struct DecisionsList<'a> {
    pub other_view: &'a str,
    pub groups: &'a [InboxGroupLabel],
}

/// Draw the Decisions view into `area`. `alert` reddens the border and
/// `notice` goes on its bottom edge (`EpicPaneNotice`).
pub fn render_decisions(
    frame: &mut Frame,
    area: Rect,
    table: &'static [KeyBinding],
    list: DecisionsList<'_>,
    section: &mut DecisionsSection,
    alert: bool,
    notice: Option<&str>,
) {
    let mut block = Block::default()
        .borders(Borders::ALL)
        .border_style(border_style(true, alert))
        .title(title(table, list.other_view));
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

    let drawn = list_lines(section.items.len(), list.groups);
    let list_rows = drawn.len().min(usize::from(inner.height / 3).max(1));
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
    // The offset counts drawn lines; a group's first item brings its header
    // into view with it.
    if let Some(cursor_line) = drawn
        .iter()
        .position(|line| matches!(line, ListLine::Item(i) if *i == section.cursor))
    {
        let top = match cursor_line.checked_sub(1).map(|i| &drawn[i]) {
            Some(ListLine::Header(_)) => cursor_line - 1,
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
        .filter_map(|line| match line {
            ListLine::Header(header) => Some(Line::from(Span::styled(
                crate::text::truncate(header, width),
                Style::default().fg(PURPLE).add_modifier(Modifier::BOLD),
            ))),
            ListLine::Item(index) => section
                .items
                .get(*index)
                .map(|item| item_line(item, ItemNumber::Inline, width, *index == section.cursor)),
        })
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
            Paragraph::new(detail_lines(section, item, ItemNumber::Inline))
                .wrap(Wrap { trim: false }),
            detail_area,
        );
    }
    frame.render_widget(Paragraph::new(answer), answer_area);
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            keys_line(
                table,
                KeyNamespace::AgentTreeDecisions,
                KeyNamespace::AgentTreeAnswer,
                section,
            ),
            Style::default().fg(MUTED),
        ))),
        keys_area,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_tree::pane::buffer_to_string;
    use crate::keybindings::KEY_BINDINGS;
    use crate::list_cursor::ListCursor;
    use crate::models::{EpicId, EpicPaneItem, EpicPaneItemAnswer, InboxGroupKind, ItemOption};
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
            passed_on: None,
        }
    }

    fn draw(section: &mut DecisionsSection, width: u16, height: u16) -> String {
        draw_with("agents", section, &[], width, height)
    }

    /// The board orchestrator's pane's Decisions view.
    fn draw_grouped(
        section: &mut DecisionsSection,
        groups: &[InboxGroupLabel],
        width: u16,
        height: u16,
    ) -> String {
        draw_with("orchestrators", section, groups, width, height)
    }

    fn draw_with(
        other_view: &str,
        section: &mut DecisionsSection,
        groups: &[InboxGroupLabel],
        width: u16,
        height: u16,
    ) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| {
                render_decisions(
                    frame,
                    frame.area(),
                    KEY_BINDINGS,
                    DecisionsList { other_view, groups },
                    section,
                    false,
                    None,
                )
            })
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
        assert!(screen.contains("! #1 ada question 1"), "{screen}");
        assert!(screen.contains("! #2 epic question 2"), "{screen}");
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
            by_board: None,
            in_board_chat: false,
        });
        section.adopt(vec![item(2, "epic", &[]), answered]);

        let screen = draw(&mut section, 48, 12);
        assert!(screen.contains("Recommendation: restart it"), "{screen}");
        assert!(screen.contains("t type · Enter send"), "{screen}");
        assert!(!screen.contains("pick"), "{screen}");

        section.down();
        let screen = draw(&mut section, 48, 12);
        assert!(screen.contains("✓ #1 ada question 1"), "{screen}");
        assert!(
            screen.contains("Answered: option 2 (wait), \"after lunch\""),
            "{screen}"
        );
        assert!(screen.contains("waiting for the orchestrator"), "{screen}");
        assert!(!screen.contains("Your answer"), "{screen}");
    }

    // obligation: surface-exposure.EpicPaneSurface
    #[test]
    fn a_narrow_list_and_the_detail_show_the_waiting_item_id() {
        let mut section = DecisionsSection::default();
        let mut waiting = item(250, "ada", &[]);
        waiting.about = "Which branch?".into();
        section.adopt(vec![waiting]);

        let screen = draw(&mut section, 20, 12);
        assert!(screen.contains("│! #250 ada Which …│"), "{screen}");
        assert!(screen.contains("│#250 Which branch?│"), "{screen}");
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

    // obligation: surface-exposure.BoardPaneSurface
    /// BoardDecisionsViewIsTheInbox: the own items come with no header, each
    /// epic's after its title, and the cursor steps over the headers.
    #[test]
    fn the_board_panes_list_draws_the_inbox_groups() {
        let mut section = DecisionsSection::default();
        section.adopt(vec![
            item(1, "board orchestrator", &[]),
            item(2, "ada", &[]),
            item(3, "epic", &[]),
            item(4, "bo", &[]),
        ]);
        let group = |kind, header: Option<&str>| InboxGroupLabel {
            kind,
            header: header.map(str::to_string),
        };
        // Two epics with the same title are two groups.
        let groups = [
            group(InboxGroupKind::Own, None),
            group(InboxGroupKind::Epic(EpicId(1)), Some("Payments")),
            group(InboxGroupKind::Epic(EpicId(1)), Some("Payments")),
            group(InboxGroupKind::Epic(EpicId(2)), Some("Payments")),
        ];
        section.down();
        section.down();
        section.down();

        let screen = draw_grouped(&mut section, &groups, 48, 24);

        let list: Vec<&str> = screen.lines().skip(1).take(6).collect();
        assert_eq!(
            list,
            vec![
                "│! #1 board orchestrator question 1            │",
                "│Payments                                      │",
                "│! #2 ada question 2                           │",
                "│! #3 epic question 3                          │",
                "│Payments                                      │",
                "│! #4 bo question 4                            │",
            ],
            "{screen}"
        );
        assert!(screen.contains("│#4 question 4 "), "{screen}");
        assert!(
            screen.contains(" Decisions (s: orchestrators) "),
            "{screen}"
        );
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
