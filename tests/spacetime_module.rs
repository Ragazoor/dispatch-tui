//! The SpacetimeDB module publishes, and keeps publishing, without losing data.
//!
//! `spacetime/module/` is outside the workspace and compiles to wasm, so
//! nothing in `cargo test` normally touches it. These tests do: they stand up a
//! throwaway standalone instance and publish the real module into it.
//!
//! **What this covers that a unit test cannot.** Whether a schema change is
//! *automigratable* is a judgement only the store makes, and it is not obvious
//! from the source. Appending a column looks like the safe case and is still
//! refused without a `#[default(..)]` annotation; that refusal was found by
//! running this, not by reading the code. Every CLI publish below passes
//! `--delete-data=never`, which is what turns "it migrated" into an assertion
//! rather than a hope: with it, a change the store cannot automigrate aborts
//! instead of quietly destroying the database and reporting success.
//!
//! **Skipped when `spacetime` is not on `PATH`, except under CI**, where a
//! missing CLI fails instead (`spacetime_available_or_skip`, the same rule as
//! `tests/tmux_harness/mod.rs`). CI's Test and Coverage jobs both install it
//! and hard-fail if the install doesn't land at the pinned version (see
//! `.github/workflows/ci.yml`'s "Pin and verify the spacetime CLI version"
//! step) — that is docs/specs/spacetime-memory-store.allium's
//! `ConformanceIsCiGated` guarantee. These tests also run under tarpaulin:
//! `spacetime_command` drops the coverage flags a module build would otherwise
//! inherit (task #4909), and this is the only place the SDK glue in
//! `src/sync/sdk_connector/` is measured.
//! The gate script `scripts/check-spacetime-module.sh` runs the parts that need
//! no server, and runs everywhere.
#![expect(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "test code: a hung child or a failed step fails the run, not a board"
)]

mod common;

use common::spacetime_instance::{
    call_failed_before_send, column, describe, instance_tests_should_run, is_transport_error,
    module_path, spacetime_available_or_skip, spacetime_command, Instance, Server,
    COVERAGE_ENV_VARS,
};
use dispatch_tui::process::{ProcessRunner, RealProcessRunner};
use dispatch_tui::sync::{SharedRows, SpacetimeSdkConnector, StoreConnector};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A wasm release build of the module runs inside `spacetime publish`, and a
/// cold one compiles the whole `spacetimedb` crate tree.
const PUBLISH_TIMEOUT: Duration = Duration::from_secs(600);

/// A build directory for the scratch module that OUTLIVES the test.
///
/// The scratch copy lives in a tempdir, so without this every run compiles the
/// whole dependency tree for wasm in release and then deletes the result.
/// Pointing it at the module's own (gitignored) target tree means a second run
/// recompiles only the module crate, because the committed and working-tree
/// manifests have identical dependencies in the normal case.
///
/// Created here rather than left to the builder: cargo writes its lock and
/// temp files directly into the directory it is handed and does not make one,
/// so an absent path fails the publish with a bare `No such file or directory`
/// naming a random temp sibling — which reads as anything but a missing target
/// dir.
fn scratch_target_dir() -> PathBuf {
    let dir = module_path().join("target").join("committed");
    std::fs::create_dir_all(&dir).expect("scratch target dir");
    dir
}

/// The module as the last commit has it, unpacked into a scratch directory.
///
/// `git show` rather than a checked-in copy so the fixture cannot go stale: it
/// is always the previous shape, whatever that currently is. Once this branch
/// is committed the two sides are identical and the test degrades into the
/// republish case — which is the right behaviour, because from then on it
/// guards the *next* change.
fn committed_module(into: &Path) -> PathBuf {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let git = |args: &[&str]| {
        let mut argv = vec!["-C".to_string(), repo_root.display().to_string()];
        argv.extend(args.iter().map(|a| a.to_string()));
        let argv: Vec<&str> = argv.iter().map(String::as_str).collect();
        // `git -C <dir>` rather than a cwd on the child: it is the form the
        // rest of the repo uses (`src/git.rs`), and
        // `run_with_timeout` has no argument for a working directory.
        let out = RealProcessRunner::default()
            .run_with_timeout("git", &argv, PUBLISH_TIMEOUT)
            .expect("git");
        assert!(out.status.success(), "{}", describe(&out));
        out.stdout
    };
    // Every tracked source file, not just `lib.rs`: the module is split by
    // domain, so the committed shape is a directory.
    let listing = git(&[
        "ls-tree",
        "-r",
        "--name-only",
        "HEAD",
        "spacetime/module/src",
    ]);
    let mut tracked: Vec<(String, String)> = String::from_utf8_lossy(&listing)
        .lines()
        .map(|path| {
            let rel = path.trim_start_matches("spacetime/module/");
            (path.to_string(), rel.to_string())
        })
        .collect();
    // The lockfile too: without it cargo resolves every dependency afresh, and
    // a newer `spacetimedb` can need a newer rustc than the pinned toolchain.
    for file in ["Cargo.toml", "Cargo.lock"] {
        tracked.push((format!("spacetime/module/{file}"), file.to_string()));
    }
    for (tracked, dest) in tracked {
        let bytes = git(&["show", &format!("HEAD:{tracked}")]);
        let dest = into.join(dest);
        // The module's sources nest (`src/tests/`), so make each file's own
        // directory, not just `src/`.
        if let Some(dir) = dest.parent() {
            std::fs::create_dir_all(dir).expect("scratch module subdir");
        }
        std::fs::write(dest, bytes).expect("write scratch module file");
    }
    into.to_path_buf()
}

/// The `schema_version` row, as `[id, version, module_version]`.
fn schema_version_row(instance: &Instance) -> Vec<i64> {
    let json = instance.sql("SELECT * FROM schema_version");
    let line = json
        .lines()
        .find(|l| l.trim_start().starts_with('['))
        .unwrap_or_else(|| panic!("no JSON in sql output:\n{json}"));
    let parsed: serde_json::Value = serde_json::from_str(line).expect("parse sql output");
    parsed[0]["rows"][0]
        .as_array()
        .unwrap_or_else(|| panic!("no schema_version row in {parsed}"))
        .iter()
        .map(|v| v.as_i64().expect("integer column"))
        .collect()
}

#[test]
fn a_missing_cli_is_a_skip_outside_ci_only() {
    assert!(instance_tests_should_run(true, false));
    assert!(instance_tests_should_run(true, true));
    assert!(!instance_tests_should_run(false, false));
}

/// Under CI a skip would be a silent pass, so a missing CLI fails instead.
#[test]
#[should_panic(expected = "spacetime is required in CI")]
fn a_missing_cli_is_a_failure_in_ci() {
    instance_tests_should_run(false, true);
}

/// Tarpaulin builds the tests with `RUSTFLAGS=-Cinstrument-coverage`. Inherited
/// by the wasm build `spacetime publish -p` runs, that flag fails it with
/// "can't find crate for `profiler_builtins`".
#[test]
fn the_cli_does_not_inherit_the_tests_coverage_flags() {
    let command = spacetime_command(None, &["--version"]);
    let removed: Vec<_> = command
        .get_envs()
        .filter(|(_, value)| value.is_none())
        .map(|(key, _)| key.to_string_lossy().into_owned())
        .collect();
    for var in COVERAGE_ENV_VARS {
        assert!(
            removed.iter().any(|r| r == var),
            "{var} not removed: {removed:?}"
        );
    }
}

/// A server already answering on the port is another run's, however long
/// the new one's own process stays up: adopting it is how a test lost its
/// store mid-run to "Connection refused" (task #99742).
#[test]
fn a_port_another_server_answers_on_is_not_adopted() {
    if !spacetime_available_or_skip() {
        return;
    }
    let theirs = Server::start();
    assert!(
        Server::try_start_on(theirs.port()).is_none(),
        "a start on a taken port adopted the server already there"
    );
}

/// Set in the child process [`the_shared_server_outlives_the_instances_on_it`]
/// starts, which runs that test and no other.
const RUNS_ALONE: &str = "DISPATCH_TEST_SHARED_SERVER_ALONE";

/// The binary's shared server lives as long as the test process, not as long
/// as the instances on it: under `--test-threads=1` no instance is alive
/// between two tests, and a server restarted per test is not shared.
///
/// In a parallel run another test's instance keeps the server alive, so the
/// check runs in a child process of this binary that runs this test alone.
#[test]
fn the_shared_server_outlives_the_instances_on_it() {
    if !spacetime_available_or_skip() {
        return;
    }
    if std::env::var_os(RUNS_ALONE).is_some() {
        let first = Instance::start("outlives").host();
        let second = Instance::start("outlives").host();
        assert_eq!(
            first, second,
            "the shared server restarted between instances"
        );
        return;
    }
    let output = std::process::Command::new(std::env::current_exe().expect("test binary path"))
        .args(["--exact", "the_shared_server_outlives_the_instances_on_it"])
        .env(RUNS_ALONE, "1")
        .output()
        .expect("run the test alone");
    let report = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{report}");
    assert!(
        report.contains("1 passed"),
        "the test did not run alone: {report}"
    );
}

/// A server whose owner lets go of it stops and takes its files with it. The
/// shared server is never dropped; its owner lets go when the test process
/// exits, through the same pipe.
#[test]
fn a_released_server_stops_and_removes_its_directory() {
    if !spacetime_available_or_skip() {
        return;
    }
    let server = Server::start();
    let (port, dir) = (server.port(), server.dir().to_path_buf());
    assert!(dir.is_dir(), "{}", dir.display());
    drop(server);
    assert!(
        std::net::TcpStream::connect(("127.0.0.1", port)).is_err(),
        "the server still answers on port {port}"
    );
    assert!(!dir.exists(), "{} was left behind", dir.display());
}

/// Left to itself, `spacetime start` signs every login with
/// `~/.config/spacetime/id_ecdsa` — the operator's own key — and creates it
/// when it is missing. An instance signs with a pair in its own directory.
#[test]
fn an_instance_signs_with_a_key_of_its_own() {
    if !spacetime_available_or_skip() {
        return;
    }
    let instance = Instance::start("own-key");
    assert!(
        instance.keys_dir().join("id_ecdsa").is_file(),
        "the instance's signing key is not in its own directory"
    );
}

#[test]
fn only_transport_errors_are_retried() {
    assert!(is_transport_error(
        "Error: Connection reset by peer (os error 104)"
    ));
    assert!(is_transport_error(
        "error sending request: connection refused"
    ));
    // The `sql` flake of 2026-10-08: the request never got a response.
    assert!(is_transport_error(
        "Error: error sending request for url (http://127.0.0.1:40123/v1/database/db/sql): connection error"
    ));
    assert!(!is_transport_error(
        "Error: no such table: `nope`. Please check the table name"
    ));
    assert!(!is_transport_error(
        "Error: schema migration refused: column removed"
    ));
    assert!(!is_transport_error(""));
}

#[test]
fn a_call_is_retried_only_when_it_failed_before_the_reducer_request() {
    // Live CLI 2.12 output against a closed port: the identity lookup.
    assert!(call_failed_before_send(
        "Error: error sending request for url (http://127.0.0.1:3971/v1/database/somedb/identity)\n\
         Caused by:\n    2: Connection refused (os error 111)"
    ));
    // The 2026-12-04 flake: a reset on the schema fetch.
    assert!(call_failed_before_send(
        "Error: error sending request for url (http://127.0.0.1:40123/v1/database/db/schema?version=9)\n\
         Caused by: Connection reset by peer (os error 104)"
    ));
    // The reducer request may have been applied: never replay it.
    assert!(!call_failed_before_send(
        "Error: error sending request for url (http://127.0.0.1:40123/v1/database/db/call/seed_tasks)\n\
         Caused by: Connection reset by peer (os error 104)"
    ));
    // A transport error that names no request cannot be placed.
    assert!(!call_failed_before_send(
        "Error: Connection reset by peer (os error 104)"
    ));
    // A refusal is an answer, not a transport error.
    assert!(!call_failed_before_send(
        "Error: Response text: the reducer refused: no such task"
    ));
}

/// Stable UUIDv7 keys for SQL fixture rows. Zero is the absent-link sentinel.
fn key(n: i64) -> u128 {
    if n == 0 {
        return 0;
    }
    0x0194ed5b_f38a_71a7_93fe_7d246f200000 | u128::try_from(n).expect("positive key")
}

fn numeric_store(instance: &Instance) -> bool {
    let schema = instance.sql("SELECT id FROM tasks");
    assert!(
        schema.contains("I64") || schema.contains("U128"),
        "{schema}"
    );
    schema.contains("I64")
}

/// A blank epic row, as `seed_epics` and `create_epic` both take it.
fn epic_json(id: i64, title: &str, status: &str, parent: i64) -> serde_json::Value {
    serde_json::json!({
        "id": key(id),
        "title": title,
        "description": "",
        "status": status,
        "plan_path": "",
        "sort_order": {"none": []},
        "created_at": "2026-09-19 10:00:00",
        "updated_at": "2026-09-19 10:00:00",
        "auto_dispatch": false,
        "parent_epic_id": key(parent),
        "feed_command": "",
        "feed_interval_secs": 0,
        "group_by_repo": false,
        "feed_role": "none",
        "origin": "manual",
        "feed_append_only": false,
        "completed_at": "",
        "created_by": "",
        "workspace_id": 0,
        "visibility": "public",
        "feed_command_set_by": "",
        "orchestrator_model": "",
        "default_task_model": "",
        "ephemeral": false,
        "ongoing": false,
        "next_step_item_id": 0,
    })
}

/// Call `reducer` with `rows` as its one argument, and require it to succeed.
fn call_ok(instance: &Instance, reducer: &str, rows: serde_json::Value) {
    let out = instance.call(reducer, &[&rows.to_string()]);
    assert!(out.status.success(), "{reducer}: {}", describe(&out));
}

/// Until `want` holds, woken by each change. Bounded by a timeout rather than a
/// sleep, and checked before each wait, so a change that landed first is never
/// missed.
async fn wait_for(
    rows: &SharedRows,
    want: impl Fn(&SharedRows) -> bool,
) -> Result<(), tokio::time::error::Elapsed> {
    let mut woken = rows.changed();
    tokio::time::timeout(Duration::from_secs(10), async {
        while !want(rows) {
            woken
                .changed()
                .await
                .expect("the subscription must deliver");
        }
    })
    .await
}

fn published_instance() -> Instance {
    Instance::published("module-test")
}

/// A task row owned by `host`, in `epic`, at `status`.
///
/// `host` is what makes these tests about two machines rather than about two
/// calls: a task's host is the machine holding its worktree, and it is the only
/// thing in the row that says which board's work it is.
fn task_json(id: i64, title: &str, status: &str, epic: i64, host: &str) -> serde_json::Value {
    let mut row = serde_json::json!({
        "id": key(id),
        "title": title,
        "description": "",
        "repo_path": "/repo",
        "status": status,
        "worktree": "",
        "tmux_window": "",
        "plan_path": "",
        "epic_id": key(epic),
        "sub_status": match status {
            "running" => "active",
            "review" => "awaiting_review",
            _ => "none",
        },
        "tag": "",
        "sort_order": {"none": []},
        "created_at": "2026-09-19 10:00:00",
        "updated_at": "2026-09-19 10:00:00",
        "base_branch": "main",
        "external_id": "",
        "labels": "[]",
        "last_pre_tool_use_at": "",
        "last_notification_at": "",
        "wrap_up_mode": "",
        "url": "",
        "url_type": "",
        "pr_learnings_gate_shown_at": "",
        "auto_run_plan": false,
        "live_subagents": 0,
        "stop_pending": false,
        "stop_pending_at": "",
        "live_shells": 0,
        "oldest_live_shell_started_at": "",
        "last_peer_message_sent_at": "",
        "last_peer_message_received_at": "",
        "phoenix": false,
        "host": host,
        "owner": "",
        "completed_at": "",
        "created_by": "",
        "alias": "",
        "schedule": "",
        "next_due": "",
        "schedule_error": "",
        "model": "",
    });
    // Outside the literal: one more field passes `json!`'s recursion limit.
    row["migrated_worktree"] = serde_json::json!("");
    row["left_feed"] = serde_json::json!(false);
    row["code_mode_off"] = serde_json::json!(false);
    row
}

/// A running task with no live subagents or shells and no deferred Stop —
/// the ordinary "task exists" seed these tests build on.
fn running_task(instance: &Instance, id: i64) {
    let mut row = task_json(id, "t", "running", 0, "");
    row["owner"] = serde_json::json!(instance.identity());
    // The hook facts are the current agent's (agents A4), and a task with a
    // worktree gets one from the backfill.
    row["worktree"] = serde_json::json!(format!("/wt/{id}-t"));
    let seeded = instance.call("seed_tasks", &[&serde_json::json!([row]).to_string()]);
    assert!(seeded.status.success(), "{}", describe(&seeded));
    backfill_agents(instance);
}

/// `BackfillCurrentAgents`: a current agent for every task with a worktree and
/// none, taking the session facts a seeded Task row still carries.
fn backfill_agents(instance: &Instance) {
    let backfilled = instance.call("backfill_agents", &[]);
    assert!(backfilled.status.success(), "{}", describe(&backfilled));
}

fn current_agent_column(instance: &Instance, field: &str, task: i64) -> String {
    let task = key(task);
    column(
        instance,
        &format!("SELECT {field} FROM agents WHERE task_id = {task} AND state = 'current'"),
    )
}

fn task_column(instance: &Instance, field: &str, task: i64) -> String {
    let task = key(task);
    column(
        instance,
        &format!("SELECT {field} FROM tasks WHERE id = {task}"),
    )
}

#[path = "spacetime_module/agent_state.rs"]
mod agent_state;
#[path = "spacetime_module/agents.rs"]
mod agents;
#[path = "spacetime_module/data_rules.rs"]
mod data_rules;
#[path = "spacetime_module/mutations.rs"]
mod mutations;
#[path = "spacetime_module/poll_owner.rs"]
mod poll_owner;
#[path = "spacetime_module/publish.rs"]
mod publish;
#[path = "spacetime_module/read_enforcement.rs"]
mod read_enforcement;
#[path = "spacetime_module/sequence.rs"]
mod sequence;
#[path = "spacetime_module/subscription.rs"]
mod subscription;
#[path = "spacetime_module/views.rs"]
mod views;
