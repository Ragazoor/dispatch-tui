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

/// `orchestrators.allium`'s `covering(epic, host)`: `host`'s switch on
/// `epic_id` or on its nearest ancestor that has one there. `0` (no epic)
/// has none. A chain that names a missing epic, or runs deeper than
/// [`MAX_EPIC_DEPTH`], is refused.
pub fn covering_orchestration(
    r: &impl StoreReads,
    epic_id: i64,
    host: &str,
) -> Result<Option<HostOrchestration>, String> {
    let mut found = None;
    walk_up(r, epic_id, |id| {
        found = r.orchestration_of(id, host);
        found.is_some()
    })?;
    Ok(found)
}

/// Each machine's switch that covers `epic_id`: its own, or its nearest one
/// above, keyed by host.
pub fn covering_by_host(
    r: &impl StoreReads,
    epic_id: i64,
) -> Result<std::collections::BTreeMap<String, HostOrchestration>, String> {
    let mut found = std::collections::BTreeMap::new();
    walk_up(r, epic_id, |id| {
        for switch in r.orchestrations_of_epic(id) {
            found.entry(switch.host.clone()).or_insert(switch);
        }
        false
    })?;
    Ok(found)
}

/// Visit `epic_id` and then each epic above it until `stop` says so or
/// the root is passed, refusing a chain that names a missing epic or runs
/// too deep.
fn walk_up(
    r: &impl StoreReads,
    epic_id: i64,
    mut stop: impl FnMut(i64) -> bool,
) -> Result<(), String> {
    let mut next = epic_id;
    for _ in 0..MAX_EPIC_DEPTH {
        if next == 0 || stop(next) {
            return Ok(());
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
pub fn orchestration_limit(o: &HostOrchestration) -> i64 {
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
    let Some(orchestration) = covering_orchestration(r, task.epic_id, host)? else {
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

pub fn check_host(host: &str) -> Result<(), String> {
    if host.trim().is_empty() {
        return Err("an orchestrator runs on a named host".into());
    }
    Ok(())
}

/// `orchestrators.allium: SwitchOrchestratorOn`'s refusals, and the row it
/// writes for `host`, its `switched_on_at` and id left for the store.
pub fn check_switch_orchestrator_on(
    r: &impl StoreReads,
    epic_id: i64,
    host: &str,
    start_rule: Option<&str>,
    max_parallel: Option<i64>,
) -> Result<HostOrchestration, String> {
    check_host(host)?;
    let epic = r
        .epic(epic_id)
        .ok_or_else(|| format!("epic {epic_id} does not exist"))?;
    if r.orchestration_of(epic_id, host).is_some() {
        return Err(format!("epic {epic_id} already has an orchestrator"));
    }
    let start_rule = start_rule.unwrap_or(START_RULE_MARKED_ONLY);
    check_start_rule(start_rule)?;
    if let Some(n) = max_parallel {
        check_max_parallel(n)?;
    }
    if let Some(above) = covering_orchestration(r, epic.parent_epic_id, host)? {
        return Err(format!(
            "{} above this one has an orchestrator",
            named(r, above.epic_id)
        ));
    }
    if let Some(below) = descendant_epic_ids(r, epic_id)
        .into_iter()
        .find(|id| r.orchestration_of(*id, host).is_some())
    {
        return Err(format!(
            "{} below this one has an orchestrator",
            named(r, below)
        ));
    }
    Ok(HostOrchestration {
        id: 0,
        epic_id,
        host: host.to_string(),
        start_rule: start_rule.to_string(),
        max_parallel: max_parallel.unwrap_or(0),
        switched_on_at: String::new(),
    })
}

fn require_orchestration(
    r: &impl StoreReads,
    epic_id: i64,
    host: &str,
) -> Result<HostOrchestration, String> {
    r.orchestration_of(epic_id, host)
        .ok_or_else(|| format!("epic {epic_id} has no orchestrator"))
}

/// `orchestrators.allium: ChangeOrchestratorSettings`: the switch as it will
/// be stored.
pub fn check_change_orchestrator_settings(
    r: &impl StoreReads,
    epic_id: i64,
    host: &str,
    start_rule: Option<&str>,
    max_parallel: Option<i64>,
) -> Result<HostOrchestration, String> {
    let mut row = require_orchestration(r, epic_id, host)?;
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
pub fn check_switch_orchestrator_off(
    r: &impl StoreReads,
    epic_id: i64,
    host: &str,
) -> Result<HostOrchestration, String> {
    require_orchestration(r, epic_id, host)
}

/// `epics.allium: ReparentingKeepsOneOrchestratorOnAPath`: the switches in
/// `epic_id`'s subtree, itself included, that go off when it lands under
/// `new_parent`: each one whose machine orchestrates `new_parent` or an
/// epic above it.
pub fn switches_off_on_reparent(
    r: &impl StoreReads,
    epic_id: i64,
    new_parent: i64,
) -> Result<Vec<HostOrchestration>, String> {
    let above = covering_by_host(r, new_parent)?;
    Ok(std::iter::once(epic_id)
        .chain(descendant_epic_ids(r, epic_id))
        .flat_map(|id| r.orchestrations_of_epic(id))
        .filter(|switch| above.contains_key(&switch.host))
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

/// What an epic editor save asks of `host`'s orchestrator switch of the
/// epic (`epics.allium: EditEpicIsOneTransaction`): `kind` is
/// [`SWITCH_ON`], [`SWITCH_OFF`] or [`SWITCH_SETTINGS`]; the rule and limit
/// are those of [`switch_orchestrator_on`] or [`change_orchestrator_settings`].
#[derive(spacetimedb::SpacetimeType, Clone, Debug, PartialEq, Eq)]
pub struct SwitchChange {
    pub kind: String,
    pub start_rule: Option<String>,
    pub max_parallel: Option<i64>,
    pub host: String,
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
    epic_id: i64,
    change: &SwitchChange,
) -> Result<SwitchWrite, String> {
    let rule = change.start_rule.as_deref();
    let host = change.host.as_str();
    match change.kind.as_str() {
        SWITCH_ON => check_switch_orchestrator_on(r, epic_id, host, rule, change.max_parallel)
            .map(SwitchWrite::Insert),
        SWITCH_OFF => check_switch_orchestrator_off(r, epic_id, host).map(SwitchWrite::Delete),
        SWITCH_SETTINGS => {
            check_change_orchestrator_settings(r, epic_id, host, rule, change.max_parallel)
                .map(SwitchWrite::Update)
        }
        other => Err(format!(
            "unknown switch change {other:?}: expected {SWITCH_ON}, {SWITCH_OFF} or {SWITCH_SETTINGS}"
        )),
    }
}

/// A switch write names a host, and only that host's owner may make it
/// (`store-split.allium`, D11).
fn require_switch_host(ctx: &ReducerContext, host: &str) -> Result<(), String> {
    check_host(host)?;
    crate::dispatch_request::require_acting_for(ctx, host)
}

pub(crate) fn apply_switch_change(
    ctx: &ReducerContext,
    epic_id: i64,
    change: &SwitchChange,
) -> Result<(), String> {
    require_switch_host(ctx, &change.host)?;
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
    epic_id: i64,
    host: String,
    start_rule: Option<String>,
    max_parallel: Option<i64>,
) -> Result<(), String> {
    require_switch_host(ctx, &host)?;
    let row =
        check_switch_orchestrator_on(ctx, epic_id, &host, start_rule.as_deref(), max_parallel)?;
    write_switch(ctx, SwitchWrite::Insert(row));
    Ok(())
}

#[spacetimedb::reducer]
pub fn change_orchestrator_settings(
    ctx: &ReducerContext,
    epic_id: i64,
    host: String,
    start_rule: Option<String>,
    max_parallel: Option<i64>,
) -> Result<(), String> {
    require_switch_host(ctx, &host)?;
    let row = check_change_orchestrator_settings(
        ctx,
        epic_id,
        &host,
        start_rule.as_deref(),
        max_parallel,
    )?;
    write_switch(ctx, SwitchWrite::Update(row));
    Ok(())
}

#[spacetimedb::reducer]
pub fn switch_orchestrator_off(ctx: &ReducerContext, epic_id: i64, host: String) -> Result<(), String> {
    require_switch_host(ctx, &host)?;
    let row = check_switch_orchestrator_off(ctx, epic_id, &host)?;
    write_switch(ctx, SwitchWrite::Delete(row));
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

/// `SwitchOrchestratorOff` for one machine's switch: its orchestrator and its
/// open items go with it.
pub(crate) fn delete_orchestration(ctx: &ReducerContext, switch: &HostOrchestration) {
    resolve_items_of_epic_on(ctx, switch.epic_id, &switch.host);
    ctx.db.host_orchestrations().id().delete(switch.id);
    delete_orchestrators_of(ctx, switch.epic_id, &switch.host);
}

/// `DeleteEpic`'s switch-off: every machine's switch of the epic.
pub(crate) fn delete_orchestrations_of_epic(ctx: &ReducerContext, epic_id: i64) {
    for switch in ctx.orchestrations_of_epic(epic_id) {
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
    epic_id: i64,
    new_parent: i64,
) -> Result<(), String> {
    for switch in switches_off_on_reparent(ctx, epic_id, new_parent)? {
        delete_orchestration(ctx, &switch);
    }
    Ok(())
}

pub fn orchestrations_of_held(r: &impl StoreReads, who: &str) -> Vec<HostOrchestration> {
    held_epics_of(r, who)
        .into_iter()
        .flat_map(|e| r.orchestrations_of_epic(e.id))
        .collect()
}

/// `orchestrators.allium: SwitchesMoveToTheirMachines`, run once on the first
/// connection after the upgrade to per-machine switches: each shared switch
/// and each note that names no machine goes to every machine that has an
/// orchestrator of its epic, or to every machine when none has. Idempotent:
/// a second run finds no shared row and no note without a machine.
pub fn move_switches_to_machines(ctx: &ReducerContext) {
    let every_host: Vec<String> = ctx.db.hosts().iter().map(|h| h.id).collect();
    let machines_of = |epic_id: i64| -> Vec<String> {
        let mut ran: Vec<String> = ctx
            .db
            .orchestrators()
            .epic_id()
            .filter(epic_id)
            .map(|o| o.host)
            .collect();
        ran.sort();
        ran.dedup();
        if ran.is_empty() {
            every_host.clone()
        } else {
            ran
        }
    };
    for shared in ctx.db.epic_orchestrations().iter().collect::<Vec<_>>() {
        for host in machines_of(shared.epic_id) {
            if ctx.orchestration_of(shared.epic_id, &host).is_none() {
                ctx.db.host_orchestrations().insert(HostOrchestration {
                    id: 0,
                    epic_id: shared.epic_id,
                    host,
                    start_rule: shared.start_rule.clone(),
                    max_parallel: shared.max_parallel,
                    switched_on_at: shared.switched_on_at.clone(),
                });
            }
        }
        ctx.db.epic_orchestrations().epic_id().delete(shared.epic_id);
    }
    let unplaced: Vec<EpicNote> = ctx.db.epic_notes().iter().filter(|n| n.host.is_empty()).collect();
    for note in unplaced {
        let hosts = machines_of(note.epic_id);
        let Some((first, rest)) = hosts.split_first() else {
            continue;
        };
        for host in rest {
            ctx.db.epic_notes().insert(EpicNote {
                id: 0,
                host: host.clone(),
                ..note.clone()
            });
        }
        ctx.db.epic_notes().id().update(EpicNote {
            host: first.clone(),
            ..note
        });
    }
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
