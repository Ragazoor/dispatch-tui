use super::*;

/// The store's spelling of "absent", named so the assertions below read as
/// the domain statements they are rather than as bare literals. See
/// "Absence is a sentinel, not a null" in this file's header.
const NO_EPIC: u128 = 0;
const NO_OWNER: &str = "";

/// `spacetime-seed.allium: StoreRefusesUnknownStatus`. The module is the
/// one layer no client can bypass, so it names the four statuses it
/// holds and refuses the rest, `archived` included.
/// `work-packages.allium: OneLinkPerPackageAndItem` rests on this key: a
/// task and an epic sharing an id are different items, so the kind is
/// part of it.
#[test]
fn a_work_package_link_key_names_package_kind_and_item() {
    assert_eq!(
        work_package_link_id(1, WORK_PACKAGE_ITEM_TASK, 3),
        "1/task/3"
    );
    assert_ne!(
        work_package_link_id(1, WORK_PACKAGE_ITEM_TASK, 3),
        work_package_link_id(1, WORK_PACKAGE_ITEM_EPIC, 3)
    );
}

#[test]
fn the_four_known_statuses_are_accepted() {
    for status in ["backlog", "running", "review", "done"] {
        assert!(validate_status("task", 1, status).is_ok(), "{status}");
    }
}

#[test]
fn the_retired_archived_status_is_refused_naming_status_and_id() {
    let why = validate_status("epic", 100, "archived").unwrap_err();
    assert!(why.contains("archived"), "{why}");
    let id = why.split_whitespace().nth(1).unwrap().trim_end_matches(':');
    assert_eq!(spacetimedb::Uuid::parse_str(id).unwrap().as_u128(), 100);
    assert!(why.contains("epic"), "{why}");
}

#[test]
fn an_empty_or_misspelled_status_is_refused() {
    for status in ["", "Done", "in_progress", " done"] {
        assert!(validate_status("task", 1, status).is_err(), "{status:?}");
    }
}

/// A task with no epic sits on somebody's user board, and the row has to
/// say whose. Nothing else in it can answer.
#[test]
fn an_epicless_task_needs_an_owner() {
    assert!(validate_task_ownership(NO_EPIC, NO_OWNER).is_err());
    assert!(validate_task_ownership(NO_EPIC, "user-1").is_ok());
}

/// The other arm, and the one that is easy to leave out: an owner on a task
/// that already has an epic is REJECTED, not ignored. Two answers to
/// "whose board is this?" place the same card on two boards, and neither
/// reader looks wrong locally.
#[test]
fn an_epic_task_must_not_carry_an_owner() {
    assert!(validate_task_ownership(7, "user-1").is_err());
    assert!(validate_task_ownership(7, NO_OWNER).is_ok());
}

/// Whitespace is not an identity either.
///
/// The empty string is the sentinel, so the first assertion is really about
/// the sentinel doing its job. The second is the one that earns its keep: a
/// space passes every test for presence — non-empty, non-sentinel — while
/// answering nothing.
#[test]
fn an_empty_owner_is_not_an_owner() {
    assert!(validate_task_ownership(NO_EPIC, "").is_err());
    assert!(validate_task_ownership(NO_EPIC, "   ").is_err());
}

/// The message names which arm failed. A seeding run that trips this is
/// reading a snapshot taken before the field existed, and "invalid task"
/// would leave the operator no way to tell which of the two arms to fix.
#[test]
fn the_refusal_says_which_arm_failed() {
    let missing = validate_task_ownership(NO_EPIC, NO_OWNER).unwrap_err();
    assert!(missing.contains("no epic"), "{missing}");

    let surplus = validate_task_ownership(7, "user-1").unwrap_err();
    let id = surplus.split_once("epic ").unwrap().1.split_whitespace().next().unwrap();
    assert_eq!(spacetimedb::Uuid::parse_str(id).unwrap().as_u128(), 7);
    assert_ne!(missing, surplus);
}

#[test]
fn model_lookup_refusals_name_the_missing_or_repeated_epic() {
    let task = Task { epic_id: 7, ..blank_task() };
    for parent in [None, Some((7, String::new()))] {
        let why = with_epic_model_default(task.clone(), |_| parent.clone()).unwrap_err();
        let id = why.split_once("epic ").unwrap().1.split_whitespace().next().unwrap();
        assert_eq!(spacetimedb::Uuid::parse_str(id).unwrap().as_u128(), 7);
    }
}

// -----------------------------------------------------------------
// Epic status derivation (epics.allium: EpicStatusRecalculation)
// -----------------------------------------------------------------

fn children(statuses: &[&str]) -> Vec<String> {
    statuses.iter().map(|s| (*s).to_string()).collect()
}

#[test]
fn only_ephemeral_epics_with_children_can_finish_automatically() {
    for current in ["backlog", "running", "review", "done"] {
        assert_eq!(derive_epic_status(current, true, &[]), None);
        let all_done = children(&["done", "done"]);
        assert_eq!(derive_epic_status(current, true, &all_done), (current != DONE).then_some(DONE));
        assert_eq!(derive_epic_status(current, true, &children(&["unknown"])), None);
        assert_eq!(derive_epic_status(current, true, &children(&["review"])), (current == DONE).then_some(BACKLOG));
    }
}

#[test]
fn only_backlog_can_be_derived_from_the_entire_subtree() {
    for current in ["backlog", "running", "review", "done"] {
        for statuses in [children(&[]), children(&["done", "done"])] {
            let expected = matches!(current, "running" | "review").then_some("backlog");
            assert_eq!(derive_epic_status(current, false, &statuses), expected);
        }
        let open = children(&["done", "running"]);
        assert_eq!(derive_epic_status(current, false, &open), (current == "done").then_some("backlog"));
        assert_eq!(derive_epic_status(current, false, &children(&["done", "quantum"])), None);
    }
}

// -----------------------------------------------------------------
// Patches reach every field
// -----------------------------------------------------------------
//
// THE GUARANTEE `apply_patch!` DOES NOT GIVE. Leaving a name out of an
// invocation compiles: the patch field is `pub`, so there is no dead-field
// warning, and that column just silently stops being patchable. Nothing
// else in the suite would notice — a patch reducer that ignores one field
// still returns Ok. So each of these builds a patch with EVERY field set to
// a value the blank row does not hold, applies it, and asserts the blank is
// gone everywhere. A column added to the struct and forgotten in the macro
// fails here.

/// A distinctive value for every `String` field, so "unchanged" is
/// unmistakable.
const MARK: &str = "patched";

#[test]
fn every_field_of_a_task_patch_reaches_the_row() {
    let mut row = blank_task();
    row.id = 7;
    let before = row.clone();

    let patch = TaskPatch {
        title: Some(MARK.into()),
        description: Some(MARK.into()),
        repo_path: Some(MARK.into()),
        status: Some(DONE.into()),
        worktree: Some(MARK.into()),
        tmux_window: Some(MARK.into()),
        plan_path: Some(MARK.into()),
        epic_id: Some(9),
        sub_status: Some(MARK.into()),
        tag: Some(MARK.into()),
        sort_order: Some(Some(3)),
        base_branch: Some(MARK.into()),
        external_id: Some(MARK.into()),
        labels: Some("[\"x\"]".into()),
        last_pre_tool_use_at: Some(MARK.into()),
        last_notification_at: Some(MARK.into()),
        wrap_up_mode: Some(MARK.into()),
        url: Some(MARK.into()),
        url_type: Some(MARK.into()),
        pr_learnings_gate_shown_at: Some(MARK.into()),
        auto_run_plan: Some(true),
        live_subagents: Some(2),
        stop_pending: Some(true),
        stop_pending_at: Some(MARK.into()),
        last_peer_message_sent_at: Some(MARK.into()),
        last_peer_message_received_at: Some(MARK.into()),
        phoenix: Some(true),
        owner: Some(MARK.into()),
        completed_at: Some(MARK.into()),
        schedule: Some("0 9 * * 1".into()),
        model: Some(MARK.into()),
        code_mode_off: Some(true),
    };
    let session = patch.clone();
    apply_task_patch(&mut row, patch);

    // The id is not patchable and must be untouched.
    assert_eq!(row.id, before.id);
    // Everything else moved, but the six session facts: those are the
    // current agent's since A4 and `patch_task` applies them there.
    assert_eq!(row.tmux_window, "");
    assert_eq!(row.last_pre_tool_use_at, "");
    assert_eq!(row.last_notification_at, "");
    assert_eq!(row.live_subagents, 0);
    assert!(!row.stop_pending);
    assert_eq!(row.stop_pending_at, "");
    let agent = apply_session_patch(blank_agent(), &session);
    assert_eq!(agent.tmux_window, MARK);
    assert_eq!(agent.last_pre_tool_use_at, MARK);
    assert_eq!(agent.last_notification_at, MARK);
    assert_eq!(agent.live_subagents, 2);
    assert!(agent.stop_pending);
    assert_eq!(agent.stop_pending_at, MARK);
    assert_eq!(row.title, MARK);
    assert_eq!(row.description, MARK);
    assert_eq!(row.repo_path, MARK);
    assert_eq!(row.status, DONE);
    assert_eq!(row.worktree, MARK);
    assert_eq!(row.plan_path, MARK);
    assert_eq!(row.epic_id, 9);
    assert_eq!(row.sub_status, MARK);
    assert_eq!(row.tag, MARK);
    assert_eq!(row.model, MARK);
    assert!(row.code_mode_off);
    assert_eq!(row.sort_order, Some(3));
    assert_eq!(row.base_branch, MARK);
    assert_eq!(row.external_id, MARK);
    assert_eq!(row.labels, "[\"x\"]");
    assert_eq!(row.wrap_up_mode, MARK);
    assert_eq!(row.url, MARK);
    assert_eq!(row.url_type, MARK);
    assert_eq!(row.pr_learnings_gate_shown_at, MARK);
    assert!(row.auto_run_plan);
    assert_eq!(row.last_peer_message_sent_at, MARK);
    assert_eq!(row.last_peer_message_received_at, MARK);
    assert!(row.phoenix);
    assert_eq!(row.host, before.host, "a patch has no host");
    assert_eq!(row.owner, MARK);
    assert_eq!(row.completed_at, MARK);
    // created_at/updated_at are not patch fields; the reducer stamps them.
    assert_eq!(row.created_at, before.created_at);
    // Nor is the schedule: `patch_task` applies it through `apply_schedule`,
    // which can refuse and moves `next_due` and `schedule_error` with it.
    assert_eq!(row.schedule, "");
}

#[test]
fn every_field_of_an_epic_patch_reaches_the_row() {
    let mut row = blank_epic();
    row.id = 7;

    apply_epic_patch(
        &mut row,
        EpicPatch {
            title: Some(MARK.into()),
            description: Some(MARK.into()),
            status: Some(DONE.into()),
            plan_path: Some(MARK.into()),
            sort_order: Some(Some(3)),
            parent_epic_id: Some(9),
            feed_command: Some(MARK.into()),
            feed_interval_secs: Some(60),
            group_by_repo: Some(true),
            feed_role: Some(MARK.into()),
            origin: Some(MARK.into()),
            feed_append_only: Some(true),
            completed_at: Some(MARK.into()),
            orchestrator_model: Some(MARK.into()),
            default_task_model: Some(MARK.into()),
            ephemeral: Some(true),
            board_orchestrator_edit: None,
            board_close_reason: None,
        },
    );

    assert_eq!(row.id, 7);
    assert_eq!(row.title, MARK);
    assert_eq!(row.description, MARK);
    assert_eq!(row.status, DONE);
    assert_eq!(row.plan_path, MARK);
    assert_eq!(row.sort_order, Some(3));
    assert_eq!(row.parent_epic_id, 9);
    assert_eq!(row.feed_command, MARK);
    assert_eq!(row.feed_interval_secs, 60);
    assert!(row.group_by_repo);
    assert_eq!(row.feed_role, MARK);
    assert_eq!(row.origin, MARK);
    assert!(row.feed_append_only);
    assert_eq!(row.completed_at, MARK);
    assert_eq!(row.orchestrator_model, MARK);
    assert_eq!(row.default_task_model, MARK);
    assert!(row.ephemeral);
}

/// The other half: an EMPTY patch changes nothing at all. Without this, a
/// macro arm that wrote unconditionally would pass the tests above.
#[test]
fn an_empty_patch_changes_no_field() {
    let mut row = blank_task();
    row.title = "original".into();
    row.epic_id = 4;
    row.host = "host-a".into();
    let before = row.clone();

    apply_task_patch(&mut row, TaskPatch::default());

    assert_eq!(row.title, before.title);
    assert_eq!(row.epic_id, before.epic_id);
    assert_eq!(row.host, before.host);
    assert_eq!(row.status, before.status);
    assert_eq!(row.sort_order, before.sort_order);
}

// -----------------------------------------------------------------
// Timestamps
// -----------------------------------------------------------------

/// The store's instant, in SQLite's spelling.
///
/// Every timestamp column in this module is TEXT in the format the SQLite
/// side writes, because the two stores' rows have to compare equal — the
/// schema parity test and the seed round-trip both depend on it. A format
/// that drifted by one character would pass every test that reads a
/// timestamp back through the same parser and fail the one that compares
/// stores.
#[test]
fn a_timestamp_is_formatted_the_way_sqlite_writes_one() {
    // 2026-09-19T12:34:56.789Z
    assert_eq!(
        format_timestamp_micros(1_789_821_296_789_000),
        "2026-09-19 12:34:56.789"
    );
}

/// Milliseconds, always three of them, padded. A truncating formatter that
/// dropped a trailing zero would sort wrong as text, which is exactly how
/// the Done column reads these.
#[test]
fn the_milliseconds_are_always_three_digits() {
    assert_eq!(
        format_timestamp_micros(1_789_821_296_700_000),
        "2026-09-19 12:34:56.700"
    );
    assert_eq!(
        format_timestamp_micros(1_789_821_296_000_000),
        "2026-09-19 12:34:56.000"
    );
}

/// Sub-millisecond precision is dropped rather than rounded, matching the
/// SQLite side's `trunc_subsecs(3)`.
#[test]
fn sub_millisecond_precision_is_truncated() {
    assert_eq!(
        format_timestamp_micros(1_789_821_296_789_999),
        "2026-09-19 12:34:56.789"
    );
}

// -----------------------------------------------------------------
// completed_at
// -----------------------------------------------------------------

/// Only the transition INTO done stamps it, mirroring tasks.allium's
/// ConfirmDone.
#[test]
fn only_entering_done_stamps_a_completion() {
    assert!(stamps_completion("backlog", "done"));
    assert!(!stamps_completion("done", "backlog"));
    assert!(!stamps_completion("backlog", "running"));
}

/// The regression does not clear it. `completed_at` records the last
/// completion and a reopening does not unmake one.
#[test]
fn a_regression_does_not_clear_the_completion() {
    assert!(!stamps_completion("done", "backlog"));
}

/// A blank task is the row `burn_id_sequence` throws away and the row
/// `probe_generated_task_id` writes. It must satisfy the invariant or
/// neither works: a blank has no epic, so it needs an owner. This is what
/// makes SCRATCH_OWNER load-bearing rather than decorative.
#[test]
fn the_blank_task_the_burn_throws_away_satisfies_the_invariant() {
    let blank = blank_task();
    assert!(validate_task_ownership(blank.epic_id, &blank.owner).is_ok());
}

/// `core.allium: DefaultSubStatusPerStatus`, `tasks.allium: SubStatusAutoreset`:
/// a patch that moves `status` and names no `sub_status` resets it to the new
/// status's default, so an MCP `update_tasks(status = review)` on a running
/// task cannot leave the illegal pair (review, active).
#[test]
fn a_status_move_without_a_sub_status_resets_it_to_the_default() {
    for (from, from_sub, to, expected) in [
        ("running", "active", "review", "awaiting_review"),
        ("review", "approved", "running", "active"),
        ("running", "needs_input", "backlog", "none"),
        ("review", "conflict", "done", "none"),
        ("backlog", "none", "running", "active"),
    ] {
        let mut row = Task {
            status: from.into(),
            sub_status: from_sub.into(),
            ..blank_task()
        };
        let patch = TaskPatch {
            status: Some(to.into()),
            ..TaskPatch::default()
        };
        apply_task_patch(&mut row, patch);
        assert_eq!(row.sub_status, expected, "{from}/{from_sub} -> {to}");
    }
}

/// A named sub-status wins over the reset.
#[test]
fn a_named_sub_status_wins_over_the_reset() {
    let mut row = Task {
        status: "running".into(),
        sub_status: "active".into(),
        ..blank_task()
    };
    let patch = TaskPatch {
        status: Some("review".into()),
        sub_status: Some("changes_requested".into()),
        ..TaskPatch::default()
    };
    apply_task_patch(&mut row, patch);
    assert_eq!(row.sub_status, "changes_requested");
}

/// A patch that repeats the current status is no move: the editor sends the
/// status on every save, and that must not clear a `needs_input`.
#[test]
fn a_repeated_status_keeps_the_sub_status() {
    let mut row = Task {
        status: "running".into(),
        sub_status: "needs_input".into(),
        ..blank_task()
    };
    let patch = TaskPatch {
        status: Some("running".into()),
        ..TaskPatch::default()
    };
    apply_task_patch(&mut row, patch);
    assert_eq!(row.sub_status, "needs_input");
}

#[test]
fn an_unknown_managed_role_has_no_title() {
    assert_eq!(managed_role_title(ROLE_CVE), Ok("CVE"));
    assert!(managed_role_title("nope").is_err());
}

/// `feeds.allium: UpsertFeedTasks`' stale split: only a backlog task never
/// kept goes; a kept card moved back to backlog stays.
#[test]
fn only_an_untouched_backlog_task_is_deleted_when_its_item_leaves() {
    let task = |status: &str, left_feed: bool| Task {
        status: status.into(),
        left_feed,
        ..blank_task()
    };
    assert!(left_feed_is_deleted(&task("backlog", false)));
    assert!(!left_feed_is_deleted(&task("backlog", true)), "kept, then moved back");
    assert!(!left_feed_is_deleted(&task("review", false)));
    assert!(!left_feed_is_deleted(&task("done", true)));
}

/// `feeds.allium: KeepWorkedOnFeedTask`'s decision, all four cases.
#[test]
fn a_task_that_left_its_feed_moves_to_done_only_from_running_or_review() {
    let task = |status: &str, left_feed: bool| Task {
        status: status.into(),
        left_feed,
        ..blank_task()
    };
    assert_eq!(left_feed_moves_to_done(&task("running", false)), Some(true));
    assert_eq!(left_feed_moves_to_done(&task("review", false)), Some(true));
    assert_eq!(left_feed_moves_to_done(&task("done", false)), Some(false), "marked only");
    assert_eq!(left_feed_moves_to_done(&task("done", true)), None, "nothing to write");
    // A kept task someone resumed is running again with left_feed still set:
    // the feed never closes it a second time.
    assert_eq!(left_feed_moves_to_done(&task("running", true)), None, "resumed");
    assert_eq!(left_feed_moves_to_done(&task("review", true)), None, "resumed");
}
