use super::*;
use crate::models::test_pane_id;

// -----------------------------------------------------------------------
// Companion pane identity (docs/specs/agent-tree.allium: HideAgentTreePane)
// -----------------------------------------------------------------------

/// The regression the active/inactive heuristic was replaced for: with focus in
/// the companion pane, "the window's single inactive pane" is the *agent's*, so
/// the toggle killed the user's live claude session.
#[test]
fn toggle_kills_the_tree_pane_even_when_the_tree_pane_is_active() {
    let mock = MockProcessRunner::new(vec![
        // pane_ids_with_option_value: %2 carries the agent-tree role, and it is
        // the active pane — which the listing does not even report, because
        // identity no longer depends on it.
        MockProcessRunner::ok_with_stdout(b"%1 \n%2 agent_tree\n"),
        MockProcessRunner::ok(), // kill-pane
    ])
    .with_windows(&["task-0194ed5b-f38a-71a7-93fe-7d246f201bae"]);

    toggle_agent_tree_pane(
        &test_tmux_window("task-0194ed5b-f38a-71a7-93fe-7d246f201bae"),
        &mock,
    )
    .unwrap();

    let calls = mock.recorded_calls();
    assert_eq!(calls[1].1, vec!["kill-pane", "-t", "%2"]);
}

/// Hiding takes the diff pane with the tree. A diff pane outliving its tree is
/// orphaned: nothing drives its open set, nothing refreshes it, and this toggle
/// does not act on it — see KillAgentTreeDiffPaneWithItsTree in
/// docs/specs/agent-tree.allium.
#[test]
fn toggle_with_a_diff_pane_open_kills_both_panes() {
    let mock = MockProcessRunner::new(vec![
        MockProcessRunner::ok_with_stdout(b"%1 \n%2 agent_tree\n%3 diff\n"),
        MockProcessRunner::ok_with_stdout(b"%3 diff\n"), // content lookup
        MockProcessRunner::ok(),                         // kill-pane: the diff pane
        MockProcessRunner::ok_with_stdout(b"/wt\n"),     // show-options @dispatch_dir
        MockProcessRunner::ok(),                         // kill-pane: the tree
    ])
    .with_windows(&["task-0194ed5b-f38a-71a7-93fe-7d246f201bae"]);

    toggle_agent_tree_pane(
        &test_tmux_window("task-0194ed5b-f38a-71a7-93fe-7d246f201bae"),
        &mock,
    )
    .unwrap();

    let calls = mock.recorded_calls();
    let killed: Vec<&str> = calls
        .iter()
        .filter(|(_, args)| args[0] == "kill-pane")
        .map(|(_, args)| args[2].as_str())
        .collect();
    // The diff pane first, so it cannot briefly outlive its tree.
    assert_eq!(killed, vec!["%3", "%2"]);
}

/// An editor pane may hold unsaved edits, so hiding the tree leaves it running
/// (EditorPaneOutlivesItsTree in docs/specs/agent-tree.allium).
#[test]
fn toggle_with_an_editor_pane_open_kills_only_the_tree() {
    let mock = MockProcessRunner::new(vec![
        MockProcessRunner::ok_with_stdout(b"%1 \n%2 agent_tree\n%3 diff\n"),
        MockProcessRunner::ok_with_stdout(b"%3 editor\n"), // content lookup
        MockProcessRunner::ok_with_stdout(b"/wt\n"),       // show-options @dispatch_dir
        MockProcessRunner::ok(),                           // kill-pane: the tree
    ])
    .with_windows(&["task-0194ed5b-f38a-71a7-93fe-7d246f201bae"]);

    toggle_agent_tree_pane(
        &test_tmux_window("task-0194ed5b-f38a-71a7-93fe-7d246f201bae"),
        &mock,
    )
    .unwrap();

    let calls = mock.recorded_calls();
    let killed: Vec<&str> = calls
        .iter()
        .filter(|(_, args)| args[0] == "kill-pane")
        .map(|(_, args)| args[2].as_str())
        .collect();
    assert_eq!(killed, vec!["%2"], "calls: {calls:?}");
}

/// When tmux cannot say what the pane runs, keeping it costs a stray pane;
/// killing it could cost unsaved work.
#[test]
fn toggle_keeps_a_diff_role_pane_whose_content_cannot_be_read() {
    let mock = MockProcessRunner::new(vec![
        MockProcessRunner::ok_with_stdout(b"%1 \n%2 agent_tree\n%3 diff\n"),
        MockProcessRunner::fail("no server running"), // content lookup
        MockProcessRunner::ok_with_stdout(b"/wt\n"),
        MockProcessRunner::ok(), // kill-pane: the tree
    ])
    .with_windows(&["task-0194ed5b-f38a-71a7-93fe-7d246f201bae"]);

    toggle_agent_tree_pane(
        &test_tmux_window("task-0194ed5b-f38a-71a7-93fe-7d246f201bae"),
        &mock,
    )
    .unwrap();

    let calls = mock.recorded_calls();
    assert!(
        !calls
            .iter()
            .any(|(_, args)| args == &vec!["kill-pane", "-t", "%3"]),
        "calls: {calls:?}"
    );
}

/// The agent's own pane carries no role, so it is never touched however many
/// panes dispatch has put beside it. Presence-matching rather than
/// value-matching would have killed it here.
#[test]
fn toggle_never_kills_a_pane_dispatch_did_not_create() {
    let mock = MockProcessRunner::new(vec![
        MockProcessRunner::ok_with_stdout(b"%1 \n%2 agent_tree\n"),
        MockProcessRunner::ok(), // kill-pane
    ])
    .with_windows(&["task-0194ed5b-f38a-71a7-93fe-7d246f201bae"]);

    toggle_agent_tree_pane(
        &test_tmux_window("task-0194ed5b-f38a-71a7-93fe-7d246f201bae"),
        &mock,
    )
    .unwrap();

    let calls = mock.recorded_calls();
    assert!(
        !calls
            .iter()
            .any(|(_, args)| args.contains(&"%1".to_string())),
        "the agent's own pane must be untouched; calls: {calls:?}"
    );
}

/// With nothing open there is no set to clear, so the toggle must not pay a
/// `show-options` round-trip resolving the worktree. This is the common case.
#[test]
fn toggle_with_no_diff_pane_costs_only_a_lookup_and_a_kill() {
    let mock = MockProcessRunner::new(vec![
        MockProcessRunner::ok_with_stdout(b"%1 \n%2 agent_tree\n"),
        MockProcessRunner::ok(), // kill-pane
    ])
    .with_windows(&["task-0194ed5b-f38a-71a7-93fe-7d246f201bae"]);

    toggle_agent_tree_pane(
        &test_tmux_window("task-0194ed5b-f38a-71a7-93fe-7d246f201bae"),
        &mock,
    )
    .unwrap();

    assert_eq!(mock.recorded_calls().len(), 2);
}

/// A pane dispatch did not create carries no role, whatever it is running — so
/// the toggle re-splits rather than killing it. The lookup this replaced had to
/// defend against the *contents* of such a pane's command line: an editor opened
/// on docs/specs/agent-tree.allium matched a substring test.
#[test]
fn toggle_ignores_an_unmarked_pane_and_splits_a_tree_pane() {
    let mock = MockProcessRunner::new(vec![
        MockProcessRunner::ok_with_stdout(b"%1 \n%3 \n"),
        MockProcessRunner::ok_with_stdout(b"/wt\n"), // show-options @dispatch_dir
        MockProcessRunner::ok_with_stdout(b"%4\n"),  // split-window
        MockProcessRunner::ok(),                     // set-option
    ])
    .with_windows(&["task-0194ed5b-f38a-71a7-93fe-7d246f201bae"]);

    toggle_agent_tree_pane(
        &test_tmux_window("task-0194ed5b-f38a-71a7-93fe-7d246f201bae"),
        &mock,
    )
    .unwrap();

    let calls = mock.recorded_calls();
    assert_eq!(calls[2].1[0], "split-window", "calls: {calls:?}");
    assert!(
        !calls.iter().any(|(_, args)| args[0] == "kill-pane"),
        "must not kill a pane it did not create; calls: {calls:?}"
    );
}

#[test]
fn toggle_splits_a_tree_pane_when_the_window_has_none() {
    let mock = MockProcessRunner::new(vec![
        MockProcessRunner::ok_with_stdout(b"%1 \n"),
        MockProcessRunner::ok_with_stdout(b"/wt\n"), // show-options @dispatch_dir
        MockProcessRunner::ok_with_stdout(b"%2\n"),  // split-window
        MockProcessRunner::ok(),                     // set-option
    ])
    .with_windows(&["task-0194ed5b-f38a-71a7-93fe-7d246f201bae"]);

    toggle_agent_tree_pane(
        &test_tmux_window("task-0194ed5b-f38a-71a7-93fe-7d246f201bae"),
        &mock,
    )
    .unwrap();

    assert_eq!(mock.recorded_calls()[2].1[0], "split-window");
}

/// The spawn side writes the marker the lookup side reads — the whole mechanism
/// is these two halves agreeing, so the `set-option` is asserted verbatim.
#[test]
fn the_spawned_tree_pane_is_marked_with_its_role() {
    let mock = MockProcessRunner::new(vec![
        MockProcessRunner::ok_with_stdout(b"%1 \n"),
        MockProcessRunner::ok_with_stdout(b"/wt\n"), // show-options @dispatch_dir
        MockProcessRunner::ok_with_stdout(b"%2\n"),  // split-window returns the new pane
        MockProcessRunner::ok(),                     // set-option
    ])
    .with_windows(&["task-0194ed5b-f38a-71a7-93fe-7d246f201bae"]);

    toggle_agent_tree_pane(
        &test_tmux_window("task-0194ed5b-f38a-71a7-93fe-7d246f201bae"),
        &mock,
    )
    .unwrap();

    let calls = mock.recorded_calls();
    assert_eq!(
        calls[3].1,
        vec![
            "set-option",
            "-p",
            "-t",
            "%2",
            tmux::PANE_ROLE_OPTION,
            tmux::PANE_ROLE_AGENT_TREE
        ],
        "calls: {calls:?}"
    );
}

/// The marker matters to the *next* toggle, not this one: the pane is already
/// open and rendering, so a failed write is logged rather than reported as a
/// failed toggle. Same accepted gap as the diff pane's own marker
/// (docs/specs/agent-tree.allium: OneDiffPanePerAgentWindow).
#[test]
fn a_failing_role_marker_write_does_not_fail_the_toggle() {
    let mock = MockProcessRunner::new(vec![
        MockProcessRunner::ok_with_stdout(b"%1 \n"),
        MockProcessRunner::ok_with_stdout(b"/wt\n"), // show-options @dispatch_dir
        MockProcessRunner::ok_with_stdout(b"%2\n"),  // split-window
        MockProcessRunner::fail("bad option"),       // set-option: the marker write
    ])
    .with_windows(&["task-0194ed5b-f38a-71a7-93fe-7d246f201bae"]);

    assert!(toggle_agent_tree_pane(
        &test_tmux_window("task-0194ed5b-f38a-71a7-93fe-7d246f201bae"),
        &mock
    )
    .is_ok());
    // The failure must land on the marker write, not on an earlier call — this
    // test is worthless if the split is what failed.
    let calls = mock.recorded_calls();
    assert_eq!(calls[3].1[0], "set-option", "calls: {calls:?}");
}

/// epic-pane.allium: ShowEpicPane. An orchestrator's window gets its side
/// pane on the toggle, running the epic's pane and marked like a task's.
#[test]
fn toggle_splits_the_epic_pane_in_an_orchestrators_window() {
    let mock = MockProcessRunner::new(vec![
        MockProcessRunner::ok_with_stdout(b"%1 \n"),
        MockProcessRunner::ok_with_stdout(b"%2\n"), // split-window
        MockProcessRunner::ok(),                    // set-option
    ])
    .with_windows(&["epic-0194ed5b-f38a-71a7-93fe-7d246f200007"]);

    toggle_agent_tree_pane(
        &test_tmux_window("epic-0194ed5b-f38a-71a7-93fe-7d246f200007"),
        &mock,
    )
    .unwrap();

    let calls = mock.recorded_calls();
    let split = &calls[1].1;
    assert_eq!(split[0], "split-window", "calls: {calls:?}");
    assert_eq!(
        &split[split.len() - 2..],
        ["epic-pane", "0194ed5b-f38a-71a7-93fe-7d246f200007"],
        "calls: {calls:?}"
    );
    assert_eq!(
        calls[2].1[5],
        tmux::PANE_ROLE_AGENT_TREE,
        "calls: {calls:?}"
    );
}

/// epic-pane.allium: ShowBoardPane. The board orchestrator's window gets
/// its side pane on the toggle, running the board's pane with no id and
/// marked like a task's.
#[test]
fn toggle_splits_the_board_pane_in_the_board_orchestrators_window() {
    let mock = MockProcessRunner::new(vec![
        MockProcessRunner::ok_with_stdout(b"%1 \t\tboard-orchestrator\n"),
        MockProcessRunner::ok_with_stdout(b"%2\n"), // split-window
        MockProcessRunner::ok(),                    // set-option
    ])
    .with_windows(&["bo"]);

    toggle_agent_tree_pane(&test_tmux_window("bo"), &mock).unwrap();

    let calls = mock.recorded_calls();
    let split = &calls[1].1;
    assert_eq!(split[0], "split-window", "calls: {calls:?}");
    assert_eq!(
        split.last().map(String::as_str),
        Some("board-pane"),
        "calls: {calls:?}"
    );
    assert_eq!(
        calls[2].1[5],
        tmux::PANE_ROLE_AGENT_TREE,
        "calls: {calls:?}"
    );
}

/// epic-pane.allium: HideBoardPane.
#[test]
fn toggle_hides_the_board_pane_in_the_board_orchestrators_window() {
    let mock = MockProcessRunner::new(vec![
        MockProcessRunner::ok_with_stdout(b"%1 \t\tboard-orchestrator\n%2 agent_tree\t\t\n"),
        MockProcessRunner::ok(), // kill-pane
    ])
    .with_windows(&["bo"]);

    toggle_agent_tree_pane(&test_tmux_window("bo"), &mock).unwrap();

    assert_eq!(mock.recorded_calls()[1].1, vec!["kill-pane", "-t", "%2"]);
}

/// epic-pane.allium: HideEpicPane.
#[test]
fn toggle_hides_the_epic_pane_in_an_orchestrators_window() {
    let mock = MockProcessRunner::new(vec![
        MockProcessRunner::ok_with_stdout(b"%1 \n%2 agent_tree\n"),
        MockProcessRunner::ok(), // kill-pane
    ])
    .with_windows(&["epic-0194ed5b-f38a-71a7-93fe-7d246f200007"]);

    toggle_agent_tree_pane(
        &test_tmux_window("epic-0194ed5b-f38a-71a7-93fe-7d246f200007"),
        &mock,
    )
    .unwrap();

    assert_eq!(mock.recorded_calls()[1].1, vec!["kill-pane", "-t", "%2"]);
}

/// A window still named the old way, with no tagged pane, is not an
/// orchestrator's to the toggle (epic-pane.allium: ShowEpicPane's guidance).
#[test]
fn toggle_is_a_no_op_for_an_old_orch_window() {
    let mock = MockProcessRunner::new(vec![MockProcessRunner::ok_with_stdout(b"%1 \t\t\n")])
        .with_windows(&["orch-0194ed5b-f38a-71a7-93fe-7d246f200007"]);
    toggle_agent_tree_pane(
        &test_tmux_window("orch-0194ed5b-f38a-71a7-93fe-7d246f200007"),
        &mock,
    )
    .unwrap();
    assert_eq!(mock.recorded_calls().len(), 1, "only the listing");
}

#[test]
fn toggle_is_a_no_op_for_a_window_that_is_not_a_task_window() {
    let mock = MockProcessRunner::new(vec![]).with_queued_window_lookup();
    toggle_agent_tree_pane(&test_tmux_window("TUI"), &mock).unwrap();
    assert!(mock.recorded_calls().is_empty());
}

/// A window named after its agent says nothing about its task; the owner tag
/// on its agent pane does (`dispatch.allium: AgentPaneCarriesItsOwner`).
#[test]
fn toggle_finds_the_task_of_an_agent_named_window_by_its_owner_tag() {
    let mock = MockProcessRunner::new(vec![
        MockProcessRunner::ok_with_stdout(b"%1 \t\ttask:0194ed5b-f38a-71a7-93fe-7d246f201bae\n"), // listing
        MockProcessRunner::ok(),                  // @dispatch_dir
        MockProcessRunner::ok_with_stdout(b"%9"), // split-window
        MockProcessRunner::ok(),                  // role marker
    ])
    .with_windows(&["ada"]);
    toggle_agent_tree_pane(&test_tmux_window("ada"), &mock).unwrap();
    let calls = mock.recorded_calls();
    assert!(
        calls.iter().any(|(_, a)| a.ends_with(&[
            "dispatch".to_string(),
            "agent-tree".to_string(),
            "0194ed5b-f38a-71a7-93fe-7d246f201bae".to_string()
        ])),
        "{calls:?}"
    );
}

/// An agent-named window with no tag and no older name is no agent's to the
/// toggle.
#[test]
fn toggle_is_a_no_op_for_an_untagged_agent_named_window() {
    let mock = MockProcessRunner::new(vec![MockProcessRunner::ok_with_stdout(b"%1 \t\t\n")])
        .with_windows(&["ada"]);
    toggle_agent_tree_pane(&test_tmux_window("ada"), &mock).unwrap();
    assert_eq!(mock.recorded_calls().len(), 1);
}

/// Pinning moves only the agent's own pane out, so *every* pane dispatch put in
/// that window has to go with it — with an editor pane open the old
/// single-inactive-pane lookup was ambiguous and orphaned both.
#[test]
fn companion_pane_ids_returns_both_the_tree_and_the_editor_pane() {
    let mock = MockProcessRunner::new(vec![MockProcessRunner::ok_with_stdout(
        b"%1 \n%2 agent_tree\n%3 editor\n",
    )])
    .with_windows(&["task-0194ed5b-f38a-71a7-93fe-7d246f201bae"]);

    let found = companion_pane_ids(
        &test_tmux_window("task-0194ed5b-f38a-71a7-93fe-7d246f201bae"),
        &mock,
    )
    .unwrap();

    assert_eq!(found, vec![test_pane_id("%2"), test_pane_id("%3")]);
}

/// One lookup, not one per role: "a pane dispatch created" is a single question
/// about the marker's presence, and asking it per role is what the three-call
/// version did — a cost paid on every pin, and a place for a future role to be
/// forgotten.
#[test]
fn companion_pane_ids_asks_tmux_once() {
    let mock = MockProcessRunner::new(vec![MockProcessRunner::ok_with_stdout(
        b"%1 \n%2 agent_tree\n%3 editor\n",
    )])
    .with_windows(&["task-0194ed5b-f38a-71a7-93fe-7d246f201bae"]);

    companion_pane_ids(
        &test_tmux_window("task-0194ed5b-f38a-71a7-93fe-7d246f201bae"),
        &mock,
    )
    .unwrap();

    let calls = mock.recorded_calls();
    assert_eq!(calls.len(), 1, "calls: {calls:?}");
    assert_eq!(calls[0].1[0], "list-panes");
}

#[test]
fn companion_pane_ids_is_empty_for_a_window_with_only_an_agent_pane() {
    let mock = MockProcessRunner::new(vec![MockProcessRunner::ok_with_stdout(b"%1 \n")])
        .with_windows(&["task-0194ed5b-f38a-71a7-93fe-7d246f201bae"]);

    assert!(companion_pane_ids(
        &test_tmux_window("task-0194ed5b-f38a-71a7-93fe-7d246f201bae"),
        &mock
    )
    .unwrap()
    .is_empty());
}

#[test]
fn build_prompt_includes_plan_path() {
    let prompt = build_prompt(
        TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f200001),
        "Task",
        "Desc",
        Some("docs/plans/my-plan.md"),
        None,
        &PromptContext::default(),
    );
    assert!(prompt.contains("Plan: docs/plans/my-plan.md"));
}

#[test]
fn build_prompt_without_plan_omits_plan_section() {
    let prompt = build_prompt(
        TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f200001),
        "Task",
        "Desc",
        None,
        None,
        &PromptContext::default(),
    );
    assert!(!prompt.contains("Plan:"));
}

#[test]
fn build_quick_dispatch_prompt_includes_the_spec_first_sequence() {
    let prompt = build_quick_dispatch_prompt(
        TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f201bae),
        "Quick task",
        "",
        None,
        &PromptContext::default(),
    );
    assert!(
        prompt.contains("allium:elicit") && prompt.contains("Allium specs"),
        "quick dispatch prompt should send the agent through the spec-first design step"
    );
    assert!(
        prompt.contains("asking the user"),
        "quick dispatch prompt should still open by asking the user what they want"
    );
}

#[test]
fn build_quick_dispatch_prompt_contains_rename_instruction() {
    let prompt = build_quick_dispatch_prompt(
        TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f201bae),
        "Quick task",
        "",
        None,
        &PromptContext::default(),
    );
    assert!(prompt.contains("0194ed5b-f38a-71a7-93fe-7d246f201bae"));
    assert!(prompt.contains("Quick task"));
    assert!(prompt.contains("task_update"));
    assert!(prompt.contains("title"));
    assert!(prompt.contains("placeholder"));
}

#[test]
fn build_quick_dispatch_prompt_names_update_task_for_the_rename() {
    let prompt = build_quick_dispatch_prompt(
        TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f200001),
        "Quick task",
        "",
        None,
        &PromptContext::default(),
    );
    // task_update is named because the prompt asks for a specific call — the
    // rename off the placeholder title — not as a general tool notice.
    assert!(prompt.contains("task_update"));
    assert!(!prompt.contains("dispatch MCP tools"));
    assert!(!prompt.contains("add_note"));
}

#[test]
fn build_quick_dispatch_prompt_differs_from_regular() {
    let regular = build_prompt(
        TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f200001),
        "Task",
        "Desc",
        None,
        None,
        &PromptContext::default(),
    );
    let quick = build_quick_dispatch_prompt(
        TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f200001),
        "Task",
        "Desc",
        None,
        &PromptContext::default(),
    );
    assert!(quick.contains("placeholder"));
    assert!(!regular.contains("placeholder"));
}

#[test]
fn build_quick_dispatch_prompt_includes_epic_context() {
    let ctx = EpicContext {
        epic_id: EpicId(0x0194ed5b_f38a_71a7_93fe_7d246f200007),
        epic_title: "My Epic".to_string(),
        under_cve_feed: false,
        orchestrator: None,
    };
    let prompt = build_quick_dispatch_prompt(
        TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f201bae),
        "Quick task",
        "",
        Some(&ctx),
        &PromptContext::default(),
    );
    assert!(
        prompt.contains("EpicId: 0194ed5b-f38a-71a7-93fe-7d246f200007"),
        "should include epic ID"
    );
    assert!(prompt.contains("My Epic"), "should include epic title");
    assert!(
        prompt.contains("sibling task's agent"),
        "should invite asking a sibling's agent"
    );
}

#[test]
fn no_plan_prompts_reference_the_elicit_skill() {
    let standard = build_prompt(
        TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f200001),
        "T",
        "D",
        None,
        None,
        &PromptContext::default(),
    );
    let quick = build_quick_dispatch_prompt(
        TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f200001),
        "T",
        "D",
        None,
        &PromptContext::default(),
    );

    for (name, prompt) in [("standard-no-plan", standard), ("quick", quick)] {
        assert!(
            prompt.contains("allium:elicit"),
            "{name} prompt should reference the allium:elicit skill"
        );
        assert!(
            !prompt.contains("/brainstorming"),
            "{name} prompt should no longer reference the retired /brainstorming skill"
        );
    }
}

/// Lines every aligned prompt carries, whichever design step it took.
///
/// Deliberately shorter than it was. `TDD` and the `allium_instruction` wording
/// used to be here, but the spec-first path now states both as numbered steps
/// and drops the trailing restatements — so the acronym and that exact sentence
/// are no longer universal, while what they were standing in for still is. The
/// `dispatch MCP tools` prose notice is gone from every prompt.
///
/// Test-first is covered by `every_implementation_prompt_states_test_first`,
/// which knows the two wordings; pinning it here would need a literal no path
/// shares.
const SHARED_TRAILING_LINES: &[&str] = &[
    "Allium specs",     // spec_first_instruction's steps, or allium_instruction
    "/learnings",       // learning_tools_instruction (names the skill, no MCP tool)
    "dispatch:wrap-up", // wrap_up_instruction (universal)
];

/// Text no prompt may carry. The dispatch MCP tools reach the agent as real
/// tool schemas, so prompt prose that lists them shadows that list: it states
/// no fact the schema lacks, and it goes stale the moment the tool set changes.
/// The needle is the short form deliberately — it also catches a reworded
/// reintroduction, which the full sentence would not.
const SHARED_ABSENT_LINES: &[&str] = &["dispatch MCP tools"];

fn all_aligned_prompts() -> [(&'static str, String); 3] {
    [
        (
            "standard-no-plan",
            build_prompt(
                TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f200001),
                "Task",
                "Desc",
                None,
                None,
                &PromptContext::default(),
            ),
        ),
        (
            "standard-with-plan",
            build_prompt(
                TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f200001),
                "Task",
                "Desc",
                Some("docs/plans/p.md"),
                None,
                &PromptContext::default(),
            ),
        ),
        (
            "quick-dispatch",
            build_quick_dispatch_prompt(
                TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f200001),
                "Quick task",
                "",
                None,
                &PromptContext::default(),
            ),
        ),
    ]
}

#[test]
fn every_prompt_includes_shared_trailing_metadata() {
    for (name, prompt) in all_aligned_prompts() {
        for needle in SHARED_TRAILING_LINES {
            assert!(
                prompt.contains(needle),
                "{name} prompt missing shared trailing line: {needle}\n--- prompt ---\n{prompt}"
            );
        }
        for needle in SHARED_ABSENT_LINES {
            assert!(
                !prompt.contains(needle),
                "{name} prompt carries text no prompt may carry: {needle}\n--- prompt ---\n{prompt}"
            );
        }
    }
}

#[test]
fn every_prompt_says_to_report_a_call_auto_mode_refused() {
    for (name, prompt) in all_aligned_prompts() {
        assert!(
            prompt.contains("If auto mode refuses a tool call you need"),
            "{name} prompt should say what to do about a refused call\n{prompt}"
        );
    }
}

#[test]
fn every_prompt_uses_task_block_format() {
    for (name, prompt) in all_aligned_prompts() {
        assert!(
            prompt.contains("Task:"),
            "{name} prompt should open task block with `Task:` (no `Epic:` header)\n{prompt}"
        );
        assert!(prompt.contains("ID:"), "{name} prompt should have `ID:`");
        assert!(
            prompt.contains("Title:"),
            "{name} prompt should have `Title:`"
        );
        assert!(
            prompt.contains("Description:"),
            "{name} prompt should have `Description:`"
        );
    }
}

/// Quick dispatch and the no-plan variant share one design instruction, so the
/// design step cannot drift apart between them.
#[test]
fn quick_dispatch_embeds_the_shared_spec_first_instruction() {
    let prompt = build_quick_dispatch_prompt(
        TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f200001),
        "Quick task",
        "",
        None,
        &PromptContext::default(),
    );
    assert!(
        prompt.contains(spec_first_instruction()),
        "quick-dispatch prompt should embed spec_first_instruction verbatim"
    );
    assert!(
        !prompt.contains("vague or"),
        "no prompt should retain the retired vague-vs-clear branch"
    );
}

/// The sole owner of this line's wording contract. It asserts both terminal
/// states rather than either-or, and that the stopping-point rule is NOT here —
/// that rule moved to its own conditional line, and restating it here would
/// repeat both design steps (`NoLineRestatesTheDesignStep` in
/// `docs/specs/dispatch-prompt.allium`).
#[test]
fn wrap_up_instruction_universal_wording() {
    let text = wrap_up_instruction();
    assert!(
        text.contains("dispatch:wrap-up"),
        "wrap_up_instruction should reference the dispatch:wrap-up skill"
    );
    assert!(
        text.contains("finishing implementation"),
        "wrap_up_instruction should name finishing implementation as terminal, got: {text}"
    );
    assert!(
        text.contains("creating work packages"),
        "wrap_up_instruction should name work-package creation as terminal for an \
epic-decomposition task, got: {text}"
    );
    assert!(
        !text.contains("not a stopping point"),
        "the stopping-point rule belongs to plan_not_a_stopping_point_instruction; \
keeping it here restates both design steps, got: {text}"
    );
}

/// The instruction is a numbered sequence, so it is necessarily longer than the
/// one-liner it replaced — but it must stay a compact runbook, not an essay.
#[test]
fn spec_first_instruction_stays_compact() {
    let instruction = spec_first_instruction();
    assert!(
        instruction.len() < 1200,
        "spec_first_instruction should stay a compact runbook (< 1200 chars), got {} chars",
        instruction.len()
    );
    assert!(instruction.contains("allium:elicit"));
    assert!(instruction.contains("task_update"));
    assert!(instruction.contains("docs/plans/"));
}

#[test]
fn epic_preamble_returns_empty_strings_for_none() {
    let (id_line, section) = epic_preamble(None, crate::models::Harness::ClaudeCode);
    assert!(id_line.is_empty());
    assert!(section.is_empty());
}

#[test]
fn epic_preamble_returns_id_line_and_section_for_some() {
    let ctx = EpicContext {
        epic_id: EpicId(0x0194ed5b_f38a_71a7_93fe_7d246f200005),
        epic_title: "Auth Rework".to_string(),
        under_cve_feed: false,
        orchestrator: None,
    };
    let (id_line, section) = epic_preamble(Some(&ctx), crate::models::Harness::ClaudeCode);
    assert!(id_line.contains("EpicId: 0194ed5b-f38a-71a7-93fe-7d246f200005"));
    assert!(section.contains("Auth Rework"));
    // How to reach a sibling (ListAgents/SendMessage by agent name) is in the shared task block.
    assert!(
        section.contains("sibling") && !section.contains("task-<id>"),
        "should invite asking a sibling's agent, got: {section}"
    );
    assert!(
        !section.contains("send_message"),
        "the dispatch send_message MCP tool no longer exists, got: {section}"
    );
    assert!(
        !section.contains("Sibling tasks:"),
        "should not enumerate sibling tasks"
    );
}
