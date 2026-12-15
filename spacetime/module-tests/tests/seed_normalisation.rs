//! A restore meets the one-time migrations' normalisation
//! (`spacetime-seed.allium: SeedsNormaliseLikeMigrations`), run against the
//! in-memory store.

use crate::common::*;
use dispatch_spacetime_module::*;
#[allow(unused_imports)]
use spacetimedb::Table;

fn learning(id: i64, scope: &str, scope_ref: Option<&str>, author: &str) -> Learning {
    Learning {
        id,
        kind: "pitfall".into(),
        summary: "s".into(),
        detail: None,
        scope: scope.into(),
        scope_ref: scope_ref.map(String::from),
        tags: "[]".into(),
        status: "approved".into(),
        source_task_id: None,
        upvote_count: 0,
        last_upvoted_at: None,
        created_at: "2026-09-19 10:00:00".into(),
        updated_at: "2026-09-19 10:00:00".into(),
        embedding: None,
        workspace_id: 7,
        author: author.into(),
        sorted_at: String::new(),
    }
}

/// K1: a task-scoped learning in a snapshot lands retired.
#[test]
fn a_restored_task_scoped_learning_lands_retired() {
    let store = Store::bare();
    store
        .call_as_scheduler(|ctx| seed_learnings(ctx, vec![learning(1, "task", Some("404"), "alice")]))
        .expect("seed_learnings");
    let row = store.db().learnings().id().find(1).expect("row");
    assert_eq!(row.scope, "repo");
    assert_eq!(row.scope_ref.as_deref(), Some("404"));
    assert_eq!(row.status, "archived");
}

/// An epic learning whose epic is gone lands archived, as the migration
/// archives it (`learnings.allium: ReScopeLearningsOnEpicDelete`).
#[test]
fn a_restored_learning_of_a_missing_epic_lands_archived() {
    let store = Store::bare();
    store
        .call_as_scheduler(|ctx| seed_learnings(ctx, vec![learning(1, "epic", Some("404"), "alice")]))
        .expect("seed_learnings");
    let row = store.db().learnings().id().find(1).expect("row");
    assert_eq!(row.status, "archived");
    assert_eq!(row.scope_ref.as_deref(), Some("404"));
}

/// A learning of a task in an epic takes the task's repo, as the migration
/// does it, and keeps its author.
#[test]
fn a_restored_task_learning_of_an_epic_task_takes_its_repo() {
    let store = Store::bare();
    store
        .call_as_scheduler(|ctx| {
            seed_epics(
                ctx,
                vec![Epic {
                    id: crate::common::fixture_uuid(5),
                    title: "e".into(),
                    ..blank_epic()
                }],
            )
        })
        .expect("seed_epics");
    store
        .call_as_scheduler(|ctx| {
            seed_tasks(
                ctx,
                vec![Task {
                    id: crate::common::fixture_uuid(9),
                    title: "t".into(),
                    repo_path: "/repo".into(),
                    epic_id: crate::common::fixture_uuid(5),
                    owner: String::new(),
                    ..blank_task()
                }],
            )
        })
        .expect("seed_tasks");
    store
        .call_as_scheduler(|ctx| seed_learnings(ctx, vec![learning(1, "task", Some("0194ed5b-f38a-71a7-93fe-7d246f200009"), "alice")]))
        .expect("seed_learnings");
    let row = store.db().learnings().id().find(1).expect("row");
    assert_eq!(row.author, "alice");
    assert_eq!(row.scope_ref.as_deref(), Some("/repo"));
}

/// A learning of any other scope is stored as it came.
#[test]
fn a_restored_repo_learning_is_untouched() {
    let store = Store::bare();
    store
        .call_as_scheduler(|ctx| seed_learnings(ctx, vec![learning(1, "repo", Some("/r"), "alice")]))
        .expect("seed_learnings");
    let row = store.db().learnings().id().find(1).expect("row");
    assert_eq!((row.status.as_str(), row.workspace_id), ("approved", 7));
}

/// K2: a snapshot task whose sub_status its status does not allow is restored
/// with the status's default.
#[test]
fn a_restored_task_with_an_unfit_sub_status_is_reset() {
    let store = Store::bare();
    store
        .call_as_scheduler(|ctx| {
            seed_tasks(
                ctx,
                vec![Task {
                    id: crate::common::fixture_uuid(3),
                    title: "t".into(),
                    repo_path: "/repo".into(),
                    status: "backlog".into(),
                    sub_status: "approved".into(),
                    owner: identity_of("alice"),
                    ..blank_task()
                }],
            )
        })
        .expect("an unfit pair is reset, not refused");
    let row = store.db().tasks().id().find(crate::common::fixture_uuid(3)).expect("row");
    assert_eq!(row.sub_status, default_sub_status("backlog"));
}

/// A restore refuses a saved path whose default wrap-up mode is not a
/// wrap-up action, as `set_default_wrap_up_mode` refuses it
/// (`spacetime-seed.allium: StoreRefusesUnknownStatus`).
#[test]
fn a_restored_repo_path_with_an_unknown_default_wrap_up_mode_is_refused() {
    let store = Store::bare();
    let path = |mode: &str| RepoPath {
        id: 3,
        path: "/repo".into(),
        last_used: "2026-09-19 10:00:00".into(),
        verify_command: String::new(),
        host: "host-a".into(),
        github_path: String::new(),
        default_wrap_up_mode: mode.into(),
    };
    let error = store
        .call_as_scheduler(|ctx| seed_repo_paths(ctx, vec![path("teleported")]))
        .expect_err("an unknown mode is refused");
    assert!(error.contains("teleported"), "{error}");
    assert!(store.db().repo_paths().id().find(3).is_none());

    store
        .call_as_scheduler(|ctx| seed_repo_paths(ctx, vec![path("rebase")]))
        .expect("a wrap-up action seeds");
    store
        .call_as_scheduler(|ctx| seed_repo_paths(ctx, vec![path("")]))
        .expect("no default seeds");
}
