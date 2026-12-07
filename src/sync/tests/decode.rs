//! The decoder's refusals and soft-fails: a row that arrives from the shared
//! store either decodes to the domain value it stands for or is dropped under
//! the decode-failure policy (`docs/conventions.md`, "Unreadable values are
//! shown, never defaulted").
//!
//! Every board view is a function of `Vec<Task>` and `Vec<Epic>`, so these pin
//! the edges of that function. The happy path is exercised by every test that
//! writes through a memory-attached handle, which decodes through the same
//! code.

use crate::spacetime::bindings;
use crate::sync::decode;
use crate::sync::memory_caller::Mirror;

// ---------------------------------------------------------------------------
// The comparison
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// The sentinels, stated directly
// ---------------------------------------------------------------------------

/// `sort_order` is the deliberate exception: its zero is the top of a column,
/// so it stayed optional in the module and must not be sentinel-decoded.
#[test]
fn sort_order_zero_is_a_position_not_an_absence() {
    let mut row = blank_task();
    row.sort_order = Some(0);

    assert_eq!(decode::task(&row).unwrap().sort_order, Some(0));

    row.sort_order = None;
    assert_eq!(decode::task(&row).unwrap().sort_order, None);
}

// ---------------------------------------------------------------------------
// Refusals
// ---------------------------------------------------------------------------

/// A status this binary does not know fails the row.
///
/// The caller drops it, so a task written by a newer binary is MISSING from the
/// board rather than sitting on it under a plausible wrong status. The same
/// bargain `drop_undecodable` makes for every bulk read.
#[test]
fn an_unknown_enum_fails_the_row() {
    for (label, mutate) in [
        (
            "status",
            (|r: &mut bindings::Task| r.status = "teleported".into()) as fn(&mut bindings::Task),
        ),
        ("sub_status", |r| r.sub_status = "teleported".into()),
        ("tag", |r| r.tag = "teleported".into()),
        ("wrap_up_mode", |r| r.wrap_up_mode = "teleported".into()),
        ("url_type", |r| {
            r.url = "https://example.test/x".into();
            r.url_type = "teleported".into();
        }),
    ] {
        let mut row = blank_task();
        mutate(&mut row);
        let error = decode::task(&row).unwrap_err().to_string();
        assert!(
            error.contains("teleported"),
            "{label}: the refusal must name the value it could not read, got {error:?}"
        );
    }
}

/// An operator decision (task #16386): a row with a REMOVED status is dropped,
/// not mapped to done and not kept. It is skipped quietly, so a store holding
/// thousands of them does not fill the log, and it does not count as a decode
/// failure. `sync.allium`: `RowsWithARemovedStatusAreDropped`.
#[test]
fn a_row_with_a_removed_status_is_dropped_quietly() {
    let shared = crate::sync::SharedRows::new();

    let mut task = blank_task();
    task.status = "archived".into();
    shared.upsert_task(&task);
    assert!(shared.task(crate::models::TaskId(task.id)).is_none());

    let mut epic = blank_epic();
    epic.status = "archived".into();
    shared.upsert_epic(&epic);
    assert!(shared.epic(crate::models::EpicId(epic.id)).is_none());
}

/// A removed status is not a decode failure: it must not move the counter that
/// says a board is quietly losing real rows.
#[test]
fn a_removed_status_does_not_count_as_a_decode_failure() {
    let shared = crate::sync::SharedRows::new();
    let before = crate::sync::decode_fallback_count();
    let mut task = blank_task();
    task.status = "archived".into();
    for _ in 0..50 {
        shared.upsert_task(&task);
    }
    // Other tests may bump the counter concurrently, but none of them can
    // account for fifty; one per archived row would.
    assert!(crate::sync::decode_fallback_count() - before < 50);
}

/// The rule is one predicate, shared with the import: anything not on the
/// removed list is still refused with a warning.
#[test]
fn only_listed_statuses_count_as_removed() {
    assert!(crate::models::is_removed_status("archived"));
    for live in ["backlog", "running", "review", "done", "teleported", ""] {
        assert!(!crate::models::is_removed_status(live), "{live:?}");
    }
    let shared = crate::sync::SharedRows::new();
    let mut task = blank_task();
    task.status = "teleported".into();
    shared.upsert_task(&task);
    assert!(shared.task(crate::models::TaskId(task.id)).is_none());
}

/// A url without its type, or the reverse, is a row the application cannot
/// produce. Coercing it to `None` would hide a corrupt row behind a card that
/// looks merely un-linked.
#[test]
fn a_half_written_url_fails_the_row() {
    let mut row = blank_task();
    row.url = "https://example.test/pull/1".into();
    assert!(decode::task(&row).is_err());

    let mut row = blank_task();
    row.url_type = "pr".into();
    assert!(decode::task(&row).is_err());
}

/// A malformed window name is dropped rather than refused: the card is worth
/// drawing without it, and refusing would take the task off the board over a
/// cosmetic field.
#[test]
fn a_malformed_tmux_window_is_dropped_not_refused() {
    // A pane id, which `TmuxWindow` refuses: it bypasses name resolution in
    // tmux, so it is not a window name.
    let mut row = blank_task();
    row.tmux_window = "%3".into();

    let decoded = decode::task(&row).expect("the row must still decode");
    assert_eq!(decoded.tmux_window, None);
    assert_eq!(decoded.title, "Blank");
}

/// An unknown feed role or origin fails the epic, as any unknown enum does
/// (core.allium: "Storage Boundary Validation"): read as an ordinary epic, a
/// feed epic would lose its routing with nothing to say so.
#[test]
fn an_unknown_feed_role_or_origin_fails_the_epic() {
    let mut row = blank_epic();
    row.feed_role = "teleported".into();
    let error = decode::epic(&row).unwrap_err().to_string();
    assert!(error.contains("feed_role"), "{error}");

    let mut row = blank_epic();
    row.origin = "teleported".into();
    let error = decode::epic(&row).unwrap_err().to_string();
    assert!(error.contains("origin"), "{error}");
}

/// An unparseable required timestamp fails the row. There is no sensible
/// default for "when was this created", and a card sorted by a made-up date is
/// a card in the wrong place.
#[test]
fn an_unparseable_timestamp_fails_the_row() {
    let mut row = blank_task();
    row.created_at = "yesterday".into();

    assert!(decode::task(&row)
        .unwrap_err()
        .to_string()
        .contains("created_at"));
}

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

/// A minimal valid row: every sentinel at its absent value.
fn blank_task() -> bindings::Task {
    bindings::Task {
        id: 1,
        title: "Blank".into(),
        repo_path: "/repo".into(),
        created_at: "2026-09-18 10:00:00".into(),
        updated_at: "2026-09-18 10:00:00".into(),
        labels: String::new(),
        owner: String::new(),
        ..dispatch_spacetime_module::blank_task().mirror()
    }
}

fn blank_epic() -> bindings::Epic {
    bindings::Epic {
        id: 1,
        title: "Blank".into(),
        created_at: "2026-09-18 10:00:00".into(),
        updated_at: "2026-09-18 10:00:00".into(),
        ..dispatch_spacetime_module::blank_epic().mirror()
    }
}

/// `DeleteEpicRefused` (epics.allium): a dropped task is remembered by id and
/// epic, so the delete pre-check can still count it in the subtree. A later
/// good copy or a removal forgets it.
#[test]
fn an_undecodable_task_is_remembered_against_its_epic_until_replaced_or_removed() {
    use crate::models::{EpicId, TaskId};
    let shared = crate::sync::SharedRows::new();
    let mut task = blank_task();
    task.epic_id = 7;
    task.status = "teleported".into();
    shared.upsert_task(&task);
    assert_eq!(
        shared.undecodable_task_ids_for_epic(EpicId(7)),
        vec![TaskId(task.id)]
    );
    assert!(shared.undecodable_task_ids_for_epic(EpicId(8)).is_empty());

    task.status = "done".into();
    shared.upsert_task(&task);
    assert!(shared.undecodable_task_ids_for_epic(EpicId(7)).is_empty());

    task.status = "teleported".into();
    shared.upsert_task(&task);
    shared.remove_task(TaskId(task.id));
    assert!(shared.undecodable_task_ids_for_epic(EpicId(7)).is_empty());
}

/// `spacetime-seed.allium: SharedTable`: `visibility` and `workspace_id` are
/// dead columns that no reader looks at, so whatever an old row holds there,
/// an unknown value included, the row decodes.
#[test]
fn a_dead_visibility_or_workspace_column_never_fails_the_row() {
    let mut epic = blank_epic();
    epic.visibility = "secret".into();
    epic.workspace_id = 9;
    assert!(decode::epic(&epic).is_ok());

    let package = bindings::WorkPackage {
        id: 1,
        title: "Blank".into(),
        visibility: "private".into(),
        workspace_id: 9,
        created_at: "2026-09-18 10:00:00".into(),
        updated_at: "2026-09-18 10:00:00".into(),
        ..dispatch_spacetime_module::blank_work_package().mirror()
    };
    assert!(decode::work_package(&package).is_ok());
}

fn agent_row() -> bindings::Agent {
    bindings::Agent {
        id: 4,
        task_id: 9,
        name: "ada".into(),
        host: "host-a".into(),
        start_mode: "research".into(),
        state: "ended".into(),
        started_at: "2026-10-16 10:00:00.000".into(),
        ended_at: "2026-10-16 11:00:00.000".into(),
        end_reason: "worktree_gone".into(),
        tmux_window: String::new(),
        last_pre_tool_use_at: String::new(),
        last_notification_at: String::new(),
        live_subagents: 0,
        stop_pending: false,
        stop_pending_at: String::new(),
        background_shells: 0,
        background_workflows: 0,
        background_monitors: 0,
        background_mcp_tasks: 0,
        session_busy: false,
        window_launch: 0,
    }
}

/// agents A1: an agent row decodes field for field, `""` reading as absent.
#[test]
fn an_agent_row_decodes_with_its_vocabulary() {
    use crate::models::{AgentEndReason, AgentState, DispatchMode, TaskId};
    let agent = decode::agent(&agent_row()).unwrap();
    assert_eq!(agent.task_id, TaskId(9));
    assert_eq!(agent.name, "ada");
    assert_eq!(agent.start_mode, Some(DispatchMode::Research));
    assert_eq!(agent.state, AgentState::Ended);
    assert_eq!(agent.end_reason, Some(AgentEndReason::WorktreeGone));
    assert!(agent.ended_at.is_some());
    assert_eq!(agent.tmux_window, None);
    assert!(!agent.is_current() && !agent.is_live());

    let current = decode::agent(&bindings::Agent {
        state: "current".into(),
        ended_at: String::new(),
        end_reason: String::new(),
        tmux_window: "task-9".into(),
        ..agent_row()
    })
    .unwrap();
    assert_eq!(current.end_reason, None);
    assert!(current.is_live());
}

/// A `stop_pending_at` that does not parse fails the agent row: read as
/// absent, the background wait it times would never expire.
#[test]
fn an_agent_with_an_unparseable_stop_pending_at_fails() {
    let row = bindings::Agent {
        stop_pending: true,
        stop_pending_at: "soon".into(),
        ..agent_row()
    };
    let error = decode::agent(&row).unwrap_err().to_string();
    assert!(error.contains("stop_pending_at"), "{error}");
}

/// The `tmux_window` soft-fail is for agent and request rows only: an
/// orchestrator read as windowless reads as not live, and the board would
/// start a second session (core.allium, "Storage Boundary Validation").
#[test]
fn an_orchestrator_with_a_malformed_window_fails() {
    let row = bindings::Orchestrator {
        id: 3,
        epic_id: 9,
        host: "host-a".into(),
        name: "kwame".into(),
        tmux_window: "%3".into(),
        started_at: "2026-10-16 10:00:00.000".into(),
        restarted_once: false,
        session_died: false,
        last_turn_at: String::new(),
    };
    let error = decode::orchestrator(&row).unwrap_err().to_string();
    assert!(error.contains("tmux_window"), "{error}");

    let named = bindings::Orchestrator {
        tmux_window: "orch-9".into(),
        ..row
    };
    assert!(decode::orchestrator(&named).unwrap().tmux_window.is_some());
}

fn repo_path_row(default_wrap_up_mode: &str) -> bindings::RepoPath {
    bindings::RepoPath {
        id: 2,
        path: "/repo".into(),
        last_used: "2026-10-16 10:00:00".into(),
        verify_command: String::new(),
        host: "host-a".into(),
        github_path: String::new(),
        default_wrap_up_mode: default_wrap_up_mode.into(),
    }
}

/// An unknown default wrap-up mode fails the saved path rather than reading
/// as "no default", and the board lists it.
#[test]
fn a_repo_path_with_an_unknown_default_wrap_up_mode_fails() {
    let error = decode::repo_path(&repo_path_row("teleported"))
        .unwrap_err()
        .to_string();
    assert!(error.contains("teleported"), "{error}");
    assert_eq!(
        decode::repo_path(&repo_path_row(""))
            .unwrap()
            .default_wrap_up_mode,
        None
    );

    let shared = crate::sync::SharedRows::new();
    shared.upsert_repo_path(&repo_path_row("rebase"));
    shared.upsert_repo_path(&bindings::RepoPath {
        verify_command: "cargo test".into(),
        ..repo_path_row("teleported")
    });
    assert!(shared.repo_paths().is_empty());
    let error = shared
        .verify_command("/repo", "host-a")
        .expect_err("an unreadable row's verify command is not \"none\"")
        .to_string();
    assert!(error.contains("teleported"), "{error}");
    assert!(shared
        .unreadable_rows()
        .iter()
        .any(|r| r.kind == crate::models::row_kind::REPO_PATH && r.key == "2"));
    shared.upsert_repo_path(&repo_path_row("rebase"));
    assert_eq!(shared.repo_paths(), vec!["/repo".to_string()]);
    assert_eq!(shared.verify_command("/repo", "host-a").unwrap(), None);
    assert!(shared.unreadable_rows().is_empty());
}

/// A state, start mode or end reason this binary does not know fails the row
/// rather than being guessed.
#[test]
fn an_agent_row_with_unknown_vocabulary_fails() {
    for row in [
        bindings::Agent {
            state: "paused".into(),
            ..agent_row()
        },
        bindings::Agent {
            start_mode: "resume".into(),
            ..agent_row()
        },
        bindings::Agent {
            end_reason: "crashed".into(),
            ..agent_row()
        },
    ] {
        assert!(decode::agent(&row).is_err(), "{row:?}");
    }
}
