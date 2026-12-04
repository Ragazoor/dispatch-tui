//! The in-memory reducer tests, one module per file, linked into one test
//! binary: every test binary links V8, about 630 MB each.

mod common;

mod agent_state;
mod agents;
mod archived_tasks;
mod bookmarks;
mod close_task;
mod data_rules;
mod dispatch_requests;
mod epics_and_hosts;
mod feed_authority;
mod feed_requests;
mod feeds;
mod identity_stamping;
mod learning_records;
mod learning_verdicts;
mod managed_epics;
mod orchestrator_memory;
mod orchestrator_sessions;
mod orchestrator_trouble;
mod orchestrators;
mod poll_owner;
mod repo_group_origin;
mod schedules;
mod seed_authorisation;
mod seed_normalisation;
mod session_requests;
mod settings;
mod single_user;
mod start_limit;
mod task_changes;
mod tasks_and_epics;
mod unseen;
mod user_profiles;
mod work_packages;

/// `autotests = false` in `Cargo.toml`: a file in `tests/` without a `mod`
/// line here is never compiled, so its tests would silently not run.
#[test]
fn every_test_file_is_a_module() {
    let declared = include_str!("main.rs");
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests");
    let mut missing = Vec::new();
    for entry in std::fs::read_dir(dir).expect("tests/ is readable") {
        let path = entry.expect("a tests/ entry is readable").path();
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let is_module = if path.is_dir() {
            path.join("mod.rs").exists()
        } else {
            path.extension().is_some_and(|e| e == "rs") && stem != "main"
        };
        if is_module && !declared.contains(&format!("\nmod {stem};\n")) {
            missing.push(stem.to_string());
        }
    }
    assert!(
        missing.is_empty(),
        "add a `mod` line to tests/main.rs for {missing:?}"
    );
}
