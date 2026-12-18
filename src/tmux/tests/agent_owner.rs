use super::*;
use crate::models::{EpicId, TaskId, WindowOwner};

#[test]
fn mark_agent_window_sets_the_dir_and_tags_the_pane_in_one_call() {
    let mock = MockProcessRunner::new(vec![MockProcessRunner::ok()]).with_windows(&["ada"]);
    let pane = mock.pane_id_of("ada");
    mark_agent_window(
        &test_tmux_window("ada"),
        Some("/wt"),
        WindowOwner::Task(TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f200004)),
        &mock,
    )
    .unwrap();
    let calls = mock.recorded_calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0].1,
        vec![
            "set-option",
            "-w",
            "-t",
            pane.as_str(),
            "@dispatch_dir",
            "/wt",
            ";",
            "set-option",
            "-p",
            "-t",
            pane.as_str(),
            AGENT_OWNER_OPTION,
            "task:0194ed5b-f38a-71a7-93fe-7d246f200004",
        ]
    );
}

#[test]
fn mark_agent_window_without_a_dir_only_tags_the_pane() {
    let mock = MockProcessRunner::new(vec![MockProcessRunner::ok()]).with_windows(&["ada"]);
    let pane = mock.pane_id_of("ada");
    mark_agent_window(
        &test_tmux_window("ada"),
        None,
        WindowOwner::Epic(EpicId(0x0194ed5b_f38a_71a7_93fe_7d246f200007)),
        &mock,
    )
    .unwrap();
    assert_eq!(
        mock.recorded_calls()[0].1,
        vec![
            "set-option",
            "-p",
            "-t",
            pane.as_str(),
            AGENT_OWNER_OPTION,
            "epic:0194ed5b-f38a-71a7-93fe-7d246f200007"
        ]
    );
}

fn owner_of(name: &str, listing: &[u8]) -> Option<WindowOwner> {
    let mock = MockProcessRunner::new(vec![MockProcessRunner::ok_with_stdout(listing)])
        .with_windows(&[name]);
    pane_roles_and_owner(&test_tmux_window(name), PANE_ROLE_OPTION, &mock)
        .unwrap()
        .1
}

#[test]
fn a_tagged_pane_names_the_window_owner() {
    assert_eq!(
        owner_of(
            "ada",
            b"%1 agent_tree\t\t\n%2 \t\ttask:0194ed5b-f38a-71a7-93fe-7d246f200004\n"
        ),
        Some(WindowOwner::Task(TaskId(
            0x0194ed5b_f38a_71a7_93fe_7d246f200004
        )))
    );
}

#[test]
fn the_roles_come_from_the_same_listing_as_the_owner() {
    let mock = MockProcessRunner::new(vec![MockProcessRunner::ok_with_stdout(
        b"%1 agent_tree\t\t\n%2 \t\tepic:0194ed5b-f38a-71a7-93fe-7d246f200007\n",
    )])
    .with_windows(&["grace"]);
    let (roles, owner) =
        pane_roles_and_owner(&test_tmux_window("grace"), PANE_ROLE_OPTION, &mock).unwrap();
    assert_eq!(
        roles,
        vec![(crate::models::test_pane_id("%1"), "agent_tree".to_string())]
    );
    assert_eq!(
        owner,
        Some(WindowOwner::Epic(EpicId(
            0x0194ed5b_f38a_71a7_93fe_7d246f200007
        )))
    );
    assert_eq!(mock.recorded_calls().len(), 1);
}

#[test]
fn the_boards_window_has_no_owner_even_with_a_pinned_agent_in_it() {
    assert_eq!(
        owner_of(
            "main",
            b"%1 \t1\t\n%2 \t\ttask:0194ed5b-f38a-71a7-93fe-7d246f200004\n"
        ),
        None
    );
}

#[test]
fn an_untagged_window_falls_back_to_an_older_name() {
    for (name, owner) in [
        (
            "task-0194ed5b-f38a-71a7-93fe-7d246f200004",
            Some(WindowOwner::Task(TaskId(
                0x0194ed5b_f38a_71a7_93fe_7d246f200004,
            ))),
        ),
        (
            "epic-0194ed5b-f38a-71a7-93fe-7d246f200007",
            Some(WindowOwner::Epic(EpicId(
                0x0194ed5b_f38a_71a7_93fe_7d246f200007,
            ))),
        ),
        ("ada", None),
    ] {
        assert_eq!(owner_of(name, b"%1 agent_tree\n%2 \n"), owner, "{name}");
    }
}

#[test]
fn the_owner_lookup_asks_for_the_tag_or_the_older_name_and_inverts() {
    let filter = owner_filter(
        WindowOwner::Task(TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f200004)),
        &test_tmux_window("task-0194ed5b-f38a-71a7-93fe-7d246f200004"),
    );
    assert_eq!(
        filter,
        "#{||:#{==:#{@dispatch_owner},task:0194ed5b-f38a-71a7-93fe-7d246f200004},#{==:#{window_name},task-0194ed5b-f38a-71a7-93fe-7d246f200004}}"
    );
    let args = [
        "list-panes",
        "-a",
        "-f",
        filter.as_str(),
        "-F",
        "#{pane_id}",
    ];
    assert_eq!(
        owner_in_lookup(&args),
        Some("task:0194ed5b-f38a-71a7-93fe-7d246f200004")
    );
}

#[test]
fn owner_window_is_live_reads_any_matching_pane_as_live() {
    let live = queued(vec![MockProcessRunner::ok_with_stdout(b"%3\n")]);
    let none = queued(vec![MockProcessRunner::ok_with_stdout(b"")]);
    let no_server = queued(vec![MockProcessRunner::fail("no server running on /tmp/x")]);
    let owner = WindowOwner::Task(TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f200004));
    let legacy = test_tmux_window("task-0194ed5b-f38a-71a7-93fe-7d246f200004");
    assert!(owner_window_is_live(owner, &legacy, &live).unwrap());
    assert!(!owner_window_is_live(owner, &legacy, &none).unwrap());
    assert!(!owner_window_is_live(owner, &legacy, &no_server).unwrap());
}

#[test]
fn owner_window_is_live_fails_on_any_other_error() {
    let mock = queued(vec![MockProcessRunner::fail("protocol version mismatch")]);
    assert!(owner_window_is_live(
        WindowOwner::Task(TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f200004)),
        &test_tmux_window("task-0194ed5b-f38a-71a7-93fe-7d246f200004"),
        &mock
    )
    .is_err());
}

#[test]
fn open_agent_windows_are_the_owned_and_the_older_names_but_never_the_board() {
    let listing = "\
@1\t%1\t\t\tada
@1\t%2\t\ttask:0194ed5b-f38a-71a7-93fe-7d246f200004\tada
@2\t%3\t1\t\tTUI
@2\t%4\t\ttask:0194ed5b-f38a-71a7-93fe-7d246f200005\tTUI
@3\t%5\t\t\ttask-0194ed5b-f38a-71a7-93fe-7d246f200009
@4\t%6\t\t\tbtop
@5\t%7\t\tepic:0194ed5b-f38a-71a7-93fe-7d246f200007\tgrace
";
    assert_eq!(
        agent_window_panes(listing),
        vec![
            ("%1", "ada"),
            ("%5", "task-0194ed5b-f38a-71a7-93fe-7d246f200009"),
            ("%7", "grace")
        ]
    );
}

/// The tmux formats spell the option names out; they must stay the options
/// dispatch writes, or tags are written and never read.
#[test]
fn the_owner_formats_read_the_options_dispatch_writes() {
    let owner = option_format(AGENT_OWNER_OPTION);
    let board = option_format(BOARD_WINDOW_OPTION);
    assert_eq!(OWNER_LISTING_FORMAT, format!("{board}\t{owner}"));
    assert!(AGENT_WINDOW_LISTING_FORMAT.contains(&format!("{board}\t{owner}")));
    assert!(OWNER_FILTER_PREFIX.contains(&owner));
}

#[test]
fn an_orphan_close_requires_an_unambiguous_window_or_confirmed_replacement() {
    let epic = EpicId(0x0194ed5b_f38a_71a7_93fe_7d246f200007);
    let name = test_tmux_window("ada");
    let ours = format!("@1\t%1\t\t{}\tada\n", WindowOwner::Epic(epic).tag());
    let other = "@2\t%2\t\tboard-orchestrator\tada\n";
    for (listing, settled) in [
        ("".to_owned(), true),
        (other.to_owned(), true),
        (format!("{other}{ours}"), false),
        (format!("{ours}{other}"), false),
        ("@1\t%1\t\t\tada\n".to_owned(), false),
        ("invalid".to_owned(), false),
    ] {
        let mock =
            MockProcessRunner::new(vec![MockProcessRunner::ok_with_stdout(listing.as_bytes())]);
        assert_eq!(
            close_orphaned_orchestrator(epic, &name, &mock).is_ok(),
            settled,
            "{listing:?}"
        );
        assert_eq!(mock.recorded_calls().len(), 1);
    }
}
