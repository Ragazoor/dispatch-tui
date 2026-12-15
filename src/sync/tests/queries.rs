//! What the board actually asks the store for.
//!
//! `docs/specs/sync.allium`: `TheBoardAsksOnlyForTheListedViews`. The
//! invariant is about the ASK, because that is the half this system controls.

use crate::sync::sdk_connector::SUBSCRIPTION_QUERIES;

/// SubscribeOnceIdentityIsSettled lists every source. The store scopes
/// unseen marks and bookmarks to the connection. No SQL needs a predicate.
#[test]
fn the_board_subscribes_once_to_each_listed_source_without_filters() {
    let mut expected = [
        "user_profiles",
        "repo_paths",
        "repo_base_branches",
        "own_tasks",
        "own_epics",
        "own_packages",
        "visible_work_package_links",
        "own_unseen_tasks",
        "own_bookmarks",
        "visible_host_orchestrations",
        "visible_ready_marks",
        "visible_orchestrators",
        "visible_orchestrator_log",
        "visible_epic_notes",
        "visible_waiting_items",
        "own_settings",
        "visible_learnings",
        "visible_learning_retrievals",
        "visible_dispatch_requests",
        "visible_session_requests",
        "visible_agents",
        "visible_board_orchestrators",
        "visible_board_log",
        "visible_task_changes",
        "visible_feed_requests",
    ]
    .map(|source| format!("SELECT * FROM {source}"));
    expected.sort_unstable();
    let mut actual = SUBSCRIPTION_QUERIES.to_vec();
    actual.sort_unstable();
    assert_eq!(actual, expected);
}
