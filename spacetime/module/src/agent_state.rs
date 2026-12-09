//! Agent session state: subagents, hooks, poll ownership and the host registry.

use super::*;

/// Drop the live-session rows a task owns.
///
/// Shared by deletion and by the session-clearing paths. Keyed by `task_id`
/// rather than by the row's own identity because neither table has one: they
/// are a set of live things, not entities with a life of their own.
pub(crate) fn delete_agent_state_for(ctx: &ReducerContext, task_id: i64) {
    for row in ctx
        .db
        .task_shells()
        .task_id()
        .filter(&task_id)
        .collect::<Vec<_>>()
    {
        ctx.db.task_shells().delete(row);
    }
    // By index, not row by row: `Table::delete(row)` on a table with no primary
    // key reaches the host through a path the in-memory test store does not
    // back, so the test crate could not run this.
    ctx.db.task_subagents().task_id().delete(&task_id);
}

// -- Hosts and subscriptions ------------------------------------------------

/// Upsert this machine's row into the shared host registry.
///
/// Decided on task #4907, not assumed: `ensure_host_identity`/`rename_host`/
/// `adopt_user_identity` (`src/store/queries/settings.rs`) keep writing the
/// LOCAL settings row unconditionally, connected or not — that write is the
/// durable identity credential, not a shared table with one copy, so it is
/// deliberately NOT routed through `SharedWriter` the way every other method
/// in this file is. This reducer is the separate MIRROR push that makes the
/// resulting row visible to the rest of the registry, called from
/// `sync.allium: RegisterHostOnConnect` (every identity settle) and
/// `RegisterHostOnRename` (a live rename while connected) — see those rules
/// for when it fires and why re-sending an unchanged row on every reconnect
/// is correct rather than wasteful.
///
/// Upsert-by-id, with `core.allium: LocalHostOwnerIsWrittenOnce` ENFORCED
/// rather than trusted ([`validate_host_registration`]): a caller may only
/// name ITSELF as owner, and an owned host's owner never changes. That is
/// what makes the owner a fact the dispatch requests can check against
/// (`store-split.allium`, D11) — a writable owner would let anyone take over
/// another person's machine and then pass every check. The owner's own
/// re-register (a rename, a reconnect) is unaffected.
#[spacetimedb::reducer]
pub fn register_host(
    ctx: &ReducerContext,
    id: String,
    label: String,
    owner: String,
) -> Result<(), String> {
    if id.trim().is_empty() {
        return Err("a host id must not be empty".to_string());
    }
    let existing = ctx.db.hosts().id().find(&id);
    validate_host_registration(existing.as_ref(), &owner, &caller_identity(ctx))
        .map_err(|why| format!("host {id}: {why}"))?;
    match existing {
        Some(existing) => {
            ctx.db.hosts().id().update(Host {
                label,
                owner,
                ..existing
            });
        }
        None => {
            ctx.db.hosts().insert(Host { id, label, owner });
        }
    }
    Ok(())
}

// -- Poll ownership -----------------------------------------------------

/// Find-or-create-or-reassign a [`PollOwner`] row for `(scope, scope_id)`.
///
/// `force = false` (a claim — `pr-workflow.allium: PollPrStatus`,
/// `feeds.allium: FeedTick`) fills an ABSENT row and leaves an existing one
/// alone, whoever it names. `force = true` (an override —
/// `feeds.allium: OverridePollOwner`, `OverrideFeedOwner`) unconditionally reassigns an existing row too — the
/// only way an existing claim ever moves. One function rather than a pair:
/// the two only ever differed in what happens when a row already exists.
///
/// Shared by [`claim_poll_owner`] and [`override_poll_owner`], which are
/// themselves shared by both scopes (task and epic) — `scope` is caller-
/// validated input, not a typed enum, matching how every other
/// module-boundary enum-shaped value here (`Task.status`, `Task.url_type`,
/// `Task.wrap_up_mode`, …) is a plain validated `String` rather than a
/// SATS enum with its own reducer per variant.
pub(crate) fn write_poll_owner_row(
    ctx: &ReducerContext,
    scope: &str,
    scope_id: i64,
    host: String,
    force: bool,
) {
    let existing = ctx
        .db
        .poll_owners()
        .scope_id()
        .filter(&scope_id)
        .find(|p| p.scope == scope);
    match existing {
        Some(row) if force => {
            ctx.db.poll_owners().id().update(PollOwner {
                host,
                claimed_at: now(ctx),
                ..row
            });
        }
        Some(_) => {}
        None => {
            ctx.db.poll_owners().insert(PollOwner {
                id: 0,
                scope: scope.to_string(),
                scope_id,
                host,
                claimed_at: now(ctx),
            });
        }
    }
}

/// Reject anything but `"task"`/`"epic"` — the typo-safety
/// `write_poll_owner_row`'s callers need, at the same input-validation
/// boundary this module already enforces every other caller-supplied enum
/// string at (see e.g. `KNOWN_STATUSES`).
pub(crate) fn require_poll_scope(scope: &str) -> Result<(), String> {
    if scope == POLL_SCOPE_TASK || scope == POLL_SCOPE_EPIC {
        Ok(())
    } else {
        Err(format!(
            "poll scope must be {POLL_SCOPE_TASK:?} or {POLL_SCOPE_EPIC:?}, got {scope:?}"
        ))
    }
}

/// Who `epic`'s feed command is: whoever last set it, or the creator for a
/// command that predates the record (`core.allium: Epic.feed_command_set_by`).
/// `""` when nobody is on record, which no host's owner matches. `pub` so
/// `MemoryReducerCaller` applies the same rule.
pub fn feed_setter(epic: &Epic) -> &str {
    if epic.feed_command_set_by.is_empty() {
        &epic.created_by
    } else {
        &epic.feed_command_set_by
    }
}

/// `feeds.allium: FeedCommandRunsOnSettersHost`, as a refusal: a feed epic is
/// claimed only by a host whose owner set its command. An epic with no
/// command is nobody's to run, so any host may claim it. The same
/// answer for the module and the in-memory store.
pub fn check_feed_claim_by(epic: &Epic, host_owner: &str) -> Result<(), String> {
    if epic.feed_command.is_empty() || (!host_owner.is_empty() && host_owner == feed_setter(epic)) {
        Ok(())
    } else {
        Err(format!(
            "the feed command of epic {} runs only on the host of the person who set it",
            epic.id
        ))
    }
}

/// `feeds.allium: ClaimPollOwner`/`OverridePollOwner`: the scope must exist,
/// and a feed epic may only be claimed for its setter. Checked after the host check, so
/// the caller is the host's owner.
fn require_claimable_scope(ctx: &ReducerContext, scope: &str, scope_id: i64) -> Result<(), String> {
    if scope == POLL_SCOPE_TASK {
        ctx.db
            .tasks()
            .id()
            .find(scope_id)
            .ok_or_else(|| format!("task {scope_id} does not exist"))?;
        return Ok(());
    }
    check_feed_claim_by(&require_epic(ctx, scope_id)?, &caller_identity(ctx))
}

/// Claim an unowned scope. `core.allium: PollOwner`. Only the host's owner
/// may name it (D11, `feeds.allium: ClaimPollOwner`).
#[spacetimedb::reducer]
pub fn claim_poll_owner(
    ctx: &ReducerContext,
    scope: String,
    scope_id: i64,
    host: String,
) -> Result<(), String> {
    require_poll_scope(&scope)?;
    require_acting_for(ctx, &host)?;
    require_claimable_scope(ctx, &scope, scope_id)?;
    write_poll_owner_row(ctx, &scope, scope_id, host, false);
    Ok(())
}

/// Reassign a scope's ownership unconditionally. `feeds.allium:
/// OverrideFeedOwner`. Only the host's
/// owner may name it (D11, `feeds.allium: OverridePollOwner`).
#[spacetimedb::reducer]
pub fn override_poll_owner(
    ctx: &ReducerContext,
    scope: String,
    scope_id: i64,
    host: String,
) -> Result<(), String> {
    require_poll_scope(&scope)?;
    require_acting_for(ctx, &host)?;
    require_claimable_scope(ctx, &scope, scope_id)?;
    write_poll_owner_row(ctx, &scope, scope_id, host, true);
    Ok(())
}

//
// The denormalised counters (`live_subagents`, `stop_pending`) and the
// `task_subagents` table that backs them. See `docs/specs/
// agent-health.allium` for the guarantees these hold.
//
// EVENT TIME, NOT WRITE TIME. `last_pre_tool_use_at`, `last_notification_at`
// and `stop_pending_at` are the CLIENT's clock — the instant the hook fired —
// passed in as arguments, the same way `created_at` is a client timestamp
// (see `encode.rs`'s note on `ReducerWriter::now`). `updated_at` alone is the
// STORE's clock (`now(ctx)`), because it is bookkeeping about the write, not
// a fact about the agent. Getting this backwards would matter: `agent-health.
// allium`'s `HookUserPromptSubmit` guidance is explicit that the tie-break
// between a deferred `Stop` and the prompt that supersedes it must compare
// EVENT times — "any ordering derived from write order inherits the race the
// rule is trying to resolve" — and a write-time comparison across two
// reducers invoked from two different hook PROCESSES (each with its own
// network latency to the store) is exactly the write-order race that
// guidance warns against.
//
// AMBIGUOUS OUTCOMES ARE REFUSED, NOT GUESSED. A reducer returns no value, so
// the client reads its effect back off the row via `ctx.db` inside the
// `_then` callback (the same mechanism `create_task`'s id read-back uses) —
// but every one of these acts on a row that already exists and whose id the
// caller already has, so there is no id to match: the row is read by primary
// key, not by guessing which one arrived. `try_record_stop` and
// `record_user_prompt_submit` each have a branch (flip vs. defer; resume vs.
// refresh) that is unambiguous to read back ONLY once the precondition
// (`status = Running`, or `status in {Running, Review}`) is known to have
// held — and refusing when it does not turns "the precondition failed" into
// an ordinary `ReducerOutcome::Refused` instead of a state indistinguishable
// from "it just succeeded quietly". See this task's plan doc
// (docs/plans/2026-09-21-phase-6b-agent-session-state-reducers.md), decision 3.

/// Recompute `live_subagents` from `task_subagents` and write it, if the task
/// still exists. A missing task writes nothing.
pub(crate) fn sync_subagent_count(ctx: &ReducerContext, task_id: i64) -> Result<i64, String> {
    let count = ctx.db.task_subagents().task_id().filter(&task_id).count() as i64;
    // On the task's current agent (`agents.allium`, A4); none, no write.
    update_current_agent(&mut AgentTables(ctx), task_id, |agent| Agent {
        live_subagents: count,
        ..agent
    });
    Ok(count)
}

/// Evict `task_subagents` rows for `task_id` whose `session_id` differs from
/// `incoming` (`agent-health.allium: SubagentSessionFence`).
pub(crate) fn fence_subagent_session(ctx: &ReducerContext, task_id: i64, incoming: &str) {
    for row in ctx
        .db
        .task_subagents()
        .task_id()
        .filter(&task_id)
        .filter(|r| r.session_id != incoming)
        .collect::<Vec<_>>()
    {
        ctx.db.task_subagents().delete(row);
    }
}

/// Apply a deferred `Stop` if this write is the one that drained the last
/// subagent: the one shared predicate `subagent_stop` and `subagent_clear`
/// both route through below.
///
/// `last_pre_tool_use_at`/`last_notification_at` are cleared to the module's
/// empty-string sentinel.
/// [`write_task`] for a hook reducer: the task's current agent made the
/// change (`tasks.allium: ActorOfAStoreWrite`).
fn write_hook_task(ctx: &ReducerContext, row: Task) -> Result<(), String> {
    let actor = hook_actor(current_agent(&AgentTables(ctx), row.id).as_ref());
    write_task(ctx, row, &actor)
}

pub(crate) fn apply_pending_stop_if_drained(
    ctx: &ReducerContext,
    task_id: i64,
) -> Result<bool, String> {
    let Some(row) = ctx.db.tasks().id().find(task_id) else {
        return Ok(false);
    };
    let Some(agent) = current_agent(&AgentTables(ctx), task_id) else {
        return Ok(false);
    };
    if row.status == RUNNING && agent.stop_pending && agent.live_subagents == 0 {
        flip_to_review(ctx, row)?;
        Ok(true)
    } else {
        Ok(false)
    }
}

/// Flip `row` to `Review` — clearing the hook-activity timestamps and the
/// deferred-Stop bit — and recalculate the epic that leaves as a derivation
/// input. Shared by [`apply_pending_stop_if_drained`]'s drain branch and
/// `try_record_stop`'s immediate flip below: the only two places a task ever
/// makes this transition.
pub(crate) fn flip_to_review(ctx: &ReducerContext, row: Task) -> Result<(), String> {
    let epic_id = row.epic_id;
    let id = row.id;
    write_hook_task(
        ctx,
        Task {
            status: REVIEW.into(),
            sub_status: AWAITING_REVIEW.into(),
            ..row
        },
    )?;
    update_current_agent(&mut AgentTables(ctx), id, |agent| Agent {
        last_pre_tool_use_at: String::new(),
        last_notification_at: String::new(),
        stop_pending: false,
        ..agent
    });
    recalculate_epic_chain(ctx, epic_id);
    Ok(())
}

/// Delete the `task_subagents` row for `(task_id, agent_id)`, if any. Neither
/// table has a primary key, so `subagent_start`'s dedupe-then-insert
/// "replace" is delete-then-insert rather than an update.
pub(crate) fn delete_subagent_entry(ctx: &ReducerContext, task_id: i64, agent_id: &str) {
    for row in ctx
        .db
        .task_subagents()
        .task_id()
        .filter(&task_id)
        .filter(|r| r.agent_id == agent_id)
        .collect::<Vec<_>>()
    {
        ctx.db.task_subagents().delete(row);
    }
}

/// Delete every `task_subagents` row for `task_id`.
pub(crate) fn delete_all_subagents(ctx: &ReducerContext, task_id: i64) {
    // By index, not row by row: `Table::delete(row)` on a table with no primary
    // key reaches the host through a path the in-memory test store does not
    // back, so the test crate could not run this.
    ctx.db.task_subagents().task_id().delete(&task_id);
}

/// `HookSubagentStart` in `docs/specs/agent-health.allium`. `started_at` is
/// the client's clock, stored verbatim (RFC 3339) — this column is never
/// compared across rows, so it carries no format requirement of its own.
#[spacetimedb::reducer]
pub fn subagent_start(
    ctx: &ReducerContext,
    task_id: i64,
    agent_id: String,
    session_id: String,
    started_at: String,
) -> Result<(), String> {
    // A missing task writes nothing.
    if hook_task(ctx, task_id)?.is_none() {
        return Ok(());
    }
    // A hook for a task with no current agent writes no agent fact (A15).
    let Some(owner) = current_agent(&AgentTables(ctx), task_id) else {
        return Ok(());
    };
    fence_subagent_session(ctx, task_id, &session_id);
    // Dedupe first, then insert fresh: an upsert by (task_id, agent_id).
    delete_subagent_entry(ctx, task_id, &agent_id);
    ctx.db.task_subagents().insert(TaskSubagent {
        task_id,
        agent_id,
        session_id,
        started_at,
        agent_row: owner.id,
    });
    sync_subagent_count(ctx, task_id)?;
    Ok(())
}

/// `HookSubagentStop` in `docs/specs/agent-health.allium`. An unrecognised
/// `agent_id` is a no-op, not an underflow — the delete simply matches
/// nothing, and the count is recomputed from the table either way.
#[spacetimedb::reducer]
pub fn subagent_stop(
    ctx: &ReducerContext,
    task_id: i64,
    agent_id: String,
    session_id: String,
) -> Result<(), String> {
    // A missing task writes nothing.
    if hook_task(ctx, task_id)?.is_none() {
        return Ok(());
    }
    fence_subagent_session(ctx, task_id, &session_id);
    delete_subagent_entry(ctx, task_id, &agent_id);
    sync_subagent_count(ctx, task_id)?;
    // A Stop also held by background work stays deferred: that work's end
    // wakes the agent into a new Stop, which decides then. (`subagent_clear`,
    // for `DetachTmux`, drains regardless: the window and the work die
    // together, so no wake-up is coming.)
    let held_by_background = current_agent(&AgentTables(ctx), task_id)
        .is_some_and(|agent| agent.waiting_on_background());
    if !held_by_background {
        apply_pending_stop_if_drained(ctx, task_id)?;
    }
    Ok(())
}

/// Clear every `task_subagents` row for `task_id`, and apply any deferred
/// `Stop` this drains. For `DetachTmux` (`docs/specs/split-pane.allium`), the
/// one draining clear point that owns no status of its own. Only the owner of
/// the task's host may make it, as for every hook write: it applies a Stop.
#[spacetimedb::reducer]
pub fn subagent_clear(ctx: &ReducerContext, task_id: i64) -> Result<(), String> {
    // A missing task writes nothing; any other needs the caller to act for its host.
    if hook_task(ctx, task_id)?.is_none() {
        return Ok(());
    }
    delete_all_subagents(ctx, task_id);
    sync_subagent_count(ctx, task_id)?;
    update_current_agent(&mut AgentTables(ctx), task_id, |agent| Agent {
        session_busy: false,
        ..agent
    });
    apply_pending_stop_if_drained(ctx, task_id)?;
    Ok(())
}

/// [`subagent_clear`] minus the drain, plus voiding `stop_pending`
/// unconditionally. For the two non-draining clear points — `SessionStart`
/// (`ClearSubagentsOnSessionStart`) and a crash (`DetectCrashedAgent`) —
/// which void a deferred Stop rather than apply it. Both come from the task's
/// own host's board, so the caller must act for that host, as every hook
/// write must. A missing task writes nothing.
#[spacetimedb::reducer]
pub fn subagent_clear_and_void_pending_stop(
    ctx: &ReducerContext,
    task_id: i64,
) -> Result<(), String> {
    // A missing task writes nothing.
    if hook_task(ctx, task_id)?.is_none() {
        return Ok(());
    }
    delete_all_subagents(ctx, task_id);
    sync_subagent_count(ctx, task_id)?;
    update_current_agent(&mut AgentTables(ctx), task_id, |agent| Agent {
        stop_pending: false,
        session_busy: false,
        ..agent
    });
    Ok(())
}

/// `HookStop` in `docs/specs/agent-health.allium`. Refuses when the task is
/// not `Running` (including when it does not exist) rather than a silent
/// no-op: see this file's "Agent session state" section header for why that
/// is what lets the client read `Flipped` vs. `Deferred` back unambiguously.
/// `stop_pending_at` is the client's clock (millisecond precision, matching
/// `tasks.rs::try_record_stop`'s `format_datetime_millis`) — the value
/// `record_user_prompt_submit` later compares its own prompt time against, so
/// it must be an EVENT time, not this write's commit time.
#[spacetimedb::reducer]
pub fn try_record_stop(
    ctx: &ReducerContext,
    id: i64,
    stop_pending_at: String,
    background: BackgroundWork,
) -> Result<(), String> {
    let Some(row) = ctx.db.tasks().id().find(id) else {
        return Err(format!("task {id} not found"));
    };
    require_acting_for_task_host(ctx, &row)?;
    if row.status != RUNNING {
        return Err(format!("task {id} is not running"));
    }
    // No current agent holds no subagents and no background work: the Stop
    // flips at once (A15).
    let Some(agent) = current_agent(&AgentTables(ctx), id) else {
        return flip_to_review(ctx, row);
    };
    if agent.live_subagents == 0 && background.total() == 0 {
        flip_to_review(ctx, row)?;
    } else {
        // Every defer overwrites all four counts, zeros included.
        update_current_agent(&mut AgentTables(ctx), id, |agent| {
            Agent {
                stop_pending: true,
                stop_pending_at,
                ..agent
            }
            .with_background_work(background)
        });
    }
    Ok(())
}

/// An agent's hooks reach the store through its own host's board, so only
/// the owner of the task's host may write what a hook writes: its activity
/// stamps, notifications, prompts, subagents and Stop, and the end of its
/// wait. A task no host holds (empty `host`) has no agent to protect and is
/// answered by any board, as the board's own `is_locally_owned` reads it.
/// `agent-health.allium`, "Hook-Based Status Transitions".
fn require_acting_for_task_host(ctx: &ReducerContext, row: &Task) -> Result<(), String> {
    let host = ctx.db.hosts().id().find(&row.host);
    validate_task_host_acting_for(&row.host, host.as_ref(), &caller_identity(ctx))
}

/// The rule [`require_acting_for_task_host`] applies, pure so the board's
/// in-memory twin shares it: an empty `task_host` passes, any other must be
/// registered to `caller` (`validate_host_acting_for`).
pub fn validate_task_host_acting_for(
    task_host: &str,
    host: Option<&Host>,
    caller: &str,
) -> Result<(), String> {
    if task_host.is_empty() {
        return Ok(());
    }
    validate_host_acting_for(host, task_host, caller)
}

/// A hook's task: the row, once the caller is shown to act for its host.
/// `None` for a missing task.
fn hook_task(ctx: &ReducerContext, id: i64) -> Result<Option<Task>, String> {
    let Some(row) = ctx.db.tasks().id().find(id) else {
        return Ok(None);
    };
    require_acting_for_task_host(ctx, &row)?;
    Ok(Some(row))
}

/// `agent-health.allium: config.background_wait_cap`: how long a Stop deferred
/// for background work may hold a task running. The module owns it, and the
/// clock it counts it on (`ctx.timestamp`), so a board can shorten the wait
/// by neither a different cutoff nor a different `now`.
pub const BACKGROUND_WAIT_CAP: chrono::Duration = chrono::Duration::minutes(30);

/// The instant `BACKGROUND_WAIT_CAP` before `now`, in the store's timestamp
/// format: what `stop_pending_at` and `last_pre_tool_use_at` are compared
/// against. `now` is the store's clock (`ctx.timestamp`).
pub fn background_wait_cutoff(now: &str) -> Result<String, String> {
    let now = chrono::NaiveDateTime::parse_from_str(now, SQLITE_TIMESTAMP)
        .map_err(|e| format!("not a store timestamp: {now:?} ({e})"))?;
    Ok((now - BACKGROUND_WAIT_CAP)
        .format(SQLITE_TIMESTAMP)
        .to_string())
}

/// `ExpireBackgroundWait` in `docs/specs/agent-health.allium`. The board's
/// tick asks; this write decides, against committed state, so a wake-up
/// prompt that voided the Stop in between leaves nothing to apply. A row that
/// does not qualify is a silent no-op. The clock is the store's own
/// (`ctx.timestamp`). The module owns the cap and subtracts it itself.
#[spacetimedb::reducer]
pub fn expire_background_wait(ctx: &ReducerContext, id: i64) -> Result<(), String> {
    let cutoff = background_wait_cutoff(&crate::support::now(ctx))?;
    let Some(row) = hook_task(ctx, id)? else {
        return Ok(());
    };
    let Some(agent) = current_agent(&AgentTables(ctx), id) else {
        return Ok(());
    };
    if background_wait_expired(&row, &agent, &cutoff) {
        flip_to_review(ctx, row)?;
    }
    Ok(())
}

/// `DetectCrashedAgent` in `docs/specs/agent-health.allium`, decided on the
/// stored row: the board saw `window_seen` go under a task it read as
/// running, and its copy may be stale. Ok means the crash applied.
#[spacetimedb::reducer]
pub fn mark_agent_crashed(
    ctx: &ReducerContext,
    id: i64,
    window_seen: String,
    launch_seen: i64,
    actor: String,
) -> Result<(), String> {
    validate_actor(ctx, &actor)?;
    let Some(row) = ctx.db.tasks().id().find(id) else {
        return Err(format!("task {id} not found"));
    };
    require_acting_for_task_host(ctx, &row)?;
    let held = current_agent(&AgentTables(ctx), id);
    check_crash(&row, held.as_ref(), &window_seen, launch_seen)?;
    patch_task_row(ctx, id, crash_patch(), false, None, &actor)?;
    subagent_clear_and_void_pending_stop(ctx, id)
}

/// Whether [`mark_agent_crashed`] applies to `row`, whose current agent
/// is `agent`; shared with the board's in-memory twin.
pub fn check_crash(
    row: &Task,
    agent: Option<&Agent>,
    window_seen: &str,
    launch_seen: i64,
) -> Result<(), String> {
    if row.status != RUNNING {
        return Err(format!("task {} {NOT_RUNNING}", row.id));
    }
    check_holds_window(row.id, agent, window_seen, launch_seen)
}

const NOT_RUNNING: &str = "is not running";
const STILL_RUNNING: &str = "is running";
const HOLDS_ANOTHER_WINDOW: &str = "no longer holds window";

/// Whether `why`, a refusal of [`mark_agent_crashed`] or
/// [`release_agent_window`], is one a stale board copy earns: the row moved
/// on, or its agent holds another window or launch. Any other refusal is a
/// fault (`agent-health.allium: DetectCrashedAgent`).
pub fn is_stale_window_gone_refusal(why: &str) -> bool {
    why.ends_with(&format!(" {NOT_RUNNING}"))
        || why.ends_with(&format!(" {STILL_RUNNING}"))
        || why.contains(&format!(" {HOLDS_ANOTHER_WINDOW} "))
}

/// The agent-holds-the-window half of [`check_crash`] and
/// [`check_stopped_window_release`]: the window, from the launch the check
/// saw (`core.allium: Agent.window_launch`).
fn check_holds_window(
    id: i64,
    agent: Option<&Agent>,
    window_seen: &str,
    launch_seen: i64,
) -> Result<(), String> {
    let holds = agent.is_some_and(|a| {
        !window_seen.is_empty() && a.tmux_window == window_seen && a.window_launch == launch_seen
    });
    if !holds {
        return Err(format!(
            "task {id} {HOLDS_ANOTHER_WINDOW} {window_seen:?} from launch {launch_seen}"
        ));
    }
    Ok(())
}

/// `ForgetWindowOfStoppedAgent` in `docs/specs/agent-health.allium`, decided
/// on the stored row: the board saw `window_seen` go under a task it read as
/// stopped, and its copy may be stale. Ok means the window was released.
#[spacetimedb::reducer]
pub fn release_agent_window(
    ctx: &ReducerContext,
    id: i64,
    window_seen: String,
    launch_seen: i64,
    actor: String,
) -> Result<(), String> {
    validate_actor(ctx, &actor)?;
    let Some(row) = ctx.db.tasks().id().find(id) else {
        return Err(format!("task {id} not found"));
    };
    require_acting_for_task_host(ctx, &row)?;
    let held = current_agent(&AgentTables(ctx), id);
    check_stopped_window_release(&row, held.as_ref(), &window_seen, launch_seen)?;
    patch_task_row(ctx, id, window_release_patch(), false, None, &actor)
}

/// Whether [`release_agent_window`] applies to `row`, whose current agent
/// is `agent`; shared with the board's in-memory twin.
pub fn check_stopped_window_release(
    row: &Task,
    agent: Option<&Agent>,
    window_seen: &str,
    launch_seen: i64,
) -> Result<(), String> {
    if row.status == RUNNING {
        return Err(format!("task {} {STILL_RUNNING}", row.id));
    }
    check_holds_window(row.id, agent, window_seen, launch_seen)
}

/// What [`release_agent_window`] writes to the row; shared with the board's
/// in-memory twin.
pub fn window_release_patch() -> TaskPatch {
    TaskPatch {
        tmux_window: Some(String::new()),
        ..TaskPatch::default()
    }
}

/// What [`mark_agent_crashed`] writes to the row; shared with the board's
/// in-memory twin.
pub fn crash_patch() -> TaskPatch {
    TaskPatch {
        sub_status: Some("crashed".to_string()),
        ..window_release_patch()
    }
}

/// The condition [`expire_background_wait`] applies the Stop under; shared
/// with the board's in-memory twin. Both clocks must have passed `cutoff`: a
/// turn that started without voiding the Stop is not waiting.
pub fn background_wait_expired(row: &Task, agent: &Agent, cutoff: &str) -> bool {
    row.status == RUNNING
        && agent.waiting_on_background()
        && agent.live_subagents == 0
        && !agent.stop_pending_at.is_empty()
        && agent.stop_pending_at.as_str() <= cutoff
        && (agent.last_pre_tool_use_at.is_empty() || agent.last_pre_tool_use_at.as_str() <= cutoff)
}

/// `HookPreToolUse` in `docs/specs/agent-health.allium`. A missing task, or
/// one that is not `Running`, is a silent no-op — matching the SQL `UPDATE
/// ... WHERE id = ? AND status = ?` that simply touches zero rows. `sub_status`
/// arrives already resolved: the classification (`classify_agent_activity`)
/// runs on the client, against a snapshot it already paid to read — this
/// reducer only applies the decision. `at` is the client's clock (second
/// precision, matching `tasks.rs::record_pre_tool_use`'s `format_datetime`).
#[spacetimedb::reducer]
pub fn record_pre_tool_use(
    ctx: &ReducerContext,
    id: i64,
    sub_status: String,
    at: String,
) -> Result<(), String> {
    let Some(row) = hook_task(ctx, id)? else {
        return Ok(());
    };
    if row.status != RUNNING {
        return Ok(());
    }
    update_current_agent(&mut AgentTables(ctx), id, |agent| Agent {
        last_pre_tool_use_at: at,
        ..agent
    });
    write_hook_task(ctx, Task { sub_status, ..row })
}

/// `HookNotification` in `docs/specs/agent-health.allium`. `mode` arrives
/// already resolved from the notification kind — `NotificationWrite::from_kind`
/// runs on the client, same reasoning as `record_pre_tool_use`'s `sub_status`
/// — so this reducer only applies one of four already-decided writes. The
/// live-work predicate for `raise_if_no_own_work_live` is the one thing
/// evaluated HERE rather than on the client: it must read the row's committed
/// `live_subagents` at write time, not a snapshot that could be
/// stale by the time this reducer runs (`agent-health.allium: HookNotification`'s
/// "Evaluation time" guidance). `at` is the client's clock (millisecond
/// precision, `encode::stamp`).
#[spacetimedb::reducer]
pub fn record_notification(
    ctx: &ReducerContext,
    id: i64,
    mode: String,
    at: String,
) -> Result<(), String> {
    if mode == "ignore" {
        return Ok(());
    }
    let Some(row) = hook_task(ctx, id)? else {
        return Ok(());
    };
    if row.status != RUNNING {
        return Ok(());
    }
    let stamp = |ctx: &ReducerContext, at: String| {
        update_current_agent(&mut AgentTables(ctx), id, |agent| Agent {
            last_notification_at: at,
            ..agent
        });
    };
    match mode.as_str() {
        "clear" => {
            stamp(ctx, String::new());
            write_hook_task(
                ctx,
                Task {
                    sub_status: ACTIVE.into(),
                    ..row
                },
            )
        }
        "raise" => {
            stamp(ctx, at);
            write_hook_task(
                ctx,
                Task {
                    sub_status: NEEDS_INPUT.into(),
                    ..row
                },
            )
        }
        "raise_if_no_own_work_live" => {
            // Read at write time, from the agent's committed state: live
            // subagents, or a wait on background work.
            let busy = current_agent(&AgentTables(ctx), id)
                .is_some_and(|a| a.live_subagents > 0 || a.waiting_on_background());
            if !busy {
                stamp(ctx, at);
                write_hook_task(
                    ctx,
                    Task {
                        sub_status: NEEDS_INPUT.into(),
                        ..row
                    },
                )
            } else {
                Ok(())
            }
        }
        other => Err(format!("unknown notification mode {other:?}")),
    }
}

/// `HookSessionState` in `docs/specs/agent-health.allium`: the session's
/// busy flag lands on the task's current agent. A task that is not running
/// writes nothing, like `record_pre_tool_use`.
#[spacetimedb::reducer]
pub fn record_session_state(ctx: &ReducerContext, id: i64, busy: bool) -> Result<(), String> {
    let Some(row) = hook_task(ctx, id)? else {
        return Ok(());
    };
    if row.status != RUNNING {
        return Ok(());
    }
    update_current_agent(&mut AgentTables(ctx), id, |agent| Agent {
        session_busy: busy,
        ..agent
    });
    Ok(())
}

/// `HookUserPromptSubmit` in `docs/specs/agent-health.allium`. Refuses when the
/// task is neither `Running` nor `Review` (including when it does not exist)
/// — see this file's "Agent session state" section header for why that is
/// what lets the client read `Resumed` vs. `Refreshed` back unambiguously.
///
/// `activity_at` is what `last_pre_tool_use_at` takes; `prompt_at` is
/// compared against `stop_pending_at` to decide whether to void it. The board
/// passes the same client `now` for both, at millisecond precision
/// (`encode::stamp`). Ties (equal timestamps)
/// preserve the bit; a `stop_pending_at` predating the field (the module's
/// empty-string sentinel) reads as "fired before any prompt" and is voided.
/// Both are EVENT times, not this write's commit time — see this file's
/// section header for why that matters here specifically.
#[spacetimedb::reducer]
pub fn record_user_prompt_submit(
    ctx: &ReducerContext,
    id: i64,
    activity_at: String,
    prompt_at: String,
) -> Result<(), String> {
    let Some(row) = hook_task(ctx, id)? else {
        return Err(format!("task {id} not found"));
    };
    if row.status != RUNNING && row.status != REVIEW {
        return Err(format!("task {id} is neither running nor in review"));
    }
    let resumed = row.status == REVIEW;
    let epic_id = row.epic_id;
    update_current_agent(&mut AgentTables(ctx), id, |agent| {
        let void_pending_stop = agent.stop_pending
            && (agent.stop_pending_at.is_empty()
                || agent.stop_pending_at.as_str() < prompt_at.as_str());
        Agent {
            last_pre_tool_use_at: activity_at,
            stop_pending: agent.stop_pending && !void_pending_stop,
            ..agent
        }
    });
    write_hook_task(
        ctx,
        Task {
            status: RUNNING.into(),
            sub_status: ACTIVE.into(),
            ..row
        },
    )?;
    if resumed {
        recalculate_epic_chain(ctx, epic_id);
    }
    Ok(())
}

/// Atomically set `pr_learnings_gate_shown_at` if it is not already set.
/// Refusal carries the "already shown or task missing" answer the same way
/// `request_dispatch` reports a lost race — the client reads `Applied` as
/// `true` ("this call set it, block the PR") and `Refused` as `false` via
/// `ReducerOutcome::won()`, no read-back needed. `at` is the client's clock.
#[spacetimedb::reducer]
pub fn mark_pr_learnings_gate_shown(
    ctx: &ReducerContext,
    id: i64,
    at: String,
) -> Result<(), String> {
    let Some(row) = ctx.db.tasks().id().find(id) else {
        return Err(format!("task {id} not found"));
    };
    if !row.pr_learnings_gate_shown_at.is_empty() {
        return Err(format!("task {id} has already shown the PR learnings gate"));
    }
    write_hook_task(
        ctx,
        Task {
            pr_learnings_gate_shown_at: at,
            ..row
        },
    )
}
