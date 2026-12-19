use super::*;
use crate::store::AgentRead;

/// Task 1's teardown of a worktree and a window.
fn cleanup(follow_up: crate::tui::commands::CleanupFollowUp) -> Command {
    Command::Task(TaskCommand::Cleanup {
        id: models::TaskId(1),
        repo_path: "/repo".into(),
        worktree: Some("/repo/.worktrees/1-x".into()),
        tmux_window: Some(test_tmux_window("task-1")),
        follow_up,
        guard: None,
    })
}

#[tokio::test]
async fn retry_resume_kills_only_the_verified_window_before_relaunch() {
    for (owned, changed) in [(false, false), (true, false), (true, true)] {
        let home = tempfile::tempdir().unwrap();
        let (path, _) = crate::dispatch::tests::make_linked_worktree(home.path(), "retry");
        let config = crate::dispatch::tests::claude_json_with_dispatch_entry(home.path());
        let db = test_db().await;
        let task = create_task_returning(
            &*db,
            "Stale",
            "desc",
            "/repo",
            None,
            models::TaskStatus::Running,
        )
        .await
        .unwrap();
        db.give_agent(task.id);
        let agent = db.current_agent(task.id).await.unwrap();
        let session = agent.dispatch_session_id.unwrap();
        crate::dispatch::tests::bind_claude_fixture(home.path(), &path, session);
        let owner = if owned {
            format!("task:{}", task.id)
        } else {
            String::new()
        };
        let row = format!("@7\t%3\t\t{owner}\t{}\n", agent.name);
        let mut responses = DispatchScript::resume().responses();
        responses[0].1 = MockProcessRunner::ok_with_stdout(row.as_bytes());
        let current = if changed {
            row.replace("@7", "@8")
        } else {
            row.clone()
        };
        responses.insert(
            1,
            (None, MockProcessRunner::ok_with_stdout(current.as_bytes())),
        );
        responses.insert(2, (None, MockProcessRunner::ok()));
        let mut h = harness_over(
            db,
            MockProcessRunner::new_with_delays(responses).with_claude_json(config),
        )
        .await;
        h.dispatch(Command::Task(TaskCommand::Resume {
            id: task.id,
            worktree: Some(path),
            retry_window: Some(test_tmux_window(&agent.name)),
            message: None,
        }))
        .await;
        let msg = h.next_msg().await;
        let calls = h.mock.flattened_calls();
        if owned && !changed {
            assert!(
                matches!(
                    msg,
                    Message::Task(crate::tui::messages::TaskMessage::Resumed { .. })
                ),
                "{msg:?}"
            );
            assert!(calls[2].contains("kill-window -t @7"), "{calls:?}");
            assert!(calls[4].contains("new-window"), "{calls:?}");
            // obligation: AgentLaunchCommand.ManagedClaudeSessionsDisableAgentView
            assert!(
                calls
                    .iter()
                    .any(|c| c.contains("send-keys")
                        && c.contains("CLAUDE_CODE_DISABLE_AGENT_VIEW=1")),
                "{calls:?}"
            );
        } else {
            assert!(
                matches!(
                    msg,
                    Message::Task(crate::tui::messages::TaskMessage::ResumeFailed { .. })
                ),
                "{msg:?}"
            );
            assert_eq!(calls.len(), if changed { 2 } else { 1 });
        }
    }
}

/// A runner whose first tmux call (the teardown's window probe) blocks until
/// the test opens the gate, so a test can look at the drain while a teardown
/// is certainly still in flight.
struct GatedProbeTmux {
    inner: Arc<MockProcessRunner>,
    gate: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
}

impl GatedProbeTmux {
    fn call(&self, args: &[&str]) {
        if args.contains(&"list-windows") {
            let _ = self.gate.lock().unwrap().recv();
        }
    }
}

impl ProcessRunner for GatedProbeTmux {
    fn run(&self, program: &str, args: &[&str]) -> anyhow::Result<std::process::Output> {
        self.call(args);
        self.inner.run(program, args)
    }

    fn run_with_timeout(
        &self,
        program: &str,
        args: &[&str],
        timeout: Duration,
    ) -> anyhow::Result<std::process::Output> {
        self.call(args);
        self.inner.run_with_timeout(program, args, timeout)
    }
}

// No teardown holds the drain: the board keeps taking keys and drawing while
// git works (tasks.allium: TaskTeardown, WorktreeReleaseIsGated). RetryFresh's
// re-dispatch rides on the completion message instead.
#[tokio::test]
async fn a_retry_fresh_cleanup_does_not_hold_up_the_next_command() {
    let db = test_db().await;
    let (tx, mut msgs) = mpsc::unbounded_channel();
    let inner = Arc::new(MockProcessRunner::new(
        (0..60).map(|_| MockProcessRunner::ok()).collect(),
    ));
    let (open_gate, gate) = std::sync::mpsc::channel();
    let runner = Arc::new(GatedProbeTmux {
        inner: Arc::clone(&inner),
        gate: std::sync::Mutex::new(gate),
    });
    let rt = make_runtime(db.clone(), tx, runner).await;
    let mut app = App::new(db.list_all().await);

    // The teardown is held at its first tmux call until the gate opens below.
    tokio::time::timeout(
        TEST_TIMEOUT,
        commands::dispatch(
            cleanup(crate::tui::commands::CleanupFollowUp::ClearPointerAndRedispatch),
            &mut app,
            &rt,
        ),
    )
    .await
    .expect("RetryFresh's cleanup must not be waited for");

    open_gate.send(()).unwrap();
    let msg = tokio::time::timeout(TEST_TIMEOUT, msgs.recv())
        .await
        .expect("the cleanup must report")
        .expect("sender alive");
    assert!(
        matches!(
            msg,
            Message::Task(crate::tui::messages::TaskMessage::CleanupSucceeded {
                follow_up: crate::tui::commands::CleanupFollowUp::ClearPointerAndRedispatch,
                ..
            })
        ),
        "the follow-up travels with the completion message: {msg:?}"
    );
}

#[tokio::test]
async fn a_delete_cleanup_does_not_hold_up_the_next_command() {
    let db = test_db().await;
    let (tx, mut msgs) = mpsc::unbounded_channel();
    let inner = Arc::new(MockProcessRunner::new(
        (0..60).map(|_| MockProcessRunner::ok()).collect(),
    ));
    let (open_gate, gate) = std::sync::mpsc::channel();
    let runner = Arc::new(GatedProbeTmux {
        inner: Arc::clone(&inner),
        gate: std::sync::Mutex::new(gate),
    });
    let rt = make_runtime(db.clone(), tx, runner).await;
    let mut app = App::new(db.list_all().await);

    // If the drain waited for the teardown, this would not return: the
    // teardown is held at its first tmux call until the gate opens below.
    tokio::time::timeout(
        TEST_TIMEOUT,
        commands::dispatch(
            cleanup(crate::tui::commands::CleanupFollowUp::DeleteRow),
            &mut app,
            &rt,
        ),
    )
    .await
    .expect("a delete's cleanup must not be waited for");

    // The removal has not started: the teardown is still held.
    let calls = inner.flattened_calls();
    assert!(
        !calls.iter().any(|c| c.contains("worktree remove")),
        "the teardown ran ahead of the gate; calls: {calls:?}"
    );

    // Once released it still finishes and reports on its own.
    open_gate.send(()).unwrap();
    tokio::time::timeout(TEST_TIMEOUT, msgs.recv())
        .await
        .expect("the cleanup must report")
        .expect("sender alive");
}
