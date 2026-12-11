//! The task-window kill helpers stop on "cannot tell" (split-pane.allium:
//! "Leftover window"; the home tag on the pinned pane).

use super::*;
use crate::models::test_pane_id;

fn kill_attempted(mock: &MockProcessRunner) -> bool {
    mock.recorded_calls()
        .iter()
        .any(|(_, args)| args.first().is_some_and(|a| a == "kill-window"))
}

#[test]
fn a_failed_tag_lookup_stops_the_kill() {
    let mock = MockProcessRunner::new(vec![MockProcessRunner::fail("show-options: lost server")])
        .with_windows(&["task-7"]);
    let err = kill_task_window(&test_tmux_window("task-7"), &mock)
        .expect_err("a window that may hold the user's shell is not killed");
    assert!(format!("{err:#}").contains("lost server"), "{err:#}");
    assert!(!kill_attempted(&mock));
}

#[test]
fn an_absent_window_reads_as_already_gone() {
    let mock = MockProcessRunner::new(vec![]).with_windows(&[]);
    let err = kill_task_window(&test_tmux_window("task-7"), &mock).expect_err("nothing to kill");
    assert!(tmux::is_window_absent_error(&err), "{err:#}");
}

#[test]
fn a_failed_presence_check_stops_the_if_present_kill() {
    let mock = MockProcessRunner::new(vec![MockProcessRunner::fail("permission denied")]);
    let err = kill_task_window_if_present(&test_tmux_window("task-7"), &mock)
        .expect_err("cannot tell whether the window is there");
    assert!(format!("{err:#}").contains("permission denied"), "{err:#}");
    assert!(!kill_attempted(&mock));
}

#[test]
fn teardown_keeps_the_worktree_when_it_cannot_tell_whether_the_window_is_there() {
    let mock = MockProcessRunner::new(vec![MockProcessRunner::fail("permission denied")]);
    let failure = super::super::worktree::teardown_task(
        "/repo",
        Some("/repo/.worktrees/7-x"),
        Some(&test_tmux_window("task-7")),
        &mock,
    )
    .expect_err("the window may still be live");
    assert_eq!(
        failure.worktree_left.as_deref(),
        Some("/repo/.worktrees/7-x")
    );
    assert_eq!(
        mock.recorded_calls().len(),
        1,
        "only the presence check ran"
    );
}

#[test]
fn a_failed_awaits_lookup_refuses_the_restore_with_the_lookup_error() {
    let mock = MockProcessRunner::new(vec![
        MockProcessRunner::ok_with_stdout(b"task-7\n"), // break-pane: the name is taken
        MockProcessRunner::fail("show-options: lost server"), // awaits lookup
    ])
    .with_windows(&["task-7"]);
    let err = restore_pinned_pane(
        &test_pane_id("%5"),
        &test_tmux_window("task-7"),
        None,
        &mock,
    )
    .expect_err("cannot tell the window is the leftover");
    assert!(format!("{err:#}").contains("lost server"), "{err:#}");
    assert!(!mock
        .recorded_calls()
        .iter()
        .any(|(_, args)| args.first().is_some_and(|a| a == "join-pane")));
}

#[test]
fn a_respawn_whose_home_tag_will_not_clear_says_so() {
    let mock = MockProcessRunner::new(vec![
        MockProcessRunner::ok(),                       // respawn-pane
        MockProcessRunner::fail("set-option refused"), // clear the home tag
    ]);
    let tag = respawn_pinned_pane(&test_pane_id("%5"), &mock).expect("the respawn landed");
    let HomeTag::Stale(err) = tag else {
        panic!("the stale tag is reported")
    };
    assert!(format!("{err:#}").contains("set-option refused"), "{err:#}");
}

/// `dispatch.allium: AgentPaneCarriesItsOwner`: a pane respawned as a plain
/// shell loses its owner tag with its agent, in the same call as its home tag.
#[test]
fn a_respawned_pane_sheds_its_owner_tag_with_its_home() {
    let mock = MockProcessRunner::new(vec![MockProcessRunner::ok(), MockProcessRunner::ok()]);
    let tag = respawn_pinned_pane(&test_pane_id("%5"), &mock).expect("the respawn landed");
    assert!(matches!(tag, HomeTag::Cleared));
    let calls = mock.recorded_calls();
    assert_eq!(calls.len(), 2, "{calls:?}");
    let clear = &calls[1].1;
    for option in [
        crate::tmux::HOME_WINDOW_OPTION,
        crate::tmux::AGENT_OWNER_OPTION,
    ] {
        assert!(
            clear.windows(2).any(|w| w[0] == "%5" && w[1] == option),
            "{option} is unset on the pane: {clear:?}"
        );
    }
}

#[test]
fn a_restore_whose_home_tag_will_not_clear_says_so() {
    let mock = MockProcessRunner::new(vec![
        MockProcessRunner::ok_with_stdout(b""), // break-pane: the name is free
        MockProcessRunner::ok(),                // break-pane
        MockProcessRunner::ok(),                // hide from the status bar
        MockProcessRunner::fail("set-option refused"), // clear the home tag
    ]);
    let tag = restore_pinned_pane(&test_pane_id("%5"), &test_tmux_window("work"), None, &mock)
        .expect("the pane is home");
    assert!(matches!(tag, HomeTag::Stale(_)));
}
