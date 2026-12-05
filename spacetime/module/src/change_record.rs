//! Task changes and who made them (`tasks.allium: TaskWriteRecordsItsChange`,
//! `ActorOfAClientWrite`, `ActorOfAStoreWrite`, `TaskChangesGoWithTheTask`).

use super::*;

pub const CHANGE_CREATED: &str = "created";
pub const CHANGE_STATUS: &str = "status";
pub const CHANGE_SUB_STATUS: &str = "sub_status";
pub const CHANGE_EPIC: &str = "epic";
pub const CHANGE_READY: &str = "ready";

/// How many changes a task keeps besides its created one
/// (`core.allium: TaskChangesKeepTheNewest`).
pub const TASK_CHANGES_KEPT: usize = 50;

pub const ACTOR_OPERATOR: &str = "operator";
pub const ACTOR_SESSION: &str = "session";
const AGENT_PREFIX: &str = "agent:";
const ORCHESTRATOR_PREFIX: &str = "orchestrator:";
const SYSTEM_PREFIX: &str = "system:";

pub const SYSTEM_FEED: &str = "feed";
pub const SYSTEM_PR_POLLER: &str = "pr_poller";
pub const SYSTEM_HEALTH: &str = "health";
pub const SYSTEM_HOOKS: &str = "hooks";
pub const SYSTEM_ROUTING: &str = "routing";
pub const SYSTEM_SCHEDULE: &str = "schedule";
pub const SYSTEM_REACTOR: &str = "reactor";

const SYSTEM_COMPONENTS: &[&str] = &[
    SYSTEM_FEED,
    SYSTEM_PR_POLLER,
    SYSTEM_HEALTH,
    SYSTEM_HOOKS,
    SYSTEM_ROUTING,
    SYSTEM_SCHEDULE,
    SYSTEM_REACTOR,
];

pub fn agent_actor(name: &str) -> String {
    format!("{AGENT_PREFIX}{name}")
}

pub fn orchestrator_actor(name: &str) -> String {
    format!("{ORCHESTRATOR_PREFIX}{name}")
}

pub fn system_actor(component: &str) -> String {
    format!("{SYSTEM_PREFIX}{component}")
}

/// The orchestrator name an [`orchestrator_actor`] spelling carries.
pub fn orchestrator_name_of(actor: &str) -> Option<&str> {
    actor.strip_prefix(ORCHESTRATOR_PREFIX)
}

/// Refuse an actor no client may name: one outside the spellings
/// [`agent_actor`], [`orchestrator_actor`], [`system_actor`],
/// [`ACTOR_OPERATOR`] and [`ACTOR_SESSION`] build, or an orchestrator
/// actor naming no orchestrator `r` holds (`ActorNamesAHeldOrchestrator`).
pub fn validate_actor(r: &impl StoreReads, actor: &str) -> Result<(), String> {
    validate_actor_spelling(actor)?;
    if let Some(name) = orchestrator_name_of(actor) {
        orchestrator_writing(r, name)?;
    }
    Ok(())
}

fn validate_actor_spelling(actor: &str) -> Result<(), String> {
    let known = actor == ACTOR_OPERATOR
        || actor == ACTOR_SESSION
        || actor.starts_with(AGENT_PREFIX)
        || actor
            .strip_prefix(ORCHESTRATOR_PREFIX)
            .is_some_and(|name| !name.is_empty())
        || actor
            .strip_prefix(SYSTEM_PREFIX)
            .is_some_and(|c| SYSTEM_COMPONENTS.contains(&c));
    if known {
        Ok(())
    } else {
        Err(format!("{actor:?} is not a change actor"))
    }
}

/// The actor a hook reducer names: the task's current agent, else the hooks.
pub fn hook_actor(agent: Option<&Agent>) -> String {
    match agent {
        Some(agent) if !agent.name.is_empty() => agent_actor(&agent.name),
        _ => system_actor(SYSTEM_HOOKS),
    }
}

/// The actor of a ready mark set as `marked_by` with `agent_name`: an
/// agent's mark names an orchestrator when the name is one.
pub fn ready_mark_actor(marked_by: &str, agent_name: &str, is_orchestrator: bool) -> String {
    if marked_by == READY_MARKER_AGENT {
        if is_orchestrator {
            orchestrator_actor(agent_name.trim())
        } else {
            agent_actor(agent_name.trim())
        }
    } else {
        ACTOR_OPERATOR.to_string()
    }
}

fn epic_value(epic_id: i64) -> String {
    if epic_id == 0 {
        String::new()
    } else {
        epic_id.to_string()
    }
}

/// The recorded fields one write changes, as `(field, from, to)`: a create
/// is `created`, any other write each of status, sub-status and epic whose
/// value differs from the stored one.
pub fn changes_of_write(prior: Option<&Task>, next: &Task) -> Vec<(&'static str, String, String)> {
    let Some(prior) = prior else {
        return vec![(CHANGE_CREATED, String::new(), next.status.clone())];
    };
    let mut changes = Vec::new();
    if prior.status != next.status {
        changes.push((CHANGE_STATUS, prior.status.clone(), next.status.clone()));
    }
    if prior.sub_status != next.sub_status {
        changes.push((
            CHANGE_SUB_STATUS,
            prior.sub_status.clone(),
            next.sub_status.clone(),
        ));
    }
    if prior.epic_id != next.epic_id {
        changes.push((
            CHANGE_EPIC,
            epic_value(prior.epic_id),
            epic_value(next.epic_id),
        ));
    }
    changes
}

/// The rows [`changes_of_write`] records, unsaved.
pub fn task_change_rows(
    prior: Option<&Task>,
    next: &Task,
    actor: &str,
    at: &str,
) -> Vec<TaskChange> {
    changes_of_write(prior, next)
        .into_iter()
        .map(|(field, from_value, to_value)| TaskChange {
            id: 0,
            task_id: next.id,
            at: at.to_string(),
            field: field.to_string(),
            from_value,
            to_value,
            actor: actor.to_string(),
        })
        .collect()
}

/// The row a ready mark set (`to` = "ready") or cleared (`to` = "") records.
pub fn ready_change_row(task_id: i64, set: bool, actor: &str, at: &str) -> TaskChange {
    let (from_value, to_value) = if set {
        (String::new(), CHANGE_READY.to_string())
    } else {
        (CHANGE_READY.to_string(), String::new())
    };
    TaskChange {
        id: 0,
        task_id,
        at: at.to_string(),
        field: CHANGE_READY.to_string(),
        from_value,
        to_value,
        actor: actor.to_string(),
    }
}

/// The ids among one task's `changes` that `TaskChangesKeepTheNewest` drops:
/// every one but the created change and the newest [`TASK_CHANGES_KEPT`].
pub fn task_changes_past_the_cap<'a>(
    changes: impl IntoIterator<Item = &'a TaskChange>,
) -> Vec<i64> {
    let mut ids: Vec<i64> = changes
        .into_iter()
        .filter(|c| c.field != CHANGE_CREATED)
        .map(|c| c.id)
        .collect();
    ids.sort_unstable_by(|a, b| b.cmp(a));
    ids.split_off(TASK_CHANGES_KEPT.min(ids.len()))
}

pub(crate) fn record_task_changes(
    ctx: &ReducerContext,
    prior: Option<&Task>,
    next: &Task,
    actor: &str,
) {
    for row in task_change_rows(prior, next, actor, &now(ctx)) {
        ctx.db.task_changes().insert(row);
    }
    trim_task_changes(ctx, next.id);
}

pub(crate) fn record_ready_change(ctx: &ReducerContext, task_id: i64, set: bool, actor: &str) {
    ctx.db
        .task_changes()
        .insert(ready_change_row(task_id, set, actor, &now(ctx)));
    trim_task_changes(ctx, task_id);
}

fn trim_task_changes(ctx: &ReducerContext, task_id: i64) {
    let changes: Vec<TaskChange> = ctx.db.task_changes().task_id().filter(&task_id).collect();
    for id in task_changes_past_the_cap(&changes) {
        ctx.db.task_changes().id().delete(id);
    }
}

/// The ids [`task_changes_past_the_cap`] drops, over every task's changes
/// at once (`tasks.allium: TrimTaskChangesOnUpgrade`).
pub fn every_task_change_past_the_cap<'a>(
    changes: impl IntoIterator<Item = &'a TaskChange>,
) -> Vec<i64> {
    let mut by_task: std::collections::BTreeMap<i64, Vec<&TaskChange>> =
        std::collections::BTreeMap::new();
    for change in changes {
        by_task.entry(change.task_id).or_default().push(change);
    }
    by_task
        .into_values()
        .flat_map(task_changes_past_the_cap)
        .collect()
}

/// Run once by `stamp_rules_version_on_connect`
/// (`TASK_CHANGES_TRIM_RULES_VERSION`).
pub fn trim_every_tasks_changes(ctx: &ReducerContext) {
    let changes: Vec<TaskChange> = ctx.db.task_changes().iter().collect();
    for id in every_task_change_past_the_cap(&changes) {
        ctx.db.task_changes().id().delete(id);
    }
}

/// `TaskChangesGoWithTheTask`.
pub(crate) fn delete_task_changes(ctx: &ReducerContext, task_id: i64) {
    ctx.db.task_changes().task_id().delete(task_id);
}
