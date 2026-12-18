//! Feed ingestion, retired feed items and the delete guards, run against the
//! in-memory store. Twins of `tests/spacetime_module/feeds.rs`.

use crate::common::*;
use dispatch_spacetime_module::*;
#[allow(unused_imports)]
use spacetimedb::Table;

const CREATOR: &str = "test-creator";

fn feed_item(external_id: &str, title: &str, status: &str) -> FeedTaskUpsertItem {
    FeedTaskUpsertItem {
        external_id: external_id.into(),
        title: title.into(),
        description: String::new(),
        repo_path: "/repo".into(),
        status: status.into(),
        sub_status: "none".into(),
        base_branch: "main".into(),
        tag: "chore".into(),
        labels: "[]".into(),
        sort_order: None,
        url: String::new(),
        url_type: String::new(),
        wrap_up_mode: String::new(),
    }
}

fn ingest(store: &Store, epic: u128, items: Vec<FeedTaskUpsertItem>, created_by: &str) {
    let wrapped = items
        .into_iter()
        .map(|item| FeedIngestItem {
            item,
            signals: vec![],
        })
        .collect();
    store
        .call("alice", |ctx| {
            ingest_feed(ctx, epic, wrapped, false, created_by.into())
        })
        .expect("ingest_feed");
}

/// A top-level (or nested) epic that carries a `feed_command`, which is what
/// makes it the key a retirement is written under.
fn feed_epic(store: &Store, title: &str, parent: u128) -> u128 {
    plain_epic_with(store, title, parent, "echo []")
}

fn plain_epic(store: &Store, title: &str, parent: u128) -> u128 {
    plain_epic_with(store, title, parent, "")
}

fn plain_epic_with(store: &Store, title: &str, parent: u128, feed_command: &str) -> u128 {
    let row = Epic {
        title: title.into(),
        parent_epic_id: parent,
        feed_command: feed_command.into(),
        ..blank_epic()
    };
    store
        .call("alice", |ctx| create_epic(ctx, row))
        .expect("create_epic");
    store
        .db()
        .epics()
        .iter()
        .max_by_key(|e| e.sort_order)
        .expect("an epic").id
}

/// A feed task: a task row carrying `external_id`, in `epic`.
fn feed_task(store: &Store, external_id: &str, status: &str, epic: u128) -> u128 {
    let row = Task {
        external_id: external_id.into(),
        ..epic_task(external_id, epic, status)
    };
    store.create("alice", row)
}

fn retire_seed(store: &Store, rows: &[(i64, u128, &str)]) {
    let rows: Vec<RetiredFeedItem> = rows
        .iter()
        .map(|&(id, feed_epic_id, external_id)| RetiredFeedItem {
            id,
            feed_epic_id,
            external_id: external_id.into(),
            retired_at: "2026-09-19 10:00:00".into(),
        })
        .collect();
    store
        .call_as_scheduler(|ctx| seed_retired_feed_items(ctx, rows))
        .expect("seed_retired_feed_items");
}

fn retired_count(store: &Store, pred: impl Fn(&RetiredFeedItem) -> bool) -> usize {
    store
        .db()
        .retired_feed_items()
        .iter()
        .filter(|r| pred(r))
        .count()
}

fn by_external_id(store: &Store, external_id: &str) -> Vec<Task> {
    store
        .db()
        .tasks()
        .iter()
        .filter(|t| t.external_id == external_id)
        .collect()
}

fn task_exists(store: &Store, id: u128) -> bool {
    store.db().tasks().id().find(id).is_some()
}

/// `feeds.allium: UpsertFeedTasks`, "A REFUSED WRITE REFUSES THE INGEST": an
/// item whose sub_status its status does not allow refuses the whole call.
#[test]
fn an_item_the_task_rules_refuse_refuses_the_whole_ingest() {
    let store = Store::new();
    let epic = feed_epic(&store, "feed", 0);
    ingest(
        &store,
        epic,
        vec![feed_item("old-1", "absent next", "backlog")],
        CREATOR,
    );
    let old = by_external_id(&store, "old-1")[0].id;
    let mut bad = feed_item("bad-1", "bad", "backlog");
    bad.sub_status = "conflict".into();
    let items = vec![feed_item("ok-1", "fine", "backlog"), bad]
        .into_iter()
        .map(|item| FeedIngestItem {
            item,
            signals: vec![],
        })
        .collect();
    let refused = store
        .call("alice", |ctx| {
            ingest_feed(ctx, epic, items, false, CREATOR.into())
        })
        .expect_err("a refused item refuses the ingest");
    assert!(
        refused.contains("bad-1"),
        "the refusal names its item: {refused}"
    );
    assert!(task_exists(&store, old), "a refused cycle removes no card");
    assert!(
        by_external_id(&store, "ok-1").is_empty(),
        "nothing of the cycle lands"
    );
    assert!(by_external_id(&store, "bad-1").is_empty());
}

/// `feeds.allium: KeepWorkedOnFeedTask`: a kept card someone moved back to
/// backlog is not deleted by a later absent cycle.
#[test]
fn a_kept_card_moved_back_to_backlog_survives_the_next_absent_cycle() {
    let store = Store::new();
    let epic = feed_epic(&store, "feed", 0);
    ingest(
        &store,
        epic,
        vec![feed_item("k-1", "kept", "backlog")],
        CREATOR,
    );
    let id = by_external_id(&store, "k-1")[0].id;
    store
        .call("alice", |ctx| {
            patch_task(ctx, id, status_patch("review"), "operator".to_string())
        })
        .expect("to review");
    ingest(&store, epic, vec![], CREATOR);
    assert_eq!(store.task(id).status, "done");
    assert!(store.task(id).left_feed);
    store
        .call("alice", |ctx| {
            patch_task(ctx, id, status_patch("backlog"), "operator".to_string())
        })
        .expect("back to backlog");
    ingest(&store, epic, vec![], CREATOR);
    assert!(task_exists(&store, id), "the kept card stays");
}

/// The two-part contract of a re-poll: fields the feed owns move, fields the
/// user or the store own do not.
#[test]
fn feed_upsert_updates_feed_fields_and_preserves_user_and_store_fields() {
    let store = Store::new();
    let epic = plain_epic(&store, "E", 0);
    ingest(
        &store,
        epic,
        vec![feed_item("ext-1", "original title", "backlog")],
        CREATOR,
    );
    let id = by_external_id(&store, "ext-1")[0].id;

    // The user moves it to Running and the store gives it a worktree.
    store
        .call("alice", |ctx| {
            patch_task(
                ctx,
                id,
                TaskPatch {
                    status: Some("running".into()),
                    worktree: Some("wt-1".into()),
                    ..TaskPatch::default()
                },
                "operator".to_string(),
            )
        })
        .expect("patch_task");

    ingest(
        &store,
        epic,
        vec![feed_item("ext-1", "updated title", "backlog")],
        CREATOR,
    );

    let task = store.task(id);
    assert_eq!(
        task.title, "updated title",
        "the feed-owned field must update"
    );
    assert_eq!(
        task.status, "running",
        "a re-poll must not move a user-managed status"
    );
    assert_eq!(
        task.worktree, "wt-1",
        "a re-poll must not touch a store-owned field"
    );
    assert_eq!(
        task.completed_at, "",
        "a never-done task gains no completion stamp"
    );
}

/// `feeds.allium: UnchangedFeedItemIsNotRewritten`. A re-poll that carries the
/// same feed-owned values leaves the row alone, `updated_at` included; one
/// that changes a value writes it and moves `updated_at`.
#[test]
fn feed_upsert_skips_an_unchanged_item_and_writes_a_changed_one() {
    let store = Store::new();
    let epic = plain_epic(&store, "E", 0);
    let mut item = feed_item("ext-1", "title", "backlog");
    item.description = "a long PR body".into();
    item.url = "https://example.com/1".into();
    item.url_type = "pr".into();
    ingest(&store, epic, vec![item.clone()], CREATOR);
    let id = by_external_id(&store, "ext-1")[0].id;
    let first = store.task(id).updated_at;

    store.advance_secs(60);
    ingest(&store, epic, vec![item.clone()], CREATOR);
    assert_eq!(
        store.task(id).updated_at,
        first,
        "an unchanged re-poll must not rewrite the row"
    );

    store.advance_secs(60);
    item.labels = r#"["ci:fail"]"#.into();
    ingest(&store, epic, vec![item], CREATOR);
    let task = store.task(id);
    assert_eq!(task.labels, r#"["ci:fail"]"#);
    assert_ne!(
        task.updated_at, first,
        "a re-poll that changes a feed field must bump updated_at"
    );
}

/// Every row an ingest could touch, as text, sorted: equal snapshots mean the
/// call wrote nothing.
fn ingest_footprint(store: &Store) -> Vec<String> {
    let db = store.db();
    let mut rows: Vec<String> = db
        .tasks()
        .iter()
        .map(|r| format!("{r:?}"))
        .chain(db.epics().iter().map(|r| format!("{r:?}")))
        .chain(db.unseen_tasks().iter().map(|r| format!("{r:?}")))
        .chain(db.agents().iter().map(|r| format!("{r:?}")))
        .chain(db.retired_feed_items().iter().map(|r| format!("{r:?}")))
        .collect();
    rows.sort();
    rows
}

/// `feeds.allium: UnchangedFeedItemIsNotRewritten`, on every ingest shape: a
/// second identical emission writes no row at all, so the store logs nothing
/// for it. Flat, grouped by repo, and the role-routed reviews parent.
#[test]
fn an_identical_emission_writes_nothing_on_any_feed_shape() {
    let item = |ext: &str, repo: &str, signals: &[&str]| {
        let mut item = feed_item(ext, ext, "backlog");
        item.url = format!("https://github.com/org/{repo}/pull/1");
        item.url_type = "pr".into();
        FeedIngestItem {
            item,
            signals: signals.iter().map(|s| s.to_string()).collect(),
        }
    };
    let emission = || {
        vec![
            item("a", "alpha", &["direct-request"]),
            item("b", "beta", &["team-request"]),
            item("c", "gamma", &["author-bot"]),
        ]
    };
    for shape in ["flat", "grouped", "reviews-parent"] {
        let store = Store::new();
        let epic = feed_epic(&store, "E", 0);
        let row = store.epic(epic);
        store.db().epics().id().update(Epic {
            group_by_repo: shape == "grouped",
            feed_role: if shape == "reviews-parent" {
                "reviews-parent".into()
            } else {
                row.feed_role.clone()
            },
            ..row
        });
        let run = || {
            store
                .call("alice", |ctx| {
                    ingest_feed(ctx, epic, emission(), false, CREATOR.into())
                })
                .expect("ingest_feed");
        };
        run();
        let before = ingest_footprint(&store);
        assert_eq!(
            by_external_id(&store, "a").len(),
            1,
            "{shape}: not ingested"
        );
        store.advance_secs(60);
        run();
        assert_eq!(
            ingest_footprint(&store),
            before,
            "{shape}: an identical emission rewrote a row"
        );
    }
}

/// `feeds.allium: ExcludeFromReviews`, `ApprovedReviewStaysOpen`, through the
/// reducer: a review task in review is held while its PR is approved and
/// open, and moves to done once the PR leaves the emission.
#[test]
fn an_approved_review_in_progress_stays_until_its_pr_leaves() {
    let store = Store::new();
    let epic = feed_epic(&store, "Reviews", 0);
    let row = store.epic(epic);
    store.db().epics().id().update(Epic {
        feed_role: "reviews-parent".into(),
        ..row
    });
    let run = |signals: &[&str]| {
        let mut item = feed_item("pr-1", "pr-1", "backlog");
        item.url = "https://github.com/org/repo/pull/1".into();
        item.url_type = "pr".into();
        let items = if signals.is_empty() {
            vec![]
        } else {
            vec![FeedIngestItem {
                item,
                signals: signals.iter().map(|s| s.to_string()).collect(),
            }]
        };
        store
            .call("alice", |ctx| {
                ingest_feed(ctx, epic, items, false, CREATOR.into())
            })
            .expect("ingest_feed");
    };
    run(&["team-request"]);
    let id = by_external_id(&store, "pr-1")[0].id;
    store
        .call("alice", |ctx| {
            patch_task(ctx, id, status_patch("review"), "operator".to_string())
        })
        .expect("to review");

    run(&["reviewed", "approved"]);
    assert_eq!(store.task(id).status, "review");
    assert!(!store.task(id).left_feed);

    run(&[]);
    assert_eq!(store.task(id).status, "done");
    assert!(store.task(id).left_feed);
}

/// An existing non-null url always wins over whatever the item carries; url
/// and url_type move together, never one without the other.
#[test]
fn feed_upsert_keeps_an_existing_url_over_a_re_polled_one() {
    let store = Store::new();
    let epic = plain_epic(&store, "E", 0);
    let mut first = feed_item("ext-1", "t", "backlog");
    first.url = "https://example.com/1".into();
    first.url_type = "pr".into();
    ingest(&store, epic, vec![first], CREATOR);

    let mut second = feed_item("ext-1", "t", "backlog");
    second.url = "https://example.com/2".into();
    second.url_type = "issue".into();
    ingest(&store, epic, vec![second], CREATOR);

    let task = &by_external_id(&store, "ext-1")[0];
    assert_eq!(task.url, "https://example.com/1", "the FIRST url must win");
    assert_eq!(task.url_type, "pr");
}

/// A task born already `done` is stamped complete; a re-poll never re-derives
/// that stamp, matching `write_task`'s own insert-only rule.
#[test]
fn feed_upsert_stamps_completion_only_on_a_genuine_insert() {
    let store = Store::new();
    let epic = plain_epic(&store, "E", 0);
    ingest(&store, epic, vec![feed_item("ext-1", "t", "done")], CREATOR);

    assert_ne!(
        by_external_id(&store, "ext-1")[0].completed_at,
        "",
        "a task created directly into done must be stamped"
    );
}

/// A newly-inserted feed task is stamped with the caller, whatever
/// `created_by` the call names, and a later re-poll of the same item leaves it
/// untouched (`store-split.allium: IdentitiesAreTheCallers`, `feeds.allium:
/// UpsertFeedTasks`).
#[test]
fn feed_upsert_stamps_the_caller_on_insert_only() {
    let store = Store::new();
    let epic = plain_epic(&store, "E", 0);

    ingest(
        &store,
        epic,
        vec![feed_item("ext-1", "t", "backlog")],
        "forged",
    );
    assert_eq!(
        by_external_id(&store, "ext-1")[0].created_by,
        identity_of("alice"),
        "a genuine insert must stamp the caller, not the claimed creator"
    );

    store
        .call("alice", |ctx| {
            let old = ctx.db.tasks().iter().next().expect("the task");
            ctx.db.tasks().id().update(Task {
                created_by: "earlier".into(),
                ..old
            });
            Ok::<(), String>(())
        })
        .expect("seeding an earlier creator");
    ingest(
        &store,
        epic,
        vec![feed_item("ext-1", "updated", "backlog")],
        "forged",
    );
    assert_eq!(
        by_external_id(&store, "ext-1")[0].created_by,
        "earlier",
        "a re-poll must not overwrite created_by"
    );
}

// Retired feed items — delete means "I am done with this item"
//
// `core.allium: RetiredFeedItem`, written by `tasks.allium: DeleteTask` and
// `epics.allium: DeleteEpic`, read by `feeds.allium:
// IngestSkipsRetiredFeedItems`. Every retirement is keyed on the FEED EPIC —
// the nearest epic in the chain carrying a `feed_command` — never on the
// sub-epic the task sat in.

/// `tasks.allium: DeleteTask`'s retirement clause: deleting a feed task writes
/// one record keyed on the NEAREST FEED EPIC in its chain, in the same call
/// that removes the row.
#[test]
fn deleting_a_feed_task_retires_it_under_its_nearest_feed_epic() {
    let store = Store::new();
    let feed = feed_epic(&store, "feed", 0);
    let group = plain_epic(&store, "repo group", feed);
    let id = feed_task(&store, "ext-1", "done", group);

    store
        .call("alice", |ctx| delete_task(ctx, id))
        .expect("delete_task");

    assert!(!task_exists(&store, id), "the task row must be gone");
    assert_eq!(
        retired_count(&store, |r| r.feed_epic_id == feed
            && r.external_id == "ext-1"),
        1,
        "the retirement must be keyed on the feed epic, not the sub-epic"
    );
    assert_eq!(
        retired_count(&store, |r| r.feed_epic_id == group),
        0,
        "nothing may be keyed on the sub-epic the task sat in"
    );
    let stamped = store
        .db()
        .retired_feed_items()
        .iter()
        .next()
        .expect("a record")
        .retired_at;
    assert_ne!(
        stamped, "",
        "a retirement is stamped with the store's clock"
    );
}

/// A manual task (no `external_id`) and a feed-shaped task under no feed epic
/// both retire nothing: there is no cycle to suppress.
#[test]
fn deleting_a_manual_task_or_one_under_no_feed_epic_retires_nothing() {
    let store = Store::new();
    let feed = feed_epic(&store, "feed", 0);
    let plain = plain_epic(&store, "plain", 0);
    let manual = store.create("alice", epic_task("manual", feed, "done"));
    let orphan = feed_task(&store, "ext-orphan", "done", plain);

    for id in [manual, orphan] {
        store
            .call("alice", |ctx| delete_task(ctx, id))
            .expect("delete_task");
    }

    assert_eq!(
        store.db().tasks().iter().count(),
        0,
        "both tasks must be deleted"
    );
    assert_eq!(
        store.db().retired_feed_items().iter().count(),
        0,
        "neither a manual task nor one under no feed epic may be retired"
    );
}

/// `core/RetiredFeedItem: UniqueRetiredFeedItemPerFeed`. Deleting a second task
/// that carries an already-retired (feed epic, external_id) is a no-op; the
/// same id under a DIFFERENT feed epic is its own record.
#[test]
fn retiring_the_same_feed_item_twice_writes_one_record() {
    let store = Store::new();
    let feed = feed_epic(&store, "feed", 0);
    let sub_a = plain_epic(&store, "sub-a", feed);
    let sub_b = plain_epic(&store, "sub-b", feed);
    let other_feed = feed_epic(&store, "other feed", 0);

    // Two tasks with one external id in two sub-epics of one feed: both
    // deletes resolve to the same key and the second must not add a record.
    let first = feed_task(&store, "ext-1", "done", sub_a);
    let second = feed_task(&store, "ext-1", "done", sub_b);
    for id in [first, second] {
        store
            .call("alice", |ctx| delete_task(ctx, id))
            .expect("delete_task");
    }
    assert_eq!(
        retired_count(&store, |r| r.feed_epic_id == feed
            && r.external_id == "ext-1"),
        1,
        "a delete of an already-retired id must not write a second record"
    );

    let third = feed_task(&store, "ext-1", "done", other_feed);
    store
        .call("alice", |ctx| delete_task(ctx, third))
        .expect("delete_task");
    assert_eq!(
        retired_count(&store, |r| r.external_id == "ext-1"),
        2,
        "the same id under a different feed epic is a separate record"
    );
}

/// `feeds.allium: IngestSkipsRetiredFeedItems`: an item whose id is retired
/// under the upsert epic's nearest feed epic, with no surviving task, is never
/// inserted — while a non-retired item in the same batch is.
#[test]
fn feed_upsert_refuses_to_insert_a_retired_external_id() {
    let store = Store::new();
    let feed = feed_epic(&store, "feed", 0);
    let group = plain_epic(&store, "repo group", feed);
    retire_seed(&store, &[(100, feed, "ext-retired")]);

    ingest(
        &store,
        feed,
        vec![
            feed_item("ext-retired", "back again", "backlog"),
            feed_item("ext-new-1", "fresh", "backlog"),
        ],
        CREATOR,
    );
    let _ = group;

    assert!(
        by_external_id(&store, "ext-retired").is_empty(),
        "ingest_feed must not insert a retired id"
    );
    assert_eq!(
        by_external_id(&store, "ext-new-1").len(),
        1,
        "ingest_feed must still insert the batch's non-retired item"
    );
}

/// Suppression covers insertion only. A task still on the board with a retired
/// id is matched and refreshed like any other feed task, and the record itself
/// is untouched by the upsert.
#[test]
fn feed_upsert_refreshes_a_surviving_task_whose_id_is_retired() {
    let store = Store::new();
    let feed = feed_epic(&store, "feed", 0);
    let id = feed_task(&store, "ext-1", "done", feed);
    retire_seed(&store, &[(100, feed, "ext-1")]);

    ingest(
        &store,
        feed,
        vec![feed_item("ext-1", "refreshed title", "backlog")],
        CREATOR,
    );

    assert_eq!(
        store.task(id).title,
        "refreshed title",
        "a surviving task with a retired id must still be refreshed"
    );
    assert_eq!(by_external_id(&store, "ext-1").len(), 1, "no duplicate row");
    assert_eq!(
        retired_count(&store, |r| r.feed_epic_id == feed
            && r.external_id == "ext-1"),
        1,
        "an upsert must not touch the retirement record"
    );
}

/// `epics.allium: DeleteEpic`'s retirement clause, feed epic surviving: every
/// feed task anywhere in the deleted subtree — nested sub-epics included — is
/// retired under the surviving feed epic above it; a manual task is not.
#[test]
fn deleting_a_sub_epic_retires_its_whole_subtrees_feed_tasks() {
    let store = Store::new();
    let feed = feed_epic(&store, "feed", 0);
    let sub = plain_epic(&store, "sub", feed);
    let sub_sub = plain_epic(&store, "sub-sub", sub);
    feed_task(&store, "ext-a", "done", sub);
    feed_task(&store, "ext-b", "done", sub_sub);
    store.create("alice", epic_task("manual", sub, "done"));

    store
        .call("alice", |ctx| delete_epic(ctx, sub, targets(ctx, &[], &[sub, sub_sub])))
        .expect("delete_epic");

    assert_eq!(
        store.db().tasks().iter().count(),
        0,
        "the whole subtree's tasks go"
    );
    assert!(
        store.db().epics().id().find(feed).is_some(),
        "the feed epic above the deleted sub-epic must survive"
    );
    assert_eq!(
        retired_count(&store, |r| r.feed_epic_id == feed
            && r.external_id == "ext-a"),
        1,
        "a feed task directly in the deleted epic must be retired"
    );
    assert_eq!(
        retired_count(&store, |r| r.feed_epic_id == feed
            && r.external_id == "ext-b"),
        1,
        "a feed task in a nested sub-epic must be retired too"
    );
    assert_eq!(
        store.db().retired_feed_items().iter().count(),
        2,
        "a manual task must not be retired"
    );

    // And the retirement bites: the feed's next cycle does not re-insert.
    ingest(
        &store,
        feed,
        vec![feed_item("ext-a", "a", "backlog")],
        CREATOR,
    );
    assert!(
        by_external_id(&store, "ext-a").is_empty(),
        "a cycle after the delete must not put the item straight back"
    );
}

/// `epics.allium: DeleteEpic` has no status guard: an epic goes with every
/// task of its subtree, at any depth, whatever their status.
#[test]
fn deleting_an_epic_takes_its_unfinished_subtree_tasks() {
    let store = Store::new();
    let root = plain_epic(&store, "root", 0);
    let sub = plain_epic(&store, "sub", root);
    store.create("alice", epic_task("done one", root, "done"));
    store.create("alice", epic_task("still running", sub, "running"));
    store.create("alice", epic_task("not started", sub, "backlog"));

    store
        .call("alice", |ctx| delete_epic(ctx, root, targets(ctx, &[], &[root, sub])))
        .expect("an epic with unfinished tasks is deleted");
    assert_eq!(store.db().epics().iter().count(), 0, "the subtree is gone");
    assert_eq!(store.db().tasks().iter().count(), 0, "every task is gone");
}

/// `tasks.allium: BatchDelete`: a selected epic goes with its unfinished
/// subtree too; only a task selected on its own must be done.
#[test]
fn batch_delete_takes_a_selected_epics_unfinished_tasks() {
    let store = Store::new();
    let epic = plain_epic(&store, "E", 0);
    let running = store.create("alice", epic_task("still running", epic, "running"));
    let other = plain_epic(&store, "other", 0);
    let finished = store.create("alice", epic_task("finished", other, "done"));

    // The running task is selected too, but it is inside the selected epic.
    store
        .call("alice", |ctx| {
            batch_delete(ctx, vec![finished, running], vec![epic], targets(ctx, &[finished, running], &[epic]))
        })
        .expect("batch_delete");
    assert_eq!(store.db().tasks().iter().count(), 0);
    assert_eq!(
        store.db().epics().iter().count(),
        1,
        "only the selected epic goes"
    );
}

/// `tasks.allium: BatchDelete`'s atomic guarantee: one done task and one undone
/// task in a batch refuse the WHOLE call and leave every row untouched.
#[test]
fn batch_delete_refuses_the_whole_batch_when_one_task_is_not_done() {
    let store = Store::new();
    let epic = plain_epic(&store, "E", 0);
    let finished = store.create("alice", epic_task("finished", epic, "done"));
    let running = store.create("alice", epic_task("still running", epic, "running"));

    let why = store
        .call("alice", |ctx| {
            batch_delete(ctx, vec![finished, running], vec![], targets(ctx, &[finished, running], &[]))
        })
        .expect_err("one non-done task must refuse the whole batch");
    assert!(why.contains("not done"), "the refusal must say why: {why}");
    assert!(
        task_exists(&store, finished),
        "a refused batch deletes nothing at all, the done task included"
    );
    assert!(task_exists(&store, running));

    // Once both are done the batch is accepted and removes everything.
    store
        .call("alice", |ctx| {
            patch_task(ctx, running, status_patch("done"), "operator".to_string())
        })
        .expect("patch_task");
    store
        .call("alice", |ctx| {
            batch_delete(ctx, vec![finished, running], vec![], targets(ctx, &[finished, running], &[]))
        })
        .expect("batch_delete");
    assert_eq!(store.db().tasks().iter().count(), 0);
}

/// The success path over BOTH domains at once: a plain task and a fully-done
/// epic's subtree, deleted together in one `batch_delete` call.
#[test]
fn batch_delete_deletes_a_task_and_an_epic_subtree_together() {
    let store = Store::new();
    let epic = plain_epic(&store, "E", 0);
    let in_epic = store.create("alice", epic_task("in the epic", epic, "done"));
    let plain = store.create(
        "alice",
        Task {
            status: "done".into(),
            ..user_task("plain", "alice")
        },
    );
    let _ = in_epic;

    store
        .call("alice", |ctx| batch_delete(ctx, vec![plain], vec![epic], targets(ctx, &[plain], &[epic])))
        .expect("batch_delete");

    assert_eq!(
        store.db().tasks().iter().count(),
        0,
        "both the plain task and the epic's subtask must be gone"
    );
    assert_eq!(
        store.db().epics().iter().count(),
        0,
        "the epic must be gone too"
    );
}

/// Deleting an epic archives its subtasks and keeps their learnings linked,
/// as `delete_task` does (`tasks.allium: ArchiveDeletedTask`): each person's
/// delete path that removes task rows must reproduce it.
#[test]
fn deleting_an_epic_archives_its_subtasks_and_keeps_their_learnings() {
    let store = Store::new();
    let epic = plain_epic(&store, "E", 0);
    // `done`: this test is about learning detachment, not the delete guard.
    let task = store.create("alice", epic_task("source", epic, "done"));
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
    store
        .call_as_scheduler(|ctx| {
            seed_learning_retrievals(
                ctx,
                vec![LearningRetrieval {
                    id: 1,
                    task_id: task,
                    learning_id: 1,
                    source: "prompt_injection".into(),
                    retrieved_at: "2026-09-19 10:00:00".into(),
                }],
            )
        })
        .expect("seed_learning_retrievals");

    store
        .call("alice", |ctx| delete_epic(ctx, epic, targets(ctx, &[], &[epic])))
        .expect("delete_epic");

    let learning = store
        .db()
        .learnings()
        .id()
        .find(1)
        .expect("the learning survives");
    assert_eq!(
        learning.source_task_id,
        Some(task),
        "the learning still names its archived source task"
    );
    assert_eq!(
        store.db().learning_retrievals().iter().count(),
        1,
        "a retrieval naming an archived task is kept"
    );
    assert!(store.db().archived_tasks().id().find(task).is_some());
}

/// Deleting a feed epic is a reset: its feed tasks are retired under nothing
/// (the feed epic is itself doomed), its existing records are dropped with it,
/// and records keyed on a feed epic outside the doomed subtree survive. A feed
/// epic nested under a deleted plain parent is doomed the same way.
#[test]
fn deleting_a_feed_epic_retires_nothing_and_drops_its_records() {
    let store = Store::new();
    let feed = feed_epic(&store, "feed", 0);
    let group = plain_epic(&store, "repo group", feed);
    let other_feed = feed_epic(&store, "other feed", 0);
    let parent = plain_epic(&store, "plain parent", 0);
    let nested = feed_epic(&store, "nested feed", parent);
    feed_task(&store, "ext-a", "done", group);
    feed_task(&store, "ext-b", "done", feed);
    feed_task(&store, "ext-c", "done", nested);
    retire_seed(
        &store,
        &[
            (100, feed, "ext-old"),
            (101, other_feed, "ext-kept"),
            (102, nested, "ext-nested-old"),
        ],
    );

    store
        .call("alice", |ctx| delete_epic(ctx, feed, targets(ctx, &[], &[feed, group])))
        .expect("delete_epic");
    assert_eq!(
        retired_count(&store, |r| r.feed_epic_id == feed),
        0,
        "a deleted feed epic's records go with it, and none are written for it"
    );
    assert_eq!(
        retired_count(&store, |r| r.external_id == "ext-a"
            || r.external_id == "ext-b"),
        0,
        "a feed task under a doomed feed epic has nothing to be retired under"
    );
    assert_eq!(
        retired_count(&store, |r| r.feed_epic_id == other_feed
            && r.external_id == "ext-kept"),
        1,
        "another feed's record must survive"
    );

    store
        .call("alice", |ctx| delete_epic(ctx, parent, targets(ctx, &[], &[parent, nested])))
        .expect("delete_epic");
    assert_eq!(
        retired_count(&store, |r| r.feed_epic_id == nested),
        0,
        "a feed epic nested in a deleted subtree is reset too"
    );
    assert_eq!(
        store.db().retired_feed_items().iter().count(),
        1,
        "only the surviving feed's record may remain"
    );
}

/// `tasks.allium: NewTaskTakesItsRepositoryWrapUpDefault` — a feed insert with
/// no mode takes its repository's default; an item that names one keeps it.
#[test]
fn a_feed_insert_without_a_mode_takes_its_repositorys_default() {
    let store = Store::new();
    store
        .call("alice", |ctx| {
            save_repo_path(ctx, "/repo".into(), "t".into(), String::new())?;
            set_default_wrap_up_mode(ctx, "/repo".into(), "rebase".into())
        })
        .expect("default");
    let epic = feed_epic(&store, "feed", 0);
    let named = FeedTaskUpsertItem {
        wrap_up_mode: "pr".into(),
        ..feed_item("ext-2", "named", "backlog")
    };
    ingest(
        &store,
        epic,
        vec![feed_item("ext-1", "plain", "backlog"), named],
        CREATOR,
    );
    let mode_of = |title: &str| {
        store
            .db()
            .tasks()
            .iter()
            .find(|t| t.title == title)
            .map(|t| t.wrap_up_mode)
    };
    assert_eq!(mode_of("plain").as_deref(), Some("rebase"));
    assert_eq!(mode_of("named").as_deref(), Some("pr"));
}

// obligation: rule-success.RecalculateEpicStatus
#[test]
fn flat_and_grouped_feeds_keep_the_root_open_and_only_the_repo_group_auto_closes() {
    for grouped in [false, true] {
        let store = Store::new();
        let root = feed_epic(&store, "Parent", 0);
        store.db().epics().id().update(Epic {group_by_repo:grouped, ..store.epic(root)});
        let run = |external: &str| {
            let mut item = feed_item(external, external, "backlog");
            item.url = "https://github.com/org/repo/pull/1".into();
            ingest(&store, root, vec![item], CREATOR);
        };
        run("one");
        let task = &by_external_id(&store, "one")[0];
        assert_eq!(task.epic_id != root, grouped);
        store.call("alice", |ctx| patch_task(ctx, task.id, status_patch("done"), "operator".into())).unwrap();
        assert_eq!(store.epic(task.epic_id).ephemeral, grouped);
        assert_eq!(store.epic(task.epic_id).status, if grouped { "done" } else { "backlog" });
        assert_eq!(store.epic(root).status, "backlog");
        store.call("alice", |ctx| patch_epic(ctx, root, epic_status_patch("done"))).unwrap();
        run("one");
        assert_eq!(store.epic(root).status, "done");
        run("two");
        assert_eq!(store.epic(root).status, "backlog");
    }
}
