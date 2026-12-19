//! Tasks and epics: patches, create/patch/delete, the epic status chain and the backlog claim.

use super::*;

/// The only way a task reaches the store.
///
/// Every writer goes through here so the ownership rule is unavoidable rather
/// than merely available. A free `validate_task_ownership` makes the rule
/// *callable*; this makes it the only path, which is what stops Phase 6's
/// writer from being asked by a doc comment to remember it.
///
/// It is also what makes [`SCRATCH_OWNER`] load-bearing instead of decorative:
/// the burn's throwaway rows and the probe row are epic-less, so without an
/// owner they are rows this function refuses.
///
/// Upserts by id, which is what makes a re-seed a no-op. An id of zero means
/// "generate one", so it can only be an insert.
pub(crate) fn write_task(ctx: &ReducerContext, row: Task, actor: &str) -> Result<(), String> {
    // The six live-session facts are the current agent's since A4: the Task
    // row never holds one, whatever the caller built it from.
    store_task(ctx, without_session_facts(row), Some(actor)).map(|_| ())
}

/// [`write_task`] without blanking the six session facts: for `seed_tasks`
/// alone, so a pre-A4 snapshot's facts reach the store for
/// `backfill_agents` to move onto the tasks' agents.
pub(crate) fn write_task_keeping_session_facts(
    ctx: &ReducerContext,
    row: Task,
) -> Result<(), String> {
    store_task(ctx, row, None).map(|_| ())
}

/// The body of [`write_task_keeping_session_facts`], answering the row as
/// stored. A create's generated id exists only here, and
/// [`create_task_signalled`] needs it in the same transaction.
/// `actor` is who made the write; `None` for a restore, which records no
/// change (`tasks.allium: TaskWriteRecordsItsChange`).
fn store_task(ctx: &ReducerContext, row: Task, actor: Option<&str>) -> Result<Task, String> {
    validate_task_ownership(row.epic_id, &row.owner)
        .map_err(|why| format!("task {}: {why}", spacetimedb::Uuid::from_u128(row.id)))?;
    validate_status("task", row.id, &row.status)?;
    let prior = if row.id != 0 {
        ctx.db.tasks().id().find(row.id)
    } else {
        None
    };
    // THE ONE SEAM FOR SUB-STATUS LEGALITY. Every writer that moves a task's
    // sub_status — the patch, the batch, the hook reducers — arrives here.
    check_sub_status_write(prior.as_ref(), &row)?;
    // A restore brings its rows back as they were; every other write is held
    // to the rule.
    if actor.is_some() {
        check_base_branch_write(prior.as_ref(), &row)?;
        check_model_write(prior.as_ref(), &row)?;
    }
    // A TASK BORN IN DONE IS A COMPLETED TASK. `stamps_completion` covers every
    // TRANSITION into done, but a create is not a transition, and a Done card
    // with no `completed_at` sorts to the bottom of the column forever
    // (`board-layout.allium`, "Done Column Ordering"). The SQLite side stamps
    // it in `insert_task_row` for the same reason. Nothing creates a Done task
    // today; this is here so that whatever does first does not have to know.
    // A CREATED TASK IS ARMED FROM ITS OWN SCHEDULE (`schedules.allium:
    // SetSchedule`), whichever reducer creates it: a client cannot plant a
    // `next_due` or a `schedule_error`, and an invalid cron creates nothing.
    // A seed keeps its real id and is restored as it was.
    let row = if row.id == 0 {
        let row = with_epic_model_default(row, |id| {
            ctx.db.epics().id().find(id).map(|e| (e.parent_epic_id, e.default_task_model))
        })?;
        with_repository_wrap_up_default(arm_created_task(row, &now(ctx))?, || {
            ctx.db.repo_paths().iter().collect()
        })
    } else {
        row
    };
    let row = if row.status == DONE && row.completed_at.is_empty() {
        Task {
            completed_at: now(ctx),
            ..row
        }
    } else {
        row
    };
    if let Some(prior) = prior.as_ref() {
        end_marks_on_finish(ctx, prior, &row);
        drop_ready_mark_on_leaving_backlog(ctx, prior, &row);
        log_entering_review(ctx, prior, &row)?;
    }
    if prior.is_some() {
        let row = ctx.db.tasks().id().update(row);
        // `agents.allium`: EndAgentWhenWorktreeGoes, in the same transaction
        // as the write.
        follow_task_write(&mut AgentTables(ctx), prior.as_ref(), &row);
        if let Some(actor) = actor {
            record_task_changes(ctx, prior.as_ref(), &row, actor);
        }
        Ok(row)
    } else {
        let created = row.id == 0;
        let mut row = row;
        if created {
            row.sort_order = creation_rank(ctx, row.sort_order)?;
            row.id = fresh_uuid(ctx)?;
        }
        let row = ctx.db.tasks().insert(row);
        // `agents.allium`: AssignAgentOnTaskCreated (A17), in the same
        // transaction as the insert. Only a generated id is a creation: a
        // seed keeps its id and brings its own agents.
        if created {
            assign_agent_on_task_created(&mut AgentTables(ctx), row.id);
            if let Some(actor) = actor {
                record_task_changes(ctx, None, &row, actor);
            }
        }
        Ok(row)
    }
}

/// Reset every stored task whose sub_status its status does not allow to
/// `default_sub_status(status)`, once: run by `stamp_rules_version_on_connect`
/// for a store below `SUB_STATUS_FIT_RULES_VERSION`
/// (`tasks.allium: SubStatusAutoreset`). Written straight to the table: the
/// reset is not a task event, so no agent or mark follows it.
pub fn reset_unfit_sub_statuses(ctx: &ReducerContext) {
    let odd: Vec<Task> = ctx
        .db
        .tasks()
        .iter()
        .filter(|t| validate_sub_status(&t.status, &t.sub_status).is_err())
        .collect();
    for task in odd {
        ctx.db.tasks().id().update(with_fit_sub_status(task));
    }
}

/// The task with a sub_status its status allows: unchanged when it already
/// does, else `default_sub_status(status)`. The migration above and
/// `seed_tasks` share it (`spacetime-seed.allium: SeedsNormaliseLikeMigrations`).
pub fn with_fit_sub_status(task: Task) -> Task {
    if validate_sub_status(&task.status, &task.sub_status).is_ok() {
        return task;
    }
    let sub_status = default_sub_status(&task.status).to_string();
    Task { sub_status, ..task }
}

// Seeding

// One reducer per table, each taking a BATCH.
//
// Per table rather than one generic reducer, because the module has to name the
// row type either way and a match over a JSON blob would move the column list
// from the compiler's problem to ours — on the one code path whose whole job is
// to not lose a column.
//
// Batched rather than per row, because every call is a round trip and a real
// board has thousands of rows. The caller chunks; see `SpacetimeCliStore` for
// the size it picks and why.
//
// Every one of these is an UPSERT: a row whose key is present is overwritten
// with this version of it, a row whose key is absent is inserted. That is what
// makes a second restore a no-op and a restore interrupted halfway safe to run
// again.

/// `core.allium: OwnerTracksUserBoardTask`, as a predicate.
///
/// Both directions refuse: an epic-less task with no owner, and an epic task
/// that carries one. The spec says why; the short version is that two answers
/// to "whose board is this?" are worse than none.
///
/// A free function rather than reducer-inline code so it can be tested without
/// a live `ReducerContext`. [`write_task`] is what makes it unavoidable.
/// Both arguments are in the STORE's vocabulary, not the domain's: `0` is no
/// epic and `""` is no owner. See "Absence is a sentinel, not a null" in this
/// file's header. Whitespace counts as absent too — a blank owner answers
/// nothing while passing any test for presence, which is the gap this closes.
pub fn validate_task_ownership(epic_id: u128, owner: &str) -> Result<(), String> {
    let has_epic = epic_id != 0;
    let has_owner = !owner.trim().is_empty();
    match (has_epic, has_owner) {
        (false, false) => Err("a task with no epic sits on a user board and needs an owner".into()),
        (true, true) => Err(format!(
            "task is in epic {} and must not also carry the owner {owner:?}",
            spacetimedb::Uuid::from_u128(epic_id)
        )),
        _ => Ok(()),
    }
}

/// `tasks.allium: BaseBranchIsABranchName`: a written base branch is a name
/// `git check-ref-format --branch` accepts, and never one git would read as
/// an option or as HEAD. Checked only when the value is new or changed, so a
/// row stored before the rule stays writable.
pub fn check_base_branch_write(prior: Option<&Task>, row: &Task) -> Result<(), String> {
    if prior.is_some_and(|prior| prior.base_branch == row.base_branch)
        || is_valid_branch_name(&row.base_branch)
    {
        return Ok(());
    }
    Err(format!(
        "task {}: base branch '{}' is not a valid branch name",
        spacetimedb::Uuid::from_u128(row.id), row.base_branch
    ))
}

/// Task, epic default and orchestrator models (`tasks.allium:
/// ModelIsAKnownAlias`). The board's `TaskModel` spellings; a change here
/// moves [`RULES_VERSION`].
pub const MODEL_ALIASES: &[&str] = &[
    "haiku", "sonnet", "opus", "fable", "gpt-6.3-astra", "gpt-6.2-astra",
];

/// Refuse a `column` value outside `valid` when it is new or changed
/// (`prior` is the stored value, `None` for an insert), so a row stored
/// before the rule stays writable. `""` is no model and passes.
fn check_model_alias(
    what: &str,
    id: u128,
    column: &str,
    prior: Option<&str>,
    value: &str,
    valid: &[&str],
) -> Result<(), String> {
    if value.is_empty() || prior == Some(value) || valid.contains(&value) {
        return Ok(());
    }
    Err(format!(
        "{what} {}: unknown {column} '{value}' (valid: {})",
        spacetimedb::Uuid::from_u128(id), valid.join(", ")
    ))
}

/// `tasks.allium: ModelIsAKnownAlias` over a task write.
pub fn check_model_write(prior: Option<&Task>, row: &Task) -> Result<(), String> {
    check_model_alias(
        "task",
        row.id,
        "model",
        prior.map(|p| p.model.as_str()),
        &row.model,
        MODEL_ALIASES,
    )
}

/// `epics.allium: OrchestratorModelIsAKnownAlias` over an epic write of
/// `value`; `prior` is the stored value, `None` for a create.
pub fn check_orchestrator_model_write(
    id: u128,
    prior: Option<&str>,
    value: &str,
) -> Result<(), String> {
    check_model_alias(
        "epic",
        id,
        "orchestrator_model",
        prior,
        value,
        MODEL_ALIASES,
    )
}

/// `epics.allium: DefaultTaskModelIsAKnownAlias` over an epic write of
/// `value`; `prior` is the stored value, `None` for a create.
pub fn check_default_task_model_write(
    id: u128,
    prior: Option<&str>,
    value: &str,
) -> Result<(), String> {
    check_model_alias(
        "epic",
        id,
        "default_task_model",
        prior,
        value,
        MODEL_ALIASES,
    )
}

/// `tasks.allium: NewTaskCopiesItsEpicModel`. Only called for new rows,
/// after routing into a repo group. The lookup returns parent and local alias.
pub fn with_epic_model_default(
    mut row: Task,
    lookup: impl Fn(u128) -> Option<(u128, String)>,
) -> Result<Task, String> {
    let mut id = row.epic_id;
    let mut seen = std::collections::HashSet::new();
    while row.model.is_empty() && id != 0 {
        if !seen.insert(id) {
            return Err(format!(
                "cannot determine task model: cycle at epic {}",
                spacetimedb::Uuid::from_u128(id)
            ));
        }
        let (parent, model) = lookup(id).ok_or_else(|| {
            format!(
                "cannot determine task model: epic {} is missing",
                spacetimedb::Uuid::from_u128(id)
            )
        })?;
        check_default_task_model_write(id, None, &model)?;
        row.model = model;
        id = parent;
    }
    Ok(row)
}

/// git's branch-name rules (`git check-ref-format --branch`), written out
/// because the module cannot run git. Stricter in one place: `@`, which git
/// accepts only by expanding it to the current branch.
pub fn is_valid_branch_name(name: &str) -> bool {
    let forbidden_char = |c: char| c.is_ascii_control() || " ~^:?*[\\".contains(c);
    !(name.is_empty()
        || name == "HEAD"
        || name == "@"
        || name.starts_with('-')
        || name.starts_with('/')
        || name.ends_with('/')
        || name.ends_with('.')
        || name.contains("..")
        || name.contains("//")
        || name.contains("@{")
        || name.chars().any(forbidden_char)
        || name
            .split('/')
            .any(|part| part.starts_with('.') || part.ends_with(".lock")))
}

// Mutations (Phase 6)
//
// EVERY SHARED WRITE ENTERS HERE. `sync.allium: BoardWritesThroughTheStore` is
// what makes that true from the client's side; this section is the other half.
// The seed reducers above are not an exception — they are the restore path, and
// `spacetime-seed.allium` scopes them to it.
//
// WHY A REDUCER PER MUTATION rather than one "apply this row" entry point. Two
// reasons, and the second is the load-bearing one:
//
//   1. A reducer is a transaction. Whatever a mutation has to keep true — an
//      epic's derived status, a claim that only one host may win — is kept true
//      inside the same transaction as the write, so no client ever observes the
//      half-way state. `sync.allium: EveryMutationIsAtomicAndAnswered`.
//   2. A full-row write is a full-row CLOBBER. Two hosts editing different
//      fields of the same task would each send a complete row built from what
//      they last saw, and the later one would undo the earlier one's change to
//      a field it never touched. The patch reducers below take one `Option` per
//      field, where `None` means "leave it alone" — so two hosts touching
//      different fields converge on both changes rather than on one.
//
// `Option` IS FINE IN A REDUCER ARGUMENT. The module header's "absence is a
// sentinel" rule is about COLUMNS, because a subscription is a `WHERE` clause
// and SQL cannot filter an optional column. An argument is never filtered on,
// so the patch structs below use `Option` for the thing it is actually good at:
// distinguishing "set this to absent" (`Some("")`) from "do not touch it"
// (`None`).

/// One field of a patch: `None` leaves it alone.
///
/// A type alias rather than a bare `Option`, so the intent reads at every use
/// site. The inner value is already the column's own type, absence sentinel
/// included — `Some(String::new())` clears a string column.
pub(crate) type Patch<T> = Option<T>;

/// The fields of a task a patch may change.
///
/// `id` is not among them: it names the row rather than describing it. Neither
/// is `created_at`, which records something that already happened.
#[derive(spacetimedb::SpacetimeType, Clone, Debug, Default)]
pub struct TaskPatch {
    pub title: Patch<String>,
    pub description: Patch<String>,
    pub repo_path: Patch<String>,
    pub status: Patch<String>,
    pub worktree: Patch<String>,
    /// The six session facts below (the window, the two hook timestamps, the
    /// subagent count, the deferred Stop and its time) are the task's CURRENT
    /// AGENT's since A4: `patch_task` applies them there, never to the Task.
    pub tmux_window: Patch<String>,
    pub plan_path: Patch<String>,
    pub epic_id: Patch<u128>,
    pub sub_status: Patch<String>,
    pub tag: Patch<String>,
    /// Doubly optional, and the one place the module's sentinel rule does not
    /// reach: `sort_order` is a genuinely nullable column (see the header), so
    /// "do not touch" and "set to null" are two different `None`s and need two
    /// levels to tell apart.
    pub sort_order: Patch<Option<i64>>,
    pub base_branch: Patch<String>,
    pub external_id: Patch<String>,
    pub labels: Patch<String>,
    pub last_pre_tool_use_at: Patch<String>,
    pub last_notification_at: Patch<String>,
    pub wrap_up_mode: Patch<String>,
    pub url: Patch<String>,
    pub url_type: Patch<String>,
    pub pr_learnings_gate_shown_at: Patch<String>,
    pub auto_run_plan: Patch<bool>,
    pub live_subagents: Patch<i64>,
    pub stop_pending: Patch<bool>,
    pub stop_pending_at: Patch<String>,
    pub last_peer_message_sent_at: Patch<String>,
    pub last_peer_message_received_at: Patch<String>,
    pub phoenix: Patch<bool>,
    pub owner: Patch<String>,
    pub completed_at: Patch<String>,
    /// A cron string sets the schedule, `""` clears it
    /// (`schedules.allium: SetSchedule`, `ClearSchedule`). Not applied by
    /// [`apply_task_patch`]: `next_due` and `schedule_error` move with it, and
    /// the set can be refused, so `patch_task` applies it through
    /// [`schedule_after_patch`] after the rest of the patch and its status
    /// effects.
    pub schedule: Patch<String>,
    /// A model alias sets it, `""` clears it back to the opus default
    /// (`tasks.allium: SetModel`).
    pub model: Patch<String>,
    pub code_mode_off: Patch<bool>,
}

impl EpicPatch {
    /// True when the patch names no field.
    pub fn is_empty(&self) -> bool {
        let EpicPatch {
            title,
            description,
            status,
            plan_path,
            sort_order,
            parent_epic_id,
            feed_command,
            feed_interval_secs,
            group_by_repo,
            feed_role,
            origin,
            feed_append_only,
            completed_at,
            orchestrator_model,
            default_task_model,
            ephemeral,
            board_orchestrator_edit,
            board_close_reason,
        } = self;
        title.is_none()
            && description.is_none()
            && status.is_none()
            && plan_path.is_none()
            && sort_order.is_none()
            && parent_epic_id.is_none()
            && feed_command.is_none()
            && feed_interval_secs.is_none()
            && group_by_repo.is_none()
            && feed_role.is_none()
            && origin.is_none()
            && feed_append_only.is_none()
            && completed_at.is_none()
            && orchestrator_model.is_none()
            && default_task_model.is_none()
            && ephemeral.is_none()
            && board_orchestrator_edit.is_none()
            && board_close_reason.is_none()
    }
}

/// The fields of an epic a patch may change.
#[derive(spacetimedb::SpacetimeType, Clone, Debug, Default)]
pub struct EpicPatch {
    pub title: Patch<String>,
    pub description: Patch<String>,
    pub status: Patch<String>,
    pub plan_path: Patch<String>,
    pub sort_order: Patch<Option<i64>>,
    pub parent_epic_id: Patch<u128>,
    pub feed_command: Patch<String>,
    pub feed_interval_secs: Patch<i64>,
    pub group_by_repo: Patch<bool>,
    pub feed_role: Patch<String>,
    pub origin: Patch<String>,
    pub feed_append_only: Patch<bool>,
    pub completed_at: Patch<String>,
    /// A model alias sets it, `""` clears it (`epics.allium:
    /// UpdateEpicViaMcp`).
    pub orchestrator_model: Patch<String>,
    pub default_task_model: Patch<String>,
    /// Caller identity for every board orchestrator edit, even without a status.
    pub board_orchestrator_edit: Patch<bool>,
    /// Present only on the board orchestrator's dedicated close.
    pub board_close_reason: Patch<String>,
    pub ephemeral: Patch<bool>,
}

/// Apply a task patch. Extracted from the reducer so it is testable without a
/// store — see the macro's note about what it does not guarantee.
///
/// A patch that MOVES `status` and names no `sub_status` resets the sub-status
/// to the new status's default (`tasks.allium: SubStatusAutoreset`,
/// `core.allium: DefaultSubStatusPerStatus`), so no caller has to remember it.
/// A repeated status is no move: the editor sends it on every save.
pub fn apply_task_patch(row: &mut Task, patch: TaskPatch) {
    let prior_status = row.status.clone();
    let names_sub_status = patch.sub_status.is_some();
    apply_task_patch_fields(row, patch);
    if !names_sub_status && row.status != prior_status {
        row.sub_status = default_sub_status(&row.status).to_string();
    }
}

fn apply_task_patch_fields(row: &mut Task, patch: TaskPatch) {
    apply_patch!(
        row,
        patch,
        title,
        description,
        repo_path,
        status,
        worktree,
        plan_path,
        epic_id,
        sub_status,
        tag,
        sort_order,
        base_branch,
        external_id,
        labels,
        wrap_up_mode,
        url,
        url_type,
        pr_learnings_gate_shown_at,
        auto_run_plan,
        last_peer_message_sent_at,
        last_peer_message_received_at,
        phoenix,
        owner,
        completed_at,
        model,
        code_mode_off,
    );
}

/// Apply an epic patch. See [`apply_task_patch`].
pub fn apply_epic_patch(row: &mut Epic, patch: EpicPatch) {
    apply_patch!(
        row,
        patch,
        title,
        description,
        status,
        plan_path,
        sort_order,
        parent_epic_id,
        feed_command,
        feed_interval_secs,
        group_by_repo,
        feed_role,
        origin,
        feed_append_only,
        completed_at,
        orchestrator_model,
        default_task_model,
        ephemeral,
    );
}

// -- Tasks ------------------------------------------------------------------

/// Create a task, and recalculate the epic it lands in.
///
/// The row arrives with `id = 0`, which is how `#[auto_inc]` is asked to
/// generate one. The caller learns the generated id by watching the row arrive
/// on its subscription, because a reducer returns no value — see
/// `sync.allium: EveryMutationIsAtomicAndAnswered`.
#[spacetimedb::reducer]
pub fn create_task(ctx: &ReducerContext, row: Task, actor: String) -> Result<(), String> {
    validate_actor(ctx, &actor)?;
    check_epic_exists(ctx, "task", row.epic_id)?;
    // Into the per-repo sub-epic when the epic named is a grouped root
    // (`epics.allium`'s routing note). Every client gets the same placement.
    let epic_id = route_to_repo_group(ctx, row.epic_id, &row.repo_path)?;
    let (owner, created_by) = stamp_new_task(ctx, &row);
    write_task(
        ctx,
        Task {
            // Never trust an incoming id on a create. A caller that supplied
            // one would be choosing an id the store has not reserved, and the
            // next generated id would collide with it.
            id: 0,
            epic_id,
            owner,
            created_by,
            ..row
        },
        &actor,
    )?;
    recalculate_epic_chain(ctx, epic_id);
    Ok(())
}

/// The `owner` and `created_by` a created task is stored with: the caller's,
/// whatever the row says (`store-split.allium: IdentitiesAreTheCallers`).
/// A task in an epic has no owner, so only an epic-less one is stamped.
fn stamp_new_task(ctx: &ReducerContext, row: &Task) -> (String, String) {
    let owner = if row.epic_id == 0 {
        caller_stamp(ctx, row.owner.clone())
    } else {
        row.owner.clone()
    };
    (owner, caller_stamp(ctx, row.created_by.clone()))
}

/// [`create_task`], and mark the new task unseen for every known person when it
/// lands in an epic (`mcp-task-tools.allium: CreateTaskViaMcp`,
/// SignalMarksTheTaskForEveryone).
///
/// A separate reducer rather than a flag on `create_task`: the caller learns
/// the generated id only after the row arrives, so the marks cannot be a second
/// call, and widening `create_task` would break every existing caller and
/// binding. A task with no epic is created plain: nobody follows it.
#[spacetimedb::reducer]
pub fn create_task_signalled(ctx: &ReducerContext, row: Task, actor: String) -> Result<(), String> {
    validate_actor(ctx, &actor)?;
    check_epic_exists(ctx, "task", row.epic_id)?;
    let epic_id = route_to_repo_group(ctx, row.epic_id, &row.repo_path)?;
    let (owner, created_by) = stamp_new_task(ctx, &row);
    let stored = store_task(
        ctx,
        without_session_facts(Task {
            id: 0,
            epic_id,
            owner,
            created_by,
            ..row
        }),
        Some(&actor),
    )?;
    mark_task_unseen_for_everyone(ctx, stored.id, epic_id);
    recalculate_epic_chain(ctx, epic_id);
    Ok(())
}

/// Change some fields of a task, and recalculate whatever epics it touched.
/// `store-split.allium: APatchOnAMissingRowIsRefused`.
#[spacetimedb::reducer]
pub fn patch_task(
    ctx: &ReducerContext,
    id: u128,
    patch: TaskPatch,
    actor: String,
) -> Result<(), String> {
    validate_actor(ctx, &actor)?;
    patch_task_row(ctx, id, patch, false, &actor)
}

/// [`patch_task`]'s body, shared with [`update_task`] so the two cannot drift.
///
/// `as_update` is set by [`update_task`] and feed ingest's Done move, and
/// makes the two differences: a move into Done stamps `completed_at` whatever
/// the patch names, and one that leaves host work writes a close row
/// (`UpdateTaskDoneWritesACloseRow`). `patch_task` leaves a named
/// completion alone, because its callers (seeds, feeds, a manual Done reorder)
/// name one on purpose; the board's `update_task` does not, and what it
/// forwards is whatever its in-memory row holds, which may be stale.
pub(crate) fn patch_task_row(
    ctx: &ReducerContext,
    id: u128,
    patch: TaskPatch,
    as_update: bool,
    actor: &str,
) -> Result<(), String> {
    let Some(mut row) = ctx.db.tasks().id().find(id) else {
        return Err(format!("task {} not found", spacetimedb::Uuid::from_u128(id)));
    };
    // Before anything is applied: a refused patch leaves the row untouched.
    check_task_patch(&row, &patch)?;
    let agent = current_agent(&AgentTables(ctx), id);
    check_session_patch(agent.is_some(), &patch)?;
    check_orchestrator_move(ctx, actor, &row, patch.status.as_deref())?;
    let was_in_epic = row.epic_id;
    let prior_status = row.status.clone();
    // Read before `apply_patch!` consumes the patch's fields.
    let caller_named_a_completion = patch.completed_at.is_some();
    let caller_named_stop_pending = patch.stop_pending.is_some();
    let session_patch = patch.clone();
    let schedule = patch.schedule.clone();
    // A repo change re-routes within a grouped subtree. A patch that repeats
    // the current repo (the editor sends it on every save) changes nothing to
    // route.
    let repo_changed_in_place = patch
        .repo_path
        .as_deref()
        .is_some_and(|repo| repo != row.repo_path);

    apply_task_patch(&mut row, patch);
    // Before any write, so a refusal leaves the row and its agent untouched.
    row = schedule_after_patch(&prior_status, row, schedule.as_deref(), &now(ctx))?;
    // The session facts go to the current agent (`agents.allium`, A4).
    update_current_agent(&mut AgentTables(ctx), id, |agent| {
        apply_session_patch(agent, &session_patch)
    });

    // The completion stamp is the store's, not the caller's, unless the caller
    // named one explicitly. A client that computed it from its own clock would
    // make the Done column's ordering depend on whose laptop was fast.
    // `update_task` takes that exception away: a value it names on entering
    // Done is a stale row's, so the stamp wins.
    if (as_update || !caller_named_a_completion)
        && stamps_completion(&prior_status, &row.status)
    {
        row.completed_at = now(ctx);
    }
    row.updated_at = now(ctx);
    // store-split.allium X2: the two transition rules the board's service used
    // to add on top of a patch. A move out of running clears a deferred Stop
    // unless the patch names it; a move into Done respawns a phoenix task (the
    // flag is the receipt, so a repeat patch cannot respawn twice).
    if patch_voids_pending_stop(&prior_status, &row.status, caller_named_stop_pending) {
        update_current_agent(&mut AgentTables(ctx), id, |agent| Agent {
            stop_pending: false,
            ..agent
        });
    }
    if should_respawn_phoenix(&prior_status, &row)
        && respawn_phoenix_successor_of(ctx, &row, &now(ctx))
    {
        row.phoenix = false;
    }

    let status_changed = prior_status != row.status;
    let finished = status_changed && row.status == DONE;
    // `ClosePrOnDone`, decided here on the store's own prior row, not on a
    // subscription view that may be stale: a move into Done that leaves a
    // pr-typed url writes a windowless close row, so the host that serves it
    // runs `gh pr close` and nothing else.
    let closed_task =
        (as_update && finished && close_has_host_work(&row, "")).then(|| row.clone());
    let given_up = launch_given_up_by(&prior_status, &row.status);
    write_task(ctx, row, actor)?;
    // `HandMoveReleasesAWindowTheBoardDidNotSee`: a window still held after the
    // patch is one the board's copy lacked, so it sent no kill. Its close row
    // also runs `ClosePrOnDone`, so it stands in for the windowless one below.
    let released_window = given_up.is_some() && release_unseen_window(ctx, id)?;
    if let (Some(task), false) = (closed_task, released_window) {
        request_close_teardown(ctx, &task, "", &now(ctx))?;
    }
    // `GivingUpTheLaunchCancelsTheDispatch`, after the status write.
    if let Some(reason) = given_up {
        fail_waiting_dispatch_requests_of(ctx, id, reason)?;
    }

    // ONLY WHEN THE DERIVATION'S INPUT MOVED. `derive_epic_status` reads the
    // child statuses and nothing else, so a patch that changes a url, a
    // sub-status or a timestamp cannot change any ancestor's answer — and
    // `patch_task` is the most frequent mutation on the board. Recalculating
    // unconditionally walked the whole ancestry, scanning tasks and epics at
    // each level, for every keystroke-driven write.
    //
    // The epic never changes here: `check_task_patch` refuses `epic_id`, and
    // `set_task_epic` owns the move.
    if status_changed {
        recalculate_epic_chain(ctx, was_in_epic);
    }
    if repo_changed_in_place {
        reroute_on_repo_change(ctx, id)?;
    }
    Ok(())
}

/// Shared by single and batch deletes in both stores.
pub fn unfinished_task_delete_refusal(id: u128) -> String {
    format!("task {}: cannot delete because it is not done", spacetimedb::Uuid::from_u128(id))
}

/// Delete a task and everything that only referred to it, keeping a
/// read-only archive record of it (`tasks.allium: ArchiveDeletedTask`).
///
/// The task's learnings stay linked to the archived id: `source_task_id`, its
/// `learning_retrievals` and its `learning_verdicts` are kept.
///
/// `tasks.allium: DeleteTask`'s `requires: task.status = done` is checked
/// again HERE, over this row's true status, not only by the TUI's
/// `DeleteKeyRouting` over a subscription view that can be stale. Permanent
/// delete makes a stale-view false pass irrecoverable. Refusing leaves the row
/// (and everything it would have retired or torn down) untouched.
#[spacetimedb::reducer]
pub fn delete_task(ctx: &ReducerContext, id: u128) -> Result<(), String> {
    let Some(row) = ctx.db.tasks().id().find(id) else {
        return Ok(());
    };
    if row.status != DONE {
        return Err(unfinished_task_delete_refusal(id));
    }
    let epic_id = row.epic_id;
    retire_task_if_feed_backed(ctx, epic_id, &row.external_id);
    archive_task_row(ctx, &row);
    ctx.db.tasks().id().delete(id);
    delete_task_side_effects(ctx, id)?;
    recalculate_epic_chain(ctx, epic_id);
    Ok(())
}

/// Every non-row side effect a task removal owes, beyond deleting the `tasks`
/// row itself: live-session state, failing the task's open requests and
/// deleting all of its request rows. NOT the learning links: a person's delete
/// archives the task and keeps them (`tasks.allium: ArchiveDeletedTask`), so
/// only `feed.rs`'s `delete_feed_task`, which archives nothing, detaches them
/// itself. SQLite gets most of
/// this for free from `ON DELETE CASCADE`/`SET NULL`; the module has no such
/// mechanism, so every path that deletes a task row explicitly reproduces it
/// by calling here — `delete_task` itself, `batch_delete`'s plain-task pass,
/// `delete_epic_subtree`, and `feed.rs`'s `delete_feed_task`. A second, hand-copied version of this
/// list is exactly how the latter two DRIFTED from `delete_task` and shipped
/// without it (task #4971's design doc flagged the gap).
pub(crate) fn delete_task_side_effects(ctx: &ReducerContext, task_id: u128) -> Result<(), String> {
    delete_agent_state_for(ctx, task_id);
    clear_task_marks(ctx, task_id);
    delete_ready_mark(ctx, task_id);
    delete_task_changes(ctx, task_id);
    // agents.allium: AgentsGoWithTheirTask. That frees their names (A4).
    delete_agents_of(&mut AgentTables(ctx), task_id);
    delete_work_package_links_to(ctx, WORK_PACKAGE_ITEM_TASK, task_id);
    // store-split.allium: DeletingATaskFailsItsOpenRequest (D8).
    fail_open_dispatch_requests_of(ctx, task_id, DISPATCH_REASON_TASK_DELETED)?;
    // store-split.allium: DeletingATaskFailsItsOpenSessionRequest (W9).
    fail_open_session_requests_of(ctx, task_id);
    // store-split.allium: DeletingATaskDeletesItsRequestRows. After the two
    // above, which cancel the open rows' timers.
    delete_request_rows_of(ctx, task_id);
    Ok(())
}

/// Move a task into an epic, out of one, or between two.
///
/// Separate from [`patch_task`] because it is the one field whose change has to
/// move something else with it: `core.allium: OwnerTracksUserBoardTask` ties
/// the owner to the epic being absent, so a task leaving its epic gains an
/// owner and a task joining one loses theirs. A patch route that could set
/// `epic_id` alone would produce a task on two boards or on none.
///
/// `owner` is what the task takes when it lands on a user board, and is ignored
/// when `epic_id` names an epic.
#[spacetimedb::reducer]
pub fn set_task_epic(
    ctx: &ReducerContext,
    id: u128,
    epic_id: u128,
    owner: String,
    actor: String,
) -> Result<(), String> {
    validate_actor(ctx, &actor)?;
    move_task_row(ctx, id, epic_id, owner, &actor)
}

/// [`set_task_epic`]'s body, shared with [`update_task`].
fn move_task_row(
    ctx: &ReducerContext,
    id: u128,
    epic_id: u128,
    owner: String,
    actor: &str,
) -> Result<(), String> {
    // A missing task is a refusal, not a no-op: the caller owes the operator
    // a not-found answer a pre-read of a stale view cannot give.
    let Some(task) = ctx.db.tasks().id().find(id) else {
        return Err(format!("task {} not found", spacetimedb::Uuid::from_u128(id)));
    };
    // The epic-exists check `patch_task` leaves to this reducer (see
    // `check_task_patch`): a missing epic would be written as a dangling id.
    check_epic_exists(ctx, &format!("task {}", spacetimedb::Uuid::from_u128(id)), epic_id)?;
    // Routed first, then compared: a task already in the per-repo sub-epic of
    // the grouped root it is "moved" onto is where it belongs.
    let epic_id = route_to_repo_group(ctx, epic_id, &task.repo_path)?;
    let was_in = task.epic_id;
    if was_in == epic_id {
        return Ok(());
    }
    write_task(
        ctx,
        Task {
            epic_id,
            // A task landing on a user board lands on the CALLER's
            // (`store-split.allium: IdentitiesAreTheCallers`).
            owner: if epic_id == 0 {
                caller_stamp(ctx, owner)
            } else {
                String::new()
            },
            updated_at: now(ctx),
            ..task
        },
        actor,
    )?;
    clear_unseen_for_task(ctx, id);
    // Both, and in that order. The one it left may now be complete; the one it
    // joined may no longer be.
    recalculate_epic_chain(ctx, was_in);
    recalculate_epic_chain(ctx, epic_id);
    Ok(())
}

/// Change a task's fields and, in the same call, its epic: one transaction, so
/// a refusal of either half leaves the task exactly as it was
/// (`tasks.allium: UpdateTaskIsOneTransaction`).
///
/// `epic_id` is `None` to leave the epic alone, `Some(0)` to detach onto a user
/// board (taking `owner`), `Some(n)` to move into epic `n`. Unlike
/// [`patch_task`], a missing task is an error: this is the board's
/// user-facing update, and the caller owes the operator a not-found answer
/// that a pre-read of a stale view cannot give.
///
/// The order of the two halves is the one the board used to choose: a call
/// that also changes the repo relinks first, so the patch's repo change
/// re-routes inside the subtree the relink named and the task ends where
/// routing by the NEW repo puts it; otherwise the patch goes first.
///
/// A move into Done that leaves a pr-typed url writes a close row
/// (`UpdateTaskDoneWritesACloseRow`).
///
/// `bookmarked` is `subscriber`'s own bookmark on the task, written last in the
/// same transaction (`mcp-task-tools.allium: UpdateTaskViaMcp`): a refusal of
/// it, such as a Done task or a call that moved the task into Done, undoes the
/// fields with it. `None` leaves the bookmark alone.
#[allow(clippy::too_many_arguments)]
#[spacetimedb::reducer]
pub fn update_task(
    ctx: &ReducerContext,
    id: u128,
    epic_id: Option<u128>,
    owner: String,
    patch: TaskPatch,
    subscriber: String,
    bookmarked: Option<bool>,
    actor: String,
) -> Result<(), String> {
    validate_actor(ctx, &actor)?;
    if ctx.db.tasks().id().find(id).is_none() {
        return Err(format!("task {} not found", spacetimedb::Uuid::from_u128(id)));
    }
    // Every refusal that can be read off the row and the patch is raised
    // before the first write. What only the write can see (the legality of the
    // sub-status the row will hold) is raised by a write, and the reducer's
    // rolled-back transaction undoes the half already done.
    if let Some(epic_id) = epic_id {
        check_epic_exists(ctx, &format!("task {}", spacetimedb::Uuid::from_u128(id)), epic_id)?;
    }
    let relink_first = patch.repo_path.is_some();
    match epic_id {
        Some(epic_id) if relink_first => {
            move_task_row(ctx, id, epic_id, owner, &actor)?;
            patch_task_row(ctx, id, patch, true, &actor)?;
        }
        Some(epic_id) => {
            patch_task_row(ctx, id, patch, true, &actor)?;
            move_task_row(ctx, id, epic_id, owner, &actor)?;
        }
        None => patch_task_row(ctx, id, patch, true, &actor)?,
    }
    match bookmarked {
        Some(bookmarked) => write_bookmark(ctx, subscriber, id, bookmarked),
        None => Ok(()),
    }
}

/// Atomically set `sub_status` for many tasks. One reducer taking the whole
/// batch, so it applies whole or not at all — `TaskCrud::batch_patch_sub_status`'s
/// own doc comment already promises this shape.
///
/// Each entry goes through [`write_task`], so the legality check holds here
/// too; an illegal entry is skipped.
///
/// No recalculation: `sub_status` is derived board state, not a
/// status/epic-linkage change (`TaskServiceApi::batch_patch_sub_status`'s doc
/// comment states this explicitly), so it carries no
/// epic recalculation obligation on either backing.
#[spacetimedb::reducer]
pub fn batch_patch_sub_status(
    ctx: &ReducerContext,
    updates: Vec<SubStatusUpdate>,
    actor: String,
) -> Result<(), String> {
    validate_actor(ctx, &actor)?;
    let stamp = now(ctx);
    for update in updates {
        let Some(row) = ctx.db.tasks().id().find(update.task_id) else {
            continue;
        };
        // A tick can have read the card before a confirmed approval arrived.
        if current_agent(&AgentTables(ctx), row.id).is_some_and(|a| a.waiting_on_approval) {
            continue;
        }
        // An entry the status does not allow is skipped, not fatal: the batch
        // is built from a board snapshot that may be a poll behind, and one
        // stale entry must not undo its neighbours. A refusal is decided
        // before `write_task` writes anything, so a skip leaves no trace.
        let _ = write_task(
            ctx,
            Task {
                sub_status: update.sub_status,
                updated_at: stamp.clone(),
                ..row
            },
            &actor,
        );
    }
    Ok(())
}

/// One `(task_id, sub_status)` pair in a [`batch_patch_sub_status`] call.
#[derive(spacetimedb::SpacetimeType, Clone, Debug)]
pub struct SubStatusUpdate {
    pub task_id: u128,
    pub sub_status: String,
}

// -- Epics ------------------------------------------------------------------

/// Create an epic. Backlog, by `epics.allium: CreateEpic`.
#[spacetimedb::reducer]
pub fn create_epic(ctx: &ReducerContext, row: Epic) -> Result<(), String> {
    validate_status("epic", row.id, &row.status)?;
    check_orchestrator_model_write(row.id, None, &row.orchestrator_model)?;
    check_default_task_model_write(row.id, None, &row.default_task_model)?;
    let row = settle_new_epic(ctx, row)?;
    let parent = row.parent_epic_id;
    let row = Epic { id: 0, ..row };
    check_epic_unique_among(&row, &ctx.epics_under(parent))?;
    insert_new_epic(ctx, row)?;
    // The new epic is a child of its parent and a parent has no children rule
    // it can break by gaining a backlog one — but the parent may have been
    // done, in which case it is not any more.
    recalculate_epic_chain(ctx, parent);
    Ok(())
}

/// Change some fields of an epic, then recalculate its parent chain.
///
/// The recalculation runs AFTER the patch, so a manual status move is what the
/// derivation sees as "current" — which is how `epics.allium`'s "manual
/// placements are preserved" rule and its two auto-transitions coexist.
#[spacetimedb::reducer]
pub fn patch_epic(ctx: &ReducerContext, id: u128, patch: EpicPatch) -> Result<(), String> {
    let Some(row) = ctx.db.epics().id().find(id) else {
        return Ok(());
    };
    patch_epic_row(ctx, row, patch)
}

/// Change an epic's fields in one transaction: a refusal of any part leaves
/// the epic as it was (`epics.allium: UpdateEpicIsOneTransaction`).
///
/// Unlike [`patch_epic`], a missing epic is an error: this is the board's
/// user-facing update.
#[spacetimedb::reducer]
pub fn update_epic(ctx: &ReducerContext, id: u128, patch: EpicPatch) -> Result<(), String> {
    patch_epic_row(ctx, require_epic(ctx, id)?, patch)
}

/// Set an epic's `group_by_repo` flag and, for a non-feed epic, move its tasks
/// to match, in one transaction: regroup when the flag turns on, flatten when
/// it turns off (`epics.allium: SetEpicGroupByRepoIsOneTransaction`).
///
/// The flag write is [`patch_epic`]'s, so its refusals (append-only) hold, and
/// a refusal of the move rolls the flag back with it. A missing epic is an
/// error, as in [`update_epic`].
#[spacetimedb::reducer]
pub fn set_epic_group_by_repo(
    ctx: &ReducerContext,
    id: u128,
    group_by_repo: bool,
) -> Result<(), String> {
    group_by_repo_rows(ctx, require_epic(ctx, id)?, group_by_repo)
}

/// The epic editor's save in one transaction: the fields, then the grouping,
/// then the orchestrator switch, so a refused part leaves nothing applied
/// (`epics.allium: EditEpicIsOneTransaction`). A missing epic is an error.
#[spacetimedb::reducer]
pub fn edit_epic(
    ctx: &ReducerContext,
    id: u128,
    patch: EpicPatch,
    group_by_repo: Option<bool>,
    switch: Option<SwitchChange>,
) -> Result<(), String> {
    let mut row = require_epic(ctx, id)?;
    if !patch.is_empty() {
        patch_epic_row(ctx, row, patch)?;
        row = require_epic(ctx, id)?;
    }
    if let Some(group_by_repo) = group_by_repo {
        group_by_repo_rows(ctx, row, group_by_repo)?;
    }
    if let Some(change) = switch {
        crate::orchestration::apply_switch_change(ctx, id, &change)?;
    }
    Ok(())
}

/// [`set_epic_group_by_repo`]'s body, shared with [`edit_epic`].
fn group_by_repo_rows(ctx: &ReducerContext, row: Epic, group_by_repo: bool) -> Result<(), String> {
    let id = row.id;
    patch_epic_row(
        ctx,
        row,
        EpicPatch {
            group_by_repo: Some(group_by_repo),
            ..EpicPatch::default()
        },
    )?;
    let Some(epic) = ctx.db.epics().id().find(id) else {
        return Ok(());
    };
    // Feed epics group through ingestion, not through the toggle.
    if !epic.feed_command.is_empty() {
        return Ok(());
    }
    if group_by_repo {
        crate::grouping::regroup_epic_rows(ctx, id)
    } else {
        crate::grouping::flatten_epic_rows(ctx, id)
    }
}

/// [`patch_epic`]'s body, shared with [`update_epic`].
fn patch_epic_row(ctx: &ReducerContext, mut row: Epic, patch: EpicPatch) -> Result<(), String> {
    if let Some(parent) = patch.parent_epic_id {
        if parent != 0 {
            require_epic(ctx, parent)?;
        }
    }
    if let Some(origin) = &patch.origin {
        check_origin_patch(&row.origin, origin)?;
    }
    check_epic_patch(&row, &patch, |id| {
        ctx.db.epics().id().find(id).map(|e| e.parent_epic_id)
    })?;
    let log = board_close_entry(ctx, &row, &patch)?;
    let prior_status = row.status.clone();
    let was_child_of = row.parent_epic_id;
    let caller_named_a_completion = patch.completed_at.is_some();

    // A real change of the command makes the caller its setter
    // (`FeedCommandAuthority`); setting the value it already has is not one.
    let command_changed = patch
        .feed_command
        .as_ref()
        .is_some_and(|c| *c != row.feed_command);

    let before = row.clone();
    let effects = prepare_epic_edit(ctx, &before, &mut row, patch)?;
    // Before any write, so a refusal leaves the epic as it was.
    if epic_uniqueness_inputs_changed(&before, &row) {
        check_epic_unique_among(&row, &ctx.epics_under(row.parent_epic_id))?;
    }
    if command_changed {
        row.feed_command_set_by = caller_identity(ctx);
    }
    if !caller_named_a_completion && stamps_completion(&prior_status, &row.status) {
        row.completed_at = now(ctx);
    }
    row.updated_at = now(ctx);
    validate_status("epic", row.id, &row.status)?;
    let child_of = row.parent_epic_id;
    if let Some(entry) = log {
        insert_board_log(ctx, entry);
    }
    if let Some(switch) = closing_change(ctx, &row, &prior_status) {
        ctx.db.host_orchestrations().id().update(switch);
    }
    ctx.db.epics().id().update(row);
    for switch in effects.switches_off {
        delete_orchestration(ctx, &switch);
    }

    recalculate_epic_chain(ctx, effects.recalculate_from);
    if was_child_of != child_of {
        recalculate_epic_chain(ctx, was_child_of);
    }
    Ok(())
}

impl Epic {
    /// Routing roles receive work even without a command of their own.
    fn has_feed(&self) -> bool {
        !self.feed_command.is_empty() || !matches!(self.feed_role.as_str(), "" | "none")
    }
}

fn reopen_on_feed(before: &Epic, row: &mut Epic, names_status: bool) {
    if !names_status && !before.has_feed() && row.has_feed() && row.status == DONE {
        row.status = BACKLOG.into();
    }
}

pub struct EpicEditEffects {
    pub recalculate_from: u128,
    pub switches_off: Vec<HostOrchestration>,
}

/// Apply the patch to a local copy and decide its effects before any write.
/// The board orchestrator may neither turn off a switch nor bypass a logged close.
pub fn prepare_epic_edit(
    r: &impl StoreReads,
    before: &Epic,
    row: &mut Epic,
    patch: EpicPatch,
) -> Result<EpicEditEffects, String> {
    let board_edit = patch.board_orchestrator_edit == Some(true);
    let names_status = patch.status.is_some();
    apply_epic_patch(row, patch);
    reopen_on_feed(before, row, names_status);
    let recalculate_self = !names_status && !before.ephemeral && row.ephemeral;
    let switches_off = if before.parent_epic_id != row.parent_epic_id {
        switches_off_on_reparent(r, row.id, row.parent_epic_id)?
    } else {
        Vec::new()
    };
    if board_edit && !switches_off.is_empty() {
        let mut names = switches_off.iter().map(|switch| {
            let id = spacetimedb::Uuid::from_u128(switch.epic_id);
            match r.epic(switch.epic_id) {
                Some(epic) => format!("epic {id} ({})", epic.title),
                None => format!("epic {id}"),
            }
        }).collect::<Vec<_>>();
        names.sort_unstable();
        names.dedup();
        return Err(format!(
            "the board orchestrator makes no move that switches an orchestrator off: this one \
             would switch off the orchestrator of {}; switch it off with \
             orchestrator-switch_set first",
            names.join(", ")
        ));
    }
    if board_edit && recalculate_self && recalculated_status(r, row) == Some(DONE) {
        return Err("enabling ephemeral would close this epic immediately. The board orchestrator must set status done alone with a reason first".into());
    }
    Ok(EpicEditEffects {
        recalculate_from: if recalculate_self { row.id } else { row.parent_epic_id },
        switches_off,
    })
}

/// BoardOrchestratorClosesEpic. A reason is part of the command, never
/// a field on the epic. Check the complete subtree before writing anything.
pub fn board_close_entry(
    r: &impl StoreReads,
    epic: &Epic,
    patch: &EpicPatch,
) -> Result<Option<BoardLogEntry>, String> {
    let Some(reason) = patch.board_close_reason.as_deref() else {
        return Ok(None);
    };
    let other_fields = EpicPatch {
        board_orchestrator_edit: None,
        board_close_reason: None,
        status: None,
        ..patch.clone()
    };
    if !other_fields.is_empty() {
        return Err("the board orchestrator sets status done alone with a reason".into());
    }
    let reason = required("the reason", reason)?;
    if patch.status.as_deref() != Some(DONE) || epic.status == DONE {
        return Err("the board orchestrator can only close an unfinished epic".into());
    }
    for id in std::iter::once(epic.id).chain(crate::orchestration::descendant_epic_ids(r, epic.id)) {
        if !open_items_of_epic(r, id).is_empty() {
            return Err("the epic has open waiting items".into());
        }
        if r.orchestrators_of_epic(id).iter().any(|o| !o.tmux_window.is_empty()) {
            return Err("the epic has a live orchestrator".into());
        }
        for task in r.tasks_in_epic(id) {
            if task.status != DONE {
                return Err("the epic has open tasks".into());
            }
            if !current_window(r, task.id).is_empty() || has_open_dispatch_request(r, task.id) {
                return Err("the epic has live agents".into());
            }
            if r.items_of_task(task.id).iter().any(|item| item.resolved_at.is_empty()) {
                return Err("the epic has open waiting items".into());
            }
        }
    }
    Ok(Some(board_log_entry("closed_epic", 0, epic.id, &reason)))
}

/// The switch owns the request, so switching off also cancels it.
/// Reordering a Done card changes completed_at but never this request.
pub fn closing_change(r: &impl StoreReads, epic: &Epic, prior: &str) -> Option<HostOrchestration> {
    if prior == epic.status || (prior != DONE && epic.status != DONE) {
        return None;
    }
    let mut switch = r.orchestration_of(epic.id)?;
    switch.closing_pending = epic.status == DONE;
    if switch.closing_pending {
        switch.last_closed_at.clone_from(&epic.updated_at);
    }
    Some(switch)
}

/// The board's confirmed cleanup list, including tasks without resources.
/// Both deletion reducers must compare it before the first write.
#[derive(spacetimedb::SpacetimeType, Clone, Debug, PartialEq)]
pub struct DeleteTarget {
    pub id: u128,
    pub repo_path: String,
    pub worktree: String,
    pub tmux_window: String,
}

/// Compare the union once, even for nested or overlapping selections.
/// A duplicate target would run the same teardown twice. Refuse it too.
pub fn check_delete_targets(
    r: &impl StoreReads,
    plain: &[u128],
    doomed: &std::collections::HashSet<u128>,
    targets: Vec<DeleteTarget>,
) -> Result<(), String> {
    use std::collections::{BTreeSet, HashMap};

    let mut expected = HashMap::new();
    let mut changed = BTreeSet::new();
    for target in targets {
        let id = target.id;
        if expected.insert(id, target).is_some() {
            changed.insert(id);
        }
    }
    let plain = plain.iter().copied().collect::<BTreeSet<_>>();
    let tasks = plain.into_iter()
        .filter_map(|id| r.task(id))
        .filter(|t| !doomed.contains(&t.epic_id))
        .chain(doomed.iter().flat_map(|id| r.tasks_in_epic(*id)));
    for task in tasks {
        if !expected.remove(&task.id).is_some_and(|target| {
            target.repo_path == task.repo_path
                && target.worktree == task.worktree
                && target.tmux_window == current_window(r, task.id)
        }) {
            changed.insert(task.id);
        }
    }
    changed.extend(expected.into_keys());
    if changed.is_empty() {
        return Ok(());
    }

    let names = changed
        .into_iter()
        .map(|id| {
            let (agent, title) = if let Some(task) = r.task(id) {
                let name = display_agent(&r.agents_of(id))
                    .map(|a| a.name.clone())
                    .unwrap_or_default();
                (name, task.title)
            } else if let Some(task) = r.archived_task(id) {
                (task.agent_name, task.title)
            } else {
                (String::new(), "missing task".into())
            };
            let label = if agent.is_empty() { title } else { format!("{agent} — {title}") };
            format!("{label} ({})", spacetimedb::Uuid::from_u128(id))
        })
        .collect::<Vec<_>>()
        .join(", ");
    Err(format!(
        "Cannot delete because tasks or resources changed or are hidden: {names}. Review the refreshed board and retry."
    ))
}

/// Delete an epic, its sub-epics and their tasks.
///
/// Recursive, and the recursion is the point: an epic's subtree is not
/// reachable any other way once its root is gone, so leaving it would strand
/// every descendant on a board that cannot draw them.
///
/// epics.allium: `DeleteEpic`'s retirement clause runs first, over the WHOLE
/// doomed subtree computed before anything is deleted — reading it after
/// would see nothing. Every doomed epic's own `retired_feed_items` rows are
/// then dropped with it: deleting a feed epic is a reset, not a prune, and
/// SQLite's `ON DELETE CASCADE` has no module-side equivalent to do this for
/// free.
///
#[spacetimedb::reducer]
pub fn delete_epic(ctx: &ReducerContext, id: u128, targets: Vec<DeleteTarget>) -> Result<(), String> {
    let Some(row) = ctx.db.epics().id().find(id) else {
        return check_delete_targets(ctx, &[], &Default::default(), targets);
    };
    let parent = row.parent_epic_id;
    let doomed = validate_epic_deletable(ctx, id)?;
    check_delete_targets(ctx, &[], &doomed, targets)?;
    rescope_learnings_of_deleted_epics(ctx, &doomed, parent);
    delete_epic_subtree_with_feed_cleanup(ctx, id, &doomed)?;
    recalculate_epic_chain(ctx, parent);
    Ok(())
}

/// Delete `id`'s subtree with the retired-feed-item bookkeeping bracketing the
/// cascade: retire the doomed feed tasks BEFORE their rows go, drop the doomed
/// feed epics' records after. `doomed` is `collect_epic_subtree_ids(id)`, taken
/// while the rows still exist. Shared by every path that deletes an epic.
pub(crate) fn delete_epic_subtree_with_feed_cleanup(
    ctx: &ReducerContext,
    id: u128,
    doomed: &std::collections::HashSet<u128>,
) -> Result<(), String> {
    retire_feed_tasks_before_epic_delete(ctx, doomed);
    delete_epic_subtree(ctx, id, 0)?;
    drop_retired_feed_items_for_epics(ctx, doomed);
    Ok(())
}

/// `tasks.allium: BatchDelete`'s atomic server-side counterpart to looping
/// [`delete_task`]/[`delete_epic`] once per selected item.
///
/// Before this reducer existed, `handle_batch_delete`
/// (src/tui/update/selection.rs) evaluated its `all_pass` guard over the
/// board's own, possibly stale, subscription view and then issued one
/// INDEPENDENT `delete_task`/`delete_epic` reducer call per item. Each of
/// those re-validates against this row's TRUE state on its own, so a view
/// stale for just one item let the rest be permanently deleted while that one
/// alone was refused — a partial batch, exactly what "one operation, or
/// nothing at all" (`tasks.allium: BatchDelete`) forbids. This reducer closes
/// that gap by validating EVERY selected task and epic against the true
/// state FIRST, mutating nothing until every one of them has passed, then
/// performing every delete together in this one transaction.
///
/// Every item in the batch — a plain task or an epic's whole subtree — is
/// exempt from `WorktreeReleaseIsGated`'s retry-on-failure pointer, the same
/// way [`delete_epic`] already is: bundling every row delete into one
/// transaction means there is no single surviving row left to hold a retry
/// pointer if one item's own teardown fails. `handle_batch_delete` therefore
/// fires every item's teardown best-effort and fire-and-forget
/// (`CleanupFollowUp::Nothing`) rather than gating this call on any of them
/// completing first.
///
/// A missing row is a no-op only if it leaves no stale cleanup target.
#[spacetimedb::reducer]
pub fn batch_delete(
    ctx: &ReducerContext,
    task_ids: Vec<u128>,
    epic_ids: Vec<u128>,
    targets: Vec<DeleteTarget>,
) -> Result<(), String> {
    // Validate every epic's whole subtree FIRST, over the true state, mutating
    // nothing yet — see collect_epic_subtree_ids's doc comment for why the
    // subtree must be captured before anything downstream can change it.
    let mut epic_doomed: Vec<(u128, std::collections::HashSet<u128>)> = Vec::new();
    for &id in &epic_ids {
        if ctx.db.epics().id().find(id).is_none() {
            continue;
        }
        let doomed = validate_epic_deletable(ctx, id)?;
        epic_doomed.push((id, doomed));
    }
    // Validate every plain task next. A task inside one of the doomed epic
    // subtrees goes with its epic, whatever its status.
    let batch_doomed: std::collections::HashSet<u128> = epic_doomed
        .iter()
        .flat_map(|(_, doomed)| doomed.iter().copied())
        .collect();
    check_delete_targets(ctx, &task_ids, &batch_doomed, targets)?;
    for &id in &task_ids {
        if let Some(row) = ctx.db.tasks().id().find(id) {
            if row.status != DONE && !batch_doomed.contains(&row.epic_id) {
                return Err(unfinished_task_delete_refusal(id));
            }
        }
    }

    // Nothing failed: perform every delete together, in this same
    // transaction. From here on this calls the same helpers delete_epic/
    // delete_task's own bodies do, just over the whole batch at once.
    let mut recalc: std::collections::HashSet<u128> = std::collections::HashSet::new();
    // Learnings move past an epic above that this batch deletes too, to the
    // nearest one left standing.
    for (id, doomed) in &epic_doomed {
        let Some(row) = ctx.db.epics().id().find(*id) else {
            // A nested selection: an earlier epic in this same batch already
            // deleted it as part of its own subtree.
            continue;
        };
        recalc.insert(row.parent_epic_id);
        let target = surviving_ancestor(ctx, row.parent_epic_id, &batch_doomed)?;
        rescope_learnings_of_deleted_epics(ctx, doomed, target);
        delete_epic_subtree_with_feed_cleanup(ctx, *id, doomed)?;
    }
    for &id in &task_ids {
        let Some(row) = ctx.db.tasks().id().find(id) else {
            // Already gone: one of the doomed epics above owned it too.
            continue;
        };
        let epic_id = row.epic_id;
        retire_task_if_feed_backed(ctx, epic_id, &row.external_id);
        archive_task_row(ctx, &row);
        ctx.db.tasks().id().delete(id);
        delete_task_side_effects(ctx, id)?;
        recalc.insert(epic_id);
    }
    for epic_id in recalc {
        recalculate_epic_chain(ctx, epic_id);
    }
    Ok(())
}

/// Every epic id in `root`'s subtree, itself included — computed BEFORE any
/// delete, so [`delete_epic`] knows which ids are "doomed" while the rows
/// describing them still exist. Mirrors
/// `src/db/queries/epics.rs::retire_feed_tasks_before_epic_delete`'s recursive
/// CTE.
pub(crate) fn collect_epic_subtree_ids(
    ctx: &ReducerContext,
    root: u128,
) -> std::collections::HashSet<u128> {
    let mut doomed = std::collections::HashSet::new();
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        if !doomed.insert(id) {
            continue;
        }
        for child in ctx.db.epics().parent_epic_id().filter(&id) {
            stack.push(child.id);
        }
    }
    doomed
}

/// epics.allium: `DeleteEpic`'s depth guard, the one check both
/// [`delete_epic`] and `batch_delete`'s epic-validation pass need: refuse a
/// subtree nested deeper than [`MAX_EPIC_DEPTH`], else return `id`'s doomed
/// subtree so callers reuse it rather than recomputing the walk.
pub(crate) fn validate_epic_deletable(
    ctx: &ReducerContext,
    id: u128,
) -> Result<std::collections::HashSet<u128>, String> {
    if subtree_exceeds_depth(
        id,
        |epic| {
            ctx.db
                .epics()
                .parent_epic_id()
                .filter(&epic)
                .map(|e| e.id)
                .collect()
        },
        MAX_EPIC_DEPTH,
    ) {
        return Err(subtree_depth_refusal(id));
    }
    Ok(collect_epic_subtree_ids(ctx, id))
}

/// The pre-check and both delete paths report the same subtree root and limit.
pub fn subtree_depth_refusal(id: u128) -> String {
    let id = spacetimedb::Uuid::from_u128(id);
    format!("epic {id}: cannot delete a subtree nested more than {MAX_EPIC_DEPTH} levels deep")
}

/// How deep a delete or a recalculation will walk before it gives up.
///
/// A cycle in `parent_epic_id` is unreachable through any writer here, so this
/// is not a correctness mechanism — it is the thing that turns a corrupt store
/// into a refused reducer rather than a wasm stack overflow, which takes the
/// whole module down rather than one call.
pub(crate) const MAX_EPIC_DEPTH: usize = 64;

/// Recursively delete `id`'s sub-epics and their tasks, then `id` itself.
///
/// The depth guard below is a backstop: [`validate_epic_deletable`] already
/// refuses a subtree deeper than [`MAX_EPIC_DEPTH`], so it never fires on a
/// validated delete. When it fires, the refusal rolls the whole delete back.
///
/// Each removed task owes [`delete_task_side_effects`] the same as any other
/// task removal — see that function's doc comment — and is archived first
/// (`tasks.allium: ArchiveDeletedTask`): every caller is a person's delete,
/// or the empty repo-group cleanup, whose subtree holds no task.
pub(crate) fn delete_epic_subtree(ctx: &ReducerContext, id: u128, depth: usize) -> Result<(), String> {
    if depth > MAX_EPIC_DEPTH {
        return Err(subtree_depth_refusal(id));
    }
    for child in ctx
        .db
        .epics()
        .parent_epic_id()
        .filter(&id)
        .collect::<Vec<_>>()
    {
        delete_epic_subtree(ctx, child.id, depth + 1)?;
    }
    for task in ctx.db.tasks().epic_id().filter(&id).collect::<Vec<_>>() {
        // Before the row, its agents and (above us) its epic chain go.
        archive_task_row(ctx, &task);
        ctx.db.tasks().id().delete(task.id);
        delete_task_side_effects(ctx, task.id)?;
    }
    ctx.db.epics().id().delete(id);
    delete_orchestrations_of_epic(ctx, id);
    delete_orchestrator_memory(ctx, id);
    delete_work_package_links_to(ctx, WORK_PACKAGE_ITEM_EPIC, id);
    Ok(())
}

/// Recalculate from the full store in the transaction that changed the
/// children. A board's filtered subscription cannot decide the result
/// (`epics.allium: EpicStatusRecalculation`).
pub(crate) fn recalculate_epic_chain(ctx: &ReducerContext, epic_id: u128) {
    // Zero is the absent epic, not epic zero. A task on somebody's user board
    // reaches here with it and there is nothing to recalculate.
    let mut next = epic_id;
    for _ in 0..MAX_EPIC_DEPTH {
        if next == 0 {
            return;
        }
        let Some(epic) = ctx.db.epics().id().find(next) else {
            return;
        };

        recalculate_one(ctx, &epic);
        next = epic.parent_epic_id;
    }
}

pub(crate) fn recalculate_one(ctx: &ReducerContext, epic: &Epic) {
    if let Some(target) = recalculated_status(ctx, epic) {
        let updated = recalculated_row(epic, target, now(ctx));
        if let Some(switch) = closing_change(ctx, &updated, &epic.status) {
            ctx.db.host_orchestrations().id().update(switch);
        }
        ctx.db.epics().id().update(updated);
    }
}

// -- The dispatch claim ------------------------------------------------------
//
// THE MOST SAFETY-CRITICAL RULE IN THE SYSTEM, and the one a shared store both
// endangers and fixes. `dispatch.allium: DispatchClaimExclusive` says one task
// is claimed by one dispatcher; on a single machine a single SQL statement made
// that true. Two machines racing for the same backlog subtask had no such
// statement, and the losing one would provision a second worktree over the
// winner's.
//
// A reducer is a transaction, so the read that chooses the row and the write
// that claims it cannot be interleaved by another host. That is the whole fix,
// and it is why these do not live on the client.
//
// WHAT A CLAIM WRITES is one decision and WHICH ROWS IT ACCEPTS is another —
// the same split `CLAIM_SET` and its per-caller `WHERE` make on the SQLite
// side. `claimed_task` is the first; `validate_claim_acceptance` the second.

/// Everything a claim writes to the row it wins, pure so `RequestDispatch`'s
/// claim (`dispatch_request.rs`) is testable without a store.
pub(crate) fn claimed_task(task: Task, now: &str) -> Task {
    Task {
        status: RUNNING.into(),
        sub_status: ACTIVE.into(),
        updated_at: now.into(),
        ..task
    }
}

/// What releasing a claim writes, used by
/// `ReleaseClaimOfFailedRequest` (`dispatch_request.rs`). `updated_at` is the
/// caller's to stamp.
pub(crate) fn released_task(task: Task) -> Task {
    Task {
        status: BACKLOG.into(),
        sub_status: "none".into(),
        ..task
    }
}

/// Which rows a claim accepts, used by
/// `RequestDispatch` (`validate_dispatch_request`): a backlog task.
pub fn validate_claim_acceptance(task: &Task) -> Result<(), String> {
    if task.status != BACKLOG {
        let id = spacetimedb::Uuid::from_u128(task.id);
        return Err(format!(
            "task {id} is {} rather than backlog, so it is already claimed",
            task.status
        ));
    }
    Ok(())
}

/// Whether a task is still the bare claim: running with no worktree yet. Only
/// such a claim may be released (`ReleaseClaimOfFailedRequest`); one that got as far as a worktree is a
/// dispatch in progress.
pub(crate) fn is_bare_claim(task: &Task) -> bool {
    task.status == RUNNING && task.worktree.is_empty()
}

/// `HandMoveReleasesAWindowTheBoardDidNotSee`: clear the current agent's
/// window and write a `close` row naming it, so the board kills it. Nothing
/// when the agent holds none.
fn release_unseen_window(ctx: &ReducerContext, id: u128) -> Result<bool, String> {
    let window = session_window(&AgentTables(ctx), id);
    if window.is_empty() {
        return Ok(false);
    }
    let Some(task) = ctx.db.tasks().id().find(id) else {
        return Ok(false);
    };
    close_agent_session(&mut AgentTables(ctx), id);
    request_close_teardown(ctx, &task, &window, &now(ctx))?;
    Ok(true)
}


pub(crate) fn creation_rank(ctx: &ReducerContext, rank: Option<i64>) -> Result<Option<i64>, String> {
    if rank.is_some() {
        return Ok(rank);
    }
    card_rank::next_rank(ctx.db.tasks().iter().filter_map(|row| row.sort_order)
        .chain(ctx.db.epics().iter().filter_map(|row| row.sort_order))
        .chain(ctx.db.work_packages().iter().filter_map(|row| row.sort_order))).map(Some)
}

pub(crate) fn fresh_uuid(ctx: &ReducerContext) -> Result<u128, String> {
    ctx.new_uuid_v7().map(|id| id.as_u128()).map_err(|error| error.to_string())
}

pub(crate) fn insert_new_epic(ctx: &ReducerContext, mut row: Epic) -> Result<u128, String> {
    row.sort_order = creation_rank(ctx, row.sort_order)?;
    row.id = fresh_uuid(ctx)?;
    Ok(ctx.db.epics().insert(row).id)
}
