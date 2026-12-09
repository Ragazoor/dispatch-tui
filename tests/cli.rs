#![expect(
    clippy::disallowed_methods,
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a hung child or a failed step fails the run, not a board"
)]
//! Integration tests for the CLI commands (plan, verify-feed, repo, and the
//! argv boundary of the hook-* subcommands — their behaviour, and the PR
//! gate's, lives in `tests/hooks.rs`).
//!
//! Most tests invoke the compiled binary via `std::process::Command`. The
//! commands that read or write shared rows (`repo`, `prune-repo-paths`,
//! `plan`) need a shared store since task #4916, so their bodies are tested
//! in-process through `dispatch_tui::cli::commands` against an
//! in-memory store, and the binary is
//! checked only for refusing them without a store. Task creation is no longer
//! exposed via the CLI — tests seed tasks through the DB API directly.

mod common;

use std::io::Write;
use std::path::Path;
use std::process::Command;
use tempfile::NamedTempFile;

use common::seed_task;
use dispatch_tui::cli::commands;
use dispatch_tui::models::{TaskId, WrapUpMode};
use dispatch_tui::store::{RepoConfigRead, Store, TaskRead};

/// A fresh in-memory store for the in-process command tests. The temp file is
/// only a path that nothing opens.
async fn in_memory_store() -> (NamedTempFile, Store) {
    let tmp = NamedTempFile::new().unwrap();
    let db = Store::open_in_memory().unwrap();
    (tmp, db)
}

/// A named host file in `dir`: the identity every store-backed one-shot
/// command needs before it reaches for the store (cli.allium:
/// CliCommandsNeedAHostFile). The commands never write it.
fn write_host_file(dir: &Path) {
    let identity = dispatch_tui::host_file::HostIdentity {
        host_id: "cli-test-host".to_string(),
        label: Some("cli-test".to_string()),
        user_identity: Some("c0ffee".to_string()),
        credential: Some("token".to_string()),
        extra: Default::default(),
    };
    std::fs::write(
        dispatch_tui::host_file::host_file_path(dir),
        serde_json::to_vec(&identity).unwrap(),
    )
    .unwrap();
}

/// `dispatch repo list`'s output.
async fn list(db: &Store) -> String {
    let mut out = Vec::new();
    commands::list_repos(db, &mut out).await.unwrap();
    String::from_utf8(out).unwrap()
}

/// **Test 2 of Phase 12a, at the binary, as reshaped by task #12296.** Every
/// command that reads or writes shared rows fails cleanly -- without touching a
/// local database no board reads any more -- when the store it is pointed at
/// cannot be reached, and says why.
///
/// It used to assert the refusal for naming no store. With the managed store,
/// naming none means `http://127.0.0.1:3000`, which on a developer's machine is
/// a REAL store that `repo set-verify` would write to; so this points every
/// command at a port nothing listens on, which is also what makes the test
/// independent of whatever else the machine is running.
#[test]
fn store_backed_commands_fail_cleanly_when_the_store_is_unreachable() {
    let tmp = tempfile::tempdir().unwrap();
    write_host_file(tmp.path());
    let db = tmp.path().to_path_buf();
    let db = db.to_str().unwrap();
    let plan = make_plan_file("A plan", "Goal.");
    let plan = plan.path().to_str().unwrap();
    let dead = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://{}", listener.local_addr().unwrap())
    };
    for args in [
        vec!["repo", "list"],
        vec!["repo", "set-verify", "/r", "true"],
        vec!["repo", "set-wrap-up", "/r", "rebase"],
        vec!["prune-repo-paths"],
        vec!["plan", "1", plan],
    ] {
        let out = binary()
            .env_remove("DISPATCH_SPACETIME_SERVER")
            .args(["--data-dir", db, "--spacetime-server", &dead])
            .args(&args)
            .output()
            .unwrap();
        assert!(
            !out.status.success(),
            "{args:?} must fail against an unreachable store"
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("Could not connect to the shared store"),
            "{args:?} must say the store could not be reached, got: {stderr}"
        );
    }
}

/// `uninstall --purge` works in the data directory `--data-dir` names, not only
/// the default one: a purge against a throwaway `--data-dir` forgets that directory's
/// identity and leaves the real one alone. `$HOME` and `$XDG_DATA_HOME` point
/// into a temp directory, so nothing real is reachable either way.
#[test]
fn uninstall_purge_honours_db() {
    let home = tempfile::tempdir().unwrap();
    let xdg = home.path().join("xdg");
    let default_dir = xdg.join("dispatch");
    std::fs::create_dir_all(&default_dir).unwrap();
    write_host_file(&default_dir);
    let chosen = home.path().join("chosen");
    std::fs::create_dir_all(&chosen).unwrap();
    write_host_file(&chosen);
    std::fs::write(chosen.join("app.log"), b"log").unwrap();

    let mut child = binary()
        .env("HOME", home.path())
        .env("XDG_DATA_HOME", &xdg)
        .env_remove("DISPATCH_DATA_DIR")
        .args([
            "--data-dir",
            chosen.to_str().unwrap(),
            "uninstall",
            "--yes",
            "--purge",
        ])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"y\ny\n").unwrap();
    let out = child.wait_with_output().unwrap();

    assert!(out.status.success(), "{out:?}");
    assert!(
        !chosen.exists(),
        "the --db directory is purged (and removed, being empty)"
    );
    assert!(
        default_dir.join("host.json").exists(),
        "the default data directory is not the one named, so it is left alone"
    );
}

/// An `http://` address nothing listens on: claimed from the OS, then released.
fn dead_store_address() -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    format!("http://{}", listener.local_addr().unwrap())
}

/// Task #4982, cli.allium: CliCommandsReachTheStoreWithoutManagingIt. With
/// nothing named, a command reaches the address a board on the same
/// `--data-dir` recorded beside it (`store-server`, startup.allium: StoreAddressRecord) --
/// and when that board has gone without removing it, the command fails naming
/// THAT address rather than falling back to the managed one.
///
/// Only `repo list`, which is read-only: on a machine running its own store on
/// 127.0.0.1:3000, a command that ignored the record would reach that real
/// store, and this test must never write to it.
#[test]
fn a_command_with_nothing_named_reaches_the_store_recorded_beside_its_database() {
    let dir = tempfile::tempdir().unwrap();
    write_host_file(dir.path());
    let db = dir.path().to_path_buf();
    let recorded = dead_store_address();
    std::fs::write(dir.path().join("store-server"), format!("{recorded}\n")).unwrap();

    let out = binary()
        .env_remove("DISPATCH_SPACETIME_SERVER")
        .env_remove("DISPATCH_BOARD_STORE")
        .args(["--data-dir", db.to_str().unwrap(), "repo", "list"])
        .output()
        .unwrap();

    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success(),
        "the recorded store is unreachable, so the command must fail, got stderr: {stderr}"
    );
    let port = recorded.rsplit(':').next().unwrap();
    assert!(
        stderr.contains(port),
        "the failure must name the recorded address ({recorded}), got: {stderr}"
    );
    assert!(
        !stderr.contains("127.0.0.1:3000"),
        "a stale record must not fall back to the managed address, got: {stderr}"
    );
}

/// The environment comes before the record: a command started inside the
/// board's own tmux session follows the session's address.
#[test]
fn the_environment_wins_over_the_recorded_store() {
    let dir = tempfile::tempdir().unwrap();
    write_host_file(dir.path());
    let db = dir.path().to_path_buf();
    let recorded = dead_store_address();
    let from_env = dead_store_address();
    std::fs::write(dir.path().join("store-server"), format!("{recorded}\n")).unwrap();

    let out = binary()
        .env("DISPATCH_SPACETIME_SERVER", &from_env)
        .args(["--data-dir", db.to_str().unwrap(), "repo", "list"])
        .output()
        .unwrap();

    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "stderr: {stderr}");
    let env_port = from_env.rsplit(':').next().unwrap();
    let recorded_port = recorded.rsplit(':').next().unwrap();
    assert!(
        stderr.contains(env_port) && !stderr.contains(recorded_port),
        "the environment's address ({from_env}) must be the one tried, not the \
         record's ({recorded}), got: {stderr}"
    );
}

/// The board's address, published on its tmux session, is followed by a
/// command run there, and comes before the record.
#[test]
fn the_boards_published_address_wins_over_the_recorded_store() {
    let dir = tempfile::tempdir().unwrap();
    write_host_file(dir.path());
    let db = dir.path().to_path_buf();
    let recorded = dead_store_address();
    let from_board = dead_store_address();
    std::fs::write(dir.path().join("store-server"), format!("{recorded}\n")).unwrap();

    let out = binary()
        .env_remove("DISPATCH_SPACETIME_SERVER")
        .env("DISPATCH_BOARD_STORE", &from_board)
        .args(["--data-dir", db.to_str().unwrap(), "repo", "list"])
        .output()
        .unwrap();

    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "stderr: {stderr}");
    let board_port = from_board.rsplit(':').next().unwrap();
    let recorded_port = recorded.rsplit(':').next().unwrap();
    assert!(
        stderr.contains(board_port) && !stderr.contains(recorded_port),
        "the board's address ({from_board}) must be the one tried, got: {stderr}"
    );
}

fn binary() -> Command {
    Command::new(env!("CARGO_BIN_EXE_dispatch"))
}

fn make_plan_file(title: &str, goal: &str) -> NamedTempFile {
    let mut f = NamedTempFile::new().unwrap();
    writeln!(
        f,
        "# {title} \u{2014} Implementation Plan\n\n**Goal:** {goal}"
    )
    .unwrap();
    f
}

// ---------------------------------------------------------------------------
// Removed subcommands
//
// `create`, `list` and `update` were CLI task-mutation surfaces. Tasks are
// created and mutated via MCP; the installed Claude Code hooks forward to the
// dedicated `hook-*` subcommands. Each must now be rejected by clap outright,
// so a stale hook script or muscle-memory invocation fails loudly instead of
// silently doing something.
// ---------------------------------------------------------------------------

/// A `--data-dir` path that deliberately does not exist. Every assertion in
/// this section is about clap rejecting argv *before* anything reads the data
/// directory, so pointing at a path nothing could open makes that claim
/// structural rather than merely asserted — and saves the tests a temp file
/// none of them ever reads.
const UNOPENABLE_DB: &str = "/nonexistent-dir/dispatch-test.db";

/// Assert `subcommand` is not a recognised `dispatch` subcommand.
fn assert_subcommand_removed(subcommand: &str) {
    let out = binary()
        .args(["--data-dir", UNOPENABLE_DB, subcommand])
        .output()
        .unwrap();
    assert!(
        !out.status.success(),
        "{subcommand} must no longer be a recognised subcommand"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("unrecognized subcommand") || stderr.contains("invalid value"),
        "expected clap rejection for {subcommand}, got stderr: {stderr}"
    );
}

#[test]
fn create_subcommand_removed() {
    assert_subcommand_removed("create");
}

#[test]
fn list_subcommand_removed() {
    assert_subcommand_removed("list");
}

#[test]
fn update_subcommand_removed() {
    assert_subcommand_removed("update");
}

// ---------------------------------------------------------------------------
// plan
// ---------------------------------------------------------------------------

#[tokio::test]
async fn plan_attaches_to_existing_task() {
    let db = std::sync::Arc::new(Store::open_in_memory().unwrap());
    let id = seed_task(&db, "Plan Target").await;
    let attach_plan = make_plan_file("Detailed Plan", "Step by step.");
    let plan_path = commands::resolve_plan_path(attach_plan.path()).unwrap();

    let mut out = Vec::new();
    commands::attach_plan(db.clone(), None, id, &plan_path, &mut out)
        .await
        .unwrap();
    let stdout = String::from_utf8(out).unwrap();
    assert!(
        stdout.contains(&format!("Plan attached to task #{}", id.0)),
        "Expected confirmation, got: {stdout}"
    );

    // The plan must actually be persisted (routing through the service path
    // writes it), not just echoed.
    let task = db.get_task(id).await.unwrap().unwrap();
    assert!(
        task.plan_path.is_some(),
        "Expected plan_path to be persisted, got None"
    );
}

#[tokio::test]
async fn plan_nonexistent_task_fails() {
    let db = std::sync::Arc::new(Store::open_in_memory().unwrap());
    let attach_plan = make_plan_file("Orphan Plan", "No task.");
    let plan_path = commands::resolve_plan_path(attach_plan.path()).unwrap();

    let err = commands::attach_plan(db.clone(), None, TaskId(9999), &plan_path, &mut Vec::new())
        .await
        .expect_err("attaching a plan to a missing task must fail");
    assert!(
        err.to_string().contains("not found"),
        "Expected 'not found' error, got: {err}"
    );
}

#[tokio::test]
async fn plan_nonexistent_file_fails() {
    let db = NamedTempFile::new().unwrap();
    let out = binary()
        .args([
            "--data-dir",
            db.path().to_str().unwrap(),
            "plan",
            "1",
            "/tmp/nonexistent-plan-99999.md",
        ])
        .output()
        .unwrap();
    assert!(
        !out.status.success(),
        "Expected failure for missing plan file"
    );
}

// ---------------------------------------------------------------------------
// fetch-reviews / fetch-security have been removed; users wire their own
// shell scripts as feed_command. These tests pin the removal so a future
// re-introduction has to opt back in deliberately.
// ---------------------------------------------------------------------------

#[test]
fn fetch_reviews_subcommand_removed() {
    assert_subcommand_removed("fetch-reviews");
}

#[test]
fn fetch_security_subcommand_removed() {
    assert_subcommand_removed("fetch-security");
}

// ---------------------------------------------------------------------------
// hook-*
//
// The hook subcommands no longer open a database: each delivers its event to
// the running board (see `HookDelivery` in `docs/specs/agent-health.allium`),
// and `tests/hooks.rs` owns their behaviour end to end. What stays here is the
// part that is still purely about argv — clap rejecting an action before
// anything is built or delivered, which is why these run against
// [`UNOPENABLE_DB`] and need no board at all.
// ---------------------------------------------------------------------------

/// Assert `subcommand` rejects `bogus` as its action argument with clap's own
/// invalid-value message, and that the message enumerates `valid`.
///
/// The action is parsed at the boundary by clap (`ValueEnum`), not by a
/// hand-rolled `match` inside the handler, so this happens before any request
/// is built — hence [`UNOPENABLE_DB`] and no board.
fn assert_action_rejected_by_clap(subcommand: &str, bogus: &str, valid: &[&str]) {
    let out = binary()
        .args(["--data-dir", UNOPENABLE_DB, subcommand, "1", bogus])
        .output()
        .unwrap();
    assert!(
        !out.status.success(),
        "{subcommand} must reject `{bogus}` as an action"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("invalid value") && stderr.contains("possible values"),
        "expected clap's invalid-value message, got stderr: {stderr}"
    );
    for v in valid {
        assert!(
            stderr.contains(v),
            "clap must list `{v}` as a possible value, got stderr: {stderr}"
        );
    }
}

#[test]
fn hook_subagent_unknown_action_is_rejected_by_clap() {
    assert_action_rejected_by_clap("hook-subagent", "bogus", &["start", "stop", "clear"]);
}

// ---------------------------------------------------------------------------
// verify-feed
// ---------------------------------------------------------------------------

#[tokio::test]
async fn verify_feed_empty_array_warns_and_succeeds() {
    // The runtime treats a clean empty emission as valid, so the validator
    // must too; it still warns, since an empty feed can mean a misconfigured
    // command (e.g. fetch-cve.sh with no repos).
    let db = NamedTempFile::new().unwrap();
    let out = binary()
        .args([
            "--data-dir",
            db.path().to_str().unwrap(),
            "verify-feed",
            "echo '[]'",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "Expected success when feed command returns an empty array"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("0 items") || stderr.contains("empty"),
        "Expected empty-feed warning, got stderr: {stderr}"
    );
}

/// verify-feed is where a script author finds out they broke the wire format,
/// so the cross-field rule has to surface there with a message that names the
/// item — not just fail. See AReviewTaggedFeedItemNamesItsPr in
/// docs/specs/feeds.allium.
#[tokio::test]
async fn verify_feed_rejects_a_review_tagged_item_that_names_no_pr() {
    let db = NamedTempFile::new().unwrap();
    let out = binary()
        .args([
            "--data-dir",
            db.path().to_str().unwrap(),
            "verify-feed",
            r#"echo '[{"external_id":"x1","title":"T","description":"","status":"backlog","tag":"pr-review"}]'"#,
        ])
        .output()
        .unwrap();
    assert!(
        !out.status.success(),
        "a review-tagged item naming no PR must fail verify-feed"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("x1") && stderr.contains("pr-review"),
        "the failure must name the offending item and its tag; stderr: {stderr}"
    );
}

#[tokio::test]
async fn verify_feed_valid_items_succeeds() {
    let db = NamedTempFile::new().unwrap();
    let out = binary()
        .args([
            "--data-dir",
            db.path().to_str().unwrap(),
            "verify-feed",
            r#"echo '[{"external_id":"x1","title":"T","description":"","url":"https://github.com/o/r/pull/1","status":"backlog","tag":"pr-review"}]'"#,
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("x1"),
        "Expected feed item id in output, got: {stdout}"
    );
    assert!(
        stdout.contains("TAG"),
        "Expected TAG header in output, got: {stdout}"
    );
    assert!(
        stdout.contains("pr-review"),
        "Expected tag value in output, got: {stdout}"
    );
}

#[tokio::test]
async fn verify_feed_rejects_an_unrecognised_signal() {
    // feeds.allium (FeedItem.signals): an unrecognised signal rejects the
    // emission, as an unknown tag does, and the error names it.
    let db = NamedTempFile::new().unwrap();
    let out = binary()
        .args([
            "--data-dir",
            db.path().to_str().unwrap(),
            "verify-feed",
            r#"echo '[{"external_id":"x1","title":"T","description":"","url":"https://github.com/o/r/pull/1","status":"backlog","tag":"pr-review","signals":["reviewed","bogus"]}]'"#,
        ])
        .output()
        .unwrap();
    assert!(
        !out.status.success(),
        "an unknown signal must fail the feed"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("failed to parse") && stderr.contains("bogus"),
        "Expected a parse error naming the signal, got stderr: {stderr}"
    );
}

#[tokio::test]
async fn verify_feed_missing_tag_fails() {
    let db = NamedTempFile::new().unwrap();
    let out = binary()
        .args([
            "--data-dir",
            db.path().to_str().unwrap(),
            "verify-feed",
            r#"echo '[{"external_id":"x1","title":"T","description":"","status":"backlog"}]'"#,
        ])
        .output()
        .unwrap();
    assert!(
        !out.status.success(),
        "Expected failure when feed item is missing tag"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("failed to parse") && stderr.contains("tag"),
        "Expected parse error mentioning tag, got stderr: {stderr}"
    );
}

#[tokio::test]
async fn verify_feed_invalid_tag_fails() {
    let db = NamedTempFile::new().unwrap();
    let out = binary()
        .args([
            "--data-dir",
            db.path().to_str().unwrap(),
            "verify-feed",
            r#"echo '[{"external_id":"x1","title":"T","description":"","status":"backlog","tag":"nonsense"}]'"#,
        ])
        .output()
        .unwrap();
    assert!(
        !out.status.success(),
        "Expected failure when feed item has unknown tag value"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("failed to parse"),
        "Expected parse error, got stderr: {stderr}"
    );
}

#[tokio::test]
async fn verify_feed_invalid_json_fails() {
    let db = NamedTempFile::new().unwrap();
    let out = binary()
        .args([
            "--data-dir",
            db.path().to_str().unwrap(),
            "verify-feed",
            "echo 'not json'",
        ])
        .output()
        .unwrap();
    assert!(
        !out.status.success(),
        "Expected failure for invalid JSON output"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("failed to parse"),
        "Expected parse error, got stderr: {stderr}"
    );
}

#[tokio::test]
async fn verify_feed_surfaces_stderr_written_on_zero_exit() {
    // feeds.allium: FeedCommandStderrOnSuccess. A command that writes to
    // stderr internally but still exits 0 must have that stderr visible in
    // verify-feed's own output, not silently discarded — this is the third
    // exec of a feed command and the one debugging path a user has left
    // once app.log points them at a failure.
    let db = NamedTempFile::new().unwrap();
    let out = binary()
        .args([
            "--data-dir",
            db.path().to_str().unwrap(),
            "verify-feed",
            "echo 'boom' >&2; printf '[]'",
        ])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("boom"),
        "Expected the command's stderr to be surfaced, got stderr: {stderr}"
    );
}

#[tokio::test]
async fn verify_feed_command_failure_exits_nonzero() {
    let db = NamedTempFile::new().unwrap();
    let out = binary()
        .args([
            "--data-dir",
            db.path().to_str().unwrap(),
            "verify-feed",
            "exit 7",
        ])
        .output()
        .unwrap();
    assert!(
        !out.status.success(),
        "Expected failure when feed command exits non-zero"
    );
}

// ---------------------------------------------------------------------------
// prune-repo-paths
// ---------------------------------------------------------------------------

/// Seed a repo path via `repo set-verify`, which creates the row.
async fn seed_repo_path(db: &Store, path: &str) {
    commands::set_verify(db, None, path, "true", &mut Vec::new())
        .await
        .unwrap_or_else(|e| panic!("seeding {path} should succeed: {e:#}"));
}

#[tokio::test]
async fn prune_repo_paths_removes_nonexistent_paths() {
    let (_tmp, db) = in_memory_store().await;
    // A path that exists on disk, and one that does not.
    let real_dir = tempfile::tempdir().unwrap();
    let real_path = real_dir.path().to_str().unwrap();
    let fake_path = "/tmp/dispatch-test-nonexistent-path-99999";
    seed_repo_path(&db, real_path).await;
    seed_repo_path(&db, fake_path).await;

    let mut out = Vec::new();
    commands::prune_repo_paths(&db, &mut out).await.unwrap();
    let stdout = String::from_utf8(out).unwrap();
    assert!(
        stdout.contains(fake_path),
        "expected removed path in output, got: {stdout}"
    );
    assert!(
        stdout.contains("1 path(s) removed"),
        "expected removal count in output, got: {stdout}"
    );

    let listed = list(&db).await;
    assert!(
        listed.contains(real_path),
        "real path must remain after prune, got: {listed}"
    );
    assert!(
        !listed.contains(fake_path),
        "fake path must be removed after prune, got: {listed}"
    );
}

/// Two handles over ONE shared store, as two machines on one board are: the
/// first is this host (`"test-host"`), the second is named by `other`. Rows
/// saved through the returned caller carry whatever host the test names.
fn shared_store_with_caller() -> (
    tempfile::TempDir,
    Store,
    std::sync::Arc<dispatch_tui::sync::MemoryReducerCaller>,
) {
    use dispatch_tui::clock::{Clock, SystemClock};
    use dispatch_tui::sync::{MemoryReducerCaller, ReducerCaller, SettledIdentity, SharedRows};
    let dir = tempfile::tempdir().unwrap();
    let rows = std::sync::Arc::new(SharedRows::new());
    let clock: std::sync::Arc<dyn Clock> = std::sync::Arc::new(SystemClock);
    let memory = std::sync::Arc::new(
        MemoryReducerCaller::new(rows.clone(), clock.clone())
            .with_sender("test-user")
            .with_registered_host(dispatch_tui::store::MEMORY_HOST_ID, "test-user"),
    );
    let caller: std::sync::Arc<dyn ReducerCaller> = memory.clone();
    let identity = std::sync::Arc::new(SettledIdentity::default());
    identity.settle("test-user");
    let db = Store::new(
        rows,
        caller,
        identity,
        clock,
        dispatch_tui::store::MEMORY_HOST_ID.to_string(),
        dir.path(),
    );
    (dir, db, memory)
}

/// Save `path` as `host` did (`""` for a row saved before hosts were
/// recorded), with a verify command, seeded straight into the store so the
/// row's host is the test's choice.
async fn seed_repo_path_saved_by(
    _db: &Store,
    memory: &dispatch_tui::sync::MemoryReducerCaller,
    host: &str,
    path: &str,
) {
    memory.seed_repo_path(path, host, "", "cargo test");
}

// surface-provides.PruneRepoPathsViaCli — another host's path is not judged by
// this host's disk, and neither is its verify command lost.
#[tokio::test]
async fn prune_repo_paths_keeps_a_missing_path_another_host_saved() {
    let (_dir, db, memory) = shared_store_with_caller();
    let foreign = "/home/b/code/dispatch-test-only-on-host-b";
    seed_repo_path_saved_by(&db, &memory, "host-b", foreign).await;

    let mut out = Vec::new();
    commands::prune_repo_paths(&db, &mut out).await.unwrap();
    let stdout = String::from_utf8(out).unwrap();

    assert!(
        !stdout.contains("removed: "),
        "must not remove a row saved by another host, got: {stdout}"
    );
    assert!(
        stdout.contains("0 path(s) removed, 1 kept."),
        "kept counts the whole store, got: {stdout}"
    );
    assert!(
        dispatch_tui::store::RepoConfigRead::list_repo_paths(&db)
            .await
            .contains(&foreign.to_string()),
        "the other host's row, with its verify command, must survive"
    );
}

// K1 — an unowned row whose path is missing HERE says nothing about the host
// that will adopt it: prune leaves it alone, verify command included.
#[tokio::test]
async fn prune_repo_paths_keeps_an_unowned_row_whose_path_is_missing_here() {
    let (_dir, db, memory) = shared_store_with_caller();
    let legacy = "/dispatch-test-nonexistent-legacy-77777";
    seed_repo_path_saved_by(&db, &memory, "", legacy).await;

    let mut out = Vec::new();
    commands::prune_repo_paths(&db, &mut out).await.unwrap();
    let stdout = String::from_utf8(out).unwrap();

    assert!(!stdout.contains("removed: "), "got: {stdout}");
    assert!(
        stdout.contains("0 path(s) removed, 1 kept."),
        "got: {stdout}"
    );
    assert_eq!(
        dispatch_tui::store::RepoConfigRead::get_verify_command(&db, legacy)
            .await
            .unwrap()
            .as_deref(),
        Some("cargo test")
    );
}

// W2 — an unowned row whose path exists here is adopted: kept, stamped with
// this host, verify command intact.
#[tokio::test]
async fn prune_repo_paths_adopts_an_unowned_row_whose_path_exists_here() {
    let (dir, db, memory) = shared_store_with_caller();
    let legacy = dir.path().to_string_lossy().into_owned();
    seed_repo_path_saved_by(&db, &memory, "", &legacy).await;
    assert!(
        !dispatch_tui::store::RepoConfigRead::list_repo_paths_saved_by_this_host(&db)
            .await
            .contains(&legacy),
        "starts unowned"
    );

    let mut out = Vec::new();
    commands::prune_repo_paths(&db, &mut out).await.unwrap();
    let stdout = String::from_utf8(out).unwrap();

    assert!(
        stdout.contains(&format!("adopted: {legacy}")),
        "got: {stdout}"
    );
    assert!(
        stdout.contains("0 path(s) removed, 1 kept."),
        "got: {stdout}"
    );
    assert!(
        dispatch_tui::store::RepoConfigRead::list_repo_paths_saved_by_this_host(&db)
            .await
            .contains(&legacy),
        "adopted rows belong to this host"
    );
    assert_eq!(
        dispatch_tui::store::RepoConfigRead::get_verify_command(&db, &legacy)
            .await
            .unwrap()
            .as_deref(),
        Some("cargo test")
    );
}

// T1 — this host's own missing path goes, and its verify command with it.
#[tokio::test]
async fn prune_repo_paths_removes_this_hosts_missing_path_and_its_verify_command() {
    let (_dir, db, memory) = shared_store_with_caller();
    let mine = "/dispatch-test-nonexistent-mine-77777";
    let theirs = "/dispatch-test-nonexistent-theirs-77777";
    seed_repo_path_saved_by(&db, &memory, dispatch_tui::store::MEMORY_HOST_ID, mine).await;
    seed_repo_path_saved_by(&db, &memory, "host-b", theirs).await;

    let mut out = Vec::new();
    commands::prune_repo_paths(&db, &mut out).await.unwrap();
    let stdout = String::from_utf8(out).unwrap();

    assert!(
        stdout.contains(&format!("removed: {mine}")),
        "got: {stdout}"
    );
    assert!(
        stdout.contains("1 path(s) removed, 1 kept."),
        "got: {stdout}"
    );
    assert!(
        dispatch_tui::store::RepoConfigRead::get_verify_command(&db, mine)
            .await
            .unwrap()
            .is_none(),
        "this host's pruned row takes its verify command with it"
    );
    assert!(
        dispatch_tui::store::RepoConfigRead::list_repo_paths(&db)
            .await
            .contains(&theirs.to_string()),
        "the other host's row stays"
    );
}

// cli.allium: PruneRepoPathsViaCli — kept counts the paths still saved, so a
// path this host removed stays counted while another host's row of it remains.
#[tokio::test]
async fn prune_repo_paths_counts_a_path_another_host_still_saves_as_kept() {
    let (_dir, db, memory) = shared_store_with_caller();
    let shared = "/dispatch-test-nonexistent-shared-77777";
    seed_repo_path_saved_by(&db, &memory, dispatch_tui::store::MEMORY_HOST_ID, shared).await;
    seed_repo_path_saved_by(&db, &memory, "host-b", shared).await;

    let mut out = Vec::new();
    commands::prune_repo_paths(&db, &mut out).await.unwrap();
    let stdout = String::from_utf8(out).unwrap();

    assert!(
        stdout.contains(&format!("removed: {shared}")),
        "got: {stdout}"
    );
    assert!(
        stdout.contains("1 path(s) removed, 1 kept."),
        "the other host's row still saves the path; got: {stdout}"
    );
}

#[tokio::test]
async fn prune_repo_paths_empty_db_succeeds() {
    let (_tmp, db) = in_memory_store().await;
    let mut out = Vec::new();
    commands::prune_repo_paths(&db, &mut out).await.unwrap();
    let stdout = String::from_utf8(out).unwrap();
    assert!(
        stdout.contains("0 path(s) removed"),
        "expected zero removals for empty DB, got: {stdout}"
    );
}

// ---------------------------------------------------------------------------
// repo set-verify / clear-verify / list
// ---------------------------------------------------------------------------

/// `cli.allium: SetWrapUpDefaultViaCli` saves the path when needed, stores the
/// mode and `repo list` shows it.
#[tokio::test]
async fn dispatch_repo_set_wrap_up_stores_the_mode_and_lists_it() {
    let (_tmp, db) = in_memory_store().await;
    let mut out = Vec::new();
    commands::set_wrap_up(&db, None, "/r", WrapUpMode::Rebase, &mut out)
        .await
        .unwrap();
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "default wrap-up mode rebase set for /r\n"
    );
    assert_eq!(
        db.list_repo_wrap_up_defaults().await.get("/r").copied(),
        Some(WrapUpMode::Rebase)
    );
    assert_eq!(list(&db).await, "/r\twrap-up: rebase\n");

    commands::set_verify(&db, None, "/r", "cargo test", &mut Vec::new())
        .await
        .unwrap();
    assert_eq!(list(&db).await, "/r\tverify: cargo test\twrap-up: rebase\n");
}

/// `cli.allium: ClearWrapUpDefaultViaCli`.
#[tokio::test]
async fn dispatch_repo_clear_wrap_up_removes_the_mode() {
    let (_tmp, db) = in_memory_store().await;
    commands::set_wrap_up(&db, None, "/r", WrapUpMode::Pr, &mut Vec::new())
        .await
        .unwrap();
    let mut out = Vec::new();
    commands::clear_wrap_up(&db, None, "/r", &mut out)
        .await
        .unwrap();
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "default wrap-up mode cleared for /r\n"
    );
    assert_eq!(
        db.list_repo_wrap_up_defaults().await.get("/r").copied(),
        None
    );
    assert_eq!(list(&db).await, "/r\n");
}

/// A path this machine never saved is refused and nothing is written.
#[tokio::test]
async fn dispatch_repo_clear_wrap_up_refuses_a_path_this_host_never_saved() {
    let (_tmp, db) = in_memory_store().await;
    let err = commands::clear_wrap_up(&db, None, "/typo", &mut Vec::new())
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("this machine has not saved /typo"),
        "{err}"
    );
    assert!(db.list_repo_paths().await.is_empty());
}

#[tokio::test]
async fn dispatch_repo_set_verify_writes_command() {
    let (_tmp, db) = in_memory_store().await;
    commands::set_verify(&db, None, "/r", "cargo test", &mut Vec::new())
        .await
        .unwrap();

    let stdout = list(&db).await;
    assert!(stdout.contains("/r"), "path must appear in list");
    assert!(stdout.contains("cargo test"), "command must appear in list");
}

#[tokio::test]
async fn dispatch_repo_clear_verify_removes_command() {
    let (_tmp, db) = in_memory_store().await;
    commands::set_verify(&db, None, "/r", "cargo test", &mut Vec::new())
        .await
        .unwrap();
    commands::clear_verify(&db, None, "/r", &mut Vec::new())
        .await
        .unwrap();

    let stdout = list(&db).await;
    assert!(
        stdout.contains("/r"),
        "path row must still appear after clear"
    );
    assert!(!stdout.contains("cargo test"), "command must be cleared");
}

#[tokio::test]
async fn dispatch_repo_set_verify_rejects_newline() {
    let (_tmp, db) = in_memory_store().await;
    let err = commands::set_verify(&db, None, "/r", "a\nb", &mut Vec::new())
        .await
        .expect_err("expected failure for newline command");
    assert!(
        format!("{err:#}").to_lowercase().contains("single line"),
        "expected single-line error: {err:#}"
    );
}

// C2: a refused command must not leave a repo-path row behind.
#[tokio::test]
async fn dispatch_repo_set_verify_refused_command_writes_nothing() {
    let (_tmp, db) = in_memory_store().await;
    commands::set_verify(&db, None, "/typo", "a\nb", &mut Vec::new())
        .await
        .expect_err("newline command must be refused");
    commands::set_verify(&db, None, "/typo", "   ", &mut Vec::new())
        .await
        .expect_err("blank command must be refused");

    assert!(
        dispatch_tui::store::RepoConfigRead::list_repo_paths(&db)
            .await
            .is_empty(),
        "a refused set-verify must not create the path"
    );
}

// C3: set-verify on a path only another host saved must not take that row
// over: this host gets a row of its own and sets the command through it, and
// the other host keeps its row.
#[tokio::test]
async fn dispatch_repo_set_verify_keeps_the_host_of_an_existing_row() {
    let (_dir, db, memory) = shared_store_with_caller();
    let theirs = "/home/a/code/only-on-host-a";
    seed_repo_path_saved_by(&db, &memory, "host-a", theirs).await;

    commands::set_verify(&db, None, theirs, "make check", &mut Vec::new())
        .await
        .unwrap();

    assert!(
        dispatch_tui::store::RepoConfigRead::list_repo_paths_saved_by_this_host(&db)
            .await
            .contains(&theirs.to_string()),
        "this host must get its own row, or its feeds and verify reads cannot see the path"
    );
    assert_eq!(
        dispatch_tui::store::RepoConfigRead::get_verify_command(&db, theirs)
            .await
            .unwrap()
            .as_deref(),
        Some("make check")
    );
    assert_eq!(
        dispatch_tui::store::RepoConfigRead::list_repo_paths(&db)
            .await
            .iter()
            .filter(|p| p.as_str() == theirs)
            .count(),
        1,
        "the picker lists the path once though two hosts hold it"
    );
}

// cli.allium: ClearVerifyRefusesAPathThisHostNeverSaved.
#[tokio::test]
async fn dispatch_repo_clear_verify_refuses_an_unknown_path() {
    let (_tmp, db) = in_memory_store().await;
    let mut out = Vec::new();
    let err = commands::clear_verify(&db, None, "/unknown", &mut out)
        .await
        .expect_err("a path this machine never saved is refused");
    assert!(
        err.to_string()
            .contains("this machine has not saved /unknown"),
        "got: {err}"
    );
    assert!(out.is_empty(), "nothing is reported as cleared");
    assert!(dispatch_tui::store::RepoConfigRead::list_repo_paths(&db)
        .await
        .is_empty());
}

#[tokio::test]
async fn dispatch_repo_clear_verify_refuses_a_path_only_another_host_saved() {
    let (_dir, db, memory) = shared_store_with_caller();
    let theirs = "/dispatch-test-theirs-clear-77777";
    seed_repo_path_saved_by(&db, &memory, "host-b", theirs).await;

    let err = commands::clear_verify(&db, None, theirs, &mut Vec::new())
        .await
        .expect_err("another host's path is not this machine's to clear");
    assert!(
        err.to_string().contains("this machine has not saved"),
        "got: {err}"
    );
}

// C4: prune deletes on NotFound only; an unreadable path stays.
#[tokio::test]
async fn prune_repo_paths_keeps_a_path_it_cannot_inspect() {
    use std::os::unix::fs::PermissionsExt;
    let (_dir, db, memory) = shared_store_with_caller();
    let outer = tempfile::tempdir().unwrap();
    let locked = outer.path().join("locked");
    std::fs::create_dir(&locked).unwrap();
    let inside = locked.join("repo");
    std::fs::create_dir(&inside).unwrap();
    let inside = inside.to_string_lossy().into_owned();
    seed_repo_path_saved_by(&db, &memory, dispatch_tui::store::MEMORY_HOST_ID, &inside).await;
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::metadata(&inside).is_ok() {
        // Running as root: the lock does not bite, so there is nothing to test.
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        return;
    }

    let mut out = Vec::new();
    let result = commands::prune_repo_paths(&db, &mut out).await;
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    result.unwrap();

    assert!(
        dispatch_tui::store::RepoConfigRead::get_verify_command(&db, &inside)
            .await
            .unwrap()
            .is_some(),
        "an unreadable path is not a missing one"
    );
}

#[tokio::test]
async fn dispatch_repo_set_verify_expands_tilde_in_path() {
    let (_tmp, db) = in_memory_store().await;
    commands::set_verify(&db, Some("/h"), "~/r", "cargo test", &mut Vec::new())
        .await
        .unwrap();

    // list should show the expanded path, not the literal `~/r`
    let stdout = list(&db).await;
    let expanded = "/h/r";
    assert!(
        stdout.contains(expanded),
        "expected expanded path {expanded} in list output, got: {stdout}"
    );
    assert!(
        !stdout.contains("~/r"),
        "tilde path must NOT appear verbatim in list output, got: {stdout}"
    );
}

// ---------------------------------------------------------------------------
// doctor subcommand removed (self-diagnosis surface retired)
// ---------------------------------------------------------------------------

/// The `doctor` self-diagnosis surface was retired. Its only remediation worth
/// keeping — pointing git at `.githooks` — is now the documented one-liner
/// `git config core.hooksPath .githooks` in CLAUDE.md's "First-time setup".
#[test]
fn doctor_subcommand_removed() {
    let db = NamedTempFile::new().unwrap();
    let out = binary()
        .args(["--data-dir", db.path().to_str().unwrap(), "doctor"])
        .output()
        .unwrap();
    assert!(
        !out.status.success(),
        "doctor must no longer be a recognised subcommand, stdout: {}",
        String::from_utf8_lossy(&out.stdout)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("unrecognized subcommand") || stderr.contains("unexpected argument"),
        "expected clap to reject `doctor` as an unknown subcommand, stderr: {stderr}"
    );
}

// ---------------------------------------------------------------------------
// toggle-agent-tree-pane
// ---------------------------------------------------------------------------

#[tokio::test]
async fn toggle_agent_tree_pane_never_fails_without_a_real_tmux_session() {
    // This process has no real tmux session (or, if it happens to run inside
    // one, "task-999999999" doesn't name a real window in it either way).
    // The command must swallow the resulting tmux failure and exit 0 —
    // best-effort, matching the companion pane's decorative, non-critical
    // role everywhere else it's touched.
    let db = NamedTempFile::new().unwrap();
    let out = binary()
        .args([
            "--data-dir",
            db.path().to_str().unwrap(),
            "toggle-agent-tree-pane",
            "task-999999999",
        ])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

// ---------------------------------------------------------------------------
// statusline
// ---------------------------------------------------------------------------

const STATUS_PAYLOAD: &[u8] =
    br#"{"rate_limits":{"five_hour":{"used_percentage":5.0,"resets_at":9}}}"#;

/// Run the decorator the way Claude Code does — payload on stdin — and return
/// its output.
fn run_statusline(db: &Path, snapshot: &Path, chain: Option<&str>) -> std::process::Output {
    let mut command = binary();
    command.args([
        "--data-dir",
        db.to_str().unwrap(),
        "statusline",
        "--snapshot",
        snapshot.to_str().unwrap(),
    ]);
    if let Some(chain) = chain {
        command.args(["--chain", chain]);
    }
    let mut child = command
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(STATUS_PAYLOAD)
        .unwrap();
    child.wait_with_output().unwrap()
}

/// The decorator runs several times a second in every dispatch-spawned Claude
/// session, so any store work there would be pure waste. The module keeps no
/// `Store` import, but that is a source property; this asserts the observable
/// one — running the subcommand creates no data directory. See
/// docs/specs/observability.allium: StatusLineDecorator
/// (`@guarantee WritesNothingButTheSnapshot`).
#[test]
fn statusline_creates_no_data_directory() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    let snapshot = tmp.path().join("rate-limits.json");

    let out = run_statusline(&data_dir, &snapshot, None);

    assert!(out.status.success(), "the decorator must always exit 0");
    assert!(
        snapshot.exists(),
        "the snapshot must have been published, or this proves nothing about the data directory"
    );
    assert!(
        !data_dir.exists(),
        "the statusline subcommand must not create the data directory"
    );
}

/// The decorator does no async work, so it must start none of the machinery for
/// it — a multi-thread tokio runtime would spin up one worker per core plus the
/// reactor on every 300 ms debounce tick, in every session. See
/// docs/specs/dispatch.allium: StatusLineDecorator (`@guarantee
/// StartsNoAsyncRuntime`).
///
/// Observed rather than asserted from source: the chained command's parent *is*
/// the `dispatch` process, so `/proc/$PPID/task` is that process's live thread
/// count while the decorator waits on the chain. `run_bounded` accounts for at
/// most three threads there (the stdin writer plus the two output drains) on top
/// of `main`, hence the bound of 4 — an inequality, because the stdin writer may
/// already have finished. Add a background thread to `run_bounded` and this
/// bound needs revisiting.
#[test]
#[cfg(target_os = "linux")]
fn statusline_starts_no_worker_thread_pool() {
    let tmp = tempfile::tempdir().unwrap();
    let out = run_statusline(
        &tmp.path().join("data"),
        &tmp.path().join("rate-limits.json"),
        Some("ls /proc/$PPID/task | wc -l"),
    );

    assert!(out.status.success(), "the decorator must always exit 0");
    let printed = String::from_utf8_lossy(&out.stdout);
    let threads: usize = printed
        .trim()
        .parse()
        .unwrap_or_else(|e| panic!("expected a thread count, got {printed:?}: {e}"));
    assert!(
        threads <= 4,
        "statusline must run without a worker-thread pool, saw {threads} threads"
    );
}

// ---------------------------------------------------------------------------
// caller-headers
// ---------------------------------------------------------------------------

/// The `headersHelper` runs on every MCP session start and reconnect. Its whole
/// contract is one line of JSON on stdout and exit 0; these lock it at the
/// process level, where the unit tests on `resolve_headers_for_path` cannot see
/// it. See docs/specs/mcp-task-tools.allium (CreateTaskViaMcp guidance).
#[test]
fn caller_headers_emits_session_header_outside_a_worktree() {
    let tmp = tempfile::tempdir().unwrap();
    let out = binary()
        .arg("caller-headers")
        .current_dir(tmp.path())
        .output()
        .unwrap();
    assert!(out.status.success(), "caller-headers must exit 0");
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["X-Caller-Kind"], "session");
}

/// The helper has one answer. Standing inside a worktree — the shape it used to
/// read a task identity out of — changes nothing, because Claude Code never runs
/// it there: a user-global helper runs from Claude Code's own configuration
/// directory. A dispatched agent's identity comes from its launch instead.
#[test]
fn caller_headers_emits_session_even_inside_a_worktree() {
    let tmp = tempfile::tempdir().unwrap();
    let wt = tmp.path().join(".worktrees").join("3840-some-slug");
    std::fs::create_dir_all(&wt).unwrap();
    let out = binary()
        .arg("caller-headers")
        .current_dir(&wt)
        .output()
        .unwrap();
    assert!(out.status.success(), "caller-headers must exit 0");
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["X-Caller-Kind"], "session");
    assert!(
        v.get("X-Caller-Task-Id").is_none(),
        "the helper must never claim a task identity: {v}"
    );
}

/// startup.allium: AbortWhenTheStoreIsNotTheOneThisInstallUses — the flag
/// that accepts a store switch is part of the launch command (surface
/// BoardLaunchCommand), documented where the operator will look for it.
#[test]
fn tui_accepts_the_store_switch_flag() {
    let out = binary().args(["tui", "--help"]).output().unwrap();
    assert!(out.status.success());
    let help = String::from_utf8_lossy(&out.stdout);
    assert!(
        help.contains("--accept-store-switch"),
        "`dispatch tui --help` must offer --accept-store-switch:\n{help}"
    );
}

/// The data directory is named with `--data-dir`; the old `--db` (which named a
/// database file nothing opened) is gone (`storage.allium: DataDirectory`).
#[test]
fn the_old_db_option_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let out = binary()
        .args(["--db", dir.path().to_str().unwrap(), "repo", "list"])
        .output()
        .unwrap();

    assert!(!out.status.success(), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("--db"),
        "clap names the unknown argument: {out:?}"
    );
}

/// startup.allium: `AnUnavailableHomeDirectoryIsAFailureNotAPath`. A board
/// launch with no usable home directory stops on the operator's terminal
/// before it enters tmux or writes anything; in particular the default data
/// directory, which would otherwise land under the working directory, is never
/// created. The explicit store keeps the launch off the managed-store check.
#[test]
fn a_board_launch_without_a_home_directory_stops_before_writing() {
    let cwd = tempfile::tempdir().unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_dispatch"))
        .current_dir(cwd.path())
        .env("HOME", "")
        .env_remove("XDG_DATA_HOME")
        .env_remove("TMUX")
        // Should the check ever regress, tmux gets a private socket directory
        // rather than the operator's server.
        .env("TMUX_TMPDIR", cwd.path())
        .env_remove("DISPATCH_SPACETIME_SERVER")
        .args(["--spacetime-server", "http://127.0.0.1:9", "tui"])
        .output()
        .unwrap();

    assert!(!out.status.success(), "the launch must stop");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("HOME"),
        "the error names the cause: {stderr}"
    );
    assert!(
        !cwd.path().join(".local").exists(),
        "no data directory may be created under the working directory"
    );
}

/// Run `args` with no usable home directory, in an empty working directory.
fn without_a_home_directory(cwd: &Path, args: &[&str]) -> std::process::Output {
    binary()
        .current_dir(cwd)
        .env("HOME", "")
        .env_remove("XDG_DATA_HOME")
        .env_remove("DISPATCH_DATA_DIR")
        .env_remove("DISPATCH_SPACETIME_SERVER")
        .args(args)
        .output()
        .unwrap()
}

/// startup.allium: `AnUnavailableHomeDirectoryIsAFailureNotAPath`. A command
/// that needs the default data directory fails naming the home directory and
/// writes nothing under the working directory.
#[test]
fn a_command_needing_the_data_directory_fails_without_a_home_directory() {
    for args in [
        &["repo", "list"][..],
        &["prune-repo-paths"][..],
        &["store", "import", "--from", "/nonexistent"][..],
    ] {
        let cwd = tempfile::tempdir().unwrap();
        let out = without_a_home_directory(cwd.path(), args);
        assert!(!out.status.success(), "{args:?} must fail");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("HOME"),
            "{args:?} names the cause: {stderr}"
        );
        assert!(
            std::fs::read_dir(cwd.path()).unwrap().next().is_none(),
            "{args:?} must write nothing under the working directory"
        );
    }
}

/// startup.allium: the decorator resolves no data directory, so with no usable
/// home directory it still publishes where it was told and exits 0
/// (observability.allium: AlwaysSucceeds).
#[test]
fn statusline_still_succeeds_without_a_home_directory() {
    let cwd = tempfile::tempdir().unwrap();
    let snapshot = cwd.path().join("elsewhere").join("rate-limits.json");
    std::fs::create_dir(snapshot.parent().unwrap()).unwrap();
    let mut child = binary()
        .current_dir(cwd.path())
        .env("HOME", "")
        .env_remove("XDG_DATA_HOME")
        .env_remove("DISPATCH_DATA_DIR")
        .args(["statusline", "--snapshot", snapshot.to_str().unwrap()])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(STATUS_PAYLOAD)
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    assert!(snapshot.exists());
    assert!(!cwd.path().join(".local").exists());
}

/// A hook never reads the data directory, so it parses and runs with no usable
/// home directory; here it fails only to reach a board, never over the home.
#[test]
fn a_hook_does_not_need_a_home_directory() {
    let cwd = tempfile::tempdir().unwrap();
    let out = without_a_home_directory(cwd.path(), &["hook", "1", "stop", "--port", "1"]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stderr.contains("HOME"), "{stderr}");
    assert!(std::fs::read_dir(cwd.path()).unwrap().next().is_none());
}

/// `cli.allium: SetLearningReflectionViaCli`. It also repairs a value the
/// settings store cannot read back.
#[tokio::test]
async fn dispatch_learning_reflection_writes_a_readable_flag_over_a_broken_one() {
    use dispatch_tui::store::SettingsStore;
    let (_tmp, db) = in_memory_store().await;
    db.set_setting_string(dispatch_tui::models::LEARNING_REFLECTION_KEY, "true")
        .await
        .unwrap();
    assert!(db
        .get_setting_bool("learning_reflection_enabled")
        .await
        .is_err());

    let mut out = Vec::new();
    commands::set_learning_reflection(&db, false, &mut out)
        .await
        .unwrap();
    assert_eq!(String::from_utf8(out).unwrap(), "learning reflection off\n");
    assert_eq!(
        db.get_setting_bool("learning_reflection_enabled")
            .await
            .unwrap(),
        Some(false)
    );

    let mut out = Vec::new();
    commands::set_learning_reflection(&db, true, &mut out)
        .await
        .unwrap();
    assert_eq!(String::from_utf8(out).unwrap(), "learning reflection on\n");
}
