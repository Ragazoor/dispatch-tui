use super::*;
use crate::models::EpicOrigin;

// -- Feed ingestion -----------------------------------------------------------

/// A caller that owns the host `laptop` an ingest names (`ingest_feed` takes
/// the host that runs it, and the caller must act for it).
async fn feed_caller() -> (MemoryReducerCaller, Arc<SharedRows>) {
    let (caller, rows) = caller();
    let caller = caller.with_sender("alice");
    caller
        .register_host("laptop".into(), "l".into(), "alice".into())
        .await
        .unwrap();
    (caller, rows)
}

pub(super) fn feed_item(external_id: &str) -> bindings::FeedIngestItem {
    bindings::FeedIngestItem {
        signals: vec![],
        item: bindings::FeedTaskUpsertItem {
            external_id: external_id.into(),
            title: "feed task".into(),
            description: String::new(),
            repo_path: "/repo".into(),
            status: "backlog".into(),
            sub_status: "none".into(),
            base_branch: "main".into(),
            tag: String::new(),
            labels: "[]".into(),
            sort_order: None,
            url: String::new(),
            url_type: String::new(),
            wrap_up_mode: String::new(),
        },
    }
}

#[tokio::test]
async fn ingest_feed_inserts_updates_and_removes_stale_items() {
    let (caller, rows) = feed_caller().await;
    let epic_id = caller.create_epic(blank_epic()).await.unwrap();

    caller
        .ingest_feed(
            epic_id,
            vec![feed_item("a"), feed_item("b")],
            false,
            "tester".into(),
            "laptop".into(),
        )
        .await
        .unwrap();
    assert_eq!(rows.tasks_for_epic(epic_id).len(), 2);

    // Re-upsert with only "a": "b" is stale and removed. "a" must be
    // `done` first, or the reducer's own conformance with `delete_task`'s
    // guard would refuse to remove it — but a feed's stale-delete is a
    // raw row delete, not a guarded `delete_task`, so it removes "b"
    // regardless of status.
    caller
        .ingest_feed(
            epic_id,
            vec![feed_item("a")],
            false,
            "tester".into(),
            "laptop".into(),
        )
        .await
        .unwrap();
    let remaining = rows.tasks_for_epic(epic_id);
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].external_id.as_deref(), Some("a"));
}

/// `feeds.allium: UnchangedFeedItemIsNotRewritten`, mirrored: an unchanged
/// re-poll leaves `updated_at` where it was; a changed one moves it.
#[tokio::test]
async fn ingest_feed_skips_an_unchanged_item_and_writes_a_changed_one() {
    let (caller, rows, clock) = super::dispatch_requests::caller_with_clock();
    let host = super::dispatch_requests::HOST.to_string();
    let epic_id = caller.create_epic(blank_epic()).await.unwrap();
    let mut item = feed_item("a");
    item.item.description = "a long PR body".into();
    let ingest = |items: Vec<bindings::FeedIngestItem>| {
        caller.ingest_feed(epic_id, items, false, "tester".into(), host.clone())
    };

    assert!(ingest(vec![item.clone()]).await.unwrap().won());
    let first = rows.tasks_for_epic(epic_id)[0].updated_at;

    clock.advance(chrono::Duration::seconds(60));
    assert!(ingest(vec![item.clone()]).await.unwrap().won());
    assert_eq!(
        rows.tasks_for_epic(epic_id)[0].updated_at,
        first,
        "an unchanged re-poll must not rewrite the row"
    );

    clock.advance(chrono::Duration::seconds(60));
    item.item.title = "renamed".into();
    assert!(ingest(vec![item]).await.unwrap().won());
    let task = &rows.tasks_for_epic(epic_id)[0];
    assert_eq!(task.title, "renamed");
    assert_ne!(
        task.updated_at, first,
        "a re-poll that changes a feed field must bump updated_at"
    );
}

#[tokio::test]
async fn ingest_feed_refuses_an_unknown_epic() {
    let (caller, _rows) = feed_caller().await;
    let outcome = caller
        .ingest_feed(
            EpicId(999),
            vec![feed_item("a")],
            false,
            "tester".into(),
            "laptop".into(),
        )
        .await
        .unwrap();
    assert!(!outcome.won());
}

fn feed_item_at(external_id: &str, url: &str) -> bindings::FeedIngestItem {
    let mut entry = feed_item(external_id);
    entry.item.url = url.into();
    entry.item.url_type = "pr".into();
    entry
}

/// `GroupedFeedUpsert` creates each repo sub-epic with origin `repo-group`,
/// so that un-grouping the feed (`FlatFeedReconcile`) can find and flatten it.
#[tokio::test]
async fn grouped_ingest_creates_repo_group_sub_epics_that_flat_ingest_flattens() {
    let (caller, rows) = feed_caller().await;
    let epic_id = caller
        .create_epic(bindings::Epic {
            group_by_repo: true,
            ..blank_epic()
        })
        .await
        .unwrap();
    let items = || vec![feed_item_at("a", "https://github.com/org/alpha/pull/1")];

    caller
        .ingest_feed(epic_id, items(), false, "tester".into(), "laptop".into())
        .await
        .unwrap();
    let subs = rows.epics_with_parent(Some(epic_id));
    assert_eq!(subs.len(), 1);
    assert_eq!(subs[0].origin, EpicOrigin::RepoGroup);

    caller
        .patch_epic(
            epic_id,
            bindings::EpicPatch {
                group_by_repo: Some(false),
                ..blank_epic_patch()
            },
        )
        .await
        .unwrap();
    caller
        .ingest_feed(epic_id, items(), false, "tester".into(), "laptop".into())
        .await
        .unwrap();

    assert!(rows.epics_with_parent(Some(epic_id)).is_empty());
    let tasks = rows.tasks_for_epic(epic_id);
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].external_id.as_deref(), Some("a"));
}

/// `store-split.allium: IdentitiesAreTheCallers`: an inserted feed task is
/// stamped with the caller, whatever `created_by` the ingest names, as the
/// module's `ingest_feed` does.
#[tokio::test]
async fn ingest_feed_stamps_the_caller_not_the_claimed_creator() {
    let (caller, _rows) = caller();
    let caller = caller.with_sender("alice").with_identity_rules();
    caller
        .register_host("laptop".into(), "l".into(), "alice".into())
        .await
        .unwrap();
    let epic_id = caller
        .create_epic(bindings::Epic {
            created_by: "alice".into(),
            ..blank_epic()
        })
        .await
        .unwrap();

    caller
        .ingest_feed(
            epic_id,
            vec![feed_item("a")],
            false,
            "forged".into(),
            "laptop".into(),
        )
        .await
        .unwrap()
        .applied()
        .unwrap();

    let stamped: Vec<String> = caller
        .lock()
        .tasks
        .values()
        .map(|t| t.created_by.clone())
        .collect();
    assert_eq!(stamped, vec!["alice".to_string()]);
}

/// An ingest that updates a task no longer in the store is refused, as the
/// module's `ReducerStore::update_task` refuses it, rather than logged and
/// skipped. No ingest path reaches it today.
#[test]
fn an_ingest_update_of_a_missing_task_is_refused() {
    use dispatch_spacetime_module::IngestStore;
    let (caller, _rows) = caller();
    let mut tables = caller.lock();
    let mut store = crate::sync::memory_caller::feed::TablesIngest {
        caller: &caller,
        tables: &mut tables,
        host: "laptop".into(),
    };
    let row = dispatch_spacetime_module::Task {
        id: 42,
        ..dispatch_spacetime_module::blank_task()
    };

    assert_eq!(
        store.update_task(row),
        Err(dispatch_spacetime_module::ingest_task_gone(42))
    );
}
