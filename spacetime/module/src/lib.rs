//! Dispatch's shared domain, as a SpacetimeDB module.
//!
//! Spec: `docs/specs/spacetime-seed.allium`.
//!
//! Phase 1 formalises the schema Phase 0 sketched: the ten shared tables at
//! module version 1, plus `Task.owner` and the subscriber a `Subscription`
//! belongs to. See `README.md` for what is still deliberately absent.
//!
//! **Column order is load-bearing.** A column added anywhere but the end of a
//! table is a forbidden migration, recoverable only through the dump and
//! restore this module exists to serve. Every table below is in the same order
//! as its SQLite original, so a snapshot's rows line up field for field.

//! # Absence is a sentinel, not a null
//!
//! Most columns here that the domain treats as absent-able are NOT `Option`.
//! `""` means absent for a string, `0` for an id reference.
//!
//! **SpacetimeDB SQL cannot filter on an optional column.** An `Option<T>` is a
//! SATS sum type, and the SQL reference says the language "does not provide a
//! way to construct them, nore does it provide any scalar operators for them"
//! (<https://spacetimedb.com/docs/reference/sql/>). `WHERE owner = '...'` on an
//! optional column is refused with "cannot be parsed as type
//! `(some: String | none: ())`"; so are `IS NULL`, `!= none` and `some('x')`.
//!
//! A subscription IS a `WHERE` clause. An optional column is therefore one no
//! client can subscribe by — and subscribing is how a board narrows what the
//! store delivers to it (`sync.allium: SendsOnlyWhatWasSubscribedTo`).
//!
//! Only `tasks.owner` and `tasks.epic_id` are filtered on today. The rest is
//! future-proofing, done now because **changing a column's type is not
//! automigratable**: free while no server exists, a manual migration
//! afterwards.
//!
//! Each sentinel is unreachable as a real value by construction. `0` because
//! `#[auto_inc]` treats it as "no id supplied", so real ids start at 1. `""`
//! because paths, timestamps, urls, tags and identities have no meaningful
//! empty value.
//!
//! **`sort_order` is the deliberate exception**, on both `tasks` and `epics`.
//! Zero is a real sort order this codebase writes, and null means something
//! else again — the board orders by `COALESCE(sort_order, id)`, so null says
//! "fall back to the id". A sentinel would silently reorder cards, and nothing
//! would ever subscribe by sort order.
//!
//! The authoritative list, with the reasoning per column, is
//! `SharedTable::sentinel_columns` in `src/spacetime/snapshot.rs`. It is what
//! the dump/restore conversion and the schema parity test both read, and it and
//! this file are checked against each other by
//! `src/spacetime/tests/module_schema.rs`.

use spacetimedb::{ReducerContext, Table};

/// Apply a patch to a row in place.
///
/// Written as a macro over the field list so a new column is one line here
/// rather than three, and so no column can be silently left unpatchable — the
/// compiler checks each name against both structs.
macro_rules! apply_patch {
    ($row:ident, $patch:ident, $($field:ident),+ $(,)?) => {
        $(if let Some(value) = $patch.$field { $row.$field = value; })+
    };
}

mod agent;
mod agent_state;
mod archive;
mod blanks;
mod board_orchestrator;
mod board_switch;
mod bookmark;
mod change_record;
mod config;
mod dispatch_request;
mod feed;
mod feed_ingest;
mod feed_request;
mod grouping;
mod identity;
mod learning;
mod leftovers;
mod names;
mod orchestration;
mod orchestrator;
mod orchestrator_memory;
mod packages;
mod pr_status;
mod request_retention;
mod rules;
mod schedule;
mod seed;
mod sequence;
mod session_request;
mod support;
mod tables;
mod tasks_epics;
mod unseen;
mod user_profile;
mod views;

pub use agent::*;
pub use agent_state::*;
pub use archive::*;
pub use blanks::*;
pub use board_orchestrator::*;
pub use board_switch::*;
pub use bookmark::*;
pub use change_record::*;
pub use config::*;
pub use dispatch_request::*;
pub use feed::*;
pub use feed_ingest::*;
pub use feed_request::*;
pub use grouping::*;
pub use identity::*;
pub use learning::*;
pub use leftovers::*;
pub use names::*;
pub use orchestration::*;
pub use orchestrator::*;
pub use orchestrator_memory::*;
pub use packages::*;
pub use pr_status::*;
pub use request_retention::*;
pub use rules::*;
pub use schedule::*;
pub use seed::*;
pub use sequence::*;
pub use session_request::*;
pub use support::*;
pub use tables::*;
pub use tasks_epics::*;
pub use unseen::*;
pub use user_profile::*;
pub use views::*;

#[cfg(test)]
mod tests;

/// The SQLite `user_version` this module was cut from.
///
/// **Nothing checks a restore against it any more, and nothing should.** It was
/// the number a restore compared a snapshot's `schema_version` against, and it
/// was wrong in both directions: hand-written and linked to no migration list,
/// so it went stale unnoticed; and a mirror of the *whole* database's counter,
/// so a migration touching only local tables invalidated every earlier backup
/// though no shared column had moved. A restore now compares the shared tables'
/// COLUMNS, which both sides can derive — see `spacetime-seed.allium`'s
/// `RefuseMismatchedSchema`.
///
/// What is left is provenance: the number is stamped into the database so an
/// operator can see which SQLite schema the rows were cut from. It survives
/// only because dropping a SpacetimeDB table is not an automigratable change,
/// and `tests/spacetime_module.rs` both requires the automigration to succeed
/// and uses this very row as its probe for "migrated rather than rebuilt".
/// Phase 1 owns the module's schema and can retire it with a fresh publish.
pub const SCHEMA_VERSION: i64 = 97;

/// This module's OWN schema version, which is not SQLite's.
///
/// The two were one number in Phase 0, when the module was a transcription of
/// the SQLite schema and mirroring `user_version` described both. They part
/// company here: `Task.owner` and `Subscription.subscriber` change the module's
/// shape and no SQLite migration corresponds to either, so a single number
/// would have to either claim a `user_version` that does not exist or stop
/// describing the module. It does neither. [`SCHEMA_VERSION`] keeps answering
/// "which SQLite schema do these rows come from?", which is the question a
/// restore asks; this answers "which module shape is holding them?".
pub const MODULE_SCHEMA_VERSION: i64 = 1;

/// One row, holding [`SCHEMA_VERSION`], readable over SQL without the module
/// having to expose a reducer that returns a value.
///
/// Not a shared table and deliberately absent from the snapshot: it describes
/// the store rather than the domain.
///
/// **No client reads it any more.** A restore compares column sets instead
/// (`spacetime-seed.allium`: `RefuseMismatchedSchema`), so this is provenance
/// an operator can query, not a gate. See [`SCHEMA_VERSION`] for why it is
/// still here.
#[spacetimedb::table(accessor = schema_version, public)]
#[derive(Clone, Debug)]
pub struct SchemaVersion {
    #[primary_key]
    pub id: i64,
    pub version: i64,
    /// [`MODULE_SCHEMA_VERSION`]. Appended rather than replacing `version`:
    /// appending is the one schema change SpacetimeDB will automigrate, and a
    /// restore still needs the SQLite number beside it.
    ///
    /// Always written by the running module from its own constant, never taken
    /// from a caller — a module cannot be wrong about its own shape, and a
    /// caller can.
    ///
    /// The default is 0, not 1: an existing row that predates this column came
    /// from a module that had no version, and 0 says exactly that. Writing 1
    /// would claim the row had already been re-stamped by a version-1 module,
    /// which is the one thing the publish step still has to do.
    #[default(0)]
    pub module_version: i64,
}

/// The publisher of this database: the one client, besides the store itself,
/// that may use the `seed_*` restore reducers (`spacetime-seed.allium:
/// StorePublisher`).
///
/// One row, `id` 1, written only by `init`, in `caller_identity`'s spelling.
/// **Private**: not in the snapshot and not readable by a board. A store
/// published before this table existed has no row; it fails closed, so a board
/// can never claim the role by being first to ask.
#[spacetimedb::table(accessor = store_owner)]
#[derive(Clone, Debug)]
pub struct StoreOwner {
    #[primary_key]
    pub id: i64,
    pub identity: String,
}

/// Record the caller as the store's publisher, for a store published before
/// `store_owner` existed (`spacetime-seed.allium: Operator`).
///
/// Only while no publisher is recorded; refused once one is, so a board cannot
/// take the role later. The module cannot tell who published, so the operator
/// runs this as the CLI login that owns the database, straight after the
/// publish: `spacetime call <db> claim_store_owner`.
#[spacetimedb::reducer]
pub fn claim_store_owner(ctx: &ReducerContext) -> Result<(), String> {
    if ctx.db.store_owner().id().find(1).is_some() {
        return Err("this store already has a recorded publisher".into());
    }
    ctx.db.store_owner().insert(StoreOwner {
        id: 1,
        identity: caller_identity(ctx),
    });
    Ok(())
}

/// Stamp the schema version on a brand-new database.
#[spacetimedb::reducer(init)]
pub fn init(ctx: &ReducerContext) {
    // `init` runs once, as the identity that publishes the database, so its
    // sender is the publisher. Recorded once and never overwritten: a stray
    // second call must not hand the role to whoever makes it.
    if ctx.db.store_owner().id().find(1).is_none() {
        ctx.db.store_owner().insert(StoreOwner {
            id: 1,
            identity: caller_identity(ctx),
        });
    }
    if ctx.db.schema_version().id().find(1).is_none() {
        ctx.db.schema_version().insert(SchemaVersion {
            id: 1,
            version: SCHEMA_VERSION,
            module_version: MODULE_SCHEMA_VERSION,
        });
    }
}

/// Re-stamp the schema version after an automigration.
///
/// A publish over an existing database does not re-run `init`, so without this
/// the number would keep describing the schema the database was *created* with.
/// Called by the publish step, not by a restore. Restore-only, so only the
/// store itself or its publisher may call it (`spacetime-seed.allium: StorePublisher`).
#[spacetimedb::reducer]
pub fn set_schema_version(ctx: &ReducerContext, version: i64) -> Result<(), String> {
    require_restore_authority(ctx)?;
    let row = SchemaVersion {
        id: 1,
        version,
        module_version: MODULE_SCHEMA_VERSION,
    };
    if ctx.db.schema_version().id().find(1).is_some() {
        ctx.db.schema_version().id().update(row);
    } else {
        ctx.db.schema_version().insert(row);
    }
    Ok(())
}

/// The data rules this module enforces, published for a board to read.
///
/// **A table of its own, not a column of `schema_version`.** A board reads it
/// before anything else, and it must be readable from a module of ANY age. A
/// column appended to `schema_version` would make an older module's row fail to
/// decode on the board (a panic on the SDK's thread, then a connection that
/// never answers). A table an older module does not have is refused by the
/// store as "no such table", which the board turns into a named reason: that
/// module predates the version gate.
///
/// One row, `id` 1. Not a shared table and absent from the snapshot: like
/// `schema_version` it describes the store rather than the domain.
#[spacetimedb::table(accessor = rules_version, public)]
#[derive(Clone, Debug)]
pub struct RulesVersion {
    #[primary_key]
    pub id: i64,
    /// [`RULES_VERSION`], stamped by the module from its own constant — never
    /// taken from a caller. A board compares it for equality with the number
    /// it was built with (`sync.allium: AStoreWithOtherRulesFailsTheAttempt`).
    pub version: i64,
}

/// Keep the published rules version equal to this module's own, whenever
/// anyone connects.
///
/// **Why on connect rather than in `init` or `set_schema_version`.** `init`
/// runs only on a brand-new database, and nothing in production calls
/// `set_schema_version` after a publish — the number would keep describing the
/// module the database was CREATED with, and a board would refuse the very
/// module it just published. A connection is the one event that always follows
/// a publish and always precedes a board's read, and the lifecycle reducer runs
/// in the module's current code, so the stamp cannot go stale. It writes only
/// when the number differs, so a steady-state connection costs one read.
#[spacetimedb::reducer(client_connected)]
pub fn stamp_rules_version_on_connect(ctx: &ReducerContext) {
    // Before the early return below: every reconnect registers the caller, not
    // only the first after a publish (`people.allium: RegisterUserProfile`).
    register_user_profile(ctx);
    let row = RulesVersion {
        id: 1,
        version: RULES_VERSION,
    };
    // 0 for a store whose module predates the gate, as `RULES_VERSION` says.
    let previous = match ctx.db.rules_version().id().find(1) {
        Some(existing) if existing.version == RULES_VERSION => return,
        Some(existing) => {
            ctx.db.rules_version().id().update(row);
            existing.version
        }
        None => {
            ctx.db.rules_version().insert(row);
            0
        }
    };
    // The first connection after a publish that changed the rules: the one
    // moment every upgraded store passes through before a board reads it
    // (`agents.allium: BackfillCurrentAgents`). Idempotent, so a store already
    // backfilled loses nothing to a later bump.
    backfill_all_agents(ctx);
    // Once, for the claims held before the setter rule: only new claims are
    // gated, so a claim by a host that may not run the command would stall
    // the feed for good (`feeds.allium: FeedCommandRunsOnSettersHost`).
    if previous < FEED_SETTER_CLAIMS_RULES_VERSION {
        release_claims_of_non_setter_hosts(ctx);
    }
    // Once, for rows linked before one command per repository held
    // (`core.allium: SavedRepoPath.verify_command`).
    if previous < REPO_PATH_VERIFY_RULES_VERSION {
        unify_repo_verify_commands(ctx);
    }
    // Once, for learnings recorded under the removed task scope
    // (`learnings.allium: Scope Model`).
    if previous < TASK_SCOPE_REMOVED_RULES_VERSION {
        retire_task_scoped_learnings(ctx);
    }
    // Once, for epic-scoped learnings that deletes before
    // `ReScopeLearningsOnEpicDelete` left behind (`learnings.allium`).
    if previous < ORPHANED_EPIC_LEARNINGS_RULES_VERSION {
        archive_orphaned_epic_learnings(ctx);
    }
    // Once, for tasks stored with a sub_status their status does not allow
    // (`tasks.allium: SubStatusAutoreset`).
    if previous < SUB_STATUS_FIT_RULES_VERSION {
        reset_unfit_sub_statuses(ctx);
    }
    // Once, for task changes recorded before the cap held, which a task that
    // never changes again would keep (`tasks.allium: TrimTaskChangesOnUpgrade`).
    if previous < TASK_CHANGES_TRIM_RULES_VERSION {
        trim_every_tasks_changes(ctx);
    }
    // Once, for the switches and notes shared by every machine before
    // orchestration became per machine (`orchestrators.allium:
    // SwitchesMoveToTheirMachines`).
    if previous < PER_MACHINE_SWITCH_RULES_VERSION {
        move_switches_to_machines(ctx);
    }
    // Once, for the items answered and raised before an item said who
    // answered it and when it notified (`orchestrators.allium:
    // AnswersAndNotificationsBackfilled`).
    if previous < WAITING_ITEM_ANSWERERS_RULES_VERSION {
        backfill_answers_and_notifications(ctx);
    }
    // Once, last, so it also sees the copies an older store's moves above
    // just wrote (`orchestrators.allium: SecondMachinesLeftoversGo`).
    if previous < SECOND_MACHINE_CLEANUP_RULES_VERSION {
        remove_second_machines_leftovers(ctx);
    }
}
