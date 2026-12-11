//! What the module's tables declare, read from its source.
//!
//! `spacetime/module/` is not in the workspace, so nothing compiles it during a
//! `cargo test`. The module source is parsed as text rather than reflected
//! over: reflection would need the crate linked into the dispatch binary,
//! which is the coupling the separate crate exists to avoid — see
//! `spacetime/module/README.md`. The parse is also what the snapshot fixtures
//! (`super::snapshot_of_a_populated_board`) take their column lists from.
//!
//! Column ORDER matters: SpacetimeDB permits a column to be appended and
//! refuses one inserted anywhere else. The authority on that is
//! `tests/spacetime_module.rs`, which publishes the committed module and then
//! automigrates the working tree's over it.

use crate::spacetime::SharedTable;
use std::collections::BTreeMap;
use std::path::PathBuf;

/// One column, as either schema describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Column {
    pub(super) name: String,
    pub(super) nullable: bool,
    pub(super) ty: String,
}

/// Every `.rs` file of the module, concatenated in name order. The module is
/// split by domain, so its tables no longer sit in one file.
fn module_source() -> String {
    let dir: PathBuf = [env!("CARGO_MANIFEST_DIR"), "spacetime", "module", "src"]
        .iter()
        .collect();
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("cannot read the module source at {}: {e}", dir.display()))
        .map(|entry| entry.unwrap_or_else(|e| panic!("cannot list {}: {e}", dir.display())))
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "rs"))
        .collect();
    files.sort();
    files
        .iter()
        .map(|path| {
            std::fs::read_to_string(path).unwrap_or_else(|e| {
                panic!("cannot read the module source at {}: {e}", path.display())
            })
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Every `#[spacetimedb::table(accessor = ..)]` struct, by accessor name, with
/// its fields in declaration order.
///
/// Parsed rather than reflected; see this module's header for why. The parse is
/// deliberately strict — an unrecognised field line panics rather than being
/// skipped, because a silently dropped column is the failure this whole file is
/// about.
pub(super) fn module_tables() -> BTreeMap<String, Vec<Column>> {
    let source = module_source();
    let mut tables = BTreeMap::new();
    let mut lines = source.lines().peekable();

    while let Some(line) = lines.next() {
        let Some(accessor) = accessor_name(line) else {
            continue;
        };
        // Skip whatever sits between the attribute and the struct: derives,
        // doc comments, further attributes.
        let mut columns = Vec::new();
        for inner in lines.by_ref() {
            let trimmed = inner.trim();
            if trimmed.starts_with("pub struct ") {
                break;
            }
        }
        for inner in lines.by_ref() {
            let trimmed = inner.trim();
            if trimmed == "}" {
                break;
            }
            if trimmed.is_empty() || trimmed.starts_with("//") || trimmed.starts_with('#') {
                continue;
            }
            columns.push(parse_field(&accessor, trimmed));
        }
        tables.insert(accessor, columns);
    }
    tables
}

fn accessor_name(line: &str) -> Option<String> {
    let rest = line
        .trim()
        .strip_prefix("#[spacetimedb::table(accessor = ")?;
    let end = rest.find([',', ')'])?;
    Some(rest[..end].to_string())
}

fn parse_field(accessor: &str, line: &str) -> Column {
    let body = line
        .strip_prefix("pub ")
        .unwrap_or_else(|| panic!("{accessor}: cannot parse field line `{line}`"));
    let (name, ty) = body
        .split_once(": ")
        .unwrap_or_else(|| panic!("{accessor}: cannot parse field line `{line}`"));
    Column {
        name: name.to_string(),
        nullable: ty.trim_end_matches(',').starts_with("Option<"),
        ty: ty.trim_end_matches(',').to_string(),
    }
}

/// The module declares exactly the shared tables, no more and no fewer.
///
/// `schema_version` and `rules_version` are excluded on purpose: they describe
/// the store rather than the domain, and `SharedTable` deliberately omits them
/// (see `snapshot.rs`).
///
/// `store_owner` (the publisher, stamped by `init`) is excluded too: it is the
/// store's own, private, and a restore must never be able to rewrite it.
///
/// `unseen_tasks` (the new-task signal, `core.allium: UnseenTask`) is excluded
/// too: a mark says "you have not looked yet", which a restore into another
/// store would invent for people who may have looked since.
///
/// `bookmarks` (`core.allium: Bookmark`) is excluded as well: a restore is a
/// rare disaster path and a bookmark is cheap to set again
/// (`spacetime-seed.allium`).
///
/// `host_orchestrations` and `ready_marks` (`core.allium: EpicOrchestration`,
/// `ReadyMark`) are excluded too: a restore must not switch an orchestrator
/// on by itself (`spacetime-seed.allium`). `epic_orchestrations` is the
/// switch's table from before O20 (`orchestrators.allium`), kept empty. `orchestrators` (`core.allium:
/// Orchestrator`) goes with them, and so do `orchestrator_log`, `epic_notes`
/// and `waiting_items` (`OrchestratorLogEntry`, `EpicNote`, `WaitingItem`),
/// and so do `board_orchestrators` and `board_log` (`BoardOrchestrator`,
/// `BoardLogEntry`).
/// `task_changes` (`core.allium: TaskChange`) is not carried either: a
/// restore records no change (`tasks.allium: TaskWriteRecordsItsChange`).
///
/// `dispatch_requests`, `dispatch_request_timeouts`, `session_requests` and
/// `session_request_timeouts` (`store-split.allium` W10) are excluded too: they
/// are in-flight state, not domain, and no snapshot carries them
/// (`spacetime-seed.allium`'s note on `SharedTable`, and `store-split.allium`
/// D10). A restored open request would have no timer and would hold its
/// task's claim forever.
///
/// `feed_requests` is excluded for the same reason: a restored open teardown
/// would tear down a worktree the restored store's task may hold again.
#[test]
fn the_module_declares_every_shared_table_and_nothing_else() {
    let module = module_tables();

    let mut declared: Vec<&str> = module
        .keys()
        .map(String::as_str)
        .filter(|name| {
            !matches!(
                *name,
                "schema_version"
                    | "rules_version"
                    | "store_owner"
                    | "dispatch_requests"
                    | "dispatch_request_timeouts"
                    | "session_requests"
                    | "session_request_timeouts"
                    | "feed_requests"
                    | "unseen_tasks"
                    | "bookmarks"
                    | "epic_orchestrations"
                    | "host_orchestrations"
                    | "ready_marks"
                    | "orchestrators"
                    | "orchestrator_log"
                    | "epic_notes"
                    | "waiting_items"
                    | "board_orchestrators"
                    | "board_log"
                    | "task_changes"
            )
        })
        .collect();
    declared.sort_unstable();

    let mut expected: Vec<&str> = SharedTable::ALL.iter().map(|t| t.name()).collect();
    expected.sort_unstable();

    assert_eq!(declared, expected);
}
