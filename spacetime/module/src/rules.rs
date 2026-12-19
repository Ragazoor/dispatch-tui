//! The task and epic data rules, as pure functions the reducers call.
//!
//! Spec: the rules are in `mcp-task-tools.allium` (`UpdateTaskViaMcp`) and
//! `epics.allium` (`UpdateEpicViaMcp`, `ReparentEpicFromTui`, `RegroupEpic`).
//!
//! Pure on purpose, for the reason `derive_epic_status` is: the reducers supply
//! WHICH rows are visible, and what a rule decides over them is testable
//! without a store. The in-memory reducer caller (`src/sync/memory_caller/`)
//! calls the same functions, so the two cannot disagree about a verdict.
//!
//! **Every refusal's wording is part of the contract.** These strings reach MCP
//! callers as invalid-params errors, and are the ones the services produced
//! before the rules moved here.

use super::*;

/// The version of the data rules this module enforces and a board expects it to.
///
/// **Hand-bumped, in the commit that moves a rule into the module, and by
/// nothing else.** A board compares it for equality with the number it was
/// built with, at every connection attempt, and refuses to run on a difference
/// (`sync.allium: AStoreWithOtherRulesFailsTheAttempt`). That is the only
/// defence against a board on an old build applying old rules to a module that
/// moved on, or the reverse. Not bumped for a new column, a UI change or a bug
/// fix inside a rule: none of those changes who enforces what.
///
/// 1: sub-status legality, the reparent cycle, repo-group
///    reparent and append-only checks, and repo grouping.
/// 2: feed routing and reconcile (`ingest_feed`).
/// 3: dispatch as request rows with a scheduled backstop
///    timer (`dispatch_request.rs`).
/// 4: wrap-up and exit-session as request rows, the close and
///    the epic chain in the module (`session_request.rs`).
/// 5: PR state derived from the host's raw `gh` status
///    (`pr_status.rs`).
/// 6: `close_task` (the done-path close and its `close` row),
///    patch_task's stop_pending clear and phoenix respawn, and
///    `ensure_managed_epics`.
///
/// 7: agents A1 — agent rows and the name ledger, started by the dispatch
///    claim, mirrored and ended by task writes, deleted with their task
///    (`agent.rs`).
/// 8: agents A4 — the live-session facts (window, hook timestamps, subagent
///    count, deferred Stop) are the current agent's, written by the hook
///    reducers, the claim, the close and `patch_task`; the Task columns are
///    never written (`agent.rs`, `agent_state.rs`).
/// 9: agents A5 — `write_task` no longer assigns or checks a task alias, and
///    `backfill_task_aliases` and the `alias` patch field are gone.
/// 10: new-task signal — `unseen_tasks`, `create_task_signalled` and
///    `mark_epic_seen`; task moves, completion and deletion clear the marks
///    (`unseen.rs`).
/// 11: scheduled tasks — `schedule`/`next_due`/`schedule_error`, armed by
///    `create_task` and `patch_task`, carried by the phoenix respawn, consumed
///    by a dispatched report and marked by a failed schedule-origin request;
///    the `schedule` dispatch origin and the epic chain's skip of a waiting
///    task (`schedule.rs`).
/// 12: repo paths carry the host that saved them — `save_repo_path` takes the
///    saving host and stamps it on both arms, so `prune-repo-paths` can leave
///    other hosts' rows alone. A reducer argument an old board does not send.
/// 50: `check_deletable` — a read-only procedure answering the delete
///    pre-check over the store's true rows (`tasks.allium: DeleteTask`,
///    `epics.allium: DeleteEpic`, `BatchDelete`), so a stale board view cannot
///    pass it. A procedure the board now calls; an old module lacks it.
/// 49: a Stop whose payload lists background work (shells, workflows,
///    monitors, MCP tasks) defers like one with live subagents; the subagent
///    drain leaves it deferred; idle_prompt is ignored during the wait; and
///    `expire_background_wait` (the module owns the cap) applies it
///    (`agent-health.allium: HookStop`, `ExpireBackgroundWait`). A reducer
///    argument an old board does not send.
/// 48: the learning task scope is gone — `create_learning` refuses
///    `scope=task` (`validate_learning_scope`) and a store from an older module
///    has its task-scoped learnings archived once (`retire_task_scoped_learnings`).
/// 47: a hand move into backlog or done releases a window the board did not
///    see — the store clears the current agent's window and writes a `close`
///    row naming it, so its host kills it
///    (`store-split.allium: HandMoveReleasesAWindowTheBoardDidNotSee`).
/// 51: an inserted task whose sub_status does not fit its status is refused
///    (`tasks.allium: InsertedTaskSubStatusMustFit`), so a seed or restore
///    carrying one fails; the first connection after it resets stored odd
///    rows once (`SUB_STATUS_FIT_RULES_VERSION`, `tasks_epics.rs:
///    reset_unfit_sub_statuses`). A board mirror that accepted such a row
///    would disagree with the store, so the board moves with it.
/// 52: a trusted feed cycle deletes only a backlog task whose item left; a
///    worked-on one moves to done, marked `left_feed`, with a `close` row for
///    its window, and reopens to backlog when its item returns
///    (`feeds.allium: KeepWorkedOnFeedTask`); a feed task's PR is never closed
///    on done (`pr-workflow.allium: ClosePrOnDone`). An old board serving the
///    new close rows would run `gh pr close` on a colleague's PR.
/// 53: soft delete — a person's delete writes an `archived_tasks` record and
///    keeps the task's learning links (`tasks.allium: ArchiveDeletedTask`),
///    read through the new `read_archived_task`/`list_archived_tasks` procedures. A
///    procedure the board now calls; an old module lacks it.
/// 46: every created task gets an `assigned` agent in the same transaction
///    (`agents.allium: AssignAgentOnTaskCreated`, A17), the first dispatch
///    claim launches it under its name, and a name is free again once no
///    agent row holds it (A4; the name ledger is retired). The backfill on
///    the first connection after the publish assigns an agent to every task
///    with none. An old board cannot read the `assigned` state.
/// 45: `set_epic_group_by_repo` — the group-by-repo toggle's flag write and its
///    regroup or flatten in one transaction, so a refused move no longer
///    leaves the flag set (`tasks_epics.rs`; `epics.allium:
///    SetEpicGroupByRepoIsOneTransaction`). A reducer the board now calls.
/// 44: `update_task` carries the caller's bookmark (`subscriber`, `bookmarked`)
///    and writes it in the same transaction as the fields, and `set_bookmark`
///    is refused for anyone but the person it belongs to, the operator
///    included (`bookmark.rs`; `mcp-task-tools.allium: UpdateTaskViaMcp`). A
///    reducer argument an old board does not send.
/// 43: repo-path authority — `save_repo_path`, `adopt_repo_path`,
///    `delete_repo_path` and `set_verify_command` (`config.rs`) are refused
///    unless the caller owns the named host; `set_verify_command` takes the
///    host and acts through that host's row of the path, not the first row
///    by path (`core.allium: SavedRepoPath`). The first connection after it
///    also unifies the verify command of linked rows, once
///    (`REPO_PATH_VERIFY_RULES_VERSION`, `config.rs: unify_repo_verify_commands`).
/// 42: three data rules move into the module. A patch that moves `status` and
///    names no `sub_status` resets it to the new status's default
///    (`apply_task_patch`); a create or patch that would give a parent a second
///    epic with one feed role, or a second repo group with one title, is
///    refused (`check_epic_unique_among`, also on a root's move to another
///    workspace, and provisioning reuses a role sub-epic it cannot see); a repo path that learns its GitHub
///    path joins its repository's verify command, and `set_verify_command`
///    reaches every row of the repository (`resaved_verify_command`,
///    `rows_of_the_repository_at`).
/// 56: a sight change never strands a running agent — a task move, an epic's
///    visibility flip, re-parent or workspace move, and a member removal are
///    refused while a person who would lose sight of a task runs it from a host
///    (`visibility.rs: epic_change_strands_a_host`; `workspaces.allium:
///    SightChangeNeverStrandsAHost`).
/// 57: learning scope and work-package sight — `create_learning` refuses a
///    blank repo `scope_ref` and an epic one that names no epic
///    (`epic_scope_ref_names_an_epic`); `delete_epic` and `batch_delete` move
///    a repo-group sub-epic's learnings to its parent; `patch_learning` leaves `updated_at`
///    on an embedding-only patch; `link_work_package_item` checks the
///    package's sight before the item (`learnings.allium`, `workspaces.allium:
///    UnseenIsAsMissing`).
/// 59: the store owns two rules a caller used to set. `record_usage_event`
///    ignores a cap below `USAGE_EVENT_CAP`, so no caller prunes everyone's
///    telemetry, and `save_setting` refuses the identity keys
///    (`config.rs`; `settings.allium`, `observability.allium`). A board
///    still sending the old rules would be refused an identity key only
///    where it already refused it itself.
/// 58: the hook reducers judge time and authority themselves —
///    `expire_background_wait` counts the cap on the store's clock, not the
///    caller's `now`, and it and `try_record_stop` require the caller to act
///    for the task's host (`agent-health.allium: HookStop`,
///    `ExpireBackgroundWait`); a kept feed task that was resumed is not moved
///    to done again (`feeds.allium: KeepWorkedOnFeedTask`). A board still
///    sending the old rules would be refused, or would close a resumed task.
/// 41: loss of sight ends claims and marks together — `on_sight_lost` and
///    `on_task_sight_lost` (`config.rs`) release the poll claims and end the
///    unseen marks and bookmarks of whoever no longer sees a task, on every
///    loss-of-sight path including a task move; a detach is refused while
///    another person's host runs the task, and leaves the workspace for the
///    package links and task learnings (`visibility.rs`, `tasks_epics.rs`;
///    `workspaces.allium: ClaimsFollowSight`, `core.allium: Bookmark`).
/// 40: `create_task` and `create_task_signalled` refuse a row naming a host
///    another person owns (`check_new_task_aim`;
///    `tasks.allium: CreateTaskNeverAimsAnotherHostsTeardown`).
/// 39: a task in an epic is detached onto a board by its creator, an admin of
///    its workspace or a super-admin (`task_detach_permitted`), no longer by
///    nobody; the managed-feed settings are written as one change by
///    `set_managed_feed_settings` (`visibility.rs`, `config.rs`).
/// 38: repo paths are one row per `(path, host)` and carry the repository's
///    GitHub path — `save_repo_path` takes it as a new argument, a verify
///    command is shared by every row of one repository, `delete_repo_path`
///    refuses a path only another host has (`config.rs`;
///    `core.allium: SavedRepoPath`). Board and module move together.
/// 37: poll claims and held tasks — a feed epic's claim held by a host whose
///    owner did not set the command, from before the setter rule, is released
///    once when a store moves onto this version
///    (`release_claims_of_non_setter_hosts`, `lib.rs`); task-scoped claims
///    follow sight like epic-scoped ones (`release_task_poll_claims`); a task
///    with a current agent or an open request on a host the caller owns is
///    served to the caller (`hosted_tasks_of`, `views.rs`).
/// 36: bookmarks — `bookmarks`, `set_bookmark` and the `own_bookmarks` view
///    the board subscribes to; entering Done, on any write path, ends every
///    unseen mark and bookmark on the task (`bookmark.rs`, `tasks_epics.rs`;
///    `core.allium: Bookmark`).
/// 35: feed requests — `feed_requests`, `request_feed_refresh` and the
///    claim/report reducers; `ingest_feed` takes the ingesting host and the
///    stale delete writes a teardown request for a task another host holds
///    (`feed_request.rs`, `feed.rs`; `store-split.allium: FeedRequest`). The
///    board subscribes to the new `visible_feed_requests` view.
/// 34: `update_task` takes the caller's host and writes a windowless `close`
///    row when a move into Done leaves a pr-typed url, so the store, not the
///    board's cache, decides `ClosePrOnDone` for an edit (`tasks_epics.rs`,
///    `session_request.rs`; `store-split.allium:
///    UpdateTaskDoneWritesACloseRow`). A reducer argument an old board does
///    not send.
/// 33: repo-path ownership — `save_repo_path` never changes a non-empty host,
///    `adopt_repo_path` stamps only an unowned row, and `delete_repo_path`
///    takes the host it expects to own the row (`config.rs`;
///    `cli.allium: PruneRepoPathsViaCli`).
/// 32: feed command authority and poll claims — a feed epic records who set
///    its command (`feed_command_set_by`) and is claimed only by a host whose
///    owner did; `claim_poll_owner` and `override_poll_owner` need sight of the
///    scope; the poll-owner arm of the command authority is gone; every
///    loss-of-sight path releases the claims it strands
///    (`agent_state.rs`, `tasks_epics.rs`, `visibility.rs`, `feed.rs`,
///    `config.rs`).
/// 31: usage is served on demand. The `own_usage_events` view is gone and the
///    `own_usage_summary` procedure answers `query_usage` with the caller's
///    grouped events, because a view over usage re-ran over a person's whole
///    history on every recorded event (`views.rs`, `config.rs`).
/// 30: the new-task signal clears per task — `mark_task_seen` replaces
///    `mark_epic_seen`, so the cursor resting on a task card ends that one
///    mark and entering an epic ends none (`unseen.rs`;
///    `tasks.allium: SeeTaskByLandingOnIt`).
/// 29: the module stops trusting a client-named owner — a task created with
///    no epic or detached onto a user board takes the caller as `owner`, a
///    created task is stamped `created_by` with the caller,
///    `unsubscribe_from_epic` refuses a subscriber that is not the caller and
///    hides epics the caller cannot see, and `claim_store_owner` records the
///    publisher of a store that has none (`tasks_epics.rs`, `config.rs`,
///    `visibility.rs`, `lib.rs`).
/// 28: the private flip. Every table a per-caller view serves is private, the
///    board reads them through the views, and `own_usage_events` serves a
///    caller the usage events they recorded (`record_usage_event` stamps an
///    appended, indexed `recorded_by`). A super-admin's
///    `visible_workspaces` lists every workspace, through an always-true
///    indexed `listed` column. A board that subscribes to the views needs a
///    module that has them and refuses a subscription to a table now private
///    (`views.rs`).
/// 27: `update_epic` (patch, workspace move and visibility in one transaction)
///    and `update_work_package_with_links` taking the visibility change, so a
///    refused part leaves nothing applied; `set_task_epic` refuses a missing
///    task instead of answering Ok (`tasks_epics.rs`, `packages.rs`).
/// 26: feed authority and poll claims — `remove_member` and
///    `move_epic_to_workspace` release the poll claims of hosts whose owner
///    loses sight; a `feed_command` change needs the creator, the poll
///    owner's owner or a workspace admin; `archive_stale_learnings` archives
///    only what the caller sees; a managed PR Reviews or CVE root is private
///    to its creator (`config.rs`, `workspace.rs`, `visibility.rs`,
///    `tasks_epics.rs`, `learning.rs`, `feed.rs`).
/// 25: one rule for moving work under or out of a private epic — a re-parent
///    or task move that changes who the item is private to needs the authority
///    `set_epic_visibility` needs; a repo-group epic cannot be private and its
///    origin cannot change; a repo-group relink ends the unseen mark; a task
///    moved across workspaces drops its package links and carries its
///    learnings; unlinking an unseen item does nothing; the super-admin hatch
///    deletes only items whose creator has left (`visibility.rs`,
///    `grouping.rs`, `tasks_epics.rs`, `learning.rs`, `packages.rs`).
/// 24: the module stops trusting a client-named identity — the `seed_*`
///    reducers need the store itself or its publisher (`StoreOwner`, stamped by
///    `init`); `subscribe_to_epic` and `mark_epic_seen` refuse a subscriber
///    that is not the caller; `create_epic` and the work-package creators
///    stamp `created_by` with the caller (`seed.rs`, `visibility.rs`).
/// 23: `move_epic_to_workspace` — a root epic and its tree change workspace
///    (`workspaces.allium: MoveEpicToWorkspace`, `visibility.rs`).
/// 22: the per-caller views (`own_epics`, `covered_epics`, `visible_epics` and
///    the rest, `views.rs`) and btree indexes on the columns they read. A board
///    that subscribes through them needs a module that has them. The tables
///    stay public until the board has moved onto the views.
/// 21: `create_learning` stamps a learning's author and workspace itself, and a
///    learning with no workspace is seen only by its author (`learning.rs`,
///    `visibility.rs`).
/// 20: the `unseen_items` view — the private epics and packages nobody can see,
///    for a super-admin and nobody else — and a btree index on the `visibility`
///    column of epics and work packages. A board that subscribes to the view
///    needs a module that has it (`visibility.rs`).
/// 19: visibility on create and change, and sight on writes — a root epic or
///    package names a workspace the caller belongs to, a sub-epic takes its
///    parent's, `set_epic_visibility`, `set_work_package_visibility` and
///    `super_admin_delete_unseen_item`, and every reducer that touches a task,
///    epic, package or learning treats one the caller cannot see as one that
///    does not exist (`visibility.rs`).
/// 18: `update_task` — the board's relink and patch of a task in one
///    transaction, and the completion stamp on entering Done that its patch
///    cannot override (`tasks_epics.rs`).
/// 17: workspace and visibility columns on epics and work packages, a
///    workspace column on learnings, and `MigrateStoreToWorkspaces` on the first
///    connection after the publish; `delete_workspace` refuses an occupied
///    workspace and `remove_member` drops the person's subscriptions and unseen
///    marks in it (`workspace.rs`).
/// 16: super-admins, workspaces and membership — `claim_super_admin` and the
///    grant/revoke pair, `create_workspace`, `rename_workspace`,
///    `delete_workspace`, `add_member`, `set_member_role` and `remove_member`
///    (`workspace.rs`).
/// 15: user profiles — `user_profiles`, registered on every connect, and
///    `set_display_name`, which trims and bounds a person's own name
///    (`user_profile.rs`).
/// 14: learning verdicts — `apply_learning_verdicts` takes the rating task,
///    refuses a learning that task never retrieved, and keeps one verdict per
///    (task, learning) in `learning_verdicts`, so a repeat moves the score by
///    the difference (`learning.rs`).
/// 13: work packages — the title, package, item and link/unlink-overlap checks
///    moved out of the service into `create_work_package_with_links` and
///    `update_work_package_with_links`, one transaction each (`packages.rs`).
///
/// A change to the board's subscription set warrants a bump: a table going
/// private, a view added or removed, a view the board asks for under a new
/// name. 2e681e34 made `subscriptions` private and moved the board to
/// `own_subscriptions` without one, so a board built in between passed the
/// gate and retried a refused subscription forever, with no message saying
/// to upgrade. (Changing which rows an existing view serves is not a bump.)
///
/// Not a bump: a new Task column the board validates. It widens
/// `create_task`'s and `patch_task`'s argument types, but moves no rule into
/// the module; `alias` (fbbd14c6) set the precedent. `model` and
/// `orchestrator_model` were such columns until the store took their alias
/// list (the bump below that names `MODEL_ALIASES`).
///
/// Not a bump: eb73e7eb, which made `write_task` check sub-status legality on
/// every write path and tightened `patch_task`, `close_task` and the epic caps.
/// Each of those rules already lived in the module; the commit closed write
/// paths that skipped them and moved nothing out of the board.
///
/// Bumped: the public `respawn_phoenix_successor` reducer is gone (it inserted
/// a client-built task with no aim check and no identity stamp). A board that
/// still called it would fail at the call, so the two must match.
///
/// Bumped: a verify command now reaches only rows whose host owner is the
/// caller or shares a workspace with them (`config.rs: hosts_sharing_a_workspace`,
/// `core.allium: VerifyCommandIsPerRepository`). A board that fans it out to a
/// stranger's rows would disagree with the store.
///
/// Bumped: every hook write (activity stamp, notification, prompt, subagent
/// start and stop, the session-start and crash clear) now requires the caller
/// to act for the task's host, as Stop and the background-wait expiry already
/// did (`agent-health.allium`, "Hook-Based Status Transitions"). A board that
/// let another viewer write them would disagree with the store.
///
/// Bumped: `subagent_clear`, the detach's draining clear, now requires the
/// caller to act for the task's host too (`split-pane.allium: DetachTmux`).
/// A board that let another viewer detach a task would disagree with the store.
///
/// Bumped: `patch_task` refuses the write that releases the current agent's
/// tmux window unless the caller acts for the task's host
/// (`agent.rs: check_window_release`; `split-pane.allium: DetachTmux`). A board
/// that let a foreign viewer null the window would disagree with the store.
///
/// Bumped: workspaces, memberships, super-admins and every sight check are
/// gone (`docs/plans/2026-11-23-remove-workspaces.md`): their reducers and the
/// `visible_workspaces`, `visible_memberships` and `unseen_items` views no
/// longer exist, nor do the unread `visible_epics`, `visible_tasks` and
/// `visible_packages` views, and the views narrow by follows and ownership
/// only.
///
/// Bumped: the orchestrator switch on an epic and the ready mark on a backlog
/// task (`orchestration.rs`): their reducers, their views, and the rules that
/// end them (a task leaving backlog, a re-parent under an orchestrated epic,
/// a delete). A board on an older build lacks the reducers.
///
/// Bumped: an orchestrated epic's orchestrator on each machine
/// (`orchestrator.rs`): its row, the four reducers that create it, start and
/// end its session and record its turns, its view, and the switch's delete
/// that removes it. Agent names now skip orchestrator names. A board on an
/// older build lacks the reducers.
///
/// Bumped: `request_dispatch` and the epic chain refuse a start in an
/// orchestrated epic that already runs its limit on the requesting machine
/// (`orchestration.rs: check_start_limit`; `store-split.allium:
/// RequestDispatch`). A board on an older build would let its mirror start
/// what the store refuses.
///
/// Bumped: an orchestrated epic's memory (`orchestrator_memory.rs`): its log,
/// notes and waiting items, their views and reducers, the orchestrator's
/// start that writes its log entry in the request's transaction, the session
/// entries `start_orchestrator_session` (now told whether it resumed) and
/// `end_orchestrator_session` write, and the rules that resolve items when a
/// task finishes or is deleted and when the switch goes off, and remove the
/// memory with its epic. A board on an older build lacks the reducers.
///
/// Bumped: a task agent in trouble (`orchestrators.allium:
/// OrchestratorRecordsATroubleAction`): `record_orchestrator_trouble` writes
/// an `acted_on_trouble` entry and refuses a second retry in a bout
/// (`already_retried`), and every task write that moves a covered task into
/// review writes its `review` entry (`TaskEnteringReviewIsLogged`). A board
/// on an older build lacks the reducer and does not write the entry in its
/// mirror.
///
/// Bumped: `restart_orchestrator` gives a down orchestrator a fresh restart
/// when the operator asks (`orchestrators.allium:
/// OperatorRestartsADownOrchestrator`), and a settings change with a limit
/// of 0 sets the limit back to the default (`ChangeOrchestratorSettings`).
/// A board on an older build lacks the reducer and refuses the 0 in its
/// mirror.
///
/// Bumped: auto dispatch is gone (`orchestrators.allium`, O8). A new request
/// may not name the `epic_chain` origin, `request_exit_session` starts no
/// next subtask, `update_epic` takes no `auto_dispatch`, and the store no
/// longer refuses a phoenix task or one waiting for its scheduled time on
/// the chain's start. A board on an older build would mirror a chain the
/// store no longer runs.
///
/// Bumped: every epic delete moves the epic-scoped learnings of the deleted
/// subtree to the nearest epic left standing, or archives them at a root
/// (`learnings.allium: ReScopeLearningsOnEpicDelete`), and a store stamped
/// older archives the ones earlier deletes left behind
/// (`ORPHANED_EPIC_LEARNINGS_RULES_VERSION`). A board on an older build
/// re-scopes only repo-group sub-epics in its mirror.
///
/// Bumped: `mark_learnings_sorted` stamps `Learning.sorted_at`
/// (`learnings.allium: MarkSortedViaMcp`). A reducer an old module lacks.
///
/// Bumped: `orchestrator_close_task` closes a task of the orchestrator's own
/// epic with its `closed_task` log entry in the same transaction
/// (`orchestrators.allium: OrchestratorClosesATask`). A reducer an old module
/// lacks.
///
/// Bumped: an orchestrator's session records the window `epic-<epic id>`,
/// not `orch-<epic id>` (`orchestrator_window_name`; `orchestrators.allium:
/// StartOrchestratorSession`, O21). A board on an older build opens
/// `orch-<epic id>`, finds the recorded window missing, and reads every
/// session it starts as dead.
///
/// Bumped: `orchestrator_close_task` refuses a task with a live agent or a
/// PR, or one on another machine (`orchestrators.allium:
/// OrchestratorClosesATask`, D6); `resolve_waiting_item` refuses a resolved
/// item (`WaitingItemResolved`); an agent's ready mark names an agent or an
/// orchestrator the store holds (`tasks.allium: MarkTaskReady`). A board on
/// an older build mirrors closes, resolves and marks the store refuses.
///
/// Bumped: `orchestrator_turn_completed` refuses a row that is down
/// (`orchestrators.allium: OrchestratorTurnClearsTheRestartFlag`), so a late
/// Stop of a dead session no longer gives back the restart. A board on an
/// older build mirrors a turn the store refuses.
///
/// Bumped: every task write records its changes with the actor that made
/// them (`tasks.allium: TaskWriteRecordsItsChange`), and the reducers a
/// client calls to write a task take that actor as an argument. A board on
/// an older build calls them without it.
///
/// Bumped: a created task that names no wrap-up mode takes its repository's
/// default (`tasks.allium: NewTaskTakesItsRepositoryWrapUpDefault`), set by
/// the new `set_default_wrap_up_mode`. A board on an older build mirrors a
/// create without it.
///
/// Bumped: reducers refuse a write their rules cannot apply instead of
/// skipping it: a patch of a missing task or learning, a broken or too-deep
/// epic chain, an unreadable request deadline, an unknown session kind or PR
/// review state, a feed item the task rules refuse (which refuses the whole
/// ingest), and the approval of a learning whose epic is gone
/// (`store-split.allium: APatchOnAMissingRowIsRefused`, `feeds.allium`,
/// `learnings.allium`). A kept feed card moved back to backlog is no longer
/// deleted by the next ingest. `rescope_epic_learnings` is gone,
/// `record_usage_event` takes no cap and `expire_background_wait` no `now`.
/// A board on an older build calls reducers whose signatures changed.
///
/// Bumped: a task write by an orchestrator that moves a task with a live
/// window, or one on another machine, into backlog or done is refused
/// (`tasks.allium: OrchestratorMoveKeepsAWorkingAgent`), and an
/// `orchestrator:` actor must name an orchestrator the store holds
/// (`ActorNamesAHeldOrchestrator`). A board on an older build mirrors writes
/// the store refuses. A task keeps its created change and its newest
/// `TASK_CHANGES_KEPT` others (`core.allium: TaskChangesKeepTheNewest`); a
/// board on an older build would mirror changes the store dropped.
///
/// Bumped: a repo path with no `github_path` is a repository of its own
/// (`is_sibling`; `core.allium: SavedRepoPath.github_path`), so setting a
/// verify command or wrap-up default, or a save's join and fill, no longer
/// reaches another host's row of the same path. The wrap-up default read by
/// path still spans every row of the path. A board on an older build mirrors
/// the wider fan-out.
///
/// Bumped: the epic editor saves through the new `edit_epic`, its fields,
/// grouping and orchestrator switch in one transaction (`epics.allium:
/// EditEpicIsOneTransaction`). A store on an older module lacks the reducer.
///
/// Bumped: a task write that inserts a row or changes its base branch is
/// refused unless the name is one git accepts as a branch
/// (`tasks.allium: BaseBranchIsABranchName`, `check_base_branch_write`). A
/// board on an older build mirrors writes the store refuses.
///
/// Bumped: a crash seen by the board goes through `mark_agent_crashed`, which
/// marks the store's row crashed only while it is running
/// (`agent-health.allium: DetectCrashedAgent`). A board on an older build
/// writes its own copy's status over the store's.
///
/// Bumped: `record_session_state` keeps the session's busy flag on the
/// current agent, and the SessionStart and detach clears reset it
/// (`agent-health.allium: HookSessionState`). A reducer the board now calls.
///
/// Bumped: the store refuses a task `model` or an epic `orchestrator_model`
/// outside `MODEL_ALIASES` when the write inserts or changes it
/// (`tasks.allium: ModelIsAKnownAlias`, `epics.allium:
/// OrchestratorModelIsAKnownAlias`), so changing that list bumps this too: a
/// board that cannot read an alias would hold every orchestrator on its host.
/// The first connection after it trims the task changes kept from before the
/// cap, once (`TASK_CHANGES_TRIM_RULES_VERSION`).
///
/// Bumped: `mark_agent_crashed` takes the window the board saw go, and
/// applies the whole crash (crashed, the window cleared, the subagents and
/// deferred Stop voided) in one call, only while the row is running and its
/// agent holds that window; otherwise it refuses and writes nothing
/// (`agent-health.allium: DetectCrashedAgent`). A board on an older build
/// calls the reducer with the wrong arguments.
///
/// Bumped: a window gone under a stopped task is released through
/// `release_agent_window`, only while the row is not running and its agent
/// holds that window; otherwise it refuses and writes nothing
/// (`agent-health.allium: ForgetWindowOfStoppedAgent`). A board on an older
/// build releases the window with a plain patch and no check.
///
/// Bumped: both window-gone reducers take the agent's `window_launch` the
/// board's check saw, and refuse a window from another launch, so a late
/// `WindowGone` from before a crash and a same-name resume crashes nothing
/// (`agent-health.allium: DetectCrashedAgent`). A board on an older build
/// calls the reducers with the wrong arguments.
///
/// Bumped: a waiting item carries 2 to 4 options with one recommended, which
/// `raise_waiting_item` takes and checks in place of a recommendation text,
/// and `answer_waiting_item` stores the operator's answer once
/// (`orchestrators.allium: OperatorAnswersAWaitingItem`). A board on an
/// older build calls the raise with the wrong arguments.
///
/// Bumped: an orchestrator's session records its own name as its window
/// (`orchestrator_window_name`; `dispatch.allium:
/// AgentWindowIsNamedAfterItsAgent`). A board on an older build opens
/// `epic-<epic id>`, finds the recorded window missing, and reads every
/// session it starts as dead.
///
/// Bumped: `delete_epic` and `batch_delete` delete an epic whatever the
/// status of its subtree's tasks, and `check_deletable` names no blocker for
/// one (`epics.allium: DeleteEpic`). A board on an older build refuses the
/// delete the module now accepts.
///
/// Bumped: an epic's orchestrator switch, its settings, its notes and
/// O4's one orchestrator on a path are per machine (`orchestrators.allium`,
/// O20); the switch reducers take the host, switching off resolves only that
/// host's items, and the first connection moved the shared switches to their
/// machines once (removed with the next bump of the switch rules). A board on
/// an older build calls the switch reducers without a host.
///
/// Bumped: a waiting item records who answered it, the rule a board
/// orchestrator's answer cites and when it notified, and may have no epic
/// (`core.allium: WaitingItem`); `answer_waiting_item` takes who answered
/// and the rule, and the first connection backfills the old items
/// (`WAITING_ITEM_ANSWERERS_RULES_VERSION`). A board on an older build calls
/// the answer without them.
///
/// Bumped: each machine has a board orchestrator row and a board log
/// (`core.allium: BoardOrchestrator`, `BoardLogEntry`), whose session the
/// store runs (`board_orchestrator.rs`), and no agent or orchestrator takes
/// a board orchestrator's name (`OrchestratorNamesAreUnique`). A board on an
/// older build names agents without that check.
///
/// Bumped: the board orchestrator manages this machine's epic orchestrators
/// (`board_switch.rs`): its switch on and off with their log lines and
/// own items, its restart once more (`Orchestrator.board_restarted`), which
/// the operator's restart clears, and its resolve of the keeps-dying item.
/// A board on an older build lacks the reducers and leaves
/// `board_restarted` set in its mirror.
///
/// Bumped: the first connection removes a second machine's leftovers once
/// (`orchestrators.allium: SecondMachinesLeftoversGo`,
/// `SECOND_MACHINE_CLEANUP_RULES_VERSION`). No reducer changes; the bump is
/// what runs the cleanup.
///
/// Bumped: no reducer compares the caller with a host's owner any more
/// (`store-split.allium` D11, `docs/adr/0007-one-database-one-user-one-machine.md`):
/// the acting-for checks, the task-aim checks, the feed-setter rule and its
/// claim releases, the subscriber and bookmark identity checks, the refresh
/// and teardown owner arms are gone. A board on the old rules still filters
/// requests by `requested_by` and refuses feeds it did not set.
///
/// Bumped: no reducer refuses a row or a task for naming another host
/// (`store-split.allium`, `docs/adr/0007-one-database-one-user-one-machine.md`):
/// the request claim and report checks, the dispatch claim's worktree host,
/// the wrap-up host, the orchestrator's host checks and the waiting-item host
/// check are gone, and a stale delete writes no teardown row. A refresh with
/// no poll owner, or asked by the owner itself, is written instead of
/// refused. A board on the old rules leaves a removed task another host
/// holds to a teardown row nobody writes.
///
/// Bumped: the views serve every agent and every dispatch, session and feed
/// request, whatever host it names, and a task with a current agent or an
/// open request on any host is served (`hosted_tasks_of`, `views.rs`); the
/// restart sweeps fail every interrupted row, not only the caller's host's
/// (`store-split.allium: HostRestartFailsInterrupted`). A board on the old
/// rules still asks for and serves only its own host's requests.
///
/// Bumped: an epic has one orchestrator switch and one orchestrator, whatever
/// host a call or a row names (`orchestrators.allium`, O20 reversed;
/// `docs/adr/0007-one-database-one-user-one-machine.md`): the switch facts,
/// the start limit, switching off, the orchestrator checks, the retry rule,
/// the review entry and the note and down-item checks compare no host, and
/// the one-time move of the shared switches to their machines is gone. The
/// reducers still take a host and write it. A board on the old rules shows
/// and runs only its own host's switches and orchestrators.
///
/// Bumped: there is exactly one board orchestrator, found without its host
/// (`core.allium: ExactlyOneBoardOrchestrator`): ensuring it inserts none
/// while any row exists, its session, down item, pass-on and own-item checks
/// compare no host, the board switch's own-item, summary, live and open-item
/// checks read every row of the epic, and the views serve the board
/// orchestrator, its whole log and every own item. The reducers still take a
/// host and write it. A board on the old rules looks for its row by its host.
///
/// Bumped: no reducer takes a host (`docs/adr/0007-one-database-one-user-one-machine.md`).
/// The request, claim, report, task update, PR report, orchestrator and
/// board orchestrator reducers lose their host, requester or reporter
/// argument, and every row they write holds host `""`. Nothing writes
/// `Task.host`: the dispatched report no longer stamps it and a task patch
/// has no host. A hand move into backlog or done releases a window the board
/// did not see whatever the task's host. A board on the old rules calls the
/// reducers with a host argument they no longer take.
///
/// Bumped: the board orchestrator records the operator's dialog answer on
/// its own items too (`board-orchestrator.allium: B25`), and no dialog
/// answer lands on a rule proposal, an item with a "Write it" option
/// (`core.allium: RuleProposalsAreAnsweredOnTheBoard`). A board on the old
/// rules refuses a dialog answer on every own item.
///
/// Bumped: settings, repo paths and poll claims name no host
/// (`settings.allium: SettingsAreStoredByKey`, `core.allium: SavedRepoPath`,
/// `feeds.allium`). `save_setting`, `clear_setting` and
/// `set_managed_feed_settings` find a setting by key whatever its id, and a
/// save keeps the key's lowest-id row and deletes its others. The repo-path
/// reducers act through the path's lowest-id row, `delete_repo_path` removes
/// every row of the path, and `adopt_repo_path` is gone. `claim_poll_owner`,
/// `override_poll_owner` and `request_feed_refresh` are gone, and
/// `ingest_feed` checks no claim. `own_settings` serves every setting. A
/// board on the old rules calls these reducers with a host they no longer
/// take, and reads only its own host's settings.
///
/// Bumped: a task's end resolves none of its waiting items
/// (`orchestrators.allium: TaskEndLeavesItsItemsOpen`,
/// `DeletedTaskLeavesItsItemsOpen`): a task write that moves it to done and
/// every delete of a task row leave its open items open. A board on the old
/// rules tells its orchestrators neither to resolve the items a task's end
/// made moot nor how to act on an answer to a finished task's item.
///
/// Bumped: no machine identity (`host.allium`, `sync.allium`). The
/// `register_host` reducer is gone, so a board writes no `hosts` row; only a
/// snapshot restore (`seed_hosts`) and the leftovers migration touch the
/// table. A board on the old rules registers its host on every connect and is
/// refused.
///
/// Bumped: one user's views (`sync.allium: SubscribeOnceIdentityIsSettled`).
/// `own_tasks`, `own_epics`, `own_packages` and every view of rows about
/// an epic or a task serve every row; `own_unseen_tasks` and
/// `own_bookmarks` still serve the caller's own. The `covered_epics`,
/// `covered_tasks` and `own_subscriptions` views and the
/// `subscribe_to_epic` and `unsubscribe_from_epic` reducers are gone. A
/// board on the old rules subscribes to views that no longer exist and is
/// refused.
///
/// Bumped: `report_pr_status` takes the PR's activity (its reviews,
/// comments, review requests and author) and derives two more review
/// sub_statuses from it, `commented` and `review_rerequested`
/// (`pr-workflow.allium: ReportPrStatus`). A board on the old rules calls
/// the reducer without the activity and is refused.
///
/// Bumped: `MODEL_ALIASES` gains `gpt-6.3-astra`, a Codex model, and an
/// epic's `orchestrator_model` takes only `CLAUDE_MODEL_ALIASES`
/// (`core.allium: ModelPicksTheHarness`). A board on the old rules cannot
/// read a task on the new model.
///
/// Bumped: `ask_orchestrator_restart` asks the board to restart a running
/// orchestrator once its turn ends (`orchestrators.allium:
/// AskToRestartARunningOrchestrator`), and an orchestrator session's end
/// drops the ask. A reducer the board now calls.
///
/// Bumped: epic orchestrators accept all task models. Older stores
/// refuse Astra and older boards launch it on the wrong harness.
///
/// Bumped: the board calls `ask_board_orchestrator_restart` and the session
/// end preserves an operator open during a requested restart.
///
/// Bumped: epic writes validate default_task_model against MODEL_ALIASES.
/// New tasks copy the nearest epic default when no model was supplied.
///
/// Bumped: save_repo_path preserves operator recency on discovery.
/// An older module clears the timestamp on this write.
///
/// Bumped for explicit epic completion, guarded board closes and closing
/// sessions. Older boards and stores disagree about the patch wire format.
///
/// Bumped for orchestrator ready checks at mark and dispatch and the
/// may_mark_ready start rule. Older stores allow unmarked starts.
///
/// Bumped for board orchestrator epic edits. Older boards omit the caller
/// on parent and lifetime changes and older stores miss the switch check.
///
/// Bumped for mandatory task and resource snapshots on delete_epic and
/// batch_delete. Older stores cannot guard the board's teardown list.
///
/// Bumped for caller-only bookmarks. Older stores accept a different
/// subscriber on both set_bookmark and update_task.
///
/// Bumped for atomic Stop routing. An older store only looks up epic
/// orchestrators when a hook reports a turn by name.
///
/// Bumped for session-checked busy reports in running and review and
/// occurrence ordering of hook activity against notifications.
///
/// Bumped for window-scoped Codex approval observations and their priority
/// over concurrent activity.
///
/// Bumped for `gpt-6.2-astra` in `MODEL_ALIASES`. Older stores reject it
/// and older boards cannot read it.
///
/// `0` is what a module that predates the gate reads as, so this is never 0.
pub const RULES_VERSION: i64 = 128;

pub(crate) const EXPLICIT_CLOSE_RULES_VERSION: i64 = 120;

/// The rules version that removes a second machine's leftovers: a store
/// stamped with anything older has its other hosts' copies and workless rows
/// removed once, on its first connection (`leftovers.rs:
/// remove_second_machines_leftovers`). Never moves, like the others here.
pub const SECOND_MACHINE_CLEANUP_RULES_VERSION: i64 = 99;

/// The rules version that records who answered a waiting item and when it
/// notified: a store stamped with anything older has its answers marked as
/// the operator's and its items as notified at their raise, once, on its
/// first connection (`orchestrator_memory.rs:
/// backfill_answers_and_notifications`). Never moves, like the others here.
pub const WAITING_ITEM_ANSWERERS_RULES_VERSION: i64 = 95;

/// The rules version that trims the task changes a store kept from before
/// `TaskChangesKeepTheNewest` held: a store stamped with anything older has
/// every task's changes cut to the cap once, on its first connection
/// (`change_record.rs: trim_every_tasks_changes`). Never moves, like the
/// others here.
pub const TASK_CHANGES_TRIM_RULES_VERSION: i64 = 87;

/// The rules version that made every epic delete re-scope its learnings: a
/// store stamped with anything older has the approved epic-scoped learnings
/// whose epic no longer exists archived once, on its first connection
/// (`learning.rs: archive_orphaned_epic_learnings`). Never moves, like the
/// others here.
pub const ORPHANED_EPIC_LEARNINGS_RULES_VERSION: i64 = 72;

/// The rules version that removed the learning task scope: a store stamped
/// with anything older has its task-scoped learnings archived once, on its
/// first connection (`learning.rs: retire_task_scoped_learnings`). Never
/// moves, like the others here.
pub const TASK_SCOPE_REMOVED_RULES_VERSION: i64 = 48;

/// The rules version that made every stored task's sub_status fit its status:
/// a store stamped with anything older has its odd rows reset once, on its
/// first connection (`tasks_epics.rs: reset_unfit_sub_statuses`). Never moves,
/// like the others here.
pub const SUB_STATUS_FIT_RULES_VERSION: i64 = 51;

/// The rules version that made one verify command per repository hold for rows
/// saved before it: a store stamped with anything older has its linked rows
/// unified once, on its first connection (`config.rs:
/// unify_repo_verify_commands`). Never moves, like the others here.
pub const REPO_PATH_VERIFY_RULES_VERSION: i64 = 43;

/// Whether `sub_status` is legal for `status`, in the store's spelling.
///
/// `mcp-task-tools.allium: UpdateTaskViaMcp`. The one home of the rule: the
/// board keeps no copy, and its model tests read its `SubStatus` spellings
/// through [`validate_sub_status`].
fn sub_status_is_legal(status: &str, sub_status: &str) -> bool {
    match status {
        "backlog" | "done" => sub_status == "none",
        "running" => matches!(
            sub_status,
            "active" | "needs_input" | "stale" | "crashed" | "conflict"
        ),
        "review" => matches!(
            sub_status,
            "awaiting_review"
                | "changes_requested"
                | "approved"
                | "commented"
                | "review_rerequested"
                | "conflict"
                | "pr_closed"
                | "pr_unreachable"
        ),
        _ => false,
    }
}

/// Refuse a `sub_status` that is not legal for `status`.
///
/// `status` is the status the row WILL hold: the patch's own when it moves the
/// status, else the row's current one.
pub fn validate_sub_status(status: &str, sub_status: &str) -> Result<(), String> {
    if sub_status_is_legal(status, sub_status) {
        Ok(())
    } else {
        Err(format!(
            "sub_status '{sub_status}' is not valid for status '{status}'"
        ))
    }
}

/// How far up an ancestor chain the cycle walk goes before giving up.
///
/// A chain this deep is already a loop or a corrupt tree, and the walk must
/// terminate on one that got in some other way (a restore, an older board).
const MAX_ANCESTOR_WALK: usize = 1024;

/// Refuse a parent that would put `epic_id` somewhere inside its own ancestry.
///
/// `parent_of` answers an epic's `parent_epic_id` as stored (`0` for a root),
/// `None` for an unknown epic.
/// Walks `proposed_parent`'s ancestors; the epic appearing among them (or being
/// the proposed parent itself) is a cycle.
pub fn validate_epic_parent(
    epic_id: u128,
    proposed_parent: u128,
    parent_of: impl Fn(u128) -> Option<u128>,
) -> Result<(), String> {
    const CYCLE: &str = "Setting this parent would create a cycle in the epic hierarchy";
    if proposed_parent == epic_id {
        return Err(CYCLE.into());
    }
    let mut current = parent_of(proposed_parent);
    for _ in 0..MAX_ANCESTOR_WALK {
        match current {
            None | Some(0) => return Ok(()),
            Some(id) if id == epic_id => return Err(CYCLE.into()),
            Some(id) => current = parent_of(id),
        }
    }
    // The hop cap is spent: the chain above the proposed parent is already a
    // loop or corrupt, and a move under it is not one to wave through.
    Err(CYCLE.into())
}

/// Whether a node of `root`'s subtree sits deeper than `max` levels below it.
///
/// `children_of` answers an epic's direct sub-epics. A subtree this deep is
/// refused by the delete's validation pass: the recursive delete stops at
/// `max`, and stopping silently would strand the rows below it. Visited nodes
/// are not walked twice, so a loop terminates.
pub fn subtree_exceeds_depth(root: u128, children_of: impl Fn(u128) -> Vec<u128>, max: usize) -> bool {
    let mut seen = std::collections::HashSet::from([root]);
    let mut level = vec![root];
    for _ in 0..=max {
        level = level
            .into_iter()
            .flat_map(&children_of)
            .filter(|id| seen.insert(*id))
            .collect();
        if level.is_empty() {
            return false;
        }
    }
    true
}

/// Refuse `feed_append_only` together with grouping or a feed role.
///
/// All three arguments are the values the epic will hold AFTER the patch, so
/// the pair is refused whichever flag arrives second.
/// `epics.allium: UpdateEpicViaMcp`, `feeds.allium: AppendOnlyFeed`.
pub fn validate_feed_append_only(
    append_only: bool,
    group_by_repo: bool,
    feed_role: &str,
) -> Result<(), String> {
    if append_only && (group_by_repo || feed_role != "none") {
        return Err(
            "feed_append_only cannot be combined with group_by_repo or a feed role: \
                    grouping keys on the repo an item belongs to, but an append-only feed's \
                    items are events keyed by where in the code they fired, and the one URL \
                    they carry is a configured repo root — so every item would land in the \
                    same sub-epic. To cover several repos, use one flat append-only epic per \
                    repo under a common parent."
                .into(),
        );
    }
    Ok(())
}

/// The refusal for moving an auto-created repo-group sub-epic.
pub const REPO_GROUP_REPARENT_REFUSED: &str = "Cannot reparent an auto-created repo-group sub-epic";

/// The `origin` of an auto-created per-repo sub-epic.
pub const REPO_GROUP_ORIGIN: &str = "repo-group";

/// `core.allium: UniqueFeedRolePerParent` and `UniqueRepoGroupPerParent`:
/// refuse `candidate` (an epic as it would be stored) when one of `siblings`
/// (the epics under the same parent; `candidate` itself may be among them)
/// already holds its feed role, or is a repo group with its title.
///
/// A ROOT's role is unique per creator, since each identity's board
/// provisions its own managed roots. Called on a create and on a patch that changes the
/// parent, role, origin or title, so a row that already holds a duplicate
/// stays writable for its other fields.
pub fn check_epic_unique_among(candidate: &Epic, siblings: &[Epic]) -> Result<(), String> {
    let others = siblings
        .iter()
        .filter(|e| e.id != candidate.id || candidate.id == 0);
    for other in others {
        if candidate.feed_role != "none"
            && !candidate.feed_role.is_empty()
            && other.feed_role == candidate.feed_role
            && (candidate.parent_epic_id != 0 || other.created_by == candidate.created_by)
        {
            return Err(format!(
                "an epic with feed role '{}' already exists under this parent",
                candidate.feed_role
            ));
        }
        if candidate.origin == REPO_GROUP_ORIGIN
            && other.origin == REPO_GROUP_ORIGIN
            && other.title == candidate.title
        {
            return Err(format!(
                "a repo-group epic titled '{}' already exists under this parent",
                candidate.title
            ));
        }
    }
    Ok(())
}

/// Whether a patch moved one of the inputs of [`check_epic_unique_among`].
pub fn epic_uniqueness_inputs_changed(before: &Epic, after: &Epic) -> bool {
    before.parent_epic_id != after.parent_epic_id
        || before.feed_role != after.feed_role
        || before.origin != after.origin
        || before.title != after.title
}

/// Whether an epic takes part in MANUAL repo grouping: grouped and not a feed.
/// Feed epics group through ingestion instead.
pub fn can_auto_group(group_by_repo: bool, feed_command: &str) -> bool {
    group_by_repo && feed_command.is_empty()
}

/// What an epic's tasks with no usable repo path are grouped under.
pub const UNKNOWN_REPO_GROUP: &str = "other";

/// The grouping key for a repo path: its final component.
///
/// The twin of `models::repo_name_from_path`, which reads `Path::file_name`;
/// a test in the board's crate compares the two. Like `Path`, a `.` component
/// is skipped (`/x/dispatch/.` is `dispatch`) and a final `..` names nothing.
pub fn repo_name_from_path(repo_path: &str) -> String {
    repo_path
        .rsplit('/')
        .find(|s| !s.is_empty() && *s != ".")
        .filter(|s| *s != "..")
        .unwrap_or(UNKNOWN_REPO_GROUP)
        .to_string()
}

/// Every check `patch_task` makes over a patch before applying it.
///
/// Read against the row as it is NOW, so the verdict is about the true row and
/// not a client's subscription view. A patch that names no `sub_status` is not
/// checked: a status move that leaves a stale sub-status is the caller's to
/// fix, as it was when the service made this check.
pub fn check_task_patch(row: &Task, patch: &TaskPatch) -> Result<(), String> {
    // The move (`set_task_epic`) owns the owner, the repo-group routing and
    // the epic-exists check, so a patch that could change `epic_id` alone
    // would skip all three. No host patch names it (`encode::task_patch` sends `None`).
    if patch.epic_id.is_some() {
        return Err("epic_id cannot be changed by patch_task; use set_task_epic".into());
    }
    // The store owns `owner` (`set_task_epic` stamps it); a client-named one
    // would orphan the task, since `AdoptOwnerless` adopts only empty owners.
    if patch.owner.is_some() {
        return Err("owner cannot be changed by patch_task; the store sets it".into());
    }
    if let Some(sub_status) = &patch.sub_status {
        let status = patch.status.as_deref().unwrap_or(&row.status);
        validate_sub_status(status, sub_status)?;
    }
    Ok(())
}

/// The legality check [`write_task`] runs on every write: a row whose
/// `sub_status` MOVES, or that is INSERTED, must hold one that is legal for
/// its status (`tasks.allium: SubStatusMovesMustBeLegal`,
/// `InsertedTaskSubStatusMustFit`).
///
/// A move is judged for the reason `check_task_patch` gives: a status change
/// that leaves the old sub-status behind is the caller's to fix, and a stored
/// row never holds an odd pair (`SUB_STATUS_FIT_RULES_VERSION` reset the old
/// ones), so a write that leaves it alone passes. An insert has no prior row
/// and is judged on its pair alone: a create carrying an odd row fails
/// loudly. A seed or restore normalises the pair before it gets here
/// (`with_fit_sub_status`).
pub fn check_sub_status_write(prior: Option<&Task>, row: &Task) -> Result<(), String> {
    match prior {
        Some(prior) if prior.sub_status == row.sub_status => Ok(()),
        _ => validate_sub_status(&row.status, &row.sub_status),
    }
}

/// Every check `patch_epic` makes over a patch before applying it.
///
/// `parent_of` answers an epic's stored `parent_epic_id` for the cycle walk
/// (`0` for a root), `None` for an unknown epic. The append-only pair is checked only when the patch
/// touches one of its three inputs, so an unrelated write to an epic that
/// already holds the combination (a restore, an older board) is not blocked.
pub fn check_epic_patch(
    row: &Epic,
    patch: &EpicPatch,
    parent_of: impl Fn(u128) -> Option<u128>,
) -> Result<(), String> {
    if patch.board_orchestrator_edit == Some(true)
        && patch.status.is_some()
        && patch.board_close_reason.is_none()
    {
        if row.status == DONE {
            return Err("the board orchestrator cannot reopen a done epic".into());
        }
        if !matches!(row.status.as_str(), BACKLOG | RUNNING)
            || !matches!(patch.status.as_deref(), Some(BACKLOG | RUNNING))
        {
            return Err("the board orchestrator moves epics only between backlog and running, never into or out of review".into());
        }
    }
    if let Some(parent) = patch.parent_epic_id {
        if row.origin == REPO_GROUP_ORIGIN {
            return Err(REPO_GROUP_REPARENT_REFUSED.into());
        }
        if parent != 0 {
            validate_epic_parent(row.id, parent, parent_of)?;
        }
    }
    if let Some(model) = &patch.default_task_model {
        check_default_task_model_write(row.id, Some(&row.default_task_model), model)?;
    }
    if let Some(model) = &patch.orchestrator_model {
        check_orchestrator_model_write(row.id, Some(&row.orchestrator_model), model)?;
    }
    if patch.feed_append_only.is_some()
        || patch.group_by_repo.is_some()
        || patch.feed_role.is_some()
    {
        validate_feed_append_only(
            patch.feed_append_only.unwrap_or(row.feed_append_only),
            patch.group_by_repo.unwrap_or(row.group_by_repo),
            patch.feed_role.as_deref().unwrap_or(&row.feed_role),
        )?;
    }
    Ok(())
}

/// The `feed_role` of the epic a PR-review feed is attached to.
pub const ROLE_REVIEWS_PARENT: &str = "reviews-parent";
/// The `feed_role` of the CVE feed's root epic.
pub const ROLE_CVE: &str = "cve";
/// The `feed_role` of the sub-epic for reviews requested of the user.
pub const ROLE_MY_REVIEWS: &str = "my-reviews";
/// The `feed_role` of the sub-epic for reviews requested of the user's team.
pub const ROLE_TEAM_REVIEWS: &str = "team-reviews";
/// The `feed_role` of the sub-epic for bot-authored PRs.
pub const ROLE_BOTS: &str = "bots";

/// Whether a PR item is kept out of the review subtree altogether.
///
/// `feeds.allium: ExcludeFromReviews`. Evaluated before [`route_signals`], so
/// an excluded item is never routed, inserted or kept. Signals are in the
/// store's spelling (kebab-case, as `Signal` serialises).
///
/// 1. `author-me` excludes unconditionally.
/// 2. `approved` excludes unless `direct-request` or `team-request` rescues it.
pub fn excluded_from_reviews(signals: &[String]) -> bool {
    let has = |s: &str| signals.iter().any(|x| x == s);
    has("author-me") || settled_approval(signals)
}

/// Rule 2 of [`excluded_from_reviews`] alone: approved, with neither a direct
/// nor a team request asking for another look.
fn settled_approval(signals: &[String]) -> bool {
    let has = |s: &str| signals.iter().any(|x| x == s);
    has("approved") && !has("direct-request") && !has("team-request")
}

/// Whether [`excluded_from_reviews`] drops the item for rule 2 alone (a
/// settled approval, not the user's own PR), so a running or review task for
/// it is held where it is (`feeds.allium: ExcludeFromReviews`,
/// `ApprovedReviewStaysOpen`).
pub fn held_by_approval(signals: &[String]) -> bool {
    settled_approval(signals) && !signals.iter().any(|x| x == "author-me")
}

/// The role a PR's signals route it to: one of [`ROLE_MY_REVIEWS`],
/// [`ROLE_TEAM_REVIEWS`], [`ROLE_BOTS`]. Total, first match wins.
///
/// `feeds.allium: RouteSignals`. Engagement (a review or comment that is not
/// on the user's own PR) beats the bot rule; `org-review` counts as a direct
/// request; `approved` is not read here.
pub fn route_signals(signals: &[String]) -> &'static str {
    let has = |s: &str| signals.iter().any(|x| x == s);
    let engaged = (has("reviewed") || has("commented")) && !has("author-me");
    if engaged {
        ROLE_MY_REVIEWS
    } else if has("author-bot") {
        ROLE_BOTS
    } else if has("direct-request") || has("org-review") {
        ROLE_MY_REVIEWS
    } else if has("team-request") {
        ROLE_TEAM_REVIEWS
    } else {
        ROLE_MY_REVIEWS
    }
}

/// `"org/repo"` from a GitHub URL, or `None` for anything else.
///
/// The twin of `models::extract_github_repo`; a test in the board's crate
/// compares the two.
pub fn extract_github_repo(url: &str) -> Option<&str> {
    let rest = url.strip_prefix("https://github.com/")?;
    let rest = rest.trim_end_matches('/');
    let slash = rest.find('/')?;
    let after_org = &rest[slash + 1..];
    if after_org.is_empty() {
        return None;
    }
    let end = after_org.find('/').unwrap_or(after_org.len());
    if after_org[..end].is_empty() {
        return None;
    }
    Some(&rest[..slash + 1 + end])
}

/// The grouping key for a feed item's URL: the repo name, else
/// [`UNKNOWN_REPO_GROUP`]. The twin of `models::repo_name_from_url`.
pub fn repo_name_from_url(url: &str) -> String {
    extract_github_repo(url)
        .and_then(|s| s.split('/').next_back())
        .unwrap_or(UNKNOWN_REPO_GROUP)
        .to_string()
}
