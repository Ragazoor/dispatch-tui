//! The orchestrator switch on an epic and the ready mark on a backlog task
//! (`core.allium: EpicOrchestration`, `ReadyMark`).
//!
//! The checks are pure over [`StoreReads`], so `MemoryReducerCaller` calls
//! the same functions and the two cannot disagree about a verdict or its
//! wording.

use super::*;

pub const START_RULE_MARKED_ONLY: &str = "marked_only";
pub const START_RULE_EVERYTHING: &str = "everything";
pub const READY_MARKER_OPERATOR: &str = "operator";
pub const READY_MARKER_AGENT: &str = "agent";
/// `core.allium: config.orchestrator_max_parallel`, the limit of a switch
/// whose `max_parallel` is `0` (none of its own).
pub const DEFAULT_ORCHESTRATOR_LIMIT: i64 = 3;

fn check_start_rule(rule: &str) -> Result<(), String> {
    match rule {
        START_RULE_MARKED_ONLY | START_RULE_EVERYTHING => Ok(()),
        other => Err(format!(
            "unknown start rule {other:?}: expected {START_RULE_MARKED_ONLY} or {START_RULE_EVERYTHING}"
        )),
    }
}

fn check_max_parallel(max_parallel: i64) -> Result<(), String> {
    if max_parallel < 1 {
        return Err("the limit must be at least 1".into());
    }
    Ok(())
}

/// `orchestrators.allium`'s `covering(epic)`: the switch on `epic_id` or on
/// its nearest ancestor that has one. `0` (no epic) has none. A chain that
/// names a missing epic, or runs deeper than [`MAX_EPIC_DEPTH`], is refused.
pub fn covering_orchestration(
    r: &impl StoreReads,
    epic_id: i64,
) -> Result<Option<EpicOrchestration>, String> {
    let mut next = epic_id;
    for _ in 0..MAX_EPIC_DEPTH {
        if next == 0 {
            return Ok(None);
        }
        if let Some(found) = r.orchestration_of(next) {
            return Ok(Some(found));
        }
        next = r
            .epic(next)
            .ok_or_else(|| format!("epic {next} above epic {epic_id} does not exist"))?
            .parent_epic_id;
    }
    Err(format!(
        "epic {epic_id}'s parent chain runs deeper than {MAX_EPIC_DEPTH} epics"
    ))
}

/// `core.allium: EpicOrchestration.limit`.
pub fn orchestration_limit(o: &EpicOrchestration) -> i64 {
    if o.max_parallel > 0 {
        o.max_parallel
    } else {
        DEFAULT_ORCHESTRATOR_LIMIT
    }
}

/// `orchestrators.allium`'s `running_here(epic, host)`, counted: the running
/// tasks of `epic_id`'s subtree whose current agent is on `host` and has a
/// window or is still being started.
pub fn running_here_count(r: &impl StoreReads, epic_id: i64, host: &str) -> i64 {
    let subtree: std::collections::BTreeSet<i64> = std::iter::once(epic_id)
        .chain(descendant_epic_ids(r, epic_id))
        .collect();
    let holds_a_slot = |a: &Agent| {
        a.state == AGENT_CURRENT
            && r.task(a.task_id)
                .is_some_and(|t| t.status == RUNNING && subtree.contains(&t.epic_id))
            && (!a.tmux_window.is_empty() || has_open_dispatch_request(r, a.task_id))
    };
    let held = r.agents_on_host(host).iter().filter(|a| holds_a_slot(a)).count();
    i64::try_from(held).unwrap_or(i64::MAX)
}

/// `store-split.allium: RequestDispatch`'s limit: a start of `task` on
/// `host` is refused while the epic that covers it already runs its limit
/// there.
pub fn check_start_limit(r: &impl StoreReads, task: &Task, host: &str) -> Result<(), String> {
    let Some(orchestration) = covering_orchestration(r, task.epic_id)? else {
        return Ok(());
    };
    let limit = orchestration_limit(&orchestration);
    let running = running_here_count(r, orchestration.epic_id, host);
    if running >= limit {
        return Err(format!(
            "epic {} already runs {running} of {limit} tasks",
            orchestration.epic_id
        ));
    }
    Ok(())
}

/// Every epic id under `root`, `root` itself excluded, ascending.
fn descendant_epic_ids(r: &impl StoreReads, root: i64) -> Vec<i64> {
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

fn named(r: &impl StoreReads, epic_id: i64) -> String {
    let title = r.epic(epic_id).map(|e| e.title).unwrap_or_default();
    format!("epic {epic_id} ({title})")
}

/// `orchestrators.allium: SwitchOrchestratorOn`'s refusals, and the row it
/// writes, its `switched_on_at` left for the caller to stamp.
pub fn check_switch_orchestrator_on(
    r: &impl StoreReads,
    epic_id: i64,
    start_rule: Option<&str>,
    max_parallel: Option<i64>,
) -> Result<EpicOrchestration, String> {
    let epic = r
        .epic(epic_id)
        .ok_or_else(|| format!("epic {epic_id} does not exist"))?;
    if r.orchestration_of(epic_id).is_some() {
        return Err(format!("epic {epic_id} already has an orchestrator"));
    }
    let start_rule = start_rule.unwrap_or(START_RULE_MARKED_ONLY);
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
    Ok(EpicOrchestration {
        epic_id,
        start_rule: start_rule.to_string(),
        max_parallel: max_parallel.unwrap_or(0),
        switched_on_at: String::new(),
    })
}

fn require_orchestration(r: &impl StoreReads, epic_id: i64) -> Result<EpicOrchestration, String> {
    r.orchestration_of(epic_id)
        .ok_or_else(|| format!("epic {epic_id} has no orchestrator"))
}

/// `orchestrators.allium: ChangeOrchestratorSettings`: the switch as it will
/// be stored.
pub fn check_change_orchestrator_settings(
    r: &impl StoreReads,
    epic_id: i64,
    start_rule: Option<&str>,
    max_parallel: Option<i64>,
) -> Result<EpicOrchestration, String> {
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
pub fn check_switch_orchestrator_off(r: &impl StoreReads, epic_id: i64) -> Result<(), String> {
    require_orchestration(r, epic_id).map(|_| ())
}

/// `epics.allium: ReparentingKeepsOneOrchestratorOnAPath`: the switches in
/// `epic_id`'s subtree, itself included, that go off when it lands under
/// `new_parent`.
pub fn switches_off_on_reparent(
    r: &impl StoreReads,
    epic_id: i64,
    new_parent: i64,
) -> Result<Vec<i64>, String> {
    if covering_orchestration(r, new_parent)?.is_none() {
        return Ok(Vec::new());
    }
    Ok(std::iter::once(epic_id)
        .chain(descendant_epic_ids(r, epic_id))
        .filter(|id| r.orchestration_of(*id).is_some())
        .collect())
}

/// `tasks.allium: MarkTaskReady`: the mark to write, or `None` when the task
/// is already ready. `agent_name` is `""` for none; `marked_at` is left for
/// the caller to stamp.
pub fn check_mark_task_ready(
    r: &impl StoreReads,
    task_id: i64,
    marked_by: &str,
    agent_name: &str,
) -> Result<Option<ReadyMark>, String> {
    let task = r
        .task(task_id)
        .ok_or_else(|| format!("task {task_id} not found"))?;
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
pub fn check_clear_ready_mark(r: &impl StoreReads, task_id: i64) -> Result<(), String> {
    r.task(task_id)
        .map(|_| ())
        .ok_or_else(|| format!("task {task_id} not found"))
}

/// `tasks.allium: LeavingBacklogDropsTheReadyMark`'s trigger.
pub fn leaves_backlog(prior_status: &str, status: &str) -> bool {
    prior_status == BACKLOG && status != BACKLOG
}

/// [`SwitchChange::kind`] values.
pub const SWITCH_ON: &str = "on";
pub const SWITCH_OFF: &str = "off";
pub const SWITCH_SETTINGS: &str = "settings";

/// What an epic editor save asks of the epic's orchestrator switch
/// (`epics.allium: EditEpicIsOneTransaction`): `kind` is [`SWITCH_ON`],
/// [`SWITCH_OFF`] or [`SWITCH_SETTINGS`]; the rule and limit are those of
/// [`switch_orchestrator_on`] or [`change_orchestrator_settings`].
#[derive(spacetimedb::SpacetimeType, Clone, Debug, PartialEq, Eq)]
pub struct SwitchChange {
    pub kind: String,
    pub start_rule: Option<String>,
    pub max_parallel: Option<i64>,
}

/// The row write a [`SwitchChange`] makes once its checks pass.
pub enum SwitchWrite {
    Insert(EpicOrchestration),
    Update(EpicOrchestration),
    Delete,
}

/// A [`SwitchChange`]'s refusals, which are those of the reducer that makes
/// the same change alone.
pub fn check_switch_change(
    r: &impl StoreReads,
    epic_id: i64,
    change: &SwitchChange,
) -> Result<SwitchWrite, String> {
    let rule = change.start_rule.as_deref();
    match change.kind.as_str() {
        SWITCH_ON => check_switch_orchestrator_on(r, epic_id, rule, change.max_parallel)
            .map(SwitchWrite::Insert),
        SWITCH_OFF => check_switch_orchestrator_off(r, epic_id).map(|()| SwitchWrite::Delete),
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
    epic_id: i64,
    change: &SwitchChange,
) -> Result<(), String> {
    write_switch(ctx, epic_id, check_switch_change(ctx, epic_id, change)?);
    Ok(())
}

fn write_switch(ctx: &ReducerContext, epic_id: i64, write: SwitchWrite) {
    match write {
        SwitchWrite::Insert(row) => {
            ctx.db.epic_orchestrations().insert(EpicOrchestration {
                switched_on_at: now(ctx),
                ..row
            });
        }
        SwitchWrite::Update(row) => {
            ctx.db.epic_orchestrations().epic_id().update(row);
        }
        SwitchWrite::Delete => delete_orchestration(ctx, epic_id),
    }
}

#[spacetimedb::reducer]
pub fn switch_orchestrator_on(
    ctx: &ReducerContext,
    epic_id: i64,
    start_rule: Option<String>,
    max_parallel: Option<i64>,
) -> Result<(), String> {
    let row = check_switch_orchestrator_on(ctx, epic_id, start_rule.as_deref(), max_parallel)?;
    write_switch(ctx, epic_id, SwitchWrite::Insert(row));
    Ok(())
}

#[spacetimedb::reducer]
pub fn change_orchestrator_settings(
    ctx: &ReducerContext,
    epic_id: i64,
    start_rule: Option<String>,
    max_parallel: Option<i64>,
) -> Result<(), String> {
    let row =
        check_change_orchestrator_settings(ctx, epic_id, start_rule.as_deref(), max_parallel)?;
    write_switch(ctx, epic_id, SwitchWrite::Update(row));
    Ok(())
}

#[spacetimedb::reducer]
pub fn switch_orchestrator_off(ctx: &ReducerContext, epic_id: i64) -> Result<(), String> {
    check_switch_orchestrator_off(ctx, epic_id)?;
    write_switch(ctx, epic_id, SwitchWrite::Delete);
    Ok(())
}

#[spacetimedb::reducer]
pub fn mark_task_ready(
    ctx: &ReducerContext,
    task_id: i64,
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
pub fn clear_ready_mark(ctx: &ReducerContext, task_id: i64, actor: String) -> Result<(), String> {
    validate_actor(ctx, &actor)?;
    check_clear_ready_mark(ctx, task_id)?;
    if ctx.db.ready_marks().task_id().find(task_id).is_some() {
        delete_ready_mark(ctx, task_id);
        record_ready_change(ctx, task_id, false, &actor);
    }
    Ok(())
}

pub(crate) fn delete_ready_mark(ctx: &ReducerContext, task_id: i64) {
    ctx.db.ready_marks().task_id().delete(task_id);
}

pub(crate) fn delete_orchestration(ctx: &ReducerContext, epic_id: i64) {
    if ctx.db.epic_orchestrations().epic_id().find(epic_id).is_some() {
        resolve_items_of_epic(ctx, epic_id);
    }
    ctx.db.epic_orchestrations().epic_id().delete(epic_id);
    delete_orchestrators_of(ctx, epic_id);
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
    epic_id: i64,
    new_parent: i64,
) -> Result<(), String> {
    for id in switches_off_on_reparent(ctx, epic_id, new_parent)? {
        delete_orchestration(ctx, id);
    }
    Ok(())
}

pub fn orchestrations_of_held(r: &impl StoreReads, who: &str) -> Vec<EpicOrchestration> {
    held_epics_of(r, who)
        .into_iter()
        .filter_map(|e| r.orchestration_of(e.id))
        .collect()
}

/// `sync.allium`: the changes of the tasks the caller holds
/// (`core.allium: TaskChange`).
pub fn task_changes_of_held(r: &impl StoreReads, who: &str) -> Vec<TaskChange> {
    held_tasks_of(r, who)
        .into_iter()
        .flat_map(|t| r.changes_of_task(t.id))
        .collect()
}

pub fn ready_marks_of_held(r: &impl StoreReads, who: &str) -> Vec<ReadyMark> {
    held_tasks_of(r, who)
        .into_iter()
        .filter_map(|t| r.ready_mark_of(t.id))
        .collect()
}
