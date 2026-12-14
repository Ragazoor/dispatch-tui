//! PR state (`pr-workflow.allium: ReportPrStatus`): the board posts what `gh` printed
//! and the module decides every task write (`pr-workflow.allium:
//! ReportPrStatus`, `ReportPrUnreadable`). Nothing here interprets the strings.

use crate::models::TaskId;
use crate::service::ServiceError;

use super::crud::TaskService;

impl TaskService {
    /// `ReportPrStatus`: `true` when the module accepted the report, `false`
    /// when it refused it (a string it does not know, or a caller that does
    /// not own the host).
    pub async fn report_pr_status(
        &self,
        task_id: TaskId,
        state: String,
        review_decision: String,
        activity: String,
    ) -> Result<bool, ServiceError> {
        Ok(self
            .db
            .report_pr_status(task_id, &state, &review_decision, &activity)
            .await?)
    }

    /// `ReportPrUnreadable`: the host gave up reading the task's PR.
    pub async fn report_pr_unreadable(
        &self,
        task_id: TaskId,
        reason: String,
    ) -> Result<bool, ServiceError> {
        Ok(self.db.report_pr_unreadable(task_id, &reason).await?)
    }
}
