use super::*;
use crate::models::test_pane_id;
use crate::models::test_tmux_window;
use crate::runtime::store_target::signalled_exit;
use crate::runtime::terminal::release_terminal_on_termination;

// `db` is the concrete `Arc<Store>` in this fixture (see `test_db`), so the
// store traits must be in scope for their methods to resolve on it.
use crate::dispatch::mock_sequence::DispatchScript;
use crate::process::MockProcessRunner;
use crate::store::{
    CreateTaskRequest, EpicCrud, EpicRead, SettingsStore, Store, TaskCrud, TaskPatch,
};
use crate::tui::commands::SettingsCommand;

/// Timeout for async receive assertions in tests.
const TEST_TIMEOUT: Duration = Duration::from_secs(5);

#[tokio::test]
async fn db_error_formats_consistently() {
    assert_eq!(
        TuiRuntime::db_error("creating task", "disk full"),
        "DB error creating task: disk full"
    );
}

#[test]
fn startup_commands_prime_the_budget_snapshot() {
    // App::new leaves budget: None and tick_budget_poll increments before
    // comparing, so the first tick-driven poll is BUDGET_POLL_TICKS away. Without
    // a startup read the badge is blank for the first ~10s of every session even
    // when a warm snapshot is already on disk. dispatch.allium:
    // TokenBudgetIndicator
    // (@guarantee RefreshedAtStartupThenPeriodicallyNoRedrawWhenUnchanged).
    assert!(
        startup_commands().iter().any(|c| matches!(
            c,
            Command::Budget(crate::tui::commands::BudgetCommand::Refresh)
        )),
        "startup must read the budget snapshot once before the first poll"
    );
}

#[tokio::test]
async fn setup_tmux_for_tui_renames_window_and_binds_key() {
    let mock = MockProcessRunner::new(vec![
        // The rename first checks the new name is free *in this session*:
        // nothing answers to "TUI" there yet, so the rename proceeds. A second
        // board in the same session is refused here rather than creating a
        // second window named "TUI", which would break the prefix+Space jump
        // for both. A "TUI" window in some other session is not dispatch's
        // board and does not block this — startup.allium's
        // `config.board_window_name`.
        MockProcessRunner::ok_with_stdout(b""), // rename: list-panes -s
        MockProcessRunner::ok(),                // rename-window
        MockProcessRunner::ok(),                // set-option -wu (list it)
        MockProcessRunner::ok(),                // set-option -w: the board's mark
        MockProcessRunner::ok(),                // list-keys: nothing stale
        MockProcessRunner::ok(),                // bind_key (space)
        MockProcessRunner::ok(),                // bind_key (agent-tree toggle)
    ])
    .with_queued_window_lookup();
    setup_tmux_for_tui(
        "work",
        Some(&test_pane_id("%3")),
        &PrefixKeys::default(),
        &mock,
    );
    let calls = mock.recorded_calls();
    assert_eq!(calls.len(), 7);
    assert_eq!(
        calls[0].1,
        vec![
            "list-panes",
            "-s",
            "-t",
            "=work",
            "-F",
            "#{pane_active} #{pane_id} #{window_name}"
        ],
        "the duplicate check is scoped to this session, not the whole server"
    );
    assert_eq!(
        calls[1].1,
        vec!["rename-window", "-t", "%3", TUI_WINDOW_NAME.as_str()],
        "the rename targets this process's own pane, never the session's active one"
    );
    // `=` anchors the target to an exact name match. This binding is executed by
    // tmux itself, so it cannot use the pane-ID resolution `tmux::window_target`
    // applies elsewhere — a pane ID captured at bind time would go stale. tmux's
    // `=` sigil does work for `select-window` (verified against 3.5a), and
    // without it a window whose name merely starts with the TUI window's name
    // could absorb the jump. See the `TmuxWindowTargetedExactly` invariant in
    // docs/specs/dispatch.allium.
    assert_eq!(
        calls[2].1,
        vec!["set-option", "-wu", "-t", "%3", "window-status-format"],
        "a board started in an agent's window lists it once it is the board's \
         (AgentWindowsStayOffTheStatusBar)"
    );
    assert_eq!(
        calls[3].1,
        vec!["set-option", "-w", "-t", "%3", "@dispatch_board", "1"],
        "startup.allium: config.board_window_marker — the renamed window is marked as the board's"
    );
    assert_eq!(calls[4].1, vec!["list-keys", "-T", "prefix"]);
    assert_eq!(
        calls[5].1,
        vec![
            "bind-key",
            "Space",
            &format!("select-window -t ={TUI_WINDOW_NAME}")
        ]
    );
    assert_eq!(
        calls[6].1,
        vec!["bind-key", AGENT_TREE_TOGGLE_KEY, AGENT_TREE_TOGGLE_COMMAND]
    );
}

/// dispatch.allium: AgentWindowsStayOffTheStatusBar — the board hides the
/// agent windows already open in its own session when it starts, each by its
/// pane, and lists nothing of any other session.
#[tokio::test]
async fn wire_tmux_for_tui_hides_the_agent_windows_of_its_own_session() {
    let mock = MockProcessRunner::new(vec![
        MockProcessRunner::ok_with_stdout(b"1 work TUI\n"), // display-message
        MockProcessRunner::ok_with_stdout(b"1 %7 TUI\n"),   // rename: list-panes -s
        MockProcessRunner::ok(),                            // set-option -w: the board's mark
        MockProcessRunner::ok(),                            // list-keys
        MockProcessRunner::ok(),                            // bind_key (space)
        MockProcessRunner::ok(),                            // bind_key (agent-tree toggle)
        MockProcessRunner::ok_with_stdout(
            b"@1\t%7\t1\t\tTUI\n@2\t%9\t\t\ttask-4\n@2\t%8\t\t\ttask-4\n@3\t%10\t\t\tbtop\n@4\t%11\t\ttask:5\tada\n",
        ),
        MockProcessRunner::ok(), // set-option (hide task-4)
        MockProcessRunner::ok(), // set-option (hide ada)
        MockProcessRunner::ok(), // set-environment
        MockProcessRunner::ok(), // set-environment
        MockProcessRunner::ok(), // set-environment
    ])
    .with_queued_window_lookup();
    wire_tmux_for_tui(
        "http://127.0.0.1:3000",
        8899,
        std::path::Path::new("/data"),
        &PrefixKeys::default(),
        Some(test_pane_id("%7")),
        &mock,
    );
    let calls: Vec<Vec<String>> = mock.recorded_calls().into_iter().map(|(_, a)| a).collect();
    let sweep = calls
        .iter()
        .rposition(|a| {
            a[..]
                == [
                    "list-panes",
                    "-s",
                    "-t",
                    "=work",
                    "-F",
                    tmux::AGENT_WINDOW_LISTING_FORMAT,
                ]
        })
        .expect("the sweep lists the board's session");
    assert!(calls[..sweep]
        .iter()
        .any(|a| a.first().is_some_and(|c| c == "list-keys")));
    assert_eq!(
        calls[sweep + 1],
        vec!["set-option", "-w", "-t", "%9", "window-status-format", ""]
    );
    let hides = calls
        .iter()
        .filter(|a| a.iter().any(|x| x == "window-status-format") && a[1] == "-w")
        .count();
    assert_eq!(hides, 2, "only the agent windows are hidden: {calls:?}");
    assert_eq!(
        calls[sweep + 2],
        vec!["set-option", "-w", "-t", "%11", "window-status-format", ""],
        "a window named after its agent is hidden by its tag"
    );
    assert!(
        !calls.iter().any(|a| a.iter().any(|x| x == "-a")),
        "nothing server-wide is listed: {calls:?}"
    );
}

#[tokio::test]
async fn setup_tmux_for_tui_binds_keys_but_renames_nothing_without_a_self_pane() {
    // Every fallback target resolves to the session's *active* pane, so the
    // rename would land on a window this process is not in — and that name is
    // what the next launch retires by. The keybindings are session-wide and do
    // not depend on the pane, so they are still set.
    let mock = MockProcessRunner::new(vec![
        MockProcessRunner::ok(), // list-keys
        MockProcessRunner::ok(), // bind_key (space)
        MockProcessRunner::ok(), // bind_key (agent-tree toggle)
    ])
    .with_queued_window_lookup();
    setup_tmux_for_tui("work", None, &PrefixKeys::default(), &mock);
    let calls = mock.recorded_calls();
    assert_eq!(calls.len(), 3);
    assert!(
        !calls
            .iter()
            .any(|(_, args)| args.first().is_some_and(|a| a == "rename-window")),
        "a rename with no pane to target would name the wrong window: {calls:?}"
    );
}

/// A board that cannot learn its session publishes nothing to it, so its
/// companion panes would reach the default port and store: the setup errors
/// say so.
#[tokio::test]
async fn wire_tmux_for_tui_reports_a_session_it_could_not_read() {
    let mock = MockProcessRunner::new(vec![
        MockProcessRunner::fail("no server running"), // display-message
        MockProcessRunner::ok(),                      // list-keys
        MockProcessRunner::ok(),                      // bind_key (space)
        MockProcessRunner::ok(),                      // bind_key (agent-tree toggle)
    ])
    .with_queued_window_lookup();
    let wiring = wire_tmux_for_tui(
        "http://127.0.0.1:3000",
        8899,
        std::path::Path::new("/data"),
        &PrefixKeys::default(),
        Some(test_pane_id("%7")),
        &mock,
    );
    let errors = wiring.setup_errors.join(" ");
    assert!(errors.contains("no server running"), "{errors}");
    assert!(errors.contains("default"), "{errors}");
    assert!(
        !mock.recorded_calls().iter().any(|(_, args)| args
            .first()
            .is_some_and(|a| a == "set-environment" || a == "rename-window")),
        "nothing is published to, or renamed in, a session that is not known"
    );
}

#[tokio::test]
async fn teardown_tmux_for_tui_unbinds_and_restores_name() {
    let mock = MockProcessRunner::new(vec![
        MockProcessRunner::ok(),                        // unbind_key (space)
        MockProcessRunner::ok_with_stdout(b"%7\t\t\n"), // list-panes: nothing pinned
        MockProcessRunner::ok(),                        // set-option -wu: the board's mark
        MockProcessRunner::ok(),                        // unbind_key (agent-tree toggle)
        MockProcessRunner::ok(),                        // rename_window: has_window("my-shell")
        MockProcessRunner::ok(),                        // rename_window
        MockProcessRunner::ok_with_stdout(b"%7\t\t\n"), // list-panes: no agent's pane
        MockProcessRunner::ok(),                        // set-option -wu (listed)
    ])
    .with_windows(&[TUI_WINDOW_NAME.as_str()]);
    // H6: the rename targets this board's own pane, not a server-wide lookup
    // of the name `TUI`.
    let own = test_pane_id("%7");
    teardown_tmux_for_tui(
        "work",
        Some(&own),
        Some(&test_tmux_window("my-shell")),
        &all_bound(&PrefixKeys::default()),
        &mock,
    );
    let calls = mock.recorded_calls();
    assert_eq!(calls.len(), 8);
    assert_eq!(calls[0].1, vec!["unbind-key", "Space"]);
    assert_eq!(calls[1].1, vec!["unbind-key", AGENT_TREE_TOGGLE_KEY]);
    assert_eq!(
        calls[3].1,
        vec!["set-option", "-w", "-u", "-t", "%7", "@dispatch_board"],
        "the board's mark goes before the name is put back"
    );
    // Only `my-shell`, the *new* name, stays a name; the target is the
    // board's own pane.
    assert_eq!(calls[5].1, vec!["rename-window", "-t", "%7", "my-shell"]);
}

// startup.allium: ASignalledBoardRunsItsExit, split-pane.allium — a quit whose
// split restore timed out leaves its window named TUI while the agent is
// still pinned in it, for the next launch to return home.
#[tokio::test]
async fn a_quit_with_an_agent_still_pinned_keeps_the_tui_name() {
    let mock = MockProcessRunner::new(vec![
        MockProcessRunner::ok(),
        MockProcessRunner::ok(),
        MockProcessRunner::ok_with_stdout(b"%7\t\t\n%9\ttask-42\t/work/42\n"),
    ]);
    teardown_tmux_for_tui(
        "work",
        Some(&test_pane_id("%7")),
        Some(&test_tmux_window("my-shell")),
        &all_bound(&PrefixKeys::default()),
        &mock,
    );
    assert_eq!(mock.recorded_calls().len(), 3, "no rename");
}

/// A signalled exit with no store or store record to tidy, and `tmux` wired.
fn signalled_exit_for(tmux: TmuxWiredSlot, runner: Arc<MockProcessRunner>) -> SignalledExit {
    SignalledExit {
        store: None,
        record_db: None,
        tmux: Arc::new(tmux),
        store_connection: Arc::new(OnceLock::new()),
        runner,
    }
}

/// What a board that renamed its window from `original` tears down.
fn wired(original: Option<&str>) -> TmuxWiredSlot {
    std::sync::Mutex::new(Some(teardown_from(original)))
}

fn teardown_from(original: Option<&str>) -> TmuxTeardown {
    TmuxTeardown {
        session: "work".to_string(),
        self_pane: Some(test_pane_id("%7")),
        original_window_name: original.map(test_tmux_window),
        prefix_keys: all_bound(&moved_keys()),
    }
}

// startup.allium: BoardLifecycle's ASignalledBoardRunsItsExit — a signalled
// board removes the key bindings it made, and none it did not.
#[tokio::test]
async fn a_signalled_board_unbinds_the_keys_it_bound() {
    let mock = MockProcessRunner::new(vec![
        MockProcessRunner::ok(),
        MockProcessRunner::ok(),
        MockProcessRunner::ok_with_stdout(b"%7\t\t\n"), // list-panes: nothing pinned
        MockProcessRunner::ok(),                        // set-option -wu: the board's mark
        MockProcessRunner::ok(),                        // set-option -w: automatic-rename
    ]);
    tear_down_tmux_on_termination(&wired(None), &mock);
    let calls = mock.recorded_calls();
    assert_eq!(calls.len(), 5);
    assert_eq!(calls[0].1, vec!["unbind-key", "j"]);
    assert_eq!(calls[1].1, vec!["unbind-key", "C-t"]);
}

// startup.allium: ASignalledBoardRunsItsExit — a signalled board puts back
// its window's name, so the next launch does not retire that window as TUI.
#[tokio::test]
async fn a_signalled_board_puts_back_its_windows_name_after_unbinding() {
    let mock = MockProcessRunner::new(vec![
        MockProcessRunner::ok(),                        // unbind j
        MockProcessRunner::ok(),                        // unbind C-t
        MockProcessRunner::ok_with_stdout(b"%7\t\t\n"), // list-panes: nothing pinned
        MockProcessRunner::ok(),                        // set-option -wu: the board's mark
        MockProcessRunner::ok(),                        // rename_window: has_window("my-shell")
        MockProcessRunner::ok(),                        // rename_window
        MockProcessRunner::ok_with_stdout(b"%7\t\t\n"), // list-panes: no agent's pane
        MockProcessRunner::ok(),                        // set-option -wu (listed)
    ])
    .with_windows(&[TUI_WINDOW_NAME.as_str()]);
    tear_down_tmux_on_termination(&wired(Some("my-shell")), &mock);
    let calls = mock.recorded_calls();
    assert_eq!(calls.len(), 8);
    assert_eq!(calls[0].1, vec!["unbind-key", "j"]);
    assert_eq!(calls[1].1, vec!["unbind-key", "C-t"]);
    assert_eq!(calls[5].1, vec!["rename-window", "-t", "%7", "my-shell"]);
}

/// dispatch.allium: AgentWindowsStayOffTheStatusBar — a board started in an
/// agent's window gives the window back hidden, as the agent window it is
/// again.
#[tokio::test]
async fn a_board_that_gives_back_an_agent_windows_name_hides_it_again() {
    let mock = MockProcessRunner::new(vec![
        MockProcessRunner::ok(),                        // unbind j
        MockProcessRunner::ok(),                        // unbind C-t
        MockProcessRunner::ok_with_stdout(b"%7\t\t\n"), // list-panes: nothing pinned
        MockProcessRunner::ok(),                        // set-option -wu: the board's mark
        MockProcessRunner::ok(),                        // rename_window: has_window("task-3")
        MockProcessRunner::ok(),                        // rename_window
        MockProcessRunner::ok_with_stdout(b"%7\t\t\n"), // list-panes: no tag, an older name
        MockProcessRunner::ok(),                        // set-option (hide)
    ])
    .with_windows(&[TUI_WINDOW_NAME.as_str()]);
    tear_down_tmux_on_termination(&wired(Some("task-3")), &mock);
    let calls = mock.recorded_calls();
    assert_eq!(calls[5].1, vec!["rename-window", "-t", "%7", "task-3"]);
    assert_eq!(
        calls[7].1,
        vec!["set-option", "-w", "-t", "%7", "window-status-format", ""]
    );
}

/// The same for the oldest orchestrator name, `orch-<id>`, with no tagged
/// pane: it is an agent window by its name.
#[tokio::test]
async fn a_board_that_gives_back_an_old_orch_name_hides_it_again() {
    let mock = MockProcessRunner::new(vec![
        MockProcessRunner::ok(),                        // unbind j
        MockProcessRunner::ok(),                        // unbind C-t
        MockProcessRunner::ok_with_stdout(b"%7\t\t\n"), // list-panes: nothing pinned
        MockProcessRunner::ok(),                        // set-option -wu: the board's mark
        MockProcessRunner::ok(),                        // rename_window: has_window("orch-3")
        MockProcessRunner::ok(),                        // rename_window
        MockProcessRunner::ok_with_stdout(b"%7\t\t\n"), // list-panes: no tag
        MockProcessRunner::ok(),                        // set-option (hide)
    ])
    .with_windows(&[TUI_WINDOW_NAME.as_str()]);
    tear_down_tmux_on_termination(&wired(Some("orch-3")), &mock);
    let calls = mock.recorded_calls();
    assert_eq!(
        calls[7].1,
        vec!["set-option", "-w", "-t", "%7", "window-status-format", ""],
        "{calls:?}"
    );
}

/// The same for a window named after its agent: its tagged agent pane makes
/// it an agent's window (dispatch.allium: AgentPaneCarriesItsOwner).
#[tokio::test]
async fn a_board_that_gives_back_an_agent_named_window_hides_it_by_its_tag() {
    let mock = MockProcessRunner::new(vec![
        MockProcessRunner::ok(),                                      // unbind j
        MockProcessRunner::ok(),                                      // unbind C-t
        MockProcessRunner::ok_with_stdout(b"%7\t\t\n"),               // list-panes: nothing pinned
        MockProcessRunner::ok(), // set-option -wu: the board's mark
        MockProcessRunner::ok(), // rename_window: has_window("ada")
        MockProcessRunner::ok(), // rename_window
        MockProcessRunner::ok_with_stdout(b"%7\t\t\n%8\t\ttask:3\n"), // list-panes: a tagged pane
        MockProcessRunner::ok(), // set-option (hide)
    ])
    .with_windows(&[TUI_WINDOW_NAME.as_str()]);
    tear_down_tmux_on_termination(&wired(Some("ada")), &mock);
    let calls = mock.recorded_calls();
    assert_eq!(
        calls[5].1,
        vec!["rename-window", "-t", "%7", "ada"],
        "{calls:?}"
    );
    assert_eq!(calls[6].1[0], "list-panes", "{calls:?}");
    assert_eq!(
        calls[7].1,
        vec!["set-option", "-w", "-t", "%7", "window-status-format", ""]
    );
}

// startup.allium: ASignalledBoardRunsItsExit — a pinned agent beside the
// board keeps the window named TUI, so the next launch returns it home.
#[tokio::test]
async fn a_signalled_board_with_a_pinned_agent_keeps_the_tui_name() {
    let mock = MockProcessRunner::new(vec![
        MockProcessRunner::ok(), // unbind j
        MockProcessRunner::ok(), // unbind C-t
        MockProcessRunner::ok_with_stdout(b"%7\t\t\n%9\ttask-42\t/work/42\n"),
    ]);
    tear_down_tmux_on_termination(&wired(Some("my-shell")), &mock);
    let calls = mock.recorded_calls();
    assert_eq!(calls.len(), 3, "no rename: {calls:?}");
    assert_eq!(calls[2].1[0], "list-panes");
}

// startup.allium: ASignalledBoardRunsItsExit — a window whose panes cannot be
// listed keeps the name TUI but loses the board's mark, with a warning, so the
// next launch does not close it.
#[tokio::test]
async fn a_signalled_board_whose_panes_cannot_be_listed_keeps_the_name_and_drops_the_mark() {
    let mock = MockProcessRunner::new(vec![
        MockProcessRunner::ok(),
        MockProcessRunner::ok(),
        MockProcessRunner::fail("timed out"),
        MockProcessRunner::ok_with_stdout(b"%3\n%7\n"), // list-panes -a: still there
        MockProcessRunner::ok(),                        // set-option -wu: the board's mark
    ]);
    let wired = wired(Some("my-shell"));
    let log = crate::test_log::logged_during(|| async {
        tear_down_tmux_on_termination(&wired, &mock);
    })
    .await;
    let calls = mock.recorded_calls();
    assert_eq!(calls.len(), 5, "no rename: {calls:?}");
    assert_eq!(
        calls[4].1,
        vec!["set-option", "-w", "-u", "-t", "%7", "@dispatch_board"]
    );
    assert!(
        log.contains("WARN") && log.contains("could not be listed"),
        "{log}"
    );
}

const LEAVE_ALTERNATE_SCREEN: &str = "\x1b[?1049l";
const STOP_FOCUS_REPORTING: &str = "\x1b[?1004l";
const SHOW_CURSOR: &str = "\x1b[?25h";

// startup.allium: ASignalledBoardRunsItsExit — a signalled board hands a
// terminal it took over back to the shell in its pane.
#[test]
fn a_signalled_board_hands_back_the_terminal_it_took() {
    let slot = TerminalSlot::default();
    let taken = take_terminal(&slot, || Ok(()));
    assert!(matches!(taken, Ok(Some(()))));
    let out = release_terminal_on_termination(&slot, Vec::new);
    let written = String::from_utf8_lossy(&out);
    for sequence in [LEAVE_ALTERNATE_SCREEN, STOP_FOCUS_REPORTING, SHOW_CURSOR] {
        assert!(
            written.contains(sequence),
            "{sequence:?} missing from {written:?}"
        );
    }
}

#[test]
fn a_board_signalled_before_taking_the_terminal_leaves_it_alone() {
    let slot = TerminalSlot::default();
    let out = release_terminal_on_termination(&slot, Vec::new);
    assert!(out.is_empty(), "wrote {:?}", String::from_utf8_lossy(&out));
}

#[test]
fn a_board_signalled_before_taking_the_terminal_never_takes_it() {
    let slot = TerminalSlot::default();
    release_terminal_on_termination(&slot, Vec::new);
    let mut entered = false;
    let taken = take_terminal(&slot, || {
        entered = true;
        Ok(())
    });
    assert!(matches!(taken, Ok(None)));
    assert!(!entered);
}

// startup.allium: ADeadTerminalDoesNotStopTheExit — the hand-back swallows a
// write to a terminal that is gone.
#[test]
fn a_dead_terminal_does_not_stop_the_hand_back() {
    struct Gone;
    impl std::io::Write for Gone {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::from_raw_os_error(5))
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Err(std::io::Error::from_raw_os_error(5))
        }
    }
    let slot = TerminalSlot::default();
    assert!(matches!(take_terminal(&slot, || Ok(())), Ok(Some(()))));
    release_terminal_on_termination(&slot, || Gone);
    assert!(matches!(take_terminal(&slot, || Ok(())), Ok(None)));
}

// The signalled exit and the board both lock the slot before they touch
// stdout, so neither can hold stdout while waiting for the other.
#[test]
fn the_slot_is_held_while_the_terminal_is_written() {
    let slot = TerminalSlot::default();
    let taken = take_terminal(&slot, || {
        assert!(slot.try_lock().is_err());
        Ok(())
    });
    assert!(matches!(taken, Ok(Some(()))));
    release_terminal_on_termination(&slot, || {
        assert!(slot.try_lock().is_err());
        Vec::new()
    });
}

#[tokio::test]
async fn a_board_signalled_before_binding_unbinds_nothing() {
    let mock = MockProcessRunner::new(vec![]);
    tear_down_tmux_on_termination(&TmuxWiredSlot::default(), &mock);
    assert!(mock.recorded_calls().is_empty());
}

/// The board's own tmux wiring, as `run_tui` makes it.
fn wire_for_test(
    claim: &OnceLock<ExitCause>,
    wired: &TmuxWiredSlot,
    mock: &MockProcessRunner,
) -> Option<TmuxWiring> {
    wire_tmux_unless_exiting(claim, wired, || {
        wire_tmux_for_tui(
            "http://127.0.0.1:3000",
            7777,
            Path::new("/data"),
            &PrefixKeys::default(),
            Some(test_pane_id("%7")),
            mock,
        )
    })
}

// startup.allium: ASignalledBoardRunsItsExit — a board that could not tell
// where its window is renamed nothing, so its teardown names nothing either.
#[tokio::test]
async fn a_board_whose_window_probe_failed_leaves_the_window_name_alone_on_exit() {
    let mut replies = vec![MockProcessRunner::fail("no current target")];
    replies.extend((0..20).map(|_| MockProcessRunner::ok()));
    let mock = MockProcessRunner::new(replies);
    let wiring = wire_tmux_for_tui(
        "http://127.0.0.1:3000",
        7777,
        Path::new("/data"),
        &PrefixKeys::default(),
        Some(test_pane_id("%7")),
        &mock,
    );
    let wired_calls = mock.recorded_calls().len();
    wiring.teardown.run(&mock);
    let teardown_calls: Vec<_> = mock.recorded_calls().split_off(wired_calls);
    assert!(
        teardown_calls.iter().all(|(_, args)| !args
            .iter()
            .any(|a| a == "automatic-rename" || a == "rename-window")),
        "{teardown_calls:?}"
    );
}

// startup.allium: OneExitPerBoard — a signal caught while the board starts
// keeps it from binding keys or renaming its window.
#[tokio::test]
async fn a_board_signalled_before_wiring_makes_no_tmux_call() {
    let mock = MockProcessRunner::new(vec![]);
    let claim = OnceLock::new();
    assert!(claim_exit(&claim, ExitCause::Signalled));
    let wired = TmuxWiredSlot::default();
    assert!(wire_for_test(&claim, &wired, &mock).is_none());
    assert!(mock.recorded_calls().is_empty());
    assert!(wired.lock_unpoisoned().is_none());
}

#[tokio::test]
async fn a_board_not_yet_exiting_wires_tmux_and_stores_its_teardown() {
    let mock = MockProcessRunner::new(vec![
        MockProcessRunner::fail("no server running"), // display-message
        MockProcessRunner::ok(),                      // list-keys
        MockProcessRunner::ok(),                      // bind_key (space)
        MockProcessRunner::ok(),                      // bind_key (agent-tree toggle)
    ])
    .with_queued_window_lookup();
    let claim = OnceLock::new();
    let wired = TmuxWiredSlot::default();
    assert!(wire_for_test(&claim, &wired, &mock).is_some());
    assert!(!mock.recorded_calls().is_empty());
    assert!(wired.lock_unpoisoned().is_some());
}

// startup.allium: OneExitPerBoard — a signal caught while the board wires
// tmux waits for the wiring and then undoes it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_signal_caught_mid_wiring_tears_down_the_finished_wiring() {
    let mock: Arc<MockProcessRunner> = Arc::new(MockProcessRunner::new(vec![
        MockProcessRunner::ok(),
        MockProcessRunner::ok(),
        MockProcessRunner::ok_with_stdout(b"%7\t\t\n"), // list-panes: nothing pinned
        MockProcessRunner::ok(),                        // set-option -wu: the board's mark
        MockProcessRunner::ok(),                        // set-option -w: automatic-rename
    ]));
    let claim = Arc::new(OnceLock::new());
    let exit = signalled_exit_for(TmuxWiredSlot::default(), mock.clone());
    let slot = exit.tmux.clone();
    let signal = {
        let mut wiring = slot.lock_unpoisoned();
        let signal = tokio::spawn({
            let claim = claim.clone();
            async move { signalled_exit(&claim, exit).await }
        });
        *wiring = Some(teardown_from(None));
        signal
    };
    assert!(signal.await.unwrap());
    assert_eq!(
        mock.recorded_calls().len(),
        5,
        "the keys were unbound, the mark cleared and the name handed to tmux"
    );
}

// startup.allium: OneExitPerBoard — a signal caught while a quit runs
// stands down: no second teardown, and the quit keeps its cause.
#[tokio::test]
async fn a_signal_during_a_quit_stands_down() {
    let mock: Arc<MockProcessRunner> = Arc::new(MockProcessRunner::new(vec![]));
    let claim = OnceLock::new();
    assert!(claim_exit(&claim, ExitCause::Quit));
    let ran = signalled_exit(
        &claim,
        signalled_exit_for(wired(Some("my-shell")), mock.clone()),
    )
    .await;
    assert!(!ran);
    assert!(mock.recorded_calls().is_empty());
    assert_eq!(claim.get(), Some(&ExitCause::Quit));
}

// startup.allium: OneExitPerBoard — the signal that starts first owns the
// exit: it runs the teardown, and a quit after it loses the claim.
#[tokio::test]
async fn a_signal_first_owns_the_exit() {
    let mock: Arc<MockProcessRunner> = Arc::new(MockProcessRunner::new(vec![
        MockProcessRunner::ok(),
        MockProcessRunner::ok(),
        MockProcessRunner::ok_with_stdout(b"%7\t\t\n"), // list-panes: nothing pinned
        MockProcessRunner::ok(),                        // set-option -wu: the board's mark
        MockProcessRunner::ok(),                        // set-option -w: automatic-rename
    ]));
    let claim = OnceLock::new();
    let ran = signalled_exit(&claim, signalled_exit_for(wired(None), mock.clone())).await;
    assert!(ran);
    assert_eq!(
        mock.recorded_calls().len(),
        5,
        "the keys were unbound, the mark cleared and the name handed to tmux"
    );
    assert!(!claim_exit(&claim, ExitCause::Quit));
    assert_eq!(claim.get(), Some(&ExitCause::Signalled));
}

const NO_SERVER: &str = "no server running on /tmp/tmux-1000/default";

// observability.allium: AlreadyDoneTeardownIsNotAFailure — a tmux server that
// is gone took the board's key bindings and window name with it.
#[tokio::test]
async fn teardown_after_the_tmux_server_is_gone_does_not_warn() {
    let mock = MockProcessRunner::new(vec![
        MockProcessRunner::fail(NO_SERVER), // unbind_key (space)
        MockProcessRunner::fail(NO_SERVER), // unbind_key (agent-tree toggle)
        MockProcessRunner::fail(NO_SERVER), // rename_window: duplicate check
        MockProcessRunner::fail(NO_SERVER), // rename_window
    ]);
    let log = crate::test_log::logged_during(|| async {
        teardown_tmux_for_tui(
            "work",
            Some(&test_pane_id("%7")),
            Some(&test_tmux_window("my-shell")),
            &all_bound(&PrefixKeys::default()),
            &mock,
        );
    })
    .await;
    assert!(!log.contains("WARN"), "{log}");
    assert!(log.contains("DEBUG"), "the skip is still noted: {log}");
}

// observability.allium: TeardownFailureIsWarned — with the server still there,
// a refused unbind or rename is a real failure.
#[tokio::test]
async fn teardown_refused_by_a_live_tmux_server_warns() {
    let mock = MockProcessRunner::new(vec![
        MockProcessRunner::fail("unknown key: Space"), // unbind_key (space)
        MockProcessRunner::ok_with_stdout(b"%7\t\t\n"), // list-panes: nothing pinned
        MockProcessRunner::ok(),                       // set-option -wu: the board's mark
        MockProcessRunner::ok(),                       // unbind_key (agent-tree toggle)
        MockProcessRunner::ok(),                       // rename_window: duplicate check
        MockProcessRunner::fail("can't find window: %7"), // rename_window
        MockProcessRunner::ok_with_stdout(b"%3\n%7\n"), // list-panes: still there
        MockProcessRunner::ok(),                       // set-option -w: automatic-rename
    ]);
    let log = crate::test_log::logged_during(|| async {
        teardown_tmux_for_tui(
            "work",
            Some(&test_pane_id("%7")),
            Some(&test_tmux_window("my-shell")),
            &all_bound(&PrefixKeys::default()),
            &mock,
        );
    })
    .await;
    assert!(
        log.contains("WARN") && log.contains("could not unbind a prefix key: Space"),
        "{log}"
    );
    assert!(
        log.contains("could not restore this window's name: my-shell"),
        "{log}"
    );
}

// observability.allium: AlreadyDoneTeardownIsNotAFailure — the board's own
// pane is no longer listed, so there is no pane to rename the window through.
#[tokio::test]
async fn teardown_after_the_boards_pane_is_gone_does_not_warn() {
    let mock = MockProcessRunner::new(vec![
        MockProcessRunner::ok(),                         // unbind_key (space)
        MockProcessRunner::ok_with_stdout(b"%7\t\t\n"),  // list-panes: nothing pinned
        MockProcessRunner::ok(),                         // set-option -wu: the board's mark
        MockProcessRunner::ok(),                         // unbind_key (agent-tree toggle)
        MockProcessRunner::ok(),                         // rename_window: duplicate check
        MockProcessRunner::fail("can't find pane: %7"),  // rename_window
        MockProcessRunner::ok_with_stdout(b"%3\n%70\n"), // list-panes: %7 absent
    ]);
    let log = crate::test_log::logged_during(|| async {
        teardown_tmux_for_tui(
            "work",
            Some(&test_pane_id("%7")),
            Some(&test_tmux_window("my-shell")),
            &all_bound(&PrefixKeys::default()),
            &mock,
        );
    })
    .await;
    assert!(!log.contains("WARN"), "{log}");
    assert!(log.contains("DEBUG"), "the skip is still noted: {log}");
}

// observability.allium: AlreadyDoneTeardownIsNotAFailure — a pane listing that
// fails says nothing about the pane, so the rename's failure still warns.
#[tokio::test]
async fn teardown_whose_pane_listing_fails_still_warns() {
    let mock = MockProcessRunner::new(vec![
        MockProcessRunner::ok(),                        // unbind_key (space)
        MockProcessRunner::ok_with_stdout(b"%7\t\t\n"), // list-panes: nothing pinned
        MockProcessRunner::ok(),                        // set-option -wu: the board's mark
        MockProcessRunner::ok(),                        // unbind_key (agent-tree toggle)
        MockProcessRunner::ok(),                        // rename_window: duplicate check
        MockProcessRunner::fail("can't find pane: %7"), // rename_window
        MockProcessRunner::fail("timed out"),           // list-panes
        MockProcessRunner::ok(),                        // set-option -w: automatic-rename
    ]);
    let log = crate::test_log::logged_during(|| async {
        teardown_tmux_for_tui(
            "work",
            Some(&test_pane_id("%7")),
            Some(&test_tmux_window("my-shell")),
            &all_bound(&PrefixKeys::default()),
            &mock,
        );
    })
    .await;
    assert!(
        log.contains("WARN") && log.contains("could not restore this window's name: my-shell"),
        "{log}"
    );
}

// observability.allium: AlreadyDoneTeardownIsNotAFailure — the board's pane
// went with its window, so its window's panes cannot be listed and there is
// no mark left to clear.
#[tokio::test]
async fn teardown_after_the_boards_window_closed_does_not_warn() {
    let mock = MockProcessRunner::new(vec![
        MockProcessRunner::ok(),                               // unbind_key (space)
        MockProcessRunner::ok(),                               // unbind_key (agent-tree toggle)
        MockProcessRunner::fail("can't find pane: %7"),        // list-panes: the window's panes
        MockProcessRunner::ok_with_stdout(b"%3\n"),            // list-panes -a: %7 absent
        MockProcessRunner::ok_with_stdout(b"1 %3 my-shell\n"), // list-panes -s: no TUI
    ]);
    let log = crate::test_log::logged_during(|| async {
        teardown_tmux_for_tui(
            "work",
            Some(&test_pane_id("%7")),
            Some(&test_tmux_window("my-shell")),
            &all_bound(&PrefixKeys::default()),
            &mock,
        );
    })
    .await;
    assert!(!log.contains("WARN"), "{log}");
    assert!(log.contains("DEBUG"), "the skip is still noted: {log}");
    let calls = mock.recorded_calls();
    assert!(
        calls
            .iter()
            .all(|(_, args)| args[0] != "set-option" && args[0] != "rename-window"),
        "nothing is asked of a window that is gone: {calls:?}"
    );
}

// observability.allium: AlreadyDoneTeardownIsNotAFailure — the board's pane
// went between listing its window and clearing the mark.
#[tokio::test]
async fn teardown_whose_mark_clear_finds_the_pane_gone_does_not_warn() {
    let mock = MockProcessRunner::new(vec![
        MockProcessRunner::ok(),                        // unbind_key (space)
        MockProcessRunner::ok(),                        // unbind_key (agent-tree toggle)
        MockProcessRunner::ok_with_stdout(b"%7\t\t\n"), // list-panes: nothing pinned
        MockProcessRunner::fail("no such window: %7"),  // set-option -wu: the board's mark
        MockProcessRunner::ok_with_stdout(b"%3\n"),     // list-panes -a: %7 absent
        MockProcessRunner::ok_with_stdout(b""),         // list-panes -s: no TUI
    ]);
    let log = crate::test_log::logged_during(|| async {
        teardown_tmux_for_tui(
            "work",
            Some(&test_pane_id("%7")),
            Some(&test_tmux_window("my-shell")),
            &all_bound(&PrefixKeys::default()),
            &mock,
        );
    })
    .await;
    assert!(!log.contains("WARN"), "{log}");
    let calls = mock.recorded_calls();
    assert_eq!(calls.len(), 6, "no rename after the pane went: {calls:?}");
}

// observability.allium: BoardPaneGoneWithItsWindowLeftWarns — the board's
// pane closed alone, and a window named TUI that may keep the mark is left.
#[tokio::test]
async fn teardown_with_its_pane_gone_but_a_tui_window_left_warns() {
    let mock = MockProcessRunner::new(vec![
        MockProcessRunner::ok(),                          // unbind_key (space)
        MockProcessRunner::ok(),                          // unbind_key (agent-tree toggle)
        MockProcessRunner::fail("can't find pane: %7"),   // list-panes: the window's panes
        MockProcessRunner::ok_with_stdout(b"%3\n"),       // list-panes -a: %7 absent
        MockProcessRunner::ok_with_stdout(b"1 %3 TUI\n"), // list-panes -s: TUI is there
    ]);
    let log = crate::test_log::logged_during(|| async {
        teardown_tmux_for_tui(
            "work",
            Some(&test_pane_id("%7")),
            Some(&test_tmux_window("my-shell")),
            &all_bound(&PrefixKeys::default()),
            &mock,
        );
    })
    .await;
    assert!(
        log.contains("WARN") && log.contains("may keep the board's mark"),
        "{log}"
    );
    assert_eq!(
        mock.recorded_calls().len(),
        5,
        "no set-option on a pane that is gone"
    );
}

// observability.allium: AlreadyDoneTeardownIsNotAFailure — a pane listing
// that fails says nothing about the pane, so the mark is still cleared and the
// failed window listing still warns.
#[tokio::test]
async fn teardown_whose_pane_check_fails_still_clears_the_mark_and_warns() {
    let mock = MockProcessRunner::new(vec![
        MockProcessRunner::ok(),                        // unbind_key (space)
        MockProcessRunner::ok(),                        // unbind_key (agent-tree toggle)
        MockProcessRunner::fail("can't find pane: %7"), // list-panes: the window's panes
        MockProcessRunner::fail("timed out"),           // list-panes -a
        MockProcessRunner::ok(),                        // set-option -wu: the board's mark
    ]);
    let log = crate::test_log::logged_during(|| async {
        teardown_tmux_for_tui(
            "work",
            Some(&test_pane_id("%7")),
            Some(&test_tmux_window("my-shell")),
            &all_bound(&PrefixKeys::default()),
            &mock,
        );
    })
    .await;
    let calls = mock.recorded_calls();
    assert_eq!(
        calls[4].1,
        vec!["set-option", "-w", "-u", "-t", "%7", "@dispatch_board"]
    );
    assert!(
        log.contains("WARN") && log.contains("could not be listed"),
        "{log}"
    );
}

#[tokio::test]
async fn a_signalled_board_after_the_tmux_server_is_gone_does_not_warn() {
    let mock = MockProcessRunner::new(vec![
        MockProcessRunner::fail(NO_SERVER),
        MockProcessRunner::fail(NO_SERVER),
        MockProcessRunner::fail(NO_SERVER), // list-panes
    ]);
    let wired = wired(None);
    let log = crate::test_log::logged_during(|| async {
        tear_down_tmux_on_termination(&wired, &mock);
    })
    .await;
    assert!(!log.contains("WARN"), "{log}");
}

// startup.allium: config.board_window_marker — a window created for the board
// stays the board's, so a shell split into it does not stop the next launch.
#[tokio::test]
async fn a_window_created_for_the_board_keeps_its_name_and_mark() {
    let mock = MockProcessRunner::new(vec![
        MockProcessRunner::ok(), // unbind_key (space)
        MockProcessRunner::ok(), // unbind_key (agent-tree toggle)
    ]);
    teardown_tmux_for_tui(
        "work",
        Some(&test_pane_id("%7")),
        Some(&TUI_WINDOW_NAME),
        &all_bound(&moved_keys()),
        &mock,
    );
    let calls = mock.recorded_calls();
    assert_eq!(calls.len(), 2, "no rename and no mark change: {calls:?}");
}

// startup.allium: ASignalledBoardRunsItsExit — a window whose name cannot be
// put back does not stay TUI without the mark.
#[tokio::test]
async fn teardown_tmux_for_tui_hands_the_name_to_tmux_when_no_original_name() {
    let mock = MockProcessRunner::new(vec![
        MockProcessRunner::ok(),                        // unbind_key (space)
        MockProcessRunner::ok(),                        // unbind_key (agent-tree toggle)
        MockProcessRunner::ok_with_stdout(b"%7\t\t\n"), // list-panes: nothing pinned
        MockProcessRunner::ok(),                        // set-option -wu: the board's mark
        MockProcessRunner::ok(),                        // set-option -w: automatic-rename
    ]);
    teardown_tmux_for_tui(
        "work",
        Some(&test_pane_id("%7")),
        None,
        &all_bound(&moved_keys()),
        &mock,
    );
    let calls = mock.recorded_calls();
    assert_eq!(calls.len(), 5, "{calls:?}");
    assert_eq!(calls[0].1, vec!["unbind-key", "j"]);
    assert_eq!(calls[1].1, vec!["unbind-key", "C-t"]);
    assert_eq!(
        calls[3].1,
        vec!["set-option", "-w", "-u", "-t", "%7", "@dispatch_board"]
    );
    assert_eq!(
        calls[4].1,
        vec!["set-option", "-w", "-t", "%7", "automatic-rename", "on"]
    );
}

#[tokio::test]
async fn teardown_tmux_for_tui_hands_the_name_to_tmux_when_the_restore_fails() {
    let mock = MockProcessRunner::new(vec![
        MockProcessRunner::ok(),                        // unbind_key (space)
        MockProcessRunner::ok(),                        // unbind_key (agent-tree toggle)
        MockProcessRunner::ok_with_stdout(b"%7\t\t\n"), // list-panes: nothing pinned
        MockProcessRunner::ok(),                        // set-option -wu: the board's mark
        MockProcessRunner::ok(),                        // rename_window: has_window("my-shell")
        MockProcessRunner::fail("rename refused"),      // rename_window
        MockProcessRunner::ok_with_stdout(b"%7\n"),     // pane_exists: still there
        MockProcessRunner::ok(),                        // set-option -w: automatic-rename
    ])
    .with_windows(&[TUI_WINDOW_NAME.as_str()]);
    teardown_tmux_for_tui(
        "work",
        Some(&test_pane_id("%7")),
        Some(&test_tmux_window("my-shell")),
        &all_bound(&PrefixKeys::default()),
        &mock,
    );
    let calls = mock.recorded_calls();
    assert_eq!(
        calls.last().map(|c| c.1.clone()),
        Some(
            ["set-option", "-w", "-t", "%7", "automatic-rename", "on"]
                .map(String::from)
                .to_vec()
        ),
        "{calls:?}"
    );
}

#[tokio::test]
async fn teardown_tmux_for_tui_without_own_pane_leaves_the_name_alone() {
    let mock = MockProcessRunner::new(vec![
        MockProcessRunner::ok(), // unbind_key (space)
        MockProcessRunner::ok(), // unbind_key (agent-tree toggle)
    ]);
    teardown_tmux_for_tui(
        "work",
        None,
        Some(&test_tmux_window("my-shell")),
        &all_bound(&PrefixKeys::default()),
        &mock,
    );
    assert_eq!(mock.recorded_calls().len(), 2, "no pane, no rename");
}

/// Both of `keys`, as tmux accepted them.
fn all_bound(keys: &PrefixKeys) -> BoundPrefixKeys {
    BoundPrefixKeys {
        jump_back: Some(keys.jump_back.clone()),
        agent_tree_toggle: Some(keys.agent_tree_toggle.clone()),
    }
}

/// Prefix keys an override file moved off both defaults.
fn moved_keys() -> PrefixKeys {
    PrefixKeys {
        jump_back: "j".to_string(),
        agent_tree_toggle: "C-t".to_string(),
    }
}

// keybindings.allium: TmuxKeysComeFromTheTable, NoStalePrefixKeySurvivesAStart.
#[tokio::test]
async fn setup_tmux_for_tui_moves_a_stale_binding_to_the_tables_key() {
    let listing = format!(
        "bind-key    -T prefix x       {}\n\
         bind-key    -T prefix y       {AGENT_TREE_TOGGLE_COMMAND}\n\
         bind-key    -T prefix z       select-window -t =other\n",
        jump_back_command()
    );
    let mock = MockProcessRunner::new(vec![
        MockProcessRunner::ok_with_stdout(listing.as_bytes()), // list-keys
        MockProcessRunner::ok(),                               // unbind x
        MockProcessRunner::ok(),                               // unbind y
        MockProcessRunner::ok(),                               // bind j
        MockProcessRunner::ok(),                               // bind C-t
    ])
    .with_queued_window_lookup();
    setup_tmux_for_tui("work", None, &moved_keys(), &mock);
    let calls: Vec<Vec<String>> = mock.recorded_calls().into_iter().map(|c| c.1).collect();
    assert_eq!(
        calls,
        vec![
            vec!["list-keys", "-T", "prefix"],
            vec!["unbind-key", "x"],
            vec!["unbind-key", "y"],
            vec!["bind-key", "j", &jump_back_command()],
            vec!["bind-key", "C-t", AGENT_TREE_TOGGLE_COMMAND],
        ]
    );
}

#[tokio::test]
async fn a_key_tmux_refuses_falls_back_to_its_default() {
    let mock = MockProcessRunner::new(vec![
        MockProcessRunner::ok(),                   // list-keys
        MockProcessRunner::fail("unknown key: j"), // bind j
        MockProcessRunner::ok(),                   // bind Space
        MockProcessRunner::ok(),                   // bind C-t
    ])
    .with_queued_window_lookup();
    let (bound, errors) = setup_tmux_for_tui("work", None, &moved_keys(), &mock);
    assert_eq!(
        bound,
        BoundPrefixKeys {
            jump_back: Some(JUMP_BACK_KEY.to_string()),
            agent_tree_toggle: Some("C-t".to_string()),
        }
    );
    let error = errors.join(" ");
    assert!(error.contains("\"j\""), "{error}");
    assert!(error.contains("bound instead"), "{error}");
    let calls = mock.recorded_calls();
    assert_eq!(calls[2].1, vec!["bind-key", "Space", &jump_back_command()]);
}

// keybindings.allium: TmuxGlobalRowsTrackTheirBindings, from the file the
// board loads to the tmux calls it makes on start and on quit.
#[tokio::test]
async fn the_keys_an_override_file_names_are_bound_and_then_unbound() {
    let load = crate::keybindings::loaded_table(
        crate::keybindings::KeyTableReader::Board,
        r#"[{"namespace": "tmux.global", "action": "jump_to_dispatch", "keys": ["Prefix+j"]},
            {"namespace": "tmux.global", "action": "toggle_agent_tree", "keys": ["Prefix+Ctrl+T"]}]"#,
    );
    let start = MockProcessRunner::new((0..3).map(|_| MockProcessRunner::ok()).collect())
        .with_queued_window_lookup();
    let (keys, problems) = PrefixKeys::from_table(load.table);
    assert_eq!(problems, Vec::<String>::new());
    let (bound, errors) = setup_tmux_for_tui("work", None, &keys, &start);
    assert_eq!(errors, Vec::<String>::new());
    let binds: Vec<Vec<String>> = start
        .recorded_calls()
        .into_iter()
        .skip(1)
        .map(|c| c.1)
        .collect();
    assert_eq!(
        binds,
        vec![
            vec!["bind-key", "j", &jump_back_command()],
            vec!["bind-key", "C-t", AGENT_TREE_TOGGLE_COMMAND],
        ]
    );
    let quit = MockProcessRunner::new((0..2).map(|_| MockProcessRunner::ok()).collect());
    teardown_tmux_for_tui("work", None, None, &bound, &quit);
    let unbinds: Vec<Vec<String>> = quit.recorded_calls().into_iter().map(|c| c.1).collect();
    assert_eq!(
        unbinds,
        vec![vec!["unbind-key", "j"], vec!["unbind-key", "C-t"]]
    );
}

#[tokio::test]
async fn a_failed_listing_still_binds_the_keys() {
    let mock = MockProcessRunner::new(vec![
        MockProcessRunner::fail("no server"), // list-keys
        MockProcessRunner::ok(),              // bind j
        MockProcessRunner::ok(),              // bind C-t
    ])
    .with_queued_window_lookup();
    let (_, errors) = setup_tmux_for_tui("work", None, &moved_keys(), &mock);
    let calls = mock.recorded_calls();
    assert_eq!(calls.len(), 3);
    assert_eq!(calls[1].1, vec!["bind-key", "j", &jump_back_command()]);
    let error = errors.join(" ");
    assert!(error.contains("no server"), "the board is told: {error}");
}

// keybindings.allium: TmuxKeysComeFromTheTable, TheBoardUnbindsWhatItBound —
// a row whose key and default tmux both refuse has nothing bound, and quitting
// unbinds nothing for it.
#[tokio::test]
async fn a_refused_default_binds_nothing_and_the_quit_leaves_it_alone() {
    let mock = MockProcessRunner::new(vec![
        MockProcessRunner::ok(),                   // list-keys
        MockProcessRunner::fail("unknown key: j"), // bind j
        MockProcessRunner::fail("server exited"),  // bind Space
        MockProcessRunner::ok(),                   // bind C-t
    ])
    .with_queued_window_lookup();
    let (bound, errors) = setup_tmux_for_tui("work", None, &moved_keys(), &mock);
    assert_eq!(
        bound,
        BoundPrefixKeys {
            jump_back: None,
            agent_tree_toggle: Some("C-t".to_string()),
        }
    );
    let error = errors.join(" ");
    assert!(error.contains("\"j\""), "{error}");
    assert!(error.contains("nothing is bound"), "{error}");
    assert!(!error.contains("bound instead"), "{error}");

    let quit = MockProcessRunner::new(vec![MockProcessRunner::ok()]);
    teardown_tmux_for_tui("work", None, None, &bound, &quit);
    let unbinds: Vec<Vec<String>> = quit.recorded_calls().into_iter().map(|c| c.1).collect();
    assert_eq!(unbinds, vec![vec!["unbind-key", "C-t"]]);
}

#[tokio::test]
async fn a_refused_default_key_is_reported() {
    let mock = MockProcessRunner::new(vec![
        MockProcessRunner::ok(),                  // list-keys
        MockProcessRunner::fail("server exited"), // bind Space
        MockProcessRunner::ok(),                  // bind e
    ])
    .with_queued_window_lookup();
    let (bound, errors) = setup_tmux_for_tui("work", None, &PrefixKeys::default(), &mock);
    assert_eq!(bound.jump_back, None);
    let error = errors.join(" ");
    assert!(error.contains("\"Space\""), "{error}");
    assert!(error.contains("nothing is bound"), "{error}");
}

// keybindings.allium: NoStalePrefixKeySurvivesAStart.
#[tokio::test]
async fn a_stale_key_that_will_not_unbind_is_reported() {
    let listing = format!("bind-key    -T prefix x       {}\n", jump_back_command());
    let mock = MockProcessRunner::new(vec![
        MockProcessRunner::ok_with_stdout(listing.as_bytes()), // list-keys
        MockProcessRunner::fail("server exited"),              // unbind x
        MockProcessRunner::ok(),                               // bind j
        MockProcessRunner::ok(),                               // bind C-t
    ])
    .with_queued_window_lookup();
    let (_, errors) = setup_tmux_for_tui("work", None, &moved_keys(), &mock);
    let error = errors.join(" ");
    assert!(error.contains("\"x\""), "{error}");
}

// split-pane.allium: JumpBackToTuiWindow — the name the next launch retires
// the board by.
#[tokio::test]
async fn a_failed_rename_of_the_board_window_is_reported() {
    let mock = MockProcessRunner::new(vec![
        MockProcessRunner::ok_with_stdout(b""), // rename: list-panes -s
        MockProcessRunner::fail("server exited"), // rename-window
        MockProcessRunner::ok(),                // list-keys
        MockProcessRunner::ok(),                // bind Space
        MockProcessRunner::ok(),                // bind e
    ])
    .with_queued_window_lookup();
    let (_, errors) = setup_tmux_for_tui(
        "work",
        Some(&test_pane_id("%3")),
        &PrefixKeys::default(),
        &mock,
    );
    let error = errors.join(" ");
    assert!(error.contains(TUI_WINDOW_NAME.as_str()), "{error}");
    assert!(error.contains("server exited"), "{error}");
}

/// One in-memory store, shared by every service the fixture builds.
///
/// Returns the concrete `Arc<Store>` rather than `Arc<dyn store::TaskStore>` so
/// `make_runtime` can derive every trait object it needs from the *same*
/// handle; giving one service its own database hides every cross-entity
/// behaviour between them.
pub(super) async fn test_db() -> Arc<Store> {
    Arc::new(Store::open_in_memory().unwrap())
}

/// The named store every bootstrap test launches against.
pub(super) const TEST_STORE: &str = "http://store.test";

/// The inputs a bootstrap test starts from: an OS-chosen MCP port, the named
/// [`TEST_STORE`] wired by `build_store`, and no store switch accepted. A test
/// that needs another value overrides that field with `..`.
pub(super) fn bootstrap_inputs<'a>(
    data_dir: &'a Path,
    paths: &'a StartupPaths,
    build_store: fn(&Path) -> StoreParts,
) -> BootstrapInputs<'a> {
    BootstrapInputs {
        data_dir,
        port: 0,
        paths,
        target: StoreTarget::Named(TEST_STORE.into()),
        build_store,
        accept_store_switch: false,
    }
}

/// Persist `cmd` as `epic_id`'s feed command.
///
/// The manual trigger reads the command (and feed_role, and group_by_repo) from
/// the epic itself rather than from its caller, so a test that only hands a
/// command string to `exec_trigger_epic_feed` exercises nothing — the cycle
/// fails with "epic has no feed command". That mirrors production, where the
/// "r" key is only live for an epic whose feed_command is set.
/// Assert `msg` is a feed failure that reached the failure it is testing for,
/// rather than tripping over the epic's own configuration first.
///
/// Deliberately stricter than `matches!(.., Failed { .. })`. The cycle has six
/// failure buckets (feeds.allium: FeedCommandFailure) and two of them are
/// config ones — "epic no longer exists", "epic has no feed command" — which a
/// test that forgets `set_feed_command` hits instead of the bucket it is named
/// after. A bare Failed match cannot tell the difference, and three of these
/// tests silently went vacuous exactly that way.
///
/// `needle` is `None` where the failure legitimately carries no text: a bare
/// `exit 1` writes nothing to stderr, so its error string is empty.
fn assert_feed_failed_because(msg: &Message, needle: Option<&str>, what: &str) {
    let Message::Feed(crate::tui::messages::FeedMessage::Failed { error, .. }) = msg else {
        panic!("{what} should produce FeedMessage::Failed, got: {msg:?}");
    };
    for config_bucket in ["no feed command", "no longer exists"] {
        assert!(
            !error.contains(config_bucket),
            "{what} failed for a CONFIG reason ({error:?}) -- the test never got \
             as far as {what}. Is set_feed_command missing?"
        );
    }
    if let Some(needle) = needle {
        assert!(
            error.contains(needle),
            "{what} must fail with an error mentioning {needle:?}, got: {error:?}"
        );
    }
}

pub(super) async fn set_feed_command(db: &Arc<Store>, epic_id: crate::models::EpicId, cmd: &str) {
    db.patch_epic(
        epic_id,
        &crate::store::EpicPatch::new().feed_command(Some(cmd)),
    )
    .await
    .expect("failed to set feed command");
}

/// Give `task` a current agent the way production does: by claiming a
/// dispatch (`StartAgentOnFreshLaunch`). Returns the agent's name.
///
/// The task must be in backlog. The request is left open; a test that serves it
/// does so itself.
pub(super) async fn give_current_agent(rt: &TuiRuntime, task: crate::models::TaskId) -> String {
    rt.task_svc
        .request_dispatch(
            task,
            crate::models::DispatchOrigin::Mcp,
            None,
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
    rt.database
        .current_agent(task)
        .await
        .expect("the claim starts the task's agent")
        .name
}

pub(super) async fn make_runtime(
    db: Arc<Store>,
    tx: mpsc::UnboundedSender<Message>,
    runner: Arc<dyn ProcessRunner>,
) -> TuiRuntime {
    let (feed_tx, _) = mpsc::unbounded_channel();
    let store: Arc<dyn store::TaskStore> = db.clone();
    let board_reads: Arc<dyn crate::store::BoardReads> = db.clone();
    let feed_board_reads = board_reads.clone();
    let feed_runner =
        crate::feed::FeedRunner::new(store.clone(), feed_tx, runner.clone(), feed_board_reads);
    let feed_invalidate_tx = Some(feed_runner.epic_invalidate_tx());
    // Taken from THIS runner, so a runtime built here serialises against its
    // own feed poller exactly as production does. A fresh FeedSyncGuard would
    // compile and silently serialise nothing.
    let feed_sync_guard = feed_runner.sync_guard();
    TuiRuntime {
        task_svc: Arc::new(crate::service::TaskService::new(
            store.clone(),
            runner.clone(),
            Some("/nonexistent-test-home".to_string()),
        )),
        epic_svc: Arc::new(crate::service::EpicService::new(store.clone())),
        work_package_svc: Arc::new(crate::service::WorkPackageService::new(store.clone())),
        people_svc: Arc::new(crate::service::PeopleService::new(store.clone())),
        feed_runner: Some(feed_runner),
        orchestrator_host: None,
        orchestrator_opener: Default::default(),
        feed_invalidate_tx,
        feed_sync_guard,
        learning_svc: Arc::new(crate::service::MockLearningService),
        feed_db: store.clone(),
        board_reads,
        database: store,
        msg_tx: tx,
        runner,
        editor_session: Arc::new(std::sync::Mutex::new(None)),
        kept_edit: std::sync::Mutex::new(None),
        keep_awake: std::sync::Mutex::new(None),
        last_change_count: Arc::new(std::sync::atomic::AtomicI64::new(-1)),
        budget_snapshot_path: std::path::PathBuf::from("/nonexistent-test-path/rate-limits.json"),
        // Absent by default, so `is_trusted_at` reads "not trusted" and
        // `trust_at` fails to write (no such directory) rather than falling
        // through to the developer's real `$HOME/.claude.json`. A test that
        // needs the "trusted" branch overrides this with a real tempfile.
        claude_json_path: std::path::PathBuf::from("/nonexistent-test-path/.claude.json"),
        home: std::path::PathBuf::from("/nonexistent-test-home"),
        split_restores: std::sync::Mutex::new(Vec::new()),
        self_pane: None,
        background_tasks: std::sync::Mutex::new(Vec::new()),
        dispatch_observer: Arc::new(std::sync::Mutex::new(
            crate::dispatch::DispatchRequestObserver::default(),
        )),
        session_observer: Arc::new(std::sync::Mutex::new(
            crate::dispatch::SessionRequestObserver::default(),
        )),
    }
}

async fn test_runtime() -> (TuiRuntime, App) {
    test_runtime_over(test_db().await).await
}

async fn test_runtime_over(db: Arc<Store>) -> (TuiRuntime, App) {
    let (tx, _rx) = mpsc::unbounded_channel();
    let runner: Arc<dyn ProcessRunner> = Arc::new(MockProcessRunner::new(vec![]));
    let rt = make_runtime(db.clone(), tx, runner).await;
    let tasks = db.list_all().await;
    let app = App::new(tasks);
    (rt, app)
}

/// Helper: create_task + get_task in one step (replaces removed trait method).
async fn create_task_returning(
    db: &dyn store::TaskStore,
    title: &str,
    description: &str,
    repo_path: &str,
    plan: Option<&str>,
    status: models::TaskStatus,
) -> anyhow::Result<models::Task> {
    let id = db
        .create_task(
            CreateTaskRequest {
                description,
                plan,
                status,
                ..CreateTaskRequest::fixture(title, repo_path)
            },
            &crate::models::ChangeActor::Operator,
        )
        .await?;
    db.get_task(id)
        .await
        .unwrap()
        .ok_or_else(|| anyhow::anyhow!("Task {id} vanished after insert"))
}

/// An empty `App` fixture — a board with no tasks. Distinct from
/// `crate::tui::tests::helpers::make_app`, which seeds four fixed tasks; the two
/// are not interchangeable, hence the different name rather than a shared import.
fn empty_app() -> App {
    App::new(vec![])
}

/// Receive the next message or fail the test rather than hang forever.
async fn recv_msg(rx: &mut mpsc::UnboundedReceiver<Message>) -> Message {
    tokio::time::timeout(TEST_TIMEOUT, rx.recv())
        .await
        .expect("a message should arrive well within the timeout")
        .expect("the sender should still be alive")
}

#[tokio::test]
async fn exec_insert_task_adds_to_db_and_app() {
    let (rt, mut app) = test_runtime().await;
    rt.exec_insert_task(
        &mut app,
        tui::TaskDraft {
            title: "Test".into(),
            description: "Desc".into(),
            repo_path: "/repo".into(),
            ..Default::default()
        },
        None,
    )
    .await;
    assert_eq!(app.tasks().len(), 1);
    assert_eq!(app.tasks()[0].title, "Test");
    assert_eq!(rt.database.list_all().await.len(), 1);
}

#[tokio::test]
async fn exec_delete_task_removes_from_db() {
    let (rt, mut app) = test_runtime().await;
    rt.exec_insert_task(
        &mut app,
        tui::TaskDraft {
            title: "Test".into(),
            description: "Desc".into(),
            repo_path: "/repo".into(),
            ..Default::default()
        },
        None,
    )
    .await;
    let id = app.tasks()[0].id;
    rt.db_write()
        .patch_task(
            id,
            &store::TaskPatch::new().status(models::TaskStatus::Done),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
    rt.exec_delete_task(id).await;
    assert!(rt.database.list_all().await.is_empty());
}

#[tokio::test]
async fn exec_persist_task_saves_status_to_db() {
    let (rt, mut app) = test_runtime().await;
    rt.exec_insert_task(
        &mut app,
        tui::TaskDraft {
            title: "Test".into(),
            description: "Desc".into(),
            repo_path: "/repo".into(),
            ..Default::default()
        },
        None,
    )
    .await;
    let mut task = app.tasks()[0].clone();
    task.status = models::TaskStatus::Running;
    task.sub_status = models::SubStatus::Active;
    task.worktree = Some("/repo/.worktrees/1-test".into());
    rt.exec_persist_task(
        &mut app,
        crate::tui::commands::PersistFields::from_task(&task, crate::models::ChangeActor::Operator),
    )
    .await;
    let db_task = rt
        .database
        .get_task(app.tasks()[0].id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(db_task.status, models::TaskStatus::Running);
    assert_eq!(db_task.worktree.as_deref(), Some("/repo/.worktrees/1-test"));
}

#[tokio::test]
async fn exec_persist_task_preserves_sub_status() {
    let (rt, mut app) = test_runtime().await;
    rt.exec_insert_task(
        &mut app,
        tui::TaskDraft {
            title: "PR Task".into(),
            description: "Desc".into(),
            repo_path: "/repo".into(),
            ..Default::default()
        },
        None,
    )
    .await;
    let id = app.tasks()[0].id;
    // Put task in Review+Approved state in DB, then sync to app
    let url = models::TaskUrl::new("https://github.com/org/repo/pull/42", models::UrlType::Pr);
    rt.db_write()
        .patch_task(
            id,
            &store::TaskPatch::new()
                .status(models::TaskStatus::Review)
                .sub_status(models::SubStatus::Approved)
                .url(Some(&url)),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
    rt.exec_refresh_from_db(&mut app).await;
    assert_eq!(app.tasks()[0].sub_status, models::SubStatus::Approved);

    // Persist the in-memory task (simulates handle_pr_review_state saving after PR approval)
    let task = app.tasks()[0].clone();
    rt.exec_persist_task(
        &mut app,
        crate::tui::commands::PersistFields::from_task(&task, crate::models::ChangeActor::Operator),
    )
    .await;

    // sub_status must survive the round-trip to DB
    let db_task = rt.database.get_task(id).await.unwrap().unwrap();
    assert_eq!(db_task.sub_status, models::SubStatus::Approved);
}

/// Insert a task whose store row holds a worktree, host and window, and
/// return its id. The caller then persists a copy of the board's task that
/// lacks them, which is what a stale board copy looks like.
async fn task_with_store_pointers(
    rt: &TuiRuntime,
    app: &mut App,
) -> (models::TaskId, models::TmuxWindow) {
    rt.exec_insert_task(
        app,
        tui::TaskDraft {
            title: "Pointers".into(),
            description: "Desc".into(),
            repo_path: "/repo".into(),
            ..Default::default()
        },
        None,
    )
    .await;
    let id = app.tasks()[0].id;
    let window = models::TmuxWindow::legacy_for_task(id);
    rt.db_write().give_agent(id);
    rt.db_write()
        .patch_task(
            id,
            &store::TaskPatch::new()
                .worktree(Some("/repo/.worktrees/x"))
                .tmux_window(Some(&window)),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
    (id, window)
}

/// tasks.allium: ABoardWriteLeavesThePointersAlone. A board copy that lacks
/// the worktree (a reorder pressed before the provisioned report arrived) must
/// not clear the store's worktree, host or window — the write that clears the
/// worktree also ends the task's agent.
#[tokio::test]
async fn exec_persist_task_from_a_stale_copy_leaves_the_pointers_alone() {
    let (rt, mut app) = test_runtime().await;
    let (id, window) = task_with_store_pointers(&rt, &mut app).await;

    // The board's copy has no pointers: it never saw them.
    let stale = app.tasks()[0].clone();
    assert!(stale.worktree.is_none() && stale.tmux_window.is_none());
    rt.exec_persist_task(
        &mut app,
        crate::tui::commands::PersistFields::from_task(
            &stale,
            crate::models::ChangeActor::Operator,
        ),
    )
    .await;

    let db_task = rt.database.get_task(id).await.unwrap().unwrap();
    assert_eq!(db_task.worktree.as_deref(), Some("/repo/.worktrees/x"));
    assert_eq!(db_task.tmux_window, Some(window));
}

/// RetryFresh is the one flow that releases the worktree: its Persist says so.
#[tokio::test]
async fn exec_persist_task_releasing_clears_worktree_and_window() {
    let (rt, mut app) = test_runtime().await;
    let (id, _) = task_with_store_pointers(&rt, &mut app).await;

    let stale = app.tasks()[0].clone();
    rt.exec_persist_task(
        &mut app,
        crate::tui::commands::PersistFields::from_task(
            &stale,
            crate::models::ChangeActor::Operator,
        )
        .releasing_worktree(),
    )
    .await;

    let db_task = rt.database.get_task(id).await.unwrap().unwrap();
    assert_eq!(db_task.worktree, None);
    assert_eq!(db_task.tmux_window, None);
}

/// A detach or window-gone clears the window only; the worktree stays.
#[tokio::test]
async fn exec_persist_task_releasing_the_window_keeps_the_worktree() {
    let (rt, mut app) = test_runtime().await;
    let (id, _) = task_with_store_pointers(&rt, &mut app).await;

    let stale = app.tasks()[0].clone();
    rt.exec_persist_task(
        &mut app,
        crate::tui::commands::PersistFields::from_task(
            &stale,
            crate::models::ChangeActor::Operator,
        )
        .releasing_tmux_window(),
    )
    .await;

    let db_task = rt.database.get_task(id).await.unwrap().unwrap();
    assert_eq!(db_task.tmux_window, None);
    assert_eq!(db_task.worktree.as_deref(), Some("/repo/.worktrees/x"));
}

/// Persist must not clobber `last_pre_tool_use_at`. Hooks own that column —
/// if the TUI's in-memory snapshot races against a fresh hook write and wins,
/// the task flickers Active → Stale on the next tick.
#[tokio::test]
async fn exec_persist_task_does_not_overwrite_last_pre_tool_use_at() {
    let (rt, mut app) = test_runtime().await;
    rt.exec_insert_task(
        &mut app,
        tui::TaskDraft {
            title: "Hook race".into(),
            description: "Desc".into(),
            repo_path: "/repo".into(),
            ..Default::default()
        },
        None,
    )
    .await;
    let id = app.tasks()[0].id;

    // Simulate the hook CLI writing a fresh PreToolUse timestamp directly.
    let hook_ts = chrono::Utc::now();
    rt.db_write().give_agent(id);
    rt.db_write()
        .patch_task(
            id,
            &store::TaskPatch::new()
                .status(models::TaskStatus::Running)
                .sub_status(models::SubStatus::Active)
                .last_pre_tool_use_at(Some(hook_ts)),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();

    // In-memory still holds the pre-hook (NULL) snapshot. Persist it.
    let mut stale = app.tasks()[0].clone();
    stale.status = models::TaskStatus::Running;
    stale.sub_status = models::SubStatus::Active;
    stale.last_pre_tool_use_at = None;
    rt.exec_persist_task(
        &mut app,
        crate::tui::commands::PersistFields::from_task(
            &stale,
            crate::models::ChangeActor::Operator,
        ),
    )
    .await;

    // The hook's timestamp must survive — Persist owns status/sub_status,
    // not the activity stamp.
    let db_task = rt.database.get_task(id).await.unwrap().unwrap();
    assert_eq!(
        db_task.last_pre_tool_use_at.map(|t| t.timestamp()),
        Some(hook_ts.timestamp()),
        "Persist clobbered hook-written last_pre_tool_use_at"
    );
}

/// Regression for the whole-branch review finding: `exec_persist_task` must
/// write the service-computed `completed_at` into the in-memory board itself,
/// not just the DB — otherwise a freshly-completed task renders at the
/// bottom of Done (no completion time) until the next ~2s DB refresh, the
/// exact inverse of the completion-recency ordering this feature promises. Drives the actual `exec_persist_task` runtime path (not a pure
/// sort function) and asserts on the in-memory board with no
/// `exec_refresh_from_db` call in between, to prove the write-back is
/// immediate.
#[tokio::test]
async fn exec_persist_task_writes_back_done_transition_completed_at_immediately() {
    let (rt, mut app) = test_runtime().await;
    rt.exec_insert_task(
        &mut app,
        tui::TaskDraft {
            title: "Finish me".into(),
            description: "Desc".into(),
            repo_path: "/repo".into(),
            ..Default::default()
        },
        None,
    )
    .await;
    let id = app.tasks()[0].id;

    // Put the task in Review in the DB (the state a task is normally in
    // right before ConfirmDone), without refreshing the in-memory board —
    // mirrors how the service fetches "prior" independently of what the TUI
    // happens to hold in memory.
    rt.db_write()
        .patch_task(
            id,
            &store::TaskPatch::new().status(models::TaskStatus::Review),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();

    // Simulate handle_confirm_done: the handler flips the *in-memory board*
    // task to Done (via find_task_mut) and hands a clone straight to
    // exec_persist_task. completed_at is still None — only the service
    // computes it, inside update_task.
    let mut task = app.tasks()[0].clone();
    task.status = models::TaskStatus::Done;
    assert_eq!(task.completed_at, None, "precondition: no completed_at yet");
    app.update(Message::Task(crate::tui::messages::TaskMessage::Updated(
        Box::new(task.clone()),
    )));

    rt.exec_persist_task(
        &mut app,
        crate::tui::commands::PersistFields::from_task(&task, crate::models::ChangeActor::Operator),
    )
    .await;

    // Assert on the in-memory board directly — no exec_refresh_from_db call
    // in between — to prove the write-back is immediate, not deferred to
    // the next refresh.
    let in_memory = app.tasks().iter().find(|t| t.id == id).unwrap();
    assert_eq!(in_memory.status, models::TaskStatus::Done);
    assert!(
        in_memory.completed_at.is_some(),
        "expected a completion time written back to the in-memory board \
         immediately, got {:?}",
        in_memory.completed_at
    );

    let db_task = rt.database.get_task(id).await.unwrap().unwrap();
    assert_eq!(
        in_memory.completed_at, db_task.completed_at,
        "in-memory completed_at must match what was actually persisted"
    );
}

/// The write-back's other direction: leaving Done writes NOTHING, so the
/// board's `completed_at` stays exactly as it was. `completed_at` records the
/// last completion, not the current status (tasks.allium, ConfirmDone). The
/// `sort_order` a task carried before Done survives too, because no status
/// write touches that field any more.
#[tokio::test]
async fn exec_persist_task_leaving_done_keeps_completed_at_and_sort_order() {
    let (rt, mut app) = test_runtime().await;
    rt.exec_insert_task(
        &mut app,
        tui::TaskDraft {
            title: "Un-finish me".into(),
            description: "Desc".into(),
            repo_path: "/repo".into(),
            ..Default::default()
        },
        None,
    )
    .await;
    let id = app.tasks()[0].id;

    // Put the task in Done *with* a completion time and a manual sort_order,
    // then load that state into the board — the state a task is in right
    // before a MoveTaskBackward out of Done.
    let finished = chrono::DateTime::from_timestamp(1_700_000_000, 0).unwrap();
    rt.db_write()
        .patch_task(
            id,
            &store::TaskPatch::new()
                .status(models::TaskStatus::Done)
                .completed_at(Some(finished))
                .sort_order(Some(7)),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
    rt.exec_refresh_from_db(&mut app).await;
    assert_eq!(
        app.tasks()[0].completed_at,
        Some(finished),
        "precondition: board holds the completion time"
    );

    // Simulate handle_move_task_backward: mutate the board task to Review
    // (status + the default sub_status for it, as the handler does), then hand
    // a clone to exec_persist_task.
    let mut task = app.tasks()[0].clone();
    task.status = models::TaskStatus::Review;
    task.sub_status = models::SubStatus::default_for(models::TaskStatus::Review);
    app.update(Message::Task(crate::tui::messages::TaskMessage::Updated(
        Box::new(task.clone()),
    )));

    rt.exec_persist_task(
        &mut app,
        crate::tui::commands::PersistFields::from_task(&task, crate::models::ChangeActor::Operator),
    )
    .await;

    let in_memory = app.tasks().iter().find(|t| t.id == id).unwrap();
    assert_eq!(
        in_memory.completed_at,
        Some(finished),
        "leaving Done must not clear the in-memory completed_at"
    );
    assert_eq!(
        in_memory.sort_order,
        Some(7),
        "nor the manual ordering the task carried"
    );

    let db_task = rt.database.get_task(id).await.unwrap().unwrap();
    assert_eq!(db_task.completed_at, Some(finished));
    assert_eq!(db_task.sort_order, Some(7));
}

/// The write-back must patch only `completed_at` onto the *live* board task, not
/// splice the caller's whole snapshot into the board. Splicing would re-impose
/// every field the snapshot holds — including `last_pre_tool_use_at`, which
/// hooks own — reintroducing in memory exactly the clobber `exec_persist_task`
/// already avoids on the DB write, and flipping the task to Stale on the next
/// tick.
#[tokio::test]
async fn exec_persist_task_write_back_does_not_clobber_fresher_board_fields() {
    let (rt, mut app) = test_runtime().await;
    rt.exec_insert_task(
        &mut app,
        tui::TaskDraft {
            title: "Hook race, in memory".into(),
            description: "Desc".into(),
            repo_path: "/repo".into(),
            ..Default::default()
        },
        None,
    )
    .await;
    let id = app.tasks()[0].id;

    // A hook wrote a fresh PreToolUse stamp and a refresh has already brought
    // it into the board.
    let hook_ts = chrono::Utc::now();
    rt.db_write().give_agent(id);
    rt.db_write()
        .patch_task(
            id,
            &store::TaskPatch::new()
                .status(models::TaskStatus::Review)
                .last_pre_tool_use_at(Some(hook_ts)),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
    rt.exec_refresh_from_db(&mut app).await;
    // Read the stamp back off the board rather than reusing `hook_ts`: the
    // column round-trips through SQLite at second precision.
    let board_stamp = app.tasks()[0].last_pre_tool_use_at;
    assert!(
        board_stamp.is_some(),
        "precondition: board holds the hook-written stamp"
    );

    // The board moves to Done; the snapshot handed to the persist is stale on
    // last_pre_tool_use_at (e.g. it was cloned before the hook refresh).
    let mut board_task = app.tasks()[0].clone();
    board_task.status = models::TaskStatus::Done;
    board_task.sub_status = models::SubStatus::default_for(models::TaskStatus::Done);
    app.update(Message::Task(crate::tui::messages::TaskMessage::Updated(
        Box::new(board_task.clone()),
    )));
    let mut stale = board_task;
    stale.last_pre_tool_use_at = None;

    rt.exec_persist_task(
        &mut app,
        crate::tui::commands::PersistFields::from_task(
            &stale,
            crate::models::ChangeActor::Operator,
        ),
    )
    .await;

    let in_memory = app.tasks().iter().find(|t| t.id == id).unwrap();
    assert_eq!(
        in_memory.last_pre_tool_use_at, board_stamp,
        "the completed_at write-back spliced the caller's stale snapshot and \
         clobbered the board's hook-written last_pre_tool_use_at"
    );
    assert!(
        in_memory.completed_at.is_some(),
        "the write-back must still deliver the new completed_at, got {:?}",
        in_memory.completed_at
    );
}

/// A task absent from the in-memory board must not be re-inserted by the
/// write-back. `handle_task_updated` pushes when the id isn't found, so
/// without a guard a persist racing a delete would resurrect a ghost card.
/// Mirrors the guard `write_back_epic_completed_at` already has.
#[tokio::test]
async fn exec_persist_task_write_back_does_not_resurrect_task_absent_from_board() {
    let (rt, mut app) = test_runtime().await;
    let task = create_task_returning(
        &**rt.db_write(),
        "Ghost",
        "Desc",
        "/repo",
        None,
        models::TaskStatus::Review,
    )
    .await
    .unwrap();
    // Never loaded into the board — stands in for a task deleted from the
    // board while this persist was in flight.
    assert!(
        app.tasks().iter().all(|t| t.id != task.id),
        "precondition: task is not in the board"
    );

    let mut done = task.clone();
    done.status = models::TaskStatus::Done;
    done.sub_status = models::SubStatus::default_for(models::TaskStatus::Done);
    rt.exec_persist_task(
        &mut app,
        crate::tui::commands::PersistFields::from_task(&done, crate::models::ChangeActor::Operator),
    )
    .await;

    assert!(
        app.tasks().iter().all(|t| t.id != task.id),
        "write-back re-inserted a task that is not on the board"
    );
    // The DB write itself still lands — only the in-memory splice is skipped.
    let db_task = rt.database.get_task(task.id).await.unwrap().unwrap();
    assert_eq!(db_task.status, models::TaskStatus::Done);
    assert!(db_task.completed_at.is_some());
}

/// SeedActivity writes only `last_pre_tool_use_at`, leaving every other
/// column untouched.
#[tokio::test]
async fn exec_seed_activity_writes_only_timestamp() {
    let (rt, mut app) = test_runtime().await;
    rt.exec_insert_task(
        &mut app,
        tui::TaskDraft {
            title: "Seed".into(),
            description: "Desc".into(),
            repo_path: "/repo".into(),
            ..Default::default()
        },
        None,
    )
    .await;
    let id = app.tasks()[0].id;
    rt.db_write().give_agent(id);
    rt.db_write()
        .patch_task(
            id,
            &store::TaskPatch::new()
                .status(models::TaskStatus::Running)
                .sub_status(models::SubStatus::NeedsInput),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();

    let seed_at = chrono::Utc::now();
    rt.exec_seed_activity(&mut app, id, seed_at).await;

    let db_task = rt.database.get_task(id).await.unwrap().unwrap();
    assert_eq!(
        db_task.last_pre_tool_use_at.map(|t| t.timestamp()),
        Some(seed_at.timestamp())
    );
    // SeedActivity must not touch status/sub_status — those are owned by
    // the dispatch lifecycle, not the activity stamp.
    assert_eq!(db_task.status, models::TaskStatus::Running);
    assert_eq!(db_task.sub_status, models::SubStatus::NeedsInput);
}

#[tokio::test]
async fn exec_save_repo_path_updates_app_state() {
    let (rt, mut app) = test_runtime().await;
    rt.exec_save_repo_path(&mut app, "/repo".into()).await;
    assert!(app.repo_paths().contains(&"/repo".to_string()));
}

#[tokio::test]
async fn exec_save_repo_path_expands_tilde() {
    let (rt, mut app) = test_runtime().await;
    let home = rt.home.to_str().unwrap().to_string();
    rt.exec_save_repo_path(&mut app, "~/myrepo".into()).await;
    let expected = format!("{home}/myrepo");
    assert!(
        app.repo_paths().contains(&expected),
        "Expected repo_paths to contain '{expected}', got: {:?}",
        app.repo_paths()
    );
    // Verify the DB also has the expanded path, not the tilde version
    let db_paths = rt.database.list_repo_paths().await;
    assert!(db_paths.contains(&expected));
    assert!(!db_paths.iter().any(|p| p.starts_with("~/")));
}

mod command_dispatch;
mod dispatch_requests;
mod event_loop;
mod feeds;
mod host_file_bootstrap;
mod live_store;
mod misc;
mod refresh;
mod session_requests;
mod split_mode;
mod startup_smoke;
mod store_cache;
mod task_exec;
mod terminal;
