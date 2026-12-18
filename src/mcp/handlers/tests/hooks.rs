use super::*;

use crate::board_event::BoardEvent;
use crate::hooks::wire::{HookRequest, ObservedEvent};
use crate::mcp::handlers::hooks::handle_hook;
use crate::models::{HookEventKind, TaskId};

/// task #4967: a hook event that the board applies successfully must push a
/// per-task refresh, so the card's label updates without waiting on the
/// tick-driven poll (agent-health.allium: HookEventsPushALiveRefresh).
async fn assert_pushes_task_changed(kind: HookEventKind) {
    let (notify_tx, mut notify_rx) = mpsc::unbounded_channel::<BoardEvent>();
    let (state, _db) = test_state_with_overrides(
        Arc::new(MockProcessRunner::new(vec![])),
        Some(notify_tx),
        None,
    )
    .await;
    let task_id = create_task_fixture(&state).await;

    let request = HookRequest::Observe(ObservedEvent::Event {
        occurred_at: None,
        session: None,
        task_id,
        kind,
        background: crate::models::BackgroundWork::default(),
        counts_unknown: false,
    });
    let _ = handle_hook(State(state), Json(request)).await;

    match notify_rx.recv().await {
        Some(BoardEvent::TaskChanged(id)) => assert_eq!(id, task_id),
        other => panic!("expected TaskChanged({task_id:?}), got {other:?}"),
    }
}

#[tokio::test]
async fn pre_tool_use_pushes_task_changed() {
    assert_pushes_task_changed(HookEventKind::PreToolUse).await;
}

/// Same guarantee for the Notification event, which is what drives the
/// needs_input label specifically.
#[tokio::test]
async fn notification_pushes_task_changed() {
    assert_pushes_task_changed(HookEventKind::Notification(None)).await;
}

/// A hook whose task no longer exists succeeds as a no-op
/// (agent-health.allium: MissingTaskSucceeds) and must not push a refresh for
/// a row that isn't there.
#[tokio::test]
async fn missing_task_does_not_push_task_changed() {
    let (notify_tx, mut notify_rx) = mpsc::unbounded_channel::<BoardEvent>();
    let (state, _db) = test_state_with_overrides(
        Arc::new(MockProcessRunner::new(vec![])),
        Some(notify_tx),
        None,
    )
    .await;

    let request = HookRequest::Observe(ObservedEvent::Event {
        occurred_at: None,
        session: None,
        task_id: TaskId(999_999),
        kind: HookEventKind::PreToolUse,
        background: crate::models::BackgroundWork::default(),
        counts_unknown: false,
    });
    let _ = handle_hook(State(state), Json(request)).await;

    notify_rx.close();
    assert!(
        notify_rx.recv().await.is_none(),
        "a hook for a missing task must not push a refresh"
    );
}

/// A PreToolUse hook for a task the store holds but this board cannot decode
/// still stamps the activity (the store checks `running` itself) and does not
/// fail the agent's hook (observability.allium:
/// `ReadByIdReportsAnUndecodableTask`).
#[tokio::test]
async fn a_pre_tool_use_for_an_undecodable_task_is_still_applied() {
    use crate::hooks::wire::{HookResponse, ObserveOutcome};
    let db = Store::open_in_memory().unwrap();
    db.plant_undecodable_task(42);
    let (state, _db) = state_over(
        Arc::new(db),
        Arc::new(MockProcessRunner::new(vec![])),
        None,
        None,
        None,
    );

    // PreToolUse is the event that reads the row; dropping it would freeze
    // the agent's activity on every board.
    let request = HookRequest::Observe(ObservedEvent::Event {
        occurred_at: None,
        session: None,
        task_id: TaskId(42),
        kind: HookEventKind::PreToolUse,
        background: crate::models::BackgroundWork::default(),
        counts_unknown: false,
    });
    let Json(resp) = handle_hook(State(state), Json(request)).await;
    assert!(
        matches!(resp, HookResponse::Observed(ObserveOutcome::Applied)),
        "{resp:?}"
    );
}

/// agent-tree.allium: AnUndecodableTaskIsAnsweredAsMissing.
#[tokio::test]
async fn a_pane_view_of_an_undecodable_task_answers_with_no_task() {
    let db = Store::open_in_memory().unwrap();
    db.plant_undecodable_task(42);
    let (state, _db) = state_over(
        Arc::new(db),
        Arc::new(MockProcessRunner::new(vec![])),
        None,
        None,
        None,
    );
    let Json(view) = crate::mcp::handlers::handle_pane_view(
        State(state),
        Json(crate::hooks::wire::PaneViewRequest {
            task_id: TaskId(42),
        }),
    )
    .await
    .unwrap();
    assert_eq!(view.task, None);
}

/// The undecodable-task warning is logged once per task id, not per tool call.
#[test]
fn the_undecodable_task_warning_is_given_once_per_task() {
    use crate::mcp::handlers::hooks::first_undecodable_warning;
    assert!(first_undecodable_warning(TaskId(424_242)));
    assert!(!first_undecodable_warning(TaskId(424_242)));
    assert!(first_undecodable_warning(TaskId(424_243)));
}

/// A pane keypress delivered over the hook endpoint is recorded as a
/// keybinding usage event under the row's action and the key, and does not
/// push a task refresh (`PanesRecordUsageLikeTheBoard`).
#[tokio::test]
async fn a_pane_keypress_is_recorded_as_keybinding_usage() {
    let (notify_tx, mut notify_rx) = mpsc::unbounded_channel::<BoardEvent>();
    let (state, db) = test_state_with_overrides(
        Arc::new(MockProcessRunner::new(vec![])),
        Some(notify_tx),
        None,
    )
    .await;
    let request = HookRequest::Observe(ObservedEvent::PaneKey {
        action: "navigate_half_page_down".to_string(),
        key: "d".to_string(),
    });
    let Json(answer) = handle_hook(State(state), Json(request)).await;
    assert_eq!(
        answer,
        crate::hooks::wire::HookResponse::Observed(crate::hooks::wire::ObserveOutcome::Applied)
    );
    let rows = db
        .query_usage(&crate::store::UsageQuery::default())
        .await
        .unwrap();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].category, "keybinding");
    assert_eq!(rows[0].action, "navigate_half_page_down");
    assert!(notify_rx.try_recv().is_err(), "no refresh for usage");
}

/// A body the board cannot decode (an event a newer hook binary added) is a
/// JSON `Failed` outcome, not an HTTP 422 the agent would see.
#[tokio::test]
async fn undecodable_hook_body_answers_a_failed_outcome() {
    use crate::hooks::wire::{HookResponse, ObserveOutcome};
    let state = test_state().await;
    let body = axum::body::Bytes::from_static(
        br#"{"hook":"observe","event":"from_the_future","task_id":"0194ed5b-f38a-71a7-93fe-7d246f200001"}"#,
    );
    let resp = crate::mcp::handlers::handle_hook_body(State(state), json_headers(), body).await;
    assert_eq!(resp.status(), axum::http::StatusCode::OK);
    let bytes = axum::body::to_bytes(resp.into_body(), 4096).await.unwrap();
    let parsed: HookResponse = serde_json::from_slice(&bytes).unwrap();
    assert!(
        matches!(
            parsed,
            HookResponse::Observed(ObserveOutcome::Failed { .. })
        ),
        "{parsed:?}"
    );
}

fn json_headers() -> axum::http::HeaderMap {
    let mut h = axum::http::HeaderMap::new();
    h.insert(
        axum::http::header::CONTENT_TYPE,
        "application/json; charset=utf-8".parse().unwrap(),
    );
    h
}

/// A cross-origin `text/plain` POST needs no preflight, so the hook route
/// refuses anything not declared JSON — and never applies the event.
#[tokio::test]
async fn non_json_hook_post_is_refused() {
    let state = test_state().await;
    let body = axum::body::Bytes::from_static(
        br#"{"hook":"observe","event":"event","task_id":"0194ed5b-f38a-71a7-93fe-7d246f200001","kind":"pre_tool_use"}"#,
    );
    for headers in [axum::http::HeaderMap::new(), {
        let mut h = axum::http::HeaderMap::new();
        h.insert(
            axum::http::header::CONTENT_TYPE,
            "text/plain".parse().unwrap(),
        );
        h
    }] {
        let resp =
            crate::mcp::handlers::handle_hook_body(State(state.clone()), headers, body.clone())
                .await;
        assert_eq!(
            resp.status(),
            axum::http::StatusCode::UNSUPPORTED_MEDIA_TYPE
        );
    }
}

// -- An orchestrator's hooks (agent-health.allium: OrchestratorHooks) --------

async fn orchestrated_state() -> (Arc<McpState>, crate::models::Orchestrator) {
    let (state, _db) =
        test_state_with_overrides(Arc::new(MockProcessRunner::new(vec![])), None, None).await;
    let epic = state.db_write().create_epic("E", "", None).await.unwrap();
    state
        .db_write()
        .switch_orchestrator_on(epic.id, None, None)
        .await
        .unwrap();
    state.db.ensure_orchestrator(epic.id).await.unwrap();
    let row = state.db.list_orchestrators().await.remove(0);
    (state, row)
}

/// OrchestratorTurnClearsTheRestartFlag: the Stop of an orchestrator's
/// session is its completed turn.
#[tokio::test]
async fn an_orchestrators_stop_records_its_turn() {
    use crate::hooks::wire::{HookResponse, ObserveOutcome, OrchestratorEvent};
    let (state, row) = orchestrated_state().await;
    state
        .db
        .start_orchestrator_session(row.id, false)
        .await
        .unwrap();

    let request = HookRequest::ObserveOrchestrator(OrchestratorEvent::Stop {
        name: row.name.clone(),
    });
    let Json(answer) = handle_hook(State(state.clone()), Json(request)).await;

    assert_eq!(answer, HookResponse::Observed(ObserveOutcome::Applied));
    let after = state.db.list_orchestrators().await.remove(0);
    assert!(after.last_turn_at.is_some());
}

/// OrchestratorHooks: a late Stop of a session whose row is down is refused
/// and reported as a failed delivery.
#[tokio::test]
async fn a_stop_for_a_down_orchestrator_is_a_failed_delivery() {
    use crate::hooks::wire::{HookResponse, ObserveOutcome, OrchestratorEvent};
    let (state, row) = orchestrated_state().await;

    let request = HookRequest::ObserveOrchestrator(OrchestratorEvent::Stop {
        name: row.name.clone(),
    });
    let Json(answer) = handle_hook(State(state.clone()), Json(request)).await;

    let HookResponse::Observed(ObserveOutcome::Failed { reason }) = answer else {
        panic!("{answer:?}");
    };
    assert!(reason.contains("is not running"), "{reason}");
    let after = state.db.list_orchestrators().await.remove(0);
    assert!(after.last_turn_at.is_none());
}

/// DeliveredAsATaskHookIs: the store refuses a name with no holder.
#[tokio::test]
async fn a_stop_for_an_unknown_orchestrator_is_refused() {
    use crate::hooks::wire::{HookResponse, ObserveOutcome, OrchestratorEvent};
    let (state, _row) = orchestrated_state().await;

    let request = HookRequest::ObserveOrchestrator(OrchestratorEvent::Stop {
        name: "nobody".into(),
    });
    let Json(answer) = handle_hook(State(state), Json(request)).await;

    let HookResponse::Observed(ObserveOutcome::Failed { reason }) = answer else {
        panic!("{answer:?}");
    };
    assert!(
        reason.contains("no orchestrator is named nobody"),
        "{reason}"
    );
}

/// `agent-health.allium: BoardOrchestratorHooks`: the board orchestrator's
/// Stop records its turn on its own row, and a Stop of a session that is not
/// live is a failed delivery.
#[tokio::test]
async fn a_board_orchestrators_stop_records_its_turn() {
    use crate::hooks::wire::{HookResponse, ObserveOutcome, OrchestratorEvent};
    let (state, _db) =
        test_state_with_overrides(Arc::new(MockProcessRunner::new(vec![])), None, None).await;
    state.db.ensure_board_orchestrator().await.unwrap();
    let name = state.db.board_orchestrator().await.unwrap().unwrap().name;
    let stop = || HookRequest::ObserveOrchestrator(OrchestratorEvent::Stop { name: name.clone() });

    let Json(refused) = handle_hook(State(state.clone()), Json(stop())).await;
    let HookResponse::Observed(ObserveOutcome::Failed { reason }) = refused else {
        panic!("{refused:?}");
    };
    assert!(reason.contains("is not running"), "{reason}");

    state
        .db
        .start_board_orchestrator_session(false)
        .await
        .unwrap();
    let Json(answer) = handle_hook(State(state.clone()), Json(stop())).await;

    assert_eq!(answer, HookResponse::Observed(ObserveOutcome::Applied));
    let after = state.db.board_orchestrator().await.unwrap().unwrap();
    assert!(after.last_turn_at.is_some());
}

/// A buffer a test's tracing subscriber writes into.
#[derive(Clone, Default)]
struct LogBuffer(Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for LogBuffer {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// agent-health.allium: HookStop, "Unreadable counts": the Stop is applied as
/// one with nothing listed, and the board warns, naming the task.
#[tokio::test]
async fn a_stop_with_unknown_counts_is_applied_and_warned() {
    use crate::hooks::wire::{HookResponse, ObserveOutcome};
    let (state, _db) =
        test_state_with_overrides(Arc::new(MockProcessRunner::new(vec![])), None, None).await;
    let task_id = create_task_fixture(&state).await;
    let log = LogBuffer::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(move || writer.clone())
        .with_ansi(false)
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let request = HookRequest::Observe(ObservedEvent::Event {
        occurred_at: None,
        session: None,
        task_id,
        kind: HookEventKind::Stop,
        background: crate::models::BackgroundWork::default(),
        counts_unknown: true,
    });
    let Json(resp) = handle_hook(State(state), Json(request)).await;

    assert!(
        matches!(resp, HookResponse::Observed(ObserveOutcome::Applied)),
        "{resp:?}"
    );
    let logged = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    assert!(
        logged.contains("WARN") && logged.contains("background counts unknown"),
        "log: {logged}"
    );
    assert!(logged.contains(&task_id.to_string()), "log: {logged}");
}

#[tokio::test]
async fn incomplete_task_hooks_exit_quietly_and_warn_once_per_outage() {
    use crate::hooks::wire::{HookResponse, ObserveOutcome};
    use crate::sync::{SdkReducerCaller, SettledIdentity, SharedRows, SpacetimeSdkConnector};
    let rows = Arc::new(SharedRows::new());
    let connector = Arc::new(SpacetimeSdkConnector::new("offline", rows.clone()));
    let status = Arc::new(SettledIdentity::default());
    let dir = tempfile::tempdir().unwrap();
    let state = test_state_over_db(Arc::new(Store::new(
        rows.clone(),
        Arc::new(SdkReducerCaller::new(connector, status.clone())),
        status,
        Arc::new(crate::clock::SystemClock),
        dir.path(),
    )));
    let log = LogBuffer::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(move || writer.clone())
        .with_ansi(false)
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);
    for outage in 1..=2 {
        rows.clear();
        for (task_id, kind) in [
            (TaskId(1), HookEventKind::PreToolUse),
            (TaskId(1), HookEventKind::Stop),
            (TaskId(2), HookEventKind::PreToolUse),
            (TaskId(2), HookEventKind::SessionState(true)),
        ] {
            let request = HookRequest::Observe(ObservedEvent::Event {
                occurred_at: None,
                session: Some(crate::models::DispatchSessionId(1)),
                task_id,
                kind,
                background: Default::default(),
                counts_unknown: false,
            });
            let Json(answer) = handle_hook(State(state.clone()), Json(request)).await;
            assert_eq!(answer, HookResponse::Observed(ObserveOutcome::Applied));
        }
        let logged = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
        assert_eq!(logged.matches("WARN").count(), outage, "{logged}");
        assert!(logged.contains("not connected"), "{logged}");
        rows.mark_seeded();
    }
}
