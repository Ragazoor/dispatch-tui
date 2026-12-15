use super::*;

// --- finish_task tests ---

/// Drive `finish_task` under `script`, which declares the base branch, the
/// paths and the whole subprocess sequence — and asserts the recorded calls are
/// exactly that sequence. See `docs/conventions.md`, "Driving a dispatch:
/// `DispatchScript`, never a hand-written queue"; the same rule holds for a
/// finish.
pub(in crate::dispatch) fn run_finish(script: &DispatchScript) -> FinishRun {
    script.drive_finish()
}

#[test]
fn finish_task_happy_path() {
    let (calls, result) = run_finish(&DispatchScript::finish());

    result.unwrap();
    assert!(calls.iter().any(|c| c.1.contains(&"rebase".to_string())));
    assert!(calls.iter().any(|c| c.1.contains(&"--ff-only".to_string())));
    // No worktree removal
    assert!(!calls.iter().any(|c| c.1.contains(&"remove".to_string())));
}

#[test]
fn finish_task_with_master_default_branch() {
    let script = DispatchScript::finish().base_branch("master");
    let (calls, result) = run_finish(&script);

    result.unwrap();
    // pull and rebase should both reference "master", not "main"
    for step in [Step::Pull, Step::Rebase] {
        assert!(
            calls[script.index_of(step)]
                .1
                .contains(&"master".to_string()),
            "{step:?} should target master, got: {calls:?}"
        );
    }
}

#[test]
fn finish_task_not_on_default_branch() {
    let (_calls, result) = run_finish(&DispatchScript::finish().head_branch("feature-branch"));

    let err = result.unwrap_err();
    assert!(matches!(err, FinishError::NotOnDefaultBranch { .. }));
    assert!(err.to_string().contains("feature-branch"));
}

#[test]
fn finish_task_rebase_conflict() {
    let script = DispatchScript::finish()
        .no_remote()
        .rebase_conflicts_in_stderr(&["src/main.rs"]);
    let (calls, result) = run_finish(&script);

    let err = result.unwrap_err();
    assert!(
        matches!(
            err,
            FinishError::RebaseConflict { files: Ok(ref files), .. } if files == &["src/main.rs".to_string()]
        ),
        "expected RebaseConflict naming src/main.rs, got: {err}"
    );
    assert!(calls.last().unwrap().1.contains(&"--abort".to_string()));
}

#[test]
fn finish_task_pull_failure_without_a_merge_in_progress_does_not_abort() {
    let (calls, result) = run_finish(&DispatchScript::finish().pull_fails_leaving_no_merge());
    assert!(matches!(result.unwrap_err(), FinishError::Other(_)));
    assert!(
        !calls.iter().any(|c| c.1.contains(&"--abort".to_string())),
        "no merge was in progress, so there is nothing to abort: {calls:?}"
    );
}

#[test]
fn finish_task_reports_a_failed_merge_abort() {
    let (_calls, result) = run_finish(&DispatchScript::finish().pull_fails_and_merge_abort_fails());
    let message = result.unwrap_err().to_string();
    assert!(
        message.contains("merge --abort"),
        "the failed abort must be named: {message}"
    );
}

#[test]
fn a_conflict_whose_abort_fails_says_the_worktree_is_mid_rebase() {
    let (_calls, result) = run_finish(
        &DispatchScript::finish()
            .rebase_conflicts_in_stdout(&["src/main.rs"])
            .rebase_abort_fails(),
    );
    let err = result.unwrap_err();
    assert!(
        matches!(
            err,
            FinishError::RebaseConflict {
                abort_failure: Some(_),
                ..
            }
        ),
        "{err}"
    );
    let message = err.to_string();
    assert!(message.contains("rebase --abort"), "{message}");
    assert!(message.contains("index.lock"), "{message}");
    assert!(message.contains("still mid-rebase"), "{message}");
    assert!(!message.contains("resolve and try again"), "{message}");
}

#[test]
fn a_failed_rebase_whose_abort_fails_names_both() {
    let (_calls, result) =
        run_finish(&DispatchScript::finish().rebase_fails().rebase_abort_fails());
    let message = result.unwrap_err().to_string();
    assert!(message.starts_with("Rebase failed"), "{message}");
    assert!(message.contains("rebase --abort"), "{message}");
    assert!(message.contains("may still be mid-rebase"), "{message}");
}

#[test]
fn a_failed_rebase_with_nothing_to_abort_reports_only_the_rebase() {
    let (_calls, result) = run_finish(
        &DispatchScript::finish()
            .rebase_fails()
            .rebase_abort_finds_nothing(),
    );
    let message = result.unwrap_err().to_string();
    assert!(message.starts_with("Rebase failed"), "{message}");
    assert!(!message.contains("abort"), "{message}");
}

#[test]
fn finish_task_pull_fails() {
    let (_calls, result) = run_finish(&DispatchScript::finish().pull_fails());
    assert!(matches!(result.unwrap_err(), FinishError::Other(_)));
}

#[test]
fn finish_task_dirty_primary_worktree_returns_error_before_pull() {
    let (calls, result) =
        run_finish(&DispatchScript::finish().dirty_primary(&["src/unrelated.rs"]));

    let err = result.unwrap_err();
    assert!(
        matches!(err, FinishError::DirtyPrimaryWorktree { ref path, ref files }
            if path == "/repo" && files == &["src/unrelated.rs".to_string()]),
        "expected DirtyPrimaryWorktree naming /repo and src/unrelated.rs, got: {err}"
    );

    assert!(
        !calls.iter().any(|c| c.1.contains(&"pull".to_string())
            || c.1.contains(&"rebase".to_string())
            || c.1.contains(&"--ff-only".to_string())),
        "a dirty primary worktree must be reported before any pull/rebase/merge is attempted, got: {calls:?}"
    );
}

// --- dispatch guard tests ---

#[test]
fn dispatch_agent_fails_fast_with_empty_repo_path() {
    let mock = MockProcessRunner::new(vec![]);
    let mut task = make_task("/some/repo");
    task.repo_path = "".to_string();
    let result = dispatch_agent(&task, "atlas", &mock, &mock, None);
    let err = result.expect_err("an empty repo path is refused");
    let msg = err.to_string();
    assert!(
        msg.contains("Repository path"),
        "error should mention 'Repository path', got: {msg}"
    );
    assert!(crate::dispatch::is_setup_refusal(&err), "{err:#}");
}

/// `SetupRefusalsLogBelowWarn` (docs/specs/dispatch.allium): the operator
/// clears this by editing the task, so it is a setup refusal.
#[test]
fn dispatch_agent_into_a_missing_directory_is_a_setup_refusal() {
    let mock = MockProcessRunner::new(vec![]);
    let task = make_task("/nonexistent/dispatch-test-repo");

    let err = dispatch_agent(&task, "atlas", &mock, &mock, None)
        .expect_err("a missing repo directory is refused");

    assert!(
        format!("{err:#}").contains("Directory does not exist"),
        "{err:#}"
    );
    assert!(crate::dispatch::is_setup_refusal(&err), "{err:#}");
}

// --- check_pr_status tests ---

fn raw(state: &str, review_decision: &str) -> RawPrStatus {
    RawPrStatus {
        state: state.into(),
        review_decision: review_decision.into(),
        activity: String::new(),
    }
}

#[test]
fn check_pr_status_returns_gh_output_raw() {
    for (stdout, expected) in [
        (
            &b"OPEN\nREVIEW_REQUIRED\n"[..],
            raw("OPEN", "REVIEW_REQUIRED"),
        ),
        (b"MERGED\n", raw("MERGED", "")),
        (b"CLOSED\n", raw("CLOSED", "")),
        (b"OPEN\nAPPROVED\n", raw("OPEN", "APPROVED")),
        (
            b"OPEN\nCHANGES_REQUESTED\n",
            raw("OPEN", "CHANGES_REQUESTED"),
        ),
        // Not interpreted here: the module decides what a state means.
        (b"draft\n", raw("draft", "")),
        (
            b"OPEN\n\nauthor me\nreview sam MEMBER COMMENTED\nrequested sam\n",
            RawPrStatus {
                activity: "author me\nreview sam MEMBER COMMENTED\nrequested sam".into(),
                ..raw("OPEN", "")
            },
        ),
    ] {
        let mock = MockProcessRunner::new(vec![MockProcessRunner::ok_with_stdout(stdout)]);
        let result = check_pr_status("https://github.com/org/repo/pull/42", &mock).unwrap();
        assert_eq!(result, expected);
    }
}

#[test]
fn finish_task_no_remote_skips_pull() {
    let (calls, result) = run_finish(&DispatchScript::finish().no_remote());

    result.unwrap();
    // Should not have a "pull" call
    assert!(!calls.iter().any(|c| c.1.contains(&"pull".to_string())));
}

// --- new TDD tests for explicit base_branch ---

#[test]
fn finish_task_uses_explicit_base_branch_not_auto_detected() {
    // "develop" is passed explicitly; no symbolic-ref (detect_default_branch) call
    let script = DispatchScript::finish().base_branch("develop").no_remote();
    let (calls, result) = run_finish(&script);

    result.unwrap();
    // No symbolic-ref call — branch was provided explicitly
    assert!(
        !calls
            .iter()
            .any(|c| c.0 == "git" && c.1.iter().any(|a| a == "symbolic-ref")),
        "symbolic-ref must not be called when base_branch is explicit"
    );
    // Rebase should target "develop"
    assert!(calls[script.index_of(Step::Rebase)]
        .1
        .contains(&"develop".to_string()));
}

#[test]
fn dispatch_agent_uses_task_base_branch_in_prompt() {
    let (_dir, repo_path, worktree_dir) =
        make_test_repo_with_worktree("0194ed5b-f38a-71a7-93fe-7d246f201bae-fix-bug");

    // No detect_default_branch call expected — task.base_branch is used directly
    let script = DispatchScript::dispatch();
    let mock = script.runner();

    let mut task = make_task(&repo_path);
    task.base_branch = "develop".into();
    dispatch_agent(&task, "atlas", &mock, &mock, None).unwrap();

    let prompt_file = worktree_dir.join(".claude-prompt");
    let prompt = std::fs::read_to_string(prompt_file).unwrap();
    assert!(
        prompt.contains("git rebase origin/develop"),
        "prompt should reference task.base_branch (develop), got: {prompt}"
    );
    // No symbolic-ref call
    let calls = mock.recorded_calls();
    assert!(
        !calls
            .iter()
            .any(|c| c.0 == "git" && c.1.iter().any(|a| a == "symbolic-ref")),
        "dispatch_agent must not call symbolic-ref when task.base_branch is set"
    );
}
