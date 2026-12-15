//! The answer to a waiting item, as the operator makes it: the Decisions
//! view of an orchestrator's pane and the board's inbox share it
//! (`docs/specs/epic-pane.allium`: `PickOption`, `StartWritingAnAnswer`,
//! `SendAnswer`; `docs/specs/board-layout.allium`, "Inbox").

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use crate::keybindings::{first_key, KeyBinding, KeyNamespace};
use crate::list_cursor::ListCursor;
use crate::models::{EpicPaneAnswerRequest, EpicPaneItem};
use crate::palette::{FG, GREEN, MUTED, YELLOW};

/// The Decisions view's items, its cursor and the answer being made.
#[derive(Debug, Default)]
pub struct DecisionsSection {
    pub(crate) read_once: bool,
    pub(crate) items: Vec<EpicPaneItem>,
    pub(crate) cursor: usize,
    pub(crate) offset: usize,
    pub(crate) viewport_rows: usize,
    pub(crate) picked: Option<u32>,
    pub(crate) draft: String,
    pub(crate) writing: bool,
    /// The item whose answer went to the board and has no reply yet.
    pub(crate) sending: Option<i64>,
    /// `after_answer`: where the cursor goes when the board takes it.
    pub(crate) after_answer: Option<i64>,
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

    pub fn items(&self) -> &[EpicPaneItem] {
        &self.items
    }

    pub fn cursor(&self) -> usize {
        self.cursor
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
    pub fn waiting(&self) -> Option<&EpicPaneItem> {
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
            .is_some_and(|item| crate::models::option_at(&item.options, number).is_some());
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
    pub fn stop_writing(&mut self) {
        self.writing = false;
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
        self.after_answer = self.next_after_answer();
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
            let target = self.after_answer.take();
            if let Some(row) = target.and_then(|id| self.items.iter().position(|i| i.id == id)) {
                self.cursor = row;
            }
        }
    }

    /// `next_after_answer` of the selected item.
    fn next_after_answer(&self) -> Option<i64> {
        let at = self.cursor;
        let waits = |i: &&EpicPaneItem| i.answer.is_none();
        let after = self.items.get(at + 1..).unwrap_or_default();
        let before = self.items.get(..at).unwrap_or_default();
        after
            .iter()
            .find(waits)
            .or_else(|| before.iter().rev().find(waits))
            .or_else(|| after.first())
            .or_else(|| before.last())
            .map(|i| i.id)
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

/// The inbox already shows the selected item's number in its detail border.
pub(crate) enum ItemNumber {
    Inline,
    InBorder,
}

pub(crate) fn item_line(
    item: &EpicPaneItem,
    number: ItemNumber,
    width: usize,
    selected: bool,
) -> Line<'static> {
    let (marker, marker_style) = if item.answer.is_none() {
        (
            "!",
            Style::default().fg(YELLOW).add_modifier(Modifier::BOLD),
        )
    } else {
        ("✓", Style::default().fg(GREEN))
    };
    let who = match number {
        ItemNumber::Inline => format!("#{} {} ", item.id, item.who),
        ItemNumber::InBorder => format!("{} ", item.who),
    };
    let about = match item.answer.as_ref().and_then(|a| a.by_board.as_deref()) {
        Some(rule) => format!("{} · {rule}", item.about),
        None => item.about.clone(),
    };
    let about = crate::text::truncate(&about, width.saturating_sub(2 + who.chars().count()));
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

pub(crate) fn detail_lines(
    section: &DecisionsSection,
    item: &EpicPaneItem,
    number: ItemNumber,
) -> Vec<Line<'static>> {
    let bold = Style::default().add_modifier(Modifier::BOLD);
    let muted = Style::default().fg(MUTED);
    let heading = match number {
        ItemNumber::Inline => format!("#{} {}", item.id, item.about),
        ItemNumber::InBorder => item.about.clone(),
    };
    let mut lines = vec![Line::from(Span::styled(heading, bold))];
    if let Some(reason) = &item.passed_on {
        lines.push(Line::from(vec![
            Span::styled("Passed on: ", muted),
            Span::raw(reason.clone()),
        ]));
    }
    lines.push(Line::from(vec![
        Span::styled("Why: ", muted),
        Span::raw(item.tried.clone()),
    ]));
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
pub(crate) fn answer_lines(
    section: &DecisionsSection,
    item: &EpicPaneItem,
    width: usize,
) -> Vec<Line<'static>> {
    let muted = Style::default().fg(MUTED);
    match &item.answer {
        Some(answer) => vec![
            Line::from(vec![
                Span::styled(
                    match &answer.by_board {
                        Some(rule) => format!("Answered by the board orchestrator under {rule}: "),
                        None if answer.in_board_chat => {
                            "Answered by you in the board orchestrator's chat: ".to_string()
                        }
                        None => "Answered: ".to_string(),
                    },
                    muted,
                ),
                Span::raw(crate::models::answer_words(
                    &item.options,
                    answer.option,
                    answer.text.as_deref(),
                )),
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

/// The keys that act on the selected item: `list` is the namespace that
/// picks and starts typing, `answer` the one typing an answer.
pub(crate) fn keys_line(
    table: &'static [KeyBinding],
    list: KeyNamespace,
    answer: KeyNamespace,
    section: &DecisionsSection,
) -> String {
    let Some(item) = section.waiting() else {
        return String::new();
    };
    if section.writing {
        return format!(
            "{} send · {} stop typing",
            first_key(table, answer, "send_answer"),
            first_key(table, answer, "stop_writing")
        );
    }
    let mut parts = Vec::new();
    if let Some(last) = item.options.len().checked_sub(1) {
        let first = first_key(table, list, "pick_option_1");
        let last = first_key(table, list, &format!("pick_option_{}", last + 1));
        parts.push(if first == last {
            format!("{first} pick")
        } else {
            format!("{first}-{last} pick")
        });
    }
    parts.push(format!("{} type", first_key(table, list, "write_answer")));
    parts.push(format!("{} send", first_key(table, list, "send_answer")));
    parts.join(" · ")
}
