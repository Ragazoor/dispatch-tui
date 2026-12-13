//! Table definitions: every shared table, in the column order its SQLite original has.

// Tables

#[spacetimedb::table(accessor = tasks)]
#[derive(Clone, Debug, PartialEq)]
pub struct Task {
    #[primary_key]
    #[auto_inc]
    pub id: i64,
    pub title: String,
    pub description: String,
    pub repo_path: String,
    pub status: String,
    #[default("")]
    pub worktree: String,
    #[default("")]
    pub tmux_window: String,
    #[default("")]
    pub plan_path: String,
    /// Indexed: `recalculate_epic_chain` and `delete_epic_subtree` both ask
    /// "which tasks belong to this epic?" at every level of an ancestry walk.
    /// Unindexed that is a scan of every task in the STORE per level, which on
    /// one machine was a scan of one person's board and on a shared one is not.
    #[index(btree)]
    #[default(0)]
    pub epic_id: i64,
    pub sub_status: String,
    #[default("")]
    pub tag: String,
    pub sort_order: Option<i64>,
    pub created_at: String,
    pub updated_at: String,
    pub base_branch: String,
    #[default("")]
    pub external_id: String,
    pub labels: String,
    #[default("")]
    pub last_pre_tool_use_at: String,
    #[default("")]
    pub last_notification_at: String,
    #[default("")]
    pub wrap_up_mode: String,
    #[default("")]
    pub url: String,
    #[default("")]
    pub url_type: String,
    #[default("")]
    pub pr_learnings_gate_shown_at: String,
    pub auto_run_plan: bool,
    pub live_subagents: i64,
    pub stop_pending: bool,
    #[default("")]
    pub stop_pending_at: String,
    // DEAD COLUMNS, kept for the reason `docs/specs/spacetime-seed.allium`
    // gives: this store's migrations are append-only, and removing a column
    // is refused outright — the only way out is dump/rebuild/restore, which
    // is out of scope for retiring one feature. #4965 dropped the
    // shell-tracking feature these backed (see docs/specs/agent-health.allium
    // and core.allium's Task entity for why); no reducer writes them anymore
    // and nothing reads them. Left at whatever value automigration carried
    // them forward with.
    pub live_shells: i64,
    #[default("")]
    pub oldest_live_shell_started_at: String,
    #[default("")]
    pub last_peer_message_sent_at: String,
    #[default("")]
    pub last_peer_message_received_at: String,
    pub phoenix: bool,
    /// Kept column: old rows hold a host id, new rows `""`. Written, never
    /// compared.
    #[default("")]
    pub host: String,
    /// The person whose user board this task sits on, set exactly when the task
    /// has no epic. Rationale and both refusal arms:
    /// `core.allium: OwnerTracksUserBoardTask`. Enforced by [`write_task`].
    ///
    /// **`""` is the absent owner, not a person.** See "Absence is a sentinel,
    /// not a null" in this file's header for why this column is not an
    /// `Option`. The default is absent even though an epic-less task with no
    /// owner does not satisfy the invariant, and that is deliberate: a
    /// migration cannot invent a person. Rows already in the store stay absent
    /// until the seeding client backfills the seeding user onto them
    /// (`spacetime-seed.allium: BackfillTaskOwner`). No new row can widen the
    /// gap, because every writer goes through [`write_task`].
    #[index(btree)]
    #[default("")]
    pub owner: String,
    /// When this task last entered done, or `""`. The Done column's ordering
    /// key, read newest-first (`board-layout.allium`, "Done Column Ordering").
    /// Empty until the task first finishes, and deliberately kept when it moves
    /// back out. A sentinel rather than an `Option` for the reason every other
    /// absent-able column here is — see the module header.
    ///
    /// Last, AFTER the module-only `owner`, even though SQLite has it right
    /// after `host`. SpacetimeDB permits a column to be appended and refuses
    /// one inserted anywhere else, and the module has already published
    /// `owner`, so appending is the only legal place — column order in the two
    /// schemas cannot stay identical once a module-only column exists. The
    /// parity test compares the SHARED columns in order and checks the
    /// module-only ones by presence; see `src/spacetime/tests/module_schema.rs`.
    #[default("")]
    pub completed_at: String,
    /// Who created this task; stamped once and never rewritten, regardless of
    /// epic membership. NOT `owner` — `owner` tracks board placement and is
    /// blanked when the task joins an epic; this survives that. Exists so
    /// the `own_tasks` view can find a task its
    /// creator just made no matter which epic it landed in
    /// (`core.allium: Task.created_by`). Appended last for the same reason
    /// `owner` and `completed_at` are: appending is the only automigratable
    /// position. `""` for a row created before this column existed, and never
    /// backfilled.
    #[index(btree)]
    #[default("")]
    pub created_by: String,
    /// The retired task alias (`agents.allium`, step A5). Blank and never
    /// read or written: the store automigrates an appended column but not a
    /// removed one, so the column stays. A row from before A5 may still hold
    /// its old word; nothing looks at it. Its btree index stays too, so the
    /// schema loses nothing automigration could refuse.
    #[index(btree)]
    #[default("")]
    pub alias: String,
    /// A five-field UTC cron string, or `""` when the task is not scheduled
    /// (`schedules.allium`). On a phoenix task it repeats, on any other it
    /// fires once. Appended last, as every column since `owner` is.
    #[default("")]
    pub schedule: String,
    /// When a running board next dispatches this task, in the store's
    /// timestamp spelling, or `""` when nothing is pending. Computed only by
    /// the module, from `schedule` (`schedule.rs`), never by a board.
    #[default("")]
    pub next_due: String,
    /// Why the last scheduled launch failed, or `""`
    /// (`schedules.allium: ScheduledLaunchFails`).
    #[default("")]
    pub schedule_error: String,
    /// The Claude model alias the task's agent launches on, one of
    /// `MODEL_ALIASES` (`tasks.allium: ModelIsAKnownAlias`), or `""` for
    /// opus, the default (`core.allium: TaskModel`). Appended last, as every
    /// column since `owner` is.
    #[default("")]
    pub model: String,
    /// True while this feed task's item is absent from its feed: a trusted
    /// cycle kept the worked-on task (moved it to done) instead of deleting
    /// it, and the item's return reopens it (`feeds.allium:
    /// KeepWorkedOnFeedTask`, `UpsertFeedTasks`' match arm). Written only by
    /// feed ingest, never shown. Appended last, as every column since `owner`
    /// is.
    #[default(false)]
    pub left_feed: bool,
}

#[spacetimedb::table(accessor = epics)]
#[derive(Clone, Debug)]
pub struct Epic {
    #[primary_key]
    #[auto_inc]
    pub id: i64,
    pub title: String,
    pub description: String,
    pub status: String,
    #[default("")]
    pub plan_path: String,
    pub sort_order: Option<i64>,
    pub created_at: String,
    pub updated_at: String,
    /// Dead: nothing writes or reads it. It backed the epic chain, which an
    /// orchestrator replaced (`orchestrators.allium`, O8). A new row writes
    /// `false`. It stays because an automigration cannot drop a column.
    pub auto_dispatch: bool,
    /// Indexed, for the same walk `Task::epic_id` serves: the sub-epic half of
    /// "which children does this epic have?".
    #[index(btree)]
    #[default(0)]
    pub parent_epic_id: i64,
    #[default("")]
    pub feed_command: String,
    #[default(0)]
    pub feed_interval_secs: i64,
    pub group_by_repo: bool,
    pub feed_role: String,
    pub origin: String,
    pub feed_append_only: bool,
    /// The twin of [`Task::completed_at`], on the same terms — a `""`
    /// sentinel, not an `Option`. Also written without a status transition, by
    /// a manual reorder of this epic's card in the Done column.
    #[default("")]
    pub completed_at: String,
    /// Who created this epic; stamped once and never rewritten. The epic twin
    /// of [`Task::created_by`] — an epic has no `owner` column at all, so this
    /// is the only way the `own_epics` view can find
    /// an epic its creator just made, before anyone (including them) follows
    /// it. `""` for a row created before this column existed, or created by an
    /// unidentified process (e.g. a feed's grouped sub-epics), and never
    /// backfilled.
    #[index(btree)]
    #[default("")]
    pub created_by: String,
    /// Dead: nothing writes or reads it (docs/plans/2026-11-23-remove-workspaces.md, R8). A new
    /// row writes `0`. It and its index stay because an automigration cannot
    /// drop a column.
    #[index(btree)]
    #[default(0)]
    pub workspace_id: i64,
    /// Dead: nothing writes or reads it (docs/plans/2026-11-23-remove-workspaces.md, R8). A new
    /// row writes [`VISIBILITY_PUBLIC`].
    #[default("public")]
    #[index(btree)]
    pub visibility: String,
    /// Who last set `feed_command` (`core.allium: Epic.feed_command_set_by`):
    /// stamped by the module with the caller whenever the command is created
    /// or changed, never client-named. `""` for a command that predates the
    /// column, which then counts as set by `created_by`. Nothing compares it
    /// (`store-split.allium`, D11).
    /// Appended last, with a default, so the module still automigrates.
    #[default("")]
    pub feed_command_set_by: String,
    /// The Claude model alias this epic's orchestrator session launches on,
    /// or `""` for none, which passes no `--model` (`core.allium:
    /// Epic.orchestrator_model`), one of `MODEL_ALIASES`
    /// (`epics.allium: OrchestratorModelIsAKnownAlias`). Appended last, with
    /// a default.
    #[default("")]
    pub orchestrator_model: String,
}

/// DEAD TABLE, kept for the same reason `TaskShell` is: this store's
/// migrations are append-only and there is no supported way to drop a table
/// short of dump/rebuild/restore. #4970 removed the TODO overlay this backed;
/// only `seed_todos` still writes it, so a restore of an old snapshot lands.
#[spacetimedb::table(accessor = todos)]
#[derive(Clone, Debug)]
pub struct Todo {
    #[primary_key]
    #[auto_inc]
    pub id: i64,
    pub title: String,
    pub done: bool,
    pub sort_order: i64,
    pub created_at: String,
    #[default(0)]
    pub task_id: i64,
    #[default(0)]
    pub epic_id: i64,
    #[index(btree)]
    #[default(0)]
    pub parent_id: i64,
    #[index(btree)]
    #[default("")]
    pub owner: String,
}

/// Dead since the `watch_task` MCP tool was removed (task #53250): nothing reads
/// or writes it. The table stays because the store refuses a publish that drops
/// a table holding rows (`docs/specs/spacetime-seed.allium`); the `seed_task_watchers`
/// reducer stays so a dump/import still carries the old rows across.
#[spacetimedb::table(accessor = task_watchers)]
#[derive(Clone, Debug)]
pub struct TaskWatcher {
    #[primary_key]
    #[auto_inc]
    pub id: i64,
    #[index(btree)]
    pub watcher_task_id: i64,
    #[index(btree)]
    pub target_task_id: i64,
    pub created_at: String,
}

/// core.allium: `RetiredFeedItem`. One row per (feed_epic_id, external_id) a
/// human deleted from a feed's subtree, so the feed's next cycle does not put
/// the same item straight back (`feeds.allium: IngestSkipsRetiredFeedItems`).
///
/// At most one row per (feed_epic_id, external_id)
/// (`core/RetiredFeedItem: UniqueRetiredFeedItemPerFeed`) — enforced the same
/// way every find-or-create here is: reducers run to completion
/// one at a time, so a check-then-insert here has no race window and needs no
/// declared unique index.
#[spacetimedb::table(accessor = retired_feed_items)]
#[derive(Clone, Debug)]
pub struct RetiredFeedItem {
    #[primary_key]
    #[auto_inc]
    pub id: i64,
    /// Every retirement lookup and the whole-epic drop/cascade are keyed on
    /// this, never on `external_id` alone.
    #[index(btree)]
    pub feed_epic_id: i64,
    pub external_id: String,
    pub retired_at: String,
}

/// A read-only record of a task a person deleted: soft delete
/// (`core.allium: ArchivedTask`, `tasks.allium: ArchiveDeletedTask`).
///
/// Written by [`crate::archive_task_row`] in the same reducer that deletes the
/// task row. Never subscribed by a board and never public: reads go through
/// the `read_archived_task`/`list_archived_tasks` procedures, which serve
/// every record. Every absent-able column is a `""`/`0`
/// sentinel for the reason the module header gives.
#[spacetimedb::table(accessor = archived_tasks)]
#[derive(Clone, Debug, PartialEq)]
pub struct ArchivedTask {
    /// The deleted task's own id. Not generated: the task sequence already
    /// handed it out, and never hands it out again.
    #[primary_key]
    pub id: i64,
    pub title: String,
    pub description: String,
    pub repo_path: String,
    pub base_branch: String,
    pub tag: String,
    pub labels: String,
    pub url: String,
    pub url_type: String,
    pub plan_path: String,
    pub external_id: String,
    pub created_by: String,
    /// The owner of an epic-less task; `""` for one that sat in an epic.
    /// Indexed: an epic-less record is listed by its owner.
    #[index(btree)]
    pub owner: String,
    pub created_at: String,
    pub completed_at: String,
    /// The epic it sat in, `0` for none. That epic may since be gone.
    pub epic_id: i64,
    pub epic_title: String,
    pub agent_name: String,
    /// Dead: nothing writes or reads it (docs/plans/2026-11-23-remove-workspaces.md, R8). A new
    /// record writes `0`.
    #[index(btree)]
    pub workspace_id: i64,
    /// Dead: nothing writes or reads it (docs/plans/2026-11-23-remove-workspaces.md, R8). A new
    /// record writes `false`.
    pub private: bool,
    /// Dead: nothing writes or reads it (docs/plans/2026-11-23-remove-workspaces.md, R8). A new
    /// record writes `""`.
    pub private_holder: String,
    pub archived_at: String,
    pub archived_by: String,
}

/// DEAD TABLE, kept for the same reason `Task.live_shells`/
/// `Task.oldest_live_shell_started_at` are: this store's migrations are
/// append-only and there is no supported way to drop a table short of
/// dump/rebuild/restore. #4965 retired the shell-tracking feature this
/// backed; no reducer inserts into it anymore.
#[spacetimedb::table(accessor = task_shells)]
#[derive(Clone, Debug)]
pub struct TaskShell {
    #[index(btree)]
    pub task_id: i64,
    pub shell_id: String,
    pub session_id: String,
    pub started_at: String,
}

#[spacetimedb::table(accessor = task_subagents)]
#[derive(Clone, Debug)]
pub struct TaskSubagent {
    /// Indexed: `delete_agent_state_for` runs once per task, and once per task
    /// in a deleted epic's whole subtree — so an unindexed scan here multiplies
    /// by the subtree size.
    #[index(btree)]
    pub task_id: i64,
    pub agent_id: String,
    pub session_id: String,
    pub started_at: String,
    /// The `agents` row this entry belongs to (`core.allium:
    /// SubagentEntry.agent`), `0` on a row written before A4 until the
    /// backfill points it at its task's current agent. Appended after
    /// `started_at` so the store can automigrate the table.
    #[default(0)]
    pub agent_row: i64,
}

#[spacetimedb::table(accessor = repo_paths, public)]
#[derive(Clone, Debug)]
pub struct RepoPath {
    #[primary_key]
    #[auto_inc]
    pub id: i64,
    pub path: String,
    pub last_used: String,
    #[default("")]
    pub verify_command: String,
    /// The host that last saved this path (`core.allium: SavedRepoPath.host`),
    /// `""` on a row saved before the stamp existed. A path names a place on
    /// one machine's disk, so only that host may judge it gone. Appended last
    /// so the store can automigrate the table.
    #[default("")]
    pub host: String,
    /// The repository's GitHub path (`org/repo`, read from the saving host's
    /// `origin` remote), `""` when unknown. Rows that share a non-empty value
    /// are one repository on several machines and share a verify command and
    /// base-branch history (`core.allium: SavedRepoPath.github_path`).
    #[default("")]
    pub github_path: String,
    /// The repository's default `wrap_up_mode` for new tasks, `""` for none
    /// (`core.allium: SavedRepoPath.default_wrap_up_mode`). Appended last so
    /// the store can automigrate the table.
    #[default("")]
    pub default_wrap_up_mode: String,
}

#[spacetimedb::table(accessor = repo_base_branches, public)]
#[derive(Clone, Debug)]
pub struct RepoBaseBranch {
    #[primary_key]
    #[auto_inc]
    pub id: i64,
    pub repo_path: String,
    pub branch: String,
    pub last_used: String,
}

/// A named value scoped to one machine (`docs/specs/settings.allium`).
///
/// `id` is derived (`"{host}/{key}"`), the same trick `Subscription` below
/// uses — the uniqueness that matters is over the pair, and a single-column
/// primary key over the derived pair is how a store that indexes one column at
/// a time expresses it. No `#[auto_inc]` anywhere on this table: the pair is
/// known to the caller before the call, so there is no id to burn on restore
/// and no reducer-return-value gap to design around (contrast `Epic`
/// above).
///
/// host_id, host_label, the stored UserIdentity and its credential are NOT
/// rows here despite having been stored the same way before this table
/// existed — see settings.allium's Excludes.
#[spacetimedb::table(accessor = settings)]
#[derive(Clone, Debug)]
pub struct Setting {
    #[primary_key]
    pub id: String,
    #[index(btree)]
    pub host: String,
    pub key: String,
    pub value: String,
}

/// DEAD TABLE, kept for the same reason `TaskShell` and `Todo` are. #4972
/// removed saved repo-filter presets, the feature this backed. SpacetimeDB
/// does automigrate a removed table, but only an empty one — a store holding
/// any preset row refuses the publish ("table contains data"), and the
/// removal disconnects every client. Only `seed_filter_presets` still writes
/// it, so a restore of an old snapshot lands.
///
/// It was a named repo-filter combination, scoped to one machine, keyed on
/// `(host, name)`; `repo_paths` a JSON-encoded array the module never parsed.
#[spacetimedb::table(accessor = filter_presets)]
#[derive(Clone, Debug)]
pub struct FilterPreset {
    #[primary_key]
    pub id: String,
    #[index(btree)]
    pub host: String,
    pub name: String,
    pub repo_paths: String,
    pub mode: String,
}

/// A recorded knowledge-base entry (`docs/specs/learnings.allium`), moved here
/// in Phase 10 (task #4914). Never actually per-machine data — it was only
/// ever filed that way — so unlike `Setting`/`FilterPreset` above, nothing on
/// this table is scoped by `host`. It is subscribed to unconditionally, the
/// same way `repo_paths` is: every learning is served to everyone, and where
/// it applies is governed entirely by its own `scope`/`scope_ref`, not by
/// which machine recorded it or which machine is asking.
///
/// No column here needs the `""`/`0` sentinel treatment `Task`/`Epic`
/// use for their optional columns: that trick exists only because a
/// subscription's `WHERE` clause cannot test a SATS sum type, and no
/// subscription ever filters on any column of this table. `detail`,
/// `scope_ref`, `source_task_id` and `last_upvoted_at` stay genuine
/// `Option<_>`, matching SQLite's nullability exactly.
#[spacetimedb::table(accessor = learnings)]
#[derive(Clone, Debug)]
pub struct Learning {
    #[primary_key]
    #[auto_inc]
    pub id: i64,
    pub kind: String,
    pub summary: String,
    pub detail: Option<String>,
    pub scope: String,
    pub scope_ref: Option<String>,
    /// JSON-encoded array, opaque to this module — the same convention as
    /// `Task::labels` and `FilterPreset::repo_paths`.
    pub tags: String,
    pub status: String,
    /// The task whose agent proposed this entry, or `None` for a
    /// human-authored one. `SET NULL` on that task's delete
    /// (`core.allium: Learning.source_task`) — see [`delete_task`]'s cascade.
    pub source_task_id: Option<i64>,
    pub upvote_count: i64,
    pub last_upvoted_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    /// `bincode`-free: four little-endian bytes per `f32`, produced by
    /// `src/service/embeddings.rs::serialize_embedding` and never parsed by
    /// this module — the same opaque-blob treatment as `tags` above, just
    /// binary rather than JSON. `None` until the embedding backfill computes
    /// one (`docs/specs/learnings.allium`'s embedding backfill note).
    pub embedding: Option<Vec<u8>>,
    /// Dead: nothing writes or reads it (docs/plans/2026-11-23-remove-workspaces.md, R8). A new
    /// learning writes `0`.
    #[index(btree)]
    #[default(0)]
    pub workspace_id: i64,
    /// Who recorded it (`core.allium: Learning.author`), in `Host.owner`'s
    /// spelling, stamped by [`create_learning`]. Empty on a learning that
    /// predates the column.
    #[index(btree)]
    #[default("")]
    pub author: String,
    /// When a curator last sorted it (`learnings.allium: MarkSortedViaMcp`),
    /// or empty while it is unsorted.
    #[default("")]
    pub sorted_at: String,
}

/// One row per surfacing event of a learning to a task
/// (`core.allium: Retrieval`). Moved here alongside `Learning` in Phase 10 —
/// `rate_learning`'s retrieval-precondition check (`RateLearningViaMcp`) has
/// to see every host's retrievals for a task, not only the recording host's
/// own, so this is unconditionally subscribed to as well.
///
/// The verdict a task gave a learning lives in [`LearningVerdict`].
#[spacetimedb::table(accessor = learning_retrievals)]
#[derive(Clone, Debug)]
pub struct LearningRetrieval {
    #[primary_key]
    #[auto_inc]
    pub id: i64,
    #[index(btree)]
    pub task_id: i64,
    #[index(btree)]
    pub learning_id: i64,
    pub source: String,
    pub retrieved_at: String,
}

/// The verdict one task stands behind on one learning
/// (`learnings.allium: RateLearningViaMcp`): at most one row per
/// (`task_id`, `learning_id`), which a repeat replaces. The row exists so a
/// repeat can move `Learning.upvote_count` by the difference instead of again.
/// A snapshot table (`SharedTable::LearningVerdicts`): a restore that dropped
/// it would keep the learnings' scores and let a task rate once more.
#[spacetimedb::table(accessor = learning_verdicts)]
#[derive(Clone, Debug)]
pub struct LearningVerdict {
    #[primary_key]
    #[auto_inc]
    pub id: i64,
    #[index(btree)]
    pub task_id: i64,
    #[index(btree)]
    pub learning_id: i64,
    /// `helped` | `wrong` | `not_applicable`, an opaque string like every enum-typed column.
    pub verdict: String,
}

/// One recorded telemetry event (`docs/plans/2026-09-17-spacetimedb-migration-plan.md`'s
/// Phase 11, task #4915) — append-only, with no user-observable rule beyond
/// "recorded". Unconditionally subscribed, the same as `learnings`: nothing
/// here is scoped by owner or host, and no subscription ever filters by any
/// of its columns, so no column needs the `""`/`0` sentinel treatment.
///
/// `task_usage` has no table here: it was removed outright — table, model and
/// MCP tool — in an unrelated change well before this migration reached it,
/// so there was nothing left to move.
#[spacetimedb::table(accessor = usage_events)]
#[derive(Clone, Debug)]
pub struct UsageEvent {
    #[primary_key]
    #[auto_inc]
    pub id: i64,
    pub recorded_at: String,
    pub category: String,
    pub action: String,
    pub detail: Option<String>,
    pub actor: String,
    /// The `UserIdentity` of the caller who recorded it, stamped by
    /// `record_usage_event` (never sent by the client). `own_usage_summary`
    /// serves a caller the rows they recorded. Appended last, with a default,
    /// so the table migrates in place; a row recorded before it has `""` and
    /// is nobody's.
    #[default("")]
    #[index(btree)]
    pub recorded_by: String,
}

/// The host registry: one row per machine, not one row in total.
///
/// New in this migration. SQLite kept only this install's own identity, in
/// `settings`, because a local board had no way to meet another machine. A
/// shared board does, and a task's `host` is meaningless unless the machine it
/// names can be looked up.
///
/// No reducer compares a task's or a request's `host` against it any more:
/// the board models one machine, and new rows write `""` there.
#[spacetimedb::table(accessor = hosts, public)]
#[derive(Clone, Debug)]
pub struct Host {
    #[primary_key]
    pub id: String,
    #[default("")]
    pub label: String,
    /// The `UserIdentity` this machine belongs to (`core.allium: Host.owner`).
    ///
    /// The field that makes "one person, several machines" expressible: a
    /// laptop and a desktop are two rows here carrying the same owner. It is
    /// NOT a substitute for the id — every locality gate compares machine
    /// against machine, because no amount of shared ownership moves a worktree
    /// off the disk it is on.
    ///
    /// Appended last, which is the only position SpacetimeDB will automigrate
    /// into, and carrying a default because an appended column without one is
    /// refused outright.
    ///
    /// `""` means no owner, and that is a real and lasting state rather than a
    /// startup window: a host minted offline on first run has none yet, and an
    /// install that never reaches a store never will. See "Absence is a
    /// sentinel, not a null" in this file's header.
    #[index(btree)]
    #[default("")]
    pub owner: String,
}

/// The single host allowed to run recurring background polling for a scope
/// with no natural owner of its own — a feed epic (`Epic` carries no `host`
/// column) or a host-less review task (`Task.host = ""`).
/// `core.allium: PollOwner`.
///
/// Permanent by design: no expiry column, no renewal reducer. `claim_*_owner`
/// fills an ABSENT row; `override_*_owner` unconditionally reassigns an
/// EXISTING one — see both below. Both are find-or-create by
/// `(scope, scope_id)`, race-free by construction the same way
/// every find-or-create here is: reducers run one at a time, so the lookup
/// each does IS the whole safety argument.
///
/// New in this migration, so it starts at the end of the column order like
/// every other addition here — but unlike `Task`/`Epic`, this table has no
/// SQLite counterpart at all, appended or otherwise: it only ever gains rows
/// once a shared store exists for two hosts to contend a claim over, so a
/// fresh local dump legitimately has nothing to contribute
/// (`src/spacetime/dump.rs::Source::Empty`).
#[spacetimedb::table(accessor = poll_owners)]
#[derive(Clone, Debug)]
pub struct PollOwner {
    #[primary_key]
    #[auto_inc]
    pub id: i64,
    /// `"task"` or `"epic"` — see `POLL_SCOPE_TASK`/`POLL_SCOPE_EPIC`.
    /// Caller-supplied, but validated at the reducer boundary by
    /// `require_poll_scope` before any row is touched, so a typo'd scope is
    /// rejected rather than silently creating an orphaned row no consuming
    /// rule ever looks for.
    pub scope: String,
    /// The Task or Epic id this row names, per `scope`. No foreign key,
    /// stored as a bare id.
    #[index(btree)]
    pub scope_id: i64,
    /// The owning `Host.id`.
    pub host: String,
    pub claimed_at: String,
}

pub(crate) const POLL_SCOPE_TASK: &str = "task";

pub(crate) const POLL_SCOPE_EPIC: &str = "epic";

/// One person's standing interest in one epic (`core.allium: Subscription`).
///
/// Still empty until Phase 4 gives it a writer; present from the start so a
/// snapshot taken today is complete by the same definition as one taken then.
///
/// Subscribing to your own user board is deliberately not a row here. You can
/// only ever subscribe to your own, so the row would exist for everyone always
/// and carry nothing; `Task.owner` resolves it instead.
#[spacetimedb::table(accessor = subscriptions)]
#[derive(Clone, Debug)]
pub struct Subscription {
    /// `<subscriber>/<epic_id>`, so re-subscribing overwrites rather than
    /// duplicates.
    ///
    /// A derived key rather than a generated one, because the uniqueness that
    /// matters is over the PAIR and SpacetimeDB indexes single columns. A
    /// generated id would let the same person subscribe to the same epic twice
    /// — not visibly wrong, just quietly double whatever a reader counts — and
    /// would drag this table into the sequence burn for no gain. See
    /// `core.allium: SubscriptionIsUniquePerSubscriberAndEpic`.
    #[primary_key]
    pub id: String,
    pub epic_id: i64,
    /// The `UserIdentity` that holds this subscription. Appended last, which is
    /// the only position SpacetimeDB will automigrate into.
    ///
    /// The empty-string default is unreachable rather than meaningful: nothing
    /// has ever written a subscription, so there is no existing row for it to
    /// apply to. `seed_subscriptions` rejects it outright.
    #[index(btree)]
    #[default("")]
    pub subscriber: String,
}

/// A work package (`work-packages.allium: WorkPackage`): a named grouping that
/// links to existing tasks and epics across the epic tree.
///
/// Holds no status of its own — the spec's decision is that a package is a
/// view on the board, so an item's done-ness is read from the item itself.
#[spacetimedb::table(accessor = work_packages)]
#[derive(Clone, Debug)]
pub struct WorkPackage {
    #[primary_key]
    #[auto_inc]
    pub id: i64,
    pub title: String,
    pub description: String,
    /// Who created this package; stamped once and never rewritten. The
    /// `own_packages` view serves a creator their packages by this column, the
    /// way `own_epics` serves epics by [`Epic::created_by`].
    #[index(btree)]
    pub created_by: String,
    pub created_at: String,
    pub updated_at: String,
    /// Manual card order, `sort_order ?? id` ascending
    /// (`work-packages.allium: ReorderPackage`). Last, with a default: a
    /// column added to a published table must be appended and defaulted, or
    /// the module no longer automigrates over a live store.
    #[default(None)]
    pub sort_order: Option<i64>,
    /// Dead: nothing writes or reads it (docs/plans/2026-11-23-remove-workspaces.md, R8). A new
    /// package writes `0`.
    #[index(btree)]
    #[default(0)]
    pub workspace_id: i64,
    /// Dead: nothing writes or reads it (docs/plans/2026-11-23-remove-workspaces.md, R8). A new
    /// package writes [`VISIBILITY_PUBLIC`].
    #[default("public")]
    #[index(btree)]
    pub visibility: String,
}

/// One link from a work package to one task or one epic
/// (`work-packages.allium: WorkPackageLink`).
#[spacetimedb::table(accessor = work_package_links)]
#[derive(Clone, Debug)]
pub struct WorkPackageLink {
    /// `"<work_package_id>/<kind>/<item_id>"` — see [`work_package_link_id`].
    ///
    /// Derived for the reason [`Subscription::id`] is: the uniqueness that
    /// matters is over the triple, SpacetimeDB indexes single columns, and a
    /// derived key keeps the table out of the sequence burn
    /// (`work-packages.allium: OneLinkPerPackageAndItem`).
    #[primary_key]
    pub id: String,
    /// Indexed: deleting a package removes its links by this column.
    #[index(btree)]
    pub work_package_id: i64,
    /// [`WORK_PACKAGE_ITEM_TASK`] or [`WORK_PACKAGE_ITEM_EPIC`].
    pub kind: String,
    /// Indexed: deleting a task or epic removes the links naming it.
    #[index(btree)]
    pub item_id: i64,
    pub created_at: String,
}

pub const WORK_PACKAGE_ITEM_TASK: &str = "task";

/// The value a new row writes into the dead `visibility` columns of epics and
/// work packages (docs/plans/2026-11-23-remove-workspaces.md, R8).
pub const VISIBILITY_PUBLIC: &str = "public";

pub const WORK_PACKAGE_ITEM_EPIC: &str = "epic";

/// One person's unseen mark on one task (`core.allium: UnseenTask`).
///
/// Written when a task is created with the signal on, one row per known person
/// (`UserProfile`); cleared when the person lands on the card, when the
/// task leaves its epic or finishes, and with the task. An epic's mark is never
/// a row: it is derived from these.
#[spacetimedb::table(accessor = unseen_tasks)]
#[derive(Clone, Debug)]
pub struct UnseenTask {
    /// `<subscriber>/<task_id>`, so re-marking overwrites rather than
    /// duplicates, for the reason `Subscription::id` is derived.
    #[primary_key]
    pub id: String,
    #[index(btree)]
    pub task_id: i64,
    /// The `UserIdentity` that has not yet seen the task.
    #[index(btree)]
    pub subscriber: String,
}

/// One person's bookmark on one task (`core.allium: Bookmark`).
///
/// Written and removed only by its own person (`set_bookmark`); ended for
/// everyone when the task enters Done or is deleted. A move to another epic
/// keeps it. An epic's bookmark mark is never a row: it is derived from these.
#[spacetimedb::table(accessor = bookmarks)]
#[derive(Clone, Debug)]
pub struct Bookmark {
    /// `<subscriber>/<task_id>`, derived for the reason `UnseenTask::id` is.
    #[primary_key]
    pub id: String,
    #[index(btree)]
    pub task_id: i64,
    /// The `UserIdentity` whose bookmark this is.
    #[index(btree)]
    pub subscriber: String,
}

/// One person as the store presents them to others
/// (`people.allium: UserProfile`). One row per identity, created the first
/// time that identity connects.
///
/// Public: the directory of identities and display names is readable by every
/// connected client.
#[spacetimedb::table(accessor = user_profiles, public)]
#[derive(Clone, Debug)]
pub struct UserProfile {
    /// The `UserIdentity`, in `caller_identity`'s spelling.
    #[primary_key]
    pub identity: String,
    /// `""` until the person sets one; [`shown_name`](crate::shown_name)
    /// stands in for it meanwhile.
    pub display_name: String,
    /// Dead: nothing writes or reads it (docs/plans/2026-11-23-remove-workspaces.md, R8). A new
    /// profile writes `false`.
    pub is_super_admin: bool,
    pub created_at: String,
}

/// DEAD TABLE: a former workspace. Dead: nothing writes or reads it (docs/plans/2026-11-23-remove-workspaces.md, R8). It may still hold old rows: an
/// automigration cannot drop a table, and a restore writes none
/// (`spacetime-seed.allium: SharedTable`).
#[spacetimedb::table(accessor = workspaces)]
#[derive(Clone, Debug)]
pub struct Workspace {
    #[primary_key]
    #[auto_inc]
    pub id: i64,
    /// Trimmed, non-empty and unique across the store.
    pub name: String,
    /// The `UserIdentity` of the super-admin who created it.
    pub created_by: String,
    pub created_at: String,
    /// Once the index a view read every row through; kept with the table.
    #[default(true)]
    #[index(btree)]
    pub listed: bool,
}

/// DEAD TABLE: a former workspace membership. Dead: nothing writes or reads it (docs/plans/2026-11-23-remove-workspaces.md, R8). Kept for the reason
/// [`Workspace`] is.
#[spacetimedb::table(accessor = memberships)]
#[derive(Clone, Debug)]
pub struct Membership {
    #[primary_key]
    #[auto_inc]
    pub id: i64,
    #[index(btree)]
    pub workspace_id: i64,
    /// The member's `UserIdentity`.
    #[index(btree)]
    pub user: String,
    pub role: String,
    pub created_at: String,
}

/// DEAD TABLE: the one switch per epic a store held before orchestration
/// became per machine. A one-time move, since removed, emptied it into
/// [`HostOrchestration`]; nothing reads or writes it. Kept because
/// SpacetimeDB drops a table only while it is empty, and a store may still
/// hold rows when the new module is published.
#[spacetimedb::table(accessor = epic_orchestrations)]
#[derive(Clone, Debug, PartialEq)]
pub struct EpicOrchestration {
    #[primary_key]
    pub epic_id: i64,
    pub start_rule: String,
    /// 0 follows the default limit.
    pub max_parallel: i64,
    pub switched_on_at: String,
}

/// The orchestrator switch on an epic (`core.allium: EpicOrchestration`).
/// One row per epic (`OneOrchestrationPerEpic`). Not in the snapshot
/// (`spacetime-seed.allium`).
#[spacetimedb::table(accessor = host_orchestrations)]
#[derive(Clone, Debug, PartialEq)]
pub struct HostOrchestration {
    #[primary_key]
    #[auto_inc]
    pub id: i64,
    #[index(btree)]
    pub epic_id: i64,
    /// Kept column: old rows hold a host id, new rows `""`. Written, never
    /// compared, except on old rows by the one-time second-machine cleanup
    /// (`leftovers.rs`).
    pub host: String,
    pub start_rule: String,
    /// 0 follows the default limit.
    pub max_parallel: i64,
    pub switched_on_at: String,
}

/// An orchestrated epic's orchestrator (`core.allium: Orchestrator`), one
/// per epic (`OneOrchestratorPerEpic`). Not in the snapshot
/// (`spacetime-seed.allium`). Every optional column is `""` for absent, as
/// on [`Agent`].
#[spacetimedb::table(accessor = orchestrators)]
#[derive(Clone, Debug, PartialEq)]
pub struct Orchestrator {
    #[primary_key]
    #[auto_inc]
    pub id: i64,
    #[index(btree)]
    pub epic_id: i64,
    /// Kept column: old rows hold a host id, new rows `""`. Written, never
    /// compared, except on old rows by the one-time second-machine cleanup
    /// (`leftovers.rs`).
    pub host: String,
    /// Unique across this table, and no agent row holds it either
    /// (`OrchestratorNamesAreUnique`).
    #[unique]
    pub name: String,
    pub tmux_window: String,
    pub started_at: String,
    pub restarted_once: bool,
    pub session_died: bool,
    pub last_turn_at: String,
    /// The board orchestrator restarted it once more after its one restart
    /// (`board-orchestrator.allium`, B10).
    #[default(false)]
    pub board_restarted: bool,
}

/// One line of an orchestrated epic's log (`core.allium:
/// OrchestratorLogEntry`). Append-only. Not in the snapshot
/// (`spacetime-seed.allium`). `task_id` is `0` for none; every other
/// optional column is `""` for absent.
#[spacetimedb::table(accessor = orchestrator_log)]
#[derive(Clone, Debug, PartialEq)]
pub struct OrchestratorLogEntry {
    #[primary_key]
    #[auto_inc]
    pub id: i64,
    #[index(btree)]
    pub epic_id: i64,
    /// Kept column: old rows hold a host id, new rows `""`. Written, never
    /// compared.
    pub host: String,
    pub at: String,
    pub kind: String,
    #[index(btree)]
    pub task_id: i64,
    pub text: String,
    pub question: String,
    pub trouble: String,
}

/// The board orchestrator (`core.allium: BoardOrchestrator`;
/// `board-orchestrator.allium`, B1): one row, found without its host
/// (`ExactlyOneBoardOrchestrator`). Not in the snapshot
/// (`spacetime-seed.allium`). Every optional column is `""` for absent, as
/// on [`Orchestrator`]. A view handle can only scan a btree range, so
/// `every_board_orchestrator`, a plain index (one on a unique column would
/// be unique too), lets the view read the row.
#[spacetimedb::table(
    accessor = board_orchestrators,
    index(accessor = every_board_orchestrator, btree(columns = [started_at]))
)]
#[derive(Clone, Debug, PartialEq)]
pub struct BoardOrchestrator {
    #[primary_key]
    #[auto_inc]
    pub id: i64,
    /// Kept column: old rows hold a host id, new rows `""`. Written, never
    /// compared, except on old rows by the one-time second-machine cleanup
    /// (`leftovers.rs`). Ensuring inserts no row while one exists,
    /// and every read takes the lowest id (`core.allium:
    /// ExactlyOneBoardOrchestrator`).
    #[unique]
    pub host: String,
    /// No agent, orchestrator or other board orchestrator holds it
    /// (`OrchestratorNamesAreUnique`).
    #[unique]
    pub name: String,
    pub tmux_window: String,
    pub started_at: String,
    pub restarted_once: bool,
    pub session_died: bool,
    pub last_turn_at: String,
    pub operator_opened: bool,
}

/// One line of the board orchestrator's log (`core.allium:
/// BoardLogEntry`). Append-only. Not in the snapshot. `item_id` and
/// `epic_id` are `0` for none.
#[spacetimedb::table(accessor = board_log)]
#[derive(Clone, Debug, PartialEq)]
pub struct BoardLogEntry {
    #[primary_key]
    #[auto_inc]
    pub id: i64,
    /// Kept column: old rows hold a host id, new rows `""`. Written, never
    /// compared. Its index serves the view's full read.
    #[index(btree)]
    pub host: String,
    pub at: String,
    pub kind: String,
    pub item_id: i64,
    pub epic_id: i64,
    pub text: String,
}

/// A note an epic's orchestrator keeps (`core.allium: EpicNote`). Not in the
/// snapshot (`spacetime-seed.allium`).
#[spacetimedb::table(accessor = epic_notes)]
#[derive(Clone, Debug, PartialEq)]
pub struct EpicNote {
    #[primary_key]
    #[auto_inc]
    pub id: i64,
    #[index(btree)]
    pub epic_id: i64,
    pub text: String,
    pub done: bool,
    pub written_at: String,
    /// Kept column: old rows hold a host id, new rows `""`. Written, never
    /// compared, except on old rows by the one-time second-machine cleanup
    /// (`leftovers.rs`).
    #[default("")]
    pub host: String,
}

/// Something that waits for the operator (`core.allium: WaitingItem`). Not
/// in the snapshot (`spacetime-seed.allium`). `epic_id` is `0` for the
/// board orchestrator's own item; `task_id` is `0` for an item about the
/// epic as a whole; `resolved_at` is `""` while it is open.
#[spacetimedb::table(accessor = waiting_items)]
#[derive(Clone, Debug, PartialEq)]
pub struct WaitingItem {
    #[primary_key]
    #[auto_inc]
    pub id: i64,
    #[index(btree)]
    pub epic_id: i64,
    /// Kept column: old rows hold a host id, new rows `""`. Written, never
    /// compared.
    pub host: String,
    #[index(btree)]
    pub task_id: i64,
    pub about: String,
    pub tried: String,
    pub recommendation: String,
    pub raised_at: String,
    pub resolved_at: String,
    /// `None` on an item with no options: the board's orchestrator-down
    /// item, and every item raised before options existed.
    #[default(None::<Vec<WaitingItemOption>>)]
    pub options: Option<Vec<WaitingItemOption>>,
    #[default("")]
    pub answered_at: String,
    /// Counted from 1; `0` is no option.
    #[default(0)]
    pub answer_option: i64,
    #[default("")]
    pub answer_text: String,
    /// Who answered (`core.allium: AnsweredBy`): one of the
    /// `ANSWERED_BY_*` names, `""` while unanswered.
    #[default("")]
    pub answered_by: String,
    /// The rule a board orchestrator's answer cites; `""` on every other.
    #[default("")]
    pub answer_rule: String,
    /// When the item notified the operator; `""` while it has not.
    #[default("")]
    pub notified_at: String,
}

/// One choice of a `WaitingItem` (`core.allium: WaitingItemOption`).
#[derive(spacetimedb::SpacetimeType, Clone, Debug, PartialEq)]
pub struct WaitingItemOption {
    pub label: String,
    pub leads_to: String,
    pub recommended: bool,
}

/// One change to a task and who made it (`core.allium: TaskChange`,
/// `tasks.allium: TaskWriteRecordsItsChange`). Append-only; removed with
/// the task's row. Not in the snapshot (`spacetime-seed.allium`).
/// `from_value` and `to_value` are `""` for absent.
#[spacetimedb::table(accessor = task_changes)]
#[derive(Clone, Debug, PartialEq)]
pub struct TaskChange {
    #[primary_key]
    #[auto_inc]
    pub id: i64,
    #[index(btree)]
    pub task_id: i64,
    pub at: String,
    pub field: String,
    pub from_value: String,
    pub to_value: String,
    pub actor: String,
}

/// The ready mark on a backlog task (`core.allium: ReadyMark`). Not in the
/// snapshot (`spacetime-seed.allium`).
#[spacetimedb::table(accessor = ready_marks)]
#[derive(Clone, Debug, PartialEq)]
pub struct ReadyMark {
    #[primary_key]
    pub task_id: i64,
    pub marked_by: String,
    pub agent_name: String,
    pub marked_at: String,
}
