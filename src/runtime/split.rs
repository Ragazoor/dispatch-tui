use super::*;
use crate::notify::notify;
use crate::unpoisoned::Unpoisoned;

use crate::tui::messages::{EnterFailure, SplitMessage};

impl TuiRuntime {
    /// Track the tmux work a split-mode exit just issued, so shutdown can wait
    /// for it. Finished handles are pruned here, so the set holds only what is
    /// genuinely outstanding.
    ///
    /// See `SplitPane.restores_in_flight` in `docs/specs/split-pane.allium`.
    pub(super) fn track_split_restore(&self, handle: tokio::task::JoinHandle<()>) {
        let mut slot = self.split_restores.lock_unpoisoned();
        slot.retain(|h| !h.is_finished());
        slot.push(handle);
    }

    /// Take the outstanding split-pane restores. Called once, by shutdown, on
    /// its way to `await_split_restores`.
    pub(super) fn take_split_restores(&self) -> Vec<tokio::task::JoinHandle<()>> {
        let mut slot = self.split_restores.lock_unpoisoned();
        std::mem::take(&mut *slot)
    }

    /// Select `window`. Off the command-drain thread: a wedged tmux server
    /// would otherwise freeze input and rendering with it. A failure comes back
    /// as an error message.
    pub(super) fn exec_jump_to_tmux(&self, window: TmuxWindow) -> tokio::task::JoinHandle<()> {
        let tx = self.msg_tx.clone();
        let runner = Arc::clone(&self.runner);
        tokio::task::spawn_blocking(move || {
            if let Err(e) = tmux::select_window(&window, &*runner) {
                notify(
                    &tx,
                    Message::System(crate::tui::messages::SystemMessage::Error(format!(
                        "Jump failed: {e:#}"
                    ))),
                );
            }
        })
    }

    /// Open a split pane.
    ///
    /// Exactly one message always comes back — `EntryOpened` or `EnterFailed` —
    /// because the board holds every further toggle until one of them arrives
    /// (docs/specs/split-pane.allium: `SplitPaneEntrySettles`). A path that
    /// reported a failure without settling would wedge `[s]` for the rest of
    /// the session. Sent via `msg_tx` from a `spawn_blocking` closure so the
    /// event loop is not stalled.
    pub(super) fn exec_enter_split_mode(&self) -> tokio::task::JoinHandle<()> {
        let tx = self.msg_tx.clone();
        let runner = Arc::clone(&self.runner);
        let self_pane = self.self_pane.clone();
        tokio::task::spawn_blocking(move || {
            let msg = enter_split_outcome(&*runner, self_pane.as_ref());
            notify(&tx, Message::Split(msg));
        })
    }

    pub(super) fn exec_enter_split_mode_with_task(
        &self,
        task_id: TaskId,
        window: &TmuxWindow,
    ) -> tokio::task::JoinHandle<()> {
        let tx = self.msg_tx.clone();
        let runner = Arc::clone(&self.runner);
        let window = window.clone();
        let self_pane = self.self_pane.clone();
        tokio::task::spawn_blocking(move || {
            let msg = enter_split_with_task_outcome(&*runner, self_pane.as_ref(), task_id, &window);
            notify(&tx, Message::Split(msg));
        })
    }

    /// The exit of a pinned task whose row the board cannot find: nothing is
    /// restored and nothing is killed. The error settles the exit, as every
    /// refused one does, and the pane stays for a later attempt.
    pub(super) fn exec_refuse_exit_pinned_row_missing(
        &self,
        pane_id: &PaneId,
    ) -> tokio::task::JoinHandle<()> {
        let tx = self.msg_tx.clone();
        let pane_id = pane_id.clone();
        tokio::task::spawn_blocking(move || {
            let error = "Exit split failed: the pinned task is not on the board, \
                          so its pane was left in place"
                .to_string();
            tracing::warn!(
                pane_id = %pane_id,
                "exit split failed: the pinned task is not on the board, so its pane was left in place"
            );
            notify(
                &tx,
                Message::System(crate::tui::messages::SystemMessage::Error(error)),
            );
        })
    }

    pub(super) fn exec_exit_split_mode(
        &self,
        pane_id: &PaneId,
        restore_window: Option<&TmuxWindow>,
        restore_dir: Option<&str>,
    ) -> tokio::task::JoinHandle<()> {
        let tx = self.msg_tx.clone();
        let runner = Arc::clone(&self.runner);
        let pane_id = pane_id.clone();
        let restore_window = restore_window.cloned();
        let restore_dir = restore_dir.map(str::to_owned);
        tokio::task::spawn_blocking(move || {
            // Logged as well as reported on `msg_tx`, because on the quit path
            // the event loop has already returned and nothing drains `msg_rx` —
            // the error would vanish, leaving the user with a pinned agent's
            // pane still inside the board's window and no trace of why.
            if let Some(window_name) = restore_window {
                match dispatch::restore_pinned_pane(
                    &pane_id,
                    &window_name,
                    restore_dir.as_deref(),
                    &*runner,
                ) {
                    Ok(tag) => report_stale_home_tag(tag, &tx),
                    Err(e) => {
                        let error = format!("Break pane failed: {e:#}");
                        tracing::warn!(pane_id = %pane_id, window = %window_name, "break pane failed: {e:#}");
                        notify(
                            &tx,
                            Message::System(crate::tui::messages::SystemMessage::Error(error)),
                        );
                        return;
                    }
                }
            } else if let Err(e) = tmux::kill_pane(&pane_id, &*runner) {
                let error = format!("Kill pane failed: {e:#}");
                tracing::warn!(pane_id = %pane_id, "kill pane failed: {e:#}");
                notify(
                    &tx,
                    Message::System(crate::tui::messages::SystemMessage::Error(error)),
                );
                return;
            }
            notify(
                &tx,
                Message::Split(crate::tui::messages::SplitMessage::PaneClosed),
            );
        })
    }

    /// Swap `new_window`'s task into the split pane.
    ///
    /// Exactly one message always comes back — `SwapOpened` or `SwapFailed` —
    /// because the board holds every further swap until one of them arrives
    /// (docs/specs/split-pane.allium: `SplitPaneSwapSettles`). A path that
    /// returned silently would wedge swapping for the rest of the session,
    /// which is why `right_pane` is not optional here: the board does not
    /// issue the command at all when it has no pane to swap into.
    pub(super) fn exec_swap_split_pane(
        &self,
        task_id: TaskId,
        new_window: &TmuxWindow,
        right_pane: &PaneId,
        old_task: Option<(&TmuxWindow, &str)>,
    ) -> tokio::task::JoinHandle<()> {
        let tx = self.msg_tx.clone();
        let runner = Arc::clone(&self.runner);
        let new_window = new_window.clone();
        let right_pane = right_pane.clone();
        let old_task = old_task.map(|(window, worktree)| (window.clone(), worktree.to_owned()));

        tokio::task::spawn_blocking(move || {
            let result = dispatch::swap_task_window_into_pane(
                &new_window,
                &right_pane,
                old_task
                    .as_ref()
                    .map(|(window, worktree)| (window, worktree.as_str())),
                &*runner,
            );
            notify(&tx, Message::Split(swap_outcome(result, task_id)));
        })
    }

    pub(super) fn exec_check_split_pane(&self, pane_id: &PaneId) -> tokio::task::JoinHandle<()> {
        let tx = self.msg_tx.clone();
        let runner = self.runner.clone();
        let pane_id = pane_id.clone();
        tokio::task::spawn_blocking(move || {
            match tmux::pane_exists(&pane_id, &*runner) {
                Ok(true) => {}
                Ok(false) => {
                    notify(
                        &tx,
                        Message::Split(crate::tui::messages::SplitMessage::PaneClosed),
                    );
                }
                // A failed query says nothing about the pane: change nothing.
                Err(e) => tracing::warn!("pane query failed, leaving split as is: {e:#}"),
            }
        })
    }

    /// The reducer accepted exactly these targets. Keep the command drain
    /// on the same pin until tmux has checked ownership and replaced it.
    pub(super) async fn finish_delete(
        &self,
        app: &mut App,
        targets: Vec<models::TeardownTarget>,
        pin: Option<(models::TaskId, PaneId)>,
    ) {
        if let Some((id, pane)) = pin.filter(|pin| app.delete_pin(&targets).as_ref() == Some(pin)) {
            let runner = self.runner.clone();
            let target = pane.clone();
            let result = tokio::task::spawn_blocking(move || {
                dispatch::respawn_deleted_task_pane(&target, id, &*runner)
            })
            .await;
            match result {
                Ok(Ok(true)) => app.release_deleted_pin(id, &pane),
                Ok(Ok(false)) => self.send_system_error(format!(
                    "Skipped respawn of pane {pane}: could not confirm that the deleted task still owns it"
                )),
                Ok(Err(e)) => {
                    self.send_system_error(format!("Could not respawn pane {pane}: {e:#}"))
                }
                Err(e) => self.send_system_error(format!("Could not respawn pane {pane}: {e}")),
            }
        }
        drop(self.exec_cleanup_queues(targets));
    }

    pub(super) fn exec_respawn_split_pane(&self, pane_id: &PaneId) -> tokio::task::JoinHandle<()> {
        let tx = self.msg_tx.clone();
        let runner = self.runner.clone();
        let pane_id = pane_id.clone();
        tokio::task::spawn_blocking(move || {
            match dispatch::respawn_pinned_pane(&pane_id, &*runner) {
                Ok(tag) => report_stale_home_tag(tag, &tx),
                Err(e) => {
                    tracing::warn!("respawn-pane failed: {e:#}");
                    // Reset only when the pane is confirmed gone; any other
                    // failure leaves the split as it is.
                    if matches!(tmux::pane_exists(&pane_id, &*runner), Ok(false)) {
                        notify(
                            &tx,
                            Message::Split(crate::tui::messages::SplitMessage::PaneClosed),
                        );
                    }
                }
            }
        })
    }

    pub(super) fn exec_kill_tmux_window(&self, window: TmuxWindow) -> tokio::task::JoinHandle<()> {
        let runner = self.runner.clone();

        tokio::task::spawn_blocking(move || {
            tmux::log_best_effort_kill(
                window.as_str(),
                dispatch::kill_task_window(&window, &*runner),
            );
        })
    }

    pub(super) fn exec_focus_split_pane(&self, pane_id: PaneId) -> tokio::task::JoinHandle<()> {
        let runner = Arc::clone(&self.runner);
        tokio::task::spawn_blocking(move || {
            if let Err(e) = tmux::select_pane(&pane_id, &*runner) {
                tracing::warn!("select-pane failed: {e:#}");
            }
        })
    }
}

/// The one message an entry into split mode settles with: the pane's id, or why
/// there is none (`SplitPaneEntrySettles`).
fn enter_split_outcome(runner: &dyn ProcessRunner, self_pane: Option<&PaneId>) -> SplitMessage {
    let Some(dispatch_pane) = self_pane else {
        return SplitMessage::EnterFailed {
            failure: EnterFailure::NoTmux,
        };
    };
    match tmux::split_window_horizontal(dispatch_pane, runner) {
        Ok(pane_id) => SplitMessage::EntryOpened {
            pane_id,
            task_id: None,
        },
        Err(e) => SplitMessage::EnterFailed {
            failure: EnterFailure::Failed(format!("Split failed: {e:#}")),
        },
    }
}

/// [`enter_split_outcome`] for an entry that pins `task_id`'s window.
fn enter_split_with_task_outcome(
    runner: &dyn ProcessRunner,
    self_pane: Option<&PaneId>,
    task_id: TaskId,
    window: &TmuxWindow,
) -> SplitMessage {
    let Some(dispatch_pane) = self_pane else {
        return SplitMessage::EnterFailed {
            failure: EnterFailure::NoTmux,
        };
    };
    match dispatch::join_task_window_into_pane(window, dispatch_pane, runner) {
        Ok(pane_id) => SplitMessage::EntryOpened {
            pane_id,
            task_id: Some(task_id),
        },
        Err(e) => SplitMessage::EnterFailed {
            failure: EnterFailure::Failed(format!("Split with task failed: {e:#}")),
        },
    }
}

/// Show a home tag the pane kept (split-pane.allium: "Home tag on the pinned
/// pane"); the restore or respawn itself is done.
fn report_stale_home_tag(tag: dispatch::HomeTag, tx: &tokio::sync::mpsc::UnboundedSender<Message>) {
    if let dispatch::HomeTag::Stale(e) = tag {
        let error = format!("{e:#}");
        tracing::warn!("a pinned pane kept a stale home tag: {error}");
        notify(
            tx,
            Message::System(crate::tui::messages::SystemMessage::Error(error)),
        );
    }
}

/// The one message a swap settles with (`SplitPaneSwapSettles`), naming what
/// the pane actually shows: see [`dispatch::SwapFailure`].
fn swap_outcome(result: Result<PaneId, dispatch::SwapFailure>, task_id: TaskId) -> SplitMessage {
    match result {
        Ok(pane_id) => SplitMessage::SwapOpened {
            pane_id,
            task_id,
            error: None,
        },
        Err(dispatch::SwapFailure::Unmoved(e)) => SplitMessage::SwapFailed {
            error: format!("Swap failed: {e:#}"),
        },
        Err(dispatch::SwapFailure::Exchanged { pane_id, error }) => SplitMessage::SwapOpened {
            pane_id,
            task_id,
            error: Some(format!("Swap incomplete: {error:#}")),
        },
    }
}
