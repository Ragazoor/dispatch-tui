use super::*;
use crate::models::test_pane_id;
use crate::models::test_tmux_window;

#[tokio::test]
async fn exec_enter_split_mode_opens_pane() {
    let db = test_db().await;
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mock = Arc::new(MockProcessRunner::new(vec![
        MockProcessRunner::ok_with_stdout(b"%2\n"), // split_window_horizontal
    ]));
    let mut rt = make_runtime(db.clone(), tx, mock).await;
    rt.self_pane = Some(test_pane_id("%1"));

    rt.exec_enter_split_mode().await.unwrap();
    // EntryOpened message arrives via msg_tx — no error message expected.
    let msg = tokio::time::timeout(TEST_TIMEOUT, rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(
            msg,
            Message::Split(crate::tui::messages::SplitMessage::EntryOpened { .. })
        ),
        "Expected EntryOpened, got: {msg:?}"
    );
}

#[tokio::test]
async fn exec_enter_split_mode_no_tmux_settles_the_entry() {
    let db = test_db().await;
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mock = Arc::new(MockProcessRunner::new(vec![]));
    let rt = make_runtime(db.clone(), tx, mock).await;

    rt.exec_enter_split_mode().await.unwrap();
    let msg = tokio::time::timeout(TEST_TIMEOUT, rx.recv())
        .await
        .unwrap()
        .unwrap();
    // Carried on EnterFailed rather than raised as a bare status message: the
    // board holds every further [s] until the entry settles, so a failure that
    // only told the user would wedge the key (docs/specs/split-pane.allium:
    // SplitPaneEntrySettles).
    assert!(
        matches!(
            &msg,
            Message::Split(crate::tui::messages::SplitMessage::EnterFailed {
                failure: crate::tui::messages::EnterFailure::NoTmux
            })
        ),
        "Expected EnterFailed(NoTmux), got: {msg:?}"
    );
}

#[tokio::test]
async fn exec_enter_split_mode_with_task_joins_pane() {
    let db = test_db().await;
    let (tx, mut rx) = mpsc::unbounded_channel();
    // join_pane no longer needs its own display-message: resolving the source
    // window by exact name already yields that window's pane ID, out of band.
    let mock = Arc::new(
        MockProcessRunner::new(vec![
            // companion_pane_ids: no pane carries a dispatch role
            MockProcessRunner::ok_with_stdout(b"%1 \n"),
            MockProcessRunner::ok(), // join_pane: join-pane command
            MockProcessRunner::ok(), // set-option -p: home window
            MockProcessRunner::ok_with_stdout(b"board\n"), // leftover check: task-0194ed5b-f38a-71a7-93fe-7d246f200001 is gone
        ])
        .with_windows(&["task-0194ed5b-f38a-71a7-93fe-7d246f200001"]),
    );
    let mut rt = make_runtime(db.clone(), tx, mock.clone()).await;
    rt.self_pane = Some(test_pane_id("%1"));

    rt.exec_enter_split_mode_with_task(
        TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f200001),
        &test_tmux_window("task-0194ed5b-f38a-71a7-93fe-7d246f200001"),
    )
    .await
    .unwrap();
    let calls = mock.recorded_calls();
    assert!(calls[1].1.contains(&"join-pane".to_string()));
    assert!(
        calls[1].1.contains(
            &mock
                .pane_id_of("task-0194ed5b-f38a-71a7-93fe-7d246f200001")
                .to_string()
        ),
        "the source must be the resolved pane, not the window name"
    );
    let msg = tokio::time::timeout(TEST_TIMEOUT, rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(
            &msg,
            Message::Split(crate::tui::messages::SplitMessage::EntryOpened {
                task_id: Some(TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f200001)),
                ..
            })
        ),
        "Expected EntryOpened with task 1, got: {msg:?}"
    );
}

#[tokio::test]
async fn exec_enter_split_mode_with_task_kills_leftover_companion_panes_after_join() {
    // The window holds the agent's own pane (%1), the agent-tree companion
    // (%2) and an editor pane opened from it (%5). Once the agent's pane is
    // joined out, both companions must be killed: a lone tree pane is
    // indistinguishable from "hidden" to the agent-tree toggle, and an editor
    // pane has no owner left at all (docs/specs/agent-tree.allium:
    // ToggleVsSplitPaneInteraction).
    let db = test_db().await;
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mock = Arc::new(
        MockProcessRunner::new(vec![
            // companion_pane_ids: both dispatch-created panes, by their roles.
            MockProcessRunner::ok_with_stdout(b"%1 \n%2 agent_tree\n%5 editor\n"),
            MockProcessRunner::ok(), // join_pane: join-pane
            MockProcessRunner::ok(), // set-option -p: home window
            MockProcessRunner::ok(), // kill-pane %2
            MockProcessRunner::ok(), // kill-pane %5
            MockProcessRunner::ok_with_stdout(b"board\n"), // leftover check: task-0194ed5b-f38a-71a7-93fe-7d246f200001 is gone
        ])
        .with_windows(&["task-0194ed5b-f38a-71a7-93fe-7d246f200001"]),
    );
    let mut rt = make_runtime(db.clone(), tx, mock.clone()).await;
    rt.self_pane = Some(test_pane_id("%1"));

    rt.exec_enter_split_mode_with_task(
        TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f200001),
        &test_tmux_window("task-0194ed5b-f38a-71a7-93fe-7d246f200001"),
    )
    .await
    .unwrap();
    let calls = mock.recorded_calls();
    assert_eq!(calls.len(), 6, "calls: {calls:?}");
    assert_eq!(calls[3].1, vec!["kill-pane", "-t", "%2"]);
    assert_eq!(calls[4].1, vec!["kill-pane", "-t", "%5"]);
    let msg = tokio::time::timeout(TEST_TIMEOUT, rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(
            &msg,
            Message::Split(crate::tui::messages::SplitMessage::EntryOpened {
                task_id: Some(TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f200001)),
                ..
            })
        ),
        "Expected EntryOpened with task 1, got: {msg:?}"
    );
}

// split-pane.allium: "Companion-pane draining" — a check that cannot tell
// which panes are dispatch's stops the pin before any pane moves.
#[tokio::test]
async fn exec_enter_split_mode_with_task_fails_before_the_join_if_companion_check_fails() {
    let db = test_db().await;
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mock = Arc::new(
        MockProcessRunner::new(vec![
            MockProcessRunner::fail("list-panes error"), // companion_pane_ids check
        ])
        .with_windows(&["task-0194ed5b-f38a-71a7-93fe-7d246f200001"]),
    );
    let mut rt = make_runtime(db.clone(), tx, mock.clone()).await;
    rt.self_pane = Some(test_pane_id("%1"));

    rt.exec_enter_split_mode_with_task(
        TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f200001),
        &test_tmux_window("task-0194ed5b-f38a-71a7-93fe-7d246f200001"),
    )
    .await
    .unwrap();
    assert_eq!(mock.recorded_calls().len(), 1, "no pane moved");
    let msg = tokio::time::timeout(TEST_TIMEOUT, rx.recv())
        .await
        .unwrap()
        .unwrap();
    let Message::Split(crate::tui::messages::SplitMessage::EnterFailed {
        failure: crate::tui::messages::EnterFailure::Failed(error),
    }) = &msg
    else {
        panic!("Expected EnterFailed, got: {msg:?}");
    };
    assert!(error.contains("list-panes error"), "{error}");
}

#[tokio::test]
async fn exec_enter_split_mode_with_task_succeeds_even_if_companion_kill_fails() {
    let db = test_db().await;
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mock = Arc::new(
        MockProcessRunner::new(vec![
            // companion_pane_ids: tree pane %2, no editor pane
            MockProcessRunner::ok_with_stdout(b"%1 \n%2 agent_tree\n"),
            MockProcessRunner::ok(), // join_pane: join-pane
            MockProcessRunner::ok(), // set-option -p: home window
            MockProcessRunner::fail("kill-pane error"),
            // leftover check: the unkilled companion keeps task-0194ed5b-f38a-71a7-93fe-7d246f200001 alive, and
            // tagging it is best-effort too
            MockProcessRunner::ok_with_stdout(
                b"board\ntask-0194ed5b-f38a-71a7-93fe-7d246f200001\n",
            ),
            MockProcessRunner::fail("set-option error"),
        ])
        .with_windows(&["task-0194ed5b-f38a-71a7-93fe-7d246f200001"]),
    );
    let mut rt = make_runtime(db.clone(), tx, mock.clone()).await;
    rt.self_pane = Some(test_pane_id("%1"));

    rt.exec_enter_split_mode_with_task(
        TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f200001),
        &test_tmux_window("task-0194ed5b-f38a-71a7-93fe-7d246f200001"),
    )
    .await
    .unwrap();
    let msg = tokio::time::timeout(TEST_TIMEOUT, rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(
            &msg,
            Message::Split(crate::tui::messages::SplitMessage::EntryOpened { .. })
        ),
        "Expected EntryOpened despite the failed companion kill, got: {msg:?}"
    );
}

#[tokio::test]
async fn exec_exit_split_mode_with_restore_breaks_pane() {
    let db = test_db().await;
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mock = Arc::new(MockProcessRunner::new(vec![
        MockProcessRunner::ok(), // list-windows (duplicate-name check)
        MockProcessRunner::ok(), // break_pane_to_window
        MockProcessRunner::ok(), // set-option -u: clear the home tag
        MockProcessRunner::ok(), // set-option window-status-format (hide)
    ]));
    let rt = make_runtime(db.clone(), tx, mock.clone()).await;

    rt.exec_exit_split_mode(
        &test_pane_id("%2"),
        Some(&test_tmux_window(
            "task-0194ed5b-f38a-71a7-93fe-7d246f200001",
        )),
        None,
    )
    .await
    .unwrap();
    let calls = mock.recorded_calls();
    assert!(calls[1].1.contains(&"break-pane".to_string()));
    let msg = tokio::time::timeout(TEST_TIMEOUT, rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(
            msg,
            Message::Split(crate::tui::messages::SplitMessage::PaneClosed)
        ),
        "Expected PaneClosed, got: {msg:?}"
    );
}

#[tokio::test]
async fn exec_exit_split_mode_without_restore_kills_pane() {
    let db = test_db().await;
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mock = Arc::new(MockProcessRunner::new(vec![
        MockProcessRunner::ok(), // kill_pane
    ]));
    let rt = make_runtime(db.clone(), tx, mock.clone()).await;

    rt.exec_exit_split_mode(&test_pane_id("%2"), None, None)
        .await
        .unwrap();
    let calls = mock.recorded_calls();
    assert!(calls[0].1.contains(&"kill-pane".to_string()));
    let msg = tokio::time::timeout(TEST_TIMEOUT, rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(
            msg,
            Message::Split(crate::tui::messages::SplitMessage::PaneClosed)
        ),
        "Expected PaneClosed, got: {msg:?}"
    );
}

#[tokio::test]
async fn exec_check_split_pane_existing_pane_no_message() {
    let db = test_db().await;
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mock = Arc::new(MockProcessRunner::new(vec![
        MockProcessRunner::ok_with_stdout(b"%1\n%2\n"), // pane_exists → listing contains %2
    ]));
    let rt = make_runtime(db.clone(), tx, mock).await;

    rt.exec_check_split_pane(&test_pane_id("%2")).await.unwrap();
    assert!(
        rx.try_recv().is_err(),
        "expected no message when pane exists"
    );
}

#[tokio::test]
async fn exec_check_split_pane_failed_query_sends_nothing() {
    let db = test_db().await;
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mock = Arc::new(MockProcessRunner::new(vec![MockProcessRunner::fail(
        "timed out",
    )]));
    let rt = make_runtime(db.clone(), tx, mock).await;

    rt.exec_check_split_pane(&test_pane_id("%2")).await.unwrap();
    assert!(
        rx.try_recv().is_err(),
        "a failed pane query must not read as a closed pane"
    );
}

#[tokio::test]
async fn exec_respawn_split_pane_failure_with_pane_still_listed_sends_nothing() {
    let db = test_db().await;
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mock = Arc::new(MockProcessRunner::new(vec![
        MockProcessRunner::fail("respawn refused"),
        MockProcessRunner::ok_with_stdout(b"%2\n"), // pane still listed
    ]));
    let rt = make_runtime(db.clone(), tx, mock).await;

    rt.exec_respawn_split_pane(&test_pane_id("%2"))
        .await
        .unwrap();
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn exec_check_split_pane_gone_sends_closed() {
    let db = test_db().await;
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mock = Arc::new(MockProcessRunner::new(vec![
        // pane_exists → the listing no longer contains %2. Note this is a
        // *successful* tmux call: real tmux exits 0 for an unknown pane, which is
        // why absence has to be detected by membership rather than exit status.
        MockProcessRunner::ok_with_stdout(b"%1\n%7\n"),
    ]));
    let rt = make_runtime(db.clone(), tx, mock).await;

    rt.exec_check_split_pane(&test_pane_id("%2")).await.unwrap();
    let msg = tokio::time::timeout(TEST_TIMEOUT, rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(
            msg,
            Message::Split(crate::tui::messages::SplitMessage::PaneClosed)
        ),
        "Expected PaneClosed, got: {msg:?}"
    );
}

#[tokio::test]
async fn exec_respawn_split_pane_gone_sends_closed() {
    let db = test_db().await;
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mock = Arc::new(MockProcessRunner::new(vec![
        MockProcessRunner::fail("no pane"), // respawn_pane fails when pane is gone
        MockProcessRunner::ok_with_stdout(b"%1\n"), // pane_exists: %2 not listed
    ]));
    let rt = make_runtime(db.clone(), tx, mock).await;

    rt.exec_respawn_split_pane(&test_pane_id("%2"))
        .await
        .unwrap();
    let msg = tokio::time::timeout(TEST_TIMEOUT, rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(
            msg,
            Message::Split(crate::tui::messages::SplitMessage::PaneClosed)
        ),
        "Expected PaneClosed when pane gone, got: {msg:?}"
    );
}

#[tokio::test]
async fn exec_respawn_split_pane_respawn_fails_sends_closed() {
    let db = test_db().await;
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mock = Arc::new(MockProcessRunner::new(vec![
        MockProcessRunner::fail("respawn err"), // respawn_pane fails
        MockProcessRunner::ok_with_stdout(b"%1\n"), // pane_exists: %2 not listed
    ]));
    let rt = make_runtime(db.clone(), tx, mock).await;

    rt.exec_respawn_split_pane(&test_pane_id("%2"))
        .await
        .unwrap();
    let msg = tokio::time::timeout(TEST_TIMEOUT, rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(
            msg,
            Message::Split(crate::tui::messages::SplitMessage::PaneClosed)
        ),
        "Expected PaneClosed when respawn fails, got: {msg:?}"
    );
}

#[tokio::test]
async fn exec_swap_split_pane_uses_swap_pane() {
    let db = test_db().await;
    let (tx, mut rx) = mpsc::unbounded_channel();
    // pane_id_for_window resolves out of band, so it is not a recorded call.
    let mock = Arc::new(
        MockProcessRunner::new(vec![
            MockProcessRunner::ok(), // swap-pane
            MockProcessRunner::ok(), // set-option -p: home window
            MockProcessRunner::ok(), // kill-window (old pane had no task)
        ])
        .with_windows(&["task-0194ed5b-f38a-71a7-93fe-7d246f200001"]),
    );
    let rt = make_runtime(db.clone(), tx, mock.clone()).await;

    rt.exec_swap_split_pane(
        TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f200001),
        &test_tmux_window("task-0194ed5b-f38a-71a7-93fe-7d246f200001"),
        &test_pane_id("%2"),
        None,
    )
    .await
    .unwrap();
    let calls = mock.recorded_calls();
    // 1st call: swap-pane, sourced from the resolved pane ID rather than
    // `task-0194ed5b-f38a-71a7-93fe-7d246f200001.0` — a `<window>.<index>` target would prefix-match the window
    // name and depend on pane-base-index.
    assert!(calls[0].1.contains(&"swap-pane".to_string()));
    assert!(calls[0].1.contains(
        &mock
            .pane_id_of("task-0194ed5b-f38a-71a7-93fe-7d246f200001")
            .to_string()
    ));
    // 2nd call: the swapped-in pane is tagged with its home window
    assert!(calls[1].1.contains(&"@dispatch_home_window".to_string()));
    // 3rd call: kill-window (no old task to rename)
    assert!(calls[2].1.contains(&"kill-window".to_string()));
    // No 4th call — focus must NOT be transferred
    assert_eq!(calls.len(), 3, "select-pane must not be called after swap");
    let msg = tokio::time::timeout(TEST_TIMEOUT, rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(
            &msg,
            Message::Split(crate::tui::messages::SplitMessage::SwapOpened {
                task_id: TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f200001),
                ..
            })
        ),
        "Expected SwapOpened with task 1, got: {msg:?}"
    );
}

#[tokio::test]
async fn exec_swap_split_pane_renames_old_task_window() {
    let db = test_db().await;
    let (tx, mut rx) = mpsc::unbounded_channel();
    // pane_id_for_window / the resync's own window lookups resolve out of band,
    // so they are not recorded calls.
    let mock = Arc::new(
        MockProcessRunner::new(vec![
            // The outgoing name is free before anything moves, so there is no
            // leftover window to rejoin and nothing to refuse.
            MockProcessRunner::ok_with_stdout(
                b"board\ntask-0194ed5b-f38a-71a7-93fe-7d246f200003\n",
            ),
            MockProcessRunner::ok(), // swap-pane
            MockProcessRunner::ok(), // set-option -p: home window
            // rename-window first asks whether `task-0194ed5b-f38a-71a7-93fe-7d246f200002` is already taken: no
            // window answers to it, so the rename may proceed. A listing that
            // *did* name it would refuse the rename rather than leave two
            // windows sharing the name (tmux::rename_window).
            MockProcessRunner::ok_with_stdout(
                b"board\ntask-0194ed5b-f38a-71a7-93fe-7d246f200003\n",
            ),
            MockProcessRunner::ok(), // rename-window (old task had a window)
            MockProcessRunner::ok(), // set-option -w: rewrite @dispatch_dir to task 2's worktree
            // resync: list-panes finds the companion. It is still running the
            // *incoming* task's tree (3), which is exactly why it is stale — the
            // lookup matches on the binary and subcommand, not the id.
            MockProcessRunner::ok_with_stdout(b"%10 \n%11 agent_tree\n"),
            MockProcessRunner::ok(), // resync: kill-pane %11
            MockProcessRunner::ok_with_stdout(b"/repo/.worktrees/2-some-task\n"), // resync: show-options @dispatch_dir
            MockProcessRunner::ok_with_stdout(b"%12\n"), // resync: split-window relaunch
            MockProcessRunner::ok(),                     // resync: set-option, the new pane's role
        ])
        .with_windows(&[
            "task-0194ed5b-f38a-71a7-93fe-7d246f200003",
            "task-0194ed5b-f38a-71a7-93fe-7d246f200002",
        ]),
    );
    let rt = make_runtime(db.clone(), tx, mock.clone()).await;

    rt.exec_swap_split_pane(
        TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f200003),
        &test_tmux_window("task-0194ed5b-f38a-71a7-93fe-7d246f200003"),
        &test_pane_id("%2"),
        Some((
            &test_tmux_window("task-0194ed5b-f38a-71a7-93fe-7d246f200002"),
            "/repo/.worktrees/2-some-task",
        )),
    )
    .await
    .unwrap();
    let calls = mock.recorded_calls();
    // 1st call: is the outgoing name taken before any pane moves?
    assert_eq!(
        calls[0].1,
        vec!["list-windows", "-a", "-F", "#{window_name}"]
    );
    // 3rd call: the rename's own duplicate-name check — "is anything already
    // called task-0194ed5b-f38a-71a7-93fe-7d246f200002?". A listing naming it would refuse the rename rather than
    // leave two windows sharing the name (tmux::rename_window).
    assert_eq!(
        calls[3].1,
        vec!["list-windows", "-a", "-F", "#{window_name}"]
    );
    // 4th call should be rename-window, not kill-window
    assert!(calls[4].1.contains(&"rename-window".to_string()));
    // The rename *target* is the resolved pane ID; the new name stays a name.
    assert!(calls[4].1.contains(
        &mock
            .pane_id_of("task-0194ed5b-f38a-71a7-93fe-7d246f200003")
            .to_string()
    ));
    assert!(calls[4]
        .1
        .contains(&"task-0194ed5b-f38a-71a7-93fe-7d246f200002".to_string()));
    // 5th call: @dispatch_dir is rewritten to the outgoing task's worktree —
    // targeted by the *new* name ("task-0194ed5b-f38a-71a7-93fe-7d246f200002"), not the pane ID resolved in step
    // 1: swap-pane moves pane objects between windows, so that pane ID no
    // longer identifies anything in this window post-swap — only the window's
    // new name does. Without this rewrite the resync's start directory still
    // names task 3's worktree, since a rename never touches window options.
    assert_eq!(
        calls[5].1,
        vec![
            "set-option",
            "-w",
            "-t",
            mock.pane_id_of("task-0194ed5b-f38a-71a7-93fe-7d246f200002")
                .as_str(),
            "@dispatch_dir",
            "/repo/.worktrees/2-some-task",
        ]
    );
    // Companion pane resync: the renamed window's stale companion (still
    // showing the incoming task's tree) is killed and replaced with one for
    // the correct (old) task.
    assert!(calls[6].1.contains(&"list-panes".to_string()));
    assert_eq!(calls[7].1, vec!["kill-pane", "-t", "%11"]);
    assert!(calls[9].1.contains(&"split-window".to_string()));
    assert!(calls[9]
        .1
        .contains(&"0194ed5b-f38a-71a7-93fe-7d246f200002".to_string()));
    // …and the respawned pane is marked, or the resynced window would read as
    // companion-less to the next toggle.
    assert!(calls[10].1.contains(&"set-option".to_string()));
    // No further call — focus must NOT be transferred
    assert_eq!(calls.len(), 11, "select-pane must not be called after swap");
    let msg = tokio::time::timeout(TEST_TIMEOUT, rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(
            &msg,
            Message::Split(crate::tui::messages::SplitMessage::SwapOpened {
                task_id: TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f200003),
                ..
            })
        ),
        "Expected SwapOpened with task 3, got: {msg:?}"
    );
}

/// Event-loop: split-mode functions send results via msg_tx (not app.update)
mod split_mode_via_msg_tx {
    use super::*;

    #[tokio::test]
    async fn exec_enter_split_mode_sends_pane_opened_via_msg_tx() {
        let db = test_db().await;
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mock = Arc::new(MockProcessRunner::new(vec![
            MockProcessRunner::ok_with_stdout(b"%2\n"), // split_window_horizontal
        ]));
        let mut rt = make_runtime(db.clone(), tx, mock).await;
        rt.self_pane = Some(test_pane_id("%1"));

        rt.exec_enter_split_mode().await.unwrap();

        let msg = tokio::time::timeout(TEST_TIMEOUT, rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(
            matches!(
                &msg,
                Message::Split(crate::tui::messages::SplitMessage::EntryOpened {
                    pane_id,
                    task_id: None
                }) if pane_id == "%2"
            ),
            "Expected EntryOpened(%2), got: {msg:?}"
        );
    }

    #[tokio::test]
    async fn exec_enter_split_mode_no_tmux_sends_enter_failed_via_msg_tx() {
        let db = test_db().await;
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mock = Arc::new(MockProcessRunner::new(vec![]));
        let rt = make_runtime(db.clone(), tx, mock).await;

        rt.exec_enter_split_mode().await.unwrap();

        let msg = tokio::time::timeout(TEST_TIMEOUT, rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(
            matches!(
                &msg,
                Message::Split(crate::tui::messages::SplitMessage::EnterFailed {
                    failure: crate::tui::messages::EnterFailure::NoTmux
                })
            ),
            "Expected EnterFailed(NoTmux), got: {msg:?}"
        );
    }

    #[tokio::test]
    async fn exec_enter_split_mode_with_task_sends_pane_opened_via_msg_tx() {
        let db = test_db().await;
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mock = Arc::new(
            MockProcessRunner::new(vec![
                // companion_pane_ids: no pane carries a dispatch role
                MockProcessRunner::ok_with_stdout(b"%1 \n"),
                MockProcessRunner::ok(), // join_pane: join-pane command
                MockProcessRunner::ok(), // set-option -p: home window
                MockProcessRunner::ok_with_stdout(b"board\n"), // leftover check: task-0194ed5b-f38a-71a7-93fe-7d246f200001 is gone
            ])
            .with_windows(&["task-0194ed5b-f38a-71a7-93fe-7d246f200001"]),
        );
        let mut rt = make_runtime(db.clone(), tx, mock.clone()).await;
        rt.self_pane = Some(test_pane_id("%1"));

        rt.exec_enter_split_mode_with_task(
            TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f200001),
            &test_tmux_window("task-0194ed5b-f38a-71a7-93fe-7d246f200001"),
        )
        .await
        .unwrap();

        let calls = mock.recorded_calls();
        assert!(calls[1].1.contains(&"join-pane".to_string()));
        let msg = tokio::time::timeout(TEST_TIMEOUT, rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(
            matches!(
                &msg,
                Message::Split(crate::tui::messages::SplitMessage::EntryOpened {
                    task_id: Some(TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f200001)),
                    ..
                })
            ),
            "Expected EntryOpened with task, got: {msg:?}"
        );
    }

    #[tokio::test]
    async fn exec_exit_split_mode_with_restore_sends_pane_closed_via_msg_tx() {
        let db = test_db().await;
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mock = Arc::new(MockProcessRunner::new(vec![
            MockProcessRunner::ok(), // list-windows (duplicate-name check)
            MockProcessRunner::ok(), // break_pane_to_window
            MockProcessRunner::ok(), // set-option -u: clear the home tag
            MockProcessRunner::ok(), // set-option window-status-format (hide)
        ]));
        let rt = make_runtime(db.clone(), tx, mock.clone()).await;

        rt.exec_exit_split_mode(
            &test_pane_id("%2"),
            Some(&test_tmux_window(
                "task-0194ed5b-f38a-71a7-93fe-7d246f200001",
            )),
            None,
        )
        .await
        .unwrap();

        let calls = mock.recorded_calls();
        assert!(calls[1].1.contains(&"break-pane".to_string()));
        let msg = tokio::time::timeout(TEST_TIMEOUT, rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(
            matches!(
                msg,
                Message::Split(crate::tui::messages::SplitMessage::PaneClosed)
            ),
            "Expected PaneClosed, got: {msg:?}"
        );
    }

    // split-pane.allium: "Home tag on the pinned pane" — a tag that will not
    // clear is shown, and the pane, which is home, still closes the split.
    #[tokio::test]
    async fn exec_exit_split_mode_shows_a_stale_home_tag_and_still_closes() {
        let db = test_db().await;
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mock = Arc::new(MockProcessRunner::new(vec![
            MockProcessRunner::ok(), // list-windows (duplicate-name check)
            MockProcessRunner::ok(), // break_pane_to_window
            MockProcessRunner::ok(), // hide from the status bar
            MockProcessRunner::fail("set-option refused"), // clear the home tag
        ]));
        let rt = make_runtime(db.clone(), tx, mock.clone()).await;

        rt.exec_exit_split_mode(&test_pane_id("%2"), Some(&test_tmux_window("work")), None)
            .await
            .unwrap();

        let first = rx.recv().await.unwrap();
        let Message::System(crate::tui::messages::SystemMessage::Error(error)) = &first else {
            panic!("Expected the stale tag's error, got: {first:?}");
        };
        assert!(error.contains("set-option refused"), "{error}");
        let second = rx.recv().await.unwrap();
        assert!(
            matches!(
                second,
                Message::Split(crate::tui::messages::SplitMessage::PaneClosed)
            ),
            "Expected PaneClosed, got: {second:?}"
        );
    }

    #[tokio::test]
    async fn exec_exit_split_mode_without_restore_sends_pane_closed_via_msg_tx() {
        let db = test_db().await;
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mock = Arc::new(MockProcessRunner::new(vec![
            MockProcessRunner::ok(), // kill_pane
        ]));
        let rt = make_runtime(db.clone(), tx, mock.clone()).await;

        rt.exec_exit_split_mode(&test_pane_id("%2"), None, None)
            .await
            .unwrap();

        let calls = mock.recorded_calls();
        assert!(calls[0].1.contains(&"kill-pane".to_string()));
        let msg = tokio::time::timeout(TEST_TIMEOUT, rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(
            matches!(
                msg,
                Message::Split(crate::tui::messages::SplitMessage::PaneClosed)
            ),
            "Expected PaneClosed, got: {msg:?}"
        );
    }

    #[tokio::test]
    async fn exec_swap_split_pane_kills_old_window_and_sends_pane_opened_via_msg_tx() {
        let db = test_db().await;
        let (tx, mut rx) = mpsc::unbounded_channel();
        // pane_id_for_window resolves out of band, so it is not a recorded call.
        let mock = Arc::new(
            MockProcessRunner::new(vec![
                MockProcessRunner::ok(), // swap-pane
                MockProcessRunner::ok(), // set-option -p: home window
                MockProcessRunner::ok(), // kill-window (old pane had no task)
            ])
            .with_windows(&["task-0194ed5b-f38a-71a7-93fe-7d246f200001"]),
        );
        let rt = make_runtime(db.clone(), tx, mock.clone()).await;

        rt.exec_swap_split_pane(
            TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f200001),
            &test_tmux_window("task-0194ed5b-f38a-71a7-93fe-7d246f200001"),
            &test_pane_id("%2"),
            None,
        )
        .await
        .unwrap();

        let calls = mock.recorded_calls();
        assert!(calls[0].1.contains(&"swap-pane".to_string()));
        assert!(calls[2].1.contains(&"kill-window".to_string()));
        let msg = tokio::time::timeout(TEST_TIMEOUT, rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(
            matches!(
                &msg,
                Message::Split(crate::tui::messages::SplitMessage::SwapOpened {
                    task_id: TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f200001),
                    ..
                })
            ),
            "Expected SwapOpened with task, got: {msg:?}"
        );
    }

    #[tokio::test]
    async fn exec_focus_split_pane_returns_join_handle() {
        let db = test_db().await;
        let (tx, _rx) = mpsc::unbounded_channel();
        let mock = Arc::new(MockProcessRunner::new(vec![
            MockProcessRunner::ok(), // select-pane
        ]));
        let rt = make_runtime(db.clone(), tx, mock.clone()).await;

        // Must return a JoinHandle so the caller can fire-and-forget without blocking.
        rt.exec_focus_split_pane(test_pane_id("%2")).await.unwrap();

        let calls = mock.recorded_calls();
        assert!(calls[0].1.contains(&"select-pane".to_string()));
    }
}

/// Quitting with a task pinned breaks that agent's pane back out to a
/// standalone window, and the process must not go away while that tmux work is
/// still running. See `QuitAwaitsSplitPaneRestore`,
/// `QuitCompletesWhenRestoreSettles` and `QuitCompletesOnRestoreTimeout` in
/// `docs/specs/split-pane.allium`.
mod quit_awaits_split_restore {
    use super::*;

    const BOUND: Duration = Duration::from_secs(5);

    /// A restore that reports back only when its oneshot is fired — a
    /// deterministic stand-in for tmux, with no wall clock anywhere.
    fn pending_restore() -> (
        tokio::sync::oneshot::Sender<()>,
        tokio::task::JoinHandle<()>,
    ) {
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        (
            tx,
            tokio::spawn(async move {
                let _ = rx.await;
            }),
        )
    }

    #[tokio::test]
    async fn nothing_in_flight_completes_the_quit_at_once() {
        // QuitCompletesWithNothingToRestore: no exit was issued, so there is
        // nothing outstanding to wait for.
        assert!(await_split_restores(vec![], BOUND).await);
    }

    #[tokio::test]
    async fn a_restore_that_reports_back_completes_the_quit() {
        let (done_tx, handle) = pending_restore();
        done_tx.send(()).unwrap();

        assert!(await_split_restores(vec![handle], BOUND).await);
    }

    #[tokio::test]
    async fn a_restore_that_never_reports_back_is_abandoned() {
        // QuitCompletesOnRestoreTimeout. The oneshot is never fired, so the
        // only way out is the bound — injected as zero so the test's subject
        // is the deadline itself and not how long it takes to arrive.
        let (_done_tx, handle) = pending_restore();

        assert!(!await_split_restores(vec![handle], Duration::ZERO).await);
    }

    #[tokio::test]
    async fn every_outstanding_restore_is_waited_for_not_just_the_last() {
        // Exit is deliberately not gated while an exit is in flight — a press
        // during one is the remedy for a refusal (split-pane.allium:
        // HoldToggleWhileRearrangementInFlight), and `exit_split_if_active` keeps
        // `active` set until PaneClosed confirms. So [s] then q,y issues two
        // exits, and the first can still be moving a live agent's pane when the
        // second is issued. Waiting on only the newest would quit out from
        // under it.
        let (_first_tx, first) = pending_restore();
        let (second_tx, second) = pending_restore();

        // The newest restore reports; the oldest never does, so the quit is
        // still waiting and gives up on the bound instead.
        second_tx.send(()).unwrap();
        assert!(!await_split_restores(vec![first, second], Duration::ZERO).await);
    }

    #[tokio::test]
    async fn issuing_an_exit_leaves_the_restore_in_flight_for_shutdown() {
        // The runtime's stand-in for `SplitPane.restores_in_flight`: after the
        // exit command is dispatched, shutdown has a handle to wait on. Before
        // this existed the handle was dropped on the floor and the restore was
        // ordered but never awaited.
        let db = test_db().await;
        let (tx, _rx) = mpsc::unbounded_channel();
        let mock = Arc::new(MockProcessRunner::new(vec![
            MockProcessRunner::ok(), // break-pane
        ]));
        let rt = make_runtime(db.clone(), tx, mock).await;
        let mut app = App::new(vec![]);

        super::super::super::commands::dispatch(
            Command::Split(crate::tui::commands::SplitCommand::Exit {
                pane_id: test_pane_id("%2"),
                restore_window: Some(test_tmux_window(
                    "task-0194ed5b-f38a-71a7-93fe-7d246f200001",
                )),
                restore_dir: None,
            }),
            &mut app,
            &rt,
        )
        .await;

        assert_eq!(
            rt.take_split_restores().len(),
            1,
            "the exit's tmux work must be held for shutdown to wait on"
        );
    }

    #[tokio::test]
    async fn a_second_exit_does_not_displace_the_first_restore() {
        // The board can issue a second exit while the first is still moving a
        // pane (see every_outstanding_restore_is_waited_for_not_just_the_last).
        // Replacing the slot would leave the first restore unwaited-for.
        let db = test_db().await;
        let (tx, _rx) = mpsc::unbounded_channel();
        // Nothing is dispatched here, so the runner is never called — the
        // subject is the tracking, and the handles are outstanding because
        // their oneshots are unfired.
        let mock = Arc::new(MockProcessRunner::new(vec![]));
        let rt = make_runtime(db.clone(), tx, mock).await;

        rt.track_split_restore(pending_restore().1);
        rt.track_split_restore(pending_restore().1);

        assert_eq!(
            rt.take_split_restores().len(),
            2,
            "both outstanding restores must survive for shutdown to wait on"
        );
    }
}

/// A step after `swap-pane` failed, so the board must be told what tmux is
/// actually showing (`SwapSplitPane`'s post-swap failure guidance in
/// docs/specs/split-pane.allium). Each case is driven through the same three
/// failure points: the rename, the rejoin and the kill of the displaced window.
mod swap_fails_after_the_exchange {
    use super::*;
    use crate::tui::messages::SplitMessage;

    /// Where the swap fails once the panes are exchanged.
    #[derive(Clone, Copy)]
    enum FailingStep {
        Rename,
        Rejoin,
        Kill,
    }

    /// The tmux answers for a swap of task 3 into pinned pane `%2` that fails
    /// at `step`, followed by the reverse `swap-pane`'s own answer.
    fn responses(
        step: FailingStep,
        reverse: Result<std::process::Output>,
    ) -> Vec<Result<std::process::Output>> {
        let mut out = match step {
            FailingStep::Rename => vec![
                MockProcessRunner::ok_with_stdout(b"board\ntask-0194ed5b-f38a-71a7-93fe-7d246f200003\n"), // outgoing name is free
                MockProcessRunner::ok(),                               // swap-pane
                MockProcessRunner::ok(),                               // set-option -p: home window
                MockProcessRunner::ok_with_stdout(b"board\ntask-0194ed5b-f38a-71a7-93fe-7d246f200003\n"), // rename's duplicate check
                MockProcessRunner::fail("rename refused"),             // rename-window
            ],
            FailingStep::Rejoin => vec![
                // The outgoing name is held by the leftover awaiting `%2`.
                MockProcessRunner::ok_with_stdout(b"board\ntask-0194ed5b-f38a-71a7-93fe-7d246f200002\ntask-0194ed5b-f38a-71a7-93fe-7d246f200003\n"),
                MockProcessRunner::ok_with_stdout(b"%2\n"), // show-options: awaits %2
                MockProcessRunner::ok(),                    // list-panes: no companions
                MockProcessRunner::ok(),                    // swap-pane
                MockProcessRunner::ok(),                    // set-option -p: home window
                MockProcessRunner::fail("join refused"),    // join-pane
            ],
            FailingStep::Kill => vec![
                MockProcessRunner::ok(),                 // swap-pane
                MockProcessRunner::ok(),                 // set-option -p: home window
                MockProcessRunner::fail("kill refused"), // kill-window
            ],
        };
        out.push(reverse);
        out
    }

    /// Run the swap and return the recorded calls and every message it sent.
    async fn run(
        step: FailingStep,
        reverse: Result<std::process::Output>,
    ) -> (Arc<MockProcessRunner>, Vec<Message>) {
        let db = test_db().await;
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mock = Arc::new(
            MockProcessRunner::new(responses(step, reverse)).with_windows(&[
                "task-0194ed5b-f38a-71a7-93fe-7d246f200003",
                "task-0194ed5b-f38a-71a7-93fe-7d246f200002",
            ]),
        );
        let rt = make_runtime(db.clone(), tx, mock.clone()).await;
        let old_task = match step {
            FailingStep::Kill => None,
            FailingStep::Rename | FailingStep::Rejoin => {
                Some("task-0194ed5b-f38a-71a7-93fe-7d246f200002")
            }
        };
        let old_window = old_task.map(test_tmux_window);
        rt.exec_swap_split_pane(
            TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f200003),
            &test_tmux_window("task-0194ed5b-f38a-71a7-93fe-7d246f200003"),
            &test_pane_id("%2"),
            old_window
                .as_ref()
                .map(|w| (w, "/repo/.worktrees/2-some-task")),
        )
        .await
        .unwrap();
        // The spawned closure has finished, so every message it sent is queued.
        let mut msgs = Vec::new();
        while let Ok(msg) = rx.try_recv() {
            msgs.push(msg);
        }
        (mock, msgs)
    }

    /// The reverse `swap-pane` is the last call, exchanging the same two panes.
    fn assert_reversed_last(mock: &MockProcessRunner) {
        let expected = format!(
            "tmux swap-pane -d -s %2 -t {}",
            mock.pane_id_of("task-0194ed5b-f38a-71a7-93fe-7d246f200003")
        );
        let calls = mock.flattened_calls();
        assert_eq!(
            calls.last(),
            Some(&expected),
            "expected a reverse swap-pane as the last call, got: {calls:?}"
        );
    }

    async fn reversed_settles_as_failed(step: FailingStep) {
        let (mock, msgs) = run(step, MockProcessRunner::ok()).await;
        assert_reversed_last(&mock);
        assert!(
            matches!(
                msgs.as_slice(),
                [Message::Split(SplitMessage::SwapFailed { .. })]
            ),
            "the panes are back where they were, so the swap settles as failed: {msgs:?}"
        );
    }

    async fn unreversed_settles_on_the_incoming_task(step: FailingStep) {
        let (mock, msgs) = run(step, MockProcessRunner::fail("reverse refused")).await;
        assert_reversed_last(&mock);
        let new_pane = mock.pane_id_of("task-0194ed5b-f38a-71a7-93fe-7d246f200003");
        // One message, as on every swap: it settles on task 3, which the pane
        // now shows, and carries an error naming the window holding the
        // outgoing pane.
        assert!(
            matches!(
                msgs.as_slice(),
                [Message::Split(SplitMessage::SwapOpened {
                    pane_id,
                    task_id: TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f200003),
                    error: Some(error),
                })] if *pane_id == new_pane && error.contains("task-0194ed5b-f38a-71a7-93fe-7d246f200003")
            ),
            "the pane now shows task 3, so the swap settles on it: {msgs:?}"
        );
    }

    #[tokio::test]
    async fn rename_failure_reversed_settles_as_failed() {
        reversed_settles_as_failed(FailingStep::Rename).await;
    }

    #[tokio::test]
    async fn rename_failure_unreversed_settles_on_the_incoming_task() {
        unreversed_settles_on_the_incoming_task(FailingStep::Rename).await;
    }

    #[tokio::test]
    async fn rejoin_failure_reversed_settles_as_failed() {
        reversed_settles_as_failed(FailingStep::Rejoin).await;
    }

    #[tokio::test]
    async fn rejoin_failure_unreversed_settles_on_the_incoming_task() {
        unreversed_settles_on_the_incoming_task(FailingStep::Rejoin).await;
    }

    #[tokio::test]
    async fn kill_failure_reversed_settles_as_failed() {
        reversed_settles_as_failed(FailingStep::Kill).await;
    }

    #[tokio::test]
    async fn kill_failure_unreversed_settles_on_the_incoming_task() {
        unreversed_settles_on_the_incoming_task(FailingStep::Kill).await;
    }
}

#[tokio::test]
async fn enter_split_targets_the_boards_own_pane_not_the_active_one() {
    let db = test_db().await;
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mock = Arc::new(MockProcessRunner::new(vec![
        MockProcessRunner::ok_with_stdout(b"%2\n"), // split_window_horizontal only
    ]));
    let mut rt = make_runtime(db.clone(), tx, mock.clone()).await;
    rt.self_pane = Some(test_pane_id("%9"));

    rt.exec_enter_split_mode().await.unwrap();
    let _ = rx.recv().await.unwrap();

    let calls = mock.recorded_calls();
    assert_eq!(calls.len(), 1, "no display-message lookup: {calls:?}");
    assert!(calls[0].1.contains(&"split-window".to_string()));
    assert!(calls[0].1.contains(&"%9".to_string()));
}
