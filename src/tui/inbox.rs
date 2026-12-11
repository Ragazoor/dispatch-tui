//! The inbox lens: this machine's open waiting items and the operator's
//! answer to the selected one (`board-layout.allium`, "Inbox";
//! `board-orchestrator.allium: InboxLens`).

use crate::decisions::DecisionsSection;
use crate::models::EpicId;
use crate::models::EpicPaneItem;

use super::commands::EpicCommand;
use super::input::key_event;
use super::types::*;
use super::App;

/// The inbox's items, its cursor and the answer being made. The answer's
/// rules are the Decisions view's, so the two share [`DecisionsSection`].
#[derive(Debug, Default)]
pub(in crate::tui) struct InboxState {
    pub(in crate::tui) section: DecisionsSection,
    /// For each listed item, in order, the epic whose group holds it;
    /// `None` for the board orchestrator's own items.
    pub(in crate::tui) groups: Vec<Option<EpicId>>,
}

impl App {
    /// Re-read the inbox from the board's open items. The cursor follows its
    /// item, else keeps its index, clamped.
    pub(in crate::tui) fn refresh_inbox(&mut self) {
        let host = self.local_host_id.as_deref().unwrap_or_default();
        let mut items = Vec::new();
        let mut groups = Vec::new();
        for group in crate::models::inbox_groups(&self.board.orchestration.open_items, host) {
            for item in group.items {
                items.push(EpicPaneItem::from_waiting_item(item, &self.board.tasks));
                groups.push(group.epic);
            }
        }
        self.inbox.groups = groups;
        self.inbox.section.adopt(items);
    }

    /// `JumpToInbox`: the inbox lens, on the main board.
    pub(in crate::tui) fn handle_jump_to_inbox(&mut self) -> Vec<Command> {
        if matches!(self.board.view_mode, ViewMode::TaskDetail { .. }) {
            return vec![];
        }
        self.handle_exit_all_epics();
        self.filter.lens = Lens::Inbox;
        self.refresh_inbox();
        self.after_filter_change()
    }

    /// A board.inbox row's action.
    pub(in crate::tui) fn run_inbox(&mut self, action: &'static str, label: &str) -> Vec<Command> {
        let section = &mut self.inbox.section;
        let before = section.selected().map(|item| item.id);
        let acted = match action {
            "navigate_row_down" => {
                section.down();
                true
            }
            "navigate_row_up" => {
                section.up();
                true
            }
            "navigate_row_first" => {
                section.top();
                true
            }
            "navigate_row_last" => {
                section.bottom();
                true
            }
            "write_answer" => section.start_writing(),
            "send_answer" => return self.send_inbox_answer(action, label),
            _ => match action.strip_prefix("pick_option_").map(str::parse::<u32>) {
                Some(Ok(n)) => section.pick(n),
                Some(Err(_)) | None => false,
            },
        };
        self.inbox.section.moved_from(before);
        self.dirty = true;
        if acted {
            vec![key_event(action, label)]
        } else {
            vec![]
        }
    }

    /// A board.inbox_answer row's action.
    pub(in crate::tui) fn run_inbox_answer(
        &mut self,
        action: &'static str,
        label: &str,
    ) -> Vec<Command> {
        self.dirty = true;
        match action {
            "send_answer" => self.send_inbox_answer(action, label),
            "stop_writing" => {
                self.inbox.section.stop_writing();
                vec![key_event(action, label)]
            }
            _ => vec![],
        }
    }

    /// A character typed into the answer: data, not an action.
    pub(in crate::tui) fn inbox_type(&mut self, c: char) -> Vec<Command> {
        self.inbox.section.type_char(c);
        self.dirty = true;
        vec![]
    }

    /// `SendInboxAnswer`: the operator's answer to the selected item.
    fn send_inbox_answer(&mut self, action: &'static str, label: &str) -> Vec<Command> {
        match self.inbox.section.send() {
            Ok(Some(request)) => vec![
                Command::Epic(EpicCommand::AnswerItem {
                    item: request.item_id,
                    option: request.option,
                    text: request.text,
                }),
                key_event(action, label),
            ],
            Ok(None) => vec![],
            // The press took effect: it says what an answer needs.
            Err(why) => {
                self.status.set(format!("Not sent: {why}"));
                vec![key_event(action, label)]
            }
        }
    }

    /// The store's reply to an inbox answer. A refusal keeps the answer so
    /// it can be sent again.
    pub(in crate::tui) fn handle_inbox_answered(
        &mut self,
        item: i64,
        error: Option<String>,
    ) -> Vec<Command> {
        self.inbox.section.replied(item, error.is_none());
        self.dirty = true;
        match error {
            None => vec![],
            Some(e) => self.update(Message::System(crate::tui::messages::SystemMessage::Error(
                format!("Could not answer item #{item}: {e}"),
            ))),
        }
    }
}
