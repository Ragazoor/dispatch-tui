//! The board's orchestrator commands (`orchestrators.allium:
//! OrchestratorInEpicView`).

use crate::models::{EpicId, OrchestrationChange, ReadyMarker, TaskId};
use crate::service::UpdateEpicParams;
use crate::tui::messages::{EpicMessage, SystemMessage};
use crate::tui::{App, Message};

use super::TuiRuntime;

impl TuiRuntime {
    /// The ready key's write, as the operator.
    pub(super) async fn exec_set_ready(&self, app: &mut App, task: TaskId, ready: bool) {
        let result = if ready {
            self.task_svc
                .mark_task_ready(task, ReadyMarker::Operator, None)
                .await
        } else {
            self.task_svc
                .clear_ready_mark(task, &crate::models::ChangeActor::Operator)
                .await
        };
        if let Err(e) = result {
            app.update(Message::System(SystemMessage::Error(format!(
                "Could not change the ready mark: {e}"
            ))));
            // Puts back the board's own flip of the mark.
            drop(self.spawn_refresh_from_db());
        }
    }

    /// `OperatorAnswersInTheInbox`: the operator's answer, the same store
    /// write the Decisions view's makes.
    pub(super) async fn exec_answer_item(
        &self,
        app: &mut App,
        item: i64,
        option: Option<u32>,
        text: Option<&str>,
    ) {
        let error = self
            .database
            .answer_waiting_item(item, option, text)
            .await
            .err()
            .map(|e| format!("{e:#}"));
        app.update(Message::Epic(EpicMessage::InboxAnswered { item, error }));
        drop(self.spawn_refresh_from_db());
    }

    /// A confirmed start uses the defaults. A stop is the editor's
    /// switch-only save, leaving the epic's other fields untouched.
    pub(super) async fn exec_switch_orchestrator(&self, app: &mut App, epic: EpicId, on: bool) {
        let result = if on {
            self.epic_svc.switch_orchestrator_on(epic, None, None).await
        } else {
            self.epic_svc
                .edit_epic(
                    UpdateEpicParams::for_epic(epic),
                    None,
                    Some(OrchestrationChange::Off),
                )
                .await
        };
        let direction = if on { "on" } else { "off" };
        match result {
            Ok(()) => {
                app.update(Message::System(SystemMessage::StatusInfo(format!(
                    "Orchestrator switched {direction}"
                ))));
            }
            Err(e) => {
                app.update(Message::System(SystemMessage::Error(format!(
                    "Could not switch the orchestrator {direction}: {e}"
                ))));
            }
        }
        drop(self.spawn_refresh_from_db());
    }

    /// `OperatorOpensTheBoardOrchestrator`, then the session and its window
    /// now rather than at the runner's next check.
    pub(super) async fn exec_open_board_orchestrator(&self, app: &mut App) {
        if let Err(e) = self.database.open_board_orchestrator().await {
            app.update(Message::System(SystemMessage::Error(format!(
                "Could not open the board orchestrator: {e:#}"
            ))));
            return;
        }
        self.orchestrator_opener.open_board_after_start();
    }
}
