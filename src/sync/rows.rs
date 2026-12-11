//! What the subscription has delivered, as the board's own types.
//!
//! Spec: `docs/specs/sync.allium`'s `AConnectedBoardDrawsOnlyDeliveredRows` and
//! `SubscribedRowsArriveUnasked`.
//!
//! # This is not a cache
//!
//! Nothing here is a second copy of anything. `core.allium`'s shared tables
//! have exactly one copy — the store's — and this is the client end of the live
//! view of it, held in memory for as long as the connection is up and gone the
//! moment it is not. There is no read-through, no staleness window and no
//! fallback to disk: a board with no connection has no rows, which is the
//! bargain Phase 5 of the migration plan records and accepts.
//!
//! Calling it a cache would suggest the one behaviour it must never have —
//! answering from an older copy when the live one is unavailable — so it is
//! called what it is.
//!
//! # Ordering is part of the contract
//!
//! Every accessor returns rows in a stated order (each accessor says which),
//! because "renders identically" is a claim about a `Vec`, not about a set. The orderings are stated at each accessor and are the reason
//! this type keeps `BTreeMap`s rather than hash maps: the tiebreak is then the
//! id, deterministically, without a second sort.
//!
//! # The change signal
//!
//! [`SharedRows::changed`] hands out a receiver that fires when anything in
//! here moves. It is what makes a teammate's edit appear without a poll: the
//! board waits on it instead of re-reading on a timer, so a quiet store costs
//! nothing and a busy one redraws as fast as rows arrive. (The board is not
//! otherwise idle — the connection loop still wakes on its own interval to
//! collect a reported drop — but nothing re-reads these rows speculatively.)

use crate::unpoisoned::RwUnpoisoned;
use std::collections::BTreeMap;
use std::sync::RwLock;

use tokio::sync::watch;

use crate::models::{
    Agent, AgentId, DispatchRequest, DispatchRequestId, Epic, EpicId, FeedRequest, Learning,
    LearningFilter, LearningId, LearningRetrieval, PollScopeId, SessionRequest, SessionRequestId,
    Task, TaskId, WorkPackage, WorkPackageId, WorkPackageLink,
};
use crate::spacetime::bindings;

use super::decode;
use crate::models::row_kind;

/// One `repo_paths` row: the shared list of repositories the board offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoPathRow {
    pub id: i64,
    pub path: String,
    pub last_used: String,
    pub verify_command: Option<String>,
    /// The host that last saved the path; `""` for a row saved before hosts
    /// were recorded.
    pub host: String,
    /// The repository's GitHub path (`org/repo`); `""` when unknown.
    pub github_path: String,
    /// The repository's default wrap-up mode for new tasks, as this row holds
    /// it; read a path's through [`SharedRows::repo_wrap_up_defaults`].
    pub default_wrap_up_mode: Option<crate::models::WrapUpMode>,
}

/// One `repo_base_branches` row: a repo's recently-used base branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoBaseBranchRow {
    pub id: i64,
    pub repo_path: String,
    pub branch: String,
    pub last_used: String,
}

/// One `hosts` row: a machine on this board.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostRow {
    pub id: String,
    pub label: Option<String>,
    pub owner: Option<String>,
}

/// One `poll_owners` row: which host is allowed to run recurring background
/// polling for a task or an epic with no natural owner of its own
/// (`core.allium: PollOwner`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PollOwnerRow {
    pub id: i64,
    /// `"task"` or `"epic"` — see `pr-workflow.allium: PollPrStatus` and
    /// `feeds.allium: FeedTick`, the two consumers.
    pub scope: String,
    pub scope_id: i64,
    /// The owning `Host.id`.
    pub host: String,
}

/// What the orchestrator tick reads, from one moment of the rows
/// ([`SharedRows::orchestrator_tick`]).
#[derive(Default)]
pub struct OrchestratorTickRows {
    pub unreadable: Vec<crate::models::UnreadableRow>,
    pub orchestrations: Vec<bindings::HostOrchestration>,
    pub orchestrators: Vec<bindings::Orchestrator>,
    pub epics: Vec<Epic>,
    pub tasks_with_epic: Vec<Task>,
    pub setting: Option<String>,
    pub waiting_items: Vec<bindings::WaitingItem>,
    pub ready_task_ids: Vec<TaskId>,
    /// The changes of `tasks_with_epic`.
    pub task_changes: Vec<bindings::TaskChange>,
    pub orchestrator_log: Vec<bindings::OrchestratorLogEntry>,
    pub dispatch_requests: Vec<DispatchRequest>,
    /// This machine's board orchestrator.
    pub board_orchestrator: Option<bindings::BoardOrchestrator>,
}

/// A row listed in `Rows::unreadable`: why it did not decode, and a
/// fingerprint of the row, so a view's retire can tell whether the listing is
/// its own.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Unreadable {
    reason: String,
    raw: u64,
}

/// A hash of `row`'s `Debug` form, taken without building the string. The
/// binding types derive `Debug` and `PartialEq` but not `Hash`.
fn fingerprint(row: &dyn std::fmt::Debug) -> u64 {
    use std::hash::Hasher;
    struct Hashing(std::collections::hash_map::DefaultHasher);
    impl std::fmt::Write for Hashing {
        fn write_str(&mut self, s: &str) -> std::fmt::Result {
            self.0.write(s.as_bytes());
            Ok(())
        }
    }
    let mut hashing = Hashing(std::collections::hash_map::DefaultHasher::new());
    #[expect(
        clippy::let_underscore_must_use,
        reason = "Hashing::write_str never fails"
    )]
    let _ = std::fmt::write(&mut hashing, format_args!("{row:?}"));
    hashing.0.finish()
}

#[derive(Default)]
struct Rows {
    tasks: BTreeMap<i64, Task>,
    /// The raw row behind each entry of `tasks`. `retire_task` compares against
    /// it, not against the decoded task: two rows that differ only in a column
    /// the decoder ignores decode equal, and the delete half of such an update
    /// would erase the row (`sync.allium: AViewUpdateNeverErasesTheRow`).
    raw_tasks: BTreeMap<i64, bindings::Task>,
    raw_epics: BTreeMap<i64, bindings::Epic>,
    /// Every other row decoded on arrival that did not decode, by kind and
    /// key, with why and the raw row it was (observability.allium:
    /// `BulkReadSkipsUndecodableRow`).
    unreadable: BTreeMap<(&'static str, String), Unreadable>,
    epics: BTreeMap<i64, Epic>,
    repo_paths: BTreeMap<i64, RepoPathRow>,
    /// The raw rows of saved paths listed as unreadable, so a read of a
    /// path's verify command does not answer "none" for one.
    unreadable_repo_paths: BTreeMap<i64, bindings::RepoPath>,
    repo_base_branches: BTreeMap<i64, RepoBaseBranchRow>,
    hosts: BTreeMap<String, HostRow>,
    poll_owners: BTreeMap<i64, PollOwnerRow>,
    /// The raw row behind each `poll_owners` entry; `retire_poll_owner`
    /// compares against it (the decoder drops `claimed_at`).
    raw_poll_owners: BTreeMap<i64, bindings::PollOwner>,
    /// `(scope, scope_id) -> id`, kept in step with `poll_owners` on every
    /// insert/remove. `poll_owner()` is read on every `PollPrStatus`/
    /// `FeedTick` tick and must not degrade to a scan as the table grows.
    poll_owners_by_scope: BTreeMap<(String, i64), i64>,
    /// The knowledge base (Phase 10, task #4914). Arrives through the
    /// `visible_learnings` and `visible_learning_retrievals` views, so the
    /// store has already narrowed it to what this person may see; the only
    /// filtering left is on the way out (`SharedRows::learnings_matching`).
    ///
    /// The embedding travels alongside its `Learning` in one map rather than
    /// in a second one keyed the same way: two maps that must always agree on
    /// which ids exist is the kind of invariant a single map holds for free.
    learnings: BTreeMap<i64, (Learning, Option<Vec<u8>>)>,
    /// The raw rows behind `learnings`, for `retire_learning`: the decode
    /// drops `workspace_id`.
    raw_learnings: BTreeMap<i64, bindings::Learning>,
    learning_retrievals: BTreeMap<i64, LearningRetrieval>,
    /// The raw rows behind `learning_retrievals`, for `retire_learning_retrieval`.
    raw_learning_retrievals: BTreeMap<i64, bindings::LearningRetrieval>,
    /// The tables the store's task, subscription and settings reads need
    /// beyond the ones above (task #4916). None carries a sentinel, an enum or a timestamp a reader
    /// interprets, so they are held as the store sends them.
    ///
    /// `settings` arrives already scoped to this host by the subscription's
    /// `WHERE host = …`, so nothing here filters by host.
    subscriptions: BTreeMap<String, bindings::Subscription>,
    /// `core.allium: UnseenTask`. Arrive scoped to this person by the
    /// subscription's `WHERE subscriber = …`, so nothing here filters by
    /// subscriber.
    unseen_tasks: BTreeMap<String, bindings::UnseenTask>,
    /// `core.allium: Bookmark`. Arrive scoped to this person by the
    /// `own_bookmarks` view, so nothing here filters by subscriber.
    bookmarks: BTreeMap<String, bindings::Bookmark>,
    /// `core.allium: EpicOrchestration`, every machine's, keyed by row id.
    /// Arrive scoped to the epics this person holds by the
    /// `visible_host_orchestrations` view.
    epic_orchestrations: BTreeMap<i64, bindings::HostOrchestration>,
    /// `core.allium: ReadyMark`, keyed by task. Arrive scoped to the tasks
    /// this person holds by the `visible_ready_marks` view.
    ready_marks: BTreeMap<i64, bindings::ReadyMark>,
    /// `core.allium: Orchestrator`, keyed by id. Arrive scoped to the
    /// epics this person holds by the `visible_orchestrators` view.
    orchestrators: BTreeMap<i64, bindings::Orchestrator>,
    /// `core.allium: OrchestratorLogEntry`, `EpicNote`, `WaitingItem`, keyed
    /// by id. Arrive scoped to the epics this person holds by their
    /// `visible_*` views.
    orchestrator_log: BTreeMap<i64, bindings::OrchestratorLogEntry>,
    /// `core.allium: BoardOrchestrator`, `BoardLogEntry`, keyed by id.
    /// Arrive scoped to the machines this person owns by their `visible_*`
    /// views.
    board_orchestrators: BTreeMap<i64, bindings::BoardOrchestrator>,
    board_log: BTreeMap<i64, bindings::BoardLogEntry>,
    /// `core.allium: TaskChange`, keyed by id. Arrive scoped to the tasks
    /// this person holds by the `visible_task_changes` view.
    task_changes: BTreeMap<i64, bindings::TaskChange>,
    epic_notes: BTreeMap<i64, bindings::EpicNote>,
    waiting_items: BTreeMap<i64, bindings::WaitingItem>,
    /// `people.allium: UserProfile`. Unfiltered (`SubscribeToUserProfiles`):
    /// the directory of identities and names is readable by every client.
    user_profiles: BTreeMap<String, bindings::UserProfile>,
    settings: BTreeMap<String, bindings::Setting>,
    /// `work-packages.allium`. Packages arrive scoped to their creator by the
    /// subscription's `WHERE created_by = …`; links arrive unfiltered.
    work_packages: BTreeMap<i64, WorkPackage>,
    /// The raw rows behind `work_packages`, for `retire_work_package`: the
    /// decoded package drops the dead `workspace_id` and `visibility`
    /// columns, so rows differing there decode equal.
    raw_work_packages: BTreeMap<i64, bindings::WorkPackage>,
    /// Keyed by the store's derived link id.
    work_package_links: BTreeMap<String, WorkPackageLink>,
    /// The raw rows behind `work_package_links`: `retire_work_package_link`
    /// compares these, because the decoded link drops `created_at` and `id`.
    raw_work_package_links: BTreeMap<String, bindings::WorkPackageLink>,
    /// `store-split.allium: DispatchRequest`. Arrive scoped to THIS host by the subscription's
    /// `WHERE host = …` (`sync.allium: SubscribeToThisHostsDispatchRequests`),
    /// in every state, so nothing here filters by host or state.
    dispatch_requests: BTreeMap<i64, DispatchRequest>,
    /// The raw rows behind `dispatch_requests`, for `retire_dispatch_request`.
    raw_dispatch_requests: BTreeMap<i64, bindings::DispatchRequest>,
    /// `request id -> task id` of each dispatch request listed as unreadable,
    /// so a task's latest request is not answered by an older readable one.
    unreadable_dispatch_tasks: BTreeMap<i64, i64>,
    /// `store-split.allium: SessionRequest`. Arrive scoped to THIS host by the subscription's
    /// `WHERE host = …` (`sync.allium: SubscribeToThisHostsSessionRequests`),
    /// in every state, so nothing here filters by host or state.
    session_requests: BTreeMap<i64, SessionRequest>,
    /// The raw rows behind `session_requests`, for `retire_session_request`.
    raw_session_requests: BTreeMap<i64, bindings::SessionRequest>,
    /// Arrive scoped to THIS host by the subscription's `WHERE host = …`
    /// (`sync.allium: SubscribeToThisHostsFeedRequests`), in every state.
    feed_requests: BTreeMap<i64, FeedRequest>,
    /// The raw rows behind `feed_requests`, for `retire_feed_request`.
    raw_feed_requests: BTreeMap<i64, bindings::FeedRequest>,
    /// agents A1. Arrive unfiltered (`sync.allium: SubscribeToAgents`),
    /// current and ended alike.
    agents: BTreeMap<i64, Agent>,
    /// The raw row behind each `agents` entry; `retire_agent` compares
    /// against it, as every view's retire does.
    raw_agents: BTreeMap<i64, bindings::Agent>,
    /// `task id -> id of its current agent`, kept in step with `agents` on
    /// every insert and remove. Every task read lays the current agent's
    /// session facts over the task (`models::with_session_of`), so the lookup
    /// must not scan.
    current_agent_by_task: BTreeMap<i64, i64>,
    /// `task id -> ids of every agent it has`, kept in step with `agents`
    /// like the index above. The display name (agents A18) is chosen among
    /// them; a task has only a handful, so the choice is a short walk.
    agents_by_task: BTreeMap<i64, std::collections::BTreeSet<i64>>,
    /// The current connection's subscription is applied and its initial rows
    /// are in. Reset with everything else by [`SharedRows::clear`].
    seeded: bool,
}

impl Rows {
    /// Warn of and list a row of `kind` that did not decode. `true` when
    /// that changed the list.
    fn mark_unreadable(
        &mut self,
        kind: &'static str,
        key: impl ToString,
        reason: &dyn std::fmt::Display,
        raw: &dyn std::fmt::Debug,
    ) -> bool {
        super::drop_undecodable(kind, reason);
        let entry = Unreadable {
            reason: reason.to_string(),
            raw: fingerprint(raw),
        };
        let key = (kind, key.to_string());
        if self.unreadable.get(&key) == Some(&entry) {
            return false;
        }
        self.unreadable.insert(key, entry);
        true
    }

    fn unmark_unreadable(&mut self, kind: &'static str, key: impl ToString) -> bool {
        self.unreadable.remove(&(kind, key.to_string())).is_some()
    }

    /// The row `key` of `map`, or the error naming it when it is listed as
    /// unreadable (observability.allium: `ReadByIdReportsAnUnreadableRequestRow`).
    fn by_id<T: Clone>(
        &self,
        kind: &'static str,
        key: i64,
        map: &BTreeMap<i64, T>,
    ) -> anyhow::Result<Option<T>> {
        self.unreadable_error(kind, key)?;
        Ok(map.get(&key).cloned())
    }

    fn unreadable_error(&self, kind: &'static str, key: i64) -> anyhow::Result<()> {
        match self.unreadable.get(&(kind, key.to_string())) {
            Some(u) => Err(anyhow::anyhow!(crate::models::cannot_decode(
                format!("{kind} {key}"),
                &u.reason
            ))),
            None => Ok(()),
        }
    }

    /// Forget the listing of `kind` `key` only while it is `old`'s, as
    /// [`remove_if_held`] does for a decoded row.
    fn retire_unreadable(
        &mut self,
        kind: &'static str,
        key: impl ToString,
        old: &dyn std::fmt::Debug,
    ) -> bool {
        let key = (kind, key.to_string());
        let held = self
            .unreadable
            .get(&key)
            .is_some_and(|u| u.raw == fingerprint(old));
        if held {
            self.unreadable.remove(&key);
        }
        held
    }

    /// Drop `agent` from the current-agent index, if it is what it holds.
    fn index_agent_out(&mut self, agent: i64) {
        if let Some(old) = self.agents.get(&agent) {
            let task = old.task_id.0;
            if self.current_agent_by_task.get(&task) == Some(&agent) {
                self.current_agent_by_task.remove(&task);
            }
            if let Some(ids) = self.agents_by_task.get_mut(&task) {
                ids.remove(&agent);
                if ids.is_empty() {
                    self.agents_by_task.remove(&task);
                }
            }
        }
    }

    /// Put `agent` into both indexes.
    fn index_agent_in(&mut self, agent: &Agent) {
        if agent.is_current() {
            self.current_agent_by_task
                .insert(agent.task_id.0, agent.id.0);
        }
        self.agents_by_task
            .entry(agent.task_id.0)
            .or_default()
            .insert(agent.id.0);
    }

    /// `task` as the board shows it: with its current agent's session facts
    /// and its display name.
    fn view(&self, task: &Task) -> Task {
        let agent = self
            .current_agent_by_task
            .get(&task.id.0)
            .and_then(|id| self.agents.get(id));
        // The current agent is the display agent when there is one
        // (OneOpenAgentPerTask); walk the task's agents only otherwise.
        let display = agent.or_else(|| {
            self.agents_by_task.get(&task.id.0).and_then(|ids| {
                crate::models::display_agent(ids.iter().filter_map(|id| self.agents.get(id)))
            })
        });
        crate::models::with_session_of(task, agent, display.map(|a| a.name.as_str()))
    }

    /// The window of `task`'s current agent, without cloning anything.
    fn current_window_of(&self, task: TaskId) -> bool {
        self.current_agent_by_task
            .get(&task.0)
            .and_then(|id| self.agents.get(id))
            .is_some_and(|a| a.tmux_window.is_some())
    }

    fn unreadable_rows(&self) -> Vec<crate::models::UnreadableRow> {
        self.unreadable_rows_of(|_| true)
    }

    fn unreadable_rows_of(&self, kind: impl Fn(&str) -> bool) -> Vec<crate::models::UnreadableRow> {
        self.unreadable
            .iter()
            .filter(|((k, _), _)| kind(k))
            .map(|((kind, key), u)| crate::models::UnreadableRow {
                kind,
                key: key.clone(),
                reason: u.reason.clone(),
            })
            .collect()
    }

    fn tasks_with_epic(&self) -> Vec<Task> {
        let mut out: Vec<&Task> = self
            .tasks
            .values()
            .filter(|t| t.epic_id.is_some())
            .collect();
        out.sort_by_key(|t| (t.epic_id.map(|e| e.0), t.sort_key()));
        out.into_iter().map(|t| self.view(t)).collect()
    }

    fn task_changes_of(&self, tasks: &std::collections::HashSet<i64>) -> Vec<bindings::TaskChange> {
        self.task_changes
            .values()
            .filter(|c| tasks.contains(&c.task_id))
            .cloned()
            .collect()
    }

    /// The tasks with a ready mark that decodes, ascending.
    fn ready_task_ids(&self) -> Vec<TaskId> {
        self.ready_marks
            .keys()
            .filter(|id| {
                !self
                    .unreadable
                    .contains_key(&(row_kind::READY_MARK, id.to_string()))
            })
            .map(|id| TaskId(*id))
            .collect()
    }

    fn epics_sorted(&self) -> Vec<Epic> {
        sorted_by_key(self.epics.values(), Epic::sort_key)
    }

    fn setting(&self, key: &str) -> Option<String> {
        self.settings
            .values()
            .find(|s| s.key == key)
            .map(|s| s.value.clone())
    }

    fn is_empty(&self) -> bool {
        self.tasks.is_empty()
            && self.unreadable.is_empty()
            && self.epics.is_empty()
            && self.repo_paths.is_empty()
            && self.unreadable_repo_paths.is_empty()
            && self.repo_base_branches.is_empty()
            && self.hosts.is_empty()
            && self.poll_owners.is_empty()
            && self.learnings.is_empty()
            && self.raw_learnings.is_empty()
            && self.learning_retrievals.is_empty()
            && self.raw_learning_retrievals.is_empty()
            && self.subscriptions.is_empty()
            && self.unseen_tasks.is_empty()
            && self.bookmarks.is_empty()
            && self.epic_orchestrations.is_empty()
            && self.ready_marks.is_empty()
            && self.orchestrators.is_empty()
            && self.orchestrator_log.is_empty()
            && self.board_orchestrators.is_empty()
            && self.board_log.is_empty()
            && self.task_changes.is_empty()
            && self.epic_notes.is_empty()
            && self.waiting_items.is_empty()
            && self.user_profiles.is_empty()
            && self.settings.is_empty()
            && self.work_packages.is_empty()
            && self.raw_work_packages.is_empty()
            && self.work_package_links.is_empty()
            && self.raw_work_package_links.is_empty()
            && self.dispatch_requests.is_empty()
            && self.raw_dispatch_requests.is_empty()
            && self.unreadable_dispatch_tasks.is_empty()
            && self.session_requests.is_empty()
            && self.raw_session_requests.is_empty()
            && self.feed_requests.is_empty()
            && self.raw_feed_requests.is_empty()
            && self.agents.is_empty()
    }
}

/// Why a read says nothing, in the words every answer about it uses.
pub const ROWS_NOT_COMPLETE: &str =
    "the shared store is not connected or its rows have not all arrived";

/// A by-key read found no row while the rows were not complete
/// (`sync.allium`: "A read by id says which it was"): the row may be there
/// and not yet delivered, so the miss says nothing about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RowsIncomplete;

impl std::fmt::Display for RowsIncomplete {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(ROWS_NOT_COMPLETE)
    }
}

impl std::error::Error for RowsIncomplete {}

/// The live view of this board's subscriptions.
///
/// Shared between the connection (which writes) and the board (which reads), so
/// every method takes `&self`.
pub struct SharedRows {
    rows: RwLock<Rows>,
    /// Bumped on every mutation. The value is a generation counter rather than
    /// a description of what moved: a board that redraws from the whole set has
    /// no use for a delta, and a signal carrying one would invite a reader to
    /// apply it and drift.
    changed: watch::Sender<u64>,
    /// How many times the rows have become seeded: the number of the current
    /// seeding, so a reader can tell one applied subscription from the next.
    seedings: std::sync::atomic::AtomicU64,
}

impl Default for SharedRows {
    fn default() -> Self {
        Self::new()
    }
}

impl SharedRows {
    pub fn new() -> Self {
        Self {
            rows: RwLock::new(Rows::default()),
            changed: watch::channel(0).0,
            seedings: std::sync::atomic::AtomicU64::new(0),
        }
    }

    /// A receiver that fires whenever anything here moves.
    ///
    /// `watch` rather than a broadcast queue on purpose: a reader that falls
    /// behind should redraw from the current state once, not replay every
    /// intermediate one. Coalescing is the correct behaviour here, not a
    /// limitation being tolerated.
    pub fn changed(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    /// The generation the current contents are at. Test scaffolding and
    /// logging; nothing branches on the value.
    pub fn generation(&self) -> u64 {
        *self.changed.borrow()
    }

    /// Apply a mutation, and wake the board only if `f` says something moved.
    ///
    /// The `bool` is not an optimisation of the redraw — that is idempotent and
    /// cheap. It is what keeps the revision number meaning what
    /// [`Self::generation`]'s readers assume: a no-op remove, or a `clear()` of
    /// an already-empty set, would otherwise advance it and make the board's
    /// tick guard re-read a board nothing had changed. `clear()` runs on every
    /// connect and every disconnect, so on a board with no rows that was a
    /// guaranteed spurious redraw per reconnect.
    fn write(&self, f: impl FnOnce(&mut Rows) -> bool) {
        let mut rows = self.rows.write_unpoisoned();
        let moved = f(&mut rows);
        drop(rows);
        if moved {
            self.changed.send_modify(|generation| *generation += 1);
        }
    }

    /// Take a row kept raw and decoded on read, listing it while it does not
    /// decode (observability.allium: `BulkReadSkipsUndecodableRow`).
    fn upsert_raw<R: Clone + std::fmt::Debug, D>(
        &self,
        kind: &'static str,
        key: i64,
        row: &R,
        decoded: Result<D, decode::DecodeError>,
        table: fn(&mut Rows) -> &mut BTreeMap<i64, R>,
    ) {
        self.write(|rows| {
            match &decoded {
                Ok(_) => rows.unmark_unreadable(kind, key),
                Err(e) => rows.mark_unreadable(kind, key, e, row),
            };
            table(rows).insert(key, row.clone());
            true
        });
    }

    fn read<T>(&self, f: impl FnOnce(&Rows) -> T) -> T {
        let rows = self.rows.read_unpoisoned();
        f(&rows)
    }

    // -- Applying what arrived ---------------------------------------------

    /// Take a row the store delivered, replacing any row with the same id.
    ///
    /// A row that does not decode is DROPPED and logged, not kept in its old
    /// form and not made into an error the caller has to handle. See
    /// `decode`'s header for why refusing beats guessing: a task written by a
    /// newer binary is missing from the board rather than sitting on it under a
    /// plausible wrong status.
    pub fn upsert_task(&self, row: &bindings::Task) {
        if crate::models::is_removed_status(&row.status) {
            // A removed status is dropped on purpose, not a decode failure:
            // no warning, no counter. `RowsWithARemovedStatusAreDropped`.
            tracing::debug!(id = row.id, "skipping a task with a removed status");
            self.remove_task(TaskId(row.id));
            return;
        }
        match decode::task(row) {
            Ok(task) => self.write(|rows| {
                rows.unmark_unreadable(row_kind::TASK, task.id.0);
                rows.raw_tasks.insert(task.id.0, row.clone());
                rows.tasks.insert(task.id.0, task);
                true
            }),
            Err(e) => {
                self.write(|rows| {
                    rows.tasks.remove(&row.id);
                    rows.raw_tasks.remove(&row.id);
                    rows.mark_unreadable(row_kind::TASK, row.id, &e, row)
                });
            }
        }
    }

    pub fn remove_task(&self, id: TaskId) {
        self.write(|rows| {
            let undecodable = rows.unmark_unreadable(row_kind::TASK, id.0);
            rows.raw_tasks.remove(&id.0);
            rows.tasks.remove(&id.0).is_some() || undecodable
        });
    }

    /// A task row left a per-caller view: remove it, unless the row held now is
    /// no longer the one that left.
    ///
    /// A view's rows have no primary key in the bindings, so an update arrives
    /// as INSERT(new) then DELETE(old) with the same id, and the SDK's callback
    /// order for the pair is not ours to rely on. [`Self::remove_task`] on the
    /// delete would erase the row the insert just stored. This removes only
    /// when the stored RAW row equals the one that left. The raw row, not the
    /// decoded task: rows that differ only in a column the decoder ignores
    /// decode equal, and would erase the update (task 98793).
    /// `AViewUpdateNeverErasesTheRow` in `sync.allium`.
    pub fn retire_task(&self, old: &bindings::Task) {
        if decode::task(old).is_err() {
            // Never stored decoded; only its undecodable mark can remain.
            let id = old.id;
            self.write(|rows| rows.retire_unreadable(row_kind::TASK, id, old));
            return;
        }
        self.write(|rows| retire_raw(&mut rows.raw_tasks, &mut rows.tasks, &old.id, old));
    }

    /// An epic row left a per-caller view. As [`Self::retire_task`].
    pub fn retire_epic(&self, old: &bindings::Epic) {
        if decode::epic(old).is_err() {
            self.write(|rows| rows.retire_unreadable(row_kind::EPIC, old.id, old));
            return;
        }
        self.write(|rows| retire_raw(&mut rows.raw_epics, &mut rows.epics, &old.id, old));
    }

    pub fn upsert_epic(&self, row: &bindings::Epic) {
        if crate::models::is_removed_status(&row.status) {
            tracing::debug!(id = row.id, "skipping an epic with a removed status");
            self.remove_epic(EpicId(row.id));
            return;
        }
        match decode::epic(row) {
            Ok(epic) => self.write(|rows| {
                rows.unmark_unreadable(row_kind::EPIC, epic.id.0);
                rows.raw_epics.insert(epic.id.0, row.clone());
                rows.epics.insert(epic.id.0, epic);
                true
            }),
            Err(e) => {
                // As `upsert_task`: a row that stops decoding leaves the
                // board rather than lingering in its old form.
                self.write(|rows| {
                    rows.raw_epics.remove(&row.id);
                    let removed = rows.epics.remove(&row.id).is_some();
                    rows.mark_unreadable(row_kind::EPIC, row.id, &e, row) || removed
                });
            }
        }
    }

    pub fn remove_epic(&self, id: EpicId) {
        self.write(|rows| {
            let unmarked = rows.unmark_unreadable(row_kind::EPIC, id.0);
            rows.raw_epics.remove(&id.0);
            rows.epics.remove(&id.0).is_some() || unmarked
        });
    }

    pub fn upsert_repo_path(&self, row: &bindings::RepoPath) {
        match decode::repo_path(row) {
            Ok(value) => self.write(|rows| {
                rows.unmark_unreadable(row_kind::REPO_PATH, value.id);
                rows.unreadable_repo_paths.remove(&value.id);
                rows.repo_paths.insert(value.id, value);
                true
            }),
            Err(e) => self.write(|rows| {
                let removed = rows.repo_paths.remove(&row.id).is_some();
                rows.unreadable_repo_paths.insert(row.id, row.clone());
                rows.mark_unreadable(row_kind::REPO_PATH, row.id, &e, row) || removed
            }),
        }
    }

    pub fn remove_repo_path(&self, id: i64) {
        self.write(|rows| {
            let unmarked = rows.unmark_unreadable(row_kind::REPO_PATH, id);
            rows.unreadable_repo_paths.remove(&id);
            rows.repo_paths.remove(&id).is_some() || unmarked
        });
    }

    pub fn upsert_repo_base_branch(&self, row: &bindings::RepoBaseBranch) {
        let value = decode::repo_base_branch(row);
        self.write(|rows| {
            rows.repo_base_branches.insert(value.id, value);
            true
        });
    }

    pub fn remove_repo_base_branch(&self, id: i64) {
        self.write(|rows| rows.repo_base_branches.remove(&id).is_some());
    }

    pub fn upsert_host(&self, row: &bindings::Host) {
        let value = decode::host(row);
        self.write(|rows| {
            rows.hosts.insert(value.id.clone(), value);
            true
        });
    }

    pub fn remove_host(&self, id: &str) {
        self.write(|rows| rows.hosts.remove(id).is_some());
    }

    pub fn upsert_poll_owner(&self, row: &bindings::PollOwner) {
        let value = decode::poll_owner(row);
        self.write(|rows| {
            rows.poll_owners_by_scope
                .insert((value.scope.clone(), value.scope_id), value.id);
            rows.raw_poll_owners.insert(value.id, row.clone());
            rows.poll_owners.insert(value.id, value);
            true
        });
    }

    pub fn remove_poll_owner(&self, id: i64) {
        self.write(|rows| match rows.poll_owners.remove(&id) {
            Some(row) => {
                rows.raw_poll_owners.remove(&id);
                rows.poll_owners_by_scope.remove(&(row.scope, row.scope_id));
                true
            }
            None => false,
        })
    }

    pub fn upsert_learning(&self, row: &bindings::Learning) {
        match decode::learning(row) {
            Ok(learning) => {
                let embedding = row.embedding.clone();
                self.write(|rows| {
                    rows.unmark_unreadable(row_kind::LEARNING, learning.id.0);
                    rows.raw_learnings.insert(learning.id.0, row.clone());
                    rows.learnings.insert(learning.id.0, (learning, embedding));
                    true
                })
            }
            Err(e) => {
                // As `upsert_task`: a row that stops decoding leaves the
                // board rather than lingering in its old form.
                self.write(|rows| {
                    rows.raw_learnings.remove(&row.id);
                    let removed = rows.learnings.remove(&row.id).is_some();
                    rows.mark_unreadable(row_kind::LEARNING, row.id, &e, row) || removed
                });
            }
        }
    }

    pub fn remove_learning(&self, id: LearningId) {
        self.write(|rows| {
            let unmarked = rows.unmark_unreadable(row_kind::LEARNING, id.0);
            rows.raw_learnings.remove(&id.0);
            rows.learnings.remove(&id.0).is_some() || unmarked
        });
    }

    pub fn upsert_learning_retrieval(&self, row: &bindings::LearningRetrieval) {
        match decode::learning_retrieval(row) {
            Ok(retrieval) => self.write(|rows| {
                rows.unmark_unreadable(row_kind::LEARNING_RETRIEVAL, row.id);
                rows.raw_learning_retrievals.insert(row.id, row.clone());
                rows.learning_retrievals.insert(retrieval.id, retrieval);
                true
            }),
            Err(e) => {
                self.write(|rows| {
                    rows.raw_learning_retrievals.remove(&row.id);
                    let removed = rows.learning_retrievals.remove(&row.id).is_some();
                    rows.mark_unreadable(row_kind::LEARNING_RETRIEVAL, row.id, &e, row) || removed
                });
            }
        }
    }

    pub fn remove_learning_retrieval(&self, id: i64) {
        self.write(|rows| {
            let unmarked = rows.unmark_unreadable(row_kind::LEARNING_RETRIEVAL, id);
            rows.raw_learning_retrievals.remove(&id);
            rows.learning_retrievals.remove(&id).is_some() || unmarked
        });
    }

    pub fn upsert_subscription(&self, row: &bindings::Subscription) {
        self.write(|rows| {
            rows.subscriptions.insert(row.id.clone(), row.clone());
            true
        });
    }

    pub fn remove_subscription(&self, id: String) {
        self.write(|rows| rows.subscriptions.remove(&id).is_some());
    }

    pub fn retire_subscription(&self, old: &bindings::Subscription) {
        self.write(|rows| remove_if_held(&mut rows.subscriptions, &old.id, old));
    }

    pub fn upsert_unseen_task(&self, row: &bindings::UnseenTask) {
        self.write(|rows| {
            rows.unseen_tasks.insert(row.id.clone(), row.clone());
            true
        });
    }

    pub fn remove_unseen_task(&self, id: String) {
        self.write(|rows| rows.unseen_tasks.remove(&id).is_some());
    }

    pub fn upsert_bookmark(&self, row: &bindings::Bookmark) {
        self.write(|rows| {
            rows.bookmarks.insert(row.id.clone(), row.clone());
            true
        });
    }

    pub fn remove_bookmark(&self, id: String) {
        self.write(|rows| rows.bookmarks.remove(&id).is_some());
    }

    pub fn upsert_epic_orchestration(&self, row: &bindings::HostOrchestration) {
        self.upsert_raw(
            row_kind::EPIC_ORCHESTRATION,
            row.id,
            row,
            decode::epic_orchestration(row),
            |rows| &mut rows.epic_orchestrations,
        );
    }

    /// Removes the switch row `id`.
    pub fn remove_epic_orchestration(&self, id: i64) {
        self.write(|rows| {
            let unmarked = rows.unmark_unreadable(row_kind::EPIC_ORCHESTRATION, id);
            rows.epic_orchestrations.remove(&id).is_some() || unmarked
        });
    }

    /// Every machine's orchestrator switches this subscription holds.
    pub fn epic_orchestrations(&self) -> Vec<bindings::HostOrchestration> {
        self.read(|rows| rows.epic_orchestrations.values().cloned().collect())
    }

    /// `host`'s orchestrator switch on `epic` (`core.allium: EpicOrchestration`).
    pub fn epic_orchestration(
        &self,
        epic: EpicId,
        host: &str,
    ) -> Option<bindings::HostOrchestration> {
        self.read(|rows| {
            rows.epic_orchestrations
                .values()
                .find(|o| o.epic_id == epic.0 && o.host == host)
                .cloned()
        })
    }

    pub fn upsert_ready_mark(&self, row: &bindings::ReadyMark) {
        self.upsert_raw(
            row_kind::READY_MARK,
            row.task_id,
            row,
            decode::ready_mark(row),
            |rows| &mut rows.ready_marks,
        );
    }

    pub fn remove_ready_mark(&self, task: TaskId) {
        self.write(|rows| {
            let unmarked = rows.unmark_unreadable(row_kind::READY_MARK, task.0);
            rows.ready_marks.remove(&task.0).is_some() || unmarked
        });
    }

    /// Every ready mark this subscription holds, by task.
    pub fn ready_marks(&self) -> Vec<bindings::ReadyMark> {
        self.read(|rows| rows.ready_marks.values().cloned().collect())
    }

    /// The tasks with a ready mark (`core.allium: ReadyMark`) that decodes,
    /// ascending; an unreadable mark is listed, not read as a mark.
    pub fn ready_task_ids(&self) -> Vec<TaskId> {
        self.read(Rows::ready_task_ids)
    }

    pub fn upsert_orchestrator(&self, row: &bindings::Orchestrator) {
        self.upsert_raw(
            row_kind::ORCHESTRATOR,
            row.id,
            row,
            decode::orchestrator(row),
            |rows| &mut rows.orchestrators,
        );
    }

    pub fn remove_orchestrator(&self, id: i64) {
        self.write(|rows| {
            let unmarked = rows.unmark_unreadable(row_kind::ORCHESTRATOR, id);
            rows.orchestrators.remove(&id).is_some() || unmarked
        });
    }

    /// Every orchestrator this subscription holds (`core.allium:
    /// Orchestrator`), by id.
    pub fn orchestrators(&self) -> Vec<bindings::Orchestrator> {
        self.read(|rows| rows.orchestrators.values().cloned().collect())
    }

    pub fn upsert_orchestrator_log_entry(&self, row: &bindings::OrchestratorLogEntry) {
        self.upsert_raw(
            row_kind::ORCHESTRATOR_LOG_ENTRY,
            row.id,
            row,
            decode::orchestrator_log_entry(row),
            |rows| &mut rows.orchestrator_log,
        );
    }

    pub fn remove_orchestrator_log_entry(&self, id: i64) {
        self.write(|rows| {
            let unmarked = rows.unmark_unreadable(row_kind::ORCHESTRATOR_LOG_ENTRY, id);
            rows.orchestrator_log.remove(&id).is_some() || unmarked
        });
    }

    /// Every log entry this subscription holds, oldest first.
    pub fn orchestrator_log(&self) -> Vec<bindings::OrchestratorLogEntry> {
        self.read(|rows| rows.orchestrator_log.values().cloned().collect())
    }

    pub fn upsert_board_orchestrator(&self, row: &bindings::BoardOrchestrator) {
        self.upsert_raw(
            row_kind::BOARD_ORCHESTRATOR,
            row.id,
            row,
            decode::board_orchestrator(row),
            |rows| &mut rows.board_orchestrators,
        );
    }

    pub fn remove_board_orchestrator(&self, id: i64) {
        self.write(|rows| {
            let unmarked = rows.unmark_unreadable(row_kind::BOARD_ORCHESTRATOR, id);
            rows.board_orchestrators.remove(&id).is_some() || unmarked
        });
    }

    /// Every board orchestrator this subscription holds (`core.allium:
    /// BoardOrchestrator`), by id.
    pub fn board_orchestrators(&self) -> Vec<bindings::BoardOrchestrator> {
        self.read(|rows| rows.board_orchestrators.values().cloned().collect())
    }

    pub fn upsert_board_log_entry(&self, row: &bindings::BoardLogEntry) {
        self.upsert_raw(
            row_kind::BOARD_LOG_ENTRY,
            row.id,
            row,
            decode::board_log_entry(row),
            |rows| &mut rows.board_log,
        );
    }

    pub fn remove_board_log_entry(&self, id: i64) {
        self.write(|rows| {
            let unmarked = rows.unmark_unreadable(row_kind::BOARD_LOG_ENTRY, id);
            rows.board_log.remove(&id).is_some() || unmarked
        });
    }

    /// Every board log line this subscription holds, oldest first.
    pub fn board_log(&self) -> Vec<bindings::BoardLogEntry> {
        self.read(|rows| rows.board_log.values().cloned().collect())
    }

    pub fn upsert_task_change(&self, row: &bindings::TaskChange) {
        self.upsert_raw(
            row_kind::TASK_CHANGE,
            row.id,
            row,
            decode::task_change(row),
            |rows| &mut rows.task_changes,
        );
    }

    pub fn remove_task_change(&self, id: i64) {
        self.write(|rows| {
            let unmarked = rows.unmark_unreadable(row_kind::TASK_CHANGE, id);
            rows.task_changes.remove(&id).is_some() || unmarked
        });
    }

    /// Every task change this subscription holds, oldest first.
    pub fn task_changes(&self) -> Vec<bindings::TaskChange> {
        self.read(|rows| rows.task_changes.values().cloned().collect())
    }

    /// The changes of `tasks` this subscription holds, oldest first.
    pub fn task_changes_of(
        &self,
        tasks: &std::collections::HashSet<i64>,
    ) -> Vec<bindings::TaskChange> {
        self.read(|rows| rows.task_changes_of(tasks))
    }

    pub fn upsert_epic_note(&self, row: &bindings::EpicNote) {
        self.upsert_raw(
            row_kind::EPIC_NOTE,
            row.id,
            row,
            decode::epic_note(row),
            |rows| &mut rows.epic_notes,
        );
    }

    pub fn remove_epic_note(&self, id: i64) {
        self.write(|rows| {
            let unmarked = rows.unmark_unreadable(row_kind::EPIC_NOTE, id);
            rows.epic_notes.remove(&id).is_some() || unmarked
        });
    }

    /// Every epic note this subscription holds, by id.
    pub fn epic_notes(&self) -> Vec<bindings::EpicNote> {
        self.read(|rows| rows.epic_notes.values().cloned().collect())
    }

    pub fn upsert_waiting_item(&self, row: &bindings::WaitingItem) {
        self.upsert_raw(
            row_kind::WAITING_ITEM,
            row.id,
            row,
            decode::waiting_item(row),
            |rows| &mut rows.waiting_items,
        );
    }

    pub fn remove_waiting_item(&self, id: i64) {
        self.write(|rows| {
            let unmarked = rows.unmark_unreadable(row_kind::WAITING_ITEM, id);
            rows.waiting_items.remove(&id).is_some() || unmarked
        });
    }

    /// Every waiting item this subscription holds, by id.
    pub fn waiting_items(&self) -> Vec<bindings::WaitingItem> {
        self.read(|rows| rows.waiting_items.values().cloned().collect())
    }

    /// The ready mark on `task` (`core.allium: ReadyMark`).
    pub fn ready_mark(&self, task: TaskId) -> Option<bindings::ReadyMark> {
        self.read(|rows| rows.ready_marks.get(&task.0).cloned())
    }

    /// The tasks this person has bookmarked, ascending (`core.allium:
    /// Bookmark`). The rows are already this person's own.
    pub fn bookmarked_task_ids(&self) -> Vec<TaskId> {
        self.read(|rows| {
            let mut ids: Vec<TaskId> = rows.bookmarks.values().map(|b| TaskId(b.task_id)).collect();
            ids.sort_unstable();
            ids
        })
    }

    /// The tasks `subscriber` has bookmarked, ascending. For a store whose rows
    /// hold more than one person's marks (the in-memory twin); a subscription
    /// delivers only the caller's own, so [`Self::bookmarked_task_ids`] is the
    /// same list there.
    pub fn bookmarked_task_ids_of(&self, subscriber: &str) -> Vec<TaskId> {
        self.read(|rows| {
            let mut ids: Vec<TaskId> = rows
                .bookmarks
                .values()
                .filter(|b| b.subscriber == subscriber)
                .map(|b| TaskId(b.task_id))
                .collect();
            ids.sort_unstable();
            ids
        })
    }

    /// [`Self::bookmarked_task_ids_of`] for the unseen marks.
    pub fn unseen_task_ids_of(&self, subscriber: &str) -> Vec<TaskId> {
        self.read(|rows| {
            let mut ids: Vec<TaskId> = rows
                .unseen_tasks
                .values()
                .filter(|u| u.subscriber == subscriber)
                .map(|u| TaskId(u.task_id))
                .collect();
            ids.sort_unstable();
            ids
        })
    }

    /// The tasks this person has not yet seen, ascending
    /// (`core.allium: UnseenTask`). The rows are already this person's own.
    pub fn unseen_task_ids(&self) -> Vec<TaskId> {
        self.read(|rows| {
            let mut ids: Vec<TaskId> = rows
                .unseen_tasks
                .values()
                .map(|u| TaskId(u.task_id))
                .collect();
            ids.sort_unstable();
            ids
        })
    }

    pub fn upsert_user_profile(&self, row: &bindings::UserProfile) {
        self.write(|rows| {
            rows.user_profiles.insert(row.identity.clone(), row.clone());
            true
        });
    }

    pub fn remove_user_profile(&self, identity: String) {
        self.write(|rows| rows.user_profiles.remove(&identity).is_some());
    }

    /// Every profile, by identity: the directory of people.
    pub fn user_profiles(&self) -> Vec<bindings::UserProfile> {
        self.read(|rows| rows.user_profiles.values().cloned().collect())
    }

    /// The display name `identity` has set, or `""` when none is set or no
    /// profile is held.
    pub fn display_name_of(&self, identity: &str) -> String {
        self.read(|rows| {
            rows.user_profiles
                .get(identity)
                .map(|p| p.display_name.clone())
                .unwrap_or_default()
        })
    }

    /// `identity` as a card or tool result names them
    /// (`people.allium: UserProfile.shown_name`).
    pub fn shown_name_of(&self, identity: &str) -> String {
        self.read(|rows| {
            let name = rows
                .user_profiles
                .get(identity)
                .map_or("", |p| p.display_name.as_str());
            crate::models::shown_name(name, identity)
        })
    }

    pub fn upsert_setting(&self, row: &bindings::Setting) {
        self.write(|rows| {
            rows.settings.insert(row.id.clone(), row.clone());
            true
        });
    }

    pub fn remove_setting(&self, id: String) {
        self.write(|rows| rows.settings.remove(&id).is_some());
    }

    pub fn upsert_work_package(&self, row: &bindings::WorkPackage) {
        match decode::work_package(row) {
            Ok(package) => self.write(|rows| {
                rows.unmark_unreadable(row_kind::WORK_PACKAGE, row.id);
                rows.raw_work_packages.insert(row.id, row.clone());
                rows.work_packages.insert(package.id.0, package);
                true
            }),
            Err(e) => {
                self.write(|rows| {
                    rows.raw_work_packages.remove(&row.id);
                    let removed = rows.work_packages.remove(&row.id).is_some();
                    rows.mark_unreadable(row_kind::WORK_PACKAGE, row.id, &e, row) || removed
                });
            }
        }
    }

    pub fn remove_work_package(&self, id: WorkPackageId) {
        self.write(|rows| {
            let unmarked = rows.unmark_unreadable(row_kind::WORK_PACKAGE, id.0);
            rows.raw_work_packages.remove(&id.0);
            rows.work_packages.remove(&id.0).is_some() || unmarked
        });
    }

    pub fn upsert_work_package_link(&self, row: &bindings::WorkPackageLink) {
        match decode::work_package_link(row) {
            Ok(link) => self.write(|rows| {
                rows.unmark_unreadable(row_kind::WORK_PACKAGE_LINK, &row.id);
                rows.work_package_links.insert(row.id.clone(), link);
                rows.raw_work_package_links
                    .insert(row.id.clone(), row.clone());
                true
            }),
            Err(e) => {
                self.write(|rows| {
                    rows.raw_work_package_links.remove(&row.id);
                    let removed = rows.work_package_links.remove(&row.id).is_some();
                    rows.mark_unreadable(row_kind::WORK_PACKAGE_LINK, &row.id, &e, row) || removed
                });
            }
        }
    }

    pub fn remove_work_package_link(&self, id: String) {
        self.write(|rows| {
            let unmarked = rows.unmark_unreadable(row_kind::WORK_PACKAGE_LINK, &id);
            rows.raw_work_package_links.remove(&id);
            rows.work_package_links.remove(&id).is_some() || unmarked
        });
    }

    /// A dispatch request row (`store-split.allium: DispatchRequest`). An undecodable one is dropped,
    /// as a task is: read as open or as finished it would drive the dispatch
    /// feedback wrongly either way.
    pub fn upsert_dispatch_request(&self, row: &bindings::DispatchRequest) {
        match decode::dispatch_request(row) {
            Ok(request) => self.write(|rows| {
                rows.unmark_unreadable(row_kind::DISPATCH_REQUEST, row.id);
                rows.unreadable_dispatch_tasks.remove(&row.id);
                rows.raw_dispatch_requests.insert(row.id, row.clone());
                rows.dispatch_requests.insert(request.id.0, request);
                true
            }),
            Err(e) => {
                self.write(|rows| {
                    rows.raw_dispatch_requests.remove(&row.id);
                    rows.unreadable_dispatch_tasks.insert(row.id, row.task_id);
                    let removed = rows.dispatch_requests.remove(&row.id).is_some();
                    rows.mark_unreadable(row_kind::DISPATCH_REQUEST, row.id, &e, row) || removed
                });
            }
        }
    }

    pub fn remove_dispatch_request(&self, id: i64) {
        self.write(|rows| {
            let unmarked = rows.unmark_unreadable(row_kind::DISPATCH_REQUEST, id);
            rows.unreadable_dispatch_tasks.remove(&id);
            rows.raw_dispatch_requests.remove(&id);
            rows.dispatch_requests.remove(&id).is_some() || unmarked
        });
    }

    /// An agent row (agents A1). An undecodable one is dropped, as a task is.
    pub fn upsert_agent(&self, row: &bindings::Agent) {
        match decode::agent(row) {
            Ok(agent) => self.write(|rows| {
                rows.unmark_unreadable(row_kind::AGENT, row.id);
                rows.index_agent_out(agent.id.0);
                rows.index_agent_in(&agent);
                rows.raw_agents.insert(agent.id.0, row.clone());
                rows.agents.insert(agent.id.0, agent);
                true
            }),
            Err(e) => {
                self.write(|rows| {
                    rows.index_agent_out(row.id);
                    rows.raw_agents.remove(&row.id);
                    let removed = rows.agents.remove(&row.id).is_some();
                    rows.mark_unreadable(row_kind::AGENT, row.id, &e, row) || removed
                });
            }
        }
    }

    pub fn remove_agent(&self, id: AgentId) {
        self.write(|rows| {
            rows.index_agent_out(id.0);
            let unmarked = rows.unmark_unreadable(row_kind::AGENT, id.0);
            rows.raw_agents.remove(&id.0);
            rows.agents.remove(&id.0).is_some() || unmarked
        });
    }

    /// A session request row (`store-split.allium: SessionRequest`). An undecodable one is dropped,
    /// as a dispatch request is: read as open or as finished it would drive the
    /// `session_wrap-up` wait and the exit token wrongly either way.
    pub fn upsert_session_request(&self, row: &bindings::SessionRequest) {
        match decode::session_request(row) {
            Ok(request) => self.write(|rows| {
                rows.unmark_unreadable(row_kind::SESSION_REQUEST, row.id);
                rows.raw_session_requests.insert(row.id, row.clone());
                rows.session_requests.insert(request.id.0, request);
                true
            }),
            Err(e) => {
                self.write(|rows| {
                    rows.raw_session_requests.remove(&row.id);
                    let removed = rows.session_requests.remove(&row.id).is_some();
                    rows.mark_unreadable(row_kind::SESSION_REQUEST, row.id, &e, row) || removed
                });
            }
        }
    }

    /// A feed request row. An undecodable one is dropped, as a session request
    /// is.
    pub fn upsert_feed_request(&self, row: &bindings::FeedRequest) {
        match decode::feed_request(row) {
            Ok(request) => self.write(|rows| {
                rows.unmark_unreadable(row_kind::FEED_REQUEST, row.id);
                rows.raw_feed_requests.insert(row.id, row.clone());
                rows.feed_requests.insert(request.id.0, request);
                true
            }),
            Err(e) => {
                self.write(|rows| {
                    rows.raw_feed_requests.remove(&row.id);
                    let removed = rows.feed_requests.remove(&row.id).is_some();
                    rows.mark_unreadable(row_kind::FEED_REQUEST, row.id, &e, row) || removed
                });
            }
        }
    }

    pub fn remove_feed_request(&self, id: i64) {
        self.write(|rows| {
            let unmarked = rows.unmark_unreadable(row_kind::FEED_REQUEST, id);
            rows.raw_feed_requests.remove(&id);
            rows.feed_requests.remove(&id).is_some() || unmarked
        });
    }

    pub fn retire_feed_request(&self, old: &bindings::FeedRequest) {
        if decode::feed_request(old).is_err() {
            self.write(|rows| rows.retire_unreadable(row_kind::FEED_REQUEST, old.id, old));
            return;
        }
        self.write(|rows| {
            retire_raw(
                &mut rows.raw_feed_requests,
                &mut rows.feed_requests,
                &old.id,
                old,
            )
        });
    }

    /// Every feed request row this subscription holds — this host's, in every
    /// state — oldest first (by id).
    pub fn feed_requests(&self) -> Vec<FeedRequest> {
        self.read(|rows| rows.feed_requests.values().cloned().collect())
    }

    pub fn remove_session_request(&self, id: i64) {
        self.write(|rows| {
            let unmarked = rows.unmark_unreadable(row_kind::SESSION_REQUEST, id);
            rows.raw_session_requests.remove(&id);
            rows.session_requests.remove(&id).is_some() || unmarked
        });
    }

    // -- Rows that left a per-caller view ---------------------------------
    //
    // A view's rows have no primary key in the bindings, so an update arrives
    // as INSERT(new) then DELETE(old) with the same id, in an order that is not
    // ours to rely on. Each `retire_*` below removes the id only while the row
    // held is the one that left (`sync.allium: AViewUpdateNeverErasesTheRow`);
    // a row that cannot be decoded was never stored, so nothing of it is held.

    pub fn retire_work_package(&self, old: &bindings::WorkPackage) {
        if decode::work_package(old).is_err() {
            self.write(|rows| rows.retire_unreadable(row_kind::WORK_PACKAGE, old.id, old));
            return;
        }
        self.write(|rows| {
            retire_raw(
                &mut rows.raw_work_packages,
                &mut rows.work_packages,
                &old.id,
                old,
            )
        });
    }

    /// Compared RAW: the decoded link drops `created_at`, so rows that differ
    /// only there decode equal and a decoded compare erased the update.
    pub fn retire_work_package_link(&self, old: &bindings::WorkPackageLink) {
        if decode::work_package_link(old).is_err() {
            self.write(|rows| rows.retire_unreadable(row_kind::WORK_PACKAGE_LINK, &old.id, old));
            return;
        }
        self.write(|rows| {
            retire_raw(
                &mut rows.raw_work_package_links,
                &mut rows.work_package_links,
                &old.id,
                old,
            )
        });
    }

    pub fn retire_poll_owner(&self, old: &bindings::PollOwner) {
        let decoded = decode::poll_owner(old);
        self.write(|rows| {
            let held = remove_if_held(&mut rows.raw_poll_owners, &old.id, old);
            if held {
                rows.poll_owners.remove(&old.id);
                rows.poll_owners_by_scope
                    .remove(&(decoded.scope.clone(), decoded.scope_id));
            }
            held
        });
    }

    pub fn retire_learning(&self, old: &bindings::Learning) {
        if decode::learning(old).is_err() {
            self.write(|rows| rows.retire_unreadable(row_kind::LEARNING, old.id, old));
            return;
        }
        self.write(|rows| retire_raw(&mut rows.raw_learnings, &mut rows.learnings, &old.id, old));
    }

    pub fn retire_learning_retrieval(&self, old: &bindings::LearningRetrieval) {
        if decode::learning_retrieval(old).is_err() {
            self.write(|rows| rows.retire_unreadable(row_kind::LEARNING_RETRIEVAL, old.id, old));
            return;
        }
        self.write(|rows| {
            retire_raw(
                &mut rows.raw_learning_retrievals,
                &mut rows.learning_retrievals,
                &old.id,
                old,
            )
        });
    }

    pub fn retire_unseen_task(&self, old: &bindings::UnseenTask) {
        self.write(|rows| remove_if_held(&mut rows.unseen_tasks, &old.id, old));
    }

    pub fn retire_bookmark(&self, old: &bindings::Bookmark) {
        self.write(|rows| remove_if_held(&mut rows.bookmarks, &old.id, old));
    }

    pub fn retire_epic_orchestration(&self, old: &bindings::HostOrchestration) {
        self.write(|rows| {
            let unmarked = rows.retire_unreadable(row_kind::EPIC_ORCHESTRATION, old.id, old);
            remove_if_held(&mut rows.epic_orchestrations, &old.id, old) || unmarked
        });
    }

    pub fn retire_orchestrator(&self, old: &bindings::Orchestrator) {
        self.write(|rows| {
            let unmarked = rows.retire_unreadable(row_kind::ORCHESTRATOR, old.id, old);
            remove_if_held(&mut rows.orchestrators, &old.id, old) || unmarked
        });
    }

    pub fn retire_orchestrator_log_entry(&self, old: &bindings::OrchestratorLogEntry) {
        self.write(|rows| {
            let unmarked = rows.retire_unreadable(row_kind::ORCHESTRATOR_LOG_ENTRY, old.id, old);
            remove_if_held(&mut rows.orchestrator_log, &old.id, old) || unmarked
        });
    }

    pub fn retire_board_orchestrator(&self, old: &bindings::BoardOrchestrator) {
        self.write(|rows| {
            let unmarked = rows.retire_unreadable(row_kind::BOARD_ORCHESTRATOR, old.id, old);
            remove_if_held(&mut rows.board_orchestrators, &old.id, old) || unmarked
        });
    }

    pub fn retire_board_log_entry(&self, old: &bindings::BoardLogEntry) {
        self.write(|rows| {
            let unmarked = rows.retire_unreadable(row_kind::BOARD_LOG_ENTRY, old.id, old);
            remove_if_held(&mut rows.board_log, &old.id, old) || unmarked
        });
    }

    pub fn retire_task_change(&self, old: &bindings::TaskChange) {
        self.write(|rows| {
            let unmarked = rows.retire_unreadable(row_kind::TASK_CHANGE, old.id, old);
            remove_if_held(&mut rows.task_changes, &old.id, old) || unmarked
        });
    }

    pub fn retire_epic_note(&self, old: &bindings::EpicNote) {
        self.write(|rows| {
            let unmarked = rows.retire_unreadable(row_kind::EPIC_NOTE, old.id, old);
            remove_if_held(&mut rows.epic_notes, &old.id, old) || unmarked
        });
    }

    pub fn retire_waiting_item(&self, old: &bindings::WaitingItem) {
        self.write(|rows| {
            let unmarked = rows.retire_unreadable(row_kind::WAITING_ITEM, old.id, old);
            remove_if_held(&mut rows.waiting_items, &old.id, old) || unmarked
        });
    }

    pub fn retire_ready_mark(&self, old: &bindings::ReadyMark) {
        self.write(|rows| {
            let unmarked = rows.retire_unreadable(row_kind::READY_MARK, old.task_id, old);
            remove_if_held(&mut rows.ready_marks, &old.task_id, old) || unmarked
        });
    }

    pub fn retire_setting(&self, old: &bindings::Setting) {
        self.write(|rows| remove_if_held(&mut rows.settings, &old.id, old));
    }

    pub fn retire_dispatch_request(&self, old: &bindings::DispatchRequest) {
        if decode::dispatch_request(old).is_err() {
            self.write(|rows| {
                let held = rows.retire_unreadable(row_kind::DISPATCH_REQUEST, old.id, old);
                if held {
                    rows.unreadable_dispatch_tasks.remove(&old.id);
                }
                held
            });
            return;
        }
        self.write(|rows| {
            retire_raw(
                &mut rows.raw_dispatch_requests,
                &mut rows.dispatch_requests,
                &old.id,
                old,
            )
        });
    }

    pub fn retire_session_request(&self, old: &bindings::SessionRequest) {
        if decode::session_request(old).is_err() {
            self.write(|rows| rows.retire_unreadable(row_kind::SESSION_REQUEST, old.id, old));
            return;
        }
        self.write(|rows| {
            retire_raw(
                &mut rows.raw_session_requests,
                &mut rows.session_requests,
                &old.id,
                old,
            )
        });
    }

    pub fn retire_agent(&self, old: &bindings::Agent) {
        if decode::agent(old).is_err() {
            self.write(|rows| rows.retire_unreadable(row_kind::AGENT, old.id, old));
            return;
        }
        self.write(|rows| {
            if rows.raw_agents.get(&old.id) == Some(old) {
                rows.index_agent_out(old.id);
                rows.raw_agents.remove(&old.id);
                rows.agents.remove(&old.id);
                true
            } else {
                false
            }
        });
    }

    /// Drop everything.
    ///
    /// Called when a connection goes down. The rows belonged to that
    /// subscription and the next one re-delivers them from scratch; keeping
    /// them across the gap is exactly the read-through this type does not do,
    /// and would put a board's stale contents on screen with no indication that
    /// nothing behind them is live.
    pub fn clear(&self) {
        self.write(|rows| {
            let had_rows = !rows.is_empty();
            *rows = Rows::default();
            had_rows
        });
    }

    /// The subscription's initial rows are all here (`sync.allium:
    /// InitialSubscriptionApplied`).
    pub fn mark_seeded(&self) {
        self.write(|rows| {
            let newly = !std::mem::replace(&mut rows.seeded, true);
            if newly {
                self.seedings
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            newly
        });
    }

    /// The number of the current seeding while the rows are complete
    /// (`sync.allium: board_rows_complete()`), `None` otherwise. Equal
    /// numbers before and after a read mean it read one applied subscription.
    pub fn seeding(&self) -> Option<u64> {
        self.read(|rows| {
            rows.seeded
                .then(|| self.seedings.load(std::sync::atomic::Ordering::SeqCst))
        })
    }

    /// A drop was noticed: the rows stay until the next step clears them, but
    /// no longer count as complete (`sync.allium: board_rows_complete()`).
    pub fn mark_unseeded(&self) {
        self.write(|rows| std::mem::replace(&mut rows.seeded, false));
    }

    /// `sync.allium: board_rows_complete()`: the current subscription is
    /// applied and its initial rows are in.
    pub fn is_seeded(&self) -> bool {
        self.read(|rows| rows.seeded)
    }

    // -- By-key reads ------------------------------------------------------

    /// What `find` finds, judged under the same lock as the rows'
    /// completeness: a miss is `Ok(None)` only on seeded rows.
    fn keyed<T>(&self, find: impl FnOnce(&Rows) -> Option<T>) -> Result<Option<T>, RowsIncomplete> {
        self.read(|rows| match find(rows) {
            Some(found) => Ok(Some(found)),
            None if rows.seeded => Ok(None),
            None => Err(RowsIncomplete),
        })
    }

    /// [`Self::task`], as a by-key read.
    pub fn find_task(&self, id: TaskId) -> Result<Option<Task>, RowsIncomplete> {
        self.keyed(|rows| rows.tasks.get(&id.0).map(|t| rows.view(t)))
    }

    /// [`Self::epic`], as a by-key read.
    pub fn find_epic(&self, id: EpicId) -> Result<Option<Epic>, RowsIncomplete> {
        self.keyed(|rows| rows.epics.get(&id.0).cloned())
    }

    /// [`Self::setting`], as a by-key read.
    pub fn find_setting(&self, key: &str) -> Result<Option<String>, RowsIncomplete> {
        self.keyed(|rows| rows.setting(key))
    }

    /// [`Self::learning`], as a by-key read.
    pub fn find_learning(&self, id: LearningId) -> Result<Option<Learning>, RowsIncomplete> {
        self.keyed(|rows| rows.learnings.get(&id.0).map(|(l, _)| l.clone()))
    }

    /// The orchestrator row named `name`, as a by-key read.
    pub fn find_orchestrator(
        &self,
        name: &str,
    ) -> Result<Option<bindings::Orchestrator>, RowsIncomplete> {
        self.keyed(|rows| {
            rows.orchestrators
                .values()
                .find(|row| row.name == name)
                .cloned()
        })
    }

    // -- Reading -----------------------------------------------------------

    /// What the orchestrator tick reads, taken under one lock so no row can
    /// change between its parts; `None` until the rows are seeded. Only the
    /// unreadable rows of `kinds` are listed, and no task, item, mark,
    /// change, log entry or request when nothing is orchestrated.
    pub fn orchestrator_tick(
        &self,
        kinds: &[&str],
        settings_key: &str,
        host: &str,
    ) -> Option<OrchestratorTickRows> {
        self.read(|rows| {
            if !rows.seeded {
                return None;
            }
            let orchestrations: Vec<_> = rows
                .epic_orchestrations
                .values()
                .filter(|o| o.host == host)
                .cloned()
                .collect();
            let board_live = rows
                .board_orchestrators
                .values()
                .any(|b| b.host == host && !b.tmux_window.is_empty());
            let orchestrated = !orchestrations.is_empty()
                || rows.orchestrators.values().any(|o| o.host == host)
                || board_live;
            let mut tick = OrchestratorTickRows {
                unreadable: rows.unreadable_rows_of(|k| kinds.contains(&k)),
                orchestrations,
                orchestrators: rows.orchestrators.values().cloned().collect(),
                epics: rows.epics_sorted(),
                setting: rows.setting(settings_key),
                board_orchestrator: rows
                    .board_orchestrators
                    .values()
                    .find(|b| b.host == host)
                    .cloned(),
                ..OrchestratorTickRows::default()
            };
            if orchestrated {
                tick.tasks_with_epic = rows.tasks_with_epic();
                let ids: std::collections::HashSet<i64> =
                    tick.tasks_with_epic.iter().map(|t| t.id.0).collect();
                tick.task_changes = rows.task_changes_of(&ids);
                tick.waiting_items = rows.waiting_items.values().cloned().collect();
                tick.ready_task_ids = rows.ready_task_ids();
                tick.orchestrator_log = rows
                    .orchestrator_log
                    .values()
                    .filter(|e| e.host == host)
                    .cloned()
                    .collect();
                tick.dispatch_requests = rows.dispatch_requests.values().cloned().collect();
            }
            Some(tick)
        })
    }

    /// Every task, ordered as `TaskRead::list_all` orders them:
    /// `COALESCE(sort_order, id) ASC, id ASC`.
    pub fn tasks(&self) -> Vec<Task> {
        self.read(|rows| {
            sorted_by_key(rows.tasks.values(), Task::sort_key)
                .iter()
                .map(|t| rows.view(t))
                .collect()
        })
    }

    pub fn task(&self, id: TaskId) -> Option<Task> {
        self.read(|rows| rows.tasks.get(&id.0).map(|t| rows.view(t)))
    }

    /// Tasks under one epic, in the same order.
    pub fn tasks_for_epic(&self, epic: EpicId) -> Vec<Task> {
        self.read(|rows| {
            sorted_by_key(
                rows.tasks.values().filter(|t| t.epic_id == Some(epic)),
                Task::sort_key,
            )
            .iter()
            .map(|t| rows.view(t))
            .collect()
        })
    }

    /// Every row the store delivered that this board cannot decode, by kind
    /// and key (observability.allium: `BulkReadSkipsUndecodableRow`).
    pub fn unreadable_rows(&self) -> Vec<crate::models::UnreadableRow> {
        self.read(Rows::unreadable_rows)
    }

    /// How many rows [`Self::unreadable_rows`] lists.
    pub fn unreadable_count(&self) -> usize {
        self.read(|rows| rows.unreadable.len())
    }

    /// Why the `kind` row `key` did not decode, when the board holds one that
    /// did not.
    pub fn unreadable_reason(&self, kind: &str, key: &str) -> Option<String> {
        self.read(|rows| {
            rows.unreadable
                .iter()
                .find(|((k, held), _)| *k == kind && held == key)
                .map(|(_, u)| u.reason.clone())
        })
    }

    /// Why the task row the store delivered for `id` did not decode, when it
    /// did not. The kept raw row is decoded again to name the reason
    /// (observability.allium: `ReadByIdReportsAnUndecodableTask`).
    pub fn undecodable_task_reason(&self, id: TaskId) -> Option<String> {
        self.unreadable_reason(row_kind::TASK, &id.0.to_string())
    }

    /// Whether `id` is held, without cloning it.
    pub fn has_task(&self, id: TaskId) -> bool {
        self.read(|rows| rows.tasks.contains_key(&id.0))
    }

    /// The agent-tree pane's agents, ordered by id — the `list_agent_tasks`
    /// query: Running or Review tasks with a tmux window (`Task::is_live_agent`)
    /// and those with a worktree and none (`Task::is_detached`), split in one
    /// pass under one read, so a task is never in both lists or neither.
    /// Filtered before anything is cloned: every shown pane polls this each
    /// second.
    pub fn agent_tasks(&self) -> (Vec<Task>, Vec<Task>) {
        use crate::models::TaskStatus;
        self.read(|rows| {
            let (mut live, mut detached) = (Vec::new(), Vec::new());
            for t in rows.tasks.values() {
                if !matches!(t.status, TaskStatus::Running | TaskStatus::Review) {
                    continue;
                }
                if rows.current_window_of(t.id) {
                    live.push(rows.view(t));
                } else if t.worktree.is_some() {
                    detached.push(rows.view(t));
                }
            }
            (live, detached)
        })
    }

    /// The lowest-id task whose plan is `plan`.
    pub fn task_by_plan(&self, plan: &str) -> Option<Task> {
        self.read(|rows| {
            rows.tasks
                .values()
                .find(|t| t.plan_path.as_deref() == Some(plan))
                .map(|t| rows.view(t))
        })
    }

    /// Every task with an epic, ordered `epic_id ASC, COALESCE(sort_order, id)
    /// ASC, id ASC` — the `list_all_tasks_with_epic_id` query.
    pub fn tasks_with_epic(&self) -> Vec<Task> {
        self.read(Rows::tasks_with_epic)
    }

    /// Epics whose parent is `parent` (`None` for the roots), in
    /// [`Self::epics`]'s order.
    pub fn epics_with_parent(&self, parent: Option<EpicId>) -> Vec<Epic> {
        self.read(|rows| {
            sorted_by_key(
                rows.epics.values().filter(|e| e.parent_epic_id == parent),
                Epic::sort_key,
            )
        })
    }

    pub fn epics(&self) -> Vec<Epic> {
        self.read(Rows::epics_sorted)
    }

    pub fn epic(&self, id: EpicId) -> Option<Epic> {
        self.read(|rows| rows.epics.get(&id.0).cloned())
    }

    /// Every work package, oldest first (by id). `created_by` is the creator
    /// AS SHOWN (`people.allium: CreatorIsShownByName`): their display
    /// name, or the identity's prefix when they have set none.
    pub fn work_packages(&self) -> Vec<WorkPackage> {
        self.read(|rows| {
            rows.work_packages
                .values()
                .cloned()
                .map(|mut package| {
                    if let Some(identity) = package.created_by.take() {
                        let name = rows
                            .user_profiles
                            .get(&identity)
                            .map_or("", |p| p.display_name.as_str());
                        package.created_by = Some(crate::models::shown_name(name, &identity));
                    }
                    package
                })
                .collect()
        })
    }

    /// Every work package link, ordered by package id, then the item's kind
    /// and id — the order the derived key would sort in if its ids were
    /// numbers rather than text.
    pub fn work_package_links(&self) -> Vec<WorkPackageLink> {
        self.read(|rows| {
            let mut out: Vec<WorkPackageLink> = rows.work_package_links.values().copied().collect();
            out.sort_by_key(|l| (l.work_package_id, l.item));
            out
        })
    }

    // `hosts` has one reader, `host_owner`: whose machine is this host, for
    // the feed gate (`feeds.allium: FeedCommandRunsOnSettersHost`).
    //
    // `poll_owners` is the exception, added in Phase 7: `PollPrStatus`/
    // `FeedTick` need "who owns this scope?" on every tick, so this reader
    // arrives with its own consumer rather than waiting the way `hosts` is.

    /// The owner of the host `host_id`, or `None` when the host is unknown or
    /// has no owner. `core.allium: Host.owner`.
    pub fn host_owner(&self, host_id: &str) -> Option<String> {
        self.read(|rows| rows.hosts.get(host_id).and_then(|h| h.owner.clone()))
    }

    /// The `PollOwner` row for `(scope, scope_id)`, or `None` if unclaimed.
    /// `core.allium: PollOwner`.
    pub fn poll_owner(&self, target: PollScopeId) -> Option<PollOwnerRow> {
        let (scope, scope_id) = target.wire();
        self.read(|rows| {
            let id = rows
                .poll_owners_by_scope
                .get(&(scope.to_string(), scope_id))?;
            rows.poll_owners.get(id).cloned()
        })
    }

    /// One dispatch request row by id; an error when it is unreadable.
    pub fn dispatch_request(
        &self,
        id: DispatchRequestId,
    ) -> anyhow::Result<Option<DispatchRequest>> {
        self.read(|rows| rows.by_id(row_kind::DISPATCH_REQUEST, id.0, &rows.dispatch_requests))
    }

    /// Every dispatch request row this subscription holds — this host's, in
    /// every state — oldest first (by id).
    pub fn dispatch_requests(&self) -> Vec<DispatchRequest> {
        self.read(|rows| rows.dispatch_requests.values().cloned().collect())
    }

    /// Every agent row, current and ended, oldest first (by id).
    pub fn agents(&self) -> Vec<Agent> {
        self.read(|rows| rows.agents.values().cloned().collect())
    }

    /// `current_agent(task)`: the task's one current agent, if this
    /// subscription holds it (`agents.allium: OneCurrentAgentPerTask`).
    pub fn current_agent(&self, task: TaskId) -> Option<Agent> {
        self.read(|rows| {
            rows.current_agent_by_task
                .get(&task.0)
                .and_then(|id| rows.agents.get(id))
                .cloned()
        })
    }

    /// One session request row by id; an error when it is unreadable.
    pub fn session_request(&self, id: SessionRequestId) -> anyhow::Result<Option<SessionRequest>> {
        self.read(|rows| rows.by_id(row_kind::SESSION_REQUEST, id.0, &rows.session_requests))
    }

    /// Every session request row this subscription holds — this host's, in
    /// every state — oldest first (by id).
    pub fn session_requests(&self) -> Vec<SessionRequest> {
        self.read(|rows| rows.session_requests.values().cloned().collect())
    }

    /// `task`'s most recent dispatch request (the highest id), if this
    /// subscription holds one; an error when that one is unreadable.
    pub fn latest_dispatch_request_for_task(
        &self,
        task: TaskId,
    ) -> anyhow::Result<Option<DispatchRequest>> {
        self.read(|rows| {
            let readable = rows
                .dispatch_requests
                .values()
                .rev()
                .find(|r| r.task_id == task);
            let unreadable = rows
                .unreadable_dispatch_tasks
                .iter()
                .rev()
                .find(|(_, t)| **t == task.0)
                .map(|(id, _)| *id);
            match unreadable {
                Some(id) if Some(id) > readable.map(|r| r.id.0) => rows
                    .unreadable_error(row_kind::DISPATCH_REQUEST, id)
                    .map(|()| None),
                _ => Ok(readable.cloned()),
            }
        })
    }

    /// The repo paths, most recently used first: `last_used DESC, id ASC`.
    ///
    /// The ascending tiebreak looks backwards beside `base_branches` below, and
    /// is deliberate: `last_used` has whole-second resolution, so paths saved in
    /// one second tie, and the retired SQLite store broke that tie by rowid
    /// ascending. Matching it is what keeps the picker's order the order it has
    /// always had.
    pub fn repo_paths(&self) -> Vec<String> {
        self.read(|rows| {
            let mut out: Vec<&RepoPathRow> = rows.repo_paths.values().collect();
            out.sort_by(|a, b| b.last_used.cmp(&a.last_used).then(a.id.cmp(&b.id)));
            // One row per (path, host): a path several hosts saved is listed once.
            let mut seen = std::collections::HashSet::new();
            out.into_iter()
                .filter(|row| seen.insert(row.path.as_str()))
                .map(|row| row.path.clone())
                .collect()
        })
    }

    /// The paths `host` saved, in [`Self::repo_paths`]'s order. A row with no
    /// recorded host belongs to no one, so it is in nobody's list; see
    /// [`Self::repo_paths_unowned`].
    pub fn repo_paths_saved_by(&self, host: &str) -> Vec<String> {
        self.read(|rows| {
            let mut out: Vec<&RepoPathRow> = rows
                .repo_paths
                .values()
                .filter(|row| !row.host.is_empty() && row.host == host)
                .collect();
            out.sort_by(|a, b| b.last_used.cmp(&a.last_used).then(a.id.cmp(&b.id)));
            out.into_iter().map(|row| row.path.clone()).collect()
        })
    }

    /// The paths `host` saved whose row has no GitHub path yet: rows saved
    /// before the board stamped one. Unordered.
    pub fn repo_paths_saved_by_without_github(&self, host: &str) -> Vec<String> {
        self.read(|rows| {
            rows.repo_paths
                .values()
                .filter(|row| {
                    !row.host.is_empty() && row.host == host && row.github_path.is_empty()
                })
                .map(|row| row.path.clone())
                .collect()
        })
    }

    /// The distinct paths that have a row `host` does not own: another
    /// host's, or one saved before rows carried a host. Unordered.
    pub fn repo_paths_saved_by_others(&self, host: &str) -> Vec<String> {
        self.read(|rows| {
            let mut out: Vec<String> = rows
                .repo_paths
                .values()
                .filter(|row| row.host != host)
                .map(|row| row.path.clone())
                .collect();
            out.sort();
            out.dedup();
            out
        })
    }

    /// The paths saved before rows carried a host, in [`Self::repo_paths`]'s
    /// order. No host owns them; every host's prune may judge them.
    pub fn repo_paths_unowned(&self) -> Vec<String> {
        self.read(|rows| {
            let mut out: Vec<&RepoPathRow> = rows
                .repo_paths
                .values()
                .filter(|row| row.host.is_empty())
                .collect();
            out.sort_by(|a, b| b.last_used.cmp(&a.last_used).then(a.id.cmp(&b.id)));
            out.into_iter().map(|row| row.path.clone()).collect()
        })
    }

    /// Every `(repo_path, branch)` pair, ordered `last_used DESC, id DESC`.
    pub fn base_branches(&self) -> Vec<(String, String)> {
        self.read(|rows| {
            let mut out: Vec<&RepoBaseBranchRow> = rows.repo_base_branches.values().collect();
            out.sort_by(|a, b| b.last_used.cmp(&a.last_used).then(b.id.cmp(&a.id)));
            // A branch recorded through one clone is offered for every clone
            // of the same repository (shared non-empty github_path).
            let mut pairs: Vec<(String, String)> = Vec::new();
            for row in out {
                let gh = rows
                    .repo_paths
                    .values()
                    .find(|p| p.path == row.repo_path && !p.github_path.is_empty())
                    .map(|p| p.github_path.as_str());
                let mut targets = vec![row.repo_path.as_str()];
                if let Some(gh) = gh {
                    targets.extend(
                        rows.repo_paths
                            .values()
                            .filter(|p| p.github_path == gh)
                            .map(|p| p.path.as_str()),
                    );
                }
                for path in targets {
                    let pair = (path.to_string(), row.branch.clone());
                    if !pairs.contains(&pair) {
                        pairs.push(pair);
                    }
                }
            }
            pairs
        })
    }

    /// `subscriber`'s followed epic ids, ascending — `ORDER BY epic_id`.
    pub fn subscribed_epics(&self, subscriber: &str) -> Vec<EpicId> {
        self.read(|rows| {
            let mut ids: Vec<EpicId> = rows
                .subscriptions
                .values()
                .filter(|s| s.subscriber == subscriber)
                .map(|s| EpicId(s.epic_id))
                .collect();
            ids.sort_unstable();
            ids
        })
    }

    /// The verify command stored on `host`'s `repo_paths` row of `path`, else
    /// on an unowned row of it (saved before hosts were recorded), if any. A
    /// row only another host has is not read: two machines may hold different
    /// repositories at one path. Mirrors the module's `set_verify_command`.
    /// An error when the row it would read is one the board cannot decode.
    pub fn verify_command(&self, path: &str, host: &str) -> anyhow::Result<Option<String>> {
        self.read(|rows| {
            for owner in [host, ""] {
                if let Some(row) = rows
                    .repo_paths
                    .values()
                    .find(|row| row.path == path && row.host == owner)
                {
                    return Ok(row.verify_command.clone());
                }
                if let Some(raw) = rows
                    .unreadable_repo_paths
                    .values()
                    .find(|row| row.path == path && row.host == owner)
                {
                    rows.unreadable_error(row_kind::REPO_PATH, raw.id)?;
                }
            }
            Ok(None)
        })
    }

    /// The default wrap-up mode of the repository at each saved path that has
    /// one, any host's row (`core.allium: SavedRepoPath.default_wrap_up_mode`).
    /// Mirrors the module's `repository_default_wrap_up_mode`, so the board
    /// shows the mode the store stamps on a new task.
    pub fn repo_wrap_up_defaults(
        &self,
    ) -> std::collections::HashMap<String, crate::models::WrapUpMode> {
        self.read(|rows| {
            let paths: std::collections::BTreeSet<&str> =
                rows.repo_paths.values().map(|r| r.path.as_str()).collect();
            paths
                .into_iter()
                .filter_map(|path| {
                    repository_default_wrap_up_mode(rows.repo_paths.values(), path)
                        .map(|m| (path.to_string(), m))
                })
                .collect()
        })
    }

    /// The GitHub path of each saved path that has one, any host's row.
    pub fn repo_github_paths(&self) -> std::collections::HashMap<String, String> {
        self.read(|rows| {
            rows.repo_paths
                .values()
                .filter(|r| !r.github_path.is_empty())
                .map(|r| (r.path.clone(), r.github_path.clone()))
                .collect()
        })
    }

    /// This host's setting `key`.
    pub fn setting(&self, key: &str) -> Option<String> {
        self.read(|rows| rows.setting(key))
    }

    /// One learning by id.
    pub fn learning(&self, id: LearningId) -> Option<Learning> {
        self.read(|rows| rows.learnings.get(&id.0).map(|(l, _)| l.clone()))
    }

    /// Learnings matching `filter`, ordered `created_at DESC` — the same
    /// order `LearningStore::list_learnings`'s SQL uses.
    pub fn learnings_matching(&self, filter: &LearningFilter) -> Vec<Learning> {
        self.read(|rows| {
            let tag_set: std::collections::HashSet<&str> =
                filter.tags.iter().map(String::as_str).collect();
            let mut out: Vec<&Learning> = rows
                .learnings
                .values()
                .map(|(l, _)| l)
                .filter(|l| filter.status.is_none_or(|s| l.status == s))
                .filter(|l| filter.scope.is_none_or(|s| l.scope == s))
                .filter(|l| {
                    filter
                        .scope_ref
                        .as_deref()
                        .is_none_or(|r| l.scope_ref.as_deref() == Some(r))
                })
                .filter(|l| {
                    tag_set.is_empty() || l.tags.iter().any(|t| tag_set.contains(t.as_str()))
                })
                .collect();
            out.sort_by_key(|l| std::cmp::Reverse(l.created_at));
            if let Some(limit) = filter.limit {
                out.truncate(limit);
            }
            out.into_iter().cloned().collect()
        })
    }

    /// Every approved learning with a stored embedding, with
    /// its raw bytes — the RAG candidate pool. Ordered `id ASC`, matching
    /// `list_all_approved_learnings_with_embedding`'s SQL.
    pub fn approved_learnings_with_embedding(&self) -> Vec<(Learning, Vec<u8>)> {
        self.read(|rows| {
            rows.learnings
                .values()
                .filter(|(l, emb)| is_approved(l) && emb.is_some())
                .map(|(l, emb)| (l.clone(), emb.clone().unwrap_or_default()))
                .collect()
        })
    }

    /// Approved learnings with no embedding stored yet —
    /// the backfill job's worklist. Ordered `id ASC`.
    pub fn learnings_missing_embedding(&self) -> Vec<Learning> {
        self.read(|rows| {
            rows.learnings
                .values()
                .filter(|(l, emb)| emb.is_none() && is_approved(l))
                .map(|(l, _)| l.clone())
                .collect()
        })
    }

    /// Retrievals recorded for `task_id`, ordered `id ASC`.
    pub fn retrievals_for_task(&self, task_id: TaskId) -> Vec<LearningRetrieval> {
        self.read(|rows| {
            sorted_by_key(
                rows.learning_retrievals
                    .values()
                    .filter(|r| r.task_id == task_id),
                |r| r.id,
            )
        })
    }
}

/// Shared by [`SharedRows::approved_learnings_with_embedding`] and
/// [`SharedRows::learnings_missing_embedding`] — the two differ only in
/// whether they want a stored embedding or its absence.
fn is_approved(l: &Learning) -> bool {
    l.status == crate::models::LearningStatus::Approved
}

/// Sort by `(key, id)`, where the `BTreeMap`'s own iteration order already
/// supplies the id tiebreak — so this is a stable sort on the key alone.
///
/// The sort runs over REFERENCES and clones once at the end. A `Task` is some
/// two dozen `String`/`Vec<String>` fields, so sorting the values themselves
/// memmoves hundreds of bytes per swap, `O(n log n)` times, having already deep
/// cloned every row. `repo_paths` and `base_branches` below already do it this
/// way; this is the generic helper catching up.
fn sorted_by_key<'a, T: Clone + 'a>(
    values: impl Iterator<Item = &'a T>,
    key: impl Fn(&T) -> i64,
) -> Vec<T> {
    let mut out: Vec<&T> = values.collect();
    out.sort_by_key(|value| key(value));
    out.into_iter().cloned().collect()
}

/// Remove `key` from `map` only while the row held there equals `old`: the one
/// rule behind every `retire_*` (`sync.allium: AViewUpdateNeverErasesTheRow`).
/// Whether anything was removed, which is what `SharedRows::write` wakes on.
fn remove_if_held<K: Ord, V: PartialEq>(map: &mut BTreeMap<K, V>, key: &K, old: &V) -> bool {
    let held = map.get(key) == Some(old);
    if held {
        map.remove(key);
    }
    held
}

/// `remove_if_held` on the raw map, then drop the decoded twin when the raw row
/// went: the compare is RAW, so a column the decoder loses cannot erase an update.
fn retire_raw<K: Ord, R: PartialEq, D>(
    raw: &mut BTreeMap<K, R>,
    decoded: &mut BTreeMap<K, D>,
    key: &K,
    old: &R,
) -> bool {
    let removed = remove_if_held(raw, key, old);
    if removed {
        decoded.remove(key);
    }
    removed
}

/// Two rows are one repository when they are the same row or share a
/// non-empty GitHub path. Mirrors the module's `is_sibling`.
fn is_sibling(a: &RepoPathRow, b: &RepoPathRow) -> bool {
    a.id == b.id || (!a.github_path.is_empty() && a.github_path == b.github_path)
}

/// The default wrap-up mode of the repository at `path`: the one held by the
/// lowest-id row that is a sibling of any row of `path`. Mirrors the module's
/// `repository_default_wrap_up_mode`.
pub(crate) fn repository_default_wrap_up_mode<'a>(
    rows: impl Iterator<Item = &'a RepoPathRow> + Clone,
    path: &str,
) -> Option<crate::models::WrapUpMode> {
    let named: Vec<&RepoPathRow> = rows.clone().filter(|r| r.path == path).collect();
    rows.filter(|r| r.default_wrap_up_mode.is_some() && named.iter().any(|n| is_sibling(r, n)))
        .min_by_key(|r| r.id)
        .and_then(|r| r.default_wrap_up_mode)
}
