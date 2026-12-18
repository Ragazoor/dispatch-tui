#![expect(
    clippy::disallowed_methods,
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a hung child or a failed step fails the run, not a board"
)]
//! Integration tests for the `hook-*` subcommands and the PR gate, after they
//! stopped opening the database.
//!
//! Every hook now delivers to the running board's HTTP server (see
//! `HookDelivery` in `docs/specs/agent-health.allium`). These tests therefore
//! stand a real board up on a free port, point a real `dispatch` process at it
//! with `--port`, and assert the state the board wrote — the same state the
//! hook used to write itself.

mod common;

use std::path::Path;

use tokio::process::Command;

use common::{dead_port, repo_file, seed_running_task, seed_task, spawn_board, Board};
use dispatch_tui::mcp::BackgroundWrite;
use dispatch_tui::models::{SubStatus, TaskStatus};
use dispatch_tui::store::{TaskCrud, TaskPatch};

/// Run `dispatch <args…> --port <port>`. Returns the exit status and stderr.
async fn run(port: u16, args: &[&str]) -> (std::process::Output, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_dispatch"))
        .args(args)
        .args(["--port", &port.to_string()])
        .output()
        .await
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    (out, stderr)
}

/// [`run`], reduced to what the observer hooks assert: success and stderr.
async fn run_hook(port: u16, args: &[&str]) -> (bool, String) {
    let (out, stderr) = run(port, args).await;
    (out.status.success(), stderr)
}

/// [`run`], reduced to what the gate asserts: the exit code (2 blocks) and
/// lowercased stderr, which is where the reminder goes.
async fn run_pr_gate(port: u16, id: &str) -> (Option<i32>, String) {
    let (out, stderr) = run(port, &["pr-gate", id]).await;
    (out.status.code(), stderr.to_lowercase())
}

/// Seed a running task on `board` and return its id as the string the CLI
/// takes.
async fn seed(board: &Board, title: &str) -> (dispatch_tui::models::TaskId, String) {
    let id = seed_running_task(&board.db, title, SubStatus::Active).await;
    (id, id.to_string())
}

// ---------------------------------------------------------------------------
// 1. Each hook kind posts to the board and mutates the state it used to
// ---------------------------------------------------------------------------

#[tokio::test]
async fn malformed_hook_time_is_rejected_before_delivery() {
    for value in ["invalid", "9223372036854775807"] {
        let out = Command::new(env!("CARGO_BIN_EXE_dispatch"))
            .args([
                "hook",
                "0194ed5b-f38a-71a7-93fe-7d246f201bae",
                "pre_tool_use",
                "--port",
                "0",
            ])
            .env("DISPATCH_HOOK_TIME_MS", value)
            .output()
            .await
            .unwrap();
        assert!(!out.status.success());
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("DISPATCH_HOOK_TIME_MS"),
            "{out:?}"
        );
    }
}

#[tokio::test]
async fn hook_activity_uses_occurrence_time_across_requests() {
    let board = spawn_board().await;
    let (id, task) = seed(&board, "interrupted").await;
    let launch = board
        .task(id)
        .await
        .last_pre_tool_use_at
        .unwrap()
        .timestamp_millis();
    // The later tool use clears the interrupt even when delivered first.
    for (millis, kind, expected) in [
        (100, "notification", SubStatus::NeedsInput),
        (99, "pre_tool_use", SubStatus::NeedsInput),
        (100, "pre_tool_use", SubStatus::NeedsInput),
        (101, "pre_tool_use", SubStatus::Active),
        (100, "notification", SubStatus::Active),
        (99, "pre_tool_use", SubStatus::Active),
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_dispatch"))
            .args([
                "hook",
                &task,
                kind,
                "--kind",
                "interrupt",
                "--port",
                &board.port.to_string(),
            ])
            .env("DISPATCH_HOOK_TIME_MS", (launch + millis).to_string())
            .output()
            .await
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        assert_eq!(
            board.task(id).await.sub_status,
            expected,
            "{kind} at {millis}"
        );
    }
    assert_eq!(
        board
            .task(id)
            .await
            .last_pre_tool_use_at
            .unwrap()
            .timestamp_millis(),
        launch + 101
    );
}

#[tokio::test]
async fn only_the_current_session_gets_an_applied_receipt_in_review() {
    let board = spawn_board().await;
    let (id, task) = seed(&board, "busy in review").await;
    let window = dispatch_tui::models::TmuxWindow::legacy_for_task(id);
    board
        .db
        .patch_task(
            id,
            &TaskPatch::new().tmux_window(Some(&window)),
            &dispatch_tui::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
    let session = board
        .task(id)
        .await
        .dispatch_session_id
        .unwrap()
        .to_string();
    assert!(run_hook(board.port, &["hook", &task, "stop"]).await.0);
    for address in ["0194ed5b-f38a-71a7-93fe-7d246f201bae", &session] {
        let out = Command::new(env!("CARGO_BIN_EXE_dispatch"))
            .args([
                "hook",
                &task,
                "session_busy",
                "--port",
                &board.port.to_string(),
            ])
            .env("DISPATCH_SESSION_ID", address)
            .output()
            .await
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        assert_eq!(out.stdout == b"applied\n", address == session, "{out:?}");
        assert_eq!(board.task(id).await.session_busy, address == session);
        assert_eq!(board.task(id).await.status, TaskStatus::Review);
    }
}

#[tokio::test]
async fn hook_pre_tool_use_stamps_activity_through_the_board() {
    let board = spawn_board().await;
    let id = seed_running_task(&board.db, "PreToolUse", SubStatus::Active).await;

    let (ok, stderr) = run_hook(board.port, &["hook", &id.to_string(), "pre_tool_use"]).await;
    assert!(ok, "stderr: {stderr}");

    let task = board.task(id).await;
    assert!(
        task.last_pre_tool_use_at.is_some(),
        "the board must have stamped last_pre_tool_use_at"
    );
}

#[tokio::test]
async fn hook_notification_sets_needs_input_through_the_board() {
    let board = spawn_board().await;
    let id = seed_running_task(&board.db, "Notification", SubStatus::Active).await;

    let (ok, stderr) = run_hook(board.port, &["hook", &id.to_string(), "notification"]).await;
    assert!(ok, "stderr: {stderr}");

    let task = board.task(id).await;
    assert_eq!(task.sub_status, SubStatus::NeedsInput);
    assert!(task.last_notification_at.is_some());
}

#[tokio::test]
async fn hook_notification_kind_reaches_the_board() {
    let board = spawn_board().await;
    let id = seed_running_task(&board.db, "Notification kind", SubStatus::Active).await;

    // `auth_success` is the one subtype that is a deliberate no-op, so it
    // proves the subtype travelled: a dropped `--kind` would raise instead.
    let (ok, stderr) = run_hook(
        board.port,
        &[
            "hook",
            &id.to_string(),
            "notification",
            "--kind",
            "auth_success",
        ],
    )
    .await;
    assert!(ok, "stderr: {stderr}");

    let task = board.task(id).await;
    assert_eq!(
        task.sub_status,
        SubStatus::Active,
        "auth_success must not raise needs_input"
    );
}

#[tokio::test]
async fn hook_stop_defers_or_flips_through_the_board() {
    let board = spawn_board().await;
    let id = seed_running_task(&board.db, "Stop", SubStatus::Active).await;

    let (ok, stderr) = run_hook(board.port, &["hook", &id.to_string(), "stop"]).await;
    assert!(ok, "stderr: {stderr}");

    let task = board.task(id).await;
    assert_eq!(
        task.status,
        TaskStatus::Review,
        "a Stop with no live subagent flips straight to review"
    );
}

#[tokio::test]
async fn hook_user_prompt_submit_returns_to_running_through_the_board() {
    let board = spawn_board().await;
    let id = seed_task(&board.db, "UserPromptSubmit").await;
    let conn = board.db.clone();
    conn.patch_task(
        id,
        &TaskPatch::new().status(TaskStatus::Review),
        &dispatch_tui::models::ChangeActor::Operator,
    )
    .await
    .unwrap();
    drop(conn);

    let (ok, stderr) = run_hook(board.port, &["hook", &id.to_string(), "user_prompt_submit"]).await;
    assert!(ok, "stderr: {stderr}");

    let task = board.task(id).await;
    assert_eq!(task.status, TaskStatus::Running);
}

#[tokio::test]
async fn hook_subagent_start_then_stop_round_trips_through_the_board() {
    let board = spawn_board().await;
    let id = seed_running_task(&board.db, "Subagent", SubStatus::Active).await;
    let task_id = id.to_string();

    let (ok, stderr) = run_hook(
        board.port,
        &[
            "hook-subagent",
            &task_id,
            "start",
            "--agent-id",
            "a1",
            "--session-id",
            "s1",
        ],
    )
    .await;
    assert!(ok, "stderr: {stderr}");
    assert_eq!(board.task(id).await.live_subagents, 1);

    let (ok, stderr) = run_hook(
        board.port,
        &[
            "hook-subagent",
            &task_id,
            "stop",
            "--agent-id",
            "a1",
            "--session-id",
            "s1",
        ],
    )
    .await;
    assert!(ok, "stderr: {stderr}");
    assert_eq!(board.task(id).await.live_subagents, 0);
}

#[tokio::test]
async fn hook_subagent_clear_voids_a_pending_stop_through_the_board() {
    let board = spawn_board().await;
    let id = seed_running_task(&board.db, "Subagent clear", SubStatus::Active).await;
    let task_id = id.to_string();

    for args in [
        vec![
            "hook-subagent",
            &task_id,
            "start",
            "--agent-id",
            "a1",
            "--session-id",
            "s1",
        ],
        vec!["hook", &task_id, "stop"],
    ] {
        let (ok, stderr) = run_hook(board.port, &args).await;
        assert!(ok, "stderr: {stderr}");
    }
    let task = board.task(id).await;
    assert!(task.stop_pending, "precondition: the Stop must be deferred");

    let (ok, stderr) = run_hook(board.port, &["hook-subagent", &task_id, "clear"]).await;
    assert!(ok, "stderr: {stderr}");

    let task = board.task(id).await;
    assert_eq!(task.status, TaskStatus::Running);
    assert!(!task.stop_pending);
    assert_eq!(task.live_subagents, 0);
}

#[tokio::test]
async fn hook_peer_message_stamps_sender_and_target_through_the_board() {
    let board = spawn_board().await;
    let sender = seed_running_task(&board.db, "Sender", SubStatus::Active).await;
    let target = seed_running_task(&board.db, "Target", SubStatus::Active).await;

    let (ok, stderr) = run_hook(
        board.port,
        &[
            "hook-peer-message",
            &sender.to_string(),
            "--target",
            &format!("task-{}", target),
            "--body",
            "ping",
        ],
    )
    .await;
    assert!(ok, "stderr: {stderr}");

    assert!(board.task(sender).await.last_peer_message_sent_at.is_some());
    assert!(board
        .task(target)
        .await
        .last_peer_message_received_at
        .is_some());
}

/// The `SendMessage` trajectory entry is the only audit record a native
/// peer message gets. It used to be written by the hook process, into the
/// data dir beside the database; it is now written by the board, into the
/// board's own data dir. The hook process has no data dir any more.
#[tokio::test]
async fn hook_peer_message_trajectory_is_written_by_the_board() {
    let board = spawn_board().await;
    let sender = seed_running_task(&board.db, "Sender", SubStatus::Active).await;

    let (ok, stderr) = run_hook(
        board.port,
        &[
            "hook-peer-message",
            &sender.to_string(),
            "--target",
            "task-999999",
            "--body",
            "ping",
        ],
    )
    .await;
    assert!(ok, "stderr: {stderr}");

    // The append is detached from the response, so wait on the board's own
    // completion signal rather than the clock.
    board.await_bg_write(BackgroundWrite::Trajectory).await;

    let path = board
        .dir
        .path()
        .join(dispatch_tui::mcp::trajectory::TRAJECTORIES_SUBDIR)
        .join(format!("{}.jsonl", sender));
    let body = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("expected {} to exist: {e}", path.display()));
    assert!(body.contains("SendMessage"), "got: {body}");
}

// ---------------------------------------------------------------------------
// 2. No board: the event is dropped, loudly, and nothing is written
// ---------------------------------------------------------------------------

/// Every observer hook fails when no board answers, and the event is gone:
/// nothing reaches the database by any other route. The board here exists
/// only so there is a real row the dropped event could have touched.
#[tokio::test]
async fn every_hook_kind_fails_when_the_board_is_down_and_writes_nothing() {
    let board = spawn_board().await;
    let (id, task_id) = seed(&board, "No board").await;
    // The agent's claim stamped its activity; a dropped hook must not move it.
    let before = board.task(id).await.last_pre_tool_use_at;
    let dead = dead_port().await;

    for args in [
        vec!["hook", &task_id, "pre_tool_use"],
        vec!["hook", &task_id, "stop"],
        vec![
            "hook-subagent",
            &task_id,
            "start",
            "--agent-id",
            "a1",
            "--session-id",
            "s1",
        ],
        vec!["hook-subagent", &task_id, "clear"],
        vec![
            "hook-peer-message",
            &task_id,
            "--target",
            "task-1",
            "--body",
            "x",
        ],
    ] {
        let (ok, stderr) = run_hook(dead, &args).await;
        assert!(!ok, "{args:?} must fail with no board, stderr: {stderr}");
        assert!(
            stderr.to_lowercase().contains("board"),
            "{args:?} must name the board, got stderr: {stderr}"
        );
    }

    let task = board.task(id).await;
    assert_eq!(
        task.last_pre_tool_use_at, before,
        "a dropped event must not reach the database by any other route"
    );
    assert_eq!(task.live_subagents, 0);
}

// ---------------------------------------------------------------------------
// 2b. A missing task stays a silent skip
// ---------------------------------------------------------------------------

#[tokio::test]
async fn hook_unknown_task_is_a_silent_skip() {
    let board = spawn_board().await;

    for kind in ["notification", "stop", "user_prompt_submit"] {
        let (ok, stderr) = run_hook(
            board.port,
            &["hook", "0194ed5b-f38a-71a7-93fe-7d246f200002", kind],
        )
        .await;
        assert!(
            ok,
            "{kind} must exit 0 for a missing task, stderr: {stderr}"
        );
        assert!(
            !stderr.contains("not found"),
            "{kind} must skip silently, got stderr: {stderr}"
        );
    }
}

/// The events whose handler must first confirm the row exists report that it
/// is gone, and still exit 0. Both halves matter: the report is the
/// deliberate outcome, and the zero exit is the contract
/// `MissingTaskSucceeds` holds.
#[tokio::test]
async fn hook_unknown_task_is_named_by_the_events_that_read_the_row_first() {
    let board = spawn_board().await;

    for args in [
        vec![
            "hook",
            "0194ed5b-f38a-71a7-93fe-7d246f200002",
            "pre_tool_use",
        ],
        vec![
            "hook-subagent",
            "0194ed5b-f38a-71a7-93fe-7d246f200002",
            "start",
            "--agent-id",
            "a1",
            "--session-id",
            "s1",
        ],
        vec![
            "hook-subagent",
            "0194ed5b-f38a-71a7-93fe-7d246f200002",
            "clear",
        ],
        vec![
            "hook-peer-message",
            "0194ed5b-f38a-71a7-93fe-7d246f200002",
            "--target",
            "task-1",
            "--body",
            "x",
        ],
    ] {
        let (ok, stderr) = run_hook(board.port, &args).await;
        assert!(ok, "{args:?} must exit 0, stderr: {stderr}");
        assert!(
            stderr.contains("not found"),
            "{args:?} must name the missing task, got stderr: {stderr}"
        );
    }
}

/// An event carrying no identifiers is dropped before any delivery is
/// attempted, so it neither reaches the board nor fails when none is running.
#[tokio::test]
async fn hook_subagent_missing_agent_id_is_a_noop_even_with_no_board() {
    let dead = dead_port().await;
    let (ok, stderr) = run_hook(
        dead,
        &[
            "hook-subagent",
            "0194ed5b-f38a-71a7-93fe-7d246f200001",
            "start",
        ],
    )
    .await;
    assert!(
        ok,
        "an information-free event must not attempt delivery, stderr: {stderr}"
    );
}

/// An unparseable hook kind is rejected by the hook process itself, before
/// any delivery — so it fails the same way whether or not a board is up.
#[tokio::test]
async fn hook_unknown_kind_fails_before_delivery() {
    let dead = dead_port().await;
    let (ok, _) = run_hook(
        dead,
        &["hook", "0194ed5b-f38a-71a7-93fe-7d246f200001", "bogus"],
    )
    .await;
    assert!(!ok);
}

// ---------------------------------------------------------------------------
// 2c. The PR gate — the one hook that answers the tool call
// ---------------------------------------------------------------------------

/// Seed a task and take the gate's one-shot reminder, which only the first
/// call produces. Returns the task id alongside it, for the tests that go on
/// to make a second attempt.
async fn pr_gate_first_reminder(board: &Board) -> (String, String) {
    let id = seed_task(&board.db, "gate me").await.to_string();
    let (code, stderr) = run_pr_gate(board.port, &id).await;
    assert_eq!(code, Some(2), "first call must block, got: {stderr}");
    (id, stderr)
}

#[tokio::test]
async fn pr_gate_blocks_first_then_allows_through_the_board() {
    let board = spawn_board().await;
    let (id, stderr) = pr_gate_first_reminder(&board).await;
    assert!(
        stderr.contains("pull-request"),
        "expected the reminder, got: {stderr}"
    );

    let (code, stderr) = run_pr_gate(board.port, &id).await;
    assert_eq!(code, Some(0), "second call must allow, got: {stderr}");
}

#[tokio::test]
async fn pr_gate_missing_task_allows_through_the_board() {
    let board = spawn_board().await;
    let (code, stderr) = run_pr_gate(board.port, "0194ed5b-f38a-71a7-93fe-7d246f200003").await;
    assert_eq!(code, Some(0), "got: {stderr}");
}

/// The gate is a reminder, not enforcement, so a board it cannot reach must
/// not stand between the agent and its PR. It fails **open**: it reports the
/// unreachable board and exits non-zero with a code that is not 2, which
/// Claude Code shows without blocking the tool call. This is the one place
/// the hook family's "drop it and fail" rule has to choose a side, and the
/// side it chooses is letting the work through.
#[tokio::test]
async fn pr_gate_with_no_board_fails_open() {
    let dead = dead_port().await;
    let (code, stderr) = run_pr_gate(dead, "0194ed5b-f38a-71a7-93fe-7d246f200001").await;
    assert_ne!(code, Some(2), "a missing board must never block a PR");
    assert_ne!(code, Some(0), "it must still report, got: {stderr}");
    assert!(
        stderr.contains("board"),
        "the failure must name the board, got: {stderr}"
    );
}

/// See `PrLearningsGate` in `docs/specs/pr-workflow.allium`: the reminder
/// sends the agent to the native pull-request skill in each harness.
// obligation: rule-success.PrLearningsGate
#[tokio::test]
async fn pr_gate_reminder_names_the_pull_request_skill_in_both_harnesses() {
    let board = spawn_board().await;
    let (_, stderr) = pr_gate_first_reminder(&board).await;
    assert!(
        stderr.contains("/dispatch:pull-request"),
        "reminder must name the plugin skill, got: {stderr}"
    );
    assert!(
        stderr.contains("$dispatch:pull-request") && !stderr.contains("skill://"),
        "reminder must name the native Codex skill, got: {stderr}"
    );
    let skill = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("plugin/skills/pull-request/SKILL.md");
    assert!(skill.is_file(), "the skill the reminder names must exist");
}

/// See `PrLearningsGate` in `docs/specs/pr-workflow.allium` for why the gate
/// no longer sends the agent to the knowledge base.
#[tokio::test]
async fn pr_gate_reminder_does_not_send_the_agent_to_the_knowledge_base() {
    let board = spawn_board().await;
    let (_, stderr) = pr_gate_first_reminder(&board).await;
    assert!(
        !stderr.contains("learning_search"),
        "reminder must not ask for a knowledge-base search, got: {stderr}"
    );
}

/// An agent that already wrote the PR with the skill (the /wrap-up pr path
/// loads it first) is told it can just run the command again.
#[tokio::test]
async fn pr_gate_reminder_lets_an_agent_that_applied_the_skill_rerun() {
    let board = spawn_board().await;
    let (_, stderr) = pr_gate_first_reminder(&board).await;
    assert!(
        stderr.contains("title and body"),
        "reminder must name the PR title and body, got: {stderr}"
    );
    assert!(
        stderr.contains("already"),
        "reminder must say what an agent that already applied the skill does, got: {stderr}"
    );
}

// ---------------------------------------------------------------------------
// 2d. An undelivered peer message tells the sender how to wake the target
// (agent-health.allium: UndeliveredPeerMessage)
// ---------------------------------------------------------------------------

/// `dispatch hook-peer-message … --undelivered`: exit status and the
/// `additionalContext` it printed for Claude Code, if any.
async fn run_undelivered(port: u16, sender: &str, target: &str) -> (bool, Option<String>, String) {
    let (out, stderr) = run(
        port,
        &[
            "hook-peer-message",
            sender,
            "--target",
            target,
            "--body",
            "ping",
            "--undelivered",
        ],
    )
    .await;
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let context = (!stdout.trim().is_empty()).then(|| {
        let v: serde_json::Value = serde_json::from_str(&stdout)
            .unwrap_or_else(|e| panic!("stdout must be hook JSON ({e}): {stdout}"));
        assert_eq!(v["hookSpecificOutput"]["hookEventName"], "PostToolUse");
        v["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap_or_else(|| panic!("no additionalContext in {stdout}"))
            .to_string()
    });
    (out.status.success(), context, stderr)
}

/// A running task with a worktree on disk and no window: a paused agent.
async fn seed_detached(
    board: &Board,
    title: &str,
) -> (dispatch_tui::models::TaskId, tempfile::TempDir) {
    let id = seed_running_task(&board.db, title, SubStatus::Stale).await;
    let dir = tempfile::tempdir().unwrap();
    let worktree = dir.path().to_str().unwrap().to_string();
    board
        .db
        .patch_task(
            id,
            &TaskPatch::new().worktree(Some(&worktree)).tmux_window(None),
            &dispatch_tui::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
    (id, dir)
}

/// [`seed_detached`], with the board still holding the task's window open.
async fn seed_attached(
    board: &Board,
    title: &str,
) -> (
    dispatch_tui::models::TaskId,
    dispatch_tui::models::TmuxWindow,
    tempfile::TempDir,
) {
    let (id, dir) = seed_detached(board, title).await;
    let window = dispatch_tui::models::TmuxWindow::legacy_for_task(id);
    board
        .db
        .patch_task(
            id,
            &TaskPatch::new().tmux_window(Some(&window)),
            &dispatch_tui::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
    (id, window, dir)
}

async fn current_agent_name(board: &Board, id: dispatch_tui::models::TaskId) -> String {
    use dispatch_tui::store::AgentRead;
    board
        .db
        .list_agents()
        .await
        .into_iter()
        .find(|a| a.task_id == id && a.is_current())
        .expect("the seeded task has a current agent")
        .name
}

#[tokio::test]
async fn undelivered_message_to_a_paused_agent_tells_the_sender_to_resume_it() {
    let board = spawn_board().await;
    let (sender, sender_arg) = seed(&board, "Sender").await;
    let (target, _dir) = seed_detached(&board, "Target").await;
    let name = current_agent_name(&board, target).await;

    let (ok, context, stderr) = run_undelivered(board.port, &sender_arg, &name).await;
    assert!(ok, "stderr: {stderr}");
    let context = context.expect("a paused target must produce a hint");
    assert!(
        context.contains(&format!("task_resume(task_id: {}", target)),
        "the hint must give the exact call, got: {context}"
    );
    assert!(context.contains(&name), "got: {context}");
    assert!(context.contains("not running"), "got: {context}");
    // The task is named by id, display name and title.
    assert!(
        context.contains(&format!("Task {} ({name}, \"Target\")", target)),
        "got: {context}"
    );

    assert!(board.task(sender).await.last_peer_message_sent_at.is_some());
    assert!(
        board
            .task(target)
            .await
            .last_peer_message_received_at
            .is_none(),
        "a message nobody received must not flash the target as receiving one"
    );
}

/// An ended agent's name resolves to its task; a resume wakes the task's
/// current agent, and the hint says which.
#[tokio::test]
async fn undelivered_message_to_an_ended_agent_names_the_current_one() {
    let board = spawn_board().await;
    let (_sender, sender_arg) = seed(&board, "Sender").await;
    let (target, _dir) = seed_detached(&board, "Target").await;
    let ended = current_agent_name(&board, target).await;
    board.db.give_agent(target);
    let current = current_agent_name(&board, target).await;
    assert_ne!(ended, current, "precondition: a second agent took over");

    let (ok, context, stderr) = run_undelivered(board.port, &sender_arg, &ended).await;
    assert!(ok, "stderr: {stderr}");
    let context = context.expect("a paused target must produce a hint");
    assert!(
        context.contains(&format!("task_resume(task_id: {}", target)),
        "got: {context}"
    );
    assert!(
        context.contains(&format!("{ended} is no longer")) && context.contains(&current),
        "the hint must say the current agent gets the message, got: {context}"
    );
}

#[tokio::test]
async fn undelivered_message_by_task_window_name_resolves_the_same_task() {
    let board = spawn_board().await;
    let (_sender, sender_arg) = seed(&board, "Sender").await;
    let (target, _dir) = seed_detached(&board, "Target").await;

    let (ok, context, stderr) =
        run_undelivered(board.port, &sender_arg, &format!("task-{}", target)).await;
    assert!(ok, "stderr: {stderr}");
    let context = context.expect("a paused target must produce a hint");
    assert!(
        context.contains(&format!("task_resume(task_id: {}", target)),
        "got: {context}"
    );
}

#[tokio::test]
async fn undelivered_message_to_a_task_that_never_ran_says_why_and_suggests_no_dispatch() {
    let board = spawn_board().await;
    let (_sender, sender_arg) = seed(&board, "Sender").await;
    let target = seed_task(&board.db, "Backlog target").await;
    board.db.give_agent(target);
    let name = current_agent_name(&board, target).await;

    let (ok, context, stderr) = run_undelivered(board.port, &sender_arg, &name).await;
    assert!(ok, "stderr: {stderr}");
    let context = context.expect("a known but unresumable target must produce a reason");
    assert!(context.contains("cannot be resumed"), "got: {context}");
    assert!(!context.contains("task_resume("), "got: {context}");
    assert!(
        !context.contains("task_dispatch"),
        "starting a fresh agent is the operator's call, got: {context}"
    );
}

#[tokio::test]
async fn undelivered_message_to_a_task_whose_worktree_is_gone_says_so() {
    let board = spawn_board().await;
    let (_sender, sender_arg) = seed(&board, "Sender").await;
    let (target, dir) = seed_detached(&board, "Target").await;
    drop(dir);

    let (ok, context, stderr) =
        run_undelivered(board.port, &sender_arg, &format!("task-{}", target)).await;
    assert!(ok, "stderr: {stderr}");
    let context = context.expect("a known but unresumable target must produce a reason");
    assert!(context.contains("no longer on disk"), "got: {context}");
    assert!(!context.contains("task_resume("), "got: {context}");
}

/// The board still holds the window, yet the send failed: the session in it
/// has exited or does not answer. task_resume would refuse it as attached.
#[tokio::test]
async fn undelivered_message_to_a_task_with_an_open_window_points_at_the_operator() {
    let board = spawn_board().await;
    let (_sender, sender_arg) = seed(&board, "Sender").await;
    let (target, _window, _dir) = seed_attached(&board, "Target").await;

    let (ok, context, stderr) =
        run_undelivered(board.port, &sender_arg, &format!("task-{}", target)).await;
    assert!(ok, "stderr: {stderr}");
    let context = context.expect("a known target must produce a reason");
    assert!(context.contains("operator"), "got: {context}");
    assert!(!context.contains("task_resume("), "got: {context}");
}

/// A session started before agents had names answers to `task-<id>`, so a
/// send by agent name can miss a live session: the hint offers that name.
#[tokio::test]
async fn undelivered_message_by_agent_name_to_an_open_window_offers_the_window_name() {
    let board = spawn_board().await;
    let (_sender, sender_arg) = seed(&board, "Sender").await;
    let (target, window, _dir) = seed_attached(&board, "Target").await;
    let name = current_agent_name(&board, target).await;

    let (ok, context, stderr) =
        run_undelivered(board.port, &sender_arg, &format!("{name} [3fa9c1]")).await;
    assert!(ok, "stderr: {stderr}");
    let context = context.expect("a known target must produce a reason");
    assert!(
        context.contains("try that name first") && context.contains(&window.to_string()),
        "got: {context}"
    );
    assert!(
        !context.contains("[3fa9c1]"),
        "the ref suffix is noise, got: {context}"
    );
}

#[tokio::test]
async fn undelivered_message_to_an_unknown_name_adds_nothing() {
    let board = spawn_board().await;
    let (sender, sender_arg) = seed(&board, "Sender").await;

    let (ok, context, stderr) = run_undelivered(board.port, &sender_arg, "nobody-here").await;
    assert!(ok, "stderr: {stderr}");
    assert_eq!(context, None);
    assert!(board.task(sender).await.last_peer_message_sent_at.is_some());
}

// ---------------------------------------------------------------------------
// 3. Structural: no hook path opens the database
// ---------------------------------------------------------------------------

/// The cheap half of `HookNeverOpensTheStore`
/// (`docs/specs/agent-health.allium`): the hook implementations live in one
/// subtree, and nothing in it may name the database. Catches the literal
/// reintroduction at the point of writing it, which is worth having — but it
/// is a lint on identifiers, not a proof, so the behavioural test below is
/// what actually holds the guarantee.
#[test]
fn no_hook_source_names_the_database() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/hooks");
    let mut files = Vec::new();
    collect_rs_files(&root, &mut files);
    files.sort();
    assert!(!files.is_empty(), "expected hook sources under src/hooks");

    const FORBIDDEN: &[&str] = &[
        "db::",
        "Store",
        "rusqlite",
        "TaskService",
        "TaskStore",
        "store_connection",
        "open_cli_store",
    ];
    for file in &files {
        let source = std::fs::read_to_string(file).unwrap();
        for needle in FORBIDDEN {
            assert!(
                !source.contains(needle),
                "{} names `{needle}` — a hook must reach the board, never the database",
                file.display()
            );
        }
    }
}

/// Recursive, unlike a bare `read_dir`: a hook added in a subdirectory is
/// still a hook.
fn collect_rs_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    let entries = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("expected {} to exist: {e}", dir.display()));
    for entry in entries {
        let path = entry.unwrap().path();
        if path.is_dir() {
            collect_rs_files(&path, out);
        } else if path.extension().is_some_and(|x| x == "rs") {
            out.push(path);
        }
    }
}

/// Every `dispatch <subcommand>` the installed hook scripts actually invoke.
///
/// Read from the scripts rather than listed here, because the point is to
/// notice a hook entry point nobody remembered to check. Only command
/// positions count — `dispatch` at the start of a line or after `exec` —
/// since the scripts also say the word in prose, and comment lines are
/// skipped for the same reason.
fn hook_entry_point_subcommands() -> Vec<String> {
    let hooks_json = repo_file("plugin/hooks/hooks.json");
    let scripts: std::collections::BTreeSet<String> = hooks_json
        .match_indices("hooks/scripts/")
        .map(|(i, m)| {
            let rest = &hooks_json[i + m.len()..];
            // The path ends at the JSON string's close, or at the escaped
            // quote that wraps it for paths with spaces.
            let end = rest.find(['"', '\\']).expect("a quoted script path");
            rest[..end].to_string()
        })
        .collect();
    assert!(
        scripts.len() >= 2,
        "expected hooks.json to register the hook scripts, found {scripts:?}"
    );

    let mut found = std::collections::BTreeSet::new();
    for script in &scripts {
        let body = repo_file(&format!("plugin/hooks/scripts/{script}"));
        for line in body.lines() {
            let line = line.trim();
            if line.starts_with('#') {
                continue;
            }
            let after = line
                .strip_prefix("dispatch ")
                .or_else(|| line.strip_prefix("exec dispatch "));
            if let Some(rest) = after {
                let word = rest.split_whitespace().next().unwrap_or_default();
                if !word.is_empty() {
                    found.insert(word.to_string());
                }
            }
        }
    }
    assert!(
        !found.is_empty(),
        "expected the hook scripts to invoke dispatch subcommands"
    );
    found.into_iter().collect()
}

/// A representative invocation of each hook entry point, for the behavioural
/// scan below. Asserted to cover exactly the set the scripts invoke, so a new
/// entry point fails here — deliberately, because the author is the one who
/// knows what argv it takes.
fn hook_entry_point_invocations() -> Vec<(&'static str, Vec<&'static str>)> {
    vec![
        (
            "hook",
            vec![
                "hook",
                "0194ed5b-f38a-71a7-93fe-7d246f200001",
                "pre_tool_use",
            ],
        ),
        (
            "hook-subagent",
            vec![
                "hook-subagent",
                "0194ed5b-f38a-71a7-93fe-7d246f200001",
                "start",
                "--agent-id",
                "a1",
                "--session-id",
                "s1",
            ],
        ),
        (
            "hook-peer-message",
            vec![
                "hook-peer-message",
                "0194ed5b-f38a-71a7-93fe-7d246f200001",
                "--target",
                "task-1",
                "--body",
                "x",
            ],
        ),
        (
            "pr-gate",
            vec!["pr-gate", "0194ed5b-f38a-71a7-93fe-7d246f200001"],
        ),
        (
            "hook-orchestrator",
            vec!["hook-orchestrator", "zlata", "stop"],
        ),
    ]
}

#[test]
fn the_invocation_table_covers_every_installed_entry_point() {
    let covered: std::collections::BTreeSet<&str> = hook_entry_point_invocations()
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    let installed: std::collections::BTreeSet<String> =
        hook_entry_point_subcommands().into_iter().collect();
    let installed: std::collections::BTreeSet<&str> =
        installed.iter().map(String::as_str).collect();
    assert_eq!(
        covered, installed,
        "the hook scripts invoke a subcommand the invocation table below does not exercise \
         (or vice versa) — add it, so the no-database scan covers it too"
    );
}

/// The behavioural half, and the one that actually holds
/// `HookNeverOpensTheStore`: run every installed hook entry point as a real
/// process, pointed at a database path that does not exist and a port nothing
/// is listening on. None may bring a database into being.
///
/// Unlike the source scan this does not care *how* a hook would have reached a
/// database — a renamed import, a helper in another module, a new file in a
/// subdirectory. It only cares that none appears, which is the guarantee as
/// written.
#[tokio::test]
async fn no_installed_hook_entry_point_creates_a_database() {
    let dead = dead_port().await;
    for (name, argv) in hook_entry_point_invocations() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");

        Command::new(env!("CARGO_BIN_EXE_dispatch"))
            .args(["--data-dir", data_dir.to_str().unwrap()])
            .args(&argv)
            .args(["--port", &dead.to_string()])
            .output()
            .await
            .unwrap();

        assert!(
            !data_dir.exists(),
            "`dispatch {name}` brought a database into existence — a hook must reach the \
             board, never the database"
        );
    }
}

// ---------------------------------------------------------------------------
// 4. Concurrent hooks cannot desync a denormalised counter
// ---------------------------------------------------------------------------

/// `live_subagents` is denormalised onto the task row. Two hook processes
/// firing at the same instant used to be two processes racing for one
/// database file; they are now two requests to one board. The count must end
/// at exactly the number of starts.
#[tokio::test]
async fn concurrent_subagent_hooks_do_not_desync_the_counter() {
    let board = spawn_board().await;
    let (id, task_id) = seed(&board, "Concurrent").await;

    const N: usize = 8;
    // Starts then stops, through the same fan-out. The expected count is the
    // only thing that differs, which is what the test is about.
    for (action, want) in [("start", N as i64), ("stop", 0)] {
        let mut handles = Vec::new();
        for i in 0..N {
            let task_id = task_id.clone();
            let port = board.port;
            handles.push(tokio::spawn(async move {
                run_hook(
                    port,
                    &[
                        "hook-subagent",
                        &task_id,
                        action,
                        "--agent-id",
                        &format!("a{i}"),
                        "--session-id",
                        "s1",
                    ],
                )
                .await
            }));
        }
        for h in handles {
            let (ok, stderr) = h.await.unwrap();
            assert!(ok, "stderr: {stderr}");
        }

        assert_eq!(
            board.task(id).await.live_subagents,
            want,
            "every concurrent {action} must be counted exactly once"
        );
    }
}
