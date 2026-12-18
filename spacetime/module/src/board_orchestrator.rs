//! The one board orchestrator (`core.allium: BoardOrchestrator`,
//! `BoardLogEntry`; `board-orchestrator.allium`: BoardRunsItsBoardOrchestrator,
//! BoardOrchestratorWindowGone, StartBoardOrchestratorSession,
//! BoardOrchestratorThatKeepsDyingWaitsForTheOperator,
//! BoardOrchestratorTurnClearsTheRestartFlag, EndBoardOrchestratorSession,
//! OperatorOpensTheBoardOrchestrator).
//!
//! The store keeps the row and decides every change to it; the board opens
//! and closes the window. The checks are pure over
//! [`StoreReads`], so `MemoryReducerCaller` calls the same functions.

use super::*;

/// `board_window(board)`: the board orchestrator's own name
/// (`dispatch.allium: AgentWindowIsNamedAfterItsAgent`).
pub fn board_window_name(row: &BoardOrchestrator) -> String {
    row.name.clone()
}

pub const BOARD_LOG_ANSWERED: &str = "answered";
pub const BOARD_LOG_PASSED_ON: &str = "passed_on";
pub const BOARD_LOG_SWITCHED_ON: &str = "switched_on";
pub const BOARD_LOG_SWITCHED_OFF: &str = "switched_off";
pub const BOARD_LOG_RESTARTED: &str = "restarted";
pub const BOARD_LOG_RAISED: &str = "raised";
pub const BOARD_LOG_SESSION: &str = "session";

/// `BoardOrchestratorThatKeepsDyingWaitsForTheOperator`'s item.
pub const BOARD_DOWN_ABOUT: &str = "the board orchestrator's session died twice in a row";
pub const BOARD_DOWN_TRIED: &str = "restarted it once";
pub const BOARD_DOWN_RECOMMENDATION: &str = "open its window with its key, which starts it again";

/// A line of the board log, its `at` left for the caller. `item_id` and
/// `epic_id` are `0` for none.
pub fn board_log_entry(kind: &str, item_id: i64, epic_id: u128, text: &str) -> BoardLogEntry {
    BoardLogEntry {
        id: 0,
        host: String::new(),
        at: String::new(),
        kind: kind.to_string(),
        item_id,
        epic_id,
        text: text.to_string(),
    }
}

/// `BoardRunsItsBoardOrchestrator`'s create: the row to insert, its name
/// picked from `seed`, or `None` when the store holds one, whatever its
/// host (`ExactlyOneBoardOrchestrator`). Its id is left for the store.
pub fn check_ensure_board_orchestrator(
    r: &impl StoreReads,
    seed: u64,
) -> Result<Option<BoardOrchestrator>, String> {
    if r.board_orchestrator().is_some() {
        return Ok(None);
    }
    Ok(Some(BoardOrchestrator {
        id: 0,
        dispatch_session_id: None,
        host: String::new(),
        name: pick_agent_name(seed, |n| name_taken(r, n)),
        tmux_window: String::new(),
        started_at: String::new(),
        restarted_once: false,
        session_died: false,
        last_turn_at: String::new(),
        operator_opened: false,
        restart_asked_at: String::new(),
    }))
}

fn board_of(r: &impl StoreReads) -> Result<BoardOrchestrator, String> {
    r.board_orchestrator()
        .ok_or_else(|| "there is no board orchestrator yet".to_string())
}

/// `StartBoardOrchestratorSession`: the row once its session has started in
/// [`board_window_name`], its `started_at` left for the caller.
pub fn check_start_board_orchestrator_session(
    r: &impl StoreReads,
) -> Result<BoardOrchestrator, String> {
    let row = board_of(r)?;
    if !row.tmux_window.is_empty() {
        return Err("the board orchestrator is already running".into());
    }
    if row.restarted_once && row.session_died {
        return Err(
            "the board orchestrator died twice in a row; it waits for the operator".into(),
        );
    }
    Ok(BoardOrchestrator {
        tmux_window: board_window_name(&row),
        restarted_once: row.restarted_once || row.session_died,
        session_died: false,
        ..row
    })
}

/// `AskToRestartTheBoardOrchestrator`. Only the first request stamps and logs.
pub fn check_ask_board_orchestrator_restart(
    r: &impl StoreReads,
) -> Result<Option<BoardOrchestrator>, String> {
    let row = board_of(r)?;
    if row.tmux_window.is_empty() {
        return Err("the board orchestrator is not running; use board-orchestrator_open".into());
    }
    Ok(row.restart_asked_at.is_empty().then_some(row))
}

/// `EndBoardOrchestratorSession` (`died` false: the board ended it) and
/// `BoardOrchestratorWindowGone` (`died` true). The board ends no session
/// the operator opened except for a requested restart after its turn.
/// A window that went clears the open as well as the request.
pub fn check_end_board_orchestrator_session(
    r: &impl StoreReads,
    died: bool,
) -> Result<BoardOrchestrator, String> {
    let row = board_of(r)?;
    if row.tmux_window.is_empty() {
        return Err("the board orchestrator is not running".into());
    }
    // Both stamps use the same fixed-width UTC format.
    let restart_due = !row.restart_asked_at.is_empty() && row.last_turn_at > row.restart_asked_at;
    if !died && row.operator_opened && !restart_due {
        return Err(
            "the operator opened the board orchestrator; it stays until its window closes".into(),
        );
    }
    Ok(BoardOrchestrator {
        tmux_window: String::new(),
        session_died: died,
        operator_opened: row.operator_opened && !died,
        restart_asked_at: String::new(),
        ..row
    })
}

/// `OperatorOpensTheBoardOrchestrator`: the row once the operator opened it,
/// with a fresh restart budget when it was not running.
pub fn check_open_board_orchestrator(r: &impl StoreReads) -> Result<BoardOrchestrator, String> {
    let row = board_of(r)?;
    let restarted_once = row.restarted_once && !row.tmux_window.is_empty();
    Ok(BoardOrchestrator {
        operator_opened: true,
        restarted_once,
        ..row
    })
}

/// The board orchestrator a turn is reported for.
pub fn board_orchestrator_of_turn(
    r: &impl StoreReads,
    name: &str,
) -> Result<BoardOrchestrator, String> {
    r.board_orchestrator_named(name)
        .ok_or_else(|| format!("no board orchestrator is named {name}"))
}

/// Whether `item` is the open down item (`has_open_down_item`).
pub fn is_open_board_down_item(item: &WaitingItem) -> bool {
    item.epic_id == 0
        && item.resolved_at.is_empty()
        && item.about == BOARD_DOWN_ABOUT
        && item.options.is_none()
}

/// `BoardOrchestratorTurnClearsTheRestartFlag`: the row once its session
/// has completed a turn, and the open down item to resolve (B31).
/// `last_turn_at` and `resolved_at` are left for the caller.
pub fn check_board_orchestrator_turn(
    r: &impl StoreReads,
    row: BoardOrchestrator,
) -> Result<(BoardOrchestrator, Option<WaitingItem>), String> {
    if row.tmux_window.is_empty() {
        return Err("the board orchestrator is not running".into());
    }
    let down = r
        .items_of_epic(0)
        .into_iter()
        .find(is_open_board_down_item);
    Ok((
        BoardOrchestrator {
            restarted_once: false,
            ..row
        },
        down,
    ))
}

/// `BoardOrchestratorThatKeepsDyingWaitsForTheOperator`: the own item to
/// raise and its `raised` line, or `None` when the board orchestrator is not
/// down after a second death or such an item is already open. Its stamps are left for the caller; it notifies when raised (B22).
pub fn check_board_orchestrator_down_item(
    r: &impl StoreReads,
) -> Result<Option<(WaitingItem, BoardLogEntry)>, String> {
    board_of(r)?;
    let down = board_is_down(r);
    let open = r.items_of_epic(0).iter().any(is_open_board_down_item);
    if !down || open {
        return Ok(None);
    }
    let item = WaitingItem {
        id: 0,
        epic_id: 0,
        host: String::new(),
        task_id: 0,
        about: BOARD_DOWN_ABOUT.to_string(),
        tried: BOARD_DOWN_TRIED.to_string(),
        recommendation: BOARD_DOWN_RECOMMENDATION.to_string(),
        raised_at: String::new(),
        resolved_at: String::new(),
        options: None,
        answered_at: String::new(),
        answer_option: 0,
        answer_text: String::new(),
        answered_by: String::new(),
        answer_rule: String::new(),
        notified_at: String::new(),
    };
    let entry = board_log_entry(BOARD_LOG_RAISED, 0, 0, BOARD_DOWN_ABOUT);
    Ok(Some((item, entry)))
}

/// `board_is_down` (B22): there is no board orchestrator, or one that is
/// not live and whose restart is spent, so nothing starts it until the
/// operator opens it.
pub fn board_is_down(r: &impl StoreReads) -> bool {
    r.board_orchestrator()
        .is_none_or(|b| b.tmux_window.is_empty() && b.restarted_once && b.session_died)
}

/// The `notified_at` an item of an epic raised at `stamp` takes
/// (`orchestrators.allium: OrchestratorPassesOnToTheOperator`): `stamp`
/// while the board orchestrator is down, else none, for its pass-on or its
/// triage wait to set.
pub fn raise_notified_at(r: &impl StoreReads, stamp: &str) -> String {
    if board_is_down(r) {
        stamp.to_string()
    } else {
        String::new()
    }
}

/// `passed_on(item)`: the board log holds a pass-on of it.
pub fn passed_on(r: &impl StoreReads, item: &WaitingItem) -> bool {
    r.board_log_entries()
        .iter()
        .any(|e| e.kind == BOARD_LOG_PASSED_ON && e.item_id == item.id)
}

/// The text of the `answered` line for a dialog answer
/// (`BoardOrchestratorRecordsADialogAnswer`).
pub const BOARD_DIALOG_ANSWER_TEXT: &str = "the operator answered in its chat";

/// The `answered` line an answer by the board orchestrator writes in the
/// answer's own write: its rule, or that the operator answered in its
/// dialog. `None` for the operator's own answer.
pub fn board_answer_entry(item: &WaitingItem) -> Option<BoardLogEntry> {
    let text = match item.answered_by.as_str() {
        ANSWERED_BY_BOARD_ORCHESTRATOR => item.answer_rule.as_str(),
        ANSWERED_BY_OPERATOR_IN_BOARD_CHAT => BOARD_DIALOG_ANSWER_TEXT,
        _ => return None,
    };
    Some(board_log_entry(
        BOARD_LOG_ANSWERED,
        item.id,
        item.epic_id,
        text,
    ))
}

/// `BoardOrchestratorRaisesItsOwnItem`: the own item (no epic) to raise on
/// and its `raised` line, its stamps and the line's item id left for the
/// caller. It notifies when raised (B22).
pub fn check_raise_board_item(
    r: &impl StoreReads,
    about: &str,
    tried: &str,
    options: &[WaitingItemOption],
) -> Result<(WaitingItem, BoardLogEntry), String> {
    board_of(r)?;
    let about = required("what the item is about", about)?;
    let tried = required("what was tried", tried)?;
    let options = checked_options(options)?;
    let item = WaitingItem {
        id: 0,
        epic_id: 0,
        host: String::new(),
        task_id: 0,
        about: about.clone(),
        tried,
        recommendation: String::new(),
        raised_at: String::new(),
        resolved_at: String::new(),
        options: Some(options),
        answered_at: String::new(),
        answer_option: 0,
        answer_text: String::new(),
        answered_by: String::new(),
        answer_rule: String::new(),
        notified_at: String::new(),
    };
    let entry = board_log_entry(BOARD_LOG_RAISED, 0, 0, &about);
    Ok((item, entry))
}

/// `BoardOrchestratorPassesOn`: the item, its `passed_on` line with the
/// reason, and whether the pass-on notifies (the item has not notified yet).
pub fn check_pass_on_waiting_item(
    r: &impl StoreReads,
    id: i64,
    reason: &str,
) -> Result<(WaitingItem, BoardLogEntry, bool), String> {
    let item = check_resolve_waiting_item(r, id)?;
    if item.epic_id == 0 {
        return Err(format!(
            "waiting item {id} is the board orchestrator's own: it waits for the operator already"
        ));
    }
    if !item.answered_at.is_empty() {
        return Err(format!("waiting item {id} is already answered"));
    }
    if passed_on(r, &item) {
        return Err(format!("waiting item {id} is already passed on"));
    }
    let reason = required("the reason for the pass-on", reason)?;
    let entry = board_log_entry(BOARD_LOG_PASSED_ON, id, item.epic_id, &reason);
    let notifies = item.notified_at.is_empty();
    Ok((item, entry, notifies))
}

/// `BoardOrchestratorResolvesItsOwnItem`: the board orchestrator resolves
/// only its own item, once the operator answered it (B21).
pub fn check_board_resolve_item(r: &impl StoreReads, id: i64) -> Result<WaitingItem, String> {
    let item = check_resolve_waiting_item(r, id)?;
    if item.epic_id != 0 {
        return Err(format!(
            "waiting item {id} is of epic {}: its epic orchestrator resolves it",
            spacetimedb::Uuid::from_u128(item.epic_id)
        ));
    }
    if item.answered_at.is_empty() {
        return Err(format!(
            "waiting item {id} waits for the operator's answer"
        ));
    }
    Ok(item)
}

/// `TriageWaitRunsOut`: the item to stamp as notified, or `None` when the
/// board orchestrator triaged it meanwhile or it notified already.
pub fn check_triage_wait_ran_out(r: &impl StoreReads, id: i64) -> Result<Option<WaitingItem>, String> {
    let item = r
        .waiting_item(id)
        .ok_or_else(|| format!("waiting item {id} does not exist"))?;
    if item.epic_id == 0 {
        return Err(format!(
            "waiting item {id} is the board orchestrator's own: it notified when raised"
        ));
    }
    let due = item.resolved_at.is_empty()
        && item.answered_at.is_empty()
        && item.notified_at.is_empty()
        && !passed_on(r, &item);
    Ok(due.then_some(item))
}

/// The rows `visible_board_orchestrators` serves: the board orchestrator.
pub fn visible_board_orchestrators_of(r: &impl StoreReads) -> Vec<BoardOrchestrator> {
    r.board_orchestrator().into_iter().collect()
}

pub(crate) fn insert_board_log(ctx: &ReducerContext, entry: BoardLogEntry) {
    ctx.db.board_log().insert(BoardLogEntry {
        at: now(ctx),
        ..entry
    });
}

fn session_line(text: &str) -> BoardLogEntry {
    board_log_entry(BOARD_LOG_SESSION, 0, 0, text)
}

#[spacetimedb::reducer]
pub fn ensure_board_orchestrator(ctx: &ReducerContext) -> Result<(), String> {
    let seed = ctx.timestamp.to_micros_since_unix_epoch() as u64;
    if let Some(row) = check_ensure_board_orchestrator(ctx, seed)? {
        ctx.db.board_orchestrators().insert(row);
    }
    Ok(())
}

/// `resumed`: the board continues the conversation it last held (B30),
/// which the start's log line says.
#[spacetimedb::reducer]
pub fn start_board_orchestrator_session(ctx: &ReducerContext, resumed: bool) -> Result<(), String> {
    let row = check_start_board_orchestrator_session(ctx)?;
    insert_board_log(ctx, session_line(start_entry_text(resumed)));
    ctx.db.board_orchestrators().id().update(BoardOrchestrator {
        dispatch_session_id: Some(conversation_id(row.dispatch_session_id, resumed, || fresh_uuid(ctx))?),
        started_at: now(ctx),
        ..row
    });
    Ok(())
}

#[spacetimedb::reducer]
pub fn end_board_orchestrator_session(ctx: &ReducerContext, died: bool) -> Result<(), String> {
    let row = check_end_board_orchestrator_session(ctx, died)?;
    insert_board_log(ctx, session_line(end_entry_text(died)));
    ctx.db.board_orchestrators().id().update(row);
    Ok(())
}

#[spacetimedb::reducer]
pub fn ask_board_orchestrator_restart(ctx: &ReducerContext) -> Result<(), String> {
    if let Some(row) = check_ask_board_orchestrator_restart(ctx)? {
        insert_board_log(ctx, session_line(RESTART_ASKED));
        ctx.db.board_orchestrators().id().update(BoardOrchestrator {
            restart_asked_at: now(ctx),
            ..row
        });
    }
    Ok(())
}

#[spacetimedb::reducer]
pub fn open_board_orchestrator(ctx: &ReducerContext) -> Result<(), String> {
    let row = check_open_board_orchestrator(ctx)?;
    ctx.db.board_orchestrators().id().update(row);
    Ok(())
}

#[spacetimedb::reducer]
pub fn board_orchestrator_turn_completed(ctx: &ReducerContext, name: String) -> Result<(), String> {
    complete_board_turn(ctx, board_orchestrator_of_turn(ctx, &name)?)
}

pub(crate) fn complete_board_turn(ctx: &ReducerContext, row: BoardOrchestrator) -> Result<(), String> {
    let (row, down) = check_board_orchestrator_turn(ctx, row)?;
    let stamp = now(ctx);
    if let Some(item) = down {
        ctx.db.waiting_items().id().update(WaitingItem {
            resolved_at: stamp.clone(),
            ..item
        });
    }
    ctx.db.board_orchestrators().id().update(BoardOrchestrator {
        last_turn_at: stamp,
        ..row
    });
    Ok(())
}

#[spacetimedb::reducer]
pub fn raise_board_orchestrator_down_item(ctx: &ReducerContext) -> Result<(), String> {
    if let Some((item, entry)) = check_board_orchestrator_down_item(ctx)? {
        let stamp = now(ctx);
        let item = ctx.db.waiting_items().insert(WaitingItem {
            raised_at: stamp.clone(),
            notified_at: stamp,
            ..item
        });
        insert_board_log(
            ctx,
            BoardLogEntry {
                item_id: item.id,
                ..entry
            },
        );
    }
    Ok(())
}

/// The board orchestrator's own item; the new item's id is read back by the
/// caller.
#[spacetimedb::reducer]
pub fn raise_board_orchestrator_item(
    ctx: &ReducerContext,
    about: String,
    tried: String,
    options: Vec<WaitingItemOption>,
) -> Result<(), String> {
    let (item, entry) = check_raise_board_item(ctx, &about, &tried, &options)?;
    let stamp = now(ctx);
    let item = ctx.db.waiting_items().insert(WaitingItem {
        raised_at: stamp.clone(),
        notified_at: stamp,
        ..item
    });
    insert_board_log(
        ctx,
        BoardLogEntry {
            item_id: item.id,
            ..entry
        },
    );
    Ok(())
}

#[spacetimedb::reducer]
pub fn pass_on_waiting_item(
    ctx: &ReducerContext,
    id: i64,
    reason: String,
) -> Result<(), String> {
    let (item, entry, notifies) = check_pass_on_waiting_item(ctx, id, &reason)?;
    if notifies {
        ctx.db.waiting_items().id().update(WaitingItem {
            notified_at: now(ctx),
            ..item
        });
    }
    insert_board_log(ctx, entry);
    Ok(())
}

#[spacetimedb::reducer]
pub fn board_orchestrator_resolve_item(ctx: &ReducerContext, id: i64) -> Result<(), String> {
    let item = check_board_resolve_item(ctx, id)?;
    ctx.db.waiting_items().id().update(WaitingItem {
        resolved_at: now(ctx),
        ..item
    });
    Ok(())
}

#[spacetimedb::reducer]
pub fn triage_wait_ran_out(ctx: &ReducerContext, id: i64) -> Result<(), String> {
    if let Some(item) = check_triage_wait_ran_out(ctx, id)? {
        ctx.db.waiting_items().id().update(WaitingItem {
            notified_at: now(ctx),
            ..item
        });
    }
    Ok(())
}
