//! The board orchestrator's part of the tick (`board-orchestrator.allium:
//! BoardRunsItsBoardOrchestrator`, `BoardOrchestratorWindowGone`,
//! `StartBoardOrchestratorSession`,
//! `BoardOrchestratorThatKeepsDyingWaitsForTheOperator`,
//! `EndBoardOrchestratorSession`, `TriageWaitRunsOut`).

use std::collections::HashSet;

use super::*;
use crate::models::BoardOrchestrator;

mod wake;

/// What one tick does for the board orchestrator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum BoardAction {
    /// Create the row: the store has none yet.
    Ensure,
    /// Write the operator's open again: the window it asked for went in the
    /// same tick, and the loss cleared the open.
    Open,
    /// The recorded window is gone: the session died.
    WindowLost(BoardOrchestrator),
    /// Start a session for a wanted board orchestrator.
    Start(BoardOrchestrator),
    /// End the session of a board orchestrator that is no longer wanted.
    End(BoardOrchestrator),
    Restart(BoardOrchestrator),
    /// It died twice in a row and waits for the operator.
    GiveUp(BoardOrchestrator),
}

/// What this board remembers of its board orchestrator's session between
/// ticks (`agent-health.allium: BoardOrchestratorWakes`).
#[derive(Default)]
pub(super) struct BoardWakeState {
    /// The board at the last tick its wake went out; `None` until the first.
    seen: Option<wake::BoardSeen>,
    /// This board started the session, so its prompt shows the board.
    started_here: bool,
}

/// `wanted_board`'s work: an open item, an epic orchestrator that is live
/// or wanted, or a candidate epic.
pub(super) fn board_has_work(
    snapshot: &store::OrchestratorTickInputs,
    hidden: &HashSet<EpicId>,
) -> bool {
    if snapshot.items.iter().any(|i| i.is_open()) {
        return true;
    }
    let live_or_wanted = snapshot.orchestrators.iter().any(|o| {
        let subtree =
            crate::models::epics::subtree_tasks(o.epic_id, &snapshot.epics, &snapshot.tasks);
        let state =
            crate::models::orchestrator_state(o, &subtree, &[], hidden.contains(&o.epic_id));
        matches!(state, "working" | "idle" | "down")
    });
    if live_or_wanted {
        return true;
    }
    let switched: HashSet<EpicId> = snapshot.orchestrations.iter().map(|s| s.epic_id).collect();
    snapshot
        .tasks
        .iter()
        .filter(|t| snapshot.ready.contains(&t.id))
        .filter_map(|t| t.epic_id)
        .any(|epic| crate::models::is_candidate(epic, &switched, hidden, &snapshot.epics))
}

/// `TriageWaitRunsOut`: the items of an epic that wait for the operator,
/// have not notified, and were raised `config.board_triage_wait` or more
/// before `now`.
pub(super) fn triage_due(
    items: &[crate::models::WaitingItem],
    now: chrono::DateTime<chrono::Utc>,
) -> Vec<i64> {
    items
        .iter()
        .filter(|i| !i.is_own_item() && i.waits_for_operator() && i.notified_at.is_none())
        .filter(|i| {
            (now - i.raised_at)
                .to_std()
                .is_ok_and(|age| age >= crate::models::board_orchestrator::BOARD_TRIAGE_WAIT)
        })
        .map(|i| i.id)
        .collect()
}

/// B30: whether a start resumes the conversation the board orchestrator
/// last held, `holds` saying Claude Code keeps one. After a death it
/// resumes only when the session that died had completed a turn.
pub(super) fn resumes_conversation(b: &BoardOrchestrator, holds: bool) -> bool {
    let worked = b
        .last_turn_at
        .zip(b.started_at)
        .is_some_and(|(turn, start)| turn >= start);
    holds && (!b.session_died || worked)
}

/// Decide this tick's actions for the board orchestrator.
/// `windows` is every tmux window name on this machine, or `None` when tmux
/// could not be asked or was not asked: then no window counts as lost.
/// `opened_now`: the operator's open this tick is to be served.
/// `has_work`: [`board_has_work`].
pub(super) fn plan_board_orchestrator(
    board: Option<&BoardOrchestrator>,
    windows: Option<&HashSet<String>>,
    opened_now: bool,
    has_work: bool,
) -> Vec<BoardAction> {
    let Some(board) = board else {
        return vec![BoardAction::Ensure];
    };
    let lost = match (&board.tmux_window, windows) {
        (Some(w), Some(names)) => !names.contains(w.as_str()),
        _ => false,
    };
    let live = board.is_live() && !lost;
    let died = board.session_died || lost;
    // The loss ends the operator's open (`BoardOrchestratorWindowGone`), which
    // this tick's row does not show yet.
    let opened = (board.operator_opened && !lost) || opened_now;
    let wanted = has_work || opened;
    let mut actions = Vec::new();
    if lost {
        actions.push(BoardAction::WindowLost(board.clone()));
        if opened_now {
            actions.push(BoardAction::Open);
        }
    }
    // An open resets the restart allowance (`OperatorOpensTheBoardOrchestrator`).
    let restarted_once = board.restarted_once && !(opened_now && lost);
    if wanted && !live {
        if restarted_once && died {
            actions.push(BoardAction::GiveUp(board.clone()));
        } else {
            actions.push(BoardAction::Start(BoardOrchestrator {
                session_died: died,
                operator_opened: opened,
                restarted_once,
                ..board.clone()
            }));
        }
    } else if !wanted && live && !board.operator_opened {
        actions.push(BoardAction::End(board.clone()));
    } else if wanted
        && live
        && windows.is_some()
        && matches!((board.restart_asked_at, board.last_turn_at), (Some(asked), Some(turn)) if turn > asked)
    {
        actions.push(BoardAction::Restart(board.clone()));
    }
    actions
}

impl OrchestratorRunner {
    /// The board orchestrator's part of one complete tick.
    pub(super) async fn tick_board(
        &self,
        snapshot: &store::OrchestratorTickInputs,
        hidden: &HashSet<EpicId>,
    ) {
        let board = snapshot.board_orchestrator.as_ref();
        let windows = match board.filter(|b| b.is_live()) {
            Some(_) => {
                let runner = self.runner.clone();
                match run_blocking(move || tmux::windows_holding_a_session(&*runner)).await {
                    Ok(names) => Some(names),
                    Err(e) => {
                        self.failed(format!(
                            "Cannot list the tmux windows, so the board orchestrator's window does not count as gone: {e:#}"
                        ));
                        None
                    }
                }
            }
            None => None,
        };
        let target = self.opener.board_taken();
        let has_work = board.is_some() && board_has_work(snapshot, hidden);
        let mut started = false;
        let mut acted = false;
        let mut lost = false;
        for action in plan_board_orchestrator(board, windows.as_ref(), target.is_some(), has_work) {
            lost |= matches!(action, BoardAction::WindowLost(_));
            acted = true;
            started |= self.apply_board(action, snapshot, hidden).await;
        }
        for item in triage_due(&snapshot.items, chrono::Utc::now()) {
            if let Err(e) = self.database.triage_wait_ran_out(item).await {
                self.failed(format!(
                    "Could not notify the operator of waiting item {item}, which no one triaged: {e:#}"
                ));
            }
        }
        match board {
            Some(b) if b.is_live() && !acted => self.wake_board(b, snapshot, hidden).await,
            _ => {
                *self.board_wake.lock_unpoisoned() = BoardWakeState {
                    seen: None,
                    started_here: started,
                };
            }
        }
        let Some(target) = target else { return };
        let shown = match board {
            Some(b) if started || (b.is_live() && !lost) => TmuxWindow::parse(&b.name),
            _ => None,
        };
        match shown {
            Some(window) if target == BoardOrchestratorTarget::Decisions => {
                let runner = self.runner.clone();
                match run_blocking(move || {
                    crate::dispatch::focus_board_decisions(&window, &*runner)
                })
                .await
                {
                    Ok(pane) => self.opener.decisions.request(pane),
                    Err(e) => self.failed(format!("Could not open the inbox: {e:#}")),
                }
            }
            Some(window) => self.switch_to(window, "the board orchestrator").await,
            None => self.board_open_failed(target, "The board orchestrator did not start"),
        }
    }

    pub(super) fn board_open_failed(&self, target: BoardOrchestratorTarget, reason: &str) {
        use crate::tui::messages::SystemMessage;
        self.tell_board(crate::tui::Message::System(match target {
            BoardOrchestratorTarget::Decisions => SystemMessage::Error(reason.into()),
            BoardOrchestratorTarget::Window => SystemMessage::StatusInfo(reason.into()),
        }));
    }

    /// `BoardOrchestratorWakes` for a live board orchestrator.
    async fn wake_board(
        &self,
        b: &BoardOrchestrator,
        snapshot: &store::OrchestratorTickInputs,
        hidden: &HashSet<EpicId>,
    ) {
        let current = wake::board_seen(snapshot, hidden);
        let line = {
            let state = self.board_wake.lock_unpoisoned();
            let restart = b.restart_asked_at.is_some()
                && b.restart_asked_at != state.seen.as_ref().and_then(|seen| seen.restart_asked_at);
            let mut events = match &state.seen {
                Some(prev) => wake::board_events(prev, &current),
                None if state.started_here => vec![],
                None => vec![wake::BOARD_RESTARTED.to_string()],
            };
            if restart {
                events.push(super::wake::RESTART_REQUEST.to_string());
            }
            (!events.is_empty()).then(|| wake::board_wake_line(&events))
        };
        let Some(line) = line else {
            self.board_wake.lock_unpoisoned().seen = Some(current);
            return;
        };
        let sent = self
            .send_to_session(b.dispatch_session_id, b.name.clone(), line, None)
            .await
            .map_err(anyhow::Error::from)
            .and_then(|r| r);
        let commit = match sent {
            Ok(()) => true,
            Err(e) => {
                tracing::error!(board_orchestrator = %b.name, "could not wake the board orchestrator: {e:#}");
                self.tell_error(format!(
                    "Could not wake board orchestrator {}: {e:#}",
                    b.name
                ));
                crate::claude_inbox::may_still_arrive(&e)
            }
        };
        if commit {
            self.board_wake.lock_unpoisoned().seen = Some(current);
        }
    }

    /// Apply one action; `true` for a session that started.
    async fn apply_board(
        &self,
        action: BoardAction,
        snapshot: &store::OrchestratorTickInputs,
        hidden: &HashSet<EpicId>,
    ) -> bool {
        let db = &self.database;
        match action {
            BoardAction::Ensure => {
                if let Err(e) = db.ensure_board_orchestrator().await {
                    self.failed(format!("Could not create the board orchestrator: {e:#}"));
                }
            }
            BoardAction::Open => {
                if let Err(e) = db.open_board_orchestrator().await {
                    self.failed(format!("Could not open the board orchestrator: {e:#}"));
                }
            }
            BoardAction::WindowLost(b) => {
                tracing::info!(board_orchestrator = %b.name, "board orchestrator window gone");
                if let Err(e) = db.end_board_orchestrator_session(true).await {
                    self.failed(format!(
                        "Could not record that board orchestrator {}'s window went: {e:#}",
                        b.name
                    ));
                }
            }
            BoardAction::Start(b) => return self.start_board_session(&b, snapshot, hidden).await,
            BoardAction::End(ref b) | BoardAction::Restart(ref b) => {
                if let Some(window) = b.tmux_window.clone() {
                    if let Err(e) = self.close_window(window).await {
                        self.failed(format!(
                            "Could not close board orchestrator {}'s window: {e:#}",
                            b.name
                        ));
                        return false;
                    }
                }
                if let Err(e) = db.end_board_orchestrator_session(false).await {
                    self.failed(format!(
                        "Could not end board orchestrator {}'s session: {e:#}",
                        b.name
                    ));
                } else if matches!(action, BoardAction::Restart(_)) {
                    return self.start_board_session(b, snapshot, hidden).await;
                }
            }
            BoardAction::GiveUp(b) => {
                if let Err(e) = db.raise_board_orchestrator_down_item().await {
                    self.failed(format!(
                        "Could not raise the item for board orchestrator {}, which is down: {e:#}",
                        b.name
                    ));
                }
            }
        }
        false
    }

    async fn start_board_session(
        &self,
        b: &BoardOrchestrator,
        snapshot: &store::OrchestratorTickInputs,
        hidden: &HashSet<EpicId>,
    ) -> bool {
        let db = &self.database;
        let failed = |why: &str| {
            self.failed(format!(
                "Board orchestrator {} did not start: {why}",
                b.name
            ));
        };
        // The store records the session under its name.
        let Some(window) = TmuxWindow::parse(&b.name) else {
            failed("its name cannot name a tmux window");
            return false;
        };
        let dir = crate::dispatch::board_orchestrator_dir(&self.data_dir);
        let resume = resumes_conversation(
            b,
            crate::dispatch::holds_a_conversation(&self.claude_json, &dir),
        );
        let prompt = match self.board_prompt(b, snapshot, hidden).await {
            Ok(prompt) => prompt,
            Err(e) => {
                failed(&format!("{e:#}"));
                return false;
            }
        };
        if let Err(e) = db.start_board_orchestrator_session(resume).await {
            failed(&format!("the store refused the start: {e:#}"));
            return false;
        }
        let session = db
            .board_orchestrator()
            .await
            .map(|row| row.and_then(|b| b.dispatch_session_id));
        let session = match self.launch_session_id(snapshot, session).await {
            Ok(session) => session,
            Err(e) => {
                failed(&format!("{e:#}"));
                if let Err(e) = db.end_board_orchestrator_session(true).await {
                    failed(&format!("cannot close board session: {e}"));
                }
                return false;
            }
        };
        let prompt = format!("{prompt}\nYour Dispatch session UUID is {session}.\n");
        let runner = self.runner.clone();
        let claude_json = self.claude_json.clone();
        let name = b.name.clone();
        let launched = run_blocking(move || {
            crate::dispatch::launch_board_orchestrator(
                &crate::dispatch::BoardOrchestratorLaunch {
                    session,
                    name: &name,
                    window: &window,
                    dir: &dir,
                    prompt: &prompt,
                    claude_json: &claude_json,
                    resume,
                },
                &*runner,
            )
        })
        .await;
        let Err(e) = launched else { return true };
        failed(&format!("{e:#}"));
        if let Err(e) = db.end_board_orchestrator_session(true).await {
            self.failed(format!(
                "Could not record that board orchestrator {}'s start failed: {e:#}",
                b.name
            ));
        }
        false
    }
}

impl OrchestratorRunner {
    /// `dispatch-prompt.allium: BoardOrchestratorSessionPrompt`, from the
    /// tick's rows and the rules read now.
    async fn board_prompt(
        &self,
        b: &BoardOrchestrator,
        snapshot: &store::OrchestratorTickInputs,
        hidden: &HashSet<EpicId>,
    ) -> anyhow::Result<String> {
        let log = self.database.board_log().await;
        let items: Vec<_> = snapshot
            .items
            .iter()
            .filter(|i| i.is_open())
            .cloned()
            .collect();
        let orchestrators: Vec<_> = snapshot
            .orchestrators
            .iter()
            .map(|o| {
                let subtree = crate::models::epics::subtree_tasks(
                    o.epic_id,
                    &snapshot.epics,
                    &snapshot.tasks,
                );
                crate::dispatch::BoardPromptOrchestrator {
                    name: o.name.clone(),
                    epic: o.epic_id,
                    epic_title: snapshot
                        .epics
                        .iter()
                        .find(|e| e.id == o.epic_id)
                        .map(|e| e.title.clone())
                        .unwrap_or_default(),
                    state: crate::models::orchestrator_state(
                        o,
                        &subtree,
                        &items,
                        hidden.contains(&o.epic_id),
                    ),
                }
            })
            .collect();
        let rules = crate::dispatch::board_orchestrator_rules_text(&self.rules_folder);
        let candidates = self.board_candidates(snapshot, hidden).await?;
        let slots_taken = wake::slots_in(snapshot, &items, hidden);
        let prompt =
            crate::dispatch::build_board_orchestrator_prompt(&crate::dispatch::BoardPromptInputs {
                name: &b.name,
                rules: &rules,
                items: &items,
                orchestrators: &orchestrators,
                candidates: &candidates,
                slots_taken,
                log: &log,
            });
        self.check_launch_reads(snapshot, &[crate::models::row_kind::BOARD_LOG_ENTRY])
            .await?;
        Ok(prompt)
    }

    /// `board-orchestrator.allium: is_candidate`, oldest ready first, with
    /// their titles. A missing mark invalidates the candidate list.
    async fn board_candidates(
        &self,
        snapshot: &store::OrchestratorTickInputs,
        hidden: &HashSet<EpicId>,
    ) -> anyhow::Result<Vec<(EpicId, String)>> {
        let switched: HashSet<EpicId> = snapshot.orchestrations.iter().map(|o| o.epic_id).collect();
        let mut marked = Vec::new();
        for task in snapshot
            .tasks
            .iter()
            .filter(|t| snapshot.ready.contains(&t.id))
        {
            let Some(epic) = task.epic_id else { continue };
            let Some(mark) = self.database.ready_mark(task.id).await? else {
                anyhow::bail!(
                    "launch deferred because the ready mark of task {} is no longer available",
                    task.id
                );
            };
            marked.push((epic, mark.marked_at));
        }
        Ok(
            crate::models::candidate_epics(&marked, &switched, hidden, &snapshot.epics)
                .into_iter()
                .map(|epic| {
                    let title = snapshot
                        .epics
                        .iter()
                        .find(|e| e.id == epic)
                        .map(|e| e.title.clone())
                        .unwrap_or_default();
                    (epic, title)
                })
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests;
