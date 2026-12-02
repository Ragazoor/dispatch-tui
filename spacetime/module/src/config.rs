//! Repo configuration, settings, subscriptions and usage events.

use super::*;

// -- Repo configuration -----------------------------------------------------

/// The verify command of the repository `path`/`github_path` belongs to, read
/// off its rows other than `except` (`0` for a row not stored yet). A row with
/// the same non-empty `github_path` wins, because that is the repository
/// itself; failing one, a sibling by local path (either side has no
/// `github_path`); else empty.
pub fn repository_verify_command<'a>(
    rows: impl IntoIterator<Item = &'a RepoPath>,
    except: i64,
    path: &str,
    github_path: &str,
) -> String {
    let mut by_path = None;
    for r in rows {
        if r.id == except || r.verify_command.is_empty() {
            continue;
        }
        if !github_path.is_empty() && r.github_path == github_path {
            return r.verify_command.clone();
        }
        if by_path.is_none() && is_sibling(&r.path, &r.github_path, path, github_path) {
            by_path = Some(r.verify_command.clone());
        }
    }
    by_path.unwrap_or_default()
}

/// `core.allium: VerifyCommandIsPerRepository`: the command a re-saved row
/// holds. A row that learns (or changes) its GitHub path, or has no command,
/// takes its repository's when the repository has one; any other re-save keeps
/// the row's own. Every save then gives the row's command to its repository's
/// rows that have none (`rows_without_the_repository_command`).
pub fn resaved_verify_command(existing: &RepoPath, github_path: &str, repository: &str) -> String {
    let joins = github_path != existing.github_path || existing.verify_command.is_empty();
    if joins && !repository.is_empty() {
        repository.to_string()
    } else {
        existing.verify_command.clone()
    }
}

/// Every row of the repository at `path`: each row of that path, and each
/// sibling of any of them. Every row of the path is asked, not the first one
/// found, so a row of the path with no GitHub path cannot hide the
/// repository's other machines. Empty exactly when no row has `path`.
pub fn rows_of_the_repository_at<'a>(rows: &'a [RepoPath], path: &str) -> Vec<&'a RepoPath> {
    let named: Vec<&RepoPath> = rows.iter().filter(|r| r.path == path).collect();
    rows.iter()
        .filter(|r| {
            named
                .iter()
                .any(|n| is_sibling(&r.path, &r.github_path, &n.path, &n.github_path))
        })
        .collect()
}

/// Every row of the repository `named` belongs to: its siblings and the whole
/// GitHub group of each, so a row with no GitHub path still reaches the rest of
/// its group (`core.allium: VerifyCommandIsPerRepository`).
pub fn rows_of_the_repository_of<'a>(rows: &'a [RepoPath], named: &RepoPath) -> Vec<&'a RepoPath> {
    let sibling =
        |r: &RepoPath| is_sibling(&r.path, &r.github_path, &named.path, &named.github_path);
    let groups: Vec<&str> = rows
        .iter()
        .filter(|r| sibling(r))
        .map(|r| r.github_path.as_str())
        .chain(std::iter::once(named.github_path.as_str()))
        .filter(|g| !g.is_empty())
        .collect();
    rows.iter()
        .filter(|r| {
            sibling(r) || (!r.github_path.is_empty() && groups.contains(&r.github_path.as_str()))
        })
        .collect()
}

/// The rows of `row`'s repository that hold no verify command and must take
/// `row`'s, so every row of one repository agrees.
///
/// The repository is `row`'s siblings and the WHOLE GitHub group of each of
/// them: a row with no GitHub path is a sibling of every row at its local
/// path, and stopping at those rows would leave the rest of their groups
/// behind (`core.allium: VerifyCommandIsPerRepository`).
pub fn rows_without_the_repository_command<'a>(
    rows: &'a [RepoPath],
    row: &RepoPath,
) -> Vec<&'a RepoPath> {
    if row.verify_command.is_empty() {
        return Vec::new();
    }
    let sibling = |r: &RepoPath| is_sibling(&r.path, &r.github_path, &row.path, &row.github_path);
    let groups: Vec<&str> = rows
        .iter()
        .filter(|r| sibling(r))
        .map(|r| r.github_path.as_str())
        .chain(std::iter::once(row.github_path.as_str()))
        .filter(|g| !g.is_empty())
        .collect();
    rows.iter()
        .filter(|r| r.id != row.id && r.verify_command.is_empty())
        .filter(|r| sibling(r) || groups.contains(&r.github_path.as_str()))
        .collect()
}

/// Two rows are one repository when they share a non-empty GitHub path, or
/// share a local path and at least one of them has no GitHub path to say
/// otherwise.
pub fn is_sibling(path_a: &str, gh_a: &str, path_b: &str, gh_b: &str) -> bool {
    if !gh_a.is_empty() && !gh_b.is_empty() {
        gh_a == gh_b
    } else {
        path_a == path_b
    }
}

/// Record a repo path for `host`, or touch the row it already has.
///
/// A path is one row per `(path, host)`: two machines that both have
/// `~/Code/api` each own a row, so each one's feed resolves it. `host` takes
/// the row it already owns; failing that it adopts an unowned row of the path
/// (saved before hosts were recorded); failing that it inserts. `github_path`
/// (`org/repo`, `""` when unknown) is stamped when non-empty. A row that has
/// no verify command, or learns its GitHub path, joins its repository's (see
/// `resaved_verify_command`).
/// `adopt_repo_path` is the way to claim an unowned row without touching
/// `last_used`.
#[spacetimedb::reducer]
pub fn save_repo_path(
    ctx: &ReducerContext,
    path: String,
    last_used: String,
    host: String,
    github_path: String,
) -> Result<(), String> {
    if path.trim().is_empty() {
        return Err("repo path is empty".into());
    }
    require_acting_for(ctx, &host)?;
    // One read of the table serves the lookup, the join and the share.
    let all: Vec<RepoPath> = ctx.db.repo_paths().iter().collect();
    let own = all
        .iter()
        .find(|r| r.path == path && r.host == host)
        .or_else(|| all.iter().find(|r| r.path == path && r.host.is_empty()))
        .cloned();
    let row = match own {
        Some(existing) => {
            let github_path = if github_path.is_empty() {
                existing.github_path.clone()
            } else {
                github_path
            };
            let repository = repository_verify_command(&all, existing.id, &path, &github_path);
            let verify_command = resaved_verify_command(&existing, &github_path, &repository);
            ctx.db.repo_paths().id().update(RepoPath {
                last_used,
                host,
                github_path,
                verify_command,
                ..existing
            })
        }
        None => {
            let verify_command = repository_verify_command(&all, 0, &path, &github_path);
            ctx.db.repo_paths().insert(RepoPath {
                id: 0,
                path,
                last_used,
                verify_command,
                host,
                github_path,
                default_wrap_up_mode: String::new(),
            })
        }
    };
    // Give the row's command to the rows of its repository that have none.
    for sibling in rows_without_the_repository_command(&all, &row) {
        ctx.db.repo_paths().id().update(RepoPath {
            verify_command: row.verify_command.clone(),
            ..sibling.clone()
        });
    }
    Ok(())
}

/// Claim a row no host owns for `host`, keeping its verify command and
/// `last_used`.
///
/// Stamps only when the stored host is empty: a row another host owns, or no
/// row at all, is left as it is (not an error: a stale view is no reason to
/// fail a prune).
#[spacetimedb::reducer]
pub fn adopt_repo_path(ctx: &ReducerContext, path: String, host: String) -> Result<(), String> {
    if host.is_empty() {
        return Err("host is empty".into());
    }
    require_acting_for(ctx, &host)?;
    // `host` may already own a row of this path; a second would break the
    // one-row-per-(path, host) rule, so that case drops the unowned row.
    let owns = ctx
        .db
        .repo_paths()
        .iter()
        .any(|r| r.path == path && r.host == host);
    if let Some(existing) = ctx
        .db
        .repo_paths()
        .iter()
        .find(|r| r.path == path && r.host.is_empty())
    {
        if owns {
            ctx.db.repo_paths().id().delete(existing.id);
        } else {
            ctx.db
                .repo_paths()
                .id()
                .update(RepoPath { host, ..existing });
        }
    }
    Ok(())
}

/// Remove `host`'s row of a repo path, or an unowned one.
///
/// A path only another host has is refused, naming that host: the caller asked
/// to forget something this host does not own, and silently doing nothing made
/// the row come back on reload. A path nobody has is not an error (a stale
/// view). The row's verify command goes with it; sibling rows keep theirs.
#[spacetimedb::reducer]
pub fn delete_repo_path(ctx: &ReducerContext, path: String, host: String) -> Result<(), String> {
    require_acting_for(ctx, &host)?;
    let rows: Vec<RepoPath> = ctx
        .db
        .repo_paths()
        .iter()
        .filter(|r| r.path == path)
        .collect();
    let mine: Vec<&RepoPath> = rows
        .iter()
        .filter(|r| r.host == host || r.host.is_empty())
        .collect();
    if mine.is_empty() {
        return match rows.first() {
            Some(other) => Err(format!("repo path {path} is owned by host {}", other.host)),
            None => Ok(()),
        };
    }
    for row in mine {
        ctx.db.repo_paths().id().delete(row.id);
    }
    Ok(())
}

/// Give every row of one repository the same verify command: that of the most
/// recently used row that has one. Rows saved before `github_path` existed or
/// before linked rows shared a command can differ; no later save repairs them,
/// because a save only fills an empty command. Run once by
/// `stamp_rules_version_on_connect` (`REPO_PATH_VERIFY_RULES_VERSION`). A row
/// with no `github_path` is its own repository by path, as `is_sibling` says.
pub fn unify_repo_verify_commands(ctx: &ReducerContext) {
    let rows: Vec<RepoPath> = ctx.db.repo_paths().iter().collect();
    let key = |r: &RepoPath| {
        if r.github_path.is_empty() {
            format!("path:{}", r.path)
        } else {
            format!("github:{}", r.github_path)
        }
    };
    let mut groups: std::collections::BTreeMap<String, Vec<&RepoPath>> = Default::default();
    for row in &rows {
        groups.entry(key(row)).or_default().push(row);
    }
    for group in groups.values() {
        // Every row takes the command of the group's most recently used row
        // that has one (`core.allium: SavedRepoPath`).
        let Some(winner) = group
            .iter()
            .filter(|r| !r.verify_command.is_empty())
            .max_by(|a, b| (&a.last_used, a.id).cmp(&(&b.last_used, b.id)))
        else {
            continue;
        };
        for row in group {
            if row.verify_command != winner.verify_command {
                ctx.db.repo_paths().id().update(RepoPath {
                    verify_command: winner.verify_command.clone(),
                    ..(*row).clone()
                });
            }
        }
    }
}

/// Set or clear a repo's verify command, acting through `host`'s row.
///
/// `""` clears it. Newlines are refused here rather than at the caller, because
/// this is the one place every caller passes through — the command is run as a
/// single shell line, and a second line would run unannounced. The caller must
/// own `host`. The row is `host`'s own row of `path`, else an unowned one; a
/// row only another host has is not reachable, so two machines holding
/// different repositories at one path cannot set each other's command. The
/// command then goes to every row of that row's repository.
#[spacetimedb::reducer]
pub fn set_verify_command(
    ctx: &ReducerContext,
    path: String,
    host: String,
    command: String,
) -> Result<(), String> {
    if command.contains('\n') || command.contains('\r') {
        return Err("verify command must be a single line; chain steps with && or ;".into());
    }
    require_acting_for(ctx, &host)?;
    let all: Vec<RepoPath> = ctx.db.repo_paths().iter().collect();
    // The command belongs to the repository: every row that is the same one,
    // whatever host owns it.
    for row in repository_acted_through(&all, &path, &host)? {
        ctx.db.repo_paths().id().update(RepoPath {
            verify_command: command.clone(),
            ..row.clone()
        });
    }
    Ok(())
}

/// The rows of the repository `host` acts on through `path`: its own row of
/// the path, else an unowned one, and every row of that row's repository. A
/// path only another host has is refused, so two machines holding different
/// repositories at one path cannot set each other's settings.
pub fn repository_acted_through<'a>(
    all: &'a [RepoPath],
    path: &str,
    host: &str,
) -> Result<Vec<&'a RepoPath>, String> {
    let Some(named) = all
        .iter()
        .find(|r| r.path == path && r.host == host)
        .or_else(|| all.iter().find(|r| r.path == path && r.host.is_empty()))
    else {
        return Err(format!("no repo path {path} for host {host}"));
    };
    Ok(rows_of_the_repository_of(all, named))
}

/// `core.allium: SavedRepoPath.default_wrap_up_mode`: the default of the
/// repository at `path`, the one its lowest-id row with a default holds; `""`
/// when none does. Read across the repository, so a row saved after the set needs no copy.
pub fn repository_default_wrap_up_mode(rows: &[RepoPath], path: &str) -> String {
    rows_of_the_repository_at(rows, path)
        .into_iter()
        .filter(|r| !r.default_wrap_up_mode.is_empty())
        .min_by_key(|r| r.id)
        .map(|r| r.default_wrap_up_mode.clone())
        .unwrap_or_default()
}

/// `tasks.allium: NewTaskTakesItsRepositoryWrapUpDefault`: a created task
/// that names no wrap-up mode takes its repository's default, unless it is
/// review-tagged. `rows` reads the repo paths, only when the default can apply.
pub fn with_repository_wrap_up_default(
    task: Task,
    rows: impl FnOnce() -> Vec<RepoPath>,
) -> Task {
    if !task.wrap_up_mode.is_empty() || is_review_tag(&task.tag) {
        return task;
    }
    let wrap_up_mode = repository_default_wrap_up_mode(&rows(), &task.repo_path);
    Task {
        wrap_up_mode,
        ..task
    }
}

/// Refuse a default wrap-up mode that is neither a wrap-up action nor `""`.
pub fn validate_default_wrap_up_mode(mode: &str) -> Result<(), String> {
    if mode.is_empty() {
        Ok(())
    } else {
        validate_wrap_up_action(mode)
    }
}

/// Set (or, with `""`, clear) the default wrap-up mode of the repository
/// `host`'s row of `path` belongs to. Reaches its rows as
/// [`set_verify_command`] does, with the same authority.
#[spacetimedb::reducer]
pub fn set_default_wrap_up_mode(
    ctx: &ReducerContext,
    path: String,
    host: String,
    mode: String,
) -> Result<(), String> {
    validate_default_wrap_up_mode(&mode)?;
    require_acting_for(ctx, &host)?;
    let all: Vec<RepoPath> = ctx.db.repo_paths().iter().collect();
    for row in repository_acted_through(&all, &path, &host)? {
        ctx.db.repo_paths().id().update(RepoPath {
            default_wrap_up_mode: mode.clone(),
            ..row.clone()
        });
    }
    Ok(())
}

#[spacetimedb::reducer]
pub fn record_base_branch(
    ctx: &ReducerContext,
    repo_path: String,
    branch: String,
    last_used: String,
) -> Result<(), String> {
    match ctx
        .db
        .repo_base_branches()
        .iter()
        .find(|r| r.repo_path == repo_path && r.branch == branch)
    {
        Some(existing) => ctx.db.repo_base_branches().id().update(RepoBaseBranch {
            last_used,
            ..existing
        }),
        None => ctx.db.repo_base_branches().insert(RepoBaseBranch {
            id: 0,
            repo_path: repo_path.clone(),
            branch,
            last_used,
        }),
    };
    let stale = base_branches_beyond_cap(ctx.db.repo_base_branches().iter(), &repo_path);
    for id in stale {
        ctx.db.repo_base_branches().id().delete(id);
    }
    Ok(())
}

/// `dispatch.allium: config.max_base_branches_per_repo` — how many base
/// branches one repo path remembers (`BranchHistoryCapped`).
pub const MAX_BASE_BRANCHES_PER_REPO: usize = 10;

/// The ids of `repo_path`'s base-branch rows (owned or borrowed) beyond the cap: all but the
/// [`MAX_BASE_BRANCHES_PER_REPO`] most recently used, newer id first on a tie.
/// `record_base_branch` deletes them after its upsert; `MemoryReducerCaller`
/// calls this too, so the two prune the same rows.
pub fn base_branches_beyond_cap<R: std::borrow::Borrow<RepoBaseBranch>>(
    rows: impl IntoIterator<Item = R>,
    repo_path: &str,
) -> Vec<i64> {
    let mut own: Vec<R> = rows
        .into_iter()
        .filter(|r| r.borrow().repo_path == repo_path)
        .collect();
    own.sort_by(|a, b| {
        let (a, b) = (a.borrow(), b.borrow());
        b.last_used.cmp(&a.last_used).then(b.id.cmp(&a.id))
    });
    own.into_iter()
        .skip(MAX_BASE_BRANCHES_PER_REPO)
        .map(|r| r.borrow().id)
        .collect()
}

// -- Settings (Phase 9) -------------------------------------------------------

/// The derived key of a setting row. Must agree character for
/// character with the SQLite side's equivalent, the same requirement
/// `subscription_id` below states for `Subscription`. `pub` (like
/// `subscription_id`) so `MemoryReducerCaller` (`src/sync/memory_caller.rs`)
/// calls this directly rather than re-deriving it, per
/// `spacetime-memory-store.allium`'s `ReducerConformance` guidance.
pub fn host_scoped_id(host: &str, key: &str) -> String {
    format!("{host}/{key}")
}

/// Setting keys that name a host's identity or credential. They live in the
/// host file (`host.allium: IdentityLivesInHostFile`), never in a setting row.
pub const IDENTITY_SETTING_KEYS: [&str; 4] =
    ["host_id", "host_label", "user_identity", "user_identity_token"];

#[spacetimedb::reducer]
pub fn save_setting(
    ctx: &ReducerContext,
    host: String,
    key: String,
    value: String,
) -> Result<(), String> {
    if host.trim().is_empty() {
        return Err("a host id must not be empty".to_string());
    }
    if IDENTITY_SETTING_KEYS.contains(&key.as_str()) {
        return Err(format!(
            "{key:?} is a host identity/credential key, not a generic setting"
        ));
    }
    require_acting_for(ctx, &host)?;
    let id = host_scoped_id(&host, &key);
    match ctx.db.settings().id().find(&id) {
        Some(existing) => ctx.db.settings().id().update(Setting { value, ..existing }),
        None => ctx.db.settings().insert(Setting {
            id,
            host,
            key,
            value,
        }),
    };
    Ok(())
}

#[spacetimedb::reducer]
pub fn clear_setting(ctx: &ReducerContext, host: String, key: String) -> Result<(), String> {
    require_acting_for(ctx, &host)?;
    let id = host_scoped_id(&host, &key);
    ctx.db.settings().id().delete(&id);
    Ok(())
}

/// The four managed-feed setting keys (`epics.allium: SetManagedFeedConfig`).
/// Must agree with the board's `store/queries/settings.rs` constants.
pub const MANAGED_FEED_SETTING_KEYS: [&str; 4] = [
    "reviews_feed_command",
    "reviews_feed_interval_secs",
    "cve_feed_command",
    "cve_feed_interval_secs",
];

/// One write of [`set_managed_feed_settings`]: set `key` to `value`, or clear it
/// when `value` is `None`.
#[derive(spacetimedb::SpacetimeType, Clone, Debug)]
pub struct SettingWrite {
    pub key: String,
    pub value: Option<String>,
}

/// Judge every write of [`set_managed_feed_settings`] before any is applied: a
/// managed-feed key, named once, and an interval that is a whole number.
pub fn check_managed_feed_writes(writes: &[SettingWrite]) -> Result<(), String> {
    let mut seen: Vec<&str> = Vec::new();
    for write in writes {
        if !MANAGED_FEED_SETTING_KEYS.contains(&write.key.as_str()) {
            return Err(format!("{:?} is not a managed-feed setting", write.key));
        }
        if seen.contains(&write.key.as_str()) {
            return Err(format!("{:?} is named twice", write.key));
        }
        seen.push(&write.key);
        if write.key.ends_with("_interval_secs") {
            if let Some(v) = &write.value {
                if v.parse::<i64>().is_err() {
                    return Err(format!("{:?} is not a whole number: {v:?}", write.key));
                }
            }
        }
    }
    Ok(())
}

/// Write the managed-feed settings as ONE change (task #98916, N5): the command
/// and interval of a feed are coupled, so a failure between two `save_setting`
/// calls must not leave one without the other. Every write is judged first
/// ([`check_managed_feed_writes`]); none lands unless all pass.
#[spacetimedb::reducer]
pub fn set_managed_feed_settings(
    ctx: &ReducerContext,
    host: String,
    writes: Vec<SettingWrite>,
) -> Result<(), String> {
    if host.trim().is_empty() {
        return Err("a host id must not be empty".to_string());
    }
    require_acting_for(ctx, &host)?;
    check_managed_feed_writes(&writes)?;
    for SettingWrite { key, value } in writes {
        let id = host_scoped_id(&host, &key);
        match value {
            Some(value) => match ctx.db.settings().id().find(&id) {
                Some(existing) => ctx.db.settings().id().update(Setting { value, ..existing }),
                None => ctx.db.settings().insert(Setting {
                    id,
                    host: host.clone(),
                    key,
                    value,
                }),
            },
            None => {
                ctx.db.settings().id().delete(&id);
                continue;
            }
        };
    }
    Ok(())
}

/// Follow an epic. Idempotent, by `sync.allium: SubscribeToEpic`.
#[spacetimedb::reducer]
pub fn subscribe_to_epic(
    ctx: &ReducerContext,
    subscriber: String,
    epic_id: i64,
) -> Result<(), String> {
    if subscriber.trim().is_empty() {
        return Err("cannot subscribe without an identity".into());
    }
    require_own_identity(ctx, &subscriber)?;
    if ctx.db.epics().id().find(epic_id).is_none() {
        return Err(format!("no epic {epic_id}"));
    }
    let id = subscription_id(&subscriber, epic_id);
    // DO NOTHING on a repeat, not an update: every column of this row is part
    // of its own key, so there is nothing a second subscribe could refresh.
    if ctx.db.subscriptions().id().find(&id).is_none() {
        ctx.db.subscriptions().insert(Subscription {
            id,
            subscriber,
            epic_id,
        });
    }
    Ok(())
}

/// The derived key of a subscription row.
///
/// Must agree character for character with the SQLite side's
/// `db::queries::settings::subscription_id`, or the same person subscribing on
/// two backings produces two rows that are the same subscription. `pub` so
/// `MemoryReducerCaller` (src/sync/memory_caller.rs) calls this directly
/// instead of carrying a third copy — the same reuse `derive_epic_status` and
/// friends already get.
pub fn subscription_id(subscriber: &str, epic_id: i64) -> String {
    format!("{subscriber}/{epic_id}")
}

/// Stop following an epic.
///
/// Unfollowing something unfollowed is a refusal rather than a no-op, the
/// asymmetry `sync.allium: UnsubscribeFromEpic` argues for: subscribing twice
/// expresses what the caller wanted, unsubscribing from nothing means they were
/// wrong about the state they were in.
#[spacetimedb::reducer]
pub fn unsubscribe_from_epic(
    ctx: &ReducerContext,
    subscriber: String,
    epic_id: i64,
) -> Result<(), String> {
    require_own_identity(ctx, &subscriber)?;
    let id = subscription_id(&subscriber, epic_id);
    if ctx.db.subscriptions().id().find(&id).is_none() {
        // A caller with no row is told when the epic itself is missing
        // (`sync.allium: UnsubscribeFromEpic`).
        if ctx.db.epics().id().find(epic_id).is_none() {
            return Err(format!("no epic {epic_id}"));
        }
        return Err(format!("not subscribed to epic {epic_id}"));
    }
    ctx.db.subscriptions().id().delete(&id);

    // `sync.allium: UnsubscribeFromEpic` — a poll claim must not outlive the
    // coverage that made it workable. Release the claims on every epic in the
    // unfollowed subtree that this person no longer covers, held by any host
    // they own.
    let remaining: std::collections::HashSet<i64> = ctx
        .db
        .subscriptions()
        .iter()
        .filter(|s| s.subscriber == subscriber)
        .map(|s| s.epic_id)
        .collect();
    let parents: std::collections::HashMap<i64, i64> = ctx
        .db
        .epics()
        .iter()
        .map(|e| (e.id, e.parent_epic_id))
        .collect();
    let released: std::collections::HashSet<i64> =
        epics_losing_coverage(epic_id, &remaining, &parents)
            .into_iter()
            .collect();
    release_poll_claims(ctx, &released, |owner| owner == subscriber);
    Ok(())
}

/// Release every epic-scoped poll claim on an epic in `epics` held by a host
/// whose owner `releases(owner)`, so another host can claim the feed:
/// an unfollow (`sync.allium: UnsubscribeFromEpic`) and a feed command set by
/// someone else (`feeds.allium: FeedCommandAuthority`).
pub(crate) fn release_poll_claims(
    ctx: &ReducerContext,
    epics: &std::collections::HashSet<i64>,
    releases: impl Fn(&str) -> bool,
) {
    let stale: Vec<i64> = epics
        .iter()
        .flat_map(|epic_id| ctx.db.poll_owners().scope_id().filter(epic_id))
        .filter(|p| p.scope == POLL_SCOPE_EPIC)
        .filter(|p| {
            ctx.db
                .hosts()
                .id()
                .find(&p.host)
                .is_some_and(|h| releases(&h.owner))
        })
        .map(|p| p.id)
        .collect();
    for row_id in stale {
        ctx.db.poll_owners().id().delete(row_id);
    }
}

/// `feeds.allium: FeedCommandRunsOnSettersHost` (task #98911, M9): the one-time
/// sweep for claims held from before the setter rule. Releases every
/// epic-scoped claim on a feed epic held by a host whose owner did not set its
/// command (or by a host no longer registered), so the setter's host can claim
/// it. Run once by `stamp_rules_version_on_connect` on the first connection
/// after the store moves onto [`FEED_SETTER_CLAIMS_RULES_VERSION`]; the claim
/// reducers refuse such a claim from then on. Rows are collected before any is
/// deleted, so none is skipped.
pub(crate) fn release_claims_of_non_setter_hosts(ctx: &ReducerContext) {
    let stale: Vec<i64> = ctx
        .db
        .poll_owners()
        .iter()
        .filter(|p| p.scope == POLL_SCOPE_EPIC)
        .filter(|p| {
            let owner = ctx
                .db
                .hosts()
                .id()
                .find(&p.host)
                .map(|h| h.owner)
                .unwrap_or_default();
            ctx.db
                .epics()
                .id()
                .find(p.scope_id)
                .is_some_and(|epic| check_feed_claim_by(&epic, &owner).is_err())
        })
        .map(|p| p.id)
        .collect();
    for row_id in stale {
        ctx.db.poll_owners().id().delete(row_id);
    }
}

/// The epics in `unfollowed`'s subtree (itself included) that a person whose
/// remaining follows are `followed` no longer covers: an epic is covered when
/// it, or any ancestor, is followed. `parents` maps every epic id to its
/// parent id (`0` for none). Pure, and `pub`, so `MemoryReducerCaller` shares
/// it instead of carrying a second copy of the walk.
pub fn epics_losing_coverage(
    unfollowed: i64,
    followed: &std::collections::HashSet<i64>,
    parents: &std::collections::HashMap<i64, i64>,
) -> Vec<i64> {
    let covered = |start: i64| {
        let mut cur = start;
        let mut hops = 0;
        while cur != 0 && hops <= parents.len() {
            if followed.contains(&cur) {
                return true;
            }
            cur = parents.get(&cur).copied().unwrap_or(0);
            hops += 1;
        }
        false
    };
    let mut out = Vec::new();
    let mut stack = vec![unfollowed];
    let mut seen = std::collections::HashSet::new();
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        if !covered(id) {
            out.push(id);
        }
        stack.extend(parents.iter().filter(|(_, p)| **p == id).map(|(c, _)| *c));
    }
    out
}

// -- Usage events (Phase 11, task #4915) -------------------------------------

/// How many usage events the store keeps, across everyone. The store owns this
/// rule: a caller's `cap` can only raise it (task #99229), because the oldest
/// rows go for every recorder, and a cap of 1 would wipe the telemetry the
/// keybinding analysis reads as "unused".
pub const USAGE_EVENT_CAP: i64 = 100_000;

/// How far past the cap the table may grow before a prune runs. A prune scans
/// the table, so running it on every event past the cap would scan on every
/// keypress; this makes it one scan per `USAGE_PRUNE_SLACK` events.
pub const USAGE_PRUNE_SLACK: u64 = 1_000;

/// Record one usage event, then drop the oldest rows beyond the retention cap.
///
/// `cap` is a hint that can only raise the cap above [`USAGE_EVENT_CAP`]; a
/// non-positive one is still refused.
///
/// The prune is the store's half of the cap the SQLite path enforced with a
/// `DELETE ... WHERE id <= MAX(id) - cap` in the same transaction as the
/// insert: here it runs in the same reducer, so no reader ever sees the table
/// over the cap. Ids are monotonic under `#[auto_inc]`, so "oldest" is
/// "lowest id", exactly as it was in SQLite.
///
/// No caller needs the new row's id — recording returns nothing — so there is
/// no read-back and nothing for an own-creations read-back to cover.
#[spacetimedb::reducer]
pub fn record_usage_event(ctx: &ReducerContext, row: UsageEvent, cap: i64) -> Result<(), String> {
    if cap <= 0 {
        return Err(format!("usage cap must be positive, got {cap}"));
    }
    // The inserted row's own id IS the highest id, because `#[auto_inc]`
    // never hands out anything but the next value — no need to scan the
    // table for a max that insert already told us.
    let inserted = ctx.db.usage_events().insert(UsageEvent {
        // Never trust an incoming id on a create — see `create_task`.
        id: 0,
        recorded_by: caller_identity(ctx),
        ..row
    });
    let cap = cap.max(USAGE_EVENT_CAP);
    if ctx.db.usage_events().count() > cap as u64 + USAGE_PRUNE_SLACK {
        prune_usage_events(ctx, inserted.id, cap);
    }
    Ok(())
}

/// Delete every usage event with `id <= highest - cap`.
pub fn prune_usage_events(ctx: &ReducerContext, highest: i64, cap: i64) {
    let threshold = highest - cap;
    if threshold <= 0 {
        return;
    }
    let stale: Vec<i64> = ctx
        .db
        .usage_events()
        .iter()
        .filter(|e| e.id <= threshold)
        .map(|e| e.id)
        .collect();
    for id in stale {
        ctx.db.usage_events().id().delete(id);
    }
}

/// The caller's usage, grouped, on demand (task #98756). `query_usage` calls
/// it; no view or subscription serves usage rows, because a view over them
/// would re-run over a person's whole history on every recorded event.
///
/// Built for wasm only. A procedure's transaction calls host imports
/// (`procedure_start_mut_tx` and friends) that the native `test-utils` store
/// does not provide, so compiling it into `spacetime/module-tests` fails the
/// link of every test binary there. Its body is `usage_summary_for`, which the
/// module's own unit tests cover natively.
#[cfg(target_arch = "wasm32")]
#[spacetimedb::procedure]
pub fn own_usage_summary(
    ctx: &mut spacetimedb::ProcedureContext,
    category: Option<String>,
    actor: Option<String>,
    since: Option<String>,
    limit: i64,
) -> Vec<UsageSummaryRow> {
    let who = ctx.sender().to_hex().to_string();
    let filter = UsageFilter {
        category,
        actor,
        since,
        limit,
    };
    ctx.with_tx(|tx| usage_summary_for(tx, &who, &filter))
}

/// The delete pre-check's read of the store's TRUE rows
/// (`tasks.allium: DeleteTask`, `epics.allium: DeleteEpic`, `BatchDelete`).
///
/// A read, not a write: the board's own rows are a subscription replica and a
/// task reopened on another board may not have reached it yet, so the board
/// asks the store before it tears anything down. Body is `delete_check_for`,
/// which the module's native tests cover. A procedure for the same reason as
/// `own_usage_summary`: wasm-only.
#[cfg(target_arch = "wasm32")]
#[spacetimedb::procedure]
pub fn check_deletable(
    ctx: &mut spacetimedb::ProcedureContext,
    task_ids: Vec<i64>,
    epic_ids: Vec<i64>,
) -> DeleteCheck {
    ctx.with_tx(|tx| delete_check_for(tx, &task_ids, &epic_ids))
}

/// One archived task (`mcp-task-tools.allium: GetArchivedTaskViaMcp`). A procedure, not a view: no board subscribes to
/// the archive, which grows without bound. Every record is served to anyone who asks.
#[cfg(target_arch = "wasm32")]
#[spacetimedb::procedure]
pub fn read_archived_task(ctx: &mut spacetimedb::ProcedureContext, id: i64) -> Option<ArchivedTask> {
    ctx.with_tx(|tx| tx.archived_task(id))
}

/// The archived tasks in `epic_id` (`0` for any) and
/// `repo_paths` (empty for any) (`mcp-task-tools.allium:
/// ListArchivedTasksViaMcp`). Body is [`archived_tasks_for`].
#[cfg(target_arch = "wasm32")]
#[spacetimedb::procedure]
pub fn list_archived_tasks(
    ctx: &mut spacetimedb::ProcedureContext,
    epic_id: i64,
    repo_paths: Vec<String>,
) -> Vec<ArchivedTask> {
    ctx.with_tx(|tx| archived_tasks_for(tx, epic_id, &repo_paths))
}
