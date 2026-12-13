//! `task_dispatch` and `task_search` on request rows
//! (`store-split.allium: DispatchRequest`).
//!
//! `mcp-task-tools.allium: DispatchTaskViaMcp` writes a request (origin
//! `mcp`, no mode) and then WAITS on the row for at most
//! `config.dispatch_task_wait_cap` (30s), answering by the row's state:
//! dispatched (the worktree and window), failed (an error carrying the row's
//! reason), or still open when the cap passes (NOT an error: the request id
//! and its state, pointing at `task_search`). `GetTaskViaMcp` shows that request
//! as its `[Dispatch request]` line.
//!
//! No MCP path provisions: the runner here panics on any call. The tests drive
//! the row the way this board's host reactor would — claim, then report —
//! through the store, which is the in-memory double underneath.

use super::*;

use std::time::Duration;

use crate::models::{DispatchMode, DispatchOrigin, DispatchRequestState, TaskId, TmuxWindow};
use crate::store::RequestDispatchAnswer;

/// Bound on awaiting a completion signal — a deadline on a signal, never a
/// wall-clock wait for work to finish.
const SIGNAL_TIMEOUT: Duration = Duration::from_secs(5);

/// An `McpState` whose `task_dispatch` waits at most `cap`, over an in-memory
/// store, with a runner that panics on any subprocess.
fn state_with_wait_cap(cap: Duration) -> (Arc<McpState>, Arc<dyn store::TaskStore>) {
    let (state, _, db) = state_and_store(cap);
    (state, db)
}

/// [`state_with_wait_cap`], keeping the store's own handle so a test can
/// drop and reseed its rows.
fn state_and_store(cap: Duration) -> (Arc<McpState>, Arc<Store>, Arc<dyn store::TaskStore>) {
    let store = Arc::new(Store::open_in_memory().unwrap());
    let db: Arc<dyn store::TaskStore> = store.clone();
    let mut state = McpState::new(
        McpDeps {
            db: db.clone(),
            runner: Arc::new(MockProcessRunner::new(vec![])),
            embedding_service: EmbeddingService::new_test(),
            data_dir: std::env::temp_dir(),
            key_table: crate::keybindings::KeyTableLoad::defaults(&std::env::temp_dir()),
            home: std::path::PathBuf::from("/nonexistent-test-home"),
            usage_limit_snapshot: std::path::PathBuf::from(
                "/nonexistent-test-home/rate-limits.json",
            ),
            orchestrator_rules: std::path::PathBuf::from(
                "/nonexistent-test-home/orchestrator-context",
            ),
        },
        None,
    );
    state.dispatch_task_wait_cap = cap;
    (Arc::new(state), store, db)
}

/// The task's request, once the handler running beside this test has written
/// it. Yields to that handler until the row appears.
async fn request_written_for(
    db: &Arc<dyn store::TaskStore>,
    task: TaskId,
) -> crate::models::DispatchRequest {
    tokio::time::timeout(SIGNAL_TIMEOUT, async {
        loop {
            if let Some(row) = db.latest_dispatch_request_for_task(task).await.unwrap() {
                return row;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("task_dispatch must write a request")
}

fn dispatch_task_call(
    state: &Arc<McpState>,
    task: TaskId,
) -> tokio::task::JoinHandle<JsonRpcResponse> {
    let state = state.clone();
    tokio::spawn(async move {
        call(
            &state,
            "tools/call",
            Some(json!({
                "name": "task_dispatch",
                "arguments": { "task_id": task.0 }
            })),
        )
        .await
    })
}

async fn answer(handle: tokio::task::JoinHandle<JsonRpcResponse>) -> JsonRpcResponse {
    tokio::time::timeout(SIGNAL_TIMEOUT, handle)
        .await
        .expect("task_dispatch must answer once the row finishes")
        .unwrap()
}

/// `config.dispatch_task_wait_cap`.
#[test]
fn dispatch_task_waits_at_most_thirty_seconds() {
    assert_eq!(crate::mcp::DISPATCH_TASK_WAIT_CAP, Duration::from_secs(30));
}

/// The request names this board's host and origin `mcp`, with no mode (the
/// module derives it — here, research for a plan-less research task).
#[tokio::test]
async fn dispatch_task_requests_with_origin_mcp_and_lets_the_module_pick_the_mode() {
    let (state, db) = state_with_wait_cap(Duration::ZERO);
    let task = create_task_fixture(&state).await;
    db.patch_task(
        task,
        &store::TaskPatch::new().tag(Some(crate::models::TaskTag::Research)),
        &crate::models::ChangeActor::Operator,
    )
    .await
    .unwrap();

    let _ = call(
        &state,
        "tools/call",
        Some(json!({"name": "task_dispatch", "arguments": {"task_id": task.0}})),
    )
    .await;

    let row = db
        .latest_dispatch_request_for_task(task)
        .await
        .unwrap()
        .expect("task_dispatch writes a request");
    assert_eq!(row.origin, DispatchOrigin::Mcp);
    assert_eq!(row.mode, DispatchMode::Research);
    assert_eq!(row.host, crate::store::MEMORY_HOST_ID);
}

/// Dispatched: today's success shape — the worktree path and the tmux window.
#[tokio::test]
async fn dispatch_task_answers_with_the_worktree_once_the_row_is_dispatched() {
    let (state, db) = state_with_wait_cap(crate::mcp::DISPATCH_TASK_WAIT_CAP);
    let task = create_task_fixture(&state).await;

    let handle = dispatch_task_call(&state, task);
    let row = request_written_for(&db, task).await;
    assert!(db.claim_dispatch_request(row.id).await.unwrap());
    assert!(db
        .report_dispatch_provisioned(
            row.id,
            "/repo/.worktrees/1-test-task",
            &TmuxWindow::legacy_for_task(task),
            false,
        )
        .await
        .unwrap());
    let resp = answer(handle).await;

    let text = extract_response_text(&resp);
    assert!(
        text.contains(&format!("dispatched {}", task_ref_of(&state, task).await)),
        "{text}"
    );
    assert!(text.contains("/repo/.worktrees/1-test-task"), "{text}");
    assert!(text.contains(&format!("task-{}", task.0)), "{text}");
}

/// Failed: an error carrying the row's reason. The module already released
/// the claim, so the task is back in backlog; the call releases nothing.
#[tokio::test]
async fn dispatch_task_answers_with_the_rows_reason_when_it_fails() {
    let (state, db) = state_with_wait_cap(crate::mcp::DISPATCH_TASK_WAIT_CAP);
    let task = create_task_fixture(&state).await;

    let handle = dispatch_task_call(&state, task);
    let row = request_written_for(&db, task).await;
    assert!(db.claim_dispatch_request(row.id).await.unwrap());
    assert!(db
        .report_dispatch_failed(row.id, "deadline passed")
        .await
        .unwrap());
    let resp = answer(handle).await;

    // A tool failure is an `isError` result, not a protocol error.
    assert_error(&resp, "deadline passed");
    let after = state.task_svc.get_task(task).await.unwrap();
    assert_eq!(after.status, TaskStatus::Backlog);
}

/// Still open when the cap passes: NOT an error. The answer gives the request
/// id and its state and points at task_search; nothing is cancelled.
#[tokio::test]
async fn dispatch_task_answers_with_the_pending_request_when_the_wait_ends_first() {
    let (state, db) = state_with_wait_cap(Duration::ZERO);
    let task = create_task_fixture(&state).await;

    let resp = call(
        &state,
        "tools/call",
        Some(json!({"name": "task_dispatch", "arguments": {"task_id": task.0}})),
    )
    .await;

    assert!(
        resp.error.is_none(),
        "a pending request is not an error: {:?}",
        resp.error
    );
    let text = extract_response_text(&resp);
    let row = db
        .latest_dispatch_request_for_task(task)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        row.state,
        DispatchRequestState::Requested,
        "nothing was cancelled"
    );
    assert!(
        text.contains(&row.id.0.to_string()),
        "the request id: {text}"
    );
    assert!(text.contains("requested"), "its state: {text}");
    assert!(
        text.contains("task_search"),
        "where to learn how it ends: {text}"
    );
}

/// A refused request keeps today's "not in backlog" error, naming the status
/// the task holds now.
#[tokio::test]
async fn dispatch_task_reports_a_refused_request_as_not_in_backlog() {
    let (state, db) = state_with_wait_cap(Duration::ZERO);
    let task = create_task_fixture(&state).await;
    assert!(matches!(
        db.request_dispatch(
            task,
            DispatchOrigin::User,
            Some(DispatchMode::Dispatch),
            &crate::models::ChangeActor::Operator
        )
        .await
        .unwrap(),
        RequestDispatchAnswer::Requested(_)
    ));

    let resp = call(
        &state,
        "tools/call",
        Some(json!({"name": "task_dispatch", "arguments": {"task_id": task.0}})),
    )
    .await;

    assert_error(
        &resp,
        &format!(
            "{} is not in backlog (current: running)",
            task_ref_of(&state, task).await
        ),
    );
}

/// One machine: a task whose host names another machine is requested like
/// any other.
#[tokio::test]
async fn dispatch_task_requests_a_task_naming_another_machine() {
    let (state, db) = state_with_wait_cap(Duration::ZERO);
    let task = create_task_fixture(&state).await;
    db.patch_task(
        task,
        &store::TaskPatch::new()
            .worktree(Some("/elsewhere/.worktrees/1-test-task"))
            .host(Some("another-machine")),
        &crate::models::ChangeActor::Operator,
    )
    .await
    .unwrap();

    let resp = call(
        &state,
        "tools/call",
        Some(json!({"name": "task_dispatch", "arguments": {"task_id": task.0}})),
    )
    .await;

    assert!(!is_error(&resp), "{:?}", resp.result);
    assert!(db
        .latest_dispatch_request_for_task(task)
        .await
        .unwrap()
        .is_some());
}

// -- GetTaskViaMcp's [Dispatch request] line ------------------------------------

/// The task's most recent request: its id, its state and, when failed, its
/// reason — between the tmux window and the sort order, before Created.
#[tokio::test]
async fn get_task_shows_the_dispatch_request_line() {
    let (state, db) = state_with_wait_cap(Duration::ZERO);
    let task = create_task_fixture(&state).await;
    let RequestDispatchAnswer::Requested(id) = db
        .request_dispatch(
            task,
            DispatchOrigin::Mcp,
            None,
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap()
    else {
        panic!("the request must apply");
    };
    assert!(db.claim_dispatch_request(id).await.unwrap());
    assert!(db.report_dispatch_failed(id, "timed out").await.unwrap());

    let resp = call(
        &state,
        "tools/call",
        Some(json!({"name": "task_search", "arguments": {"task_id": task.0}})),
    )
    .await;
    let text = extract_response_text(&resp);

    let line = text
        .lines()
        .find(|l| l.starts_with("Dispatch request:"))
        .unwrap_or_else(|| panic!("no [Dispatch request] line in:\n{text}"));
    assert!(line.contains(&id.0.to_string()), "{line}");
    assert!(line.contains("failed"), "{line}");
    assert!(line.contains("timed out"), "{line}");
    let at = |prefix: &str| text.find(prefix).unwrap_or(usize::MAX);
    assert!(
        at("Base branch:") < at("Dispatch request:") && at("Dispatch request:") < at("Created:"),
        "ordered after the tmux window / base branch and before Created:\n{text}"
    );
}

/// An open request shows its state and no reason.
#[tokio::test]
async fn get_task_shows_an_open_request_without_a_reason() {
    let (state, db) = state_with_wait_cap(Duration::ZERO);
    let task = create_task_fixture(&state).await;
    db.request_dispatch(
        task,
        DispatchOrigin::Mcp,
        None,
        &crate::models::ChangeActor::Operator,
    )
    .await
    .unwrap();

    let resp = call(
        &state,
        "tools/call",
        Some(json!({"name": "task_search", "arguments": {"task_id": task.0}})),
    )
    .await;
    let text = extract_response_text(&resp);

    let line = text
        .lines()
        .find(|l| l.starts_with("Dispatch request:"))
        .unwrap_or_else(|| panic!("no [Dispatch request] line in:\n{text}"));
    assert!(line.contains("requested"), "{line}");
}

/// Omitted when the task has no request.
#[tokio::test]
async fn get_task_omits_the_line_when_there_is_no_request() {
    let (state, _db) = state_with_wait_cap(Duration::ZERO);
    let task = create_task_fixture(&state).await;

    let resp = call(
        &state,
        "tools/call",
        Some(json!({"name": "task_search", "arguments": {"task_id": task.0}})),
    )
    .await;

    assert!(!extract_response_text(&resp).contains("Dispatch request"));
}

// -- ToolsWaitForCompleteRows: reads after the entry check ------------------------------------

/// The task_dispatch handler run directly, as the call runs once the entry
/// check has passed.
async fn dispatch_task_past_the_gate(state: &Arc<McpState>, task: TaskId) -> JsonRpcResponse {
    super::super::super::tasks::handle_dispatch_task(
        state,
        Some(json!(1)),
        &CallerIdentity::Session,
        json!({ "task_id": task.0 }),
    )
    .await
}

/// A drop noticed during the wait: the rows the wait reads are not complete
/// when the cap passes, so the answer names the request and no state.
#[tokio::test]
async fn dispatch_task_names_no_state_when_the_rows_are_incomplete_at_the_cap() {
    let (state, store, db) = state_and_store(Duration::ZERO);
    let task = create_task_fixture(&state).await;
    store.notice_the_drop();

    let resp = dispatch_task_past_the_gate(&state, task).await;

    assert!(resp.error.is_none(), "not an error: {:?}", resp.error);
    let text = extract_response_text(&resp);
    let row = db
        .latest_dispatch_request_for_task(task)
        .await
        .unwrap()
        .expect("the request was written");
    assert!(
        text.contains(&format!("#{}", row.id.0)),
        "the request: {text}"
    );
    assert!(text.contains("not connected"), "{text}");
    assert!(text.contains("task_search"), "{text}");
    assert!(
        !text.contains("still requested"),
        "no state from incomplete rows: {text}"
    );
}

/// A reconnect during the wait: the rows are emptied, the host's reports land
/// meanwhile, and the reseed wakes the wait, which answers with the row.
#[tokio::test]
async fn dispatch_task_waits_through_a_reconnect_and_answers_with_the_row() {
    let (state, store, db) = state_and_store(crate::mcp::DISPATCH_TASK_WAIT_CAP);
    let task = create_task_fixture(&state).await;

    let handle = dispatch_task_call(&state, task);
    let row = request_written_for(&db, task).await;
    let held = store.lose_the_connection();
    assert!(db.claim_dispatch_request(row.id).await.unwrap());
    assert!(db
        .report_dispatch_provisioned(
            row.id,
            "/repo/.worktrees/1-t",
            &TmuxWindow::legacy_for_task(task),
            false
        )
        .await
        .unwrap());
    store.finish_the_reseed(&held);

    let text = extract_response_text(&answer(handle).await);
    assert!(text.contains("/repo/.worktrees/1-t"), "{text}");
}

/// The rows dropped after the entry check and before the write: the task
/// read that follows is not complete, so the answer is "not connected", never
/// "not found", and nothing is written.
#[tokio::test]
async fn dispatch_task_on_rows_dropped_past_the_gate_says_not_connected() {
    let (state, store, db) = state_and_store(Duration::ZERO);
    let task = create_task_fixture(&state).await;
    store.lose_the_connection();

    let resp = dispatch_task_past_the_gate(&state, task).await;

    let text = error_message(&resp);
    assert!(text.contains("not connected"), "{text}");
    assert!(!text.contains("not found"), "{text}");
    store.finish_the_reseed(&[]);
    assert!(db
        .latest_dispatch_request_for_task(task)
        .await
        .unwrap()
        .is_none());
}

/// A task in an epic this board hides.
async fn hidden_task(state: &Arc<McpState>) -> TaskId {
    let epic = state
        .db_write()
        .create_epic("Epic", "", None)
        .await
        .unwrap()
        .id;
    let task = state
        .db_write()
        .create_task(
            CreateTaskRequest {
                epic_id: Some(epic),
                ..CreateTaskRequest::fixture("Hidden Task", "/repo")
            },
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
    state
        .db
        .set_setting_string(crate::models::HIDDEN_EPICS_KEY, &format!("[{}]", epic.0))
        .await
        .unwrap();
    task
}

/// DispatchTaskViaMcp, "Starting hidden work warns": whether the task is
/// hidden is read at entry, so a reconnect during the wait, whose reseed has
/// not delivered the hide setting again, does not drop the line.
#[tokio::test]
async fn dispatch_task_warns_of_hidden_work_read_at_entry_through_a_reconnect() {
    let (state, store, db) = state_and_store(crate::mcp::DISPATCH_TASK_WAIT_CAP);
    let task = hidden_task(&state).await;

    let handle = dispatch_task_call(&state, task);
    let row = request_written_for(&db, task).await;
    let held = store.lose_the_connection();
    assert!(db.claim_dispatch_request(row.id).await.unwrap());
    assert!(db
        .report_dispatch_provisioned(
            row.id,
            "/repo/.worktrees/1-t",
            &TmuxWindow::legacy_for_task(task),
            false
        )
        .await
        .unwrap());
    store.finish_the_reseed(&held);
    assert!(
        super::super::super::hidden::HiddenHere::load(&state)
            .await
            .start_warning(&state.task_svc.get_task(task).await.unwrap(), "t")
            .is_empty(),
        "the reseed has not delivered the hide setting again"
    );

    let text = extract_response_text(&answer(handle).await);
    assert!(text.contains("/repo/.worktrees/1-t"), "{text}");
    assert!(
        text.contains("which the operator hid on this board"),
        "{text}"
    );
}

/// The task ref in an answer names the task as complete rows show it now,
/// and as it was read at entry when they cannot.
#[tokio::test]
async fn the_answers_task_ref_is_the_entry_one_when_the_rows_cannot_show_it() {
    let (state, store, _db) = state_and_store(Duration::ZERO);
    let task = create_task_fixture(&state).await;
    let now = state.task_svc.get_task(task).await.unwrap().reference();
    let ref_of = |state: Arc<McpState>| async move {
        super::super::super::tasks::complete_rows::current_task_ref(
            &state,
            task,
            "the entry ref".into(),
        )
        .await
    };

    assert_eq!(ref_of(state.clone()).await, now);
    store.lose_the_connection();
    assert_eq!(ref_of(state.clone()).await, "the entry ref");
}

/// A refused request whose task the board cannot read again from complete
/// rows is refused with the module's reason, never a status from those rows.
#[tokio::test]
async fn dispatch_task_refused_on_incomplete_rows_gives_the_modules_reason() {
    let (state, store, _db) = state_and_store(Duration::ZERO);
    let task = state
        .db_write()
        .create_task(
            CreateTaskRequest {
                status: TaskStatus::Running,
                ..CreateTaskRequest::fixture("Running Task", "/repo")
            },
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
    store.notice_the_drop();

    let resp = dispatch_task_past_the_gate(&state, task).await;

    let text = error_message(&resp);
    assert!(text.contains("cannot be dispatched"), "{text}");
    assert!(!text.contains("(current:"), "{text}");
}
