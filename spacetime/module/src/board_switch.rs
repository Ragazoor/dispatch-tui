//! The board orchestrator manages the epic orchestrators
//! (`board-orchestrator.allium`: BoardOrchestratorSwitchesOn,
//! BoardOrchestratorSwitchesOff, BoardOrchestratorRestartsAnOrchestrator,
//! BoardOrchestratorResolvesTheDownItem).
//!
//! The limit and the hide-list are the board's: `orchestrator-switch_set`
//! reads them before it calls [`board_switch_orchestrator_on`] and says
//! whether the limit is full. Everything else is decided here. The checks are
//! pure over [`StoreReads`], so `MemoryReducerCaller` calls the same
//! functions.

use super::*;

pub const BOARD_RESTARTED_TEXT: &str = "restarted once more";

/// `epic_label(epic)`.
fn epic_label(r: &impl StoreReads, epic_id: u128) -> String {
    let title = r.epic(epic_id).map(|e| e.title).unwrap_or_default();
    format!("epic #{} ({title})", spacetimedb::Uuid::from_u128(epic_id))
}

/// `limit_full_about(epic)`.
pub fn limit_full_about(r: &impl StoreReads, epic_id: u128) -> String {
    format!(
        "limit full: no slot to switch on the orchestrator of {}",
        epic_label(r, epic_id)
    )
}

/// `open_items_about(epic)`.
pub fn open_items_about(r: &impl StoreReads, epic_id: u128) -> String {
    format!(
        "{} has open items; switching its orchestrator off would resolve them unanswered",
        epic_label(r, epic_id)
    )
}

/// `no_summary_about(epic)`.
pub fn no_summary_about(r: &impl StoreReads, epic_id: u128) -> String {
    format!(
        "{} is finished with no closing summary; switch its orchestrator off without one?",
        epic_label(r, epic_id)
    )
}

pub(crate) fn option(label: &str, leads_to: &str, recommended: bool) -> WaitingItemOption {
    WaitingItemOption {
        label: label.to_string(),
        leads_to: leads_to.to_string(),
        recommended,
    }
}

/// `limit_full_options`.
pub fn limit_full_options() -> Vec<WaitingItemOption> {
    vec![
        option(
            "Wait for a slot",
            "the board orchestrator switches it on when a slot frees",
            true,
        ),
        option(
            "Switch it on anyway",
            "you switch it on from the epic's edit form",
            false,
        ),
    ]
}

/// `switch_off_options`.
pub fn switch_off_options() -> Vec<WaitingItemOption> {
    vec![
        option("Leave it on", "its orchestrator stays on", true),
        option(
            "I will switch it off",
            "you switch it off from the epic's edit form",
            false,
        ),
    ]
}

/// `has_open_own_item(about)`: the open own item with exactly this about
/// text.
pub fn open_own_item(r: &impl StoreReads, about: &str) -> Option<WaitingItem> {
    r.items_of_epic(0)
        .into_iter()
        .find(|i| i.resolved_at.is_empty() && i.about == about)
}

/// What a board switch write does.
pub enum BoardSwitchWrite {
    /// The switch row to insert (on) or delete (off), and its log line.
    On(HostOrchestration, BoardLogEntry),
    Off(HostOrchestration, BoardLogEntry),
    /// The own item to raise and its `raised` line, its stamps and the
    /// line's item id left for the caller.
    Raise(WaitingItem, BoardLogEntry),
    /// Such an item is already open: nothing is written.
    AlreadyWaiting,
}

fn own_item(
    r: &impl StoreReads,
    about: String,
    tried: &str,
    options: Vec<WaitingItemOption>,
) -> Result<BoardSwitchWrite, String> {
    if open_own_item(r, &about).is_some() {
        return Ok(BoardSwitchWrite::AlreadyWaiting);
    }
    let (item, entry) = check_raise_board_item(r, &about, tried, &options)?;
    Ok(BoardSwitchWrite::Raise(item, entry))
}

fn reason_of(reason: &str) -> Result<String, String> {
    let reason = reason.trim();
    if reason.is_empty() {
        return Err("the board orchestrator gives a reason for each switch".into());
    }
    Ok(reason.to_string())
}

/// `BoardOrchestratorSwitchesOn`: switch on `epic_id` with the
/// default start rule and limit, or, when the board found its limit full,
/// raise the limit-full item.
pub fn check_board_switch_on(
    r: &impl StoreReads,
    epic_id: u128,
    reason: &str,
    limit_full: bool,
) -> Result<BoardSwitchWrite, String> {
    let reason = reason_of(reason)?;
    let row = check_switch_orchestrator_on(r, epic_id, None, None)?;
    if limit_full {
        return own_item(
            r,
            limit_full_about(r, epic_id),
            &reason,
            limit_full_options(),
        );
    }
    let entry = board_log_entry(BOARD_LOG_SWITCHED_ON, 0, epic_id, &reason);
    Ok(BoardSwitchWrite::On(row, entry))
}

/// `summary_recorded(epic)`: the epic is done and its orchestrator logged a
/// summary at or after the epic's last move to done.
fn summary_recorded(r: &impl StoreReads, epic: &Epic, switch: &HostOrchestration) -> bool {
    let closed_at = if switch.last_closed_at.is_empty() {
        &epic.completed_at // A switch from before the upgrade.
    } else {
        &switch.last_closed_at
    };
    epic.status == DONE
        && r.log_of_epic(epic.id)
            .iter()
            .any(|e| e.kind == LOG_SUMMARY && e.at.as_str() >= closed_at.as_str())
}

/// `BoardOrchestratorSwitchesOff`: switch off `epic_id`, or
/// raise the item that asks the operator.
pub fn check_board_switch_off(
    r: &impl StoreReads,
    epic_id: u128,
    restructure: bool,
    reason: &str,
) -> Result<BoardSwitchWrite, String> {
    let reason = reason_of(reason)?;
    let switch = check_switch_orchestrator_off(r, epic_id)?;
    let epic = r
        .epic(epic_id)
        .ok_or_else(|| format!("epic {} does not exist", spacetimedb::Uuid::from_u128(epic_id)))?;
    let done = epic.status == DONE;
    let id = spacetimedb::Uuid::from_u128(epic_id);
    if !done && !restructure {
        return Err(format!(
            "epic {id} is not finished: switch it off as part of a restructuring move (restructure true), or wait until it is done"
        ));
    }
    let summary = summary_recorded(r, &epic, &switch);
    let live = r
        .orchestrators_of_epic(epic_id)
        .iter()
        .any(|o| !o.tmux_window.is_empty());
    if done && !summary && (live || switch.closing_pending) {
        return Err(format!(
            "epic {id}'s orchestrator has a pending or live closing run: wait for its closing summary"
        ));
    }
    let open = r
        .items_of_epic(epic_id)
        .iter()
        .any(|i| i.resolved_at.is_empty());
    if open {
        return own_item(
            r,
            open_items_about(r, epic_id),
            &reason,
            switch_off_options(),
        );
    }
    if done && !summary {
        return own_item(
            r,
            no_summary_about(r, epic_id),
            "no orchestrator session ran to record the summary",
            switch_off_options(),
        );
    }
    let entry = board_log_entry(BOARD_LOG_SWITCHED_OFF, 0, epic_id, &reason);
    Ok(BoardSwitchWrite::Off(switch, entry))
}

/// `worked_since_board_restart(o)`: a turn completed since the board
/// orchestrator's restart, which clears `last_turn_at`.
pub fn worked_since_board_restart(o: &Orchestrator) -> bool {
    !o.last_turn_at.is_empty()
}

/// `BoardOrchestratorRestartsAnOrchestrator`: the row once restarted once
/// more, and its `restarted` line, its `at` left for the caller.
pub fn check_board_restart_orchestrator(
    r: &impl StoreReads,
    id: i64,
) -> Result<(Orchestrator, BoardLogEntry), String> {
    let row = existing_orchestrator(r, id)?;
    if !row.tmux_window.is_empty() {
        return Err(format!(
            "the orchestrator of epic {} is running",
            spacetimedb::Uuid::from_u128(row.epic_id)
        ));
    }
    if !(row.restarted_once && row.session_died) {
        return Err(format!(
            "the orchestrator of epic {} has not died twice in a row: the board restarts it once itself",
            spacetimedb::Uuid::from_u128(row.epic_id)
        ));
    }
    if row.board_restarted && !worked_since_board_restart(&row) {
        return Err(format!(
            "the board orchestrator restarted the orchestrator of epic {} once already; pass its item on",
            spacetimedb::Uuid::from_u128(row.epic_id)
        ));
    }
    let entry = board_log_entry(BOARD_LOG_RESTARTED, 0, row.epic_id, BOARD_RESTARTED_TEXT);
    Ok((
        Orchestrator {
            board_restarted: true,
            restarted_once: false,
            last_turn_at: String::new(),
            ..row
        },
        entry,
    ))
}

/// `BoardOrchestratorResolvesTheDownItem`: the keeps-dying item to resolve
/// and its orchestrator with `board_restarted` cleared. `resolved_at` is
/// left for the caller.
pub fn check_board_resolve_down_item(
    r: &impl StoreReads,
    id: i64,
) -> Result<(WaitingItem, Orchestrator), String> {
    let item = check_resolve_waiting_item(r, id)?;
    if item.epic_id == 0 || item.task_id != 0 || item.about != DOWN_ABOUT {
        return Err(format!(
            "waiting item {id} is not an orchestrator's keeps-dying item"
        ));
    }
    let o = r
        .orchestrators_of_epic(item.epic_id)
        .into_iter()
        .min_by_key(|o| o.id)
        .ok_or_else(|| format!("epic {} has no orchestrator for item {id}", spacetimedb::Uuid::from_u128(item.epic_id)))?;
    if !o.board_restarted {
        return Err(format!(
            "you did not restart the orchestrator of epic {}: its orchestrator or the operator resolves item {id}",
            spacetimedb::Uuid::from_u128(item.epic_id)
        ));
    }
    if !worked_since_board_restart(&o) {
        return Err(format!(
            "the orchestrator of epic {} has completed no turn since you restarted it",
            spacetimedb::Uuid::from_u128(item.epic_id)
        ));
    }
    Ok((
        item,
        Orchestrator {
            board_restarted: false,
            ..o
        },
    ))
}

fn write_board_switch(ctx: &ReducerContext, write: BoardSwitchWrite) {
    match write {
        BoardSwitchWrite::On(row, entry) => {
            ctx.db.host_orchestrations().insert(HostOrchestration {
                switched_on_at: now(ctx),
                ..row
            });
            insert_board_log(ctx, entry);
        }
        BoardSwitchWrite::Off(row, entry) => {
            delete_orchestration(ctx, &row);
            insert_board_log(ctx, entry);
        }
        BoardSwitchWrite::Raise(item, entry) => {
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
        BoardSwitchWrite::AlreadyWaiting => {}
    }
}

/// `limit_full`: the board found `slots_taken` at the limit.
#[spacetimedb::reducer]
pub fn board_switch_orchestrator_on(
    ctx: &ReducerContext,
    epic_id: u128,
    reason: String,
    limit_full: bool,
) -> Result<(), String> {
    let write = check_board_switch_on(ctx, epic_id, &reason, limit_full)?;
    write_board_switch(ctx, write);
    Ok(())
}

#[spacetimedb::reducer]
pub fn board_switch_orchestrator_off(
    ctx: &ReducerContext,
    epic_id: u128,
    restructure: bool,
    reason: String,
) -> Result<(), String> {
    let write = check_board_switch_off(ctx, epic_id, restructure, &reason)?;
    write_board_switch(ctx, write);
    Ok(())
}

#[spacetimedb::reducer]
pub fn board_restart_orchestrator(ctx: &ReducerContext, id: i64) -> Result<(), String> {
    let (row, entry) = check_board_restart_orchestrator(ctx, id)?;
    ctx.db.orchestrators().id().update(row);
    insert_board_log(ctx, entry);
    Ok(())
}

#[spacetimedb::reducer]
pub fn board_resolve_down_item(ctx: &ReducerContext, id: i64) -> Result<(), String> {
    let (item, row) = check_board_resolve_down_item(ctx, id)?;
    ctx.db.waiting_items().id().update(WaitingItem {
        resolved_at: now(ctx),
        ..item
    });
    ctx.db.orchestrators().id().update(row);
    Ok(())
}
