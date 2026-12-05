//! Agent lifecycle handlers: tmux output, refresh, tick, stale/crash, resume.

use std::collections::HashSet;
use std::time::Instant;

use crate::models::{SubStatus, Task, TaskId, TaskStatus, TmuxWindow};

use super::super::types::*;
use super::super::{
    App, CHORD_TIMEOUT, DISPATCH_SPINNER_FRAMES, PR_POLL_INTERVAL, STATUS_MESSAGE_TTL,
};

impl App {
    /// Whether the split pane accounts for `id`'s window being off the
    /// standalone list: it is pinned while the pane is active, or it is the
    /// task a rearrangement in flight is moving (`PinnedWindowIsNotGone` in
    /// `docs/specs/agent-health.allium`).
    fn is_exempt_from_window_checks(&self, id: TaskId) -> bool {
        let split = &self.board.split;
        (split.active && split.pinned_task_id == Some(id))
            || split.in_flight.as_ref().and_then(|f| f.task) == Some(id)
    }

    pub(in crate::tui) fn handle_window_gone(&mut self, id: TaskId) -> Vec<Command> {
        // Ignore WindowGone for the split-pinned task — its window is joined as
        // a pane and isn't missing, just not a standalone window right now —
        // and for the task a rearrangement in flight is moving. Checked here,
        // when the message is handled, so a check issued before the entry or
        // swap began is covered too.
        if self.is_exempt_from_window_checks(id) {
            return vec![];
        }
        // A foreign-hosted task's window lives on its own machine, never in
        // this tmux server: a miss here says nothing about it
        // (`agent-health.allium: DetectCrashedAgent`).
        let local_host_id = self.local_host_id().map(str::to_owned);
        if self
            .board
            .find_task(id)
            .is_some_and(|t| !t.is_locally_owned(local_host_id.as_deref()))
        {
            return vec![];
        }
        if let Some(task) = self.board.find_task(id) {
            if task.status == TaskStatus::Running {
                // Running task lost its window — likely crashed
                return self.handle_agent_crashed(id);
            }
        }
        // `ForgetWindowOfStoppedAgent`: the window only.
        if let Some(task) = self.find_task_mut(id) {
            task.tmux_window = None;
            let fields = crate::tui::commands::PersistFields::from_task(
                task,
                crate::models::ChangeActor::System(crate::models::SystemComponent::Health),
            )
            .detaching(false);
            vec![Command::Task(crate::tui::commands::TaskCommand::Persist(
                fields,
            ))]
        } else {
            vec![]
        }
    }

    pub(in crate::tui) fn handle_refresh_tasks(&mut self, new_tasks: Vec<Task>) -> Vec<Command> {
        let mut cmds = Vec::new();
        for new_task in &new_tasks {
            cmds.extend(self.detect_task_transition_notifications(new_task));
        }

        // Prune selections for tasks that no longer exist. A read of rows not
        // all in says nothing about a missing id (AnIncompleteReadPrunesNothing).
        let valid_ids: HashSet<TaskId> = new_tasks.iter().map(|t| t.id).collect();
        self.deleted_here.tasks.retain(|id| !valid_ids.contains(id));
        if self.rows_complete {
            self.select.tasks.retain(|id| valid_ids.contains(id));
            self.select.parked_tasks.retain(|id| valid_ids.contains(id));
        }

        // Skip expensive re-layout when the task list hasn't changed.
        if !Self::tasks_changed(&self.board.tasks, &new_tasks) {
            return cmds;
        }

        self.board.tasks = new_tasks;
        cmds.extend(self.move_skipped_epic_folds());
        self.sync_board_selection();
        self.dirty = true;
        cmds
    }

    /// Return `true` when the two task lists differ in a way that requires a
    /// board layout update (different count, different IDs, or any field
    /// changed).
    ///
    /// Uses per-task content comparison rather than timestamps alone because
    /// A task's `updated_at` has 1-second granularity — rapid writes
    /// within the same second share the same `updated_at` and would be
    /// silently skipped if we relied on timestamps exclusively.
    fn tasks_changed(old: &[Task], new: &[Task]) -> bool {
        if old.len() != new.len() {
            return true;
        }
        // Build a lookup map for O(n) per-task comparison.
        // `updated_at` has 1-second granularity, so comparing
        // only timestamps would miss rapid DB writes within the same second.
        let old_by_id: std::collections::HashMap<TaskId, &Task> =
            old.iter().map(|t| (t.id, t)).collect();
        new.iter()
            .any(|t| old_by_id.get(&t.id).is_none_or(|old| *old != t))
    }

    /// Splice a single fresh task into the in-memory list, replacing the row
    /// with a matching id or appending if it's a newly-created task.
    pub(in crate::tui) fn handle_task_updated(&mut self, new_task: Task) -> Vec<Command> {
        let mut cmds = self.detect_task_transition_notifications(&new_task);
        let add = !self.deleted_here.tasks.contains(&new_task.id);
        self.board.upsert_task(new_task, add);
        cmds.extend(self.move_skipped_epic_folds());
        self.sync_board_selection();
        cmds
    }

    /// Per-task transition logic shared between full and targeted refresh:
    /// fires notifications on NeedsInput / Review entry, and clears notified
    /// state when the task leaves the triggering state.
    fn detect_task_transition_notifications(&mut self, new_task: &Task) -> Vec<Command> {
        let mut cmds = Vec::new();
        let old_task = self.board.find_task(new_task.id);
        let was_needs_input = old_task.is_some_and(|t| t.sub_status == SubStatus::NeedsInput);
        let was_review = old_task.is_some_and(|t| t.status == TaskStatus::Review);
        let old_peer_message_sent_at = old_task.and_then(|t| t.last_peer_message_sent_at);
        let old_peer_message_received_at = old_task.and_then(|t| t.last_peer_message_received_at);

        if self.notifications_enabled {
            if new_task.sub_status == SubStatus::NeedsInput
                && !was_needs_input
                && new_task.status == TaskStatus::Running
                && !self.agents.notified_needs_input.contains(&new_task.id)
            {
                self.agents.notified_needs_input.insert(new_task.id);
                cmds.push(Command::System(
                    crate::tui::commands::SystemCommand::SendNotification {
                        title: new_task.heading(),
                        body: "Agent needs your input".to_string(),
                        urgent: true,
                    },
                ));
            }

            if new_task.status == TaskStatus::Review
                && !was_review
                && !self.agents.notified_review.contains(&new_task.id)
            {
                self.agents.notified_review.insert(new_task.id);
                cmds.push(Command::System(
                    crate::tui::commands::SystemCommand::SendNotification {
                        title: new_task.heading(),
                        body: "Ready for review".to_string(),
                        urgent: false,
                    },
                ));
            }
        }

        if new_task.status != TaskStatus::Review {
            self.agents.notified_review.remove(&new_task.id);
        }
        if new_task.sub_status != SubStatus::NeedsInput {
            self.agents.notified_needs_input.remove(&new_task.id);
        }
        // Peer-message flash (task #4098): a hook-observed native SendMessage
        // call stamps one of these two columns, picked up here the same way
        // `last_notification_at` already drives `needs_input` detection above.
        // Compared against the old snapshot (not just "is Some") so an
        // already-flashing task isn't perpetually re-flashed on every refresh
        // — only a genuinely new timestamp restarts the TTL.
        if new_task.last_peer_message_sent_at.is_some()
            && new_task.last_peer_message_sent_at != old_peer_message_sent_at
        {
            self.agents
                .message_flash_sent
                .insert(new_task.id, std::time::Instant::now());
        }
        if new_task.last_peer_message_received_at.is_some()
            && new_task.last_peer_message_received_at != old_peer_message_received_at
        {
            self.agents
                .message_flash
                .insert(new_task.id, std::time::Instant::now());
        }

        cmds
    }

    /// Periodic-work orchestrator, run once per `TICK_INTERVAL`. Each concern is
    /// a named `tick_*` sub-step below; this composes them and folds their
    /// commands into a single batch. Each sub-step owns its own dirty-marking, so
    /// command order carries no repaint significance.
    ///
    /// The call order below is **not** load-bearing. A sub-step only emits
    /// `Command`s, and a command's effect cannot be observed within the tick
    /// that produced it — `tick_window_checks`, for instance, takes `&self` and
    /// emits `BatchCheckWindows`, which the runtime fires and forgets onto a
    /// blocking thread, so the resulting `WindowGone` lands on a later
    /// iteration of the event loop. No two sub-steps can interact through a
    /// command, so reordering them changes nothing. Do not add an ordering
    /// comment here claiming otherwise.
    pub(in crate::tui) fn handle_tick(&mut self) -> Vec<Command> {
        let status_before = self.status.message.clone();
        let flash_count_before = self.agents.message_flash.len();
        let flash_sent_count_before = self.agents.message_flash_sent.len();

        self.tick_status_ttl();
        self.tick_dispatching();
        self.tick_message_flash();
        self.tick_chord();

        let mut cmds = self.tick_window_checks();
        cmds.extend(self.tick_sub_status());
        cmds.extend(self.tick_background_wait());
        cmds.extend(self.tick_pr_poll());
        cmds.extend(self.tick_split_pane_check());
        cmds.extend(self.tick_stale_learning());
        cmds.extend(self.tick_budget_poll());
        cmds.extend(self.tick_db_refresh());
        cmds.extend(self.tick_build_output_cleanup());
        cmds.extend(self.tick_due_schedules());

        self.mark_tick_dirty(&status_before, flash_count_before, flash_sent_count_before);
        cmds
    }

    /// `schedules.allium: FireDueTask`: ask for a dispatch of every backlog
    /// task whose `next_due` has passed, unless it already holds an open
    /// request or this board asked within
    /// [`SCHEDULE_REFIRE_AFTER`](crate::tui::SCHEDULE_REFIRE_AFTER). The clock
    /// only compares; the store computed `next_due` and checks it again with
    /// its own clock (`RequestDispatch`).
    fn tick_due_schedules(&mut self) -> Vec<Command> {
        let now = chrono::Utc::now();
        self.schedule_fired
            .retain(|_, at| at.elapsed() < crate::tui::SCHEDULE_REFIRE_AFTER);
        let due: Vec<(TaskId, String)> = self
            .board
            .tasks
            .iter()
            .filter(|t| t.status == crate::models::TaskStatus::Backlog)
            .filter(|t| t.next_due.is_some_and(|due| due <= now))
            .filter(|t| !self.dispatch_requests.open.contains_key(&t.id))
            .filter(|t| !self.schedule_fired.contains_key(&t.id))
            .map(|t| (t.id, t.repo_path.clone()))
            .collect();
        if due.is_empty() {
            return vec![];
        }
        let at = std::time::Instant::now();
        self.schedule_fired
            .extend(due.iter().map(|(id, _)| (*id, at)));
        vec![Command::Task(
            crate::tui::commands::TaskCommand::FireScheduled { due },
        )]
    }

    /// Auto-clear transient status messages after 5 seconds (only in Normal
    /// mode). Sticky messages (in-flight dispatch feedback) are exempt.
    fn tick_status_ttl(&mut self) {
        if self.input.mode == InputMode::Normal && !self.status.message_sticky {
            if let Some(set_at) = self.status.message_set_at {
                if set_at.elapsed() > STATUS_MESSAGE_TTL {
                    self.status.clear();
                }
            }
        }
    }

    /// Reconcile DispatchingFeedback on a tick: drop pending entries whose task
    /// has been deleted (`DeletedTaskPruned`) and advance the spinner. No-op
    /// when nothing is a member, so the spinner only advances while active.
    ///
    /// There is no watchdog. However long an entry has sat, a tick never
    /// force-fails it: the request row's own deadline — enforced by its host,
    /// backstopped by the module — is what ends a stuck dispatch, and its
    /// failure reaches the App as the row (`FailedRequestReported`).
    fn tick_dispatching(&mut self) {
        if self.dispatching.is_empty() && self.dispatch_requests.open.is_empty() {
            return;
        }
        // Drop dispatching IDs whose task has been deleted from the list, once
        // the list is a complete read.
        if self.rows_complete {
            let live_ids: HashSet<TaskId> = self.board.tasks.iter().map(|t| t.id).collect();
            let before = self.dispatching.len();
            self.dispatching.retain(|id| live_ids.contains(id));
            if self.dispatching.len() != before {
                self.refresh_dispatching_status();
            }
        }

        self.spinner_tick = (self.spinner_tick + 1) % DISPATCH_SPINNER_FRAMES;
    }

    /// Clear message-flash indicators older than [`MESSAGE_FLASH_TTL`](crate::tui::MESSAGE_FLASH_TTL).
    ///
    /// Shares that constant with the card renderer on purpose: the sweep and the
    /// draw decision must agree on the threshold, or the map and the screen
    /// diverge.
    fn tick_message_flash(&mut self) {
        self.agents
            .message_flash
            .retain(|_, t| t.elapsed() < crate::tui::MESSAGE_FLASH_TTL);
        self.agents
            .message_flash_sent
            .retain(|_, t| t.elapsed() < crate::tui::MESSAGE_FLASH_TTL);
    }

    /// Idle backstop for a chord: if the user pressed its first half and went
    /// idle (no follow-up keypress completed the chord), clear the stale pending
    /// state once the chord window has elapsed. Nothing fires — the first half
    /// has no action of its own.
    fn tick_chord(&mut self) {
        if self
            .interaction
            .pending_chord
            .is_some_and(|p| p.started.elapsed() > CHORD_TIMEOUT)
        {
            self.interaction.pending_chord = None;
        }
    }

    /// Collect all windowed tasks into a single `BatchCheckWindows` command —
    /// one tmux fork per tick instead of one per windowed task. Skips the
    /// split-pinned task: its window has been joined as a pane and is no longer
    /// visible to `has_window`, which would falsely trigger WindowGone → Crashed.
    fn tick_window_checks(&self) -> Vec<Command> {
        let local_host_id = self.local_host_id().map(str::to_owned);
        let windows_to_check: Vec<(crate::models::TaskId, TmuxWindow)> = self
            .board
            .tasks
            .iter()
            .filter(|t| t.tmux_window.is_some())
            .filter(|t| t.is_locally_owned(local_host_id.as_deref()))
            .filter(|t| !self.is_exempt_from_window_checks(t.id))
            .filter_map(|t| t.tmux_window.clone().map(|w| (t.id, w)))
            .collect();

        if windows_to_check.is_empty() {
            vec![]
        } else {
            vec![Command::Task(
                crate::tui::commands::TaskCommand::BatchCheckWindows {
                    windows: windows_to_check,
                },
            )]
        }
    }

    /// Re-classify agent activity for running windowed tasks, applying any
    /// sub-status changes in-memory and returning a single batched DB update
    /// rather than one Persist per task.
    fn tick_sub_status(&mut self) -> Vec<Command> {
        let now = chrono::Utc::now();
        let local_host_id = self.local_host_id().map(str::to_owned);
        let updates: Vec<(TaskId, SubStatus)> = self
            .board
            .tasks
            .iter()
            .filter(|t| t.status == TaskStatus::Running && t.tmux_window.is_some())
            .filter(|t| t.is_locally_owned(local_host_id.as_deref()))
            .filter(|t| !matches!(t.sub_status, SubStatus::Crashed | SubStatus::Conflict))
            .filter_map(|t| {
                let activity = crate::models::classify_agent_activity(
                    t.last_pre_tool_use_at,
                    t.last_notification_at,
                    t.live_work(),
                    t.session_busy,
                    now,
                );
                let target = activity.to_sub_status();
                (t.sub_status != target).then_some((t.id, target))
            })
            .collect();

        for &(id, target) in &updates {
            if let Some(task) = self.find_task_mut(id) {
                task.sub_status = target;
            }
        }
        if updates.is_empty() {
            vec![]
        } else {
            // A sub-status change is a visible repaint; mark dirty here rather
            // than re-deriving it downstream by scanning the command batch.
            self.dirty = true;
            vec![Command::Task(
                crate::tui::commands::TaskCommand::BatchPatchSubStatus { updates },
            )]
        }
    }

    /// `ExpireBackgroundWait`: ask the store to end each wait on background
    /// work that has passed [`BACKGROUND_WAIT_CAP`](crate::models::BACKGROUND_WAIT_CAP),
    /// counted from the deferred Stop and from the latest tool call. Only this
    /// host's tasks, as for the crash check. The store re-checks against
    /// committed state, so a wake-up that landed since this board's copy
    /// was read leaves nothing to apply.
    pub(in crate::tui) fn tick_background_wait(&self) -> Vec<Command> {
        let cutoff = chrono::Utc::now() - crate::models::BACKGROUND_WAIT_CAP;
        let local_host_id = self.local_host_id();
        self.board
            .tasks
            .iter()
            .filter(|t| t.background_wait_may_have_expired(cutoff))
            .filter(|t| t.status == TaskStatus::Running)
            .filter(|t| t.is_locally_owned(local_host_id))
            .map(|t| {
                Command::Task(crate::tui::commands::TaskCommand::ExpireBackgroundWait { id: t.id })
            })
            .collect()
    }

    /// Poll PR status for review tasks with open PRs, throttled per task by
    /// `PR_POLL_INTERVAL`. Records the poll timestamp for each task queried.
    ///
    /// Host-scoped (`pr-workflow.allium: PollPrStatus`, "Host scoping"): a
    /// task WITH a worktree is skipped outright unless `task.host` is this
    /// machine — `core/Task.host`/`HostTracksWorktree` already give it a
    /// single, race-free owner, so a foreign one is simply not this board's
    /// task to poll. A HOST-LESS task (`task.host = None` — see
    /// feeds.allium: `UpsertFeedTasks` for where those come from) is
    /// admitted here and routed through `CheckStatusIfOwned` instead of
    /// `CheckStatus`: this sync tick has no way to read `core/PollOwner`
    /// (that lives behind the async subscription), so the claim-or-check
    /// decision is deferred to the command's execution
    /// (`TuiRuntime::exec_check_status_if_owned`).
    fn tick_pr_poll(&mut self) -> Vec<Command> {
        // Captured once rather than calling `Instant::now()` per task in the
        // filter below: every review task's deadline check in this tick can
        // share one timestamp — a few microseconds of skew across tasks in the
        // same tick is immaterial against a 30s-scale backoff — so one syscall
        // serves the whole tick instead of one per candidate task.
        let now = Instant::now();
        let local_host_id = self.local_host_id().map(str::to_owned);
        let pr_tasks: Vec<(TaskId, String, bool)> = self
            .board
            .tasks
            .iter()
            .filter(|t| t.status == TaskStatus::Review)
            // A foreign-hosted task is not this board's to poll at all — see
            // this method's own doc comment. `host = None` passes through:
            // the ownership decision for that case is made downstream.
            .filter(|t| t.host.is_none() || t.host.as_deref() == local_host_id.as_deref())
            .filter(|t| {
                self.agents
                    .last_pr_poll
                    .get(&t.id)
                    .is_none_or(|last| last.elapsed() > PR_POLL_INTERVAL)
            })
            // Two further reasons to skip a task the filters above admitted.
            // `gave_up` means repeated permanent failures have stopped polling
            // for this session; `next_poll_at` is the transient backoff
            // deadline. A task with no poll state has never failed, so it is
            // always eligible. See PollPrStatus in pr-workflow.allium.
            .filter(|t| {
                self.agents.pr_poll.get(&t.id).is_none_or(|poll| {
                    !poll.gave_up() && poll.next_poll_at.is_none_or(|deadline| now >= deadline)
                })
            })
            .filter_map(|t| {
                t.url
                    .as_ref()
                    .filter(|u| u.url_type == crate::models::UrlType::Pr)
                    .map(|u| (t.id, u.url.clone(), t.host.is_none()))
            })
            .collect();

        let mut cmds = Vec::new();
        for (id, url, host_less) in pr_tasks {
            self.agents.last_pr_poll.insert(id, Instant::now());
            cmds.push(Command::Pr(if host_less {
                crate::tui::commands::PrCommand::CheckStatusIfOwned { id, url }
            } else {
                crate::tui::commands::PrCommand::CheckStatus { id, url }
            }));
        }
        cmds
    }

    /// `tasks.allium: ClearBuildOutputOfDoneTask`: hand the host every Done task
    /// it holds a worktree for, once per board run. A task that left Done is
    /// forgotten here, so it is cleared again when it returns.
    fn tick_build_output_cleanup(&mut self) -> Vec<Command> {
        let Some(local) = self.local_host_id.as_deref() else {
            return vec![];
        };
        let tasks = &self.board.tasks;
        let done: HashSet<TaskId> = tasks
            .iter()
            .filter(|t| t.status == TaskStatus::Done)
            .map(|t| t.id)
            .collect();
        self.build_output_cleared.retain(|id| done.contains(id));
        // No two tasks share a worktree (tasks.allium: TaskTeardown,
        // WorktreeIsNeverShared), so no other task is consulted.
        let worktrees: Vec<(TaskId, String)> = tasks
            .iter()
            .filter(|t| t.status == TaskStatus::Done)
            .filter(|t| t.host.as_deref() == Some(local))
            .filter(|t| !self.build_output_cleared.contains(&t.id))
            .filter_map(|t| t.worktree.as_deref().map(|w| (t.id, w.to_string())))
            .collect();
        if worktrees.is_empty() {
            return vec![];
        }
        self.build_output_cleared
            .extend(worktrees.iter().map(|(id, _)| *id));
        vec![Command::Task(
            crate::tui::commands::TaskCommand::ClearBuildOutput { worktrees },
        )]
    }

    /// Verify the split-mode right pane still exists, if split mode is active.
    fn tick_split_pane_check(&self) -> Vec<Command> {
        if self.board.split.active {
            if let Some(pane_id) = &self.board.split.right_pane_id {
                return vec![Command::Split(
                    crate::tui::commands::SplitCommand::CheckPaneExists {
                        pane_id: pane_id.clone(),
                    },
                )];
            }
        }
        vec![]
    }

    /// Stale-learning cleanup sweep: at most once per STALE_CLEANUP_INTERVAL, and
    /// only when enabled. See docs/specs/learnings.allium: ArchiveStaleLearning.
    fn tick_stale_learning(&mut self) -> Vec<Command> {
        if crate::tui::STALE_LEARNING_CLEANUP_ENABLED
            && self
                .last_stale_cleanup_at
                .is_none_or(|last| last.elapsed() >= crate::tui::STALE_CLEANUP_INTERVAL)
        {
            self.last_stale_cleanup_at = Some(Instant::now());
            return vec![Command::Learning(
                crate::tui::commands::LearningCommand::ArchiveStale,
            )];
        }
        vec![]
    }

    /// Poll the budget snapshot file on a fixed multiple of the tick. Drives the
    /// top-row budget indicator. See docs/specs/dispatch.allium:
    /// TokenBudgetIndicator.
    fn tick_budget_poll(&mut self) -> Vec<Command> {
        self.ticks_since_budget_poll = self.ticks_since_budget_poll.saturating_add(1);
        if self.ticks_since_budget_poll >= crate::tui::BUDGET_POLL_TICKS {
            self.ticks_since_budget_poll = 0;
            return vec![Command::Budget(
                crate::tui::commands::BudgetCommand::Refresh,
            )];
        }
        vec![]
    }

    /// Emit a DB refresh when the board is dirty since the last refresh, or every
    /// 5 ticks as a fallback catch-all.
    fn tick_db_refresh(&mut self) -> Vec<Command> {
        self.ticks_since_last_refresh = self.ticks_since_last_refresh.saturating_add(1);
        if self.dirty_since_refresh || self.ticks_since_last_refresh >= 5 {
            self.dirty_since_refresh = false;
            self.ticks_since_last_refresh = 0;
            return vec![Command::Task(
                crate::tui::commands::TaskCommand::RefreshFromDb,
            )];
        }
        vec![]
    }

    /// Mark the board dirty when visible tick-driven state changed that the
    /// sub-steps don't already flag themselves. `tick_sub_status` sets `dirty`
    /// directly for sub-status changes; the DB refresh (RefreshFromDb →
    /// handle_refresh_tasks) does likewise when it finds changed tasks. This
    /// covers the remaining transient state: status message, message flash, and
    /// the always-advancing dispatch spinner.
    fn mark_tick_dirty(
        &mut self,
        status_before: &Option<String>,
        flash_count_before: usize,
        flash_sent_count_before: usize,
    ) {
        if self.status.message != *status_before
            || self.agents.message_flash.len() != flash_count_before
            || self.agents.message_flash_sent.len() != flash_sent_count_before
            || !self.dispatching.is_empty()
            || !self.dispatch_requests.open.is_empty()
        // spinner always advances when dispatching
        {
            self.dirty = true;
        }
    }

    pub(in crate::tui) fn handle_agent_crashed(&mut self, id: TaskId) -> Vec<Command> {
        // Only applies to Running tasks
        if self
            .board
            .find_task(id)
            .is_none_or(|t| t.status != TaskStatus::Running)
        {
            return vec![];
        }

        let mut cmds = Vec::new();

        if let Some(task) = self.find_task_mut(id) {
            task.sub_status = SubStatus::Crashed;
            task.tmux_window = None;
            task.live_subagents = 0;
            // Board bookkeeping, mirroring the authoritative DB clear in
            // `clear_subagents_no_drain` (reached via the `ClearSubagents`
            // command below) so the card does not render a pending Stop until
            // the next refresh. `DetectCrashedAgent` in
            // `docs/specs/agent-health.allium` ensures `stop_pending = false`.
            // Nothing reads this copy to apply the Stop: only a StopApplied
            // write in the store does, and the no-drain clear raises none.
            task.stop_pending = false;
        }
        cmds.push(Command::Task(
            crate::tui::commands::TaskCommand::MarkAgentCrashed { id },
        ));
        // No-drain: the task is already going to `Crashed`, and draining here
        // would race that with a Review flip, leaving it Crashed-and-in-Review.
        cmds.push(Command::Task(
            crate::tui::commands::TaskCommand::ClearSubagents {
                id,
                mode: crate::models::DrainMode::NoDrain,
            },
        ));
        let task = self.board.find_task(id);
        let label = self.board.task_label(id);
        let notification = task.map(Task::heading);
        self.status
            .set(format!("{label} agent crashed - press d to retry"));

        if let Some(title) = notification.filter(|_| self.notifications_enabled) {
            cmds.push(Command::System(
                crate::tui::commands::SystemCommand::SendNotification {
                    title,
                    body: "Agent crashed".to_string(),
                    urgent: true,
                },
            ));
        }
        cmds
    }

    /// `task_resume` (`mcp-task-tools.allium: ResumeTaskViaMcp`): the same
    /// resume the Space key starts, with the caller's message. Unlike Space,
    /// nobody upstream has refused a foreign worktree, so say so here.
    pub(in crate::tui) fn handle_resume_requested(
        &mut self,
        id: TaskId,
        message: Option<String>,
        actor: crate::models::ChangeActor,
    ) -> Vec<Command> {
        let local_host_id = self.local_host_id().map(str::to_string);
        if let Some(task) = self.board.find_task(id) {
            if !task.is_locally_owned(local_host_id.as_deref()) {
                self.status.set(format!(
                    "task_resume refused: {}'s worktree is on another machine",
                    task.label()
                ));
                return vec![];
            }
        }
        self.handle_resume_task(id, message, false, actor)
    }

    /// `ResumeTask` (`dispatch.allium`). `go_to` is set by Space only: once
    /// `Resumed` reports the window, the board goes to it
    /// (`split-pane.allium: GoToTaskSpaceResumed`). It is recorded with the
    /// in-flight entry, so a refused ask never turns another caller's resume
    /// into a go-to.
    pub(in crate::tui) fn handle_resume_task(
        &mut self,
        id: TaskId,
        message: Option<String>,
        go_to: bool,
        actor: crate::models::ChangeActor,
    ) -> Vec<Command> {
        let local_host_id = self.local_host_id().map(str::to_string);
        let Some(task) = self.board.find_task(id) else {
            self.status
                .set("Cannot resume: that task is not on the board any more".to_string());
            return vec![];
        };
        if !matches!(
            task.status,
            TaskStatus::Running | TaskStatus::Review | TaskStatus::Done
        ) {
            let msg = format!(
                "Cannot resume: {} has no resumable session (it is {})",
                task.label(),
                task.status
            );
            self.status.set(msg);
            return vec![];
        }
        // ResumeTask's `requires: task.is_locally_owned`
        // (docs/specs/dispatch.allium): gated here too, not only by the
        // callers that reach this handler — a handler that acts on
        // `worktree`/`tmux_window` owes its own check, the same way
        // `handle_retry_resume`/`handle_retry_fresh` do. The message is the one
        // `run_activation` already set, so repeating it overwrites nothing.
        if !task.is_locally_owned(local_host_id.as_deref()) {
            self.status
                .set(crate::tui::foreign_worktree_refusal(Some("resume")));
            return vec![];
        }
        if task.worktree.is_none() {
            self.status
                .set("Cannot resume: task has no worktree".to_string());
            return vec![];
        }
        if task.tmux_window.is_some() {
            self.status
                .set("Cannot resume: task already has an agent attached".to_string());
            return vec![];
        }
        if self.resuming.contains_key(&id) {
            let label = self.board.task_label(id);
            self.status.set(format!("{label} is already being resumed"));
            return vec![];
        }
        if self.is_dispatching(id) {
            let label = self.board.task_label(id);
            self.status
                .set(format!("Cannot resume: {label} is being dispatched"));
            return vec![];
        }
        self.resuming.insert(id, (go_to, actor));
        let worktree = self.board.find_task(id).and_then(|t| t.worktree.clone());
        vec![Command::Task(crate::tui::commands::TaskCommand::Resume {
            id,
            worktree,
            message,
        })]
    }

    /// `GoToTaskSpaceResumed`: what a second Space would do now that the task
    /// has a window — swap it into the split pane while split mode is active
    /// (`ActivateTask` priority 2), otherwise jump to it (priority 3).
    fn go_to_resumed_task(&mut self, id: TaskId) -> Vec<Command> {
        if self.board.split.active {
            return self.update(crate::tui::Message::Split(
                crate::tui::messages::SplitMessage::Swap(id),
            ));
        }
        let Some(window) = self.board.find_task(id).and_then(|t| t.tmux_window.clone()) else {
            return vec![];
        };
        vec![Command::Task(
            crate::tui::commands::TaskCommand::JumpToTmux { window },
        )]
    }

    /// The resume for `id` failed: allow another, and say why.
    pub(in crate::tui) fn handle_resume_failed(
        &mut self,
        id: TaskId,
        error: String,
    ) -> Vec<Command> {
        self.resuming.remove(&id);
        self.status.show_error(error);
        vec![]
    }

    pub(in crate::tui) fn handle_resumed(
        &mut self,
        id: TaskId,
        tmux_window: TmuxWindow,
    ) -> Vec<Command> {
        let (go_to, actor) = self.resuming.remove(&id).unwrap_or_else(|| {
            tracing::warn!(
                task_id = id.0,
                "a resume landed with no pending entry; naming the reactor"
            );
            (
                false,
                crate::models::ChangeActor::System(crate::models::SystemComponent::Reactor),
            )
        });
        if let Some(task) = self.find_task_mut(id) {
            task.tmux_window = Some(tmux_window);
            task.status = TaskStatus::Running;
            task.sub_status = SubStatus::Active;
            // Match DispatchTask: seed last_pre_tool_use_at so the tick
            // classifier does not flip the freshly resumed task into Stale
            // before the agent emits its first PreToolUse hook. The DB write
            // is split off into SeedActivity so a later generic Persist
            // cannot clobber a hook-written stamp.
            let seed_at = chrono::Utc::now();
            task.last_pre_tool_use_at = Some(seed_at);
            let fields = crate::tui::commands::PersistFields::from_task(task, actor).resuming();
            self.sync_board_selection();
            self.status
                .set(format!("{} resumed", self.board.task_label(id)));
            let mut cmds = vec![
                Command::Task(crate::tui::commands::TaskCommand::Persist(fields)),
                Command::Task(crate::tui::commands::TaskCommand::SeedActivity { id, at: seed_at }),
            ];
            if go_to {
                cmds.extend(self.go_to_resumed_task(id));
            }
            cmds
        } else {
            vec![]
        }
    }
}

#[cfg(test)]
mod tick_tests {
    use super::*;
    use crate::models::{TaskUrl, UrlType};
    use crate::tui::tests::{make_app, make_task};
    use crate::tui::{Command, InputMode};
    use std::time::Duration;

    fn has_refresh(cmds: &[Command]) -> bool {
        cmds.iter().any(|c| {
            matches!(
                c,
                Command::Task(crate::tui::commands::TaskCommand::RefreshFromDb)
            )
        })
    }

    #[test]
    fn status_ttl_clears_expired_normal_message() {
        let mut app = make_app();
        app.status.set("hello".into());
        // Backdate the message past the TTL so the sweep clears it.
        app.status.message_set_at =
            Some(Instant::now() - STATUS_MESSAGE_TTL - Duration::from_secs(1));

        app.tick_status_ttl();
        assert!(app.status.message.is_none(), "expired status should clear");
    }

    #[test]
    fn status_ttl_keeps_sticky_message() {
        let mut app = make_app();
        app.status.set_sticky("dispatching".into());
        app.status.message_set_at =
            Some(Instant::now() - STATUS_MESSAGE_TTL - Duration::from_secs(1));

        app.tick_status_ttl();
        assert_eq!(app.status.message.as_deref(), Some("dispatching"));
    }

    #[test]
    fn status_ttl_ignored_outside_normal_mode() {
        let mut app = make_app();
        app.status.set("hello".into());
        app.status.message_set_at =
            Some(Instant::now() - STATUS_MESSAGE_TTL - Duration::from_secs(1));
        app.input.mode = InputMode::Help;

        app.tick_status_ttl();
        assert_eq!(app.status.message.as_deref(), Some("hello"));
    }

    /// No watchdog: however long a pending entry has sat, the tick only drops
    /// deleted tasks and advances the spinner (`dispatch.allium:
    /// FailedRequestReported` replaced `DispatchingTimeout`).
    #[test]
    fn tick_dispatching_never_force_fails_an_entry() {
        let mut app = make_app();
        let task = make_task(60, TaskStatus::Backlog);
        let id = task.id;
        app.board.tasks.push(task);
        app.dispatching.insert(id);

        app.tick_dispatching();

        assert!(
            app.dispatching.contains(&id),
            "the row's deadline, not the board, ends a stuck dispatch"
        );
        assert!(app.status.error_popup.is_empty());
    }

    #[test]
    fn db_refresh_fires_on_dirty_flag() {
        let mut app = make_app();
        app.dirty_since_refresh = true;
        let cmds = app.tick_db_refresh();
        assert!(has_refresh(&cmds));
        assert!(!app.dirty_since_refresh, "dirty flag should reset");
    }

    #[test]
    fn db_refresh_fallback_after_five_ticks() {
        let mut app = make_app();
        app.dirty_since_refresh = false;
        // Four quiet ticks, then the fifth forces a fallback refresh.
        for _ in 0..4 {
            assert!(!has_refresh(&app.tick_db_refresh()));
        }
        assert!(has_refresh(&app.tick_db_refresh()));
    }

    #[test]
    fn pr_poll_queries_review_task_then_throttles() {
        let mut app = make_app();
        app.set_local_host_id("this-host".into());
        let mut task = make_task(50, TaskStatus::Review);
        task.host = Some("this-host".into());
        task.url = Some(TaskUrl::new("https://example.com/pr/1", UrlType::Pr));
        app.board.tasks.push(task);

        let cmds = app.tick_pr_poll();
        assert_eq!(cmds.len(), 1, "first poll should query the PR");
        assert!(matches!(
            cmds[0],
            Command::Pr(crate::tui::commands::PrCommand::CheckStatus { .. })
        ));

        // Immediately polling again is throttled by PR_POLL_INTERVAL.
        assert!(
            app.tick_pr_poll().is_empty(),
            "second poll should be throttled"
        );
    }

    #[test]
    fn pr_poll_ignores_non_pr_url() {
        let mut app = make_app();
        let mut task = make_task(51, TaskStatus::Review);
        task.url = Some(TaskUrl::new("https://example.com/issue/1", UrlType::Issue));
        app.board.tasks.push(task);

        assert!(
            app.tick_pr_poll().is_empty(),
            "issue URLs are not PR-polled"
        );
    }

    /// `pr-workflow.allium: PollPrStatus`, "Host scoping" — a task WITH a
    /// worktree on another machine is not this board's to poll at all: no
    /// command at all is emitted, not even the deferred-ownership one.
    #[test]
    fn pr_poll_skips_a_task_hosted_on_another_machine() {
        let mut app = make_app();
        app.set_local_host_id("this-host".into());
        let mut task = make_task(52, TaskStatus::Review);
        task.host = Some("other-host".into());
        task.url = Some(TaskUrl::new("https://example.com/pr/2", UrlType::Pr));
        app.board.tasks.push(task);

        assert!(
            app.tick_pr_poll().is_empty(),
            "a foreign-hosted task must not be polled"
        );
    }

    /// A host-less task (no worktree, e.g. a feed-upserted review task — see
    /// `feeds.allium: UpsertFeedTasks`) is routed through the deferred-
    /// ownership command, not the direct one: this sync tick cannot read
    /// `core/PollOwner`, so it defers the claim-or-check decision to
    /// `TuiRuntime::exec_check_status_if_owned`.
    #[test]
    fn pr_poll_routes_a_host_less_task_through_the_ownership_check() {
        let mut app = make_app();
        app.set_local_host_id("this-host".into());
        let mut task = make_task(53, TaskStatus::Review);
        assert!(task.host.is_none(), "precondition: task starts host-less");
        task.url = Some(TaskUrl::new("https://example.com/pr/3", UrlType::Pr));
        app.board.tasks.push(task);

        let cmds = app.tick_pr_poll();
        assert_eq!(cmds.len(), 1);
        assert!(
            matches!(
                cmds[0],
                Command::Pr(crate::tui::commands::PrCommand::CheckStatusIfOwned { .. })
            ),
            "a host-less task must defer to the ownership-checked command, got {:?}",
            cmds[0]
        );
    }
    /// `agent-health.allium: DetectCrashedAgent` — a Running task hosted on
    /// another machine has a window there, never here, so this board must not
    /// check it (a miss would mark it Crashed).
    #[test]
    fn window_checks_skip_a_task_hosted_on_another_machine() {
        let mut app = make_app();
        app.set_local_host_id("this-host".into());
        let mut foreign = make_task(60, TaskStatus::Running);
        foreign.host = Some("other-host".into());
        foreign.tmux_window = Some(crate::models::test_tmux_window("task-60"));
        let mut local = make_task(61, TaskStatus::Running);
        local.host = Some("this-host".into());
        local.tmux_window = Some(crate::models::test_tmux_window("task-61"));
        app.board.tasks.push(foreign);
        app.board.tasks.push(local);

        let cmds = app.tick_window_checks();
        assert_eq!(cmds.len(), 1);
        match &cmds[0] {
            Command::Task(crate::tui::commands::TaskCommand::BatchCheckWindows { windows }) => {
                let ids: Vec<_> = windows.iter().map(|(id, _)| *id).collect();
                assert!(ids.contains(&TaskId(61)));
                assert!(!ids.contains(&TaskId(60)), "foreign task checked: {ids:?}");
            }
            other => panic!("expected BatchCheckWindows, got {other:?}"),
        }
    }

    /// Sub-status reclassification is also this host's tasks only.
    #[test]
    fn sub_status_tick_skips_a_task_hosted_on_another_machine() {
        let mut app = make_app();
        app.set_local_host_id("this-host".into());
        let mut foreign = make_task(62, TaskStatus::Running);
        foreign.host = Some("other-host".into());
        foreign.tmux_window = Some(crate::models::test_tmux_window("task-62"));
        foreign.sub_status = SubStatus::Active;
        foreign.last_pre_tool_use_at = Some(chrono::Utc::now() - chrono::Duration::days(1));
        app.board.tasks.push(foreign);

        app.tick_sub_status();
        let t = app.board.find_task(TaskId(62)).unwrap();
        assert_eq!(t.sub_status, SubStatus::Active);
    }

    /// Second line of defence: a stray WindowGone for a foreign task does nothing.
    #[test]
    fn window_gone_ignores_a_task_hosted_on_another_machine() {
        let mut app = make_app();
        app.set_local_host_id("this-host".into());
        let mut foreign = make_task(63, TaskStatus::Running);
        foreign.host = Some("other-host".into());
        foreign.tmux_window = Some(crate::models::test_tmux_window("task-63"));
        app.board.tasks.push(foreign);

        assert!(app.handle_window_gone(TaskId(63)).is_empty());
        let t = app.board.find_task(TaskId(63)).unwrap();
        assert!(t.tmux_window.is_some());
        assert_ne!(t.sub_status, SubStatus::Crashed);
    }

    /// A local running task whose agent waits on background work since `ago`.
    fn waiting_task(id: i64, ago: chrono::Duration) -> Task {
        let mut task = make_task(id, TaskStatus::Running);
        task.host = Some("this-host".into());
        task.tmux_window = Some(crate::models::test_tmux_window(&format!("task-{id}")));
        task.sub_status = SubStatus::Active;
        task.stop_pending = true;
        task.stop_pending_at = Some(chrono::Utc::now() - ago);
        task.last_pre_tool_use_at = Some(chrono::Utc::now() - ago);
        task.background_work = crate::models::BackgroundWork {
            shells: 1,
            ..Default::default()
        };
        task
    }

    fn expiry_requests(cmds: &[Command]) -> Vec<TaskId> {
        cmds.iter()
            .filter_map(|c| match c {
                Command::Task(crate::tui::commands::TaskCommand::ExpireBackgroundWait { id }) => {
                    Some(*id)
                }
                _ => None,
            })
            .collect()
    }

    /// `ClassifyAgentActivity`: waiting on background work outranks the
    /// staleness threshold, like live subagents.
    #[test]
    fn a_task_waiting_on_background_work_does_not_go_stale() {
        let mut app = make_app();
        app.set_local_host_id("this-host".into());
        app.board
            .tasks
            .push(waiting_task(70, chrono::Duration::minutes(20)));

        app.tick_sub_status();

        let t = app.board.find_task(TaskId(70)).unwrap();
        assert_eq!(t.sub_status, SubStatus::Active);
    }

    /// `ExpireBackgroundWait`: past the cap, the tick asks the store.
    #[test]
    fn the_tick_asks_the_store_to_end_a_wait_past_the_cap() {
        let mut app = make_app();
        app.set_local_host_id("this-host".into());
        app.board.tasks.push(waiting_task(
            71,
            crate::models::BACKGROUND_WAIT_CAP + chrono::Duration::minutes(1),
        ));

        assert_eq!(
            expiry_requests(&app.tick_background_wait()),
            vec![TaskId(71)]
        );
    }

    /// Inside the cap, or with recent activity, it does not ask.
    #[test]
    fn the_tick_leaves_a_wait_inside_the_cap_alone() {
        let mut app = make_app();
        app.set_local_host_id("this-host".into());
        app.board
            .tasks
            .push(waiting_task(72, chrono::Duration::minutes(5)));
        let mut active = waiting_task(
            73,
            crate::models::BACKGROUND_WAIT_CAP + chrono::Duration::minutes(1),
        );
        active.last_pre_tool_use_at = Some(chrono::Utc::now());
        app.board.tasks.push(active);

        assert!(expiry_requests(&app.tick_background_wait()).is_empty());
    }

    /// Only the owning host asks.
    #[test]
    fn the_tick_does_not_ask_for_a_task_hosted_on_another_machine() {
        let mut app = make_app();
        app.set_local_host_id("this-host".into());
        let mut foreign = waiting_task(
            74,
            crate::models::BACKGROUND_WAIT_CAP + chrono::Duration::minutes(1),
        );
        foreign.host = Some("other-host".into());
        app.board.tasks.push(foreign);

        assert!(expiry_requests(&app.tick_background_wait()).is_empty());
    }
}
