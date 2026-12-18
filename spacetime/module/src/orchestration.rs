//! The orchestrator switch on an epic and the ready mark on a backlog task
//! (`core.allium: EpicOrchestration`, `ReadyMark`).
//!
//! The checks are pure over [`StoreReads`], so `MemoryReducerCaller` calls
//! the same functions and the two cannot disagree about a verdict or its
//! wording.

use super::*;

pub const START_RULE_MARKED_ONLY: &str = "marked_only";
pub const START_RULE_MAY_MARK_READY: &str = "may_mark_ready";
pub const READY_MARKER_OPERATOR: &str = "operator";
pub const READY_MARKER_AGENT: &str = "agent";
/// `core.allium: config.orchestrator_max_parallel`, the limit of a switch
/// whose `max_parallel` is `0` (none of its own).
pub const DEFAULT_ORCHESTRATOR_LIMIT: i64 = 3;

fn check_start_rule(rule: &str) -> Result<(), String> {
    match rule {
        START_RULE_MARKED_ONLY | START_RULE_MAY_MARK_READY => Ok(()),
        other => Err(format!(
            "unknown start rule {other:?}: expected {START_RULE_MARKED_ONLY} or {START_RULE_MAY_MARK_READY}"
        )),
    }
}

fn check_max_parallel(max_parallel: i64) -> Result<(), String> {
    if max_parallel < 1 {
        return Err("the limit must be at least 1".into());
    }
    Ok(())
}

/// `orchestrators.allium`'s `covering(epic)`: the switch on `epic_id` or
/// on its nearest ancestor that has one. `0` (no epic) has none. A chain
/// that names a missing epic, or runs deeper than [`MAX_EPIC_DEPTH`], is
/// refused.
pub fn covering_orchestration(
    r: &impl StoreReads,
    epic_id: u128,
) -> Result<Option<HostOrchestration>, String> {
    let mut found = None;
    walk_up(r, epic_id, |id| {
        found = r.orchestration_of(id);
        found.is_some()
    })?;
    Ok(found)
}

/// Visit `epic_id` and then each epic above it until `stop` says so or
/// the root is passed, refusing a chain that names a missing epic or runs
/// too deep.
fn walk_up(
    r: &impl StoreReads,
    epic_id: u128,
    mut stop: impl FnMut(u128) -> bool,
) -> Result<(), String> {
    let mut next = epic_id;
    for _ in 0..MAX_EPIC_DEPTH {
        if next == 0 || stop(next) {
            return Ok(());
        }
        next = r
            .epic(next)
            .ok_or_else(|| format!("epic {} above epic {} does not exist",spacetimedb::Uuid::from_u128(next),spacetimedb::Uuid::from_u128(epic_id)))?
            .parent_epic_id;
    }
    Err(format!(
        "epic {epic_id}'s parent chain runs deeper than {MAX_EPIC_DEPTH} epics"
    ))
}

/// `core.allium: EpicOrchestration.limit`.
pub fn orchestration_limit(o: &HostOrchestration) -> i64 {
    if o.max_parallel > 0 {
        o.max_parallel
    } else {
        DEFAULT_ORCHESTRATOR_LIMIT
    }
}

/// `orchestrators.allium`'s `running_tasks(epic)`, counted: the running
/// tasks of `epic_id`'s subtree whose current agent has a window or is
/// still being started.
pub fn running_count(r: &impl StoreReads, epic_id: u128) -> i64 {
    let subtree: std::collections::BTreeSet<u128> = std::iter::once(epic_id)
        .chain(descendant_epic_ids(r, epic_id))
        .collect();
    let holds_a_slot = |a: &Agent| {
        a.state == AGENT_CURRENT
            && r.task(a.task_id)
                .is_some_and(|t| t.status == RUNNING && subtree.contains(&t.epic_id))
            && (!a.tmux_window.is_empty() || has_open_dispatch_request(r, a.task_id))
    };
    let held = r.all_agents().iter().filter(|a| holds_a_slot(a)).count();
    i64::try_from(held).unwrap_or(i64::MAX)
}

/// `store-split.allium: RequestDispatch`'s limit: a start of `task` is
/// refused while the epic that covers it already runs its limit.
pub fn check_start_limit(r: &impl StoreReads, task: &Task) -> Result<(), String> {
    let Some(orchestration) = covering_orchestration(r, task.epic_id)? else {
        return Ok(());
    };
    let limit = orchestration_limit(&orchestration);
    let running = running_count(r, orchestration.epic_id);
    if running >= limit {
        return Err(format!(
            "epic {} already runs {running} of {limit} tasks",
            spacetimedb::Uuid::from_u128(orchestration.epic_id)
        ));
    }
    Ok(())
}

/// Every epic id under `root`, `root` itself excluded, ascending.
pub(crate) fn descendant_epic_ids(r: &impl StoreReads, root: u128) -> Vec<u128> {
    let mut seen = std::collections::BTreeSet::new();
    let mut pending = vec![root];
    while let Some(id) = pending.pop() {
        for child in r.epics_under(id) {
            if child.id != root && seen.insert(child.id) {
                pending.push(child.id);
            }
        }
    }
    seen.into_iter().collect()
}

fn named(r: &impl StoreReads, epic_id: u128) -> String {
    let title = r.epic(epic_id).map(|e| e.title).unwrap_or_default();
    format!("epic {} ({title})", spacetimedb::Uuid::from_u128(epic_id))
}

/// `orchestrators.allium: SwitchOrchestratorOn`'s refusals, and the row it
/// writes, its `switched_on_at` and id left for the store.
pub fn check_switch_orchestrator_on(
    r: &impl StoreReads,
    epic_id: u128,
    start_rule: Option<&str>,
    max_parallel: Option<i64>,
) -> Result<HostOrchestration, String> {
    let epic = r
        .epic(epic_id)
        .ok_or_else(|| format!("epic {} does not exist", spacetimedb::Uuid::from_u128(epic_id)))?;
    if r.orchestration_of(epic_id).is_some() {
        return Err(format!("epic {} already has an orchestrator", spacetimedb::Uuid::from_u128(epic_id)));
    }
    let start_rule = start_rule.unwrap_or(START_RULE_MAY_MARK_READY);
    check_start_rule(start_rule)?;
    if let Some(n) = max_parallel {
        check_max_parallel(n)?;
    }
    if let Some(above) = covering_orchestration(r, epic.parent_epic_id)? {
        return Err(format!(
            "{} above this one has an orchestrator",
            named(r, above.epic_id)
        ));
    }
    if let Some(below) = descendant_epic_ids(r, epic_id)
        .into_iter()
        .find(|id| r.orchestration_of(*id).is_some())
    {
        return Err(format!(
            "{} below this one has an orchestrator",
            named(r, below)
        ));
    }
    Ok(HostOrchestration {
        id: 0,
        epic_id,
        host: String::new(),
        start_rule: start_rule.to_string(),
        max_parallel: max_parallel.unwrap_or(0),
        switched_on_at: String::new(),
        last_closed_at: String::new(),
        closing_pending: false,
    })
}

fn require_orchestration(r: &impl StoreReads, epic_id: u128) -> Result<HostOrchestration, String> {
    r.orchestration_of(epic_id)
        .ok_or_else(|| format!("epic {} has no orchestrator", spacetimedb::Uuid::from_u128(epic_id)))
}

/// `orchestrators.allium: ChangeOrchestratorSettings`: the switch as it will
/// be stored.
pub fn check_change_orchestrator_settings(
    r: &impl StoreReads,
    epic_id: u128,
    start_rule: Option<&str>,
    max_parallel: Option<i64>,
) -> Result<HostOrchestration, String> {
    let mut row = require_orchestration(r, epic_id)?;
    if let Some(rule) = start_rule {
        check_start_rule(rule)?;
        row.start_rule = rule.to_string();
    }
    if let Some(n) = max_parallel {
        if n != 0 {
            check_max_parallel(n)?;
        }
        row.max_parallel = n;
    }
    Ok(row)
}

/// `orchestrators.allium: SwitchOrchestratorOff`'s refusal.
pub fn check_switch_orchestrator_off(r: &impl StoreReads, epic_id: u128) -> Result<HostOrchestration, String> {
    require_orchestration(r, epic_id)
}

/// `epics.allium: ReparentingKeepsOneOrchestratorOnAPath`: the switches in
/// `epic_id`'s subtree, itself included, that go off when it lands under
/// `new_parent`: every one, when `new_parent` or an epic above it is
/// orchestrated.
pub fn switches_off_on_reparent(
    r: &impl StoreReads,
    epic_id: u128,
    new_parent: u128,
) -> Result<Vec<HostOrchestration>, String> {
    if covering_orchestration(r, new_parent)?.is_none() {
        return Ok(Vec::new());
    }
    Ok(std::iter::once(epic_id)
        .chain(descendant_epic_ids(r, epic_id))
        .flat_map(|id| r.orchestrations_of_epic(id))
        .collect())
}

/// `tasks.allium: MarkTaskReady`: the mark to write, or `None` when the task
/// is already ready. `agent_name` is `""` for none; `marked_at` is left for
/// the caller to stamp.
pub fn check_mark_task_ready(
    r: &impl StoreReads,
    task_id: u128,
    marked_by: &str,
    agent_name: &str,
) -> Result<Option<ReadyMark>, String> {
    let task = r
        .task(task_id)
        .ok_or_else(|| format!("task {} not found", spacetimedb::Uuid::from_u128(task_id)))?;
    if task.status != BACKLOG {
        return Err("only a backlog task can be marked ready".into());
    }
    let named_agent = !agent_name.trim().is_empty();
    match marked_by {
        READY_MARKER_AGENT if !named_agent => {
            return Err("an agent's ready mark names the agent".into())
        }
        READY_MARKER_OPERATOR if named_agent => {
            return Err("the operator's ready mark names no agent".into())
        }
        READY_MARKER_AGENT if !name_taken(r, agent_name.trim()) => {
            return Err(format!(
                "no agent is named {}; an agent's ready mark names the agent",
                agent_name.trim()
            ))
        }
        READY_MARKER_AGENT | READY_MARKER_OPERATOR => {}
        other => {
            return Err(format!(
                "unknown marker {other:?}: expected {READY_MARKER_OPERATOR} or {READY_MARKER_AGENT}"
            ))
        }
    }
    if marked_by == READY_MARKER_AGENT {
        let name = agent_name.trim();
        let owner = r.orchestrator_named(name);
        if owner.is_some() || r.board_orchestrator_named(name).is_some() {
            let switch = covering_orchestration(r, task.epic_id)?
                .ok_or("no covering start rule allows this orchestrator to mark tasks ready")?;
            if owner.is_some_and(|o| o.epic_id != switch.epic_id) {
                return Err("an epic orchestrator may mark tasks ready only in its own subtree".into());
            }
            // Existing switches may still carry the retired spelling.
            if !matches!(switch.start_rule.as_str(), START_RULE_MAY_MARK_READY | "everything") {
                return Err(format!("start rule {} does not allow orchestrators to mark tasks ready", switch.start_rule));
            }
        }
    }
    if r.ready_mark_of(task_id).is_some() {
        return Ok(None);
    }
    Ok(Some(ReadyMark {
        task_id,
        marked_by: marked_by.to_string(),
        agent_name: agent_name.trim().to_string(),
        marked_at: String::new(),
    }))
}

/// `tasks.allium: ClearReadyMark`'s refusal.
pub fn check_clear_ready_mark(r: &impl StoreReads, task_id: u128) -> Result<(), String> {
    r.task(task_id)
        .map(|_| ())
        .ok_or_else(|| format!("task {} not found", spacetimedb::Uuid::from_u128(task_id)))
}

/// `tasks.allium: LeavingBacklogDropsTheReadyMark`'s trigger.
pub fn leaves_backlog(prior_status: &str, status: &str) -> bool {
    prior_status == BACKLOG && status != BACKLOG
}

/// [`SwitchChange::kind`] values.
pub const SWITCH_ON: &str = "on";
pub const SWITCH_OFF: &str = "off";
pub const SWITCH_SETTINGS: &str = "settings";

/// What an epic editor save asks of the epic's orchestrator switch (`epics.allium: EditEpicIsOneTransaction`): `kind` is
/// [`SWITCH_ON`], [`SWITCH_OFF`] or [`SWITCH_SETTINGS`]; the rule and limit
/// are those of [`switch_orchestrator_on`] or [`change_orchestrator_settings`].
#[derive(spacetimedb::SpacetimeType, Clone, Debug, PartialEq, Eq)]
pub struct SwitchChange {
    pub kind: String,
    pub start_rule: Option<String>,
    pub max_parallel: Option<i64>,
}

/// The row write a [`SwitchChange`] makes once its checks pass.
pub enum SwitchWrite {
    Insert(HostOrchestration),
    Update(HostOrchestration),
    Delete(HostOrchestration),
}

/// A [`SwitchChange`]'s refusals, which are those of the reducer that makes
/// the same change alone.
pub fn check_switch_change(
    r: &impl StoreReads,
    epic_id: u128,
    change: &SwitchChange,
) -> Result<SwitchWrite, String> {
    let rule = change.start_rule.as_deref();
    match change.kind.as_str() {
        SWITCH_ON => check_switch_orchestrator_on(r, epic_id, rule, change.max_parallel)
            .map(SwitchWrite::Insert),
        SWITCH_OFF => check_switch_orchestrator_off(r, epic_id).map(SwitchWrite::Delete),
        SWITCH_SETTINGS => {
            check_change_orchestrator_settings(r, epic_id, rule, change.max_parallel)
                .map(SwitchWrite::Update)
        }
        other => Err(format!(
            "unknown switch change {other:?}: expected {SWITCH_ON}, {SWITCH_OFF} or {SWITCH_SETTINGS}"
        )),
    }
}


pub(crate) fn apply_switch_change(
    ctx: &ReducerContext,
    epic_id: u128,
    change: &SwitchChange,
) -> Result<(), String> {
    write_switch(ctx, check_switch_change(ctx, epic_id, change)?);
    Ok(())
}

fn write_switch(ctx: &ReducerContext, write: SwitchWrite) {
    match write {
        SwitchWrite::Insert(row) => {
            ctx.db.host_orchestrations().insert(HostOrchestration {
                switched_on_at: now(ctx),
                ..row
            });
        }
        SwitchWrite::Update(row) => {
            ctx.db.host_orchestrations().id().update(row);
        }
        SwitchWrite::Delete(row) => delete_orchestration(ctx, &row),
    }
}

#[spacetimedb::reducer]
pub fn switch_orchestrator_on(
    ctx: &ReducerContext,
    epic_id: u128,
    start_rule: Option<String>,
    max_parallel: Option<i64>,
) -> Result<(), String> {
    let row = check_switch_orchestrator_on(ctx, epic_id, start_rule.as_deref(), max_parallel)?;
    write_switch(ctx, SwitchWrite::Insert(row));
    Ok(())
}

#[spacetimedb::reducer]
pub fn change_orchestrator_settings(
    ctx: &ReducerContext,
    epic_id: u128,
    start_rule: Option<String>,
    max_parallel: Option<i64>,
) -> Result<(), String> {
    let row = check_change_orchestrator_settings(ctx, epic_id, start_rule.as_deref(), max_parallel)?;
    write_switch(ctx, SwitchWrite::Update(row));
    Ok(())
}

#[spacetimedb::reducer]
pub fn switch_orchestrator_off(ctx: &ReducerContext, epic_id: u128) -> Result<(), String> {
    let row = check_switch_orchestrator_off(ctx, epic_id)?;
    write_switch(ctx, SwitchWrite::Delete(row));
    Ok(())
}

#[spacetimedb::reducer]
pub fn mark_task_ready(
    ctx: &ReducerContext,
    task_id: u128,
    marked_by: String,
    agent_name: String,
) -> Result<(), String> {
    if let Some(row) = check_mark_task_ready(ctx, task_id, &marked_by, &agent_name)? {
        let actor = ready_mark_actor(
            &row.marked_by,
            &row.agent_name,
            ctx.orchestrator_named(&row.agent_name).is_some(),
        );
        ctx.db.ready_marks().insert(ReadyMark {
            marked_at: now(ctx),
            ..row
        });
        record_ready_change(ctx, task_id, true, &actor);
    }
    Ok(())
}

#[spacetimedb::reducer]
pub fn clear_ready_mark(ctx: &ReducerContext, task_id: u128, actor: String) -> Result<(), String> {
    validate_actor(ctx, &actor)?;
    check_clear_ready_mark(ctx, task_id)?;
    if ctx.db.ready_marks().task_id().find(task_id).is_some() {
        delete_ready_mark(ctx, task_id);
        record_ready_change(ctx, task_id, false, &actor);
    }
    Ok(())
}

pub(crate) fn delete_ready_mark(ctx: &ReducerContext, task_id: u128) {
    ctx.db.ready_marks().task_id().delete(task_id);
}

/// `SwitchOrchestratorOff`: the epic's orchestrator and its open items go
/// with the switch.
/// Every switch row of the epic goes, not only `switch`: an older store
/// can hold more than one.
pub(crate) fn delete_orchestration(ctx: &ReducerContext, switch: &HostOrchestration) {
    resolve_items_of_epic(ctx, switch.epic_id);
    for row in ctx.orchestrations_of_epic(switch.epic_id) {
        ctx.db.host_orchestrations().id().delete(row.id);
    }
    delete_orchestrators_of(ctx, switch.epic_id);
}

/// `DeleteEpic`'s switch-off: every switch row of the epic.
pub(crate) fn delete_orchestrations_of_epic(ctx: &ReducerContext, epic_id: u128) {
    if let Some(switch) = ctx.orchestration_of(epic_id) {
        delete_orchestration(ctx, &switch);
    }
}

/// Called by every task write that can move a status.
pub(crate) fn drop_ready_mark_on_leaving_backlog(ctx: &ReducerContext, prior: &Task, next: &Task) {
    if leaves_backlog(&prior.status, &next.status) {
        delete_ready_mark(ctx, next.id);
    }
}

/// Called after an epic's parent changed.
pub(crate) fn switch_off_on_reparent(
    ctx: &ReducerContext,
    epic_id: u128,
    new_parent: u128,
) -> Result<(), String> {
    for switch in switches_off_on_reparent(ctx, epic_id, new_parent)? {
        delete_orchestration(ctx, &switch);
    }
    Ok(())
}

pub fn orchestrations_served(r: &impl StoreReads) -> Vec<HostOrchestration> {
    rows_about_every_epic(r, |e| r.orchestrations_of_epic(e), |o| o.id)
}
