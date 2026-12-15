use super::super::plugins::PLUGIN_DIR;
use serde_json::Value;

#[cfg(unix)]
#[path = "../../../tests/common/script_command.rs"]
mod script_command;

fn hook_script() -> &'static str {
    PLUGIN_DIR
        .get_file("hooks/scripts/task-status-hook")
        .expect("task-status-hook must be embedded")
        .contents_utf8()
        .expect("task-status-hook must be UTF-8")
}

#[test]
fn hook_script_is_valid_bash() {
    assert!(hook_script().starts_with("#!/usr/bin/env bash"));
}

#[test]
fn hook_script_handles_all_events() {
    let s = hook_script();
    // PreToolUse and PostToolUse share a case arm (PreToolUse|PostToolUse)
    assert!(s.contains("PreToolUse"), "hook must handle PreToolUse");
    assert!(s.contains("PostToolUse"), "hook must handle PostToolUse");
    assert!(s.contains("Stop)"), "hook must handle Stop");
    assert!(s.contains("Notification)"), "hook must handle Notification");
    assert!(
        s.contains("UserPromptSubmit)"),
        "hook must handle UserPromptSubmit"
    );
    assert!(
        s.contains("SubagentStart") && s.contains("SubagentStop"),
        "hook must handle the subagent lifecycle events"
    );
    assert!(s.contains("SessionStart)"), "hook must handle SessionStart");
}

#[test]
fn hook_script_skips_dispatch_mcp_in_pretooluse() {
    // The PreToolUse handler must read tool_name from the JSON input
    // and skip dispatch MCP tool calls to avoid clobbering review status
    // during wrap-up (task_search and wrap_up would otherwise set running).
    let s = hook_script();
    assert!(
        s.contains("tool_name"),
        "hook must extract tool_name from PreToolUse input"
    );
    assert!(
        s.contains("mcp__dispatch__"),
        "hook must skip mcp__dispatch__ tools in PreToolUse"
    );
}

#[test]
fn hook_script_uses_dispatch_hook_subcommand() {
    let s = hook_script();
    assert!(
        s.contains("dispatch hook"),
        "must use new `dispatch hook` subcommand"
    );
    assert!(s.contains("pre_tool_use"));
    assert!(s.contains("notification"));
    assert!(s.contains("stop"));
    assert!(s.contains("user_prompt_submit"));
    assert!(
        !s.contains("--sub-status"),
        "old --sub-status flag must not appear"
    );
    assert!(
        !s.contains("--needs-input"),
        "deprecated --needs-input flag must not appear"
    );
}

#[test]
fn hook_script_forwards_notification_type_as_kind() {
    // The Notification handler must read `notification_type` from the hook
    // JSON and forward it as `--kind` so the Rust side can classify the
    // notification (raise / clear / ignore) instead of always needs_input.
    let s = hook_script();
    assert!(
        s.contains("notification_type"),
        "hook must extract notification_type from the Notification payload"
    );
    assert!(
        s.contains("--kind"),
        "hook must forward notification_type as the --kind argument"
    );
}

#[test]
fn hook_script_forwards_send_message_calls() {
    // Additive to the PreToolUse|PostToolUse arm, alongside file events:
    // on PostToolUse only, an observed native SendMessage call must
    // forward to `dispatch hook-peer-message` (task #4098) — dispatch
    // never performs the delivery itself.
    let s = hook_script();
    assert!(
        s.contains("hook-peer-message"),
        "hook must forward SendMessage calls to `dispatch hook-peer-message`"
    );
    assert!(
        s.contains("tool_input.to"),
        "must extract the SendMessage tool's `to` field, not `name`"
    );
    assert!(
        s.contains("tool_input.message"),
        "must extract the SendMessage tool's `message` field"
    );
}

#[test]
fn hook_script_never_infers_task_id_from_git_branch() {
    assert!(!hook_script().contains("branch --show-current"));
}

/// Shared scaffolding for tests that run the real `task-status-hook`
/// script under bash: a git repo checked out on `branch`, the embedded
/// script dropped to a real executable file, and a `dispatch` shim on
/// `PATH` that logs its args instead of touching a live database.
/// Returns `(tempdir, repo_dir, script_path, observed_log, path_env)` —
/// the `TempDir` must be kept alive for the paths within it to remain
/// valid.
#[cfg(unix)]
fn spawn_hook_harness(
    branch: &str,
) -> (
    tempfile::TempDir,
    std::path::PathBuf,
    std::path::PathBuf,
    std::path::PathBuf,
    String,
) {
    let tmp = tempfile::tempdir().expect("tempdir");
    let repo = tmp.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    crate::test_git::git(&repo, &["init", "-q", "-b", branch]);
    std::fs::write(repo.join("README"), "x").unwrap();
    crate::test_git::git(&repo, &["add", "."]);
    crate::test_git::git(&repo, &["commit", "-q", "-m", "init"]);

    let script_path = drop_embedded_scripts(tmp.path(), "task-status-hook");

    // Shim `dispatch` on PATH so we can observe the call without invoking
    // the real binary or touching the live database.
    let bin = tmp.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let observed = tmp.path().join("dispatch.log");
    let shim = format!(
        "#!/usr/bin/env bash\necho \"$@\" >> {}\n",
        observed.display()
    );
    let dispatch_shim = bin.join("dispatch");
    crate::test_exec::write_executable(&dispatch_shim, &shim);

    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    (tmp, repo, script_path, observed, path)
}

/// Run `script_path` under bash with `PATH` set to `path_env`, feeding it
/// `payload` on stdin. Panics if the hook exits non-zero.
#[cfg(unix)]
fn invoke_hook(
    script_path: &std::path::Path,
    cwd: &std::path::Path,
    path_env: &str,
    payload: &str,
) {
    use std::io::Write;
    use std::process::Stdio;

    // Supply the launch identity even in subdirectories.
    // The data directory is the test's own: a hook that resolves no task
    // appends to hooks.log there.
    let data_dir = script_path
        .parent()
        .expect("the script sits in the test's temp dir");
    let mut child = script_command::plugin_script_command(script_path, path_env)
        .env("DISPATCH_DATA_DIR", data_dir)
        .env("DISPATCH_TASK_ID", "0194ed5b-f38a-71a7-93fe-7d246f201bae")
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn hook");
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(payload.as_bytes())
        .unwrap();
    assert!(
        child.wait().expect("wait").success(),
        "hook script exited non-zero"
    );
}

#[cfg(unix)]
#[test]
fn hook_resolves_task_id_from_worktree_subdirectory() {
    let (_tmp, repo, script_path, observed, path) = spawn_hook_harness("567-foo");
    let sub = repo.join("sub").join("deep");
    std::fs::create_dir_all(&sub).unwrap();

    let payload = format!(
        r#"{{"cwd":"{}","hook_event_name":"PreToolUse","tool_name":"Read"}}"#,
        sub.display()
    );
    invoke_hook(&script_path, &sub, &path, &payload);

    let log = std::fs::read_to_string(&observed).unwrap_or_default();
    assert!(
        log.contains("hook 0194ed5b-f38a-71a7-93fe-7d246f201bae pre_tool_use"),
        "expected `dispatch hook 0194ed5b-f38a-71a7-93fe-7d246f201bae pre_tool_use` to be invoked from a \
             subdirectory of the worktree; got: {log:?}"
    );
}

#[cfg(unix)]
#[test]
fn hook_dispatches_user_prompt_submit_event() {
    let (_tmp, repo, script_path, observed, path) = spawn_hook_harness("789-bar");

    let payload = format!(
        r#"{{"cwd":"{}","hook_event_name":"UserPromptSubmit","prompt":"hi"}}"#,
        repo.display()
    );
    invoke_hook(&script_path, &repo, &path, &payload);

    let log = std::fs::read_to_string(&observed).unwrap_or_default();
    assert!(
        log.contains("hook 0194ed5b-f38a-71a7-93fe-7d246f201bae user_prompt_submit"),
        "expected `dispatch hook 0194ed5b-f38a-71a7-93fe-7d246f201bae user_prompt_submit` to be invoked; got: {log:?}"
    );
}

/// An agent that opens Claude Code's AskUserQuestion dialog is blocked on a
/// human, but Claude Code raises no Notification hook for it — so without
/// this translation the task keeps a fresh activity stamp and reads as
/// Active for as long as the question goes unanswered. That is how an agent
/// waiting on the /wrap-up question stalled unnoticed (task #4505).
#[cfg(unix)]
#[test]
fn hook_raises_needs_input_when_the_agent_opens_a_question_dialog() {
    let (_tmp, repo, script_path, observed, path) = spawn_hook_harness("4505-askq");

    let payload = format!(
        r#"{{"cwd":"{}","hook_event_name":"PreToolUse","tool_name":"AskUserQuestion"}}"#,
        repo.display()
    );
    invoke_hook(&script_path, &repo, &path, &payload);

    let log = std::fs::read_to_string(&observed).unwrap_or_default();
    assert!(
        log.contains(
            "hook 0194ed5b-f38a-71a7-93fe-7d246f201bae notification --kind elicitation_dialog"
        ),
        "a PreToolUse for AskUserQuestion must be forwarded as an \
             elicitation_dialog notification so the task shows needs_input; \
             got: {log:?}"
    );
    // The activity stamp still goes out, and must land *before* the raise:
    // last_notification_at has to end up newer than last_pre_tool_use_at or
    // the tick classifier reclassifies the block as Active.
    let pre_tool_use_line = log
        .lines()
        .position(|l| l.trim() == "hook 0194ed5b-f38a-71a7-93fe-7d246f201bae pre_tool_use")
        .expect("the ordinary activity signal must still be sent");
    let raise_line = log
        .lines()
        .position(|l| l.contains("notification --kind elicitation_dialog"))
        .expect("checked above");
    assert!(
        pre_tool_use_line < raise_line,
        "the activity stamp must precede the raise, or the raise is \
             immediately overwritten; got: {log:?}"
    );
}

/// The answer arrives as the same tool's PostToolUse. Its ordinary activity
/// stamp is what clears the block, so re-raising there would leave the task
/// stuck in needs_input after the human already answered.
#[cfg(unix)]
#[test]
fn hook_does_not_re_raise_when_the_question_is_answered() {
    let (_tmp, repo, script_path, observed, path) = spawn_hook_harness("4506-askq");

    let payload = format!(
        r#"{{"cwd":"{}","hook_event_name":"PostToolUse","tool_name":"AskUserQuestion"}}"#,
        repo.display()
    );
    invoke_hook(&script_path, &repo, &path, &payload);

    let log = std::fs::read_to_string(&observed).unwrap_or_default();
    assert!(
        !log.contains("notification"),
        "PostToolUse for AskUserQuestion is the answer arriving, not a new \
             block — it must not raise; got: {log:?}"
    );
    assert!(
        log.contains("hook 0194ed5b-f38a-71a7-93fe-7d246f201bae pre_tool_use"),
        "PostToolUse must still stamp activity, which is what clears the \
             block; got: {log:?}"
    );
}

#[cfg(unix)]
#[test]
fn hook_forwards_notification_kind_from_payload() {
    let (_tmp, repo, script_path, observed, path) = spawn_hook_harness("789-notif");

    // With notification_type present -> forwarded as --kind.
    invoke_hook(
        &script_path,
        &repo,
        &path,
        r#"{"cwd":".","hook_event_name":"Notification","notification_type":"auth_success"}"#,
    );
    // Without notification_type -> plain notification, no --kind.
    invoke_hook(
        &script_path,
        &repo,
        &path,
        r#"{"cwd":".","hook_event_name":"Notification"}"#,
    );

    let log = std::fs::read_to_string(&observed).unwrap_or_default();
    assert!(
        log.contains("hook 0194ed5b-f38a-71a7-93fe-7d246f201bae notification --kind auth_success"),
        "expected notification_type forwarded as --kind; got: {log:?}"
    );
    assert!(
        log.lines().any(|l| l.trim() == "hook 0194ed5b-f38a-71a7-93fe-7d246f201bae notification"),
        "expected a plain `hook 0194ed5b-f38a-71a7-93fe-7d246f201bae notification` when notification_type absent; got: {log:?}"
    );
}

#[cfg(unix)]
#[test]
fn hook_skips_dispatch_mcp_tools_on_post_tool_use() {
    let (_tmp, repo, script_path, observed, path) = spawn_hook_harness("118-tree");
    let payload = format!(
        r#"{{"cwd":"{}","hook_event_name":"PostToolUse","tool_name":"mcp__dispatch__get_task","tool_input":{{}}}}"#,
        repo.display()
    );
    invoke_hook(&script_path, &repo, &path, &payload);

    let log = std::fs::read_to_string(&observed).unwrap_or_default();
    assert!(
        !log.contains("hook 0194ed5b-f38a-71a7-93fe-7d246f201bae pre_tool_use"),
        "mcp__dispatch__ tools must still be skipped entirely; got: {log:?}"
    );
    assert!(
        log.trim().is_empty(),
        "the early exit must precede every PostToolUse observer; got: {log:?}"
    );
}

#[cfg(unix)]
#[test]
fn hook_forwards_send_message_on_post_tool_use() {
    let (_tmp, repo, script_path, observed, path) = spawn_hook_harness("119-tree");
    let payload = format!(
        r#"{{"cwd":"{}","hook_event_name":"PostToolUse","tool_name":"SendMessage","tool_input":{{"to":"task-42","message":"hello sibling"}}}}"#,
        repo.display()
    );
    invoke_hook(&script_path, &repo, &path, &payload);

    let log = std::fs::read_to_string(&observed).unwrap_or_default();
    assert!(
        log.contains("hook-peer-message 0194ed5b-f38a-71a7-93fe-7d246f201bae --target task-42 --body=hello sibling"),
        "expected hook-peer-message forwarded for SendMessage; got: {log:?}"
    );
    assert!(
        log.contains("hook 0194ed5b-f38a-71a7-93fe-7d246f201bae pre_tool_use"),
        "pre_tool_use must still fire on PostToolUse for SendMessage; got: {log:?}"
    );
}

/// A send that reached nobody comes back with `success: false`; the hook
/// forwards it as undelivered so the board can tell the sender how to wake
/// the target (`agent-health.allium: UndeliveredPeerMessage`). Claude Code
/// may hand the tool response over as the object or as its JSON text.
#[cfg(unix)]
#[test]
fn hook_forwards_a_failed_send_message_as_undelivered() {
    for (n, response) in [
        (
            "122",
            r#"{"success":false,"message":"No agent named 'ada' is reachable."}"#.to_string(),
        ),
        (
            "123",
            serde_json::to_string(
                r#"{"success":false,"message":"No agent named 'ada' is reachable."}"#,
            )
            .unwrap(),
        ),
    ] {
        let (_tmp, repo, script_path, observed, path) =
            spawn_hook_harness(&format!("{n}-undelivered"));
        let payload = format!(
            r#"{{"cwd":"{}","hook_event_name":"PostToolUse","tool_name":"SendMessage","tool_input":{{"to":"ada","message":"hello"}},"tool_response":{response}}}"#,
            repo.display()
        );
        invoke_hook(&script_path, &repo, &path, &payload);

        let log = std::fs::read_to_string(&observed).unwrap_or_default();
        assert!(
            log.contains(
                "hook-peer-message 0194ed5b-f38a-71a7-93fe-7d246f201bae --target ada --body=hello --undelivered"
            ),
            "a failed send must be forwarded as undelivered; got: {log:?}"
        );
    }
}

#[cfg(unix)]
#[test]
fn hook_does_not_mark_a_delivered_send_message_undelivered() {
    let (_tmp, repo, script_path, observed, path) = spawn_hook_harness("124-delivered");
    let payload = format!(
        r#"{{"cwd":"{}","hook_event_name":"PostToolUse","tool_name":"SendMessage","tool_input":{{"to":"ada","message":"hello"}},"tool_response":{{"success":true}}}}"#,
        repo.display()
    );
    invoke_hook(&script_path, &repo, &path, &payload);

    let log = std::fs::read_to_string(&observed).unwrap_or_default();
    assert!(
        log.contains(
            "hook-peer-message 0194ed5b-f38a-71a7-93fe-7d246f201bae --target ada --body=hello"
        ),
        "got: {log:?}"
    );
    assert!(!log.contains("--undelivered"), "got: {log:?}");
}

#[cfg(unix)]
#[test]
fn hook_does_not_forward_send_message_on_pre_tool_use() {
    let (_tmp, repo, script_path, observed, path) = spawn_hook_harness("120-tree");
    let payload = format!(
        r#"{{"cwd":"{}","hook_event_name":"PreToolUse","tool_name":"SendMessage","tool_input":{{"to":"task-42","message":"hello"}}}}"#,
        repo.display()
    );
    invoke_hook(&script_path, &repo, &path, &payload);

    let log = std::fs::read_to_string(&observed).unwrap_or_default();
    assert!(log.contains("hook 0194ed5b-f38a-71a7-93fe-7d246f201bae pre_tool_use"));
    assert!(
        !log.contains("hook-peer-message"),
        "hook-peer-message must not fire on PreToolUse; got: {log:?}"
    );
}

#[cfg(unix)]
#[test]
fn hook_does_not_forward_send_message_when_to_missing() {
    let (_tmp, repo, script_path, observed, path) = spawn_hook_harness("121-tree");
    let payload = format!(
        r#"{{"cwd":"{}","hook_event_name":"PostToolUse","tool_name":"SendMessage","tool_input":{{"message":"hello"}}}}"#,
        repo.display()
    );
    invoke_hook(&script_path, &repo, &path, &payload);

    let log = std::fs::read_to_string(&observed).unwrap_or_default();
    assert!(log.contains("hook 0194ed5b-f38a-71a7-93fe-7d246f201bae pre_tool_use"));
    assert!(
        !log.contains("hook-peer-message"),
        "malformed payload (missing to) must be skipped, not forwarded; got: {log:?}"
    );
}

#[cfg(unix)]
#[test]
fn hook_forwards_subagent_start_and_stop() {
    for (event, verb) in [("SubagentStart", "start"), ("SubagentStop", "stop")] {
        let (_tmp, repo, script_path, observed, path_env) =
            spawn_hook_harness(&format!("221-sub-{verb}"));
        let payload = format!(
            r#"{{"cwd":"{}","hook_event_name":"{event}","agent_id":"sub_01ABC","session_id":"sess_9"}}"#,
            repo.display()
        );
        invoke_hook(&script_path, &repo, &path_env, &payload);

        let log = std::fs::read_to_string(&observed).unwrap_or_default();
        assert!(
            log.contains("hook-subagent 0194ed5b-f38a-71a7-93fe-7d246f201bae ")
                && log.contains(verb)
                && log.contains("--agent-id sub_01ABC")
                && log.contains("--session-id sess_9"),
            "expected {event} forwarded as {verb}; got: {log:?}"
        );
    }
}

#[cfg(unix)]
#[test]
fn hook_forwards_session_start_as_clear() {
    let (_tmp, repo, script_path, observed, path_env) = spawn_hook_harness("222-sess");
    let payload = format!(
        r#"{{"cwd":"{}","hook_event_name":"SessionStart","session_id":"sess_9"}}"#,
        repo.display()
    );
    invoke_hook(&script_path, &repo, &path_env, &payload);

    let log = std::fs::read_to_string(&observed).unwrap_or_default();
    assert!(
        log.contains("hook-subagent 0194ed5b-f38a-71a7-93fe-7d246f201bae clear"),
        "SessionStart must clear the task's subagent entries; got: {log:?}"
    );
}

#[cfg(unix)]
#[test]
fn hook_raises_needs_input_when_a_person_interrupts_the_turn() {
    let (_tmp, repo, script_path, observed, path_env) = spawn_hook_harness("224-esc");
    let payload = format!(
        r#"{{"cwd":"{}","hook_event_name":"Interrupt","source":"user","reason":"stop","via":"terminal"}}"#,
        repo.display()
    );
    invoke_hook(&script_path, &repo, &path_env, &payload);

    let log = std::fs::read_to_string(&observed).unwrap_or_default();
    assert!(
        log.contains("hook 0194ed5b-f38a-71a7-93fe-7d246f201bae notification --kind interrupt"),
        "a person's interrupt must raise needs_input; got: {log:?}"
    );
}

#[cfg(unix)]
#[test]
fn hook_reports_nothing_when_a_session_or_the_system_interrupts() {
    for source in ["session", "system"] {
        let (_tmp, repo, script_path, observed, path_env) = spawn_hook_harness("225-esc");
        let payload = format!(
            r#"{{"cwd":"{}","hook_event_name":"Interrupt","source":"{source}","reason":"stop"}}"#,
            repo.display()
        );
        invoke_hook(&script_path, &repo, &path_env, &payload);

        let log = std::fs::read_to_string(&observed).unwrap_or_default();
        assert!(
            log.is_empty(),
            "source {source}: expected no call; got: {log:?}"
        );
    }
}

#[cfg(unix)]
#[test]
fn hook_forwards_the_session_state() {
    for (status, expected) in [
        (
            "busy",
            "hook 0194ed5b-f38a-71a7-93fe-7d246f201bae session_busy",
        ),
        (
            "idle",
            "hook 0194ed5b-f38a-71a7-93fe-7d246f201bae session_idle",
        ),
        (
            "waiting",
            "hook 0194ed5b-f38a-71a7-93fe-7d246f201bae session_idle",
        ),
    ] {
        let (_tmp, repo, script_path, observed, path_env) = spawn_hook_harness("226-state");
        let payload = format!(
            r#"{{"cwd":"{}","hook_event_name":"SessionState","status":"{status}"}}"#,
            repo.display()
        );
        invoke_hook(&script_path, &repo, &path_env, &payload);

        let log = std::fs::read_to_string(&observed).unwrap_or_default();
        assert!(
            log.contains(expected),
            "status {status}: expected {expected:?}; got: {log:?}"
        );
    }
}

#[cfg(unix)]
#[test]
fn hook_ignores_subagent_event_without_agent_id() {
    let (_tmp, repo, script_path, observed, path_env) = spawn_hook_harness("223-noid");
    let payload = format!(
        r#"{{"cwd":"{}","hook_event_name":"SubagentStart","session_id":"sess_9"}}"#,
        repo.display()
    );
    invoke_hook(&script_path, &repo, &path_env, &payload);

    let log = std::fs::read_to_string(&observed).unwrap_or_default();
    assert!(
        !log.contains("hook-subagent"),
        "a payload with no agent_id must be a silent no-op; got: {log:?}"
    );
}

#[cfg(unix)]
#[test]
fn subagent_events_do_not_stamp_activity() {
    // SubagentStart/Stop are not tool calls. Stamping last_pre_tool_use_at
    // from them would mask a genuinely idle agent.
    let (_tmp, repo, script_path, observed, path_env) = spawn_hook_harness("224-noact");
    let payload = format!(
        r#"{{"cwd":"{}","hook_event_name":"SubagentStart","agent_id":"a1","session_id":"s1"}}"#,
        repo.display()
    );
    invoke_hook(&script_path, &repo, &path_env, &payload);

    let log = std::fs::read_to_string(&observed).unwrap_or_default();
    assert!(
        !log.contains("hook 0194ed5b-f38a-71a7-93fe-7d246f201bae pre_tool_use"),
        "subagent lifecycle events must not fire the activity signal; got: {log:?}"
    );
}

/// Install the embedded plugin under `dir` as the installer does, and return
/// the path of the hook script `name`. Its own folder: the installer removes
/// whatever else it finds there.
#[cfg(unix)]
fn drop_embedded_scripts(dir: &std::path::Path, name: &str) -> std::path::PathBuf {
    let plugin = dir.join("plugin");
    super::super::plugins::install_plugin_in(&plugin).expect("install the plugin");
    plugin.join("hooks/scripts").join(name)
}

fn pr_gate_hook_script() -> &'static str {
    PLUGIN_DIR
        .get_file("hooks/scripts/pr-gate-hook")
        .expect("pr-gate-hook must be embedded")
        .contents_utf8()
        .expect("pr-gate-hook must be UTF-8")
}

fn hooks_json_value() -> Value {
    let content = PLUGIN_DIR
        .get_file("hooks/hooks.json")
        .expect("hooks.json must be embedded")
        .contents_utf8()
        .expect("hooks.json must be UTF-8");
    serde_json::from_str(content).expect("hooks.json is invalid JSON")
}

fn hook_commands_for_event<'a>(value: &'a Value, event: &str) -> Vec<&'a str> {
    value["hooks"][event][0]["hooks"]
        .as_array()
        .expect("hooks array")
        .iter()
        .filter_map(|h| h["command"].as_str())
        .collect()
}

#[test]
fn pr_gate_hook_is_valid_bash() {
    assert!(pr_gate_hook_script().starts_with("#!/usr/bin/env bash"));
}

#[test]
fn pr_gate_hook_matches_gh_pr_create_and_calls_gate() {
    let s = pr_gate_hook_script();
    assert!(
        s.contains("gh pr create"),
        "must match gh pr create commands"
    );
    assert!(s.contains("pr-gate"), "must call `dispatch pr-gate`");
    assert!(
        s.contains("tool_input") || s.contains(".command"),
        "must read the Bash command from the hook JSON"
    );
}

#[test]
fn hooks_json_registers_pr_gate_hook() {
    let value = hooks_json_value();
    let commands = hook_commands_for_event(&value, "PreToolUse");
    assert!(
        commands.iter().any(|c| c.contains("task-status-hook")),
        "existing task-status-hook must remain registered"
    );
    assert!(
        commands.iter().any(|c| c.contains("pr-gate-hook")),
        "pr-gate-hook must be registered under PreToolUse"
    );
}

/// `PrBodyEditorFinished` in `docs/specs/pr-workflow.allium`: the gate
/// learns of the editor's run from SubagentStop.
#[test]
fn hooks_json_registers_pr_gate_hook_on_subagent_stop() {
    let value = hooks_json_value();
    let commands = hook_commands_for_event(&value, "SubagentStop");
    assert!(commands.iter().any(|c| c.contains("task-status-hook")));
    assert!(
        commands.iter().any(|c| c.contains("pr-gate-hook")),
        "pr-gate-hook must be registered under SubagentStop"
    );
}

#[cfg(unix)]
#[test]
fn pr_gate_hook_invokes_gate_only_for_gh_pr_create() {
    use std::io::Write;
    use std::process::Stdio;

    let tmp = tempfile::tempdir().expect("tempdir");
    let repo = tmp.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    crate::test_git::git(&repo, &["init", "-q", "-b", "321-pr"]);
    std::fs::write(repo.join("README"), "x").unwrap();
    crate::test_git::git(&repo, &["add", "."]);
    crate::test_git::git(&repo, &["commit", "-q", "-m", "init"]);

    let script_path = drop_embedded_scripts(tmp.path(), "pr-gate-hook");

    // Shim `dispatch` on PATH (exit 0 so the script doesn't abort on block).
    let bin = tmp.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let observed = tmp.path().join("dispatch.log");
    let shim = format!(
        "#!/usr/bin/env bash\necho \"$@\" >> {}\n",
        observed.display()
    );
    let dispatch_shim = bin.join("dispatch");
    crate::test_exec::write_executable(&dispatch_shim, &shim);
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );

    let invoke = |payload: &str| {
        let mut child = script_command::plugin_script_command(&script_path, &path)
            .env("DISPATCH_TASK_ID", "0194ed5b-f38a-71a7-93fe-7d246f201bae")
            .current_dir(&repo)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn hook");
        child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(payload.as_bytes())
            .unwrap();
        let _ = child.wait().expect("wait");
    };

    // Matching command -> gate invoked.
    invoke(&format!(
        r#"{{"cwd":"{}","hook_event_name":"PreToolUse","tool_name":"Bash","tool_input":{{"command":"gh pr create --draft"}}}}"#,
        repo.display()
    ));
    // Non-matching command -> gate NOT invoked.
    invoke(&format!(
        r#"{{"cwd":"{}","hook_event_name":"PreToolUse","tool_name":"Bash","tool_input":{{"command":"gh pr view"}}}}"#,
        repo.display()
    ));

    let log = std::fs::read_to_string(&observed).unwrap_or_default();
    assert!(
        log.contains("pr-gate 0194ed5b-f38a-71a7-93fe-7d246f201bae"),
        "expected `dispatch pr-gate 0194ed5b-f38a-71a7-93fe-7d246f201bae` for gh pr create; got: {log:?}"
    );
    assert_eq!(
        log.matches("pr-gate").count(),
        1,
        "gate must fire only for gh pr create, not gh pr view; got: {log:?}"
    );
}

#[test]
fn hooks_json_is_valid() {
    let value = hooks_json_value();
    assert!(
        value["hooks"].is_object(),
        "missing top-level hooks wrapper"
    );
    assert!(
        value["hooks"]["PreToolUse"].is_array(),
        "missing PreToolUse"
    );
    assert!(
        value["hooks"]["PostToolUse"].is_array(),
        "missing PostToolUse"
    );
    assert!(value["hooks"]["Stop"].is_array(), "missing Stop");
    assert!(
        value["hooks"]["Notification"].is_array(),
        "missing Notification"
    );
    assert!(
        value["hooks"]["UserPromptSubmit"].is_array(),
        "missing UserPromptSubmit"
    );
    assert!(
        value["hooks"]["SubagentStart"].is_array(),
        "missing SubagentStart"
    );
    assert!(
        value["hooks"]["SubagentStop"].is_array(),
        "missing SubagentStop"
    );
    assert!(
        value["hooks"]["SessionStart"].is_array(),
        "missing SessionStart"
    );
}

#[test]
fn session_start_hook_excludes_compact_and_fork_sources() {
    // Claude Code's SessionStart `source` values are startup, resume,
    // clear, compact and fork. Only the first three mean "the previous
    // turn is over and any subagent rows left behind are dead".
    //
    //   compact — fires on *auto* compaction too, in the middle of a live
    //             fan-out. Clearing there wipes a genuine live count that
    //             session fencing cannot restore: the still-running
    //             subagents share this session id, so their eventual
    //             SubagentStops are no-op deletes.
    //   fork    — a fork is a different session; wiping the original's
    //             count from it is simply wrong.
    //
    // Matching on the three safe sources is what keeps that from
    // regressing, so pin the matcher rather than merely the registration.
    let value = hooks_json_value();
    let matcher = value["hooks"]["SessionStart"][0]["matcher"]
        .as_str()
        .expect("SessionStart entry must carry a matcher");
    assert_eq!(
        matcher, "startup|resume|clear",
        "SessionStart must not fire on compact or fork"
    );
}

#[test]
fn hooks_json_registers_user_prompt_submit_hook() {
    let value = hooks_json_value();
    let commands = hook_commands_for_event(&value, "UserPromptSubmit");
    assert!(
        commands.iter().any(|c| c.contains("task-status-hook")),
        "task-status-hook must be registered under UserPromptSubmit"
    );
}

#[test]
fn hooks_json_registers_interrupt_hook() {
    let value = hooks_json_value();
    let commands = hook_commands_for_event(&value, "Interrupt");
    assert!(
        commands.iter().any(|c| c.contains("task-status-hook")),
        "task-status-hook must be registered under Interrupt"
    );
}

#[test]
fn hooks_json_registers_post_tool_use_hook() {
    // PostToolUse must register task-status-hook so activity timestamps
    // are refreshed after every tool call — catching activity between
    // chained sub-agent invocations that would otherwise expire the
    // 10-minute active threshold.
    let value = hooks_json_value();
    let commands = hook_commands_for_event(&value, "PostToolUse");
    assert!(
        commands.iter().any(|c| c.contains("task-status-hook")),
        "task-status-hook must be registered under PostToolUse"
    );
}

/// macOS ships bash 3.2, where expanding an empty array under `set -u` is an
/// "unbound variable" error. The delivered-send path leaves `MSG_FLAGS` empty,
/// so the expansion must use the `${arr[@]+...}` guard. Comments are stripped
/// so prose quoting the guard cannot satisfy the assertion.
#[test]
fn hook_guards_empty_msg_flags_expansion_for_bash_3_2() {
    let code: String = hook_script()
        .lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        code.contains(r#"${MSG_FLAGS[@]+"${MSG_FLAGS[@]}"}"#),
        "MSG_FLAGS must expand with the bash 3.2-safe guard"
    );
}

/// A message body starting with `-` must reach dispatch as a value, not a flag.
#[cfg(unix)]
#[test]
fn hook_passes_a_dash_leading_body_as_a_value() {
    let (_tmp, repo, script_path, observed, path) = spawn_hook_harness("125-tree");
    let payload = format!(
        r#"{{"cwd":"{}","hook_event_name":"PostToolUse","tool_name":"SendMessage","tool_input":{{"to":"ada","message":"--help me"}},"tool_response":{{"success":true}}}}"#,
        repo.display()
    );
    invoke_hook(&script_path, &repo, &path, &payload);
    let log = std::fs::read_to_string(&observed).unwrap_or_default();
    assert!(
        log.contains("--body=--help me"),
        "body must be bound with --body=; got: {log:?}"
    );
}

#[cfg(unix)]
#[test]
fn codex_hook_reports_a_turn_and_gates_only_pr_creation() {
    use std::io::Write;
    let (tmp, repo, script, log, path) = spawn_hook_harness("99-unrelated");
    let hook = script.with_file_name("codex-hook");
    // Make the board's first-attempt reminder visible as Codex's block code.
    crate::test_exec::write_executable(
        &tmp.path().join("bin/dispatch"),
        &format!(
            "#!/bin/bash\necho \"$@\" >> '{}'\nif [[ $1 == pr-gate ]]; then exit 2; fi\n",
            log.display()
        ),
    );
    let fire = |event: &str, cmd: &str| {
        let payload = serde_json::json!({"hook_event_name":event, "session_id":"abc-123","tool_name":"Bash","tool_input":{"command":cmd}});
        let mut child = script_command::plugin_script_command(&hook, &path)
            .current_dir(&repo)
            .env("DISPATCH_TASK_ID", "0194ed5b-f38a-71a7-93fe-7d246f201bae")
            .env("HOME", tmp.path())
            .env(
                "DISPATCH_SESSION_ID",
                "0194ed5b-f38a-71a7-93fe-7d246f201bac",
            )
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        write!(child.stdin.take().unwrap(), "{payload}").unwrap();
        let expected = if cmd.starts_with("gh pr create") {
            2
        } else {
            0
        };
        assert_eq!(child.wait().unwrap().code(), Some(expected));
    };
    fire("SessionStart", "");
    assert_eq!(
        std::fs::read_to_string(repo.join(".git/dispatch-codex-session"))
            .unwrap()
            .trim(),
        "abc-123"
    );
    fire("UserPromptSubmit", "");
    fire("PreToolUse", "echo 'gh pr create'");
    fire("PermissionRequest", "");
    fire("PostToolUse", "");
    fire("PreToolUse", "gh pr create --title title");
    fire("Stop", "");
    assert_eq!(
        std::fs::read_to_string(log)
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        [
            "hook-subagent 0194ed5b-f38a-71a7-93fe-7d246f201bae clear",
            "hook 0194ed5b-f38a-71a7-93fe-7d246f201bae user_prompt_submit",
            "hook 0194ed5b-f38a-71a7-93fe-7d246f201bae session_busy",
            "hook 0194ed5b-f38a-71a7-93fe-7d246f201bae pre_tool_use",
            "hook 0194ed5b-f38a-71a7-93fe-7d246f201bae notification --kind permission_prompt",
            "hook 0194ed5b-f38a-71a7-93fe-7d246f201bae pre_tool_use",
            "hook 0194ed5b-f38a-71a7-93fe-7d246f201bae pre_tool_use",
            "pr-gate 0194ed5b-f38a-71a7-93fe-7d246f201bae",
            "hook 0194ed5b-f38a-71a7-93fe-7d246f201bae session_idle",
            "hook 0194ed5b-f38a-71a7-93fe-7d246f201bae stop"
        ]
    );
}

// obligation: surface-actor.OrchestratorHooks
#[cfg(unix)]
#[test]
fn codex_orchestrator_binds_and_only_reports_its_own_stop() {
    use std::io::Write;
    let (tmp, _, script, log, path) = spawn_hook_harness("unrelated");
    let key = "0194ed5b-f38a-71a7-93fe-7d246f201bac";
    for (event, child) in [
        ("SessionStart", ""),
        ("SessionStart", "child"),
        ("UserPromptSubmit", ""),
        ("PermissionRequest", ""),
        ("Stop", "child"),
        ("Stop", ""),
    ] {
        let payload = serde_json::json!({"hook_event_name":event, "session_id":format!("thread-{child}"),"agent_id":child});
        let mut proc =
            script_command::plugin_script_command(&script.with_file_name("codex-hook"), &path)
                .current_dir(tmp.path())
                .env_remove("DISPATCH_TASK_ID")
                .env("DISPATCH_ORCHESTRATOR", "eve")
                .env("HOME", tmp.path())
                .env("DISPATCH_SESSION_ID", key)
                .stdin(std::process::Stdio::piped())
                .spawn()
                .unwrap();
        write!(proc.stdin.take().unwrap(), "{payload}").unwrap();
        assert!(proc.wait().unwrap().success());
    }
    assert_eq!(
        std::fs::read_to_string(tmp.path().join(".local/state/dispatch/bindings").join(key))
            .unwrap(),
        "thread-\n"
    );
    assert_eq!(
        std::fs::read_to_string(log).unwrap(),
        "hook-orchestrator eve stop\n"
    );
}
