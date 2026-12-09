//! Feed ingestion: what one parsed emission does to the store.
//!
//! Spec: `docs/specs/feeds.allium` (`IngestFeedEmission`, `FlatFeedReconcile`,
//! `GroupedFeedUpsert`, `RoleRoutedFeedSync`). The module decides all of this
//! in one transaction; the board's `src/feed/ingest/` only runs the feed script, resolves each
//! item's repo path and posts the items with one call to [`ingest_feed`].
//!
//! The strategy comes from the epic's own row, never from the caller, so a
//! board holding a stale copy of `feed_role` or `group_by_repo` cannot ingest
//! by the wrong one. The whole call is one transaction: a refusal anywhere
//! leaves the store as it was.

use super::*;
use std::collections::{HashMap, HashSet};

/// The refusal for a feed ingest that updates a task no longer in the store.
pub fn ingest_task_gone(task_id: i64) -> String {
    format!("feed ingest updated task {task_id}, which no longer exists")
}

/// The refusal for an epic whose `feed_role` is one of the three role
/// sub-epic roles but which carries a feed command.
pub const ROLE_SUB_EPIC_FEED_REFUSED: &str =
    "role sub-epic carries a feed command; it is reconciled only via its reviews parent";

/// One parsed feed item as the board posts it: the task fields it resolved
/// (see [`FeedTaskUpsertItem`]) plus the `signals` the routing rules read.
#[derive(spacetimedb::SpacetimeType, Clone, Debug)]
pub struct FeedIngestItem {
    pub item: FeedTaskUpsertItem,
    /// Kebab-case `Signal` names, as the feed script emitted them.
    pub signals: Vec<String>,
}

fn external_ids(items: &[FeedIngestItem]) -> HashSet<&str> {
    items.iter().map(|i| i.item.external_id.as_str()).collect()
}

fn upsert_items(items: Vec<FeedIngestItem>) -> Vec<FeedTaskUpsertItem> {
    items.into_iter().map(|i| i.item).collect()
}

/// The store operations feed ingestion reads and writes through.
///
/// The routing and reconcile decisions below are written ONCE, generic over
/// this trait: the reducer runs them against the live tables
/// ([`ReducerStore`]) and the board's in-memory test double
/// (`src/sync/memory_caller/feed.rs`) against its own rows. Each method is a
/// plain row operation or one of the feed helpers both sides already have; no
/// method makes a routing decision, so the two stores cannot disagree about
/// one (`spacetime-memory-store.allium: ReducerConformance`).
pub trait IngestStore {
    fn epic(&self, id: i64) -> Option<Epic>;
    /// The direct child epics of `parent`.
    fn child_epics(&self, parent: i64) -> Vec<Epic>;
    fn tasks_in_epic(&self, epic_id: i64) -> Vec<Task>;
    /// `root` and every epic under it.
    fn subtree_ids(&self, root: i64) -> HashSet<i64>;
    fn is_retired(&self, feed_epic_id: i64, external_id: &str) -> bool;
    /// The calling identity, as `caller_identity` reads it.
    fn identity(&self) -> String;
    /// The transaction's timestamp, in the store's spelling.
    fn now(&self) -> String;
    /// Insert an epic with a generated id; its id.
    fn insert_epic(&mut self, row: Epic) -> i64;
    /// Overwrite a task row as given, a feed move. Its only rule is the
    /// per-person marks': leaving the epic ends unseen marks. A feed move only
    /// re-routes a task and never sets Done, so it has no finish to end
    /// bookmarks for (`end_marks_on_finish` is the other writers' seam).
    fn update_task(&mut self, row: Task) -> Result<(), String>;
    fn find_or_create_repo_group(&mut self, root: i64, title: &str, created_by: String) -> i64;
    fn flatten_epic(&mut self, root: i64) -> Result<(), String>;
    fn drop_closed_retired(&mut self, feed_epic_id: i64, keep: &HashSet<&str>);
    fn upsert_feed_tasks(
        &mut self,
        epic_id: i64,
        items: Vec<FeedTaskUpsertItem>,
        created_by: &str,
        delete_absent: bool,
        held: &HashSet<&str>,
    ) -> Result<(), String>;
    fn delete_stale_feed_tasks_in_epic(
        &mut self,
        epic_id: i64,
        keep: &HashSet<&str>,
        held: &HashSet<&str>,
    ) -> Result<(), String>;
    fn delete_all_feed_tasks_in_epic(&mut self, epic_id: i64) -> Result<(), String>;
    fn recalculate_epic_chain(&mut self, epic_id: i64);
    /// Mark `task_id` unseen for every known person, as a
    /// signalled create does (`mcp-task-tools.allium:
    /// SignalMarksTheTaskForEveryone`).
    fn mark_task_unseen_for_everyone(&mut self, task_id: i64, epic_id: i64);
}

/// [`IngestStore`] over a reducer's live tables.
pub(crate) struct ReducerStore<'a>(pub(crate) &'a ReducerContext, pub(crate) String);

impl IngestStore for ReducerStore<'_> {
    fn epic(&self, id: i64) -> Option<Epic> {
        self.0.db.epics().id().find(id)
    }
    fn child_epics(&self, parent: i64) -> Vec<Epic> {
        self.0.db.epics().parent_epic_id().filter(&parent).collect()
    }
    fn tasks_in_epic(&self, epic_id: i64) -> Vec<Task> {
        self.0.db.tasks().epic_id().filter(&epic_id).collect()
    }
    fn subtree_ids(&self, root: i64) -> HashSet<i64> {
        collect_epic_subtree_ids(self.0, root)
    }
    fn is_retired(&self, feed_epic_id: i64, external_id: &str) -> bool {
        is_retired(self.0, feed_epic_id, external_id)
    }
    fn identity(&self) -> String {
        caller_identity(self.0)
    }
    fn now(&self) -> String {
        now(self.0)
    }
    fn insert_epic(&mut self, row: Epic) -> i64 {
        self.0.db.epics().insert(row).id
    }
    fn update_task(&mut self, row: Task) -> Result<(), String> {
        let Some(prior) = self.0.db.tasks().id().find(row.id) else {
            return Err(ingest_task_gone(row.id));
        };
        if prior.epic_id != row.epic_id {
            clear_unseen_for_task(self.0, row.id);
        }
        let row = self.0.db.tasks().id().update(row);
        record_task_changes(self.0, Some(&prior), &row, &system_actor(SYSTEM_FEED));
        Ok(())
    }
    fn find_or_create_repo_group(&mut self, root: i64, title: &str, created_by: String) -> i64 {
        find_or_create_repo_group(self.0, root, title, created_by)
    }
    fn flatten_epic(&mut self, root: i64) -> Result<(), String> {
        flatten_epic(self.0, root)
    }
    fn drop_closed_retired(&mut self, feed_epic_id: i64, keep: &HashSet<&str>) {
        drop_closed_retired(self.0, feed_epic_id, keep)
    }
    fn upsert_feed_tasks(
        &mut self,
        epic_id: i64,
        items: Vec<FeedTaskUpsertItem>,
        created_by: &str,
        delete_absent: bool,
        held: &HashSet<&str>,
    ) -> Result<(), String> {
        upsert_feed_tasks_inner(self.0, epic_id, items, created_by, delete_absent, held, &self.1)
    }
    fn delete_stale_feed_tasks_in_epic(
        &mut self,
        epic_id: i64,
        keep: &HashSet<&str>,
        held: &HashSet<&str>,
    ) -> Result<(), String> {
        delete_stale_feed_tasks_in_epic(self.0, epic_id, keep, held, &self.1)
    }
    fn delete_all_feed_tasks_in_epic(&mut self, epic_id: i64) -> Result<(), String> {
        delete_all_feed_tasks_in_epic(self.0, epic_id, &self.1)
    }
    fn recalculate_epic_chain(&mut self, epic_id: i64) {
        recalculate_epic_chain(self.0, epic_id)
    }
    fn mark_task_unseen_for_everyone(&mut self, task_id: i64, epic_id: i64) {
        mark_task_unseen_for_everyone(self.0, task_id, epic_id)
    }
}

/// `feeds.allium: IngestFeedEmission`. Apply one parsed emission to the feed
/// epic `epic_id`.
///
/// `additive` is the board's verdict that this emission may not remove
/// anything (a degraded emission, or an append-only epic): items are
/// inserted, refreshed and moved, and nothing absent from `items` is deleted.
/// The module cannot re-derive it, because what degrades an emission is the
/// script's stderr and exit status. Every task inserted is stamped with the
/// caller (`caller_stamp`), whatever `created_by` names.
#[spacetimedb::reducer]
pub fn ingest_feed(
    ctx: &ReducerContext,
    epic_id: i64,
    items: Vec<FeedIngestItem>,
    additive: bool,
    created_by: String,
    host: String,
) -> Result<(), String> {
    require_acting_for(ctx, &host)?;
    // feeds.allium: IngestRefusesAHostThatLostTheClaim. A cycle that began
    // before its host's claim was overridden must not reconcile over the new
    // owner's. No claim row at all is accepted: the first cycle claims first,
    // but a seed or a CLI import has nothing to claim.
    let claim = ctx
        .db
        .poll_owners()
        .scope_id()
        .filter(&epic_id)
        .find(|p| p.scope == POLL_SCOPE_EPIC);
    check_ingest_claim(claim.as_ref().map(|p| p.host.as_str()), &host, epic_id)?;
    let created_by = caller_stamp(ctx, created_by);
    ingest_into(
        &mut ReducerStore(ctx, host),
        epic_id,
        items,
        additive,
        &created_by,
    )
}

/// `IngestRefusesAHostThatLostTheClaim`: a host may ingest into an epic whose
/// poll is claimed by no one, or by itself.
pub fn check_ingest_claim(
    claim_host: Option<&str>,
    host: &str,
    epic_id: i64,
) -> Result<(), String> {
    match claim_host {
        Some(holder) if holder != host => Err(format!(
            "epic {epic_id}'s poll is claimed by {holder}, so {host} may not ingest into it"
        )),
        _ => Ok(()),
    }
}

/// The body of [`ingest_feed`], over any [`IngestStore`]: pick the strategy
/// from the epic's own row and run it.
pub fn ingest_into(
    store: &mut impl IngestStore,
    epic_id: i64,
    items: Vec<FeedIngestItem>,
    additive: bool,
    created_by: &str,
) -> Result<(), String> {
    let Some(epic) = store.epic(epic_id) else {
        return Err(format!("epic {epic_id} not found for ingest_feed"));
    };
    match epic.feed_role.as_str() {
        ROLE_REVIEWS_PARENT => ingest_role_routed(store, &epic, items, additive, created_by),
        ROLE_MY_REVIEWS | ROLE_TEAM_REVIEWS | ROLE_BOTS => {
            Err(ROLE_SUB_EPIC_FEED_REFUSED.to_string())
        }
        _ if epic.group_by_repo => ingest_grouped(store, &epic, items, additive, created_by),
        _ => ingest_flat(store, &epic, items, additive, created_by),
    }
}

/// `FlatFeedReconcile`: heal any repo-group sub-epic left from a grouped past,
/// then upsert straight onto the epic.
fn ingest_flat(
    store: &mut impl IngestStore,
    epic: &Epic,
    items: Vec<FeedIngestItem>,
    additive: bool,
    created_by: &str,
) -> Result<(), String> {
    let has_repo_group = store
        .child_epics(epic.id)
        .iter()
        .any(|e| e.origin == REPO_GROUP_ORIGIN);
    if has_repo_group {
        store.flatten_epic(epic.id)?;
    }
    if !additive {
        store.drop_closed_retired(epic.id, &external_ids(&items));
    }
    store.upsert_feed_tasks(epic.id, upsert_items(items), created_by, !additive, &HashSet::new())?;
    store.recalculate_epic_chain(epic.id);
    Ok(())
}

/// `GroupedFeedUpsert`: one sub-epic per repo name, titled by it.
fn ingest_grouped(
    store: &mut impl IngestStore,
    epic: &Epic,
    items: Vec<FeedIngestItem>,
    additive: bool,
    created_by: &str,
) -> Result<(), String> {
    if !additive {
        store.drop_closed_retired(epic.id, &external_ids(&items));
    }
    let mut groups: Vec<(String, Vec<FeedTaskUpsertItem>)> = Vec::new();
    for entry in items {
        let name = repo_name_from_url(&entry.item.url);
        match groups.iter_mut().find(|(n, _)| *n == name) {
            Some((_, group)) => group.push(entry.item),
            None => groups.push((name, vec![entry.item])),
        }
    }

    let subs: Vec<Epic> = store.child_epics(epic.id);
    let group_names: HashSet<&str> = groups.iter().map(|(n, _)| n.as_str()).collect();

    // A repo with no sub-epic yet earns one only if it still has an item the
    // retirement rule does not drop (feeds.allium: "Retired feed items").
    let candidates: Vec<&str> = groups
        .iter()
        .filter(|(name, _)| !subs.iter().any(|s| s.title == *name))
        .flat_map(|(_, group)| group.iter().map(|i| i.external_id.as_str()))
        .collect();
    let dropped = retired_without_task(store, epic.id, &candidates);

    // Migration by move: every feed task already in the grouped subtree,
    // indexed by external_id.
    let mut placed = grouped_feed_tasks(store, epic.id, &subs);
    let mut moved_from: HashSet<i64> = HashSet::new();
    let mut targets: Vec<(i64, Vec<FeedTaskUpsertItem>)> = Vec::new();

    let identity = store.identity();
    for (name, group) in &groups {
        let existing = subs.iter().find(|s| s.title == *name).map(|s| s.id);
        let group: Vec<FeedTaskUpsertItem> = match existing {
            Some(_) => group.clone(),
            None => group
                .iter()
                .filter(|i| !dropped.contains(i.external_id.as_str()))
                .cloned()
                .collect(),
        };
        if group.is_empty() {
            continue;
        }
        let sub_id = match existing {
            Some(id) => id,
            None => {
                let now = store.now();
                store.insert_epic(Epic {
                    title: name.clone(),
                    parent_epic_id: epic.id,
                    origin: REPO_GROUP_ORIGIN.to_string(),
                    created_by: identity.clone(),
                    created_at: now.clone(),
                    updated_at: now,
                    ..blank_epic()
                })
            }
        };
        moved_from.extend(move_into_group(store, &mut placed, sub_id, &group)?);
        targets.push((sub_id, group));
    }
    // Every move lands before any group's upsert: a group's stale delete would
    // otherwise remove a task still waiting to move to a later group.
    for (sub_id, group) in targets {
        moved_from.remove(&sub_id);
        store.upsert_feed_tasks(sub_id, group, created_by, !additive, &HashSet::new())?;
        store.recalculate_epic_chain(sub_id);
    }
    for source in moved_from {
        store.recalculate_epic_chain(source);
    }

    if !additive {
        for sub in subs
            .iter()
            .filter(|s| !group_names.contains(s.title.as_str()))
        {
            store.upsert_feed_tasks(sub.id, Vec::new(), created_by, true, &HashSet::new())?;
            store.recalculate_epic_chain(sub.id);
        }
        store.upsert_feed_tasks(epic.id, Vec::new(), created_by, true, &HashSet::new())?;
        store.recalculate_epic_chain(epic.id);
    }
    Ok(())
}

/// The retired `external_ids` among `candidates` with no surviving task
/// anywhere under `feed_epic_id` (`feeds.allium`: "Retired feed items").
fn retired_without_task<'a>(
    store: &impl IngestStore,
    feed_epic_id: i64,
    candidates: &[&'a str],
) -> HashSet<&'a str> {
    if candidates.is_empty() {
        return HashSet::new();
    }
    let survivors: HashSet<String> = store
        .subtree_ids(feed_epic_id)
        .into_iter()
        .flat_map(|e| store.tasks_in_epic(e))
        .map(|t| t.external_id)
        .filter(|e| !e.is_empty())
        .collect();
    candidates
        .iter()
        .copied()
        .filter(|c| store.is_retired(feed_epic_id, c) && !survivors.contains(*c))
        .collect()
}

/// Delete stale feed tasks in every direct child epic of `parent`, keeping
/// only `keep` and leaving a worked-on task `held` names where it is.
/// Manual tasks (`external_id` empty) are always preserved.
fn delete_stale_in_children(
    store: &mut impl IngestStore,
    parent: i64,
    keep: &HashSet<&str>,
    held: &HashSet<&str>,
) -> Result<(), String> {
    for child in store.child_epics(parent) {
        store.delete_stale_feed_tasks_in_epic(child.id, keep, held)?;
    }
    Ok(())
}

/// The role sub-epic of `parent` carrying `role`, created when absent.
fn ensure_role_sub_epic(
    store: &mut impl IngestStore,
    parent: i64,
    role: &str,
    title: &str,
    identity: &str,
) -> i64 {
    let existing = store
        .child_epics(parent)
        .into_iter()
        .find(|e| e.feed_role == role);
    if let Some(sub) = existing {
        return sub.id;
    }
    let now = store.now();
    store.insert_epic(Epic {
        title: title.to_string(),
        parent_epic_id: parent,
        feed_role: role.to_string(),
        created_by: identity.to_string(),
        created_at: now.clone(),
        updated_at: now,
        ..blank_epic()
    })
}

/// Every feed task of a grouped feed epic, by `external_id`. The parent is
/// indexed last, so on a tie its flat task is the one migrated.
fn grouped_feed_tasks(
    store: &impl IngestStore,
    parent: i64,
    subs: &[Epic],
) -> HashMap<String, Task> {
    let mut placed: HashMap<String, Task> = HashMap::new();
    for sub in subs {
        remember_feed_tasks(store, &mut placed, sub.id);
    }
    remember_feed_tasks(store, &mut placed, parent);
    placed
}

/// `feeds.allium: GroupedFeedUpsert`, migration by move. Each item of `group`
/// whose feed task sits elsewhere in the grouped subtree is moved into
/// `target` (`move_feed_task`). A task already in `target` wins and
/// nothing moves. A move removes nothing, so it runs on an additive cycle too.
/// Returns the epics a task left.
fn move_into_group(
    store: &mut impl IngestStore,
    placed: &mut HashMap<String, Task>,
    target: i64,
    group: &[FeedTaskUpsertItem],
) -> Result<HashSet<i64>, String> {
    let in_target: HashSet<String> = store
        .tasks_in_epic(target)
        .into_iter()
        .map(|t| t.external_id)
        .collect();
    let mut sources = HashSet::new();
    for item in group {
        if in_target.contains(&item.external_id) {
            continue;
        }
        let Some(task) = placed.get_mut(&item.external_id) else {
            continue;
        };
        if task.epic_id == target {
            continue;
        }
        sources.insert(task.epic_id);
        move_feed_task(store, task, target)?;
    }
    Ok(sources)
}

/// Move a feed task to `target`. Only epic_id and updated_at change, so
/// status, sub_status, repo_path, worktree, tmux_window and sort_order
/// survive; the upsert that follows refreshes the feed-owned fields. `task`
/// is updated in place to the row as written.
fn move_feed_task(
    store: &mut impl IngestStore,
    task: &mut Task,
    target: i64,
) -> Result<(), String> {
    task.epic_id = target;
    task.updated_at = store.now();
    store.update_task(task.clone())
}

/// Index `epic_id`'s feed tasks by `external_id` into `existing`.
fn remember_feed_tasks(
    store: &impl IngestStore,
    existing: &mut HashMap<String, Task>,
    epic_id: i64,
) {
    for task in store.tasks_in_epic(epic_id) {
        if !task.external_id.is_empty() {
            existing.insert(task.external_id.clone(), task);
        }
    }
}

/// What `route_and_move` decided: the items to upsert per target epic, the
/// external ids that stay, the repo groups it reached, and the new My Reviews
/// and Team Reviews PRs to signal once inserted, by target epic.
struct RoutedItems {
    groups: HashMap<i64, Vec<FeedTaskUpsertItem>>,
    all_external_ids: HashSet<String>,
    repo_group_cache: HashMap<(i64, String), i64>,
    new_review_requests: HashMap<i64, HashSet<String>>,
    /// Every PR inserted this cycle, by target epic, with the model its role
    /// gives it (`feeds.allium: ReviewTaskModelIsSetByRole`).
    new_review_models: HashMap<i64, HashMap<String, &'static str>>,
}

/// Index every feed task under the reviews `parent` by `external_id`, and
/// list the repo groups that already exist under the role sub-epics.
///
/// Task identity is global by external_id across the parent, the role
/// sub-epics and their repo-group children.
fn index_existing(
    store: &impl IngestStore,
    parent_id: i64,
    roles: &[i64; 3],
) -> (HashMap<String, Task>, Vec<i64>) {
    let mut existing: HashMap<String, Task> = HashMap::new();
    let mut pre_existing_repo_groups: Vec<i64> = Vec::new();
    remember_feed_tasks(store, &mut existing, parent_id);
    for &sub in roles {
        for child in store.child_epics(sub) {
            remember_feed_tasks(store, &mut existing, child.id);
            pre_existing_repo_groups.push(child.id);
        }
    }
    for &sub in roles {
        remember_feed_tasks(store, &mut existing, sub);
    }
    (existing, pre_existing_repo_groups)
}

/// Route each item to its role epic (and repo group), and move any already
/// known task there. Nothing is upserted or deleted here.
fn route_and_move(
    store: &mut impl IngestStore,
    items: &[FeedIngestItem],
    dropped: &HashSet<&str>,
    existing: &HashMap<String, Task>,
    roles: [i64; 3],
    identity: &str,
) -> Result<RoutedItems, String> {
    let [my, team, bots] = roles;
    let mut groups: HashMap<i64, Vec<FeedTaskUpsertItem>> = HashMap::new();
    let mut all_external_ids: HashSet<String> = HashSet::new();
    let mut repo_group_cache: HashMap<(i64, String), i64> = HashMap::new();
    let mut new_review_requests: HashMap<i64, HashSet<String>> = HashMap::new();
    let mut new_review_models: HashMap<i64, HashMap<String, &'static str>> = HashMap::new();
    for entry in items {
        let item = &entry.item;
        if dropped.contains(item.external_id.as_str()) {
            continue;
        }
        let role_target = match route_signals(&entry.signals) {
            ROLE_TEAM_REVIEWS => team,
            ROLE_BOTS => bots,
            _ => my,
        };
        let groups_by_repo = store
            .epic(role_target)
            .is_some_and(|e| can_auto_group(e.group_by_repo, &e.feed_command));
        let target = if groups_by_repo {
            let name = repo_name_from_url(&item.url);
            *repo_group_cache
                .entry((role_target, name.clone()))
                .or_insert_with(|| {
                    store.find_or_create_repo_group(role_target, &name, identity.to_string())
                })
        } else {
            role_target
        };

        all_external_ids.insert(item.external_id.clone());

        // `NewReviewRequestIsSignalled`: an insert, or a kept task coming back
        // (`UpsertFeedTasks` reopens a done task marked `left_feed`).
        let found = existing.get(&item.external_id);
        if let Some(task) = found.filter(|t| t.epic_id != target) {
            move_feed_task(store, &mut task.clone(), target)?;
        }
        if found.is_none_or(reopens_on_return) && (role_target == my || role_target == team) {
            new_review_requests
                .entry(target)
                .or_default()
                .insert(item.external_id.clone());
        }
        // `ReviewTaskModelIsSetByRole`: an insert only.
        if found.is_none() {
            let model = if role_target == bots {
                BOTS_REVIEW_MODEL
            } else {
                PEOPLE_REVIEW_MODEL
            };
            new_review_models
                .entry(target)
                .or_default()
                .insert(item.external_id.clone(), model);
        }
        groups.entry(target).or_default().push(item.clone());
    }
    Ok(RoutedItems {
        groups,
        all_external_ids,
        repo_group_cache,
        new_review_requests,
        new_review_models,
    })
}

/// `feeds.allium: ReviewTaskModelIsSetByRole`: the model a PR inserted into My
/// Reviews or Team Reviews starts on, and the one a Bots PR starts on.
const PEOPLE_REVIEW_MODEL: &str = "opus";
const BOTS_REVIEW_MODEL: &str = "sonnet";

/// `RoleRoutedFeedSync`: reconcile the whole `reviews-parent` subtree from one
/// emission. Phase order matters and is the board's old order: every
/// cross-role move lands before any delete, so a moved task is never deleted.
fn ingest_role_routed(
    store: &mut impl IngestStore,
    parent: &Epic,
    items: Vec<FeedIngestItem>,
    additive: bool,
    created_by: &str,
) -> Result<(), String> {
    let identity = store.identity();
    let my = ensure_role_sub_epic(store, parent.id, ROLE_MY_REVIEWS, "My Reviews", &identity);
    let team = ensure_role_sub_epic(
        store,
        parent.id,
        ROLE_TEAM_REVIEWS,
        "Team Reviews",
        &identity,
    );
    let bots = ensure_role_sub_epic(store, parent.id, ROLE_BOTS, "Bots", &identity);
    let roles = [my, team, bots];

    let (existing, pre_existing_repo_groups) = index_existing(store, parent.id, &roles);

    // Read from the FULL emission, before the exclusion filter: an excluded
    // but still open PR keeps its retired record.
    if !additive {
        store.drop_closed_retired(parent.id, &external_ids(&items));
    }

    let (excluded, items): (Vec<FeedIngestItem>, Vec<FeedIngestItem>) = items
        .into_iter()
        .partition(|i| excluded_from_reviews(&i.signals));
    let held: HashSet<&str> = excluded
        .iter()
        .filter(|i| held_by_approval(&i.signals))
        .map(|i| i.item.external_id.as_str())
        .collect();

    let candidates: Vec<&str> = items.iter().map(|i| i.item.external_id.as_str()).collect();
    let dropped = retired_without_task(store, parent.id, &candidates);

    let routed = route_and_move(store, &items, &dropped, &existing, roles, &identity)?;
    let RoutedItems {
        groups,
        all_external_ids,
        repo_group_cache,
        new_review_requests,
        new_review_models,
    } = routed;

    for (sub, group) in groups {
        store.upsert_feed_tasks(sub, group, created_by, !additive, &held)?;
    }
    // `feeds.allium: ReviewTaskModelIsSetByRole`: a PR inserted this cycle
    // takes its role's model. A refresh or a move writes none, so a model
    // chosen by hand survives and a moved task keeps the one it had.
    for (target, models) in new_review_models {
        for mut task in store.tasks_in_epic(target) {
            if let Some(model) = models.get(&task.external_id) {
                task.model = (*model).to_string();
                store.update_task(task)?;
            }
        }
    }
    // `feeds.allium: NewReviewRequestIsSignalled`: an insert into My Reviews
    // or Team Reviews is a signalled create. A refresh or a move is not.
    // A retired PR is never inserted, so it finds no row here and no mark.
    for (target, new_ids) in new_review_requests {
        for task in store.tasks_in_epic(target) {
            if new_ids.contains(&task.external_id) {
                store.mark_task_unseen_for_everyone(task.id, target);
            }
        }
    }
    if !additive {
        let keep: HashSet<&str> = all_external_ids.iter().map(String::as_str).collect();
        delete_stale_in_children(store, parent.id, &keep, &held)?;
        for &sub in &roles {
            delete_stale_in_children(store, sub, &keep, &held)?;
        }
        // A reviews parent holds no feed task directly: whatever is left on it
        // is a merged stray or a duplicate of a routed copy, removed whatever
        // its status.
        store.delete_all_feed_tasks_in_epic(parent.id)?;
    }

    let repo_groups: HashSet<i64> = repo_group_cache
        .into_values()
        .chain(pre_existing_repo_groups)
        .collect();
    for id in repo_groups {
        store.recalculate_epic_chain(id);
    }
    for &sub in &roles {
        store.recalculate_epic_chain(sub);
    }
    store.recalculate_epic_chain(parent.id);
    Ok(())
}
