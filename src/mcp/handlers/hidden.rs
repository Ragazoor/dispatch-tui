//! This machine's epic hide-list as the MCP reads mark it
//! (`mcp-task-tools.allium: ListTasksViaMcp`, "Hidden work is marked").

use std::collections::HashSet;

use crate::mcp::McpState;
use crate::models::{Epic, EpicId, Task};

/// The board's saved epic hide-list, with the epics it is read against.
pub(super) struct HiddenHere {
    listed: HashSet<EpicId>,
    closure: HashSet<EpicId>,
    epics: Vec<Epic>,
}

impl HiddenHere {
    pub(super) async fn load(state: &McpState) -> Self {
        let filter = crate::store::load_saved_board_filter(state.db.as_ref()).await;
        let epics = if filter.hidden_epics.is_empty() {
            Vec::new()
        } else {
            state.db.list_epics().await
        };
        let closure = crate::models::hidden_epic_closure(&filter.hidden_epics, &epics);
        Self {
            listed: filter.hidden_epics,
            closure,
            epics,
        }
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

    /// GetTaskViaMcp's [Hidden] line, with its leading newline, or nothing.
    pub(super) fn task_line(&self, task: &Task) -> String {
        match task.epic_id.and_then(|e| self.hides_epic(e)) {
            Some((id, title)) => format!(
                "\nHidden: yes — epic {} ({title}) is hidden on this machine's board; leave this task alone unless the operator asks",
                id.0
            ),
            None => String::new(),
        }
    }

    /// GetEpicViaMcp's Hidden line, with its leading newline, or nothing.
    pub(super) fn epic_line(&self, epic: EpicId) -> String {
        match self.hides_epic(epic) {
            Some((id, title)) => format!(
                "\nHidden: yes — epic {} ({title}) is hidden on this machine's board; leave its work alone unless the operator asks",
                id.0
            ),
            None => String::new(),
        }
    }

    /// The warning a start or resume of hidden work carries
    /// (DispatchTaskViaMcp, ResumeTaskViaMcp), with its leading newline.
    pub(super) fn start_warning(&self, task: &Task, task_ref: &str) -> String {
        match task.epic_id.and_then(|e| self.hides_epic(e)) {
            Some((id, title)) => format!(
                "\nWarning: {task_ref} is in epic {} ({title}), which the operator hid on this board; start hidden work only when the operator asks.",
                id.0
            ),
            None => String::new(),
        }
    }
}
