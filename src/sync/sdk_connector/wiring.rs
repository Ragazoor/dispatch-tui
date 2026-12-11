//! Row callbacks: pointing the SDK's table events at [`SharedRows`](crate::sync::SharedRows).

use spacetimedb_sdk::{Table as _, TableWithPrimaryKey as _};

use std::sync::Arc;

use super::SpacetimeSdkConnector;
use crate::spacetime::bindings;
use crate::spacetime::bindings::{
    CoveredEpicsTableAccess as _, CoveredTasksTableAccess as _, DbConnection,
    HostsTableAccess as _, OwnBookmarksTableAccess as _, OwnEpicsTableAccess as _,
    OwnPackagesTableAccess as _, OwnSettingsTableAccess as _, OwnSubscriptionsTableAccess as _,
    OwnTasksTableAccess as _, OwnUnseenTasksTableAccess as _, RepoBaseBranchesTableAccess as _,
    RepoPathsTableAccess as _, UserProfilesTableAccess as _, VisibleAgentsTableAccess as _,
    VisibleBoardLogTableAccess as _, VisibleBoardOrchestratorsTableAccess as _,
    VisibleDispatchRequestsTableAccess as _, VisibleEpicNotesTableAccess as _,
    VisibleFeedRequestsTableAccess as _, VisibleHostOrchestrationsTableAccess as _,
    VisibleLearningRetrievalsTableAccess as _, VisibleLearningsTableAccess as _,
    VisibleOrchestratorLogTableAccess as _, VisibleOrchestratorsTableAccess as _,
    VisiblePollOwnersTableAccess as _, VisibleReadyMarksTableAccess as _,
    VisibleSessionRequestsTableAccess as _, VisibleTaskChangesTableAccess as _,
    VisibleWaitingItemsTableAccess as _, VisibleWorkPackageLinksTableAccess as _,
};
use crate::sync::SharedRows;

// One table's three callbacks, so "every table gets all three" is
// structural rather than something a reader verifies by counting.
//
// An update is an UPSERT, not a patch: the SDK hands over the old row
// and the new one, and only the new one is kept — the rows are keyed by
// id and a row's id cannot change.
macro_rules! wire {
    ($mode:expr, $rows:expr, $db:expr, $table:ident, $upsert:ident, $remove:ident, $key:expr) => {{
        match $mode {
            Mode::Seed => $db.$table().iter().for_each(|row| $rows.$upsert(&row)),
            Mode::Wire => {
                let rows = $rows.clone();
                $db.$table().on_insert(move |_, row| rows.$upsert(row));
                let rows = $rows.clone();
                $db.$table()
                    .on_update(move |_, _old, new| rows.$upsert(new));
                let rows = $rows.clone();
                let key = $key;
                $db.$table().on_delete(move |_, row| rows.$remove(key(row)));
            }
        }
    }};
}

// One view table's two callbacks. A view's rows have no primary key in the
// bindings, so there is no `on_update`: an update is INSERT(new) then
// DELETE(old), and the delete goes to a retire method that removes the row
// only while it is still the one held (`AViewUpdateNeverErasesTheRow`).
macro_rules! wire_view {
    ($mode:expr, $rows:expr, $db:expr, $table:ident, $upsert:ident, $retire:ident) => {{
        match $mode {
            Mode::Seed => $db.$table().iter().for_each(|row| $rows.$upsert(&row)),
            Mode::Wire => {
                let rows = $rows.clone();
                $db.$table().on_insert(move |_, row| rows.$upsert(row));
                let rows = $rows.clone();
                $db.$table().on_delete(move |_, row| rows.$retire(row));
            }
        }
    }};
}

// Two views that can both serve one row (own and covered tasks, or epics):
// [`wire_view!`] for each, except that a delete from one retires the row only
// when the other view's cache no longer holds its id, so a row stays on the
// board until it has left both (`AViewUpdateNeverErasesTheRow`).
macro_rules! wire_paired_views {
    ($mode:expr, $rows:expr, $db:expr, $a:ident, $b:ident, $upsert:ident, $retire:ident) => {{
        wire_paired_views!(@one $mode, $rows, $db, $a, $b, $upsert, $retire);
        wire_paired_views!(@one $mode, $rows, $db, $b, $a, $upsert, $retire);
    }};
    (@one $mode:expr, $rows:expr, $db:expr, $this:ident, $other:ident, $upsert:ident, $retire:ident) => {{
        match $mode {
            Mode::Seed => $db.$this().iter().for_each(|row| $rows.$upsert(&row)),
            Mode::Wire => {
                let rows = $rows.clone();
                $db.$this().on_insert(move |_, row| rows.$upsert(row));
                let rows = $rows.clone();
                $db.$this().on_delete(move |ctx, row| {
                    if !ctx.db.$other().iter().any(|held| held.id == row.id) {
                        rows.$retire(row);
                    }
                });
            }
        }
    }};
}

/// What [`for_each_table`] does with each subscribed table.
#[derive(Clone, Copy)]
enum Mode {
    /// Register the table's row callbacks.
    Wire,
    /// Upsert every row the client cache holds now.
    Seed,
}

impl SpacetimeSdkConnector {
    /// Point every subscribed table at [`Self::rows`].
    ///
    /// Registered once per connection, right after it is installed and BEFORE
    /// anything is subscribed. The order matters: a subscription applied first
    /// delivers its initial rows through these same callbacks, and callbacks
    /// registered afterwards would miss every row that was already there —
    /// producing a board that is empty until somebody else edits something.
    ///
    /// **An update is an upsert, not a patch** on a public table: the SDK hands
    /// over the old row and the new one, and only the new one is kept. A view
    /// table has no primary key, so it has no update: see [`wire_view!`].
    pub(super) fn wire_rows(&self, connection: &DbConnection) {
        for_each_table(Mode::Wire, &self.rows, &connection.db);
    }
}

/// Upsert every row `db`'s client cache holds into `rows`, for every table
/// [`SpacetimeSdkConnector::wire_rows`] wires.
///
/// For a subscription's `on_applied`: the SDK (2.12, in its apply_update) calls it
/// after the initial rows are in its cache but BEFORE their row callbacks run,
/// so an answer sent from `on_applied` alone lets the caller read
/// `SharedRows` before the rows are there (`sync.allium`:
/// `InitialSubscriptionApplied`). The callbacks that follow upsert the same
/// rows again, which changes nothing.
pub(super) fn seed_rows(rows: &Arc<SharedRows>, db: &bindings::RemoteTables) {
    for_each_table(Mode::Seed, rows, db);
}

/// Every subscribed table, wired or seeded. One list for both, so a table
/// cannot be wired and not seeded.
fn for_each_table(mode: Mode, rows: &Arc<SharedRows>, db: &bindings::RemoteTables) {
    public_tables(mode, rows, db);
    board_views(mode, rows, db);
    shared_views(mode, rows, db);
}

/// The tables that stay public.
fn public_tables(mode: Mode, rows: &Arc<SharedRows>, db: &bindings::RemoteTables) {
    wire!(
        mode,
        rows,
        db,
        repo_paths,
        upsert_repo_path,
        remove_repo_path,
        |row: &bindings::RepoPath| row.id
    );
    wire!(
        mode,
        rows,
        db,
        repo_base_branches,
        upsert_repo_base_branch,
        remove_repo_base_branch,
        |row: &bindings::RepoBaseBranch| row.id
    );
    wire!(
        mode,
        rows,
        db,
        user_profiles,
        upsert_user_profile,
        remove_user_profile,
        |row: &bindings::UserProfile| row.identity.clone()
    );
    // `hosts` is written out rather than passed through `wire!`. Its key is
    // a borrowed `&str` rather than an owned id, and a closure returning a
    // borrow of its own argument needs a higher-ranked bound the macro's
    // `$key:expr` cannot carry. Three lines of repetition beat a macro
    // contorted to fit one caller.
    match mode {
        Mode::Seed => db.hosts().iter().for_each(|row| rows.upsert_host(&row)),
        Mode::Wire => {
            let held = rows.clone();
            db.hosts().on_insert(move |_, row| held.upsert_host(row));
            let held = rows.clone();
            db.hosts()
                .on_update(move |_, _old, new| held.upsert_host(new));
            let held = rows.clone();
            db.hosts()
                .on_delete(move |_, row| held.remove_host(&row.id));
        }
    }
}

/// The views the board itself shows. A task or epic comes through two views,
/// what the caller created and what they follow, so a row leaving one is kept
/// while the other still serves it.
fn board_views(mode: Mode, rows: &Arc<SharedRows>, db: &bindings::RemoteTables) {
    wire_paired_views!(
        mode,
        rows,
        db,
        own_tasks,
        covered_tasks,
        upsert_task,
        retire_task
    );
    wire_paired_views!(
        mode,
        rows,
        db,
        own_epics,
        covered_epics,
        upsert_epic,
        retire_epic
    );
    wire_view!(
        mode,
        rows,
        db,
        own_packages,
        upsert_work_package,
        retire_work_package
    );
    wire_view!(
        mode,
        rows,
        db,
        visible_work_package_links,
        upsert_work_package_link,
        retire_work_package_link
    );
    wire_view!(mode, rows, db, visible_agents, upsert_agent, retire_agent);
}

/// The remaining views.
fn shared_views(mode: Mode, rows: &Arc<SharedRows>, db: &bindings::RemoteTables) {
    wire_view!(
        mode,
        rows,
        db,
        visible_poll_owners,
        upsert_poll_owner,
        retire_poll_owner
    );
    wire_view!(
        mode,
        rows,
        db,
        visible_learnings,
        upsert_learning,
        retire_learning
    );
    wire_view!(
        mode,
        rows,
        db,
        visible_learning_retrievals,
        upsert_learning_retrieval,
        retire_learning_retrieval
    );
    wire_view!(
        mode,
        rows,
        db,
        own_unseen_tasks,
        upsert_unseen_task,
        retire_unseen_task
    );
    wire_view!(
        mode,
        rows,
        db,
        own_bookmarks,
        upsert_bookmark,
        retire_bookmark
    );
    wire_view!(
        mode,
        rows,
        db,
        visible_host_orchestrations,
        upsert_epic_orchestration,
        retire_epic_orchestration
    );
    wire_view!(
        mode,
        rows,
        db,
        visible_ready_marks,
        upsert_ready_mark,
        retire_ready_mark
    );
    wire_view!(
        mode,
        rows,
        db,
        visible_orchestrators,
        upsert_orchestrator,
        retire_orchestrator
    );
    wire_view!(
        mode,
        rows,
        db,
        visible_orchestrator_log,
        upsert_orchestrator_log_entry,
        retire_orchestrator_log_entry
    );
    wire_view!(
        mode,
        rows,
        db,
        visible_board_orchestrators,
        upsert_board_orchestrator,
        retire_board_orchestrator
    );
    wire_view!(
        mode,
        rows,
        db,
        visible_board_log,
        upsert_board_log_entry,
        retire_board_log_entry
    );
    wire_view!(
        mode,
        rows,
        db,
        visible_task_changes,
        upsert_task_change,
        retire_task_change
    );
    wire_view!(
        mode,
        rows,
        db,
        visible_epic_notes,
        upsert_epic_note,
        retire_epic_note
    );
    wire_view!(
        mode,
        rows,
        db,
        visible_waiting_items,
        upsert_waiting_item,
        retire_waiting_item
    );
    wire_view!(
        mode,
        rows,
        db,
        own_subscriptions,
        upsert_subscription,
        retire_subscription
    );
    wire_view!(mode, rows, db, own_settings, upsert_setting, retire_setting);
    wire_view!(
        mode,
        rows,
        db,
        visible_dispatch_requests,
        upsert_dispatch_request,
        retire_dispatch_request
    );
    wire_view!(
        mode,
        rows,
        db,
        visible_session_requests,
        upsert_session_request,
        retire_session_request
    );
    wire_view!(
        mode,
        rows,
        db,
        visible_feed_requests,
        upsert_feed_request,
        retire_feed_request
    );
}
