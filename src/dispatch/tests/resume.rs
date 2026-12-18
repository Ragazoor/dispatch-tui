use super::*;

#[test]
fn resume_requires_unique_task_ownership_including_legacy_windows() {
    let id = TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f201bae);
    let tag = format!("task:{id}");
    let owned = format!("@1\t%1\t\t{tag}\tatlas\n");
    let resume = |listing: &str| {
        let mock =
            MockProcessRunner::new(vec![MockProcessRunner::ok_with_stdout(listing.as_bytes())]);
        let result = resume_agent_with_message(
            (id, RESUME_SESSION),
            None,
            "atlas",
            DEFAULT_CHOICES,
            "/repo",
            Some("hello"),
            &mock,
        );
        assert_eq!(mock.recorded_calls().len(), 1);
        result
    };
    let companion = format!("{owned}@1\t%2\t\t\tatlas\n");
    assert!(resume(&companion).unwrap().reattached);

    let legacy = format!("task-{id}");
    let err = resume(&format!("@1\t%1\t\t\t{legacy}\n")).unwrap_err();
    assert!(err.to_string().contains(&legacy), "{err:#}");
    for listing in [
        "@1\t%1\t\t\tatlas\n".into(),
        format!("@1\t%1\t\ttask:{}\tatlas\n", TaskId(id.0 + 1)),
        format!("{owned}@2\t%2\t\t\tatlas\n"),
        format!("{owned}@2\t%2\t\t\t{legacy}\n"),
        format!("{owned}@1\t%2\t\t{tag}\tatlas\n"),
        format!("{owned}@2\t%2\t\t{tag}\tmoved\n"),
        format!("{owned}@1\t%2\t\tboard-orchestrator\tatlas\n"),
        format!("{owned}@1\t%2\t1\t\tatlas\n"),
        format!("@1\t%1\t%5\t{tag}\tatlas\n"),
        format!("@1\t%1\t\t{tag}\tatlas \n"),
        format!("{owned}incomplete\n"),
    ] {
        let error = resume(&listing).unwrap_err().to_string();
        assert!(error.contains("atlas"), "{listing:?}: {error}");
    }
}

#[test]
fn claude_resume_without_a_home_cannot_check_the_binding() {
    let mock = DispatchScript::resume().runner();
    let err = resume_agent(
        (TaskId(1), RESUME_SESSION),
        None,
        "atlas",
        DEFAULT_CHOICES,
        "/repo",
        &mock,
    )
    .unwrap_err();
    assert!(err.to_string().contains("missing home"), "{err:#}");
    assert_eq!(mock.recorded_calls().len(), 1);
}

#[test]
fn claude_resume_requires_the_bound_history_and_matching_harness_before_launch() {
    let dir = tempfile::tempdir().unwrap();
    let (path, _) = make_linked_worktree(dir.path(), "task");
    let config = claude_json_with_dispatch_entry(dir.path());
    claude_conversation_in(dir.path(), &path);
    let bindings = dir.path().join(".local/state/dispatch/bindings");
    std::fs::create_dir_all(&bindings).unwrap();
    for (token, harness) in [
        (None, None),
        (Some("--bad"), None),
        (Some("session\n"), None),
        (Some("other"), None),
        (Some("session"), Some("codex")),
        (Some("session"), Some("bad")),
    ] {
        if let Some(token) = token {
            std::fs::write(
                bindings.join(RESUME_SESSION.to_string()),
                format!("{token}\n"),
            )
            .unwrap();
        }
        if let Some(harness) = harness {
            std::fs::write(
                bindings.join(format!("{RESUME_SESSION}.harness")),
                format!("{harness}\n"),
            )
            .unwrap();
        }
        let mock = DispatchScript::resume().runner().with_claude_json(&config);
        let err = resume_agent_with_message(
            (TaskId(1), RESUME_SESSION),
            None,
            "atlas",
            DEFAULT_CHOICES,
            &path,
            Some("keep me"),
            &mock,
        )
        .unwrap_err();
        assert!(err.to_string().contains("Retry fresh"), "{err:#}");
        assert_eq!(mock.recorded_calls().len(), 1);
        assert!(!dir.path().join(".worktrees/task/.claude-prompt").exists());
    }
}

#[test]
fn claude_resume_uses_the_bound_conversation_even_with_a_newer_history() {
    let dir = tempfile::tempdir().unwrap();
    let (path, _) = make_linked_worktree(dir.path(), "task");
    let config = claude_json_with_dispatch_entry(dir.path());
    let bindings = dir.path().join(".local/state/dispatch/bindings");
    std::fs::create_dir_all(&bindings).unwrap();
    std::fs::write(bindings.join(RESUME_SESSION.to_string()), "original\n").unwrap();
    let project =
        crate::dispatch::orchestrator::claude_project(dir.path(), std::path::Path::new(&path));
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(project.join("original.jsonl"), "{}\n").unwrap();
    claude_conversation_in(dir.path(), &path);
    let script = DispatchScript::resume();
    let mock = script.runner().with_claude_json(config);
    resume_agent_with_message(
        (TaskId(1), RESUME_SESSION),
        None,
        "atlas",
        DEFAULT_CHOICES,
        &path,
        Some("hello"),
        &mock,
    )
    .unwrap();
    let cmd = find_call_arg(
        &mock.recorded_calls(),
        script.index_of(Step::SendKeysLiteral),
        "claude",
    );
    assert!(
        cmd.contains(" --resume original --mcp-config \"$1\" -- \"$prompt\""),
        "{cmd}"
    );
    assert!(!cmd.contains("--continue"));
}
