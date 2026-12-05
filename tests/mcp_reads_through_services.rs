//! Guard: MCP handlers read tasks and epics through `task_svc` / `epic_svc`,
//! never `state.db.get_task` / `state.db.get_epic`. Two read paths let the
//! service-level behaviour (not-found mapping, error shape) drift apart.
#![expect(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "test code: a hung child or a failed step fails the run, not a board"
)]

mod common;

use std::path::PathBuf;

/// The direct reads in `body`, matched with whitespace removed so a call
/// rustfmt splits over lines is caught too.
fn direct_reads(body: &str) -> Vec<&'static str> {
    let joined: String = body.chars().filter(|c| !c.is_whitespace()).collect();
    ["state.db.get_task(", "state.db.get_epic("]
        .into_iter()
        .filter(|call| joined.contains(call))
        .collect()
}

#[test]
fn mcp_handlers_do_not_read_tasks_or_epics_from_state_db() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/mcp");
    let files = common::rust_files(&root, true);
    let mut offenders = Vec::new();
    for file in files {
        let body = std::fs::read_to_string(&file).unwrap();
        for call in direct_reads(&body) {
            offenders.push(format!("{}: {call}", file.display()));
        }
    }
    assert!(
        offenders.is_empty(),
        "direct reads:\n{}",
        offenders.join("\n")
    );
}

#[test]
fn a_direct_read_split_over_lines_is_caught() {
    let split =
        "let task = state\n        .db\n        .get_task(request.task_id)\n        .await;";
    assert_eq!(direct_reads(split), vec!["state.db.get_task("]);
    assert!(direct_reads("state.task_svc.get_task(id)").is_empty());
}
