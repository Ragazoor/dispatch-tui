//! Where the board gets the rows it draws.
//!
//! Spec: `docs/specs/sync.allium`'s `AConnectedBoardDrawsOnlyDeliveredRows`.
//!
//! # One read path for cards
//!
//! [`BoardReads`] is the handle the board draws its cards from — the reads
//! the row-change pump and the tick's revision guard refresh. Its card reads
//! are the store's own read traits ([`TaskRead`], [`EpicRead`],
//! [`WorkPackageRead`], [`RepoConfigRead`]), so there is one `get_task`, not a second copy on a
//! second trait; this trait adds only what drawing needs beyond them: the
//! poll owner and the revision.
//!
//! [`crate::store::Store`] is the one implementation, answering from the
//! subscription's rows. The TUI holds the same `Store` twice — as
//! `dyn BoardReads` for cards and as `dyn TaskReadStore` for everything else —
//! so a card read through either answers from the same rows; the separate
//! handle is what makes "the board draws from here" visible at the call site.
//!
//! # The revision number
//!
//! [`BoardReads::revision`] is the cheap "has anything changed?": the
//! subscription's generation. The tick-driven refresh compares it before
//! re-reading, which is what keeps a speculative refresh free. Nothing
//! persists one, so a fresh connection simply costs one extra refresh.

use async_trait::async_trait;

use super::{
    DispatchRequestRead, EpicRead, RepoConfigRead, SessionRequestRead, TaskRead, WorkPackageRead,
};
use crate::models::{PollScopeId, TaskId};

/// `sync.allium: board_rows_complete()`, for any holder of a store handle.
#[async_trait]
pub trait RowsComplete {
    /// [`crate::sync::SharedRows::seeding`]: the number of the current
    /// seeding while the rows are complete, `None` otherwise.
    async fn seeding(&self) -> Option<u64>;

    /// Every row of the current subscription is in. While false an absent
    /// row says nothing.
    async fn rows_complete(&self) -> bool {
        self.seeding().await.is_some()
    }

    /// The rows are complete under `before`, the seeding read earlier.
    async fn still_seeded(&self, before: Option<u64>) -> bool {
        before.is_some() && self.seeding().await == before
    }
}

/// Run `read` and say whether it read complete rows: complete before and
/// after, under the same seeding (`sync.allium: board_rows_complete()`).
pub async fn read_whole<T>(
    rows: &(impl RowsComplete + Sync + ?Sized),
    read: impl std::future::Future<Output = T>,
) -> (T, bool) {
    let before = rows.seeding().await;
    let value = read.await;
    let complete = rows.still_seeded(before).await;
    (value, complete)
}

/// The reads a board performs to draw itself.
///
/// Read-only by construction: the supertraits are the read halves of the
/// task, epic, work-package, repo-config and request domains, so a
/// `dyn BoardReads` reaches no mutation. The dispatch requests are drawn too:
/// this host's rows drive `dispatch.allium: DispatchingFeedback`. The session
/// requests are read for the host reactor, which serves this host's rows from
/// the same reload.
#[async_trait]
pub trait BoardReads:
    TaskRead
    + EpicRead
    + WorkPackageRead
    + RepoConfigRead
    + DispatchRequestRead
    + SessionRequestRead
    + RowsComplete
{
    /// The `Host.id` allowed to run recurring background polling for
    /// `target`, or `None` if unclaimed (`core.allium: PollOwner`). See
    /// `pr-workflow.allium: PollPrStatus` and `feeds.allium: FeedTick`, the two
    /// callers.
    async fn poll_owner(&self, target: PollScopeId) -> Option<String>;

    /// The person who owns the host `host_id` (`core.allium: Host.owner`), or
    /// `None` for an unregistered or unowned host. A host runs a feed epic's
    /// command only when this is the person who set it
    /// (`feeds.allium: FeedCommandRunsOnSettersHost`).
    async fn host_owner(&self, host_id: &str) -> Option<String>;

    /// A number that changes when the rows do.
    ///
    /// The subscription's generation, read straight from the rows in memory, so
    /// it always has an answer.
    async fn revision(&self) -> u64;

    /// The tasks this person has not yet seen (`core.allium: UnseenTask`),
    /// ascending. Drives the board's new-task signal.
    async fn unseen_task_ids(&self) -> Vec<TaskId>;

    /// The switches, the orchestrators, the open items, the newest log
    /// entries and the ready marks (`orchestrators.allium:
    /// OrchestratorInEpicView`). A row that does not decode is left out.
    async fn orchestration_board(&self) -> crate::models::OrchestrationBoard;
}
