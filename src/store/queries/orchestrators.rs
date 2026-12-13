//! `core.allium: Orchestrator` over the shared store.

use anyhow::Result;

use crate::models::{
    BoardLogEntry, BoardOrchestrator, EpicId, EpicNote, Orchestrator, OrchestratorLogEntry, TaskId,
    WaitingItem,
};

use super::super::Store;
use super::decoded;

/// The one id an applied create read back.
fn one_id(ids: &[i64], what: &str) -> Result<i64> {
    match ids {
        [id] => Ok(*id),
        _ => anyhow::bail!(
            "the shared store wrote the {what} but it is not in this board's subscription"
        ),
    }
}

fn by_epic(
    log: Vec<OrchestratorLogEntry>,
) -> std::collections::BTreeMap<EpicId, Vec<OrchestratorLogEntry>> {
    let mut out: std::collections::BTreeMap<EpicId, Vec<_>> = std::collections::BTreeMap::new();
    for entry in log {
        out.entry(entry.epic_id).or_default().push(entry);
    }
    out
}

impl Store {
    /// The log entries this board holds that `keep` keeps, oldest first.
    fn log_where(
        &self,
        keep: impl Fn(&crate::spacetime::bindings::OrchestratorLogEntry) -> bool,
    ) -> Vec<OrchestratorLogEntry> {
        let rows = self.rows.orchestrator_log();
        decoded(
            rows.into_iter().filter(|e| keep(e)).collect(),
            crate::sync::decode::orchestrator_log_entry,
        )
    }
}

#[async_trait::async_trait]
impl super::super::OrchestratorStore for Store {
    async fn list_orchestrators(&self) -> Vec<Orchestrator> {
        #[expect(
            clippy::disallowed_methods,
            reason = "BulkReadSkipsUndecodableRow: the row is left out here and listed by SharedRows::unreadable_rows"
        )]
        self.rows
            .orchestrators()
            .iter()
            .filter_map(|row| crate::sync::decode::orchestrator(row).ok())
            .collect()
    }

    async fn orchestrator_tick_reads(&self) -> crate::store::OrchestratorTickReads {
        use crate::store::{OrchestratorTickInputs, OrchestratorTickReads};
        let Some(rows) = self.rows.orchestrator_tick(
            &crate::models::ORCHESTRATOR_TICK_KINDS,
            crate::models::HIDDEN_EPICS_KEY,
            &self.host,
        ) else {
            return OrchestratorTickReads::Incomplete;
        };
        if !rows.unreadable.is_empty() {
            return OrchestratorTickReads::Held(rows.unreadable);
        }
        OrchestratorTickReads::Ready(Box::new(OrchestratorTickInputs {
            orchestrations: decoded(rows.orchestrations, crate::sync::decode::epic_orchestration),
            orchestrators: decoded(rows.orchestrators, crate::sync::decode::orchestrator),
            epics: rows.epics,
            tasks: rows.tasks_with_epic,
            hidden_epics: rows.setting,
            items: decoded(rows.waiting_items, crate::sync::decode::waiting_item),
            ready: rows.ready_task_ids.into_iter().collect(),
            changes: decoded(rows.task_changes, crate::sync::decode::task_change),
            log: by_epic(decoded(
                rows.orchestrator_log,
                crate::sync::decode::orchestrator_log_entry,
            )),
            requests: rows.dispatch_requests,
            board_orchestrator: decoded(
                rows.board_orchestrator.into_iter().collect(),
                crate::sync::decode::board_orchestrator,
            )
            .pop(),
        }))
    }

    async fn orchestrator_names(&self) -> Vec<(String, EpicId)> {
        self.rows
            .orchestrators()
            .into_iter()
            .map(|row| (row.name, EpicId(row.epic_id)))
            .collect()
    }

    async fn orchestrator_named(&self, name: &str) -> Result<Option<Orchestrator>> {
        let Some(row) = self.rows.find_orchestrator(name)? else {
            return Ok(None);
        };
        crate::sync::decode::orchestrator(&row)
            .map(Some)
            .map_err(|e| super::unreadable("orchestrator", name, &e))
    }

    async fn ensure_orchestrator(&self, epic: EpicId, host: &str) -> Result<()> {
        self.caller
            .ensure_orchestrator(epic, host.to_string())
            .await?
            .applied()
    }

    async fn start_orchestrator_session(&self, id: i64, host: &str, resumed: bool) -> Result<()> {
        self.caller
            .start_orchestrator_session(id, host.to_string(), resumed)
            .await?
            .applied()
    }

    async fn board_orchestrator_here(&self) -> Result<Option<BoardOrchestrator>> {
        let Some(row) = self
            .rows
            .board_orchestrators()
            .into_iter()
            .find(|b| b.host == self.host)
        else {
            return Ok(None);
        };
        crate::sync::decode::board_orchestrator(&row)
            .map(Some)
            .map_err(|e| super::unreadable("board orchestrator", &self.host, &e))
    }

    async fn board_orchestrator_named(&self, name: &str) -> Result<Option<BoardOrchestrator>> {
        let Some(row) = self
            .rows
            .board_orchestrators()
            .into_iter()
            .find(|b| b.name == name)
        else {
            return Ok(None);
        };
        crate::sync::decode::board_orchestrator(&row)
            .map(Some)
            .map_err(|e| super::unreadable("board orchestrator", name, &e))
    }

    async fn board_log_here(&self) -> Vec<BoardLogEntry> {
        decoded(
            self.rows
                .board_log()
                .into_iter()
                .filter(|e| e.host == self.host)
                .collect(),
            crate::sync::decode::board_log_entry,
        )
    }

    async fn ensure_board_orchestrator(&self) -> Result<()> {
        self.caller
            .ensure_board_orchestrator(self.host.clone())
            .await?
            .applied()
    }

    async fn start_board_orchestrator_session(&self, resumed: bool) -> Result<()> {
        self.caller
            .start_board_orchestrator_session(self.host.clone(), resumed)
            .await?
            .applied()
    }

    async fn end_board_orchestrator_session(&self, died: bool) -> Result<()> {
        self.caller
            .end_board_orchestrator_session(self.host.clone(), died)
            .await?
            .applied()
    }

    async fn open_board_orchestrator(&self) -> Result<()> {
        self.caller
            .open_board_orchestrator(self.host.clone())
            .await?
            .applied()
    }

    async fn board_orchestrator_turn_completed(&self, name: &str) -> Result<()> {
        self.caller
            .board_orchestrator_turn_completed(name.to_string())
            .await?
            .applied()
    }

    async fn raise_board_orchestrator_down_item(&self) -> Result<()> {
        self.caller
            .raise_board_orchestrator_down_item(self.host.clone())
            .await?
            .applied()
    }

    async fn board_switch_orchestrator_on(
        &self,
        epic: EpicId,
        reason: &str,
        limit_full: bool,
    ) -> Result<()> {
        self.caller
            .board_switch_orchestrator_on(epic.0, self.host.clone(), reason.to_string(), limit_full)
            .await?
            .applied()
    }

    async fn board_switch_orchestrator_off(
        &self,
        epic: EpicId,
        restructure: bool,
        reason: &str,
    ) -> Result<()> {
        self.caller
            .board_switch_orchestrator_off(
                epic.0,
                self.host.clone(),
                restructure,
                reason.to_string(),
            )
            .await?
            .applied()
    }

    async fn board_restart_orchestrator(&self, id: i64) -> Result<()> {
        self.caller
            .board_restart_orchestrator(id, self.host.clone())
            .await?
            .applied()
    }

    async fn board_resolve_down_item(&self, id: i64) -> Result<()> {
        self.caller
            .board_resolve_down_item(id, self.host.clone())
            .await?
            .applied()
    }

    async fn orchestrator_log_of_epic(&self, epic: EpicId) -> Vec<OrchestratorLogEntry> {
        self.log_where(|e| e.epic_id == epic.0 && e.host == self.host)
    }

    async fn orchestrator_log_of_epic_on_every_machine(
        &self,
        epic: EpicId,
    ) -> Vec<OrchestratorLogEntry> {
        self.log_where(|e| e.epic_id == epic.0)
    }

    async fn orchestrator_log_of_task(&self, task: TaskId) -> Vec<OrchestratorLogEntry> {
        self.log_where(|e| e.task_id == task.0 && e.host == self.host)
    }

    async fn task_changes_of(&self, tasks: &[TaskId]) -> Vec<crate::models::TaskChange> {
        let ids = tasks.iter().map(|t| t.0).collect();
        decoded(
            self.rows.task_changes_of(&ids),
            crate::sync::decode::task_change,
        )
    }

    async fn list_epic_notes(&self) -> Vec<EpicNote> {
        let mine = self
            .rows
            .epic_notes()
            .into_iter()
            .filter(|n| n.host == self.host)
            .collect();
        decoded(mine, crate::sync::decode::epic_note)
    }

    async fn list_waiting_items(&self) -> Vec<WaitingItem> {
        let mine = self
            .rows
            .waiting_items()
            .into_iter()
            .filter(|i| i.host == self.host)
            .collect();
        decoded(mine, crate::sync::decode::waiting_item)
    }

    async fn record_orchestrator_answer(
        &self,
        name: &str,
        task: TaskId,
        question: &str,
        answer: &str,
        reason: &str,
    ) -> Result<()> {
        self.caller
            .record_orchestrator_answer(
                name.to_string(),
                task,
                question.to_string(),
                answer.to_string(),
                reason.to_string(),
            )
            .await?
            .applied()
    }

    async fn record_orchestrator_trouble(
        &self,
        name: &str,
        task: TaskId,
        trouble: &str,
        text: &str,
    ) -> Result<()> {
        self.caller
            .record_orchestrator_trouble(
                name.to_string(),
                task,
                trouble.to_string(),
                text.to_string(),
            )
            .await?
            .applied()
    }

    async fn record_orchestrator_summary(&self, name: &str, text: &str) -> Result<()> {
        self.caller
            .record_orchestrator_summary(name.to_string(), text.to_string())
            .await?
            .applied()
    }

    async fn raise_waiting_item(
        &self,
        name: &str,
        task: Option<TaskId>,
        about: &str,
        tried: &str,
        options: &[crate::models::ItemOption],
    ) -> Result<i64> {
        let ids = self
            .caller
            .raise_waiting_item(
                name.to_string(),
                task.map_or(0, |t| t.0),
                about.to_string(),
                tried.to_string(),
                options.to_vec(),
            )
            .await?
            .into_result()?;
        one_id(&ids, "waiting item")
    }

    async fn raise_orchestrator_down_item(&self, id: i64, host: &str) -> Result<()> {
        self.caller
            .raise_orchestrator_down_item(id, host.to_string())
            .await?
            .applied()
    }

    async fn answer_waiting_item(
        &self,
        id: i64,
        option: Option<u32>,
        text: Option<&str>,
    ) -> Result<()> {
        self.answer_waiting_item_as(id, option, text, crate::models::AnsweredBy::Operator, None)
            .await
    }

    async fn resolve_waiting_item(&self, id: i64) -> Result<()> {
        self.caller.resolve_waiting_item(id).await?.applied()
    }

    async fn answer_waiting_item_as(
        &self,
        id: i64,
        option: Option<u32>,
        text: Option<&str>,
        by: crate::models::AnsweredBy,
        rule: Option<&str>,
    ) -> Result<()> {
        // The reducer reads option 0 as no option, so the store refuses it
        // here in the module's words.
        if option == Some(0) {
            if let Some(item) = self
                .list_waiting_items()
                .await
                .into_iter()
                .find(|i| i.id == id)
            {
                anyhow::bail!(
                    "waiting item {id} has {} options; there is no option 0",
                    item.options.len()
                );
            }
        }
        let host = match by {
            crate::models::AnsweredBy::Operator => String::new(),
            _ => self.host.clone(),
        };
        self.caller
            .answer_waiting_item(
                id,
                option.map_or(0, i64::from),
                text.unwrap_or_default().to_string(),
                by.as_str().to_string(),
                rule.unwrap_or_default().to_string(),
                host,
            )
            .await?
            .applied()
    }

    async fn pass_on_waiting_item(&self, id: i64, reason: &str) -> Result<()> {
        self.caller
            .pass_on_waiting_item(id, self.host.clone(), reason.to_string())
            .await?
            .applied()
    }

    async fn raise_board_orchestrator_item(
        &self,
        about: &str,
        tried: &str,
        options: &[crate::models::ItemOption],
    ) -> Result<i64> {
        let ids = self
            .caller
            .raise_board_orchestrator_item(
                self.host.clone(),
                about.to_string(),
                tried.to_string(),
                options.to_vec(),
            )
            .await?
            .into_result()?;
        one_id(&ids, "waiting item")
    }

    async fn board_orchestrator_resolve_item(&self, id: i64) -> Result<()> {
        self.caller
            .board_orchestrator_resolve_item(id, self.host.clone())
            .await?
            .applied()
    }

    async fn triage_wait_ran_out(&self, id: i64) -> Result<()> {
        self.caller
            .triage_wait_ran_out(id, self.host.clone())
            .await?
            .applied()
    }

    async fn write_epic_note(&self, name: &str, text: &str) -> Result<i64> {
        let ids = self
            .caller
            .write_epic_note(name.to_string(), text.to_string())
            .await?
            .into_result()?;
        one_id(&ids, "epic note")
    }

    async fn change_epic_note(
        &self,
        name: &str,
        id: i64,
        text: Option<&str>,
        done: Option<bool>,
    ) -> Result<()> {
        self.caller
            .change_epic_note(name.to_string(), id, text.map(str::to_string), done)
            .await?
            .applied()
    }

    async fn remove_epic_note(&self, name: &str, id: i64) -> Result<()> {
        self.caller
            .remove_epic_note(name.to_string(), id)
            .await?
            .applied()
    }

    async fn end_orchestrator_session(&self, id: i64, host: &str, died: bool) -> Result<()> {
        self.caller
            .end_orchestrator_session(id, host.to_string(), died)
            .await?
            .applied()
    }

    async fn restart_orchestrator(&self, id: i64, host: &str) -> Result<()> {
        self.caller
            .restart_orchestrator(id, host.to_string())
            .await?
            .applied()
    }

    async fn orchestrator_turn_completed(&self, name: &str) -> Result<()> {
        self.caller
            .orchestrator_turn_completed(name.to_string())
            .await?
            .applied()
    }
}
