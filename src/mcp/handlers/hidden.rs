//! This machine's epic hide-list as the MCP reads mark it
//! (`mcp-task-tools.allium: ListTasksViaMcp`, "Hidden work is marked").

use std::collections::HashSet;

use crate::mcp::McpState;
use crate::models::{Epic, EpicId, Task, UnreadableHideList};

/// What an operator does about an unreadable hide-list.
const REPAIR: &str = "open and close [f] on the board to save a new one";

/// The board's saved epic hide-list, with the epics it is read against.
pub(super) struct HiddenHere {
    listed: HashSet<EpicId>,
    closure: HashSet<EpicId>,
    epics: Vec<Epic>,
    unreadable: Option<UnreadableHideList>,
}

impl HiddenHere {
    pub(super) async fn load(state: &McpState) -> Self {
        let filter = crate::store::load_saved_board_filter(state.db.as_ref()).await;
        let (listed, unreadable) = match filter.hidden_epics {
            Ok(listed) => (listed, None),
            Err(unreadable) => (HashSet::new(), Some(unreadable)),
        };
        let epics = if listed.is_empty() {
            Vec::new()
        } else {
            state.db.list_epics().await
        };
        let closure = crate::models::hidden_epic_closure(&listed, &epics);
        Self {
            listed,
            closure,
            epics,
            unreadable,
        }
    }

    /// Why no start may be taken: without the list nobody can tell hidden
    /// work from the rest.
    pub(super) fn start_refusal(&self) -> Option<String> {
        let unreadable = self.unreadable.as_ref()?;
        Some(format!(
            "{unreadable}, so no agent starts on this machine; {REPAIR}"
        ))
    }

    /// The last line of a list that marks hidden work, or nothing.
    pub(super) fn list_note(&self) -> Option<String> {
        let unreadable = self.unreadable.as_ref()?;
        Some(format!("Hidden marks unknown: {unreadable}; {REPAIR}"))
    }

    fn unknown_line(&self) -> Option<String> {
        let unreadable = self.unreadable.as_ref()?;
        Some(format!("\nHidden: unknown — {unreadable}; {REPAIR}"))
    }

    pub(super) fn task_is_hidden(&self, task: &Task) -> bool {
        crate::models::task_hidden_by_epics(&self.closure, task)
    }

    pub(super) fn epic_is_hidden(&self, epic: EpicId) -> bool {
        self.closure.contains(&epic)
    }

    /// The listed epic that hides `epic`, with its title.
    pub(super) fn hides_epic(&self, epic: EpicId) -> Option<(EpicId, &str)> {
        let id = crate::models::hiding_epic(&self.listed, &self.epics, epic)?;
        let title = self
            .epics
            .iter()
            .find(|e| e.id == id)
            .map_or("", |e| e.title.as_str());
        Some((id, title))
    }

    /// "epic N (title)", naming the listed epic that hides `epic`.
    fn hider(&self, epic: Option<EpicId>) -> Option<String> {
        let (id, title) = self.hides_epic(epic?)?;
        Some(format!("epic {} ({title})", id.0))
    }

    /// GetTaskViaMcp's Hidden line, with its leading newline, or nothing.
    pub(super) fn task_line(&self, task: &Task) -> String {
        if task.epic_id.is_none() {
            return String::new();
        }
        if let Some(line) = self.unknown_line() {
            return line;
        }
        self.hider(task.epic_id).map_or_else(String::new, |hider| format!(
            "\nHidden: yes — {hider} is hidden on this machine's board; leave this task alone unless the operator asks"
        ))
    }

    /// GetEpicViaMcp's Hidden line, with its leading newline, or nothing.
    pub(super) fn epic_line(&self, epic: EpicId) -> String {
        if let Some(line) = self.unknown_line() {
            return line;
        }
        self.hider(Some(epic)).map_or_else(String::new, |hider| format!(
            "\nHidden: yes — {hider} is hidden on this machine's board; leave its work alone unless the operator asks"
        ))
    }

    /// The warning a start or resume of hidden work carries
    /// (DispatchTaskViaMcp, ResumeTaskViaMcp), with its leading newline.
    pub(super) fn start_warning(&self, task: &Task, task_ref: &str) -> String {
        self.hider(task.epic_id).map_or_else(String::new, |hider| format!(
            "\nWarning: {task_ref} is in {hider}, which the operator hid on this board; start hidden work only when the operator asks."
        ))
    }
}
