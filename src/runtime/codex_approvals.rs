//! Observe human approval waits after Codex routes the request
//! (agent-health.allium, CodexActivity).

use super::TuiRuntime;
use crate::codex_server::{self, ApprovalStartupError, CodexSession};
use crate::models::{message, DispatchSessionId, Harness, SubStatus, Task, TaskId, TaskStatus};
use std::collections::HashMap;
use std::time::{Duration, Instant};
use tokio::task::JoinHandle;

const STARTUP_GRACE: Duration = Duration::from_secs(15);

fn expected_during_startup(
    error: &anyhow::Error,
    waiting: bool,
    deadline: Option<Instant>,
    now: Instant,
) -> bool {
    !waiting && deadline.is_some_and(|end| now < end) && error.is::<ApprovalStartupError>()
}

pub(super) struct ApprovalRead {
    window: (DispatchSessionId, i64),
    // A successful status read retires the deadline for this launch.
    pub(super) check: JoinHandle<Option<Instant>>,
}

impl TuiRuntime {
    /// One outstanding read per task. A slow socket must neither block the
    /// board nor let an earlier answer overtake a later one.
    pub(super) async fn poll_codex_approvals(
        &self,
        tasks: &[Task],
        pending: &mut HashMap<TaskId, ApprovalRead>,
    ) {
        let mut last = std::mem::take(pending);
        for task in tasks {
            let Some(session) = task.dispatch_session_id else {
                continue;
            };
            let id = task.id;
            let launch = task.window_launch;
            let prior = last.remove(&id);
            if task.status != TaskStatus::Running
                || task.tmux_window.is_none()
                || matches!(task.sub_status, SubStatus::Crashed | SubStatus::Conflict)
                || prior.as_ref().is_some_and(|read| !read.check.is_finished())
            {
                pending.extend(prior.map(|read| (id, read)));
                continue;
            }
            let window = (session, launch);
            let deadline = match prior {
                Some(read) if read.window == window => match read.check.await {
                    Ok(deadline) => deadline,
                    Err(e) => {
                        tracing::warn!(task = %id, "could not read Codex approval: {e}");
                        None
                    }
                },
                _ => Some(Instant::now() + STARTUP_GRACE),
            };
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
                            return Err(ApprovalStartupError::MissingHarness(session).into())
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
                let confirmed = matches!(read, Ok(Some(_)));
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
                    Err(e) if expected_during_startup(&e, previous, deadline, Instant::now()) => {
                        tracing::debug!(task = %id, "could not read Codex approval: {e:#}");
                    }
                    Err(e) => tracing::warn!(task = %id, "could not read Codex approval: {e:#}"),
                }
                if confirmed {
                    None
                } else {
                    deadline
                }
            });
            pending.insert(id, ApprovalRead { window, check });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // obligation: config-default.codex_approval_startup_grace
    #[test]
    fn startup_errors_warn_at_fifteen_seconds_or_immediately_during_a_wait() {
        let start = Instant::now();
        let deadline = Some(start + STARTUP_GRACE);
        let boundary = start + Duration::from_secs(15);
        let error = ApprovalStartupError::ThreadNotLoaded.into();
        assert!(expected_during_startup(
            &error,
            false,
            deadline,
            boundary - Duration::from_nanos(1)
        ));
        assert!(!expected_during_startup(&error, false, deadline, boundary));
        assert!(!expected_during_startup(&error, true, deadline, start));
        assert!(!expected_during_startup(
            &anyhow::anyhow!("unknown status"),
            false,
            deadline,
            start
        ));
    }
}
