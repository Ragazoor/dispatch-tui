mod common;

mod agent_state;
mod agents;
mod archived_tasks;
mod board_orchestrator_items;
mod board_orchestrator_sessions;
mod board_switch;
mod bookmarks;
mod close_task;
mod data_rules;
mod dispatch_requests;
mod epic_parents;
mod epics_and_hosts;
mod feed_authority;
mod feed_requests;
mod feeds;
mod identity_stamping;
mod learning_records;
mod learning_verdicts;
mod managed_epics;
mod model_aliases;
mod orchestrator_memory;
mod orchestrator_sessions;
mod orchestrator_trouble;
mod orchestrators;
mod one_orchestration_per_epic;
mod explicit_close;
mod repo_group_origin;
mod schedules;
mod second_machine_leftovers;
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
        let line = format!("mod {stem};");
        if is_module && !declared.lines().any(|l| l == line) {
            missing.push(stem.to_string());
        }
    }
    assert!(
        missing.is_empty(),
        "add a `mod` line to tests/main.rs for {missing:?}"
    );
}
