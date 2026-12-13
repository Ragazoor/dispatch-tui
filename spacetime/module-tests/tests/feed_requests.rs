//! Feed requests (`store-split.allium: FeedRequest`), run against the in-memory
//! store: a row an older module left is still claimed and reported. A stale
//! delete writes no teardown row: the ingesting board tears every removed task
//! down itself.

use crate::common::*;
use dispatch_spacetime_module::*;
#[allow(unused_imports)]
use spacetimedb::Table;

/// alice's two hosts, her feed epic, and `bob`'s host.
fn world() -> (Store, i64) {
    let store = Store::new();
    store.register_host_for(HOST_A, "alice");
    store.register_host_for(HOST_B, "alice");
    store.register_host_for("host-bob", "bob");
    let epic = store.create_epic("alice", "Feed");
    store
        .call("alice", |ctx| {
            patch_epic(
                ctx,
                epic,
                EpicPatch {
                    feed_command: Some("echo []".into()),
                    ..EpicPatch::default()
                },
            )
        })
        .expect("patch_epic");
    (store, epic)
}

fn item(external_id: &str) -> FeedIngestItem {
    FeedIngestItem {
        item: FeedTaskUpsertItem {
            external_id: external_id.into(),
            title: external_id.into(),
            description: String::new(),
            repo_path: "/repo".into(),
            status: "backlog".into(),
            sub_status: "none".into(),
            base_branch: "main".into(),
            tag: String::new(),
            labels: String::new(),
            sort_order: None,
            url: String::new(),
            url_type: String::new(),
            wrap_up_mode: String::new(),
        },
        signals: vec![],
    }
}

fn ingest(store: &Store, epic: i64, items: Vec<FeedIngestItem>) {
    store
        .call("alice", |ctx| {
            ingest_feed(ctx, epic, items, false, "creator".into())
        })
        .expect("ingest_feed");
}

/// The task for `external_id`, held by `host` with a worktree and a window.
/// The window lives on the task's current agent row, as in production: the
/// task row's own `tmux_window` column is always blank (agents A4).
fn hold(store: &Store, external_id: &str, host: &str, worktree: &str, window: &str) -> i64 {
    let task = store
        .db()
        .tasks()
        .iter()
        .find(|t| t.external_id == external_id)
        .expect("the feed task");
    let id = task.id;
    store.db().tasks().id().update(Task {
        host: host.into(),
        worktree: worktree.into(),
        ..task
    });
    if !window.is_empty() {
        store.db().agents().insert(Agent {
            tmux_window: window.into(),
            ..new_agent(
                id,
                &format!("agent-{id}"),
                host,
                "fresh",
                "2026-01-01 00:00:00.000",
            )
        });
    }
    id
}

fn feed_rows(store: &Store) -> Vec<FeedRequest> {
    store.db().feed_requests().iter().collect()
}

// -- Teardown rows ------------------------------------------------------------

/// One machine: a stale delete of a task another host holds writes no
/// teardown row; the ingesting board tears it down.
#[test]
fn a_stale_delete_writes_no_row_for_a_task_another_host_holds() {
    let (store, epic) = world();
    ingest(&store, epic, vec![item("a"), item("b"), item("c")]);
    let a = hold(&store, "a", HOST_B, "/wt/a", "win-a");
    let b = hold(&store, "b", HOST_B, "", "win-b");
    let c = hold(&store, "c", "host-bob", "/wt/c", "win-c");

    ingest(&store, epic, vec![]);

    for task in [a, b, c] {
        assert!(store.db().tasks().id().find(task).is_none(), "{task}");
    }
    assert!(feed_rows(&store).is_empty());
}

#[test]
fn a_stale_delete_writes_no_row_for_the_ingesting_hosts_own_task() {
    let (store, epic) = world();
    ingest(&store, epic, vec![item("a")]);
    hold(&store, "a", HOST_A, "/wt/a", "win-a");

    ingest(&store, epic, vec![]);

    assert!(feed_rows(&store).is_empty());
}

#[test]
fn a_stale_delete_writes_no_row_for_a_task_holding_nothing_or_held_by_no_host() {
    let (store, epic) = world();
    ingest(&store, epic, vec![item("a"), item("b")]);
    hold(&store, "a", HOST_B, "", "");
    hold(&store, "b", "", "/wt/b", "win-b");

    ingest(&store, epic, vec![]);

    assert!(feed_rows(&store).is_empty());
}

// -- Claim and report ---------------------------------------------------------

/// A requested refresh row as an older module left it: no reducer writes one.
fn requested_refresh(store: &Store, epic: i64) -> i64 {
    store
        .db()
        .feed_requests()
        .insert(FeedRequest {
            kind: FEED_REQUEST_REFRESH.into(),
            epic_id: epic,
            state: FEED_REQUESTED.into(),
            requested_at: "2026-01-01 00:00:00.000".into(),
            ..blank_feed_request()
        })
        .id
}

#[test]
fn any_host_claims_and_reports_a_row() {
    let (store, epic) = world();
    let id = requested_refresh(&store, epic);

    store
        .call("alice", |ctx| claim_feed_request(ctx, id))
        .expect("claim");
    assert_eq!(feed_rows(&store)[0].state, FEED_RUNNING);
    store
        .call("alice", |ctx| report_feed_request_done(ctx, id))
        .expect("done");
    assert_eq!(feed_rows(&store)[0].state, FEED_DONE);
    assert!(!feed_rows(&store)[0].finished_at.is_empty());
}

#[test]
fn a_report_needs_a_running_row_and_a_failure_keeps_its_reason() {
    let (store, epic) = world();
    let id = requested_refresh(&store, epic);
    assert!(store
        .call("alice", |ctx| report_feed_request_done(ctx, id))
        .is_err());
    store
        .call("alice", |ctx| claim_feed_request(ctx, id))
        .expect("claim");
    store
        .call("alice", |ctx| {
            report_feed_request_failed(ctx, id, "boom".into())
        })
        .expect("failed");
    let row = &feed_rows(&store)[0];
    assert_eq!(row.state, FEED_FAILED);
    assert_eq!(row.reason, "boom");
}

#[test]
fn a_running_row_is_claimed_again_only_after_the_grace_period() {
    let (store, epic) = world();
    let id = requested_refresh(&store, epic);
    let claim = |store: &Store| store.call("alice", |ctx| claim_feed_request(ctx, id));
    claim(&store).expect("first claim");

    // A second board on the same host id, a moment later, is refused: the first
    // board is most likely still serving the row.
    store.advance_secs(RECLAIM_RUNNING_FEED_REQUEST_SECS - 1);
    assert!(claim(&store).is_err());

    // A board that died mid-serve left it running: past the grace, it is served again.
    store.advance_secs(2);
    claim(&store).expect("reclaim after the grace period");
    assert_eq!(feed_rows(&store)[0].state, FEED_RUNNING);
}

#[test]
fn a_reclaim_restarts_the_grace_period() {
    let (store, epic) = world();
    let id = requested_refresh(&store, epic);
    let claim = |store: &Store| store.call("alice", |ctx| claim_feed_request(ctx, id));
    claim(&store).expect("first claim");
    store.advance_secs(RECLAIM_RUNNING_FEED_REQUEST_SECS + 1);
    claim(&store).expect("reclaim");
    store.advance_secs(RECLAIM_RUNNING_FEED_REQUEST_SECS - 1);
    assert!(claim(&store).is_err(), "claimed_at moved with the reclaim");
}

// -- Q2: nobody aims another host's teardown with a task patch ------------------

fn patch_as(store: &Store, who: &str, task: i64, patch: TaskPatch) -> Result<(), String> {
    store.call(who, |ctx| {
        patch_task(ctx, task, patch, "operator".to_string())
    })
}

fn a_feed_task_held_by(host: &str) -> (Store, i64) {
    let (store, epic) = world();
    ingest(&store, epic, vec![item("a")]);
    let task = hold(&store, "a", host, "/wt/a", "");
    (store, task)
}

#[test]
fn the_owner_of_the_holding_host_may_clear_the_worktree_and_a_repeated_value_is_no_change() {
    let (store, task) = a_feed_task_held_by(HOST_B);

    // The editor sends the repo on every save: a repeat changes nothing.
    patch_as(
        &store,
        "alice",
        task,
        TaskPatch {
            repo_path: Some("/repo".into()),
            ..TaskPatch::default()
        },
    )
    .expect("a repeated repo");
    patch_as(
        &store,
        "alice",
        task,
        TaskPatch {
            worktree: Some(String::new()),
            ..TaskPatch::default()
        },
    )
    .expect("alice owns HOST_B");
    assert_eq!(store.task(task).worktree, "");
}

#[test]
fn the_repo_of_a_task_no_host_holds_stays_editable() {
    let (store, epic) = world();
    ingest(&store, epic, vec![item("a")]);
    let task = hold(&store, "a", "", "", "");

    patch_as(
        &store,
        "alice",
        task,
        TaskPatch {
            repo_path: Some("/elsewhere".into()),
            ..TaskPatch::default()
        },
    )
    .expect("no host holds it");
    assert_eq!(store.task(task).repo_path, "/elsewhere");
}

/// The feed stale delete is not a person's delete: it archives nothing and
/// still detaches the task's learnings (`core.allium: ArchivedTask`).
#[test]
fn a_stale_delete_archives_nothing_and_detaches_learnings() {
    let (store, epic) = world();
    ingest(&store, epic, vec![item("a")]);
    let task = store
        .db()
        .tasks()
        .iter()
        .find(|t| t.external_id == "a")
        .expect("the feed task")
        .id;
    store
        .call_as_scheduler(|ctx| {
            seed_learnings(
                ctx,
                vec![Learning {
                    id: 1,
                    kind: "pitfall".into(),
                    summary: "A learning".into(),
                    detail: None,
                    scope: "repo".into(),
                    scope_ref: None,
                    tags: "[]".into(),
                    status: "approved".into(),
                    source_task_id: Some(task),
                    upvote_count: 0,
                    last_upvoted_at: None,
                    created_at: "2026-09-19 10:00:00".into(),
                    updated_at: "2026-09-19 10:00:00".into(),
                    embedding: None,
                    workspace_id: 0,
                    author: String::new(),
                    sorted_at: String::new(),
                }],
            )
        })
        .expect("seed_learnings");

    ingest(&store, epic, vec![]);

    assert!(
        store.db().tasks().id().find(task).is_none(),
        "stale-deleted"
    );
    assert!(store.db().archived_tasks().id().find(task).is_none());
    let learning = store.db().learnings().id().find(1).expect("survives");
    assert_eq!(learning.source_task_id, None);
}
