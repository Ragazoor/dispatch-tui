//! A Codex model launches its agent on Codex CLI (`dispatch.allium:
//! CodexAgentLaunch`, `CodexApprovalLevel`,
//! `ResumeNeedsASessionOfTheModelsHarness`).

use super::*;
use crate::models::TaskModel;

const LEVEL: &str = r#"-c 'approval_policy="on-request"' -c 'approvals_reviewer="auto_review"' -c 'default_permissions="dispatch"' -c 'permissions.dispatch={extends=":workspace",network={enabled=true}}' -c 'model="gpt-6.3-astra"' -c "#;

const SESSION: &str = "~/.claude/plugins/local/dispatch/hooks/scripts/codex-session codex";

fn codex_task(repo_path: &str) -> Task {
    let mut task = make_task(repo_path);
    task.model = Some(TaskModel::Gpt63Astra);
    task
}

/// A dispatch script's runner with the Dispatch skills installed in `home`.
fn codex_runner(home: &std::path::Path) -> MockProcessRunner {
    crate::setup::codex_skills::install_fixture(home);
    DispatchScript::dispatch().runner().with_codex_home(home)
}

fn dispatch_codex(mock: &MockProcessRunner, repo_path: &str) -> String {
    dispatch_agent(&codex_task(repo_path), "atlas", mock, mock, None).unwrap();
    let calls = mock.recorded_calls();
    find_call_arg(
        &calls,
        DispatchScript::dispatch().index_of(Step::SendKeysLiteral),
        "codex",
    )
}

fn assert_no_agent_view_override(mock: &MockProcessRunner) {
    for call in mock.flattened_calls() {
        assert!(!call.contains("CLAUDE_CODE_DISABLE_AGENT_VIEW"), "{call}");
    }
}

// obligation: AgentLaunchCommand.ManagedClaudeSessionsDisableAgentView
#[test]
fn a_codex_task_launches_codex_with_its_model_and_the_prompt_as_first_message() {
    let (dir, repo_path, _worktree) =
        make_test_repo_with_worktree("0194ed5b-f38a-71a7-93fe-7d246f201bae-fix-bug");
    let mock =
        codex_runner(dir.path()).with_claude_json(claude_json_with_dispatch_entry(dir.path()));

    let launch = dispatch_codex(&mock, &repo_path);
    assert_no_agent_view_override(&mock);
    let home = format!("CODEX_HOME={}", dir.path().display());
    assert!(mock
        .recorded_calls()
        .iter()
        .any(|(_, args)| args.contains(&home)));

    assert!(launch.starts_with(&format!("bash -c 'prompt=$(cat .claude-prompt) && rm -f .claude-prompt && \"$0\" \"$@\" -- \"$prompt\"' {SESSION} 20 {LEVEL}")), "got: {launch}");
    assert!(
        launch.contains(" -m gpt-6.3-astra -c notice.hide_rate_limit_model_nudge=true -c "),
        "got: {launch}"
    );
    assert!(
        launch.contains("-c plugins.dispatch@dispatch-local.enabled=true"),
        "{launch}"
    );
    assert!(!launch.contains("daemon"), "got: {launch}");
    let trust = crate::process::shell_quote(&format!(
        "projects={{\"{repo_path}\"={{trust_level=\"trusted\"}}}}"
    ));
    assert_eq!(
        launch.matches(&trust).count(),
        2,
        "the server and the window each need {trust}: {launch}"
    );
    let headers = crate::process::shell_quote(
        r#"mcp_servers.dispatch.http_headers={"X-Caller-Session-Id"="0194ed5b-f38a-71a7-93fe-7d246f201baf"}"#,
    );
    assert!(launch.contains(&headers), "missing {headers}: {launch}");
    assert!(
        launch.contains("'mcp_servers.dispatch.url=\"http://"),
        "got: {launch}"
    );
}

#[test]
fn a_codex_launch_that_fails_its_home_check_touches_nothing() {
    let stale = tempfile::tempdir().unwrap();
    for (home, reason) in [
        (None, "no Codex home"),
        (Some(stale.path()), "missing Codex skills"),
    ] {
        for launch in [dispatch_agent, quick_dispatch_agent, research_agent] {
            let (_dir, repo, _worktree) =
                make_test_repo_with_worktree("0194ed5b-f38a-71a7-93fe-7d246f201bae-fix-bug");
            let mut mock = DispatchScript::dispatch().runner();
            if let Some(home) = home {
                mock = mock.with_codex_home(home);
            }

            let why = launch(&codex_task(&repo), "atlas", &mock, &mock, None)
                .unwrap_err()
                .to_string();

            assert!(why.contains(reason), "{why}");
            assert!(
                mock.recorded_calls().is_empty(),
                "{:?}",
                mock.recorded_calls()
            );
        }
    }
}

#[test]
fn a_codex_resume_with_stale_skills_opens_no_window() {
    let (_dir, worktree_path) = make_test_repo();
    let home = codex_home_with_a_session_in(&worktree_path);
    std::fs::remove_dir_all(home.path().join("plugins")).unwrap();
    let mock = DispatchScript::resume()
        .runner()
        .with_codex_home(home.path());

    let why = resume_codex(&mock, &worktree_path, None)
        .unwrap_err()
        .to_string();

    assert!(why.contains("missing Codex skills"), "{why}");
    assert!(!mock
        .recorded_calls()
        .iter()
        .any(|(_, args)| args.contains(&"new-window".to_string())));
}

#[test]
fn a_codex_launch_carries_none_of_claude_codes_flags() {
    let (dir, repo_path, _worktree) =
        make_test_repo_with_worktree("0194ed5b-f38a-71a7-93fe-7d246f201bae-fix-bug");
    let mock =
        codex_runner(dir.path()).with_claude_json(claude_json_with_dispatch_entry(dir.path()));

    let launch = dispatch_codex(&mock, &repo_path);

    for flag in [
        "--plugin-dir",
        "--settings",
        "--name",
        "--model",
        "--mcp-config",
    ] {
        assert!(!launch.contains(flag), "{flag} reached codex: {launch}");
    }
}

#[test]
fn a_codex_launch_with_no_dispatch_entry_goes_without_the_mcp_server() {
    let (dir, repo_path, _worktree) =
        make_test_repo_with_worktree("0194ed5b-f38a-71a7-93fe-7d246f201bae-fix-bug");
    let mock = codex_runner(dir.path());

    let launch = dispatch_codex(&mock, &repo_path);

    assert!(!launch.contains("mcp_servers"), "got: {launch}");
    assert!(
        launch.contains(&format!(" codex 16 {LEVEL}")),
        "got: {launch}"
    );
}

#[test]
fn a_codex_task_launches_the_runners_codex_binary() {
    let (dir, repo_path, _worktree) =
        make_test_repo_with_worktree("0194ed5b-f38a-71a7-93fe-7d246f201bae-fix-bug");
    let mock = codex_runner(dir.path()).with_agent_binaries(AgentBinaries::stub());

    let launch = dispatch_codex(&mock, &repo_path);

    assert!(
        launch.contains("/codex-session /stub/bin/codex-stub 16 "),
        "got: {launch}"
    );
}

/// A Codex session store holding one session that ran in `cwd`.
fn codex_home_with_a_session_in(cwd: &str) -> tempfile::TempDir {
    let home = tempfile::tempdir().unwrap();
    crate::setup::codex_skills::install_fixture(home.path());
    let day = home.path().join("sessions/2026/12/14");
    std::fs::create_dir_all(&day).unwrap();
    std::fs::write(
        day.join("rollout-2026-12-14T10-00-00-0199aaaa-bbbb.jsonl"),
        format!(
            "{}\n",
            serde_json::json!({
                "timestamp": "2026-12-14T10:00:00Z",
                "type": "session_meta",
                "payload": {"id": "0199aaaa-bbbb", "cwd": cwd}
            })
        ),
    )
    .unwrap();
    home
}

fn resume_codex(
    mock: &MockProcessRunner,
    worktree_path: &str,
    message: Option<&str>,
) -> anyhow::Result<crate::models::ResumeResult> {
    resume_agent_with_message(
        (
            TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f201bae),
            crate::models::DispatchSessionId(0x0194ed5b_f38a_71a7_93fe_7d246f201baf),
        ),
        None,
        "atlas",
        crate::models::AgentChoices {
            model: TaskModel::Gpt63Astra,
            code_mode_off: false,
        },
        worktree_path,
        message,
        mock,
    )
}

// obligation: AgentLaunchCommand.ManagedClaudeSessionsDisableAgentView
#[test]
fn a_legacy_codex_resume_names_the_only_user_session() {
    let (_dir, worktree_path) = make_test_repo();
    let codex_home = codex_home_with_a_session_in(&worktree_path);
    let script = DispatchScript::resume();
    let mock = script.runner().with_codex_home(codex_home.path());

    resume_codex(&mock, &worktree_path, None).unwrap();

    assert_no_agent_view_override(&mock);
    let calls = mock.recorded_calls();
    let home = format!("CODEX_HOME={}", codex_home.path().display());
    assert!(calls.iter().any(|(_, args)| args.contains(&home)));
    let launch = find_call_arg(&calls, script.index_of(Step::SendKeysLiteral), "codex");
    assert!(
        launch.starts_with(&format!("{SESSION} 16 {LEVEL}")),
        "got: {launch}"
    );
    assert!(
        launch.contains(
            " resume 0199aaaa-bbbb -m gpt-6.3-astra -c notice.hide_rate_limit_model_nudge=true -c "
        ),
        "got: {launch}"
    );
    assert!(
        launch.contains("plugins.dispatch@dispatch-local.enabled=true"),
        "{launch}"
    );
    assert!(!launch.contains("--continue"), "got: {launch}");
}

#[test]
fn a_codex_resume_from_a_linked_worktree_trusts_the_main_repository() {
    let dir = tempfile::tempdir().unwrap();
    let (worktree_path, _admin) =
        make_linked_worktree(dir.path(), "0194ed5b-f38a-71a7-93fe-7d246f201bae-fix-bug");
    let codex_home = codex_home_with_a_session_in(&worktree_path);
    let script = DispatchScript::resume();
    let mock = script.runner().with_codex_home(codex_home.path());

    resume_codex(&mock, &worktree_path, None).unwrap();

    let calls = mock.recorded_calls();
    let launch = find_call_arg(&calls, script.index_of(Step::SendKeysLiteral), "codex");
    let trust = crate::process::shell_quote(&format!(
        "projects={{\"{}\"={{trust_level=\"trusted\"}}}}",
        dir.path().display()
    ));
    assert!(launch.contains(&trust), "missing {trust}: {launch}");
}

// obligation: AgentLaunchCommand.ManagedClaudeSessionsDisableAgentView
#[test]
fn a_codex_resume_with_a_message_passes_it_as_the_prompt() {
    let (_dir, worktree_path) = make_test_repo();
    let codex_home = codex_home_with_a_session_in(&worktree_path);
    let script = DispatchScript::resume();
    let mock = script.runner().with_codex_home(codex_home.path());

    resume_codex(&mock, &worktree_path, Some("rebase on main")).unwrap();

    assert_no_agent_view_override(&mock);
    let calls = mock.recorded_calls();
    let launch = find_call_arg(&calls, script.index_of(Step::SendKeysLiteral), "codex");
    assert!(
        launch.starts_with(&format!("bash -c 'prompt=$(cat .claude-prompt) && rm -f .claude-prompt && \"$0\" \"$@\" -- \"$prompt\"' {SESSION} 16 ")) && launch.contains(" resume 0199aaaa-bbbb "),
        "got: {launch}"
    );
    assert!(!launch.contains("rebase on main"), "got: {launch}");
    let written = std::fs::read_to_string(format!("{worktree_path}/.claude-prompt")).unwrap();
    assert_eq!(written, "rebase on main");
}

#[test]
fn a_codex_resume_with_no_codex_session_in_the_worktree_is_refused() {
    let (_dir, worktree_path) = make_test_repo();
    let codex_home = codex_home_with_a_session_in("/somewhere/else");
    let script = DispatchScript::resume();
    let mock = script.runner().with_codex_home(codex_home.path());

    let why = resume_codex(&mock, &worktree_path, None)
        .unwrap_err()
        .to_string();

    assert!(
        why.contains("no Codex session in this worktree to resume"),
        "{why}"
    );
    assert!(
        !mock
            .recorded_calls()
            .iter()
            .any(|(_, args)| args.contains(&"new-window".to_string())),
        "a refused resume opens no window"
    );
}

#[test]
fn a_claude_resume_with_no_claude_conversation_in_the_worktree_is_refused() {
    let (dir, worktree_path) = make_test_repo();
    let script = DispatchScript::resume();
    let mock = script
        .runner()
        .with_claude_json(claude_json_with_dispatch_entry(dir.path()));

    let why = resume_agent(
        (
            TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f201bae),
            crate::models::DispatchSessionId(0x0194ed5b_f38a_71a7_93fe_7d246f201baf),
        ),
        None,
        "atlas",
        crate::dispatch::tests::DEFAULT_CHOICES,
        &worktree_path,
        &mock,
    )
    .unwrap_err()
    .to_string();

    assert!(
        why.contains("no Claude Code session in this worktree to resume"),
        "{why}"
    );
}

#[test]
fn codex_prompts_explain_available_tools_in_every_mode() {
    let epic = EpicContext {
        epic_id: EpicId(7),
        epic_title: "Harness".into(),
        under_cve_feed: false,
        orchestrator: Some("atlas2".into()),
    };
    for launch in [dispatch_agent, quick_dispatch_agent, research_agent] {
        let (dir, repo, worktree) =
            make_test_repo_with_worktree("0194ed5b-f38a-71a7-93fe-7d246f201bae-fix-bug");
        let mock = codex_runner(dir.path());
        launch(&codex_task(&repo), "atlas", &mock, &mock, Some(&epic)).unwrap();
        let prompt = std::fs::read_to_string(worktree.join(".claude-prompt")).unwrap();
        for forbidden in [
            "ListAgents",
            "SendMessage",
            "AskUserQuestion",
            "Skill",
            "auto mode",
            "cannot message",
            "context_read",
            "skill://",
            "Available Dispatch skills:",
        ] {
            assert!(!prompt.contains(forbidden), "{prompt}");
        }
        for required in [
            "message_send",
            "Send your questions to atlas2",
            "task_search",
            "dispatch:<name>",
            "relative to the skill",
            "missing Dispatch",
            "~/.claude/plugins/installed_plugins.json",
            "exactly one entry",
            "installPath",
            "skills/<name>/SKILL.md",
            "agents/<name>.md",
            "relative to the referring file",
            "stop and report",
            "install allium@juxt-plugins",
            "fresh subagent",
            "timed wait",
            "approval",
        ] {
            assert!(prompt.contains(required), "missing {required}: {prompt}");
        }
    }
}

// obligation: CodexAgentLaunch.CodexHookTrust
#[test]
fn codex_trusts_only_the_five_launch_hooks() {
    let (dir, repo, _) =
        make_test_repo_with_worktree("0194ed5b-f38a-71a7-93fe-7d246f201bae-fix-bug");
    let launch = dispatch_codex(&codex_runner(dir.path()), &repo);
    for event in [
        "SessionStart",
        "UserPromptSubmit",
        "PreToolUse",
        "PostToolUse",
        "Stop",
    ] {
        assert!(launch.contains(&format!("{event}=[{{hooks=")), "{event}");
    }
    assert!(!launch.contains("PermissionRequest"));
    assert_eq!(launch.matches("trusted_hash=").count(), 5);
    // Codex CLI 0.177.4 hooks/list for this exact installed command.
    assert!(launch.contains("/<session-flags>/config.toml:stop:0:0"));
    assert!(
        launch.contains("sha256:83457647dcc6b1144a7950d818f87c68d680f1de337140a134f0b821f1721022")
    );
    assert!(!launch.contains("bypass-hook-trust"));
}

#[test]
fn codex_resume_uses_only_a_recorded_session_of_this_worktree() {
    let dir = tempfile::tempdir().unwrap();
    let (path, admin) =
        make_linked_worktree(dir.path(), "0194ed5b-f38a-71a7-93fe-7d246f201bae-fix-bug");
    let home = codex_home_with_a_session_in(&path);
    let record = admin.join("dispatch-codex-session");
    let other = home.path().join("sessions/rollout-other.jsonl");
    let write = |source: &str| {
        let meta = serde_json::json!({"payload":{"id":"other","cwd":path,"thread_source":source}});
        std::fs::write(&other, meta.to_string()).unwrap();
    };
    let refused = |why: &str| {
        let mock = DispatchScript::resume()
            .runner()
            .with_codex_home(home.path());
        let err = resume_codex(&mock, &path, None).unwrap_err().to_string();
        assert!(err.contains(why), "{err}");
        assert!(!mock
            .recorded_calls()
            .iter()
            .any(|(_, args)| args.contains(&"new-window".to_string())));
    };
    let child =
        serde_json::json!({"payload":{"id":"child","cwd":path,"source":{"subagent":"review"}}});
    std::fs::write(
        home.path().join("sessions/rollout-child.jsonl"),
        child.to_string(),
    )
    .unwrap();
    write("guardian_review");
    let mock = DispatchScript::resume()
        .runner()
        .with_codex_home(home.path());
    resume_codex(&mock, &path, None).unwrap();
    std::fs::write(&record, "other").unwrap();
    refused("saved");
    std::fs::write(&record, "child").unwrap();
    refused("saved");
    write("user");
    std::fs::remove_file(&record).unwrap();
    refused("multiple");
    std::fs::create_dir(&record).unwrap();
    refused("cannot read");
    std::fs::remove_dir(&record).unwrap();
    std::fs::write(&record, "--bad").unwrap();
    refused("invalid");
    std::fs::write(&record, "0199aaaa-bbbb \n").unwrap();
    refused("invalid");
    std::fs::write(&record, "missing").unwrap();
    refused("saved");
    std::fs::write(&record, "0199aaaa-bbbb\n").unwrap();
    let script = DispatchScript::resume();
    let mock = script.runner().with_codex_home(home.path());
    resume_codex(&mock, &path, None).unwrap();
    let calls = mock.recorded_calls();
    let launch = find_call_arg(&calls, script.index_of(Step::SendKeysLiteral), "codex");
    assert!(launch.contains(" resume 0199aaaa-bbbb "));
    assert!(launch.contains("trusted_hash="));
}

// obligation: CodexAgentLaunch.CodexApprovalLevel
// obligation: CodexAgentLaunch.CodexSessionServer
// obligation: CodexAgentLaunch.CodexSessionSkills
#[test]
#[ignore = "real Codex CLI, tmux, python3 with pexpect and a built dispatch on PATH (docs/testing.md)"]
fn live_codex_session() {
    let home = tempfile::tempdir().unwrap();
    crate::setup::codex_skills::install_fixture(home.path());
    let level = serde_json::to_string(crate::dispatch::codex::APPROVAL_LEVEL).unwrap();
    let status = std::process::Command::new("python3")
        .arg("tests/codex_queue.py")
        .arg(home.path())
        .arg(level)
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
fn codex_resume_requires_a_complete_search_only_without_an_exact_id() {
    let dir = tempfile::tempdir().unwrap();
    let (path, admin) = make_linked_worktree(dir.path(), "task");
    let home = codex_home_with_a_session_in(&path);
    let bad = home.path().join("sessions/rollout-bad.jsonl");
    let config = claude_json_with_dispatch_entry(home.path());
    let runner = || {
        DispatchScript::resume()
            .runner()
            .with_codex_home(home.path())
            .with_claude_json(&config)
    };
    let refuse = || {
        let mock = runner();
        let err = resume_codex(&mock, &path, None).unwrap_err();
        assert!(err.to_string().contains("Retry fresh"), "{err:#}");
        assert_eq!(mock.recorded_calls().len(), 1);
    };
    for data in ["", "not-json", "{}", r#"{"payload":{"id":"unknown"}}"#] {
        std::fs::write(&bad, data).unwrap();
        refuse();
    }
    std::fs::remove_file(&bad).unwrap();
    std::os::unix::fs::symlink("missing", &bad).unwrap();
    refuse();
    let marker = admin.join("dispatch-codex-session");
    std::fs::write(&marker, "0199aaaa-bbbb\n").unwrap();
    resume_codex(&runner(), &path, None).unwrap();
    std::fs::remove_file(&marker).unwrap();
    let bindings = home.path().join(".local/state/dispatch/bindings");
    std::fs::create_dir_all(&bindings).unwrap();
    std::fs::write(bindings.join(RESUME_SESSION.to_string()), "0199aaaa-bbbb\n").unwrap();
    resume_codex(&runner(), &path, None).unwrap();
    std::fs::write(
        bindings.join(format!("{RESUME_SESSION}.harness")),
        "claude_code\n",
    )
    .unwrap();
    refuse();
    std::fs::write(
        bindings.join(format!("{RESUME_SESSION}.harness")),
        "codex\n",
    )
    .unwrap();
    std::fs::write(marker, "other\n").unwrap();
    std::fs::write(
        bad.with_file_name("rollout-other.jsonl"),
        serde_json::json!({"payload":{"id":"other","cwd":path}}).to_string(),
    )
    .unwrap();
    refuse();
}

#[test]
fn codex_resume_scan_reports_a_directory_lost_during_traversal() {
    let home = codex_home_with_a_session_in("/task");
    let sessions = home.path().join("sessions");
    std::fs::write(sessions.join("rollout-first.jsonl"), "{}").unwrap();
    let mut files = crate::dispatch::codex_rollouts(home.path());
    assert!(files.next().unwrap().is_ok());
    std::fs::rename(sessions.join("2026"), home.path().join("moved")).unwrap();
    assert_eq!(
        files.next().unwrap().unwrap_err().kind(),
        std::io::ErrorKind::NotFound
    );
}
