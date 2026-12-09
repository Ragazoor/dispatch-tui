//! The refresh loop: a failure keeps the last good tree.

use super::*;

// ---- refresh: failure keeps the last good tree ------------------------

/// The spec's AgentTreeGitFailureKeepsLastGoodTree: a failed query leaves
/// the tree exactly as it was and says so. Blanking on a transient index
/// lock — the commonest failure, taken by the agent's own git — would make
/// the pane flicker empty.
#[test]
fn a_failed_git_query_keeps_the_last_good_tree_and_sets_a_notice() {
    let mut state = unstaged_state();
    let mut tree = build_tree(&root(), &[]);

    let good = git_rig(&["M", "src/a.rs"], &[]);
    refresh(&root(), &good, &mut tree, &mut state);
    assert!(tree.node_at(&["src", "a.rs"]).is_some());
    assert!(state.notice.is_none());

    let bad = failing_git_rig("fatal: unable to read index.lock\n");
    refresh(&root(), &bad, &mut tree, &mut state);

    assert!(
        tree.node_at(&["src", "a.rs"]).is_some(),
        "the last good tree must survive"
    );
    let notice = state.notice.as_ref().expect("notice set");
    assert!(matches!(notice, Notice::Git(_)), "got {notice:?}");
    assert!(notice.text().contains("index.lock"), "got {notice:?}");
}

/// The warning must name WHY git failed. anyhow's plain Display prints only
/// the outermost context, so a timeout or a failed spawn logged as `could not
/// run git` and nothing else — task #4928's 2139 identical, undiagnosable cards.
#[tokio::test]
async fn a_git_query_that_could_not_run_logs_its_cause() {
    let log = crate::test_log::logged_during(|| async {
        let mut state = unstaged_state();
        let mut tree = build_tree(&root(), &[]);
        let timeout =
            || Err(anyhow::anyhow!("git timed out after 10s").context("could not run git"));
        let timed_out = MockProcessRunner::new(vec![timeout()]);
        refresh(&root(), &timed_out, &mut tree, &mut state);
    })
    .await;

    assert!(log.contains("git query failed"), "got {log}");
    assert!(log.contains("timed out after 10s"), "got {log}");
}

/// A working git retracts its own complaint on the next tick.
#[test]
fn a_recovering_git_query_clears_its_own_notice() {
    let mut state = unstaged_state();
    let mut tree = build_tree(&root(), &[]);

    let bad = failing_git_rig("fatal: unable to read index.lock\n");
    refresh(&root(), &bad, &mut tree, &mut state);
    assert!(state.notice.is_some());

    let good = git_rig(&["M", "a.rs"], &[]);
    refresh(&root(), &good, &mut tree, &mut state);
    assert!(state.notice.is_none());
}

/// ...but it must not swallow the answer to a keypress the user made half a
/// second ago, nor the commits section's own complaint. The notices share
/// one field and one line of border, so the source is what keeps them apart
/// — see NoticeSource in the spec.
#[test]
fn a_successful_git_query_leaves_other_writers_notices_alone() {
    for other in [
        Notice::diff("could not split the diff pane"),
        Notice::commit_list("not a valid object name main"),
    ] {
        let mut state = unstaged_state();
        let mut tree = build_tree(&root(), &[]);
        state.notice = Some(other.clone());

        let good = git_rig(&["M", "a.rs"], &[]);
        refresh(&root(), &good, &mut tree, &mut state);

        assert_eq!(state.notice, Some(other));
    }
}

/// A revert un-badges the file with no bookkeeping: git stops reporting it,
/// so the node goes. This is the second half of task #4408 — a file that is
/// not modified must not show as modified.
#[test]
fn a_reverted_file_disappears_from_the_tree() {
    let mut state = unstaged_state();
    let mut tree = build_tree(&root(), &[]);

    let dirty = git_rig(&["M", "a.rs"], &[]);
    refresh(&root(), &dirty, &mut tree, &mut state);
    assert!(tree.node_at(&["a.rs"]).is_some());

    let clean = git_rig(&[], &[]);
    refresh(&root(), &clean, &mut tree, &mut state);
    assert!(
        tree.node_at(&["a.rs"]).is_none(),
        "a reverted file must leave the tree"
    );
}

/// RefreshAgentTree asks about the SELECTED source: with a commit selected
/// the tick runs the one-commit form — naming that commit, with no
/// untracked listing — and the tree shows that commit's files.
#[test]
fn a_refresh_with_a_commit_selected_shows_that_commit() {
    let mut state = browse_state();
    state.source = Source::Commit(COMMIT.to_string());
    let mut tree = build_tree(&root(), &[]);

    let runner = commit_rig(&["A", "src/new.rs"], &["4\t0\tsrc/new.rs"]);
    refresh(&root(), &runner, &mut tree, &mut state);

    assert_eq!(
        tree.node_at(&["src", "new.rs"]).and_then(|n| n.badge),
        Some(FileChange::Added)
    );
    for call in runner.flattened_calls() {
        assert!(call.contains(COMMIT), "{call}");
        assert!(!call.contains("ls-files"), "{call}");
    }
}

/// The whole branch before the first commits read has no fork point: the
/// tick asks git nothing, the tree stays empty and no notice is raised.
#[test]
fn a_refresh_on_the_whole_branch_with_no_fork_point_runs_no_git() {
    let mut state = browse_state();
    let mut tree = build_tree(&root(), &[]);
    let runner = MockProcessRunner::new(vec![]);

    refresh(&root(), &runner, &mut tree, &mut state);

    assert!(runner.flattened_calls().is_empty());
    assert_eq!(tree, build_tree(&root(), &[]));
    assert!(state.notice.is_none());
}

/// Once a commits read has resolved the fork point, the whole branch is
/// the working tree against it.
#[test]
fn a_refresh_on_the_whole_branch_compares_against_the_fork_point() {
    let fork = "6666666666666666666666666666666666666666";
    let mut state = browse_state();
    state.adopt_commit_list(Ok(BranchRead {
        fork_point: fork.to_string(),
        commits: vec![],
    }));
    let mut tree = build_tree(&root(), &[]);

    let runner = git_rig(&["M", "src/a.rs"], &["new.rs"]);
    refresh(&root(), &runner, &mut tree, &mut state);

    assert!(tree.node_at(&["src", "a.rs"]).is_some());
    assert!(tree.node_at(&["new.rs"]).is_some());
    let calls = runner.flattened_calls();
    assert!(calls[0].ends_with(fork), "{calls:?}");
    assert!(calls[1].ends_with(fork), "{calls:?}");
}

/// A commits read that moves the fork point while the whole branch is
/// selected re-publishes the source with the new fork point, so the diff
/// pane compares against the same commit the tree does.
#[test]
fn a_moved_fork_point_on_the_whole_branch_is_republished() {
    let dir = tempfile::tempdir().unwrap();
    let (worktree, _) = crate::worktree_admin::tests::make_linked_worktree(dir.path(), "42-fix");
    let worktree = PathBuf::from(worktree);
    let mut state = browse_state();
    let mut tree = build_tree(&worktree, &[]);
    let (tx, rx) = std::sync::mpsc::channel();
    let feed = crate::agent_tree::pane::Feed::new(rx);
    let read = |fork: &str| {
        Ok(BranchRead {
            fork_point: fork.to_string(),
            commits: vec![],
        })
    };
    let first = "7777777777777777777777777777777777777777";
    let moved = "8888888888888888888888888888888888888888";

    tx.send(read(first)).unwrap();
    assert!(drain_commit_reads(&feed, &worktree, &mut tree, &mut state));
    tx.send(read(first)).unwrap();
    assert!(
        !drain_commit_reads(&feed, &worktree, &mut tree, &mut state),
        "the same fork point is no news"
    );
    tx.send(read(moved)).unwrap();
    assert!(drain_commit_reads(&feed, &worktree, &mut tree, &mut state));

    assert_eq!(
        crate::agent_tree::open_set::read_selected_source(&worktree.to_string_lossy()).unwrap(),
        ChangeSource::Branch {
            fork_point: Some(moved.to_string())
        }
    );
}

// ---- v: the editor takes over without the close path -------------------

/// `OpenAgentTreeFileInEditor`: emptying the open set when the editor opens is
/// not an `AgentTreeDiffOpenSetChanged`, so it must not reach tmux at all —
/// a reconcile there kills the editor if its content mark failed.
#[test]
fn opening_the_editor_empties_the_open_set_without_touching_tmux() {
    let dir = tempfile::tempdir().unwrap();
    let (worktree, _) = crate::worktree_admin::tests::make_linked_worktree(dir.path(), "42-fix");
    let worktree = PathBuf::from(worktree);
    crate::agent_tree::open_set::write_open_set(
        &worktree.to_string_lossy(),
        &[PathBuf::from("a.rs")],
    )
    .unwrap();
    let mut state = browse_state();
    state.open_diffs.insert(PathBuf::from("a.rs"));
    let context = DiffPaneContext {
        root: &worktree,
        data_dir: Path::new("/data"),
        task_id: TaskId(42),
        key_table: crate::keybindings::KEY_BINDINGS,
        my_pane: Some(crate::models::test_pane_id("%2")),
        my_window: None,
    };

    record_editor_took_over(&context, &mut state);

    assert!(state.open_diffs().is_empty());
    assert!(state.notice.is_none(), "got {:?}", state.notice);
    assert!(
        crate::agent_tree::open_set::read_open_set(&worktree.to_string_lossy())
            .unwrap()
            .is_empty()
    );
}

/// `EditorPaneOutlivesItsTree`: once the editor took the pane over, leaving
/// the tree must not reach tmux. A failed content mark makes the pane read as
/// a diff, and the close path would kill the editor with its unsaved edits.
#[test]
fn leaving_the_tree_after_the_editor_took_over_does_not_touch_tmux() {
    let context = DiffPaneContext {
        root: Path::new("/work/wt"),
        data_dir: Path::new("/data"),
        task_id: TaskId(42),
        key_table: crate::keybindings::KEY_BINDINGS,
        my_pane: Some(crate::models::test_pane_id("%2")),
        my_window: None,
    };
    let runner = crate::process::MockProcessRunner::new(vec![]);

    tear_down_diff_pane(&context, &mut browse_state(), &runner, true);

    assert!(runner.flattened_calls().is_empty());
}

/// A failed write of the selection is retried on the refresh tick until the
/// recorded source matches the tree's, and the retry's success clears the
/// failure's notice. Without it the diff pane compares against a different
/// fork point than the tree.
#[test]
fn a_failed_source_write_is_retried_until_it_lands() {
    let dir = tempfile::tempdir().unwrap();
    let (worktree, admin) =
        crate::worktree_admin::tests::make_linked_worktree(dir.path(), "42-fix");
    let worktree = PathBuf::from(worktree);
    let blocker = admin.join("dispatch-agent-tree-source.json");
    std::fs::create_dir_all(blocker.join("in-the-way")).unwrap();
    let mut state = browse_state();
    let mut tree = build_tree(&worktree, &[]);
    let (tx, rx) = std::sync::mpsc::channel();
    let feed = crate::agent_tree::pane::Feed::new(rx);
    let fork = "9999999999999999999999999999999999999999";
    tx.send(Ok(BranchRead {
        fork_point: fork.to_string(),
        commits: vec![],
    }))
    .unwrap();

    assert!(drain_commit_reads(&feed, &worktree, &mut tree, &mut state));
    assert!(state.notice.is_some(), "the failed write is shown");

    republish_stale_source(&worktree, &mut state);
    assert!(state.notice.is_some(), "still failing, still shown");

    std::fs::remove_dir_all(&blocker).unwrap();
    republish_stale_source(&worktree, &mut state);

    assert_eq!(
        crate::agent_tree::open_set::read_selected_source(&worktree.to_string_lossy()).unwrap(),
        ChangeSource::Branch {
            fork_point: Some(fork.to_string())
        }
    );
    assert!(state.notice.is_none(), "got {:?}", state.notice);
}

// ---- a stopped reader says so -----------------------------------------

/// A commits reader that has stopped sends nothing more; the section must
/// not freeze silently. The notice is raised once, so a key that clears it
/// is not overruled on the next pass.
#[test]
fn a_stopped_commit_reader_raises_its_notice_once() {
    let mut state = browse_state();
    let mut tree = build_tree(&root(), &[]);
    let (tx, rx) = std::sync::mpsc::channel::<Result<BranchRead, String>>();
    let feed = crate::agent_tree::pane::Feed::new(rx);
    drop(tx);

    drain_commit_reads(&feed, &root(), &mut tree, &mut state);
    let notice = state.notice.take().expect("a notice");
    assert!(matches!(notice, Notice::CommitList(_)), "{notice:?}");
    assert!(notice.text().contains("stopped"), "{notice:?}");

    drain_commit_reads(&feed, &root(), &mut tree, &mut state);
    assert_eq!(state.notice, None);
}

#[test]
fn a_stopped_agent_reader_raises_its_notice_once() {
    let mut state = browse_state();
    let (tx, rx) = std::sync::mpsc::channel();
    let feed: AgentReads = crate::agent_tree::pane::Feed::new(rx);
    drop(tx);
    let runner = crate::process::MockProcessRunner::new(vec![]);

    drain_agent_reads(&feed, &mut state, &runner);
    let notice = state.notice.take().expect("a notice");
    assert!(matches!(notice, Notice::AgentList(_)), "{notice:?}");
    assert!(notice.text().contains("stopped"), "{notice:?}");

    drain_agent_reads(&feed, &mut state, &runner);
    assert_eq!(state.notice, None);
}

struct NoBoard;

#[async_trait::async_trait]
impl crate::agent_tree::pane::PaneViewSource for NoBoard {
    async fn pane_view(&self, _task_id: TaskId) -> anyhow::Result<crate::hooks::wire::PaneView> {
        anyhow::bail!("not asked in these tests")
    }
    async fn resume_agent(
        &self,
        _task_id: TaskId,
    ) -> anyhow::Result<crate::hooks::wire::PaneResumeAnswer> {
        anyhow::bail!("not asked in these tests")
    }
    fn board_address(&self) -> String {
        "127.0.0.1:8899".into()
    }
}

/// A resume worker that has stopped says so once, and never over another
/// notice: it waits until nothing else is shown.
#[tokio::test]
async fn a_stopped_resume_worker_says_so_once_when_nothing_else_is_shown() {
    let (resumes, worker) = spawn_resume_worker(std::sync::Arc::new(NoBoard));
    worker.abort();
    assert!(worker.await.is_err());
    let mut state = browse_state();
    state.notice = Some(Notice::git("git is busy"));

    resumes.drain(&mut state);
    assert_eq!(state.notice, Some(Notice::git("git is busy")));

    state.notice = None;
    resumes.drain(&mut state);
    let notice = state.notice.take().expect("a notice");
    assert!(matches!(notice, Notice::AgentJump(_)), "{notice:?}");
    assert!(notice.text().contains("stopped"), "{notice:?}");

    resumes.drain(&mut state);
    assert_eq!(state.notice, None);
}

// ---- the open set on disk follows the tree (NodeDiffOpenMatchesOpenSet) ----

/// A linked worktree whose open-set file cannot be written until the
/// returned blocker directory is removed.
fn worktree_with_blocked_open_set(dir: &Path) -> (PathBuf, PathBuf) {
    let (worktree, admin) = crate::worktree_admin::tests::make_linked_worktree(dir, "42-fix");
    let blocker = admin.join("dispatch-agent-tree.json");
    std::fs::create_dir_all(blocker.join("in-the-way")).unwrap();
    (PathBuf::from(worktree), blocker)
}

/// A failed write of the open set is retried on the tick until the file
/// matches the tree, and the retry's success clears the failure's notice.
#[test]
fn a_failed_open_set_write_is_retried_until_it_lands() {
    let dir = tempfile::tempdir().unwrap();
    let (worktree, blocker) = worktree_with_blocked_open_set(dir.path());
    let mut state = browse_state();
    state.open_diffs.insert(PathBuf::from("a.rs"));

    republish_stale_open_set(&worktree, &mut state);
    assert!(state.notice.is_some(), "the failed write is shown");

    std::fs::remove_dir_all(&blocker).unwrap();
    republish_stale_open_set(&worktree, &mut state);

    assert_eq!(
        crate::agent_tree::open_set::read_open_set(&worktree.to_string_lossy()).unwrap(),
        vec![PathBuf::from("a.rs")]
    );
    assert!(state.notice.is_none(), "got {:?}", state.notice);
}

/// `KillAgentTreeDiffPaneWithItsTree`: leaving the tree retires the diff
/// pane even when the emptied open set cannot be written.
#[test]
fn leaving_the_tree_retires_the_diff_pane_even_when_the_write_fails() {
    let dir = tempfile::tempdir().unwrap();
    let (worktree, _blocker) = worktree_with_blocked_open_set(dir.path());
    let context = DiffPaneContext {
        root: &worktree,
        data_dir: Path::new("/data"),
        task_id: TaskId(42),
        key_table: crate::keybindings::KEY_BINDINGS,
        my_pane: Some(crate::models::test_pane_id("%2")),
        my_window: None,
    };
    let runner = crate::process::MockProcessRunner::new(vec![
        crate::process::MockProcessRunner::ok_with_stdout(b"%2 agent_tree  \n%9 diff diff %2\n"),
        crate::process::MockProcessRunner::ok(),
    ]);
    let mut state = browse_state();
    state.open_diffs.insert(PathBuf::from("a.rs"));

    tear_down_diff_pane(&context, &mut state, &runner, false);

    assert_eq!(
        runner.flattened_calls().last().map(String::as_str),
        Some("tmux kill-pane -t %9")
    );
}

/// `KillAgentTreeDiffPaneWithItsTree`: a tree that is leaving acts only on
/// the diff pane whose owner mark names its own pane. A pane another tree
/// has marked since — a quick hide-then-show — or one no tree marked keeps
/// running, and the open set the newer tree writes is left alone.
#[test]
fn leaving_the_tree_leaves_a_diff_pane_it_does_not_own() {
    for listing in [
        &b"%3 agent_tree  \n%9 diff diff %3\n"[..],
        &b"%3 agent_tree  \n%9 diff diff \n"[..],
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (worktree, _) =
            crate::worktree_admin::tests::make_linked_worktree(dir.path(), "42-fix");
        let worktree = PathBuf::from(worktree);
        let theirs = vec![PathBuf::from("b.rs")];
        crate::agent_tree::open_set::write_open_set(&worktree.to_string_lossy(), &theirs).unwrap();
        let context = DiffPaneContext {
            root: &worktree,
            data_dir: Path::new("/data"),
            task_id: TaskId(42),
            key_table: crate::keybindings::KEY_BINDINGS,
            my_pane: Some(crate::models::test_pane_id("%2")),
            my_window: None,
        };
        let runner = crate::process::MockProcessRunner::new(vec![
            crate::process::MockProcessRunner::ok_with_stdout(listing),
        ]);
        let mut state = browse_state();
        state.open_diffs.insert(PathBuf::from("a.rs"));

        tear_down_diff_pane(&context, &mut state, &runner, false);

        let calls = runner.flattened_calls();
        assert!(!calls.iter().any(|c| c.contains("kill-pane")), "{calls:?}");
        assert_eq!(
            crate::agent_tree::open_set::read_open_set(&worktree.to_string_lossy()).unwrap(),
            theirs
        );
    }
}

/// With its own diff pane gone, or tmux unable to say, a leaving tree
/// empties the open set: no other tree has taken the window over.
#[test]
fn leaving_the_tree_empties_the_open_set_when_no_other_tree_owns_the_pane() {
    for answer in [
        crate::process::MockProcessRunner::ok_with_stdout(b"%2 agent_tree  \n"),
        crate::process::MockProcessRunner::fail("no server running"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (worktree, _) =
            crate::worktree_admin::tests::make_linked_worktree(dir.path(), "42-fix");
        let worktree = PathBuf::from(worktree);
        crate::agent_tree::open_set::write_open_set(
            &worktree.to_string_lossy(),
            &[PathBuf::from("a.rs")],
        )
        .unwrap();
        let context = DiffPaneContext {
            root: &worktree,
            data_dir: Path::new("/data"),
            task_id: TaskId(42),
            key_table: crate::keybindings::KEY_BINDINGS,
            my_pane: Some(crate::models::test_pane_id("%2")),
            my_window: None,
        };
        let runner = crate::process::MockProcessRunner::new(vec![answer]);

        tear_down_diff_pane(&context, &mut browse_state(), &runner, false);

        assert!(
            crate::agent_tree::open_set::read_open_set(&worktree.to_string_lossy())
                .unwrap()
                .is_empty()
        );
    }
}

/// When tmux kills the tree's pane its id resolves to nothing, so the
/// teardown looks the diff pane up by the window name read at start.
#[test]
fn the_teardown_finds_the_diff_pane_by_its_window() {
    let dir = tempfile::tempdir().unwrap();
    let (worktree, _) = crate::worktree_admin::tests::make_linked_worktree(dir.path(), "42-fix");
    let worktree = PathBuf::from(worktree);
    let context = DiffPaneContext {
        root: &worktree,
        data_dir: Path::new("/data"),
        task_id: TaskId(42),
        key_table: crate::keybindings::KEY_BINDINGS,
        my_pane: Some(crate::models::test_pane_id("%2")),
        my_window: Some(test_tmux_window("task-42")),
    };
    let runner =
        crate::process::MockProcessRunner::new(vec![crate::process::MockProcessRunner::fail(
            "no server running",
        )]);

    tear_down_diff_pane(&context, &mut browse_state(), &runner, false);

    // The mock resolves a window name to `%0` without recording the lookup.
    let calls = runner.flattened_calls();
    assert!(calls[0].starts_with("tmux list-panes -t %0"), "{calls:?}");
}
