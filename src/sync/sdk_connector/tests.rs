use super::answer::{answer_once, awaiting_answer, fire};
use super::outcome::*;
use crate::spacetime::bindings;
use crate::sync::memory_caller::Mirror;
use crate::sync::writes::ReducerOutcome;
use spacetimedb_sdk::__codegen::InternalError;
use tokio::sync::oneshot;

type Raw = std::result::Result<std::result::Result<(), String>, InternalError>;

fn transport_error() -> Raw {
    Err(InternalError::failed_parse("Row", "table"))
}

fn task(title: &str) -> bindings::Task {
    bindings::Task {
        title: title.into(),
        repo_path: "/repo".into(),
        created_at: "2026-10-05 10:00:00".into(),
        created_by: "alice".into(),
        ..dispatch_spacetime_module::blank_task().mirror()
    }
}

fn epic(title: &str) -> bindings::Epic {
    bindings::Epic {
        title: title.into(),
        created_at: "2026-10-05 10:00:00".into(),
        created_by: "alice".into(),
        ..dispatch_spacetime_module::blank_epic().mirror()
    }
}

fn learning(summary: &str) -> bindings::Learning {
    bindings::Learning {
        id: 0,
        kind: "pitfall".into(),
        summary: summary.into(),
        detail: None,
        scope: "repo".into(),
        scope_ref: None,
        tags: String::new(),
        status: "active".into(),
        source_task_id: Some(7),
        upvote_count: 0,
        last_upvoted_at: None,
        created_at: "2026-10-05 10:00:00".into(),
        updated_at: "2026-10-05 10:00:00".into(),
        embedding: None,
        workspace_id: 0,
        author: String::new(),
        sorted_at: String::new(),
    }
}

// --- outcome folding ---

#[test]
fn an_accepted_call_is_applied_with_no_ids() {
    assert_eq!(outcome_of(Ok(Ok(()))), ReducerOutcome::Applied(vec![]));
}

#[test]
fn a_refusal_and_a_transport_error_both_fold_to_refused() {
    assert_eq!(
        outcome_of(Ok(Err("no such task".into()))),
        ReducerOutcome::Refused("no such task".into())
    );
    assert!(matches!(
        outcome_of(transport_error()),
        ReducerOutcome::Refused(why) if why.contains("Failed to parse")
    ));
}

#[test]
fn a_create_scans_for_ids_only_when_it_was_accepted() {
    assert_eq!(
        outcome_with_ids(Ok(Ok(())), || vec![3, 4]),
        ReducerOutcome::Applied(vec![3, 4])
    );
    let refused = outcome_with_ids(Ok(Err("nope".into())), || {
        panic!("the scan must not run on a refusal")
    });
    assert_eq!(refused, ReducerOutcome::Refused("nope".into()));
    let failed = outcome_with_ids(transport_error(), || panic!("no scan on an error"));
    assert!(matches!(failed, ReducerOutcome::Refused(_)));
}

#[test]
fn the_newest_generated_id_is_the_one_read_back() {
    assert_eq!(
        generated_id(ReducerOutcome::Applied(vec![4, 9, 2]), "task").unwrap(),
        9
    );
}

#[test]
fn an_applied_create_with_no_matching_row_names_the_subscription_gap() {
    let err = generated_id(ReducerOutcome::Applied(vec![]), "epic").unwrap_err();
    let text = err.to_string();
    assert!(text.contains("created the epic"), "{text}");
    assert!(
        text.contains("outside this board's subscriptions"),
        "{text}"
    );
}

#[test]
fn a_refused_create_carries_the_stores_reason() {
    let err = generated_id(ReducerOutcome::Refused("bad epic".into()), "task").unwrap_err();
    assert!(err.to_string().contains("refused: bad epic"));
}

#[test]
fn value_or_bail_separates_a_refusal_from_a_transport_failure() {
    assert_eq!(value_or_bail(Ok(Ok(())), "x", || 5).unwrap(), 5);
    let refused = value_or_bail(Ok(Err("why".into())), "the drain", || 5).unwrap_err();
    assert!(refused.to_string().contains("refused the drain"));
    assert!(refused.to_string().contains("why"));
    let failed = value_or_bail(transport_error(), "the drain", || 5).unwrap_err();
    assert!(failed.to_string().contains("could not answer the drain"));
}

#[test]
fn a_flag_is_none_for_a_refusal_and_an_error_for_a_transport_failure() {
    assert_eq!(
        flag_or_refused(Ok(Ok(())), "the stop", || 1).unwrap(),
        Some(1)
    );
    assert_eq!(
        flag_or_refused(Ok(Err("no".into())), "the stop", || 1).unwrap(),
        None
    );
    let failed = flag_or_refused(transport_error(), "the stop", || 1).unwrap_err();
    assert!(
        failed.to_string().contains("could not answer the stop"),
        "{failed}"
    );
}

#[test]
fn only_the_review_spelling_counts_as_review() {
    assert!(is_review("review"));
    assert!(!is_review("Review"));
    assert!(!is_review("running"));
}

// --- create read-back matching ---

#[test]
fn a_task_matches_on_what_the_client_chose_and_not_on_where_the_store_put_it() {
    let sent = task("A");
    assert!(matches_create(&task("A"), &sent));
    assert!(!matches_create(&task("B"), &sent));
    let mut other_author = task("A");
    other_author.created_by = "bob".into();
    assert!(!matches_create(&other_author, &sent));
    let mut other_time = task("A");
    other_time.created_at = "2026-10-05 10:00:01".into();
    assert!(!matches_create(&other_time, &sent));
    // The store may route the task into a repo sub-epic, so the epic it lands
    // in is not something the client can match on.
    let mut routed = task("A");
    routed.epic_id = 2;
    assert!(matches_create(&routed, &sent));
}

#[test]
fn an_epic_matches_only_its_own_creator_title_parent_and_time() {
    let sent = epic("E");
    assert!(matches_created_epic(&epic("E"), &sent));
    assert!(!matches_created_epic(&epic("F"), &sent));
    let mut colleague = epic("E");
    colleague.created_by = "bob".into();
    assert!(!matches_created_epic(&colleague, &sent));
    let mut nested = epic("E");
    nested.parent_epic_id = 9;
    assert!(!matches_created_epic(&nested, &sent));
}

#[test]
fn a_learning_matches_on_content_not_on_the_generated_id() {
    let sent = learning("L");
    let mut stored = learning("L");
    stored.id = 42;
    assert!(matches_created_learning(&stored, &sent));
    assert!(!matches_created_learning(&learning("M"), &sent));
    let mut other_source = learning("L");
    other_source.source_task_id = Some(8);
    assert!(!matches_created_learning(&other_source, &sent));
}

// --- answering ---

#[test]
fn the_first_answer_wins_and_a_second_is_a_no_op() {
    let (answer, mut rx) = answer_once::<i32>();
    let again = answer.clone();
    answer(1);
    again(2);
    assert_eq!(rx.try_recv().unwrap(), 1);
}

#[test]
fn firing_into_a_closed_receiver_does_not_panic() {
    let (tx, rx) = oneshot::channel::<i32>();
    drop(rx);
    fire(tx, 1);
}

#[tokio::test]
async fn a_reducer_answer_is_returned_to_the_waiting_caller() {
    let got = awaiting_answer("a save", |tx| {
        fire(tx, 11);
        Ok(())
    })
    .await
    .unwrap();
    assert_eq!(got, 11);
}

#[tokio::test]
async fn a_dropped_callback_says_the_write_may_have_landed() {
    let err = awaiting_answer::<i32, _>("a save", |tx| {
        drop(tx);
        Ok(())
    })
    .await
    .unwrap_err();
    let text = err.to_string();
    assert!(
        text.contains("dropped before a save was answered"),
        "{text}"
    );
    assert!(text.contains("may or may not"), "{text}");
}

#[tokio::test]
async fn a_request_that_cannot_be_sent_names_what_was_not_sent() {
    let err = awaiting_answer::<i32, _>("a save", |_| Err(spacetimedb_sdk::Error::Disconnected))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("could not send a save"));
}

// ---- The connector and caller with no live connection -----------------------
//
// Everything above exercises pure folding. These drive the `StoreConnector` and
// `ReducerCaller` surfaces on a connector that was never connected, which is the
// state every refusal path starts from and needs no server.

mod unconnected {
    use super::*;
    use crate::models::TaskId;
    use crate::sync::writes::{ReducerCaller, SettledIdentity};
    use crate::sync::{SharedRows, StoreConnector, SubscriptionRequest};
    use std::sync::Arc;

    use super::super::{SdkReducerCaller, SpacetimeSdkConnector};

    fn connector() -> Arc<SpacetimeSdkConnector> {
        Arc::new(SpacetimeSdkConnector::new(
            "dispatch",
            Arc::new(SharedRows::new()),
        ))
    }

    #[tokio::test]
    async fn subscribing_before_connecting_is_refused_by_name() {
        let error = connector()
            .subscribe(&SubscriptionRequest::new("ab12", "host-1"))
            .await
            .unwrap_err();
        assert!(error.to_string().contains("before connecting"), "{error}");
    }

    /// `startup.allium: CloseTheStoreConnectionWhenTheBoardExits`: a second
    /// release, from another exit path, waits for the close the first one is
    /// waiting on rather than returning while the connection is still open.
    #[tokio::test]
    async fn a_second_release_waits_for_the_first_ones_close() {
        let connector = connector();
        let (acknowledge, closed) = tokio::sync::oneshot::channel::<()>();
        *connector.closed.lock().unwrap() = Some(closed);

        let first = tokio::spawn({
            let connector = connector.clone();
            async move { connector.release().await }
        });
        let second = tokio::spawn({
            let connector = connector.clone();
            async move { connector.release().await }
        });
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
        assert!(!first.is_finished(), "the first waits for the close");
        assert!(!second.is_finished(), "the second waits with it");

        acknowledge.send(()).unwrap();
        first.await.unwrap();
        second.await.unwrap();
        let refused = connector.connect("http://127.0.0.1:1", None).await;
        assert!(
            matches!(&refused, Err(e) if e.to_string().contains("released")),
            "a released connector does not connect again"
        );
    }

    /// A subscription that a later subscribe, install or disconnect has
    /// superseded does not seed the rows when its `on_applied` lands late:
    /// `sync.allium: board_rows_complete()` would read as true for a
    /// connection whose own subscription has not applied, and writes would go
    /// out (`AWriteWithNoConnectionIsRefused`).
    #[tokio::test]
    async fn only_the_current_subscription_applies_its_rows() {
        let connector = connector();
        let stale = connector.watch_subscription();
        let current = connector.watch_subscription();
        assert!(!stale.is_current());
        assert!(current.is_current());
        connector.disconnect().await;
        assert!(!current.is_current(), "a disconnect supersedes it too");
    }

    #[tokio::test]
    async fn a_reported_drop_is_handed_over_once() {
        let connector = connector();
        *connector.dropped.lock().unwrap() = Some("socket closed".into());
        assert_eq!(
            connector.take_drop().await.as_deref(),
            Some("socket closed")
        );
        assert_eq!(connector.take_drop().await, None);
    }

    /// A subscription the store drops after applying it is a drop the next
    /// step collects, so the session reconnects (sync.allium:
    /// `ConnectionDropped`); before it applied, the error is the subscribe's
    /// answer, not a drop.
    #[tokio::test]
    async fn a_subscription_error_after_it_applied_is_a_drop() {
        let connector = connector();
        let early = connector.watch_subscription();
        early.errored("refused");
        assert_eq!(connector.take_drop().await, None);

        let watch = connector.watch_subscription();
        watch.mark_applied();
        watch.errored("subscription dropped");
        assert_eq!(
            connector.take_drop().await.as_deref(),
            Some("the store dropped this board's subscription: subscription dropped")
        );
    }

    /// `sync.allium: board_rows_complete`: a drop unseeds the rows when it is
    /// noticed, not at the next step; an error that is not a drop leaves
    /// them alone.
    #[tokio::test]
    async fn a_dropped_subscription_unseeds_the_rows_at_once() {
        let rows = Arc::new(SharedRows::new());
        let connector = SpacetimeSdkConnector::new("dispatch", rows.clone());
        rows.mark_seeded();
        connector
            .watch_subscription()
            .errored("refused before applying");
        assert!(
            rows.is_seeded(),
            "an unapplied subscription's error is no drop"
        );

        let watch = connector.watch_subscription();
        watch.mark_applied();
        watch.errored("subscription dropped");
        assert!(!rows.is_seeded());
    }

    #[tokio::test]
    async fn a_closed_connection_unseeds_the_rows_at_once() {
        let rows = SharedRows::new();
        rows.mark_seeded();
        let slot = std::sync::Mutex::new(None);

        super::super::connect::connection_dropped(&slot, &rows, "socket closed".into());

        assert!(!rows.is_seeded());
        assert_eq!(slot.lock().unwrap().as_deref(), Some("socket closed"));
    }

    /// `sync.allium: ConnectionDropped`: the installed connection's close is a
    /// drop, and unseeds the rows at once.
    #[tokio::test]
    async fn the_live_connections_close_is_a_drop() {
        let rows = Arc::new(SharedRows::new());
        let connector = SpacetimeSdkConnector::new("dispatch", rows.clone());
        let watch = connector.watch_connection();
        connector.make_live(Some(watch.number));
        rows.mark_seeded();

        watch.closed("socket closed".into());

        assert!(!rows.is_seeded());
        assert_eq!(
            connector.take_drop().await.as_deref(),
            Some("socket closed")
        );
    }

    /// The close of a connection the board has replaced lands after the new
    /// one's rows are seeded: it is not the new connection's outage.
    #[tokio::test]
    async fn a_replaced_connections_late_close_leaves_the_new_rows_seeded() {
        let rows = Arc::new(SharedRows::new());
        let connector = SpacetimeSdkConnector::new("dispatch", rows.clone());
        let old = connector.watch_connection();
        connector.make_live(Some(old.number));
        let new = connector.watch_connection();
        connector.make_live(Some(new.number));
        rows.mark_seeded();

        old.closed("the store closed the connection".into());

        assert!(rows.is_seeded());
        assert_eq!(connector.take_drop().await, None);
    }

    /// Neither a connection the board closed itself nor one it abandoned
    /// before installing it reports a drop when its close lands.
    #[tokio::test]
    async fn a_closed_or_never_installed_connections_close_is_no_drop() {
        let rows = Arc::new(SharedRows::new());
        let connector = SpacetimeSdkConnector::new("dispatch", rows.clone());
        let closed = connector.watch_connection();
        connector.make_live(Some(closed.number));
        connector.disconnect().await;
        let abandoned = connector.watch_connection();
        rows.mark_seeded();

        closed.closed("late".into());
        abandoned.closed("late".into());

        assert!(rows.is_seeded());
        assert_eq!(connector.take_drop().await, None);
    }

    /// A late error from a subscription the board has since replaced, or from
    /// a connection it closed, is not this connection's outage.
    #[tokio::test]
    async fn a_superseded_subscriptions_error_is_not_a_drop() {
        let connector = connector();
        let replaced = connector.watch_subscription();
        replaced.mark_applied();
        let _current = connector.watch_subscription();
        replaced.errored("late");
        assert_eq!(connector.take_drop().await, None);

        let closed = connector.watch_subscription();
        closed.mark_applied();
        connector.disconnect().await;
        closed.errored("late");
        assert_eq!(connector.take_drop().await, None);
    }

    #[tokio::test]
    async fn disconnecting_forgets_a_pending_drop() {
        let connector = connector();
        *connector.dropped.lock().unwrap() = Some("socket closed".into());
        connector.disconnect().await;
        assert_eq!(connector.take_drop().await, None);
    }

    #[tokio::test]
    async fn connecting_to_nothing_reports_a_failure_not_a_connection() {
        let connector = connector();
        let result = connector.connect("http://127.0.0.1:1", None).await;
        assert!(result.is_err());
        assert!(connector.current().is_none());
    }

    #[tokio::test]
    async fn a_write_with_no_connection_says_nothing_was_queued() {
        let status = Arc::new(SettledIdentity::default());
        let caller = SdkReducerCaller::new(connector(), status);
        let error = caller.delete_task(TaskId(1)).await.unwrap_err();
        let text = error.to_string();
        assert!(text.contains("not connected"), "{text}");
        assert!(text.contains("nothing was queued"), "{text}");
        assert!(
            crate::sync::NotConnected::is(&error),
            "a local refusal is typed, so a caller can tell it from no answer"
        );
    }

    #[tokio::test]
    async fn a_write_with_no_connection_quotes_the_recorded_outage() {
        let status = Arc::new(SettledIdentity::default());
        status.set_last_error(Some("connection refused".into()));
        let caller = SdkReducerCaller::new(connector(), status);
        let error = caller.delete_task(TaskId(1)).await.unwrap_err();
        assert!(error.to_string().contains("connection refused"), "{error}");
        assert!(crate::sync::NotConnected::is(&error), "{error}");
    }

    #[tokio::test]
    async fn a_create_with_no_connection_is_refused_before_anything_is_sent() {
        let caller = SdkReducerCaller::new(connector(), Arc::new(SettledIdentity::default()));
        let error = caller
            .create_task(task("t"), "operator".to_string())
            .await
            .unwrap_err();
        assert!(error.to_string().contains("not connected"), "{error}");
    }

    /// Every call checks for a connection before it builds anything, so a
    /// board with no store refuses each one the same way. Lists the calls the
    /// tests above leave out, so none can skip the check unnoticed.
    #[tokio::test]
    async fn every_write_with_no_connection_is_refused_alike() {
        use crate::models::{EpicId, LearningId};
        use chrono::Utc;

        let caller = SdkReducerCaller::new(connector(), Arc::new(SettledIdentity::default()));
        let refused = |what: &str, error: anyhow::Error| {
            let text = error.to_string();
            assert!(text.contains("not connected"), "{what}: {text}");
        };
        let host = || "host-1".to_string();

        refused(
            "create_epic",
            caller.create_epic(epic("e")).await.unwrap_err(),
        );
        refused(
            "delete_epic",
            caller.delete_epic(EpicId(1)).await.unwrap_err(),
        );
        refused(
            "batch_delete",
            caller
                .batch_delete(vec![TaskId(1)], vec![EpicId(2)])
                .await
                .unwrap_err(),
        );
        refused(
            "delete_repo_path",
            caller
                .delete_repo_path("/repo".into(), "h".into())
                .await
                .unwrap_err(),
        );
        refused(
            "clear_setting",
            caller
                .clear_setting(host(), "key".into())
                .await
                .unwrap_err(),
        );
        refused(
            "create_learning",
            caller.create_learning(learning("l")).await.unwrap_err(),
        );
        refused(
            "delete_learning",
            caller.delete_learning(LearningId(1)).await.unwrap_err(),
        );
        refused(
            "subagent_start",
            caller
                .subagent_start(TaskId(1), "a".into(), "s".into(), Utc::now())
                .await
                .unwrap_err(),
        );
        refused(
            "subagent_stop",
            caller
                .subagent_stop(TaskId(1), "a".into(), "s".into())
                .await
                .unwrap_err(),
        );
        refused(
            "subagent_clear",
            caller.subagent_clear(TaskId(1)).await.unwrap_err(),
        );
        refused(
            "subagent_clear_and_void_pending_stop",
            caller
                .subagent_clear_and_void_pending_stop(TaskId(1))
                .await
                .unwrap_err(),
        );
        refused(
            "try_record_stop",
            caller
                .try_record_stop(
                    TaskId(1),
                    Utc::now(),
                    crate::models::BackgroundWork::default(),
                )
                .await
                .unwrap_err(),
        );
        refused(
            "expire_background_wait",
            caller.expire_background_wait(TaskId(1)).await.unwrap_err(),
        );
        refused(
            "mark_agent_crashed",
            caller
                .mark_agent_crashed(
                    TaskId(1),
                    crate::models::test_window_seen("task-1", 1),
                    "operator".to_string(),
                )
                .await
                .unwrap_err(),
        );
        refused(
            "release_agent_window",
            caller
                .release_agent_window(
                    TaskId(1),
                    crate::models::test_window_seen("task-1", 1),
                    "operator".to_string(),
                )
                .await
                .unwrap_err(),
        );
        refused(
            "ensure_managed_epics",
            caller
                .ensure_managed_epics("cmd".into(), 60, "".into(), 0)
                .await
                .unwrap_err(),
        );
        refused(
            "close_task",
            caller
                .close_task(TaskId(1), "host".into(), "operator".to_string())
                .await
                .unwrap_err(),
        );
        refused(
            "register_host",
            caller
                .register_host(host(), "label".into(), "alice".into())
                .await
                .unwrap_err(),
        );
    }
}
