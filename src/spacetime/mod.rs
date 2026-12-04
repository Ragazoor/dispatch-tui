//! The snapshot escape hatch: dump and restore for the shared domain.
//!
//! Spec: [`docs/specs/spacetime-seed.allium`](../../docs/specs/spacetime-seed.allium).
//!
//! One artefact does three jobs, because the three want the same guarantees —
//! everything, unaltered, and restorable onto a store that then behaves as if
//! the rows had always been there:
//!
//! - **The backup.** The shared store has no replication. A snapshot is the
//!   only copy.
//! - **The recovery path.** SpacetimeDB's migrations are append-only, so
//!   removing a column, reordering one or adding a unique constraint is refused
//!   outright. The way out is dump, rebuild, restore. Nothing else offers one.
//! - **The seed.** The shared store starts from one existing board with its
//!   task and epic ids carried over unchanged, so every id already written into
//!   a worktree name, a branch name or a person's memory still means what it
//!   meant.
//!
//! # The generated bindings
//!
//! [`bindings`] is the SDK's view of `spacetime/module/`, kept in a crate of
//! its own (`spacetime/bindings/`) so the main crate's builds do not recompile
//! it. It is produced by
//! `scripts/regenerate-spacetime-bindings.sh` and committed rather than built.
//! Committing them keeps `cargo build` working with nothing but cargo —
//! generating them needs the `spacetime` CLI, and CI never runs that script
//! (CI's Test job does install a `spacetime` CLI, but for an unrelated
//! reason — running `tests/spacetime_module.rs` and
//! `tests/memory_caller_conformance.rs` — and nothing there regenerates
//! bindings from it). The cost is a step to remember after a module change,
//! which `tests::bindings_parity` is what catches.
//!
//! The one non-obvious obligation is the id-sequence burn. See
//! [`snapshot_target::SnapshotTarget::advance_id_sequence_past`] and, for why it cannot be
//! skipped, `tests::sequence_burn`.

pub use dispatch_spacetime_bindings as bindings;
mod cli_store;
mod import;
pub mod managed_store;
mod restore;
mod snapshot;
mod snapshot_target;

#[cfg(test)]
pub(crate) mod tests;

pub use cli_store::SpacetimeCliStore;
pub use import::{import_old_store, ImportReport};
pub use restore::{restore, RestoreError};
pub use snapshot::{
    Refusal, RefusalReason, Row, Sentinel, SharedTable, Snapshot, TableExtract, SHARED_TABLE_COUNT,
    SNAPSHOT_FORMAT_VERSION,
};
pub use snapshot_target::{MemoryStore, SnapshotTarget};
