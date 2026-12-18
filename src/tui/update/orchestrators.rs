//! The orchestrator on the board: its keys, the ready mark and its
//! notifications (`orchestrators.allium: OrchestratorInEpicView`,
//! `OrchestratorNotifications`).

use crate::models::{descendant_epic_ids, EpicId, OrchestrationBoard, TaskId, TaskStatus};

use super::super::commands::{EpicCommand, SystemCommand};
use super::super::types::*;
use super::super::App;
use super::selection::batch_outcome;

/// Where the orchestrator key works, said when it is pressed anywhere else.
pub(in crate::tui) const OPEN_ORCHESTRATOR_NOWHERE: &str =
    "The orchestrator key works in an epic view or on a task of an orchestrated epic";

impl App {
    /// The board reload's orchestrators. An item that opened since the last
    /// reload notifies on the board, once (`EachItemNotifiesOnce`);
    /// the first reload's open items are the baseline.
    pub(in crate::tui) fn handle_orchestration_refreshed(
        &mut self,
        board: OrchestrationBoard,
    ) -> Vec<Command> {
        let mut cmds = Vec::new();
        match &mut self.board.items_seen {
            None => {
                self.board.items_seen = Some(
                    board
                        .open_items
                        .iter()
                        .filter(|i| i.notified_at.is_some())
                        .map(|i| i.id)
                        .collect(),
                );
            }
            Some(seen) => {
                let new: Vec<_> = board
                    .open_items
                    .iter()
                    .filter(|i| i.notified_at.is_some() && seen.insert(i.id))
                    .cloned()
                    .collect();
                if self.notifications_enabled {
                    for item in new {
                        let (who, about) = match (item.epic_id, item.task_id) {
                            (None, _) => ("The board orchestrator".to_string(), item.about),
                            (Some(epic), Some(task)) => (
                                self.board.epic_label(epic),
                                format!("{}: {}", self.board.task_label(task), item.about),
                            ),
                            (Some(epic), None) => (
                                self.board.epic_label(epic),
                                format!("the epic: {}", item.about),
                            ),
                        };
                        cmds.push(Command::System(SystemCommand::SendNotification {
                            title: format!("{who} waits for you"),
                            body: about,
                            urgent: true,
                        }));
                    }
                }
            }
        }
        if board != self.board.orchestration {
            self.board.orchestration = board;
            self.dirty = true;
            // The orchestrator view's cards move with these rows.
            self.sync_board_selection();
        }
        cmds
    }

    /// `NotifyEpicFinished`: an epic's orchestrator ended on a done epic.
    pub(in crate::tui) fn handle_epic_finished(&mut self, epic: EpicId) -> Vec<Command> {
        if !self.notifications_enabled {
            return vec![];
        }
        vec![Command::System(SystemCommand::SendNotification {
            title: self.board.epic_label(epic),
            body: "The epic is finished".to_string(),
            urgent: false,
        })]
    }

    /// `covering(epic)`, the epic whose switch covers `epic`.
    pub(in crate::tui) fn covering_epic(&self, epic: Option<EpicId>) -> Option<EpicId> {
        self.board
            .orchestration
            .covering(epic, &self.board.epics)
            .map(|o| o.epic_id)
    }

    /// The ready key (`ReadyShowsOnTheCard`): set or clear the operator's
    /// mark on the backlog task under the cursor. The board flips its copy
    /// at once and the store write follows.
    pub(in crate::tui) fn handle_toggle_ready(&mut self) -> Vec<Command> {
        if self.select.has_selection() {
            return self.handle_batch_toggle_ready();
        }
        let Some(task) = self.selected_task() else {
            return vec![];
        };
        let (id, status) = (task.id, task.status);
        if status != TaskStatus::Backlog {
            self.status
                .set("Only a backlog task can be marked ready".to_string());
            return vec![];
        }
        let marks = &mut self.board.orchestration.ready_marks;
        let ready = !marks.iter().any(|m| m.task_id == id);
        if ready {
            marks.push(crate::models::ReadyMark::by_operator(
                id,
                chrono::Utc::now(),
            ));
        } else {
            marks.retain(|m| m.task_id != id);
        }
        self.dirty = true;
        vec![Command::Epic(EpicCommand::SetReady { task: id, ready })]
    }

    /// `tasks.allium: BatchToggleReady`: the ready key on a multi-selection.
    fn handle_batch_toggle_ready(&mut self) -> Vec<Command> {
        let (eligible, skipped) = self.selected_tasks_where(|t| t.status == TaskStatus::Backlog);
        if eligible.is_empty() {
            self.status
                .set("Only a backlog task can be marked ready".to_string());
            return vec![];
        }
        let marks = &mut self.board.orchestration.ready_marks;
        let marked: std::collections::HashSet<TaskId> = marks.iter().map(|m| m.task_id).collect();
        let ready = !eligible.iter().all(|id| marked.contains(id));
        let changed: Vec<TaskId> = eligible
            .iter()
            .copied()
            .filter(|id| marked.contains(id) != ready)
            .collect();
        if ready {
            let now = chrono::Utc::now();
            marks.extend(
                changed
                    .iter()
                    .map(|&id| crate::models::ReadyMark::by_operator(id, now)),
            );
        } else {
            let cleared: std::collections::HashSet<TaskId> = changed.iter().copied().collect();
            marks.retain(|m| !cleared.contains(&m.task_id));
        }
        let cmds = changed
            .into_iter()
            .map(|task| Command::Epic(EpicCommand::SetReady { task, ready }))
            .collect();
        let verb = if ready {
            "Marked ready"
        } else {
            "Cleared the ready mark on"
        };
        self.status.set(batch_outcome(
            verb,
            eligible.len(),
            skipped,
            "not in Backlog",
        ));
        self.select.clear();
        self.dirty = true;
        cmds
    }

    /// The board orchestrator key: the runner starts it when it rests and
    /// switches to its window (`OperatorOpensTheBoardOrchestrator`).
    pub(in crate::tui) fn handle_open_board_orchestrator(
        &mut self,
        target: OrchestratorTarget,
    ) -> Vec<Command> {
        self.status
            .set("Opening the board orchestrator\u{2026}".to_string());
        vec![Command::Epic(EpicCommand::OpenBoardOrchestrator(target))]
    }

    /// `ToggleOrchestrator` acts on the epic itself, even when another
    /// epic covers it. Capture both the target and direction before asking.
    pub(in crate::tui) fn handle_toggle_orchestrator(&mut self) -> Vec<Command> {
        let target = match self.selected_column_item() {
            Some(ColumnItem::Epic(e) | ColumnItem::Orchestrator(e)) => Some(e.id),
            _ => self.current_epic_id(),
        };
        let Some(epic) = target else {
            self.status.set("No epic selected".to_string());
            return vec![];
        };
        if self.board.orchestration.orchestration_of(epic).is_some() {
            self.input.mode = InputMode::ConfirmStopOrchestrator(epic);
            self.status.set(self.stop_orchestrator_prompt(epic));
        } else {
            self.ask_to_start_orchestrator(epic);
        }
        vec![]
    }

    fn ask_to_start_orchestrator(&mut self, epic: EpicId) {
        self.input.mode = InputMode::ConfirmStartOrchestrator(epic);
        self.status.set(start_orchestrator_prompt(self.key_table));
    }

    pub(in crate::tui) fn stop_orchestrator_prompt(&self, epic: EpicId) -> String {
        let keys = crate::keybindings::yes_no_hint(
            self.key_table,
            crate::keybindings::KeyNamespace::BoardConfirmStopOrchestrator,
        );
        // Keep the keys visible even when the epic title fills the bar.
        format!("Stop orchestrator? {keys}  {}", self.board.epic_label(epic))
    }

    pub(in crate::tui) fn handle_open_epic_decisions(&mut self) -> Vec<Command> {
        let epic = self
            .selected_epic_id()
            .or_else(|| self.selected_orchestrator_epic_id());
        let Some(target) = self.covering_epic(epic) else {
            self.status
                .set("No orchestrator covers this epic".to_owned());
            return vec![];
        };
        vec![Command::Epic(EpicCommand::OpenOrchestrator(
            target,
            OrchestratorTarget::Decisions,
        ))]
    }

    /// The orchestrator key (`OrchestratorKey`).
    pub(in crate::tui) fn handle_open_orchestrator(&mut self) -> Vec<Command> {
        let from_task = self.selected_orchestrator_epic_id().or_else(|| {
            self.selected_task()
                .and_then(|t| self.covering_epic(t.epic_id))
        });
        let target = match (from_task, self.current_epic_id()) {
            (Some(epic), _) => epic,
            (None, None) => {
                self.status.set(OPEN_ORCHESTRATOR_NOWHERE.to_string());
                return vec![];
            }
            (None, Some(view)) => match self.covering_epic(Some(view)) {
                Some(epic) => epic,
                None => match self.orchestrated_below(view).as_slice() {
                    [] => {
                        self.ask_to_start_orchestrator(view);
                        return vec![];
                    }
                    [one] => *one,
                    several => {
                        let names: Vec<String> =
                            several.iter().map(|e| self.board.epic_label(*e)).collect();
                        self.status.set(format!(
                            "Epics below have orchestrators of their own: {}. Open one from its epic",
                            names.join(", ")
                        ));
                        return vec![];
                    }
                },
            },
        };
        let title = self.board.epic_label(target);
        self.status
            .set(format!("Opening the orchestrator of {title}\u{2026}"));
        vec![Command::Epic(EpicCommand::OpenOrchestrator(
            target,
            OrchestratorTarget::Window,
        ))]
    }

    /// The switched-on epics strictly below `epic`, by id.
    fn orchestrated_below(&self, epic: EpicId) -> Vec<EpicId> {
        let mut ids = descendant_epic_ids(epic, &self.board.epics);
        ids.remove(&epic);
        let mut below: Vec<EpicId> = self
            .board
            .orchestration
            .orchestrations
            .iter()
            .map(|o| o.epic_id)
            .filter(|e| ids.contains(e))
            .collect();
        below.sort_unstable();
        below
    }

    /// y / anything else on "Start an orchestrator for this epic?".
    pub(in crate::tui) fn handle_key_confirm_start_orchestrator(
        &mut self,
        label: &str,
        yes: bool,
        epic: EpicId,
    ) -> Vec<Command> {
        self.confirm_dialog(label, yes, "confirm_start_orchestrator", |_| {
            vec![Command::Epic(EpicCommand::SwitchOrchestratorOn(epic))]
        })
    }

    pub(in crate::tui) fn handle_key_confirm_stop_orchestrator(
        &mut self,
        label: &str,
        yes: bool,
        epic: EpicId,
    ) -> Vec<Command> {
        self.confirm_dialog(label, yes, "confirm_stop_orchestrator", |_| {
            vec![Command::Epic(EpicCommand::SwitchOrchestratorOff(epic))]
        })
    }
}

/// "Start an orchestrator for this epic? [y/n]".
pub(in crate::tui) fn start_orchestrator_prompt(
    table: &'static [crate::keybindings::KeyBinding],
) -> String {
    let keys = crate::keybindings::yes_no_hint(
        table,
        crate::keybindings::KeyNamespace::BoardConfirmStartOrchestrator,
    );
    format!("Start an orchestrator for this epic? {keys}")
}
