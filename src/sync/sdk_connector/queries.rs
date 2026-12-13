//! The SQL this board subscribes with.

use crate::sync::SubscriptionRequest;
use anyhow::anyhow;

/// The SQL this board asks the store for.
///
/// Spec: `sync.allium`'s `SubscribeOnceIdentityIsSettled`. Every table that
/// carries work is private (`docs/architecture.md`: "Read enforcement:
/// views"), so the board subscribes to the views over them. Every view serves
/// every row but `own_unseen_tasks` and `own_bookmarks`, which the store
/// narrows to the connection's own identity. No ask carries a `WHERE`.
///
/// Beside the views sit the tables that stay public because they carry
/// nothing a card draws from: the directory of people and the shared repo
/// lists. The hosts table is not asked for: nothing on the board reads it
/// (`core.allium: Host`).
///
/// **A table absent from this list renders empty.** The board keeps no second
/// copy, so an unasked-for table does not degrade to stale data; it degrades to
/// no data, which on screen is indistinguishable from having none. That is why
/// the set is enumerated here rather than grown as each view is noticed.
///
/// **The identity is validated, not escaped.** It comes from the store as hex
/// and nothing else is a valid identity, so anything outside that alphabet is
/// refused rather than quoted. A quoting rule is a thing to get subtly wrong;
/// a closed alphabet is not.
pub(in crate::sync) fn subscription_queries(
    request: &SubscriptionRequest,
) -> anyhow::Result<Vec<String>> {
    let owner = &request.owner_board;
    if owner.is_empty() || !owner.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(anyhow!(
            "a user identity must be non-empty hexadecimal, got {owner:?}"
        ));
    }

    Ok(vec![
        // Public tables.
        //
        // The directory of people (`people.allium: UserProfile`).
        // Unfiltered: a card names its creator.
        "SELECT * FROM user_profiles".to_string(),
        // The repo lists, unfiltered and deliberately so: a path and a branch
        // name describe the work rather than the person.
        "SELECT * FROM repo_paths".to_string(),
        "SELECT * FROM repo_base_branches".to_string(),
        // The views. Every task and epic (own_creations).
        "SELECT * FROM own_tasks".to_string(),
        "SELECT * FROM own_epics".to_string(),
        // Every work package and every link.
        "SELECT * FROM own_packages".to_string(),
        "SELECT * FROM visible_work_package_links".to_string(),
        // This person's own unseen marks (sync.allium: own_unseen). Never
        // another person's.
        "SELECT * FROM own_unseen_tasks".to_string(),
        // This person's own bookmarks (core.allium: Bookmark). Never another
        // person's.
        "SELECT * FROM own_bookmarks".to_string(),
        // The orchestrator switches and the ready marks (core.allium:
        // EpicOrchestration, ReadyMark).
        "SELECT * FROM visible_host_orchestrations".to_string(),
        "SELECT * FROM visible_ready_marks".to_string(),
        // The orchestrators (core.allium: Orchestrator).
        "SELECT * FROM visible_orchestrators".to_string(),
        // Their memory (core.allium: OrchestratorLogEntry, EpicNote,
        // WaitingItem).
        "SELECT * FROM visible_orchestrator_log".to_string(),
        // The board orchestrator and its log (core.allium:
        // BoardOrchestrator, BoardLogEntry).
        "SELECT * FROM visible_board_orchestrators".to_string(),
        "SELECT * FROM visible_board_log".to_string(),
        // Who changed each task (core.allium: TaskChange).
        "SELECT * FROM visible_task_changes".to_string(),
        "SELECT * FROM visible_epic_notes".to_string(),
        "SELECT * FROM visible_waiting_items".to_string(),
        // Settings (`docs/specs/settings.allium`), every row.
        "SELECT * FROM own_settings".to_string(),
        // The knowledge base (`docs/specs/learnings.allium`): every learning
        // and every retrieval.
        "SELECT * FROM visible_learnings".to_string(),
        "SELECT * FROM visible_learning_retrievals".to_string(),
        // Usage telemetry is NOT subscribed: a view over it would re-run on
        // every recorded event. `query_usage` asks the store on demand
        // (`own_usage_summary`).
        // Dispatch, session and feed requests (`store-split.allium:
        // DispatchRequest`, `SessionRequest`, `FeedRequest`): every row,
        // whatever host it names, since one board serves the store. Unfiltered
        // by state on purpose: a row leaving a state-filtered query would
        // arrive as a delete, and its outcome would be lost.
        "SELECT * FROM visible_dispatch_requests".to_string(),
        "SELECT * FROM visible_session_requests".to_string(),
        "SELECT * FROM visible_feed_requests".to_string(),
        // Agents (agents A1): every agent, whatever host it names.
        "SELECT * FROM visible_agents".to_string(),
    ])
}
