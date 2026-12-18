//! An orchestrated epic's orchestrator (`core.allium:
//! Orchestrator`; `orchestrators.allium: BoardRunsItsOrchestrators`,
//! `OrchestratorWindowGone`, `StartOrchestratorSession`,
//! `OrchestratorTurnClearsTheRestartFlag`, `EndOrchestratorSession`).
//!
//! The store keeps the row and decides every change to it; the board opens
//! and closes the window. The checks are pure over
//! [`StoreReads`], so `MemoryReducerCaller` calls the same functions.

use super::*;

/// `orchestrator_window(o)` in `orchestrators.allium`: the orchestrator's own
/// name (`dispatch.allium: AgentWindowIsNamedAfterItsAgent`).
pub fn orchestrator_window_name(row: &Orchestrator) -> String {
    row.name.clone()
}

/// Whether an agent, an orchestrator or a board orchestrator holds `name`
/// (`OrchestratorNamesAreUnique`, `AgentNamesAreUnique`).
pub fn name_taken(r: &impl StoreReads, name: &str) -> bool {
    r.agent_named(name)
        || r.orchestrator_named(name).is_some()
        || r.board_orchestrator_named(name).is_some()
}

/// `BoardRunsItsOrchestrators`'s create: the row to insert for `epic_id`,
/// its name picked from `seed`, or `None` when the epic has one
/// (`OneOrchestratorPerEpic`). Its id is left for the store.
pub fn check_ensure_orchestrator(
    r: &impl StoreReads,
    epic_id: u128,
    seed: u64,
) -> Result<Option<Orchestrator>, String> {
    if r.orchestration_of(epic_id).is_none() {
        return Err(format!("epic {} has no orchestrator", spacetimedb::Uuid::from_u128(epic_id)));
    }
    if !r.orchestrators_of_epic(epic_id).is_empty() {
        return Ok(None);
    }
    Ok(Some(Orchestrator {
        id: 0,
        dispatch_session_id: None,
        migrated_directory: String::new(),
        epic_id,
        host: String::new(),
        name: pick_agent_name(seed, |n| name_taken(r, n)),
        tmux_window: String::new(),
        started_at: String::new(),
        restarted_once: false,
        session_died: false,
        last_turn_at: String::new(),
        board_restarted: false,
        restart_asked_at: String::new(),
    }))
}

pub(crate) fn existing_orchestrator(r: &impl StoreReads, id: i64) -> Result<Orchestrator, String> {
    r.orchestrator(id)
        .ok_or_else(|| format!("orchestrator {id} does not exist"))
}

/// `StartOrchestratorSession`: the row once its session has started in
/// `orchestrator_window_name`, its `started_at` left for the caller.
pub fn check_start_orchestrator_session(
    r: &impl StoreReads,
    id: i64,
) -> Result<Orchestrator, String> {
    let row = existing_orchestrator(r, id)?;
    if !row.tmux_window.is_empty() {
        return Err(format!("the orchestrator of epic {} is already running", spacetimedb::Uuid::from_u128(row.epic_id)));
    }
    if row.restarted_once && row.session_died {
        return Err(format!(
            "the orchestrator of epic {} died twice in a row; it waits for the operator",
            spacetimedb::Uuid::from_u128(row.epic_id)
        ));
    }
    Ok(Orchestrator {
        tmux_window: orchestrator_window_name(&row),
        restarted_once: row.restarted_once || row.session_died,
        session_died: false,
        ..row
    })
}

/// The text of a session start's log entry.
pub fn start_entry_text(resumed: bool) -> &'static str {
    if resumed {
        SESSION_RESUMED
    } else {
        SESSION_STARTED
    }
}

/// The text of a session end's log entry.
pub fn end_entry_text(died: bool) -> &'static str {
    if died {
        SESSION_DIED
    } else {
        SESSION_ENDED
    }
}

/// `EndOrchestratorSession` (`died` false: the board ended it) and
/// `OrchestratorWindowGone` (`died` true).
pub fn check_end_orchestrator_session(
    r: &impl StoreReads,
    id: i64,
    died: bool,
) -> Result<Orchestrator, String> {
    let row = existing_orchestrator(r, id)?;
    if row.tmux_window.is_empty() {
        return Err(format!("the orchestrator of epic {} is not running", spacetimedb::Uuid::from_u128(row.epic_id)));
    }
    Ok(Orchestrator {
        tmux_window: String::new(),
        session_died: died,
        restart_asked_at: String::new(),
        ..row
    })
}

/// A late end cannot consume the request of a subsequent close.
pub fn consume_close(r: &impl StoreReads, epic_id: u128, request: &str) -> Option<HostOrchestration> {
    if request.is_empty() {
        return None;
    }
    let mut switch = r.orchestration_of(epic_id)?;
    if !switch.closing_pending || switch.last_closed_at != request {
        return None;
    }
    switch.closing_pending = false;
    Some(switch)
}

/// A Stop carries only the name. Each table has a unique name index,
/// but a match in both tables cannot identify the session.
pub enum TurnHolder {
    Epic(Orchestrator),
    Board(BoardOrchestrator),
}

pub fn orchestrator_of_turn(r: &impl StoreReads, name: &str) -> Result<TurnHolder, String> {
    match (r.orchestrator_named(name), r.board_orchestrator_named(name)) {
        (Some(row), None) => Ok(TurnHolder::Epic(row)),
        (None, Some(row)) => Ok(TurnHolder::Board(row)),
        (None, None) => Err(format!("no orchestrator is named {name}")),
        (Some(_), Some(_)) => Err(format!("ambiguous orchestrator name {name}: both board and epic")),
    }
}

/// `OrchestratorTurnClearsTheRestartFlag`: the row once its session has
/// completed a turn, its `last_turn_at` left for the caller.
pub fn check_orchestrator_turn(row: Orchestrator) -> Result<Orchestrator, String> {
    if row.tmux_window.is_empty() {
        return Err(format!("the orchestrator of epic {} is not running", spacetimedb::Uuid::from_u128(row.epic_id)));
    }
    Ok(Orchestrator {
        restarted_once: false,
        ..row
    })
}

/// `OperatorRestartsADownOrchestrator`: the row once the operator has asked
/// for a down orchestrator to start again, which gives it a fresh restart,
/// the board orchestrator's included.
pub fn check_restart_orchestrator(
    r: &impl StoreReads,
    id: i64,
) -> Result<Orchestrator, String> {
    let row = existing_orchestrator(r, id)?;
    if !row.tmux_window.is_empty() {
        return Err(format!("the orchestrator of epic {} is already running", spacetimedb::Uuid::from_u128(row.epic_id)));
    }
    Ok(Orchestrator {
        restarted_once: false,
        board_restarted: false,
        ..row
    })
}

/// `AskToRestartARunningOrchestrator`: the row once a restart of its
/// running session is asked, its `restart_asked_at` left for the caller, or
/// `None` when one is already asked.
pub fn check_ask_orchestrator_restart(
    r: &impl StoreReads,
    id: i64,
) -> Result<Option<Orchestrator>, String> {
    let row = existing_orchestrator(r, id)?;
    if row.tmux_window.is_empty() {
        return Err(format!("the orchestrator of epic {} is not running", spacetimedb::Uuid::from_u128(row.epic_id)));
    }
    if !row.restart_asked_at.is_empty() {
        return Ok(None);
    }
    Ok(Some(row))
}

pub fn orchestrators_served(r: &impl StoreReads) -> Vec<Orchestrator> {
    rows_about_every_epic(r, |e| r.orchestrators_of_epic(e), |o| o.id)
}

#[spacetimedb::reducer]
pub fn ensure_orchestrator(ctx: &ReducerContext, epic_id: u128) -> Result<(), String> {
    let seed = ctx.timestamp.to_micros_since_unix_epoch() as u64;
    if let Some(row) = check_ensure_orchestrator(ctx, epic_id, seed)? {
        ctx.db.orchestrators().insert(row);
    }
    Ok(())
}

/// `resumed`: the board continues the conversation it last held for the
/// epic, which the start's log entry says.
#[spacetimedb::reducer]
pub fn start_orchestrator_session(
    ctx: &ReducerContext,
    id: i64,
    resumed: bool,
) -> Result<(), String> {
    let row = check_start_orchestrator_session(ctx, id)?;
    insert_log_entry(ctx, session_entry(&row, start_entry_text(resumed)));
    ctx.db.orchestrators().id().update(Orchestrator {
        dispatch_session_id: Some(conversation_id(row.dispatch_session_id, resumed, || fresh_uuid(ctx))?),
        started_at: now(ctx),
        ..row
    });
    Ok(())
}

#[spacetimedb::reducer]
pub fn end_orchestrator_session(
    ctx: &ReducerContext,
    id: i64,
    died: bool,
    closing_request: String,
) -> Result<(), String> {
    let row = check_end_orchestrator_session(ctx, id, died)?;
    if let Some(switch) = consume_close(ctx, row.epic_id, &closing_request) {
        ctx.db.host_orchestrations().id().update(switch);
    }
    insert_log_entry(ctx, session_entry(&row, end_entry_text(died)));
    ctx.db.orchestrators().id().update(row);
    Ok(())
}

#[spacetimedb::reducer]
pub fn orchestrator_turn_completed(ctx: &ReducerContext, name: String) -> Result<(), String> {
    let row = match orchestrator_of_turn(ctx, &name)? {
        TurnHolder::Epic(row) => row,
        TurnHolder::Board(row) => return complete_board_turn(ctx, row),
    };
    let row = check_orchestrator_turn(row)?;
    ctx.db.orchestrators().id().update(Orchestrator {
        last_turn_at: now(ctx),
        ..row
    });
    Ok(())
}

#[spacetimedb::reducer]
pub fn restart_orchestrator(ctx: &ReducerContext, id: i64) -> Result<(), String> {
    let row = check_restart_orchestrator(ctx, id)?;
    ctx.db.orchestrators().id().update(row);
    Ok(())
}

#[spacetimedb::reducer]
pub fn ask_orchestrator_restart(ctx: &ReducerContext, id: i64) -> Result<(), String> {
    if let Some(row) = check_ask_orchestrator_restart(ctx, id)? {
        insert_log_entry(ctx, session_entry(&row, RESTART_ASKED));
        ctx.db.orchestrators().id().update(Orchestrator {
            restart_asked_at: now(ctx),
            ..row
        });
    }
    Ok(())
}

/// Called with the switch's delete (`SwitchOrchestratorOff`).
pub(crate) fn delete_orchestrators_of(ctx: &ReducerContext, epic_id: u128) {
    for row in ctx.orchestrators_of_epic(epic_id) {
        ctx.db.orchestrators().id().delete(row.id);
    }
}
