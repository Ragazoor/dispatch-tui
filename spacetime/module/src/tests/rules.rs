use super::*;
use std::collections::HashMap;

// Which pairs are legal is pinned pair by pair by the board's model tests
// (`src/models/tasks/model_tests.rs`), which read the board's `SubStatus`
// spellings through `validate_sub_status`; here, only the refusal's wording.

/// The wording reaches MCP callers unchanged from the service that used to
/// produce it.
#[test]
fn an_illegal_sub_status_is_refused_naming_both_values() {
    assert_eq!(
        validate_sub_status("backlog", "active").unwrap_err(),
        "sub_status 'active' is not valid for status 'backlog'"
    );
}

#[test]
fn an_unknown_sub_status_is_refused() {
    assert!(validate_sub_status("running", "bogus").is_err());
}

fn chain(edges: &[(i64, i64)]) -> impl Fn(i64) -> Option<i64> {
    let map: HashMap<i64, i64> = edges.iter().copied().collect();
    move |id| map.get(&id).copied()
}

const CYCLE: &str = "Setting this parent would create a cycle in the epic hierarchy";

#[test]
fn an_epic_cannot_be_its_own_parent() {
    assert_eq!(validate_epic_parent(1, 1, chain(&[])).unwrap_err(), CYCLE);
}

#[test]
fn an_epic_cannot_move_under_its_own_descendant() {
    // 3 -> 2 -> 1: moving 1 under 3 closes the loop.
    let parents = chain(&[(3, 2), (2, 1)]);
    assert_eq!(validate_epic_parent(1, 3, parents).unwrap_err(), CYCLE);
}

#[test]
fn an_epic_can_move_under_an_unrelated_epic() {
    assert!(validate_epic_parent(1, 3, chain(&[(3, 2)])).is_ok());
}

/// A stored `parent_epic_id` of 0 is a root, not epic 0.
#[test]
fn a_zero_parent_ends_the_walk() {
    assert!(validate_epic_parent(1, 3, chain(&[(3, 0), (0, 1)])).is_ok());
}

#[test]
fn a_walk_that_meets_an_existing_loop_terminates_and_refuses() {
    // 2 <-> 3 already loop; moving 1 under 2 must not spin forever, and must
    // not be waved through once the hop cap is spent: the answer is the cycle
    // error, not Ok.
    let parents = chain(&[(2, 3), (3, 2)]);
    assert_eq!(validate_epic_parent(1, 2, parents).unwrap_err(), CYCLE);
}

fn task_with(status: &str, sub_status: &str) -> Task {
    Task {
        id: 1,
        status: status.into(),
        sub_status: sub_status.into(),
        ..blank_task()
    }
}

#[test]
fn a_write_that_moves_the_sub_status_to_an_illegal_one_is_refused() {
    let prior = task_with("backlog", "none");
    let row = task_with("backlog", "approved");
    assert_eq!(
        check_sub_status_write(Some(&prior), &row).unwrap_err(),
        "sub_status 'approved' is not valid for status 'backlog'"
    );
}

#[test]
fn a_write_that_moves_the_sub_status_to_a_legal_one_passes() {
    let prior = task_with("running", "active");
    let row = task_with("running", "stale");
    assert!(check_sub_status_write(Some(&prior), &row).is_ok());
}

#[test]
fn a_write_that_leaves_the_sub_status_alone_is_not_judged() {
    // A row already holding an odd pair stays writable for its other fields.
    let prior = task_with("backlog", "approved");
    let row = Task {
        title: "renamed".into(),
        ..prior.clone()
    };
    assert!(check_sub_status_write(Some(&prior), &row).is_ok());
}

#[test]
fn an_insert_is_judged_on_its_pair_alone() {
    assert!(check_sub_status_write(None, &task_with("backlog", "approved")).is_err());
    assert!(check_sub_status_write(None, &task_with("backlog", "none")).is_ok());
}

#[test]
fn a_task_patch_naming_epic_id_is_refused() {
    let row = task_with("backlog", "none");
    let patch = TaskPatch {
        epic_id: Some(7),
        ..TaskPatch::default()
    };
    assert!(check_task_patch(&row, &patch)
        .unwrap_err()
        .contains("set_task_epic"));
}

#[test]
fn a_task_patch_naming_owner_is_refused() {
    let row = task_with("backlog", "none");
    let patch = TaskPatch {
        owner: Some("x".into()),
        ..TaskPatch::default()
    };
    assert!(check_task_patch(&row, &patch)
        .unwrap_err()
        .contains("owner"));
}

fn subtree(edges: &[(i64, i64)]) -> impl Fn(i64) -> Vec<i64> {
    let edges = edges.to_vec();
    move |id| {
        edges
            .iter()
            .filter(|(parent, _)| *parent == id)
            .map(|(_, child)| *child)
            .collect()
    }
}

#[test]
fn a_subtree_within_the_depth_cap_is_not_too_deep() {
    assert!(!subtree_exceeds_depth(1, subtree(&[(1, 2), (2, 3)]), 2));
}

#[test]
fn a_subtree_below_the_depth_cap_is_too_deep() {
    assert!(subtree_exceeds_depth(1, subtree(&[(1, 2), (2, 3)]), 1));
}

#[test]
fn a_looping_subtree_terminates() {
    assert!(!subtree_exceeds_depth(1, subtree(&[(1, 2), (2, 1)]), 64));
}

#[test]
fn append_only_is_refused_with_grouping_or_a_feed_role() {
    assert!(validate_feed_append_only(true, true, "none").is_err());
    assert!(validate_feed_append_only(true, false, "reviews").is_err());
    assert!(validate_feed_append_only(true, false, "none").is_ok());
    assert!(validate_feed_append_only(false, true, "reviews").is_ok());
}

#[test]
fn the_append_only_refusal_says_what_to_do_instead() {
    let why = validate_feed_append_only(true, true, "none").unwrap_err();
    assert!(
        why.starts_with("feed_append_only cannot be combined"),
        "{why}"
    );
    assert!(why.contains("one flat append-only epic per repo"), "{why}");
}

#[test]
fn only_a_grouped_non_feed_epic_auto_groups() {
    assert!(can_auto_group(true, ""));
    assert!(!can_auto_group(true, "gh pr list"));
    assert!(!can_auto_group(false, ""));
}

#[test]
fn a_repo_group_is_named_after_the_final_path_component() {
    assert_eq!(repo_name_from_path("/home/u/dispatch"), "dispatch");
    assert_eq!(repo_name_from_path("/home/u/dispatch/"), "dispatch");
    assert_eq!(repo_name_from_path(""), "other");
    assert_eq!(repo_name_from_path("/"), "other");
}

fn sig(names: &[&str]) -> Vec<String> {
    names.iter().map(|s| s.to_string()).collect()
}

/// `feeds.allium: RouteSignals`. Total, first match wins.
#[test]
fn signals_route_by_first_match() {
    let cases: &[(&[&str], &str)] = &[
        (&["direct-request"], ROLE_MY_REVIEWS),
        (&["team-request"], ROLE_TEAM_REVIEWS),
        (&["reviewed"], ROLE_MY_REVIEWS),
        (&["commented"], ROLE_MY_REVIEWS),
        (&["author-bot"], ROLE_BOTS),
        // engagement beats the bot rule
        (&["reviewed", "author-bot"], ROLE_MY_REVIEWS),
        // but the user's own comment on their own PR is not engagement
        (&["commented", "author-me", "author-bot"], ROLE_BOTS),
        (&["team-request", "reviewed"], ROLE_MY_REVIEWS),
        (&[], ROLE_MY_REVIEWS),
        (&["org-review"], ROLE_MY_REVIEWS),
        (&["org-review", "author-bot"], ROLE_BOTS),
        (&["org-review", "author-bot", "reviewed"], ROLE_MY_REVIEWS),
    ];
    for (signals, role) in cases {
        assert_eq!(route_signals(&sig(signals)), *role, "{signals:?}");
    }
}

/// `feeds.allium: ExcludeFromReviews`.
#[test]
fn own_authored_and_settled_approved_prs_are_excluded() {
    let others = [
        "direct-request",
        "team-request",
        "reviewed",
        "commented",
        "author-bot",
        "org-review",
    ];
    assert!(!excluded_from_reviews(&[]));
    assert!(excluded_from_reviews(&sig(&["author-me"])));
    for s in others.iter().chain(["approved"].iter()) {
        assert!(
            !excluded_from_reviews(&sig(&[s])) || *s == "approved",
            "{s}"
        );
        assert!(
            excluded_from_reviews(&sig(&["author-me", s])),
            "author-me + {s}"
        );
    }
    // approved is excluded unless a request rescues it
    assert!(excluded_from_reviews(&sig(&["approved"])));
    for s in ["reviewed", "commented", "author-bot", "org-review"] {
        assert!(excluded_from_reviews(&sig(&["approved", s])), "{s}");
    }
    for s in ["direct-request", "team-request"] {
        assert!(!excluded_from_reviews(&sig(&["approved", s])), "{s}");
        assert!(
            !excluded_from_reviews(&sig(&["approved", "reviewed", s])),
            "{s}"
        );
    }
    // an own-authored PR is never rescued
    assert!(excluded_from_reviews(&sig(&[
        "author-me",
        "approved",
        "direct-request"
    ])));
}

#[test]
fn only_a_settled_approval_holds_a_worked_on_review() {
    assert!(held_by_approval(&sig(&["approved"])));
    assert!(held_by_approval(&sig(&["approved", "reviewed", "author-bot"])));
    assert!(!held_by_approval(&sig(&[])));
    assert!(!held_by_approval(&sig(&["reviewed"])));
    assert!(!held_by_approval(&sig(&["author-me", "approved"])));
    for s in ["direct-request", "team-request"] {
        assert!(!held_by_approval(&sig(&["approved", s])), "{s}");
    }
}

#[test]
fn a_feed_item_url_names_its_repo_group() {
    assert_eq!(
        repo_name_from_url("https://github.com/org/my-repo/pull/42"),
        "my-repo"
    );
    assert_eq!(
        repo_name_from_url("https://github.com/org/my-repo"),
        "my-repo"
    );
    assert_eq!(repo_name_from_url(""), "other");
    assert_eq!(repo_name_from_url("https://gitlab.com/org/repo"), "other");
    assert_eq!(extract_github_repo("https://github.com/org"), None);
}

#[test]
fn the_rules_version_is_positive() {
    // 0 is what a module that predates the gate reads as.
    assert!(RULES_VERSION > 0);
}

fn epic(id: i64, parent: i64, title: &str, feed_role: &str, origin: &str, creator: &str) -> Epic {
    Epic {
        id,
        parent_epic_id: parent,
        title: title.into(),
        feed_role: feed_role.into(),
        origin: origin.into(),
        created_by: creator.into(),
        ..blank_epic()
    }
}

/// `core.allium: UniqueFeedRolePerParent`: a second epic with a role its
/// parent already has is refused; ordinary epics are exempt.
#[test]
fn a_second_feed_role_under_one_parent_is_refused() {
    let siblings = [epic(1, 7, "Reviews", "my_reviews", "manual", "a")];
    let dup = epic(2, 7, "Mine", "my_reviews", "manual", "b");
    assert_eq!(
        check_epic_unique_among(&dup, &siblings).unwrap_err(),
        "an epic with feed role 'my_reviews' already exists under this parent"
    );
    let other_role = epic(2, 7, "Team", "team_reviews", "manual", "b");
    assert!(check_epic_unique_among(&other_role, &siblings).is_ok());
    let ordinary = [epic(1, 7, "A", "none", "manual", "a")];
    assert!(check_epic_unique_among(&epic(2, 7, "B", "none", "manual", "a"), &ordinary).is_ok());
}

/// A managed ROOT is one per creator: two people's roots may share a role.
#[test]
fn root_feed_roles_are_unique_per_creator() {
    let roots = [epic(1, 0, "PR Reviews", "reviews_parent", "manual", "a")];
    assert!(check_epic_unique_among(&epic(2, 0, "PR Reviews", "reviews_parent", "manual", "b"), &roots).is_ok());
    assert!(check_epic_unique_among(&epic(2, 0, "PR Reviews", "reviews_parent", "manual", "a"), &roots).is_err());
}

/// The candidate itself is not its own duplicate (a patch re-checks the row).
#[test]
fn an_epic_is_not_its_own_duplicate() {
    let row = epic(1, 7, "Reviews", "my_reviews", "repo-group", "a");
    assert!(check_epic_unique_among(&row, std::slice::from_ref(&row)).is_ok());
}

/// `core.allium: UniqueRepoGroupPerParent`: a second repo group with a title
/// its parent already has is refused; manual epics may share a title.
#[test]
fn a_second_repo_group_with_one_title_is_refused() {
    let siblings = [epic(1, 7, "dispatch", "none", "repo-group", "a")];
    assert_eq!(
        check_epic_unique_among(&epic(2, 7, "dispatch", "none", "repo-group", "a"), &siblings).unwrap_err(),
        "a repo-group epic titled 'dispatch' already exists under this parent"
    );
    assert!(check_epic_unique_among(&epic(2, 7, "dispatch", "none", "manual", "a"), &siblings).is_ok());
    assert!(check_epic_unique_among(&epic(2, 7, "other", "none", "repo-group", "a"), &siblings).is_ok());
}

/// The dead `workspace_id` column plays no part: a creator's second root with
/// one role is refused whatever an old row holds there (R6).
#[test]
fn root_uniqueness_ignores_the_dead_workspace_column() {
    let old = Epic {
        workspace_id: 1,
        ..epic(1, 0, "PR Reviews", "reviews_parent", "manual", "a")
    };
    let new = Epic {
        workspace_id: 2,
        ..epic(2, 0, "PR Reviews", "reviews_parent", "manual", "a")
    };
    assert!(check_epic_unique_among(&new, &[old]).is_err());
}

/// These name the version that ADDED a one-time migration. They never move:
/// a mechanical RULES_VERSION bump must not touch them, or every store below
/// the new value re-runs the migration.
#[test]
fn migration_gate_versions_never_move() {
    assert_eq!(FEED_SETTER_CLAIMS_RULES_VERSION, 37);
    assert_eq!(REPO_PATH_VERIFY_RULES_VERSION, 43);
    assert_eq!(SUB_STATUS_FIT_RULES_VERSION, 51);
    assert_eq!(TASK_CHANGES_TRIM_RULES_VERSION, 87);
    assert_eq!(SECOND_MACHINE_CLEANUP_RULES_VERSION, 99);
}

// -- The removed learning task scope (`learnings.allium: Scope Model`) --------

#[test]
fn a_task_scoped_learning_is_refused_pointing_to_repo_or_epic() {
    let why = validate_learning_scope("task", &Some("7".to_string())).unwrap_err();
    assert!(why.contains("scope=repo or scope=epic"), "{why}");
    assert!(validate_learning_scope("task", &None).is_err());
}

#[test]
fn the_other_scopes_still_validate() {
    assert!(validate_learning_scope("user", &None).is_ok());
    assert!(validate_learning_scope("repo", &Some("/r".to_string())).is_ok());
    assert!(validate_learning_scope("epic", &Some("3".to_string())).is_ok());
    assert!(validate_learning_scope("repo", &None).is_err());
}

#[test]
fn retiring_a_task_scoped_learning_archives_and_re_scopes_it_to_its_repo() {
    let row = Learning {
        scope: "task".to_string(),
        scope_ref: Some("7".to_string()),
        status: "approved".to_string(),
        ..blank_learning()
    };
    let retired = retired_task_scoped_learning(&row, Some("/repo/a".to_string())).unwrap();
    assert_eq!(retired.status, "archived");
    assert_eq!(retired.scope, "repo");
    assert_eq!(retired.scope_ref.as_deref(), Some("/repo/a"));
    // The recording task is gone: the original text stays, never the blank
    // that would read as every repo.
    let orphan = retired_task_scoped_learning(&row, None).unwrap();
    assert_eq!(orphan.scope_ref.as_deref(), Some("7"));
}

#[test]
fn retiring_leaves_every_other_learning_alone() {
    let row = Learning {
        scope: "repo".to_string(),
        scope_ref: Some("/r".to_string()),
        ..blank_learning()
    };
    assert!(retired_task_scoped_learning(&row, None).is_none());
}

/// `spacetime-seed.allium: SeedsNormaliseLikeMigrations`: `seed_learnings`
/// logs how many rows it seeded and how many each normaliser changed.
#[test]
fn seeded_learnings_count_every_row_and_each_normalisation() {
    let mut counts = SeededLearnings::default();
    counts.add(false, false);
    counts.add(true, false);
    counts.add(false, true);
    counts.add(false, true);
    assert_eq!(
        counts.to_string(),
        "seed_learnings: 4 seeded, 1 retired from the task scope, 2 archived for a missing epic"
    );
}
