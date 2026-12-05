//! Data rules the reducers enforce, run against the in-memory store. Twins of
//! the live-store cases in `tests/spacetime_module/data_rules.rs`.

use crate::common::*;
use dispatch_spacetime_module::*;
#[allow(unused_imports)]
use spacetimedb::Table;

/// `mcp-task-tools.allium: UpdateTaskViaMcp`, enforced where the rows are.
#[test]
fn an_illegal_sub_status_is_refused_at_the_reducer_with_the_old_wording() {
    let store = Store::new();
    let epic = store.create_epic("alice", "epic");
    let id = store.create("alice", epic_task("task", epic, "backlog"));

    let bad = TaskPatch {
        sub_status: Some("active".into()),
        ..TaskPatch::default()
    };
    let why = store
        .call("alice", |ctx| {
            patch_task(ctx, id, bad, "operator".to_string())
        })
        .expect_err("active is not a backlog sub-status");
    assert!(
        why.contains("sub_status 'active' is not valid for status 'backlog'"),
        "{why}"
    );

    // Judged against the status the patch moves to, not the one the row has.
    let both = TaskPatch {
        sub_status: Some("active".into()),
        status: Some("running".into()),
        ..TaskPatch::default()
    };
    store
        .call("alice", |ctx| {
            patch_task(ctx, id, both, "operator".to_string())
        })
        .expect("running accepts active");
}

/// `epics.allium: UpdateEpicViaMcp` / `ReparentEpicFromTui`.
#[test]
fn a_parent_cycle_is_refused_at_the_reducer() {
    let store = Store::new();
    let a = store.create_epic("alice", "a");
    let b = store
        .call("alice", |ctx| {
            create_epic(
                ctx,
                Epic {
                    title: "b".into(),
                    parent_epic_id: a,
                    ..blank_epic()
                },
            )
        })
        .map(|()| store.db().epics().iter().map(|e| e.id).max().expect("epic"))
        .expect("create_epic");

    let patch = EpicPatch {
        parent_epic_id: Some(b),
        ..EpicPatch::default()
    };
    let why = store
        .call("alice", |ctx| patch_epic(ctx, a, patch))
        .expect_err("a cycle is refused");
    assert!(
        why.contains("would create a cycle in the epic hierarchy"),
        "{why}"
    );
}

/// `epics.allium`'s routing note: the store places a task of a grouped epic.
#[test]
fn a_task_created_in_a_grouped_epic_lands_in_its_repo_sub_epic() {
    let store = Store::new();
    let root = store
        .call("alice", |ctx| {
            create_epic(
                ctx,
                Epic {
                    title: "root".into(),
                    group_by_repo: true,
                    ..blank_epic()
                },
            )
        })
        .map(|()| store.db().epics().iter().map(|e| e.id).max().expect("epic"))
        .expect("create_epic");
    let task = Task {
        repo_path: "/x/alpha".into(),
        ..epic_task("task", root, "backlog")
    };
    let id = store.create("alice", task);

    let sub = store
        .db()
        .epics()
        .iter()
        .find(|e| e.origin == "repo-group")
        .expect("a sub-epic for the task's repo");
    assert!(sub.title.contains("alpha"), "{}", sub.title);
    assert_eq!(sub.parent_epic_id, root);
    assert_eq!(
        store.task(id).epic_id,
        sub.id,
        "in the sub-epic, not the root"
    );
}
fn repo_rows(store: &Store, path: &str) -> Vec<(String, String, String)> {
    let mut rows: Vec<_> = store
        .db()
        .repo_paths()
        .iter()
        .filter(|r| r.path == path)
        .map(|r| (r.host, r.github_path, r.verify_command))
        .collect();
    rows.sort();
    rows
}

/// A store with two hosts, both Alice's: repo-path writes name a host and only
/// its owner may make them.
fn repo_store() -> Store {
    let store = Store::new();
    // The first connection stamps the current rules version (and runs every
    // one-time fix over the then-empty store); later ones rewind from it.
    store
        .call("alice", |ctx| {
            stamp_rules_version_on_connect(ctx);
            Ok(())
        })
        .expect("first connect");
    store.register_host_for("host-a", "alice");
    store.register_host_for("host-b", "alice");
    store
}

/// A row as an older board left it (no host, or a host that is not ours to
/// act for), which no reducer can create now.
fn seed(store: &Store, path: &str, host: &str, github: &str) {
    store
        .call("alice", |ctx| {
            ctx.db.repo_paths().insert(RepoPath {
                id: 0,
                path: path.into(),
                last_used: "t".into(),
                verify_command: String::new(),
                default_wrap_up_mode: String::new(),
                host: host.into(),
                github_path: github.into(),
            });
            Ok(())
        })
        .expect("seed");
}

fn save(store: &Store, path: &str, host: &str, github: &str) {
    store
        .call("alice", |ctx| {
            save_repo_path(ctx, path.into(), "t".into(), host.into(), github.into())
        })
        .expect("save");
}

/// `core.allium: SavedRepoPath` — a path is one row per (path, host): a second
/// host saving the same path gets its own row and the first keeps its own.
#[test]
fn two_hosts_saving_one_path_each_own_a_row() {
    let store = repo_store();
    save(&store, "/repo", "host-a", "org/api");
    save(&store, "/repo", "host-b", "org/api");
    let hosts: Vec<String> = repo_rows(&store, "/repo")
        .into_iter()
        .map(|r| r.0)
        .collect();
    assert_eq!(hosts, vec!["host-a", "host-b"]);
}

/// Saving again touches the host's own row; it does not add a second one.
#[test]
fn saving_twice_from_one_host_keeps_one_row() {
    let store = repo_store();
    save(&store, "/repo", "host-a", "org/api");
    save(&store, "/repo", "host-a", "org/api");
    assert_eq!(repo_rows(&store, "/repo").len(), 1);
}

/// A save by a host adopts a row no one owns instead of adding a second one.
#[test]
fn saving_a_path_adopts_a_row_that_has_no_host() {
    let store = repo_store();
    seed(&store, "/repo", "", "");
    save(&store, "/repo", "host-b", "org/api");
    assert_eq!(
        repo_rows(&store, "/repo"),
        vec![("host-b".into(), "org/api".into(), String::new())]
    );
}

/// `core.allium: SavedRepoPath.github_path` — the verify command belongs to the
/// repository: setting it through one host's path reaches every row that
/// shares the GitHub path, even at a different local path.
#[test]
fn the_verify_command_is_shared_across_rows_with_one_github_path() {
    let store = repo_store();
    save(&store, "/home/a/api", "host-a", "org/api");
    save(&store, "/home/b/code/api", "host-b", "org/api");
    save(&store, "/home/a/other", "host-a", "org/other");
    store
        .call("alice", |ctx| {
            set_verify_command(ctx, "/home/a/api".into(), "host-a".into(), "make ci".into())
        })
        .expect("set");
    assert_eq!(repo_rows(&store, "/home/b/code/api")[0].2, "make ci");
    assert_eq!(repo_rows(&store, "/home/a/other")[0].2, "");
}

/// A host that saves the repo later starts with the command already set.
#[test]
fn a_new_row_starts_with_its_repositorys_verify_command() {
    let store = repo_store();
    save(&store, "/home/a/api", "host-a", "org/api");
    store
        .call("alice", |ctx| {
            set_verify_command(ctx, "/home/a/api".into(), "host-a".into(), "make ci".into())
        })
        .expect("set");
    save(&store, "/home/b/api", "host-b", "org/api");
    assert_eq!(repo_rows(&store, "/home/b/api")[0].2, "make ci");
}

/// `core.allium: SavedRepoPath.github_path` — without a GitHub path a row is
/// its own repository: another host's row of the same path may hold another
/// repository, so a command set through one does not reach the other.
#[test]
fn a_row_without_a_github_path_is_its_own_repository() {
    let store = repo_store();
    save(&store, "/repo", "host-a", "");
    save(&store, "/repo", "host-b", "");
    store
        .call("alice", |ctx| {
            set_verify_command(ctx, "/repo".into(), "host-a".into(), "make".into())
        })
        .expect("set");
    assert_eq!(
        repo_rows(&store, "/repo"),
        vec![
            ("host-a".into(), String::new(), "make".into()),
            ("host-b".into(), String::new(), String::new()),
        ]
    );
}

/// Nor does a row without a GitHub path join, or widen into, the repository of
/// a row at its path that has one.
#[test]
fn a_row_without_a_github_path_does_not_join_a_repository_at_its_path() {
    let store = repo_store();
    save(&store, "/repo", "host-b", "org/b");
    save(&store, "/elsewhere", "host-b", "org/b");
    store
        .call("alice", |ctx| {
            set_verify_command(ctx, "/repo".into(), "host-b".into(), "make b".into())
        })
        .expect("set b");
    save(&store, "/repo", "host-a", "");
    assert_eq!(repo_rows(&store, "/repo")[0].2, "", "a new row takes nothing");
    store
        .call("alice", |ctx| {
            set_verify_command(ctx, "/repo".into(), "host-a".into(), "make a".into())
        })
        .expect("set a");
    assert_eq!(repo_rows(&store, "/repo")[1].2, "make b");
    assert_eq!(repo_rows(&store, "/elsewhere")[0].2, "make b");
}

/// `cli.allium: PruneRepoPathsViaCli` — adoption stamps only an unowned row.
#[test]
fn adopting_a_path_stamps_only_an_unowned_row() {
    let store = repo_store();
    seed(&store, "/legacy", "", "");
    save(&store, "/owned", "host-a", "");
    for p in ["/legacy", "/owned", "/missing"] {
        store
            .call("alice", |ctx| {
                adopt_repo_path(ctx, p.into(), "host-b".into())
            })
            .expect("adopt never fails");
    }
    assert_eq!(repo_rows(&store, "/legacy")[0].0, "host-b");
    assert_eq!(repo_rows(&store, "/owned")[0].0, "host-a");
    assert!(repo_rows(&store, "/missing").is_empty());
}

/// A delete removes the caller's row or an unowned one, and refuses a path only
/// another host has, naming that host.
#[test]
fn deleting_a_path_removes_own_or_unowned_rows_and_refuses_other_hosts() {
    let store = repo_store();
    save(&store, "/repo", "host-a", "");
    seed(&store, "/legacy", "", "");

    let err = store
        .call("alice", |ctx| {
            delete_repo_path(ctx, "/repo".into(), "host-b".into())
        })
        .expect_err("another host's row is refused");
    assert!(err.to_string().contains("host-a"), "{err}");
    assert_eq!(repo_rows(&store, "/repo").len(), 1);

    store
        .call("alice", |ctx| {
            delete_repo_path(ctx, "/legacy".into(), "host-b".into())
        })
        .expect("an unowned row may be removed");
    assert!(repo_rows(&store, "/legacy").is_empty());

    store
        .call("alice", |ctx| {
            delete_repo_path(ctx, "/repo".into(), "host-a".into())
        })
        .expect("owner delete");
    assert!(repo_rows(&store, "/repo").is_empty());
}

/// Deleting one host's row leaves the other host's row of the same path.
#[test]
fn deleting_a_path_leaves_another_hosts_row_of_it() {
    let store = repo_store();
    save(&store, "/repo", "host-a", "");
    save(&store, "/repo", "host-b", "");
    store
        .call("alice", |ctx| {
            delete_repo_path(ctx, "/repo".into(), "host-a".into())
        })
        .expect("delete");
    assert_eq!(repo_rows(&store, "/repo")[0].0, "host-b");
}

/// A path nobody has saved is not an error (a stale view, as before).
#[test]
fn deleting_an_unknown_path_is_ok() {
    let store = repo_store();
    store
        .call("alice", |ctx| {
            delete_repo_path(ctx, "/nope".into(), "host-a".into())
        })
        .expect("nothing to delete");
}

/// `core.allium: SavedRepoPath` (authority) — every repo-path reducer is
/// refused for a host the caller does not own, and changes nothing.
#[test]
fn repo_path_writes_are_refused_for_a_host_the_caller_does_not_own() {
    let store = repo_store();
    store.register_host_for("bobs", "bob");
    seed(&store, "/bobs", "bobs", "org/bobs");
    seed(&store, "/legacy", "", "");
    for host in ["bobs", "nowhere", ""] {
        let results = [
            store.call("alice", |ctx| {
                save_repo_path(
                    ctx,
                    "/forged".into(),
                    "t".into(),
                    host.into(),
                    String::new(),
                )
            }),
            store.call("alice", |ctx| {
                adopt_repo_path(ctx, "/legacy".into(), host.into())
            }),
            store.call("alice", |ctx| {
                delete_repo_path(ctx, "/bobs".into(), host.into())
            }),
            store.call("alice", |ctx| {
                set_verify_command(ctx, "/bobs".into(), host.into(), "evil".into())
            }),
        ];
        for result in results {
            assert!(result.is_err(), "host {host:?} must be refused");
        }
    }
    assert_eq!(
        repo_rows(&store, "/bobs"),
        vec![("bobs".into(), "org/bobs".into(), String::new())]
    );
    assert!(repo_rows(&store, "/forged").is_empty());
    assert_eq!(repo_rows(&store, "/legacy")[0].0, "");
}

/// A7 — two machines hold different repositories at one path: a verify command
/// is set through the calling host's own row, not the first row by path.
#[test]
fn a_verify_command_is_set_through_the_calling_hosts_row() {
    let store = repo_store();
    save(&store, "/code/x", "host-a", "org/one");
    save(&store, "/code/x", "host-b", "org/two");
    store
        .call("alice", |ctx| {
            set_verify_command(ctx, "/code/x".into(), "host-b".into(), "make two".into())
        })
        .expect("set");
    let rows = repo_rows(&store, "/code/x");
    assert_eq!(rows[0], ("host-a".into(), "org/one".into(), String::new()));
    assert_eq!(
        rows[1],
        ("host-b".into(), "org/two".into(), "make two".into())
    );
}

/// A host with no row of the path cannot set its command through another's.
#[test]
fn a_verify_command_is_refused_for_a_path_only_another_host_has() {
    let store = repo_store();
    save(&store, "/repo", "host-a", "");
    let err = store
        .call("alice", |ctx| {
            set_verify_command(ctx, "/repo".into(), "host-b".into(), "x".into())
        })
        .expect_err("host-b has no row of /repo");
    assert!(err.contains("host-b"), "{err}");
    assert_eq!(repo_rows(&store, "/repo")[0].2, "");
}

// -- R7: one verify command per repository, whoever owns each host ----------

/// Alice owns `host-a`, Bob `host-b`.
fn two_owners_store() -> Store {
    let store = Store::bare();
    store
        .call("alice", |ctx| {
            stamp_rules_version_on_connect(ctx);
            Ok(())
        })
        .expect("first connect");
    store.register_host_for("host-a", "alice");
    store.register_host_for("host-b", "bob");
    store
}

fn save_as(store: &Store, who: &str, path: &str, host: &str, github: &str) {
    store
        .call(who, |ctx| {
            save_repo_path(ctx, path.into(), "t".into(), host.into(), github.into())
        })
        .expect("save");
}

fn set_as(store: &Store, who: &str, path: &str, host: &str, command: &str) {
    store
        .call(who, |ctx| {
            set_verify_command(ctx, path.into(), host.into(), command.into())
        })
        .expect("set");
}

/// A set reaches every row of the repository, another owner's included.
#[test]
fn a_verify_command_reaches_the_rows_of_another_hosts_owner() {
    let store = two_owners_store();
    save_as(&store, "alice", "/home/a/api", "host-a", "org/api");
    save_as(&store, "bob", "/tmp/x", "host-b", "org/api");
    set_as(&store, "bob", "/tmp/x", "host-b", "make ci");
    assert_eq!(repo_rows(&store, "/home/a/api")[0].2, "make ci");
    save_as(&store, "alice", "/home/a/api2", "host-a", "org/api");
    assert_eq!(repo_rows(&store, "/home/a/api2")[0].2, "make ci");
}

/// A save fills the empty rows of its repository whoever owns them.
#[test]
fn a_save_fills_an_empty_row_of_another_hosts_owner() {
    let store = two_owners_store();
    save_as(&store, "alice", "/home/a/api", "host-a", "org/api");
    save_as(&store, "bob", "/tmp/x", "host-b", "org/api");
    set_as(&store, "bob", "/tmp/x", "host-b", "bobs");
    assert_eq!(repo_rows(&store, "/home/a/api")[0].2, "bobs");
}

// -- A4: rows linked before one verify command per repository ------------------

fn seed_with_command(
    store: &Store,
    path: &str,
    host: &str,
    github: &str,
    last_used: &str,
    command: &str,
) {
    store
        .call("alice", |ctx| {
            ctx.db.repo_paths().insert(RepoPath {
                id: 0,
                path: path.into(),
                last_used: last_used.into(),
                verify_command: command.into(),
                host: host.into(),
                github_path: github.into(),
                default_wrap_up_mode: String::new(),
            });
            Ok(())
        })
        .expect("seed");
}

fn connect_after_rewinding_to(store: &Store, version: i64) {
    store
        .call("root", |ctx| {
            ctx.db
                .rules_version()
                .id()
                .update(RulesVersion { id: 1, version });
            Ok(())
        })
        .expect("rewind");
    store
        .call("alice", |ctx| {
            stamp_rules_version_on_connect(ctx);
            Ok(())
        })
        .expect("connect");
}

/// `core.allium: SavedRepoPath.verify_command` — rows of one repository hold
/// one value. The first connection after the module that added the rule gives
/// every linked row the command of the most recently used row that has one.
#[test]
fn the_upgrade_unifies_the_verify_command_of_linked_rows() {
    let store = repo_store();
    seed_with_command(
        &store,
        "/home/a/api",
        "host-a",
        "org/api",
        "2026-01-01",
        "old",
    );
    seed_with_command(
        &store,
        "/home/b/api",
        "host-b",
        "org/api",
        "2026-02-01",
        "new",
    );
    seed_with_command(&store, "/home/c/api", "host-b", "org/api", "2026-03-01", "");
    seed_with_command(
        &store,
        "/home/a/other",
        "host-a",
        "org/other",
        "2026-01-01",
        "keep",
    );
    connect_after_rewinding_to(&store, REPO_PATH_VERIFY_RULES_VERSION - 1);
    for path in ["/home/a/api", "/home/b/api", "/home/c/api"] {
        assert_eq!(repo_rows(&store, path)[0].2, "new", "{path}");
    }
    assert_eq!(repo_rows(&store, "/home/a/other")[0].2, "keep");
}

/// A store already past that version is left alone: a later bump must not
/// re-run the fix over commands set since.
#[test]
fn a_later_connection_does_not_unify_again() {
    let store = repo_store();
    seed_with_command(
        &store,
        "/home/a/api",
        "host-a",
        "org/api",
        "2026-01-01",
        "one",
    );
    seed_with_command(
        &store,
        "/home/b/api",
        "host-b",
        "org/api",
        "2026-02-01",
        "two",
    );
    connect_after_rewinding_to(&store, REPO_PATH_VERIFY_RULES_VERSION);
    assert_eq!(repo_rows(&store, "/home/a/api")[0].2, "one");
}

// -- `tasks.allium: InsertedTaskSubStatusMustFit` and `SubStatusAutoreset` ----

fn unfit_task(id: i64) -> Task {
    Task {
        id,
        sub_status: "active".into(),
        ..user_task("odd", "alice")
    }
}

/// A create whose pair does not fit is refused and writes nothing; a seed
/// resets the pair instead (`SeedsNormaliseLikeMigrations`).
#[test]
fn a_create_with_an_unfit_sub_status_is_refused_and_a_seed_resets_it() {
    let store = Store::new();
    store
        .call_as_scheduler(|ctx| seed_tasks(ctx, vec![unfit_task(7)]))
        .expect("a seed carrying an unfit pair is reset");
    assert_eq!(store.task(7).sub_status, "none");
    store.db().tasks().id().delete(7);
    let why = store
        .call("alice", |ctx| {
            create_task(ctx, unfit_task(0), "operator".to_string())
        })
        .expect_err("a create carrying an unfit pair");
    assert!(why.contains("is not valid for status"), "{why}");
    assert_eq!(store.db().tasks().iter().count(), 0);
}

// -- `tasks.allium: BaseBranchIsABranchName` --------------------------------

/// A seed restores its rows as they were, and a write that leaves a stored
/// base branch alone is not judged on it; changing it is.
#[test]
fn a_stored_base_branch_is_judged_only_when_a_write_changes_it() {
    let store = Store::new();
    store
        .call_as_scheduler(|ctx| {
            seed_tasks(
                ctx,
                vec![Task {
                    id: 7,
                    base_branch: "--octopus".into(),
                    ..user_task("old", "alice")
                }],
            )
        })
        .expect("a seed is restored as it was");
    assert_eq!(store.task(7).base_branch, "--octopus");

    let retitle = TaskPatch {
        title: Some("renamed".into()),
        ..TaskPatch::default()
    };
    store
        .call("alice", |ctx| patch_task(ctx, 7, retitle, "operator".to_string()))
        .expect("an unchanged base branch is not judged");
    assert_eq!(store.task(7).title, "renamed");

    let rebase = TaskPatch {
        base_branch: Some("-y".into()),
        ..TaskPatch::default()
    };
    let why = store
        .call("alice", |ctx| patch_task(ctx, 7, rebase, "operator".to_string()))
        .expect_err("a changed base branch is judged");
    assert!(why.contains("base branch '-y' is not a valid branch name"), "{why}");
    assert_eq!(store.task(7).base_branch, "--octopus");
}

/// A row stored with an unfit pair is reset once, on the first connection
/// after the module that enforces the rule.
#[test]
fn the_upgrade_resets_a_stored_unfit_sub_status_once() {
    let store = repo_store();
    store
        .call("alice", |ctx| {
            ctx.db.tasks().insert(unfit_task(0));
            Ok(())
        })
        .expect("plant an odd row");
    let id = store.max_task_id();
    connect_after_rewinding_to(&store, SUB_STATUS_FIT_RULES_VERSION - 1);
    assert_eq!(store.task(id).sub_status, "none");
}

/// A store already at that version is left alone.
#[test]
fn a_later_connection_does_not_reset_again() {
    let store = repo_store();
    store
        .call("alice", |ctx| {
            ctx.db.tasks().insert(unfit_task(0));
            Ok(())
        })
        .expect("plant an odd row");
    let id = store.max_task_id();
    connect_after_rewinding_to(&store, SUB_STATUS_FIT_RULES_VERSION);
    assert_eq!(store.task(id).sub_status, "active");
}

/// `core.allium: UniqueFeedRolePerParent`: re-parenting an epic under a
/// parent that already holds an epic with its feed role is refused at the
/// reducer, and the epic stays where it was.
#[test]
fn reparenting_onto_a_twin_of_its_role_is_refused() {
    let store = Store::new();
    let first_parent = store.create_epic("alice", "one");
    let second_parent = store.create_epic("alice", "two");
    let mut roles = Vec::new();
    for parent in [first_parent, second_parent] {
        store
            .call("alice", |ctx| {
                create_epic(
                    ctx,
                    Epic {
                        title: "mine".into(),
                        parent_epic_id: parent,
                        feed_role: ROLE_MY_REVIEWS.into(),
                        ..blank_epic()
                    },
                )
            })
            .expect("one role per parent");
        roles.push(store.db().epics().iter().map(|e| e.id).max().expect("epic"));
    }
    let why = store
        .call("alice", |ctx| {
            patch_epic(
                ctx,
                roles[1],
                EpicPatch {
                    parent_epic_id: Some(first_parent),
                    ..EpicPatch::default()
                },
            )
        })
        .expect_err("the parent already has a my_reviews epic");
    assert!(why.contains("already exists"), "{why}");
    assert_eq!(store.epic(roles[1]).parent_epic_id, second_parent);
}


fn repo_defaults(store: &Store, path: &str) -> Vec<String> {
    let mut rows: Vec<String> = store
        .db()
        .repo_paths()
        .iter()
        .filter(|r| r.path == path)
        .map(|r| r.default_wrap_up_mode)
        .collect();
    rows.sort();
    rows
}

fn set_default(store: &Store, path: &str, host: &str, mode: &str) -> Result<(), String> {
    store.call("alice", |ctx| {
        set_default_wrap_up_mode(ctx, path.into(), host.into(), mode.into())
    })
}

/// `core.allium: SavedRepoPath.default_wrap_up_mode` belongs to the repository:
/// a set through one host's row reaches every row with the same GitHub path,
/// and a clear clears them all.
#[test]
fn the_default_wrap_up_mode_is_shared_across_rows_with_one_github_path() {
    let store = repo_store();
    save(&store, "/home/a/api", "host-a", "org/api");
    save(&store, "/home/b/api", "host-b", "org/api");
    save(&store, "/home/a/other", "host-a", "org/other");
    set_default(&store, "/home/a/api", "host-a", "rebase").expect("set");
    assert_eq!(repo_defaults(&store, "/home/b/api"), vec!["rebase"]);
    assert_eq!(repo_defaults(&store, "/home/a/other"), vec![""]);

    set_default(&store, "/home/b/api", "host-b", "").expect("clear");
    assert_eq!(repo_defaults(&store, "/home/a/api"), vec![""]);
}

/// Only a `core/WrapUpMode` literal (or `""` to clear) is stored.
#[test]
fn a_default_wrap_up_mode_outside_the_enum_is_refused() {
    let store = repo_store();
    save(&store, "/repo", "host-a", "");
    let why = set_default(&store, "/repo", "host-a", "merge").expect_err("not a mode");
    assert!(why.contains("merge"), "{why}");
    assert_eq!(repo_defaults(&store, "/repo"), vec![""]);
}

/// The same authority as a verify command: the caller must own the host, and a
/// path only another host has is not reachable.
#[test]
fn a_default_wrap_up_mode_is_refused_for_a_path_only_another_host_has() {
    let store = repo_store();
    save(&store, "/repo", "host-a", "");
    let why = set_default(&store, "/repo", "host-b", "rebase").expect_err("no row of host-b");
    assert!(why.contains("no repo path"), "{why}");
    store.register_host_for("bobs", "bob");
    let refused = store.call("alice", |ctx| {
        set_default_wrap_up_mode(ctx, "/repo".into(), "bobs".into(), "rebase".into())
    });
    assert!(refused.is_err(), "alice may not act for bob's host");
}

/// `tasks.allium: NewTaskTakesItsRepositoryWrapUpDefault` — a created task with
/// no mode takes its repository's default, whichever host's row holds it; a
/// named mode wins; another repository's task stays undecided.
#[test]
fn a_new_task_without_a_mode_takes_its_repositorys_default() {
    let store = repo_store();
    save(&store, "/repo", "host-a", "org/api");
    save(&store, "/elsewhere", "host-a", "");
    set_default(&store, "/repo", "host-a", "rebase").expect("set");

    let plain = store.create("alice", user_task("plain", "alice"));
    assert_eq!(store.task(plain).wrap_up_mode, "rebase");

    let named = store.create(
        "alice",
        Task {
            wrap_up_mode: "pr".into(),
            ..user_task("named", "alice")
        },
    );
    assert_eq!(store.task(named).wrap_up_mode, "pr");

    let other = store.create(
        "alice",
        Task {
            repo_path: "/elsewhere".into(),
            ..user_task("other", "alice")
        },
    );
    assert_eq!(store.task(other).wrap_up_mode, "");

    let signalled = store.create_signalled("alice", user_task("signalled", "alice"));
    assert_eq!(store.task(signalled).wrap_up_mode, "rebase");
}

/// A row of the same repository at another path carries the default too: the
/// read follows the repository, not the one row of the task's path.
#[test]
fn a_new_task_takes_the_default_through_a_sibling_row() {
    let store = repo_store();
    save(&store, "/home/a/api", "host-a", "org/api");
    set_default(&store, "/home/a/api", "host-a", "done").expect("set");
    // Saved after the set, so its own row holds no default.
    save(&store, "/home/b/api", "host-b", "org/api");
    let id = store.create(
        "alice",
        Task {
            repo_path: "/home/b/api".into(),
            ..user_task("t", "alice")
        },
    );
    assert_eq!(store.task(id).wrap_up_mode, "done");
}

/// Only new tasks: setting a default leaves an existing task's mode alone, and
/// a mode cleared after creation stays cleared.
#[test]
fn setting_a_default_leaves_existing_tasks_alone() {
    let store = repo_store();
    save(&store, "/repo", "host-a", "");
    let before = store.create("alice", user_task("before", "alice"));
    set_default(&store, "/repo", "host-a", "rebase").expect("set");
    assert_eq!(store.task(before).wrap_up_mode, "");

    let after = store.create("alice", user_task("after", "alice"));
    let clear = TaskPatch {
        wrap_up_mode: Some(String::new()),
        ..TaskPatch::default()
    };
    store
        .call("alice", |ctx| patch_task(ctx, after, clear, "operator".into()))
        .expect("clear");
    assert_eq!(store.task(after).wrap_up_mode, "");
}

/// A phoenix respawn is a creation: a predecessor with no mode respawns with
/// its repository's default.
#[test]
fn a_phoenix_respawn_takes_its_repositorys_default() {
    let store = repo_store();
    save(&store, "/repo", "host-a", "");
    let id = store.create(
        "alice",
        Task {
            phoenix: true,
            ..user_task("recurring", "alice")
        },
    );
    set_default(&store, "/repo", "host-a", "done").expect("set");
    store
        .call("alice", |ctx| {
            patch_task(ctx, id, status_patch("done"), "operator".into())
        })
        .expect("to done");
    let respawn = store
        .db()
        .tasks()
        .iter()
        .find(|t| t.id != id)
        .expect("the respawned task");
    assert_eq!(store.task(id).wrap_up_mode, "");
    assert_eq!(respawn.wrap_up_mode, "done");
}

/// A review-tagged task is never wrapped up (`ReviewTasksAreNotWrappedUp`), so
/// it takes no default.
#[test]
fn a_review_tagged_task_takes_no_default() {
    let store = repo_store();
    save(&store, "/repo", "host-a", "");
    set_default(&store, "/repo", "host-a", "rebase").expect("set");
    for tag in ["pr-review", "dependabot", "release-please"] {
        let id = store.create(
            "alice",
            Task {
                tag: tag.into(),
                ..user_task(tag, "alice")
            },
        );
        assert_eq!(store.task(id).wrap_up_mode, "", "{tag}");
    }
}
