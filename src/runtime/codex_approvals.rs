//! Observe human approval waits after Codex routes the request
//! (agent-health.allium, CodexActivity).

use super::TuiRuntime;
use crate::codex_server::{self, CodexSession};
use crate::models::{message, Harness, SubStatus, Task, TaskId, TaskStatus};
use std::collections::HashMap;
use tokio::task::JoinHandle;

impl TuiRuntime {
    /// One outstanding read per task. A slow socket must neither block the
    /// board nor let an earlier answer overtake a later one.
    pub(super) fn poll_codex_approvals(
        &self,
        tasks: &[Task],
        pending: &mut HashMap<TaskId, JoinHandle<()>>,
    ) {
        pending.retain(|_, handle| !handle.is_finished());
        for task in tasks {
            let Some(session) = task.dispatch_session_id else {
                continue;
            };
            if task.status != TaskStatus::Running
                || task.tmux_window.is_none()
                || matches!(task.sub_status, SubStatus::Crashed | SubStatus::Conflict)
                || pending.contains_key(&task.id)
            {
                continue;
            }
            let id = task.id;
            let launch = task.window_launch;
            let previous = task.waiting_on_approval;
            let expect_codex = previous || task.launch_model().harness() == Harness::Codex;
            let home = self.home.clone();
            let svc = self.task_svc.clone();
            let check = tokio::spawn(async move {
                let read = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
                    // The model can be edited while a different harness runs.
                    match message::recorded_harness(&home, session).map_err(anyhow::Error::msg)? {
                        Some(Harness::Codex) => {}
                        None if expect_codex => {
                            anyhow::bail!("missing harness for session {session}")
                        }
                        _ => return Ok(None),
                    }
                    let thread = message::binding(&home, session).map_err(anyhow::Error::msg)?;
                    codex_server::waiting_on_approval(&CodexSession::new(&home, session, thread))
                        .map(Some)
                })
                .await
                .map_err(anyhow::Error::from)
                .and_then(|result| result);
                match read {
                    Ok(Some(waiting)) if waiting != previous => {
                        if let Err(e) = svc
                            .record_codex_approval(id, session, launch, waiting)
                            .await
                        {
                            tracing::warn!(task = %id, "could not record Codex approval: {e}");
                        }
                    }
                    Ok(_) => {}
                    Err(e) => tracing::warn!(task = %id, "could not read Codex approval: {e:#}"),
                }
            });
            pending.insert(id, check);
        }
    }
}
