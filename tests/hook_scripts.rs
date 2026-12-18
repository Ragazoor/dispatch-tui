#![expect(
    clippy::disallowed_methods,
    clippy::unwrap_used,
    reason = "test code: a hung child or a failed step fails the run, not a board"
)]
//! Behaviour of the plugin hook scripts themselves, run under bash with a fake
//! `dispatch` first on `PATH` that records its arguments.
//!
//! `HookDelivery` in `docs/specs/agent-health.allium`: a hook acts on the task
//! its agent was launched for (`DISPATCH_TASK_ID`), not on whatever branch the
//! agent's cwd happens to be on.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[path = "common/script_command.rs"]
mod script_command;

fn script(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("plugin/hooks/scripts")
        .join(name)
}

/// A bin dir holding a fake `dispatch` that appends its arguments to a log
/// and exits with `exit_code`.
fn fake_dispatch(dir: &Path, exit_code: i32) -> (PathBuf, PathBuf) {
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let log = dir.join("calls.log");
    let body = format!(
        "#!/usr/bin/env bash\necho \"$*\" >> '{}'\nexit {exit_code}\n",
        log.display()
    );
    let path = bin.join("dispatch");
    dispatch_tui::test_exec::write_executable(&path, &body);
    (bin, log)
}

/// A git repo on branch `branch`.
fn repo_on_branch(dir: &Path, branch: &str) -> PathBuf {
    let repo = dir.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let init = ["init", "-q", "-b", branch];
    let commit = [
        "-c",
        "user.name=t",
        "-c",
        "user.email=t@t",
        "commit",
        "-q",
        "--allow-empty",
        "-m",
        "x",
    ];
    for args in [&init[..], &commit[..]] {
        let st = Command::new("git")
            .args(args)
            .current_dir(&repo)
            .status()
            .unwrap();
        assert!(st.success());
    }
    repo
}

/// Run `name` with `input` on stdin. `task_id` sets `DISPATCH_TASK_ID`
/// (otherwise it is removed). Returns the exit code and the fake's call log.
fn run_script(
    name: &str,
    input: &str,
    task_id: Option<&str>,
    dispatch_exit: i32,
    repo: &Path,
    dir: &Path,
) -> (Option<i32>, String) {
    let (code, calls, _) = run_script_with_stderr(name, input, task_id, dispatch_exit, repo, dir);
    (code, calls)
}

/// [`run_script`], also returning what the script wrote to stderr.
fn run_script_with_stderr(
    name: &str,
    input: &str,
    task_id: Option<&str>,
    dispatch_exit: i32,
    repo: &Path,
    dir: &Path,
) -> (Option<i32>, String, String) {
    let env: Vec<(&str, &str)> = task_id
        .map(|id| ("DISPATCH_TASK_ID", id))
        .into_iter()
        .collect();
    run_script_with_env(name, input, &env, dispatch_exit, repo, dir)
}

/// [`run_script_with_stderr`] with `env` set on the script, run from `cwd`.
fn run_script_with_env(
    name: &str,
    input: &str,
    env: &[(&str, &str)],
    dispatch_exit: i32,
    cwd: &Path,
    dir: &Path,
) -> (Option<i32>, String, String) {
    let (bin, log) = fake_dispatch(dir, dispatch_exit);
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let mut cmd = script_command::plugin_script_command(&script(name), &path);
    cmd.current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    cmd.envs(env.iter().copied());
    // Never the operator's data directory: a hook that resolves no task
    // appends to hooks.log there. A test may put a file at `data` first.
    let data = dir.join("data");
    if !data.exists() {
        std::fs::create_dir(&data).unwrap();
    }
    cmd.env("DISPATCH_DATA_DIR", &data);
    let mut child = cmd.spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    let calls = std::fs::read_to_string(&log).unwrap_or_default();
    (
        out.status.code(),
        calls,
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn payload(cwd: &Path, event: &str, extra: &str) -> String {
    format!(
        r#"{{"cwd":"{}","hook_event_name":"{event}"{extra}}}"#,
        cwd.display()
    )
}

#[test]
fn stop_resolves_the_launch_task_not_the_branch() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repo_on_branch(dir.path(), "7-hotfix");
    let input = payload(&repo, "Stop", "");
    let (code, calls) = run_script(
        "task-status-hook",
        &input,
        Some("0194ed5b-f38a-71a7-93fe-7d246f201bae"),
        0,
        &repo,
        dir.path(),
    );
    assert_eq!(code, Some(0));
    assert_eq!(
        calls.trim(),
        "hook 0194ed5b-f38a-71a7-93fe-7d246f201bae stop"
    );
}

#[test]
fn stop_refuses_to_guess_from_the_branch_without_the_env() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repo_on_branch(dir.path(), "7-hotfix");
    let input = payload(&repo, "Stop", "");
    let (_, calls) = run_script("task-status-hook", &input, None, 0, &repo, dir.path());
    assert!(calls.is_empty());
}

/// A Stop payload's `background_tasks` list counted by kind. Subagents and
/// kinds the board does not keep are left out (`core.allium:
/// BackgroundWork`). The `shell` and `subagent` entries have the shape Claude
/// Code 2.1.322 sent in a live capture (ids and commands scrubbed); the
/// `workflow`, `monitor`, `MCP task` and `dream` type labels are the ones in
/// that binary's own label table, not from a capture.
#[test]
fn stop_counts_the_background_work_by_kind() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repo_on_branch(dir.path(), "7-hotfix");
    let list = r#","background_tasks":[
        {"id":"a1","type":"subagent","status":"running","description":"d","agent_type":"general-purpose"},
        {"id":"b1","type":"shell","status":"running","description":"d","command":"sleep 25"},
        {"id":"b2","type":"shell","status":"running","description":"d","command":"cargo test"},
        {"id":"w1","type":"workflow","status":"running","description":"d","name":"review"},
        {"id":"m1","type":"monitor","status":"running","description":"d","server":"s","tool":"t"},
        {"id":"t1","type":"MCP task","status":"pending","description":"d","server":"s","tool":"t"},
        {"id":"x1","type":"dream","status":"running","description":"d"}
    ]"#;
    let input = payload(&repo, "Stop", list);
    let (code, calls) = run_script(
        "task-status-hook",
        &input,
        Some("0194ed5b-f38a-71a7-93fe-7d246f201bae"),
        0,
        &repo,
        dir.path(),
    );
    assert_eq!(code, Some(0));
    assert_eq!(
        calls.trim(),
        "hook 0194ed5b-f38a-71a7-93fe-7d246f201bae stop --shells 2 --workflows 1 --monitors 1 --mcp-tasks 1"
    );
}

/// An empty list and an absent one (older Claude Code) both send a plain
/// stop, which the board reads as nothing in flight.
#[test]
fn stop_with_an_empty_or_absent_background_list_is_a_plain_stop() {
    for extra in [r#","background_tasks":[]"#, ""] {
        let dir = tempfile::tempdir().unwrap();
        let repo = repo_on_branch(dir.path(), "7-hotfix");
        let input = payload(&repo, "Stop", extra);
        let (_, calls) = run_script(
            "task-status-hook",
            &input,
            Some("0194ed5b-f38a-71a7-93fe-7d246f201bae"),
            0,
            &repo,
            dir.path(),
        );
        assert_eq!(
            calls.trim(),
            "hook 0194ed5b-f38a-71a7-93fe-7d246f201bae stop",
            "extra: {extra:?}"
        );
    }
}

/// A `dispatch` binary that predates the count flags rejects them. The
/// script then sends the plain stop, so the Stop is not lost.
#[test]
fn stop_falls_back_to_a_plain_stop_when_the_counts_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repo_on_branch(dir.path(), "7-hotfix");
    let input = payload(
        &repo,
        "Stop",
        r#","background_tasks":[{"id":"b1","type":"shell","status":"running","description":"d","command":"sleep 25"}]"#,
    );
    let (_, calls) = run_script(
        "task-status-hook",
        &input,
        Some("0194ed5b-f38a-71a7-93fe-7d246f201bae"),
        2,
        &repo,
        dir.path(),
    );
    let lines: Vec<&str> = calls.lines().collect();
    assert_eq!(
        lines,
        [
            "hook 0194ed5b-f38a-71a7-93fe-7d246f201bae stop --shells 1 --workflows 0 --monitors 0 --mcp-tasks 0",
            "hook 0194ed5b-f38a-71a7-93fe-7d246f201bae stop"
        ]
    );
}

/// A non-object element in `background_tasks` must not abort the script
/// before the Stop is recorded: the other entries still count.
#[test]
fn stop_survives_a_non_object_background_task_entry() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repo_on_branch(dir.path(), "7-hotfix");
    let input = payload(
        &repo,
        "Stop",
        r#","background_tasks":["oops",{"id":"b1","type":"shell","status":"running","description":"d","command":"sleep 25"}]"#,
    );
    let (code, calls) = run_script(
        "task-status-hook",
        &input,
        Some("0194ed5b-f38a-71a7-93fe-7d246f201bae"),
        0,
        &repo,
        dir.path(),
    );
    assert_eq!(code, Some(0));
    assert_eq!(
        calls.trim(),
        "hook 0194ed5b-f38a-71a7-93fe-7d246f201bae stop --shells 1 --workflows 0 --monitors 0 --mcp-tasks 0"
    );
}

/// Only an old binary's usage error (exit 2) falls back to the plain stop; a
/// different failure must not turn a still-waiting task into a stopped one.
#[test]
fn stop_does_not_fall_back_to_a_plain_stop_on_other_failures() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repo_on_branch(dir.path(), "7-hotfix");
    let input = payload(
        &repo,
        "Stop",
        r#","background_tasks":[{"id":"b1","type":"shell","status":"running","description":"d","command":"sleep 25"}]"#,
    );
    let (_, calls) = run_script(
        "task-status-hook",
        &input,
        Some("0194ed5b-f38a-71a7-93fe-7d246f201bae"),
        1,
        &repo,
        dir.path(),
    );
    assert_eq!(
        calls.lines().collect::<Vec<_>>(),
        ["hook 0194ed5b-f38a-71a7-93fe-7d246f201bae stop --shells 1 --workflows 0 --monitors 0 --mcp-tasks 0"]
    );
}

/// `agent-health.allium: HookStop`, "Unreadable counts": a list jq cannot
/// read sends a Stop marked counts-unknown, not a plain one that hides it.
#[test]
fn stop_with_an_unreadable_background_list_is_marked_counts_unknown() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repo_on_branch(dir.path(), "7-hotfix");
    let input = payload(&repo, "Stop", r#","background_tasks":5"#);
    let (code, calls, stderr) = run_script_with_stderr(
        "task-status-hook",
        &input,
        Some("0194ed5b-f38a-71a7-93fe-7d246f201bae"),
        0,
        &repo,
        dir.path(),
    );
    assert_eq!(code, Some(0));
    assert_eq!(
        calls.trim(),
        "hook 0194ed5b-f38a-71a7-93fe-7d246f201bae stop --counts-unknown"
    );
    assert!(stderr.contains("counts unknown"), "stderr: {stderr}");
}

/// A binary that predates `--counts-unknown` rejects it (exit 2); the script
/// then sends the plain stop, so the Stop is not lost.
#[test]
fn stop_with_unknown_counts_falls_back_to_a_plain_stop_on_an_old_binary() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repo_on_branch(dir.path(), "7-hotfix");
    let input = payload(&repo, "Stop", r#","background_tasks":5"#);
    let (_, calls) = run_script(
        "task-status-hook",
        &input,
        Some("0194ed5b-f38a-71a7-93fe-7d246f201bae"),
        2,
        &repo,
        dir.path(),
    );
    assert_eq!(
        calls.lines().collect::<Vec<_>>(),
        [
            "hook 0194ed5b-f38a-71a7-93fe-7d246f201bae stop --counts-unknown",
            "hook 0194ed5b-f38a-71a7-93fe-7d246f201bae stop"
        ]
    );
}

/// `agent-health.allium: AHookThatResolvesNoTaskSaysSo`.
#[test]
fn a_hook_that_resolves_no_task_exits_cleanly_and_says_so() {
    let cmd = ["gh pr", "create"].join(" ");
    let gate = format!(r#","tool_name":"Bash","tool_input":{{"command":"{cmd}"}}"#);
    for (name, event, extra) in [
        ("task-status-hook", "Stop", String::new()),
        ("pr-gate-hook", "PreToolUse", gate),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let repo = repo_on_branch(dir.path(), "no-id-here");
        let input = payload(&repo, event, &extra);
        let (code, calls, stderr) =
            run_script_with_stderr(name, &input, None, 0, &repo, dir.path());
        assert_eq!(code, Some(0), "{name}");
        assert_eq!(calls, "", "{name} delivered nothing");
        assert!(stderr.contains("no task id"), "{name} stderr: {stderr}");
        let log = std::fs::read_to_string(dir.path().join("data/hooks.log")).unwrap_or_default();
        assert!(
            log.contains(&format!("{name}: no task id")) && log.contains(event),
            "{name} hooks.log: {log}"
        );
        assert!(
            log.contains(&repo.display().to_string()),
            "{name} hooks.log: {log}"
        );
    }
}

#[test]
fn the_bridge_stamps_activity_and_interrupts_before_dispatch() {
    for (script_name, event) in [
        (
            "task-status-hook",
            r#"{"hook_event_name":"PostToolUse","tool_name":"Bash"}"#,
        ),
        (
            "task-status-hook",
            r#"{"hook_event_name":"Interrupt","source":"user"}"#,
        ),
        ("codex-hook", r#"{"hook_event_name":"UserPromptSubmit"}"#),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (bin, _) = fake_dispatch(dir.path(), 0);
        dispatch_tui::test_exec::write_executable(
            &bin.join("dispatch"),
            r#"#!/usr/bin/env bash
echo "$DISPATCH_HOOK_TIME_MS" >&2
"#,
        );
        let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
        let mut child = script_command::plugin_script_command(&script(script_name), &path)
            .env("DISPATCH_TASK_ID", "0194ed5b-f38a-71a7-93fe-7d246f201bae")
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(event.as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "{out:?}");
        let stamps = String::from_utf8(out.stderr).unwrap();
        assert!(!stamps.is_empty());
        for stamp in stamps.lines() {
            assert_eq!(stamp.len(), 13);
            assert!(stamp.parse::<i64>().is_ok(), "{stamp}");
        }
    }
}

/// The plugin's session-state mod sends no cwd on older plugin copies; the
/// script still reports to the launch task, without guessing from
/// the branch or working directory (`agent-health.allium: HookSessionState`).
#[test]
fn a_session_state_with_no_cwd_still_reaches_its_task() {
    let input = r#"{"hook_event_name":"SessionState","status":"busy"}"#;
    let dir = tempfile::tempdir().unwrap();
    let repo = repo_on_branch(dir.path(), "7-hotfix");
    let (code, calls, _) = run_script_with_env(
        "task-status-hook",
        input,
        &[("DISPATCH_TASK_ID", "0194ed5b-f38a-71a7-93fe-7d246f201bae")],
        0,
        &repo,
        dir.path(),
    );
    assert_eq!(code, Some(0));
    assert_eq!(
        calls.trim(),
        "hook 0194ed5b-f38a-71a7-93fe-7d246f201bae session_busy"
    );

    let dir = tempfile::tempdir().unwrap();
    let repo = repo_on_branch(dir.path(), "7-hotfix");
    let sub = repo.join("src/deep");
    std::fs::create_dir_all(&sub).unwrap();
    let (_, calls, _) = run_script_with_env("task-status-hook", input, &[], 0, &sub, dir.path());
    assert!(calls.is_empty());

    // A numeric path is never a substitute for the launch id.
    let dir = tempfile::tempdir().unwrap();
    let sub = dir.path().join("55-task/src");
    std::fs::create_dir_all(&sub).unwrap();
    let (_, calls, _) = run_script_with_env("task-status-hook", input, &[], 0, &sub, dir.path());
    assert!(calls.is_empty());
}

/// A miss is logged in the board's data directory, which the board publishes
/// on its tmux session, over `DISPATCH_DATA_DIR`
/// (`agent-health.allium: AHookThatResolvesNoTaskSaysSo`).
#[test]
fn a_hook_logs_its_miss_in_the_boards_data_directory() {
    for (name, event, extra) in no_task_cases() {
        let dir = tempfile::tempdir().unwrap();
        let board = dir.path().join("board");
        std::fs::create_dir(&board).unwrap();
        let repo = repo_on_branch(dir.path(), "no-id-here");
        let input = payload(&repo, event, &extra);
        let env = [("DISPATCH_BOARD_DATA_DIR", board.to_str().unwrap())];
        let (code, _, _) = run_script_with_env(name, &input, &env, 0, &repo, dir.path());
        assert_eq!(code, Some(0), "{name}");
        let log = std::fs::read_to_string(board.join("hooks.log")).unwrap_or_default();
        assert!(
            log.contains(&format!("{name}: no task id")),
            "{name} board hooks.log: {log:?}"
        );
        assert!(
            !dir.path().join("data/hooks.log").exists(),
            "{name} wrote DISPATCH_DATA_DIR's log"
        );
    }
}

/// A hooks.log of 256 KiB or more is moved to hooks.log.1 before the next
/// line, replacing the old one, so the log stays small.
#[test]
fn a_full_hooks_log_is_moved_aside_before_the_next_line() {
    for (name, event, extra) in no_task_cases() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        std::fs::create_dir(&data).unwrap();
        let full = "x".repeat(256 * 1024);
        std::fs::write(data.join("hooks.log"), &full).unwrap();
        std::fs::write(data.join("hooks.log.1"), "older").unwrap();
        let repo = repo_on_branch(dir.path(), "no-id-here");
        let input = payload(&repo, event, &extra);
        let (code, _, _) = run_script_with_env(name, &input, &[], 0, &repo, dir.path());
        assert_eq!(code, Some(0), "{name}");
        assert_eq!(
            std::fs::read_to_string(data.join("hooks.log.1")).unwrap(),
            full,
            "{name}"
        );
        let log = std::fs::read_to_string(data.join("hooks.log")).unwrap();
        assert_eq!(log.lines().count(), 1, "{name} hooks.log: {log:?}");
        assert!(
            log.contains(&format!("{name}: no task id")),
            "{name} hooks.log: {log:?}"
        );
    }
}

/// A hooks.log the hook cannot read still lets it exit 0, and says so.
#[test]
fn a_hook_with_an_unreadable_log_still_exits_cleanly() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    std::fs::create_dir(&data).unwrap();
    let log = data.join("hooks.log");
    std::fs::write(&log, "x").unwrap();
    std::fs::set_permissions(&log, std::fs::Permissions::from_mode(0o000)).unwrap();
    let repo = repo_on_branch(dir.path(), "no-id-here");
    let input = payload(&repo, "Stop", "");
    let (code, calls, stderr) =
        run_script_with_env("task-status-hook", &input, &[], 0, &repo, dir.path());
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(calls, "");
    assert!(stderr.contains("cannot append"), "stderr: {stderr}");
}

/// A log below the limit is appended to and nothing is moved.
#[test]
fn a_hooks_log_below_the_limit_is_appended_to() {
    for (name, event, extra) in no_task_cases() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        std::fs::create_dir(&data).unwrap();
        let earlier = "x".repeat(256 * 1024 - 1);
        std::fs::write(data.join("hooks.log"), &earlier).unwrap();
        let repo = repo_on_branch(dir.path(), "no-id-here");
        let input = payload(&repo, event, &extra);
        run_script_with_env(name, &input, &[], 0, &repo, dir.path());
        let log = std::fs::read_to_string(data.join("hooks.log")).unwrap();
        assert!(log.starts_with(&earlier), "{name}");
        assert!(!data.join("hooks.log.1").exists(), "{name}");
    }
}

/// Each hook script with an event that makes it look for a task.
fn no_task_cases() -> [(&'static str, &'static str, String); 2] {
    let cmd = ["gh pr", "create"].join(" ");
    let gate = format!(r#","tool_name":"Bash","tool_input":{{"command":"{cmd}"}}"#);
    [
        ("task-status-hook", "Stop", String::new()),
        ("pr-gate-hook", "PreToolUse", gate),
    ]
}

/// A hooks.log that cannot be written still lets the hook exit 0, and says so.
#[test]
fn a_hook_that_cannot_write_its_log_still_exits_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("data"), "not a directory").unwrap();
    let repo = repo_on_branch(dir.path(), "no-id-here");
    let input = payload(&repo, "Stop", "");
    let (code, calls, stderr) =
        run_script_with_stderr("task-status-hook", &input, None, 0, &repo, dir.path());
    assert_eq!(code, Some(0));
    assert_eq!(calls, "");
    assert!(stderr.contains("no task id"), "stderr: {stderr}");
    assert!(stderr.contains("cannot append"), "stderr: {stderr}");
}

#[test]
fn session_start_clears_the_launch_task_not_the_branch() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repo_on_branch(dir.path(), "7-hotfix");
    let input = payload(&repo, "SessionStart", "");
    let (_, calls) = run_script(
        "task-status-hook",
        &input,
        Some("0194ed5b-f38a-71a7-93fe-7d246f201bae"),
        0,
        &repo,
        dir.path(),
    );
    assert_eq!(
        calls.trim(),
        "hook-subagent 0194ed5b-f38a-71a7-93fe-7d246f201bae clear"
    );
}

#[test]
fn pr_gate_spends_the_launch_tasks_reminder() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repo_on_branch(dir.path(), "7-hotfix");
    let cmd = ["gh pr", "create"].join(" ");
    let extra = format!(r#","tool_name":"Bash","tool_input":{{"command":"{cmd}"}}"#);
    let input = payload(&repo, "PreToolUse", &extra);
    let (_, calls) = run_script(
        "pr-gate-hook",
        &input,
        Some("0194ed5b-f38a-71a7-93fe-7d246f201bae"),
        0,
        &repo,
        dir.path(),
    );
    assert_eq!(calls.trim(), "pr-gate 0194ed5b-f38a-71a7-93fe-7d246f201bae");
}

#[test]
fn a_failing_board_call_does_not_skip_the_ask_user_question_notification() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repo_on_branch(dir.path(), "42-x");
    let input = payload(&repo, "PreToolUse", r#","tool_name":"AskUserQuestion""#);
    let (code, calls) = run_script(
        "task-status-hook",
        &input,
        Some("0194ed5b-f38a-71a7-93fe-7d246f201bae"),
        1,
        &repo,
        dir.path(),
    );
    assert_eq!(code, Some(0));
    assert!(
        calls.contains(
            "hook 0194ed5b-f38a-71a7-93fe-7d246f201bae notification --kind elicitation_dialog"
        ),
        "got: {calls}"
    );
}

#[test]
fn scripts_do_not_need_gnu_grep() {
    let src = std::fs::read_to_string(script("task-status-hook")).unwrap()
        + &std::fs::read_to_string(script("pr-gate-hook")).unwrap();
    assert!(!src.contains("grep -oP"), "grep -P is GNU-only");
}

/// Run `name` as an orchestrator's session would: `DISPATCH_ORCHESTRATOR`
/// set, no `DISPATCH_TASK_ID`, in a repo whose branch names a task.
fn run_as_orchestrator(name: &str, input: &str, repo: &Path, dir: &Path) -> (Option<i32>, String) {
    run_as_orchestrator_with(name, input, 0, repo, dir)
}

fn run_as_orchestrator_with(
    name: &str,
    input: &str,
    dispatch_exit: i32,
    repo: &Path,
    dir: &Path,
) -> (Option<i32>, String) {
    let (bin, log) = fake_dispatch(dir, dispatch_exit);
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let mut cmd = script_command::plugin_script_command(&script(name), &path);
    cmd.current_dir(repo)
        .env("DISPATCH_ORCHESTRATOR", "zlata")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = cmd.spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let status = child.wait().unwrap();
    let calls = std::fs::read_to_string(&log).unwrap_or_default();
    (status.code(), calls)
}

/// `OrchestratorHooks` in `docs/specs/agent-health.allium`: an orchestrator's
/// Stop is its completed turn, reported to its own row.
#[test]
fn an_orchestrators_stop_reports_its_turn() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repo_on_branch(dir.path(), "7-hotfix");
    let (code, calls) = run_as_orchestrator(
        "task-status-hook",
        &payload(&repo, "Stop", ""),
        &repo,
        dir.path(),
    );
    assert_eq!(code, Some(0));
    assert_eq!(calls.trim(), "hook-orchestrator zlata stop");
}

/// `OnlyAStopIsReported`: nothing else of an orchestrator's session reaches
/// the board, and none of it reaches a task, whatever branch its cwd is on.
#[test]
fn an_orchestrators_other_events_report_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repo_on_branch(dir.path(), "7-hotfix");
    for (event, extra) in [
        ("PreToolUse", r#","tool_name":"Read""#),
        ("PostToolUse", r#","tool_name":"AskUserQuestion""#),
        (
            "PostToolUse",
            r#","tool_name":"SendMessage","tool_input":{"to":"x","message":"m"}"#,
        ),
        (
            "Notification",
            r#","notification_type":"permission_prompt""#,
        ),
        ("UserPromptSubmit", r#","prompt":"hi""#),
        ("SubagentStart", r#","agent_id":"a","session_id":"s""#),
        ("SessionStart", ""),
    ] {
        let (code, calls) = run_as_orchestrator(
            "task-status-hook",
            &payload(&repo, event, extra),
            &repo,
            dir.path(),
        );
        assert_eq!(code, Some(0), "{event}");
        assert_eq!(calls.trim(), "", "{event} reported something");
    }
}

// obligation: OrchestratorHooks.BlocksQuestionDialogs
#[test]
fn an_orchestrators_question_dialog_is_blocked_locally() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repo_on_branch(dir.path(), "7-hotfix");
    let (code, calls) = run_as_orchestrator(
        "task-status-hook",
        &payload(&repo, "PreToolUse", r#","tool_name":"AskUserQuestion""#),
        &repo,
        dir.path(),
    );
    assert_eq!(code, Some(2));
    assert!(calls.is_empty());
}

/// The PR gate does not apply to an orchestrator (`OnlyAStopIsReported`).
#[test]
fn the_pr_gate_ignores_an_orchestrator() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repo_on_branch(dir.path(), "7-hotfix");
    let input = payload(
        &repo,
        "PreToolUse",
        r#","tool_name":"Bash","tool_input":{"command":"gh pr create"}"#,
    );
    let (code, calls) = run_as_orchestrator("pr-gate-hook", &input, &repo, dir.path());
    assert_eq!(code, Some(0));
    assert_eq!(calls.trim(), "");
}

/// A failed delivery never exits 2, which would make Claude Code refuse the
/// orchestrator's stop: a `dispatch` that predates `hook-orchestrator` exits
/// 2 on it.
#[test]
fn a_failed_orchestrator_stop_never_blocks_the_stop() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repo_on_branch(dir.path(), "7-hotfix");
    let (code, calls) = run_as_orchestrator_with(
        "task-status-hook",
        &payload(&repo, "Stop", ""),
        2,
        &repo,
        dir.path(),
    );
    assert_eq!(code, Some(1));
    assert_eq!(calls.trim(), "hook-orchestrator zlata stop");
}

// ---------------------------------------------------------------------------
// The PR body editor gate (`PrBodyPublishGate` in docs/specs/pr-workflow.allium)
// ---------------------------------------------------------------------------

const EDITOR: &str = "dispatch:pr-body-editor";

fn bash_payload(repo: &Path, command: &str, session: &str) -> String {
    let extra = format!(
        r#","session_id":"{session}","tool_name":"Bash","tool_input":{{"command":"{command}"}}"#
    );
    payload(repo, "PreToolUse", &extra)
}

fn editor_stopped(repo: &Path, agent_type: &str, session: &str) -> String {
    let extra = format!(r#","session_id":"{session}","agent_id":"a1","agent_type":"{agent_type}""#);
    payload(repo, "SubagentStop", &extra)
}

fn gh(words: &str) -> String {
    ["gh", words].join(" ")
}

#[test]
fn a_pr_body_is_not_published_before_the_editor_ran() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repo_on_branch(dir.path(), "7-x");
    for command in [gh("pr create --draft"), gh("pr edit 5 --body-file b.md")] {
        let input = bash_payload(&repo, &command, "s1");
        let (code, calls, stderr) = run_script_with_stderr(
            "pr-gate-hook",
            &input,
            Some("0194ed5b-f38a-71a7-93fe-7d246f201bae"),
            0,
            &repo,
            dir.path(),
        );
        assert_eq!(code, Some(2), "{command}: {stderr}");
        assert_eq!(calls, "", "{command} asked the board");
        assert!(stderr.contains(EDITOR), "{command}: {stderr}");
        assert!(stderr.contains("pull-request"), "{command}: {stderr}");
    }
}

#[test]
fn one_editor_run_buys_one_publish() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repo_on_branch(dir.path(), "7-x");
    let stop = editor_stopped(&repo, EDITOR, "s1");
    let (code, _) = run_script(
        "pr-gate-hook",
        &stop,
        Some("0194ed5b-f38a-71a7-93fe-7d246f201bae"),
        0,
        &repo,
        dir.path(),
    );
    assert_eq!(code, Some(0));

    let create = bash_payload(&repo, &gh("pr create --draft"), "s1");
    let (code, calls) = run_script(
        "pr-gate-hook",
        &create,
        Some("0194ed5b-f38a-71a7-93fe-7d246f201bae"),
        0,
        &repo,
        dir.path(),
    );
    assert_eq!(code, Some(0));
    assert_eq!(calls.trim(), "pr-gate 0194ed5b-f38a-71a7-93fe-7d246f201bae");

    let edit = bash_payload(&repo, &gh("pr edit 5 --body x"), "s1");
    let (code, _) = run_script(
        "pr-gate-hook",
        &edit,
        Some("0194ed5b-f38a-71a7-93fe-7d246f201bae"),
        0,
        &repo,
        dir.path(),
    );
    assert_eq!(code, Some(2), "the edit was spent by the create");
}

#[test]
fn a_body_edit_after_a_new_editor_run_does_not_ask_the_board() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repo_on_branch(dir.path(), "7-x");
    let stop = editor_stopped(&repo, EDITOR, "s1");
    run_script(
        "pr-gate-hook",
        &stop,
        Some("0194ed5b-f38a-71a7-93fe-7d246f201bae"),
        0,
        &repo,
        dir.path(),
    );
    let edit = bash_payload(&repo, &gh("pr edit 5 -F b.md"), "s1");
    let (code, calls) = run_script(
        "pr-gate-hook",
        &edit,
        Some("0194ed5b-f38a-71a7-93fe-7d246f201bae"),
        0,
        &repo,
        dir.path(),
    );
    assert_eq!(code, Some(0));
    assert_eq!(calls, "", "PrLearningsGate is for gh pr create only");
}

#[test]
fn a_publish_the_reminder_blocks_keeps_the_edit() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repo_on_branch(dir.path(), "7-x");
    let stop = editor_stopped(&repo, EDITOR, "s1");
    run_script(
        "pr-gate-hook",
        &stop,
        Some("0194ed5b-f38a-71a7-93fe-7d246f201bae"),
        0,
        &repo,
        dir.path(),
    );
    let create = bash_payload(&repo, &gh("pr create"), "s1");
    let (code, _) = run_script(
        "pr-gate-hook",
        &create,
        Some("0194ed5b-f38a-71a7-93fe-7d246f201bae"),
        2,
        &repo,
        dir.path(),
    );
    assert_eq!(code, Some(2), "the board's reminder blocks");
    let (code, calls) = run_script(
        "pr-gate-hook",
        &create,
        Some("0194ed5b-f38a-71a7-93fe-7d246f201bae"),
        0,
        &repo,
        dir.path(),
    );
    assert_eq!(code, Some(0), "the rerun still holds the edit");
    assert!(calls
        .trim()
        .ends_with("pr-gate 0194ed5b-f38a-71a7-93fe-7d246f201bae"));
}

#[test]
fn only_the_editor_agent_counts_and_only_in_its_session() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repo_on_branch(dir.path(), "7-x");
    for stop in [
        editor_stopped(&repo, "general-purpose", "s1"),
        editor_stopped(&repo, EDITOR, "s2"),
    ] {
        run_script(
            "pr-gate-hook",
            &stop,
            Some("0194ed5b-f38a-71a7-93fe-7d246f201bae"),
            0,
            &repo,
            dir.path(),
        );
    }
    let create = bash_payload(&repo, &gh("pr create"), "s1");
    let (code, calls) = run_script(
        "pr-gate-hook",
        &create,
        Some("0194ed5b-f38a-71a7-93fe-7d246f201bae"),
        0,
        &repo,
        dir.path(),
    );
    assert_eq!(code, Some(2));
    assert_eq!(calls, "");
}

#[test]
fn a_pr_edit_without_a_body_is_not_gated() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repo_on_branch(dir.path(), "7-x");
    for command in [
        gh("pr edit 5 --title t"),
        gh("pr edit 5 --add-label x"),
        format!("{}; grep -F x f", gh("pr edit 5 --title t")),
    ] {
        let input = bash_payload(&repo, &command, "s1");
        let (code, calls) = run_script(
            "pr-gate-hook",
            &input,
            Some("0194ed5b-f38a-71a7-93fe-7d246f201bae"),
            0,
            &repo,
            dir.path(),
        );
        assert_eq!(code, Some(0), "{command}");
        assert_eq!(calls, "", "{command}");
    }
}

#[test]
fn a_session_with_no_task_is_not_held_to_the_editor() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repo_on_branch(dir.path(), "no-id-here");
    let input = bash_payload(&repo, &gh("pr create"), "s1");
    let (code, calls) = run_script("pr-gate-hook", &input, None, 0, &repo, dir.path());
    assert_eq!(code, Some(0));
    assert_eq!(calls, "");
}

#[test]
fn a_payload_with_no_usable_session_lets_the_publish_through_and_says_so() {
    for session in ["", "../evil"] {
        let dir = tempfile::tempdir().unwrap();
        let repo = repo_on_branch(dir.path(), "7-x");
        let input = bash_payload(&repo, &gh("pr create"), session);
        let (code, calls, stderr) = run_script_with_stderr(
            "pr-gate-hook",
            &input,
            Some("0194ed5b-f38a-71a7-93fe-7d246f201bae"),
            0,
            &repo,
            dir.path(),
        );
        assert_eq!(code, Some(0), "{session:?}: {stderr}");
        assert_eq!(calls.trim(), "pr-gate 0194ed5b-f38a-71a7-93fe-7d246f201bae");
        assert!(stderr.contains("session"), "{session:?}: {stderr}");
    }
}

#[test]
fn a_command_that_only_mentions_a_pr_command_is_not_gated() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repo_on_branch(dir.path(), "7-x");
    let message = format!(r"git commit -m 'feat: x\n{} now waits'", gh("pr create"));
    let heredoc = format!(
        r#"git commit -m \"$(cat <<'EOF'\nfeat: x\n\n{} now waits\nEOF\n)\""#,
        gh("pr create")
    );
    for command in [
        message,
        heredoc,
        format!("echo {}", gh("pr edit 5 --body x")),
    ] {
        let input = bash_payload(&repo, &command, "s1");
        let (code, calls) = run_script(
            "pr-gate-hook",
            &input,
            Some("0194ed5b-f38a-71a7-93fe-7d246f201bae"),
            0,
            &repo,
            dir.path(),
        );
        assert_eq!(code, Some(0), "{command}");
        assert_eq!(calls, "", "{command}");
    }
}

#[test]
fn a_pr_command_after_another_command_is_gated() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repo_on_branch(dir.path(), "7-x");
    for command in [
        format!("cd /x && {}", gh("pr create --draft")),
        format!("git push; {} --body-file b.md", gh("pr edit 5")),
        format!(r"git push -u origin b\n{}", gh("pr create --draft")),
        format!(r#"URL=\"$({})\""#, gh("pr create --draft")),
        ["gh  pr", "edit 5 --body x"].join(" "),
        format!("{}; {}", gh("pr edit 5 --title t"), gh("pr create --draft")),
        format!(
            r#"echo \"{}\"; {} --body x"#,
            gh("pr edit"),
            gh("pr edit 5")
        ),
        format!(r#"echo \"$({} --body x)\""#, gh("pr edit 5")),
        format!(
            r#"{} --body \"$(cat <<'EOF'\nbody\nEOF\n)\""#,
            gh("pr create --draft --title t")
        ),
    ] {
        let input = bash_payload(&repo, &command, "s1");
        let (code, _) = run_script(
            "pr-gate-hook",
            &input,
            Some("0194ed5b-f38a-71a7-93fe-7d246f201bae"),
            0,
            &repo,
            dir.path(),
        );
        assert_eq!(code, Some(2), "{command}");
    }
}

// obligation: rule-success.SendAgentMessageViaMcp
#[test]
fn session_start_records_the_launched_harness() {
    for (name, harness) in [("codex-hook", "codex"), ("task-status-hook", "claude_code")] {
        let dir = tempfile::tempdir().unwrap();
        let repo = repo_on_branch(dir.path(), "task");
        let key = "0194ed5b-f38a-71a7-93fe-7d246f201bae";
        let input = payload(&repo, "SessionStart", r#","session_id":"abc""#);
        let env = [
            ("HOME", dir.path().to_str().unwrap()),
            ("DISPATCH_SESSION_ID", key),
            ("DISPATCH_TASK_ID", key),
        ];
        let (code, _, why) = run_script_with_env(name, &input, &env, 0, &repo, dir.path());
        assert_eq!(code, Some(0), "{why}");
        let file = dir
            .path()
            .join(".local/state/dispatch/bindings")
            .join(format!("{key}.harness"));
        assert_eq!(std::fs::read_to_string(file).unwrap().trim(), harness);
    }
}

/// A `codex` for `codex-session`: as the server it runs `server`, as the
/// window `window`. Both append their arguments to `calls` first.
fn codex_session(dir: &Path, server: &str, window: &str) -> Command {
    codex_session_with(dir, server, window, &["resume", "t1", "--", "it's on"])
}

/// `codex_session` with the window arguments `args`.
fn codex_session_with(dir: &Path, server: &str, window: &str, args: &[&str]) -> Command {
    let codex = dir.join("codex");
    let body = format!(
        "#!/usr/bin/env bash\nprintf '<%s>' \"$@\" >> '{0}/calls'\necho >> '{0}/calls'\n\
for a in \"$@\"; do if [[ $a == app-server ]]; then echo $$ > '{0}/server.pid'; {server}; fi; done\n{window}\n",
        dir.display()
    );
    dispatch_tui::test_exec::write_executable(&codex, &body);
    let (bin, _) = fake_dispatch(dir, 0);
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let mut cmd = script_command::plugin_script_command(&script("codex-session"), &path);
    cmd.arg(&codex)
        .args(["2", "-c", "a=\"b c\""])
        .args(args)
        .env("HOME", dir)
        .env("DISPATCH_SESSION_ID", CODEX_SESSION)
        .env("TMUX", "/run/t mux/default,12,0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

/// The flag that denies the window's tmux server to the agent's commands.
const TMUX_DENY: &str = r#"<-c><permissions.dispatch.filesystem={"/run/t mux/default"="deny"}>"#;

const CODEX_SESSION: &str = "0194ed5b-f38a-71a7-93fe-7d246f201bae";

/// Binds the server's socket once the stub server runs, as Codex would.
fn listen_once_started(dir: &Path) -> (std::os::unix::net::UnixListener, PathBuf) {
    let pid = dir.join("server.pid");
    wait_for(|| std::fs::read_to_string(&pid).is_ok_and(|pid| pid.ends_with('\n')));
    let calls = std::fs::read_to_string(dir.join("calls")).unwrap();
    let server = calls.lines().rfind(|l| l.contains("<app-server>")).unwrap();
    let sock = server
        .split("unix://")
        .nth(1)
        .unwrap()
        .trim_end_matches('>');
    (
        std::os::unix::net::UnixListener::bind(sock).unwrap(),
        sock.into(),
    )
}

/// Where the board looks for the session's server.
fn codex_link(dir: &Path) -> PathBuf {
    dir.join(".local/state/dispatch/codex")
        .join(format!("{CODEX_SESSION}.sock"))
}

fn wait_for(mut done: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !done() {
        assert!(std::time::Instant::now() < deadline, "timed out");
        std::thread::yield_now();
    }
}

fn server_is_gone(dir: &Path) -> bool {
    let pid = std::fs::read_to_string(dir.join("server.pid")).unwrap();
    !Path::new("/proc").join(pid.trim()).exists()
}

// obligation: CodexAgentLaunch.CodexSessionServer
#[test]
fn a_codex_window_runs_on_its_own_server_which_ends_with_it() {
    let dir = tempfile::tempdir().unwrap();
    let child = codex_session(
        dir.path(),
        "exec sleep 600",
        &format!(
            "readlink '{}' > '{}'; exit 7",
            codex_link(dir.path()).display(),
            dir.path().join("linked").display()
        ),
    )
    .spawn()
    .unwrap();
    let (_listener, sock) = listen_once_started(dir.path());
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(7));
    assert_eq!(
        std::fs::read_to_string(dir.path().join("calls.log"))
            .unwrap()
            .trim(),
        format!("check-codex-skills {}", sock.display())
    );
    let linked = std::fs::read_to_string(dir.path().join("linked")).unwrap();
    assert_eq!(Path::new(linked.trim()), sock);
    let url = format!("unix://{}", sock.display());
    assert_eq!(
        std::fs::read_to_string(dir.path().join("calls")).unwrap(),
        format!(
            "<-c><a=\"b c\">{TMUX_DENY}<app-server><--listen><{url}>\n<--remote><{url}><resume><t1><--><it's on>\n"
        )
    );
    assert!(!sock.exists());
    assert!(codex_link(dir.path()).symlink_metadata().is_err());
    wait_for(|| server_is_gone(dir.path()));
}

// obligation: CodexAgentLaunch.CodexApprovalLevel
#[test]
fn a_fresh_codex_window_joins_the_session_opened_on_its_server() {
    for (opens, status) in [(true, 0), (false, 1)] {
        let dir = tempfile::tempdir().unwrap();
        let args = ["-m", "model", "--", "it's on"];
        let mut command = codex_session_with(dir.path(), "exec sleep 600", "exit 0", &args);
        let answer = if opens { "echo new-thread" } else { "exit 1" };
        dispatch_tui::test_exec::write_executable(
            &dir.path().join("bin/dispatch"),
            &format!("#!/usr/bin/env bash\nif [[ $1 == open-codex-session ]]; then {answer}; fi\n"),
        );
        let child = command.spawn().unwrap();
        let (_listener, sock) = listen_once_started(dir.path());
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.status.code(), Some(status));
        let calls = std::fs::read_to_string(dir.path().join("calls")).unwrap();
        let window = format!(
            "<--remote><unix://{}><resume><new-thread><-m><model><--><it's on>",
            sock.display()
        );
        assert_eq!(calls.lines().nth(1), opens.then_some(window.as_str()));
        assert!(codex_link(dir.path()).symlink_metadata().is_err());
    }
}

// obligation: CodexAgentLaunch.CodexApprovalLevel
#[test]
fn a_codex_window_whose_tmux_socket_cannot_be_denied_starts_no_server() {
    for tmux in ["", "/run/a\"b,1,0", "/run/a\\b,1,0"] {
        let dir = tempfile::tempdir().unwrap();
        let out = codex_session(dir.path(), "exit 0", "exit 0")
            .env("TMUX", tmux)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1));
        let why = String::from_utf8_lossy(&out.stderr);
        assert!(why.contains("tmux"), "{why}");
        assert!(!dir.path().join("calls").exists());
    }
}

#[test]
fn a_codex_server_that_does_not_start_fails_the_launch_with_its_log() {
    let dir = tempfile::tempdir().unwrap();
    let out = codex_session(dir.path(), "echo bad config >&2; exit 3", "exit 0")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let why = String::from_utf8_lossy(&out.stderr);
    assert!(why.contains("bad config"), "{why}");
    let calls = std::fs::read_to_string(dir.path().join("calls")).unwrap();
    assert_eq!(calls.lines().count(), 1, "no window opens: {calls}");
}

/// A session whose window stays open, in a process group of its own, as a tmux
/// pane has.
fn open_codex_window(
    dir: &Path,
) -> (
    std::process::Child,
    std::os::unix::net::UnixListener,
    PathBuf,
) {
    use std::os::unix::process::CommandExt;
    let up = dir.join("window-up");
    let child = codex_session(
        dir,
        "trap '' HUP; exec sleep 600",
        &format!("touch '{}'; exec sleep 600", up.display()),
    )
    .process_group(0)
    .spawn()
    .unwrap();
    let (listener, sock) = listen_once_started(dir);
    wait_for(|| up.exists());
    (child, listener, sock)
}

fn hang_up(child: &std::process::Child) {
    let hangup = Command::new("kill")
        .args(["-HUP", "--", &format!("-{}", child.id())])
        .status()
        .unwrap();
    assert!(hangup.success());
}

fn kill_window(mut child: std::process::Child) {
    hang_up(&child);
    child.wait().unwrap();
}

// obligation: CodexAgentLaunch.CodexSessionServer
#[test]
fn a_killed_codex_window_takes_its_server_along() {
    let dir = tempfile::tempdir().unwrap();
    let (child, _listener, _) = open_codex_window(dir.path());
    kill_window(child);
    wait_for(|| server_is_gone(dir.path()));
}

// obligation: CodexAgentLaunch.CodexSessionServer
#[test]
fn hangup_releases_the_codex_server_even_when_the_client_ignores_it() {
    use std::os::unix::process::CommandExt;
    let dir = tempfile::tempdir().unwrap();
    let mut child = codex_session(
        dir.path(),
        "trap '' HUP; exec sleep 600",
        r#"trap '' HUP; read -r line && echo "$line" > "$HOME/window-up"; exec cat"#,
    )
    .stdin(Stdio::piped())
    .process_group(0)
    .spawn()
    .unwrap();
    let (_listener, sock) = listen_once_started(dir.path());
    // Keep the terminal input open until the launcher exits. On test failure
    // dropping the pipe also releases the client.
    let mut input = child.stdin.take().unwrap();
    writeln!(input, "ready").unwrap();
    wait_for(|| {
        std::fs::read_to_string(dir.path().join("window-up")).is_ok_and(|s| s == "ready\n")
    });
    hang_up(&child);
    wait_for(|| child.try_wait().unwrap().is_some());
    wait_for(|| server_is_gone(dir.path()));
    assert!(!sock.exists());
    assert!(codex_link(dir.path()).symlink_metadata().is_err());
}

// obligation: CodexAgentLaunch.CodexSessionServer
#[test]
fn a_window_that_ends_late_leaves_the_resumed_session_its_server() {
    let dir = tempfile::tempdir().unwrap();
    let (old, _old_listener, _) = open_codex_window(dir.path());
    for file in ["window-up", "server.pid"] {
        std::fs::remove_file(dir.path().join(file)).unwrap();
    }
    let (resumed, _listener, sock) = open_codex_window(dir.path());
    kill_window(old);
    assert_eq!(std::fs::read_link(codex_link(dir.path())).unwrap(), sock);
    kill_window(resumed);
}

// obligation: CodexAgentLaunch.CodexSessionSkills
#[test]
fn codex_skills_failure_stops_before_publishing_the_socket_or_opening_a_window() {
    let dir = tempfile::tempdir().unwrap();
    let mut command = codex_session(dir.path(), "exec sleep 600", "exit 0");
    fake_dispatch(dir.path(), 1);
    let child = command.spawn().unwrap();
    let (_listener, sock) = listen_once_started(dir.path());
    let out = child.wait_with_output().unwrap();
    assert!(!out.status.success());
    assert!(!sock.exists());
    assert!(codex_link(dir.path()).symlink_metadata().is_err());
    assert_eq!(
        std::fs::read_to_string(dir.path().join("calls"))
            .unwrap()
            .lines()
            .count(),
        1
    );
}
