use super::*;
use crate::models::test_tmux_window;
use std::cell::Cell;

#[tokio::test]
async fn watch_editor_returns_saved_when_window_gone_and_read_ok() {
    let iterations = Cell::new(0);
    let outcome = watch_editor(
        || {
            let n = iterations.get();
            iterations.set(n + 1);
            n < 3
        },
        || {},
        || Ok("hello".to_string()),
    );
    assert!(matches!(outcome, EditorOutcome::Saved(s) if s == "hello"));
    // Ran 3 alive-checks (returning true) + 1 more that returned false.
    assert_eq!(iterations.get(), 4);
}

#[tokio::test]
async fn watch_editor_returns_cancelled_when_read_fails() {
    let outcome = watch_editor(
        || false,
        || {},
        || Err(io::Error::new(io::ErrorKind::NotFound, "missing")),
    );
    assert!(matches!(outcome, EditorOutcome::Cancelled));
}

#[tokio::test]
async fn watch_editor_stops_polling_once_window_gone() {
    let iterations = Cell::new(0);
    let sleep_calls = Cell::new(0);
    watch_editor(
        || {
            iterations.set(iterations.get() + 1);
            false
        },
        || sleep_calls.set(sleep_calls.get() + 1),
        || Ok(String::new()),
    );
    // Single check, no sleeps.
    assert_eq!(iterations.get(), 1);
    assert_eq!(sleep_calls.get(), 0);
}

// --- window_alive_with_bounded_retry ---

#[test]
fn window_alive_with_bounded_retry_true_when_present() {
    use crate::process::MockProcessRunner;
    let mock = MockProcessRunner::new(vec![MockProcessRunner::ok_with_stdout(b"task-42\n")]);
    let mut failures = 0;
    assert!(window_alive_with_bounded_retry(
        &test_tmux_window("task-42"),
        &mock,
        &mut failures
    ));
    assert_eq!(failures, 0);
}

#[test]
fn window_alive_with_bounded_retry_false_when_absent() {
    use crate::process::MockProcessRunner;
    let mock = MockProcessRunner::new(vec![MockProcessRunner::ok_with_stdout(b"other\n")]);
    let mut failures = 0;
    assert!(!window_alive_with_bounded_retry(
        &test_tmux_window("task-42"),
        &mock,
        &mut failures
    ));
    assert_eq!(failures, 0);
}

#[test]
fn window_alive_with_bounded_retry_true_on_transient_failure() {
    use crate::process::MockProcessRunner;
    let mock = MockProcessRunner::new(vec![Err(anyhow::anyhow!("tmux: command not found"))]);
    let mut failures = 0;
    assert!(
        window_alive_with_bounded_retry(&test_tmux_window("task-42"), &mock, &mut failures),
        "a single query failure should not be treated as the window closing"
    );
    assert_eq!(failures, 1);
}

#[test]
fn window_alive_with_bounded_retry_gives_up_after_max_consecutive_failures() {
    use crate::process::MockProcessRunner;
    let mock = MockProcessRunner::new(
        (0..MAX_CONSECUTIVE_QUERY_FAILURES)
            .map(|_| Err(anyhow::anyhow!("tmux: command not found")))
            .collect(),
    );
    let mut failures = 0;
    for _ in 0..MAX_CONSECUTIVE_QUERY_FAILURES - 1 {
        assert!(window_alive_with_bounded_retry(
            &test_tmux_window("task-42"),
            &mock,
            &mut failures
        ));
    }
    assert!(
        !window_alive_with_bounded_retry(&test_tmux_window("task-42"), &mock, &mut failures),
        "a permanently broken tmux must eventually be treated as closed, \
             or watch_editor's loop would hang forever"
    );
}

#[test]
fn window_alive_with_bounded_retry_resets_count_after_success() {
    use crate::process::MockProcessRunner;
    let mock = MockProcessRunner::new(vec![
        Err(anyhow::anyhow!("tmux: command not found")),
        MockProcessRunner::ok_with_stdout(b"task-42\n"),
    ]);
    let mut failures = 0;
    assert!(window_alive_with_bounded_retry(
        &test_tmux_window("task-42"),
        &mock,
        &mut failures
    ));
    assert_eq!(failures, 1);
    assert!(window_alive_with_bounded_retry(
        &test_tmux_window("task-42"),
        &mock,
        &mut failures
    ));
    assert_eq!(failures, 0, "a successful query should reset the counter");
}

#[tokio::test]
async fn editor_session_drop_removes_tempfile() {
    use tempfile::NamedTempFile;

    let tmp = NamedTempFile::new().unwrap();
    let path = tmp.path().to_path_buf();
    // Consume the NamedTempFile without deleting so only EditorSession
    // owns the file.
    let (_file, persisted) = tmp.keep().unwrap();
    assert_eq!(persisted, path);
    assert!(path.exists());

    let session = EditorSession {
        window_name: test_tmux_window("test-window"),
        temp_path: Some(path.clone()),
        cleanup_runner: None,
    };
    drop(session);
    assert!(!path.exists(), "tempfile should be removed on drop");
}

#[tokio::test]
async fn editor_session_drop_kills_tmux_window_when_runner_set() {
    use crate::process::MockProcessRunner;

    let mock = Arc::new(
        MockProcessRunner::new(vec![MockProcessRunner::ok()]).with_windows(&["edit-window"]),
    );
    let session = EditorSession {
        window_name: test_tmux_window("edit-window"),
        temp_path: None,
        cleanup_runner: Some(mock.clone()),
    };
    drop(session);
    let calls = mock.recorded_calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, "tmux");
    // Targeted by the window's resolved pane ID — see `tmux::window_target`.
    assert_eq!(
        calls[0].1,
        vec!["kill-window", "-t", mock.pane_id_of("edit-window").as_str()]
    );
}

#[test]
fn emit_pop_out_error_surfaces_error_popup() {
    let mut app = App::new(vec![]);
    emit_pop_out_error(&mut app, "boom".to_string());
    let msg = app.error_popup().unwrap_or_default();
    assert!(
        msg.contains("boom"),
        "expected 'boom' in error popup, got {msg:?}"
    );
}

#[tokio::test]
async fn saved_text_extracts_from_saved() {
    assert_eq!(
        saved_text(EditorOutcome::Saved("x".into())),
        Some("x".into())
    );
}

#[tokio::test]
async fn saved_text_returns_none_for_cancelled() {
    assert_eq!(saved_text(EditorOutcome::Cancelled), None);
}

#[tokio::test]
async fn editor_already_open_msg_is_stable() {
    // Pinned so a future rename is a deliberate act, not an accident.
    assert_eq!(
        EDITOR_ALREADY_OPEN_MSG,
        "Editor already open — close it first"
    );
}

// --- TuiRuntime-level tests -------------------------------------------
//
// The watcher task inside exec_pop_out_editor is async (spawn_blocking);
// these tests cover the synchronous parts: the guard and the
// finalize-result dispatch. The watcher itself is covered by the pure
// watch_editor tests above.

use crate::models::TaskStatus;
use crate::process::MockProcessRunner;
use crate::store::{CreateTaskRequest, RepoConfigRead, Store, TaskRead};
use crate::tui::{App, EditKind};
use tokio::sync::mpsc::unbounded_channel;

/// Build a `TuiRuntime` for these editor tests.
///
/// One fixture rather than a literal per test: every `TuiRuntime` field
/// addition would otherwise be a nine-site edit, and one of those fields —
/// `feed_sync_guard` — has to be the `FeedRunner`'s own registry or the two
/// feed surfaces silently stop serialising against each other. Wiring that
/// correctly once beats warning about it nine times.
fn editor_runtime(
    db: Arc<Store>,
    runner: Arc<dyn ProcessRunner>,
    msg_tx: tokio::sync::mpsc::UnboundedSender<crate::tui::Message>,
) -> TuiRuntime {
    editor_runtime_on_host(db, runner, msg_tx, "test-host")
}

/// [`editor_runtime`], with this board's host id overridable — needed by
/// tests that drive `core/PollOwner`-dependent behaviour (`epics.allium:
/// EditEpic`'s take-over prompt). The in-memory store claims as `test-host`,
/// so a runtime on any other host sees that claim as a foreign owner.
pub(super) fn editor_runtime_on_host(
    db: Arc<Store>,
    runner: Arc<dyn ProcessRunner>,
    msg_tx: tokio::sync::mpsc::UnboundedSender<crate::tui::Message>,
    host_id: &str,
) -> TuiRuntime {
    let board_reads: Arc<dyn crate::store::BoardReads> = db.clone();
    let db: Arc<dyn crate::store::TaskStore> = db;
    let (feed_tx, _) = unbounded_channel();
    let feed_board_reads = board_reads.clone();
    let feed_runner = crate::feed::FeedRunner::new(
        db.clone(),
        feed_tx,
        runner.clone(),
        feed_board_reads,
        "test-host".into(),
    );
    let feed_sync_guard = feed_runner.sync_guard();
    TuiRuntime {
        task_svc: Arc::new(crate::service::TaskService::new(
            db.clone(),
            runner.clone(),
            Some("/nonexistent-test-home".to_string()),
        )),
        epic_svc: Arc::new(crate::service::EpicService::new(db.clone())),
        work_package_svc: Arc::new(crate::service::WorkPackageService::new(db.clone())),
        people_svc: Arc::new(crate::service::PeopleService::new(db.clone())),
        feed_runner: Some(feed_runner),
        orchestrator_host: None,
        orchestrator_opener: Default::default(),
        // Never started by these fixtures — see the field's doc comment.
        feed_sync_guard,
        feed_invalidate_tx: None,
        learning_svc: Arc::new(crate::service::MockLearningService),
        feed_db: db.clone(),
        board_reads,
        host_id: host_id.to_string(),
        database: db,
        msg_tx,
        runner,
        editor_session: Arc::new(Mutex::new(None)),
        kept_edit: Mutex::new(None),
        keep_awake: Mutex::new(None),
        last_change_count: Arc::new(std::sync::atomic::AtomicI64::new(-1)),
        budget_snapshot_path: std::path::PathBuf::from("/nonexistent-test-path/rate-limits.json"),
        claude_json_path: std::path::PathBuf::from("/nonexistent-test-path/.claude.json"),
        home: std::path::PathBuf::from("/nonexistent-test-home"),
        split_restores: std::sync::Mutex::new(Vec::new()),
        self_pane: None,
        background_tasks: std::sync::Mutex::new(Vec::new()),
        dispatch_observer: Arc::new(Mutex::new(crate::dispatch::DispatchRequestObserver::new(
            host_id,
        ))),
        session_observer: Arc::new(Mutex::new(crate::dispatch::SessionRequestObserver::new(
            host_id,
        ))),
    }
}

async fn runtime_with_runner(runner: Arc<dyn ProcessRunner>) -> (TuiRuntime, App) {
    let db = Arc::new(Store::open_in_memory().unwrap());
    let (tx, _rx) = unbounded_channel();
    let rt = editor_runtime(db, runner.clone(), tx);
    let app = App::new(vec![]);
    (rt, app)
}

#[tokio::test]
async fn exec_pop_out_editor_is_noop_when_session_occupied() {
    let mock = Arc::new(MockProcessRunner::new(vec![]));
    let (rt, mut app) = runtime_with_runner(mock.clone()).await;

    // Pre-populate the session slot.
    *rt.editor_session.lock().unwrap() = Some(EditorSession {
        window_name: test_tmux_window("already-open"),
        temp_path: None,
        cleanup_runner: None,
    });

    assert!(rt
        .exec_pop_out_editor(&mut app, EditKind::Description { is_epic: false })
        .is_none());

    // No tmux calls should have been issued.
    assert_eq!(mock.recorded_calls().len(), 0);
    // A status message should surface the "already open" notice.
    let msg = app.status_message().unwrap_or_default();
    assert!(
        msg.contains("Editor already open"),
        "expected 'Editor already open' in status, got {msg:?}"
    );
}

/// The pop-out editor and the agent-tree editor pane resolve one setting,
/// so they must resolve it the same way: `crate::editor::editor_from_env`.
/// Asserted as argv *elements* — a multi-word `$EDITOR` ("vim -p") passed
/// as a single string would be looked up as a binary of that name and fail
/// to launch, which is the bug this pins.
///
/// Written against whatever the ambient environment resolves to rather than
/// a fixed editor name: `std::env::set_var` is `unsafe` and races the other
/// harness threads, so the environment is read here, never written.
#[tokio::test]
async fn exec_pop_out_editor_launches_the_resolved_editor_argv() {
    let mock = Arc::new(
        MockProcessRunner::new(vec![
            MockProcessRunner::ok(), // tmux list-windows (duplicate-name check)
            MockProcessRunner::ok(), // new-window
            MockProcessRunner::ok(), // select-window (focus the editor)
            MockProcessRunner::ok(), // watcher: list-windows -> none, so it exits
            MockProcessRunner::ok(), // select-window (focus back to the TUI)
        ])
        // Window-name lookups are answered out of band, so the session's
        // best-effort kill-window on drop cannot exhaust the queue above.
        .with_windows(&[]),
    );
    let (rt, mut app) = runtime_with_runner(mock.clone()).await;

    rt.exec_pop_out_editor(&mut app, EditKind::Description { is_epic: false })
        .unwrap()
        .await
        .unwrap();

    // calls[0] is `new_window_running`'s duplicate-name `list-windows`
    // query; calls[1] is the create. Both issue on the blocking task, which the
    // handle awaits.
    let calls = mock.recorded_calls();
    assert_eq!(calls[1].0, "tmux");
    let args = &calls[1].1;
    assert_eq!(args[0], "new-window");
    let sep = args
        .iter()
        .position(|a| a == "--")
        .unwrap_or_else(|| panic!("no exec separator in {args:?}"));
    let expected = crate::editor::editor_from_env();
    assert_eq!(
        args[sep + 1..args.len() - 1],
        expected[..],
        "the editor must reach tmux as the resolved argv; got {args:?}"
    );
    assert!(
        args[args.len() - 1].ends_with(".md"),
        "the tempfile must be the final argv element; got {args:?}"
    );
}

/// Focus returns to the board by its own pane id, never by the server-wide
/// window name `TUI` (ambiguous with two boards).
#[tokio::test]
async fn exec_pop_out_editor_restores_focus_by_the_boards_own_pane() {
    let mock = Arc::new(
        MockProcessRunner::new(vec![
            MockProcessRunner::ok(), // list-windows (duplicate check)
            MockProcessRunner::ok(), // new-window
            MockProcessRunner::ok(), // select-window (focus the editor)
            MockProcessRunner::ok(), // watcher: list-windows -> none, so it exits
            MockProcessRunner::ok(), // select-window (focus back)
        ])
        .with_windows(&[]),
    );
    let (mut rt, mut app) = runtime_with_runner(mock.clone()).await;
    rt.self_pane = Some(crate::models::test_pane_id("%7"));

    rt.exec_pop_out_editor(&mut app, EditKind::Description { is_epic: false })
        .unwrap()
        .await
        .unwrap();

    let calls = mock.recorded_calls();
    let last = calls.last().unwrap();
    assert_eq!(last.1, vec!["select-window", "-t", "%7"], "{calls:?}");
}

/// The create now runs on the blocking task, so its failure reaches the board
/// as a message and must still release the one-editor-at-a-time slot.
#[tokio::test]
async fn exec_pop_out_editor_reports_a_failed_create_and_frees_the_slot() {
    let mock = Arc::new(
        MockProcessRunner::new(vec![
            MockProcessRunner::ok(), // list-windows (duplicate check)
            MockProcessRunner::fail("create window failed"), // new-window
        ])
        .with_windows(&[]),
    );
    let db = Arc::new(Store::open_in_memory().unwrap());
    let (tx, mut rx) = unbounded_channel();
    let rt = editor_runtime(db, mock, tx);
    let mut app = App::new(vec![]);

    rt.exec_pop_out_editor(&mut app, EditKind::Description { is_epic: false })
        .unwrap()
        .await
        .unwrap();

    match rx.try_recv() {
        Ok(crate::tui::Message::System(crate::tui::messages::SystemMessage::Error(m))) => {
            assert!(m.contains("Failed to open editor window"), "got {m}");
        }
        other => panic!("expected an error message, got {other:?}"),
    }
    assert!(rt.editor_session.lock().unwrap().is_none());
}

/// A create that fails (a duplicate-name refusal, say) never made a window, so
/// freeing the slot must not issue a kill-window against that name: it could
/// belong to a window that was already there.
#[tokio::test]
async fn a_failed_create_does_not_kill_a_window_by_that_name() {
    let mock = Arc::new(
        MockProcessRunner::new(vec![
            MockProcessRunner::ok(),                     // list-windows (duplicate check)
            MockProcessRunner::fail("duplicate window"), // new-window
        ])
        .with_queued_window_lookup(),
    );
    let db = Arc::new(Store::open_in_memory().unwrap());
    let (tx, _rx) = unbounded_channel();
    let rt = editor_runtime(db, mock.clone(), tx);
    let mut app = App::new(vec![]);

    rt.exec_pop_out_editor(&mut app, EditKind::Description { is_epic: false })
        .unwrap()
        .await
        .expect("the blocking task must not panic on a stray cleanup call");

    assert!(rt.editor_session.lock().unwrap().is_none());
    let calls = mock.recorded_calls();
    assert!(
        calls
            .iter()
            .all(|(_, args)| !args.iter().any(|a| a == "kill-window")),
        "no kill-window after a failed create, got: {calls:?}"
    );
    assert_eq!(
        calls.len(),
        2,
        "only the check and the create, got: {calls:?}"
    );
}

async fn seed_task(db: &dyn crate::store::TaskStore) -> models::Task {
    let id = db
        .create_task(
            CreateTaskRequest {
                description: "Original desc",
                plan: Some("docs/plan.md"),
                ..CreateTaskRequest::fixture("Original title", "/orig/repo")
            },
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
    db.get_task(id).await.unwrap().unwrap()
}

#[tokio::test]
async fn finalize_task_edit_persists_changes() {
    let runner: Arc<dyn ProcessRunner> = Arc::new(MockProcessRunner::new(vec![]));
    let db = Arc::new(Store::open_in_memory().unwrap());
    let task = seed_task(&*db).await;

    let (tx, _rx) = unbounded_channel();
    let rt = editor_runtime(db.clone(), runner.clone(), tx);
    let mut app = App::new(vec![task.clone()]);

    let edited_text = "--- TITLE ---\nNew title\n\
            --- DESCRIPTION ---\nNew description\n\
            --- REPO_PATH ---\n/new/repo\n\
            --- STATUS ---\nrunning\n\
            --- PLAN ---\n\n\
            --- TAG ---\nbug\n\
            --- BASE_BRANCH ---\n\n";

    rt.exec_finalize_editor_result(
        &mut app,
        EditKind::TaskEdit(Box::new(task.clone())),
        EditorOutcome::Saved(edited_text.into()),
    )
    .await;

    // The DB row should reflect the edits.
    let updated = db.get_task(task.id).await.unwrap().unwrap();
    assert_eq!(updated.title, "New title");
    assert_eq!(updated.description, "New description");
    assert_eq!(updated.repo_path, "/new/repo");
    assert_eq!(updated.status, TaskStatus::Running);
    // Empty BASE_BRANCH → preserved prior value at the runtime layer
    // (service treats None as "don't touch" rather than "clear").
    assert_eq!(updated.base_branch, "main");
}

#[tokio::test]
async fn finalize_task_edit_persists_url() {
    use crate::models::{TaskUrl, UrlType};
    let runner: Arc<dyn ProcessRunner> = Arc::new(MockProcessRunner::new(vec![]));
    let db = Arc::new(Store::open_in_memory().unwrap());
    let task = seed_task(&*db).await; // Backlog → no was_pr_finalisation path
    assert!(task.url.is_none());

    let (tx, _rx) = unbounded_channel();
    let rt = editor_runtime(db.clone(), runner.clone(), tx);
    let mut app = App::new(vec![task.clone()]);

    let edited_text = "--- TITLE ---\n\n\
            --- URL ---\nhttps://github.com/o/r/pull/9\n\
            --- URL_TYPE ---\npr\n";

    rt.exec_finalize_editor_result(
        &mut app,
        EditKind::TaskEdit(Box::new(task.clone())),
        EditorOutcome::Saved(edited_text.into()),
    )
    .await;

    let updated = db.get_task(task.id).await.unwrap().unwrap();
    assert_eq!(
        updated.url,
        Some(TaskUrl::new("https://github.com/o/r/pull/9", UrlType::Pr))
    );
    // In-memory snapshot updated too.
    assert_eq!(app.tasks()[0].url, updated.url);
}

#[tokio::test]
async fn finalize_task_edit_clears_url_when_section_emptied() {
    use crate::models::{TaskUrl, UrlType};
    use crate::service::{UpdateTaskParams, UrlUpdate};
    let runner: Arc<dyn ProcessRunner> = Arc::new(MockProcessRunner::new(vec![]));
    let db = Arc::new(Store::open_in_memory().unwrap());
    let task = seed_task(&*db).await;

    let (tx, _rx) = unbounded_channel();
    let rt = editor_runtime(db.clone(), runner.clone(), tx);
    // Pre-set a url on the task.
    rt.task_svc
        .update_task(
            UpdateTaskParams::for_task(task.id).url(UrlUpdate::Set(TaskUrl::new(
                "https://github.com/o/r/pull/1",
                UrlType::Pr,
            ))),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
    let task = db.get_task(task.id).await.unwrap().unwrap();
    assert!(task.url.is_some());
    let mut app = App::new(vec![task.clone()]);

    // URL section present but empty → clear.
    let edited_text = "--- TITLE ---\n\n--- URL ---\n\n--- URL_TYPE ---\n\n";
    rt.exec_finalize_editor_result(
        &mut app,
        EditKind::TaskEdit(Box::new(task.clone())),
        EditorOutcome::Saved(edited_text.into()),
    )
    .await;

    let updated = db.get_task(task.id).await.unwrap().unwrap();
    assert_eq!(updated.url, None);
    assert_eq!(app.tasks()[0].url, None);
}

#[tokio::test]
async fn finalize_task_edit_clears_plan_when_section_emptied() {
    // Regression: blanking the PLAN section must clear plan_path in the
    // DB, not just the in-memory snapshot. The editor expresses "clear"
    // via FieldUpdate::Clear, which must reach the DB patch.
    let runner: Arc<dyn ProcessRunner> = Arc::new(MockProcessRunner::new(vec![]));
    let db = Arc::new(Store::open_in_memory().unwrap());
    let task = seed_task(&*db).await; // seeded with plan docs/plan.md
    assert!(task.plan_path.is_some(), "precondition: task has a plan");

    let (tx, _rx) = unbounded_channel();
    let rt = editor_runtime(db.clone(), runner.clone(), tx);
    let mut app = App::new(vec![task.clone()]);

    // PLAN section present but empty → clear.
    let edited_text = "--- TITLE ---\n\n--- PLAN ---\n\n";
    rt.exec_finalize_editor_result(
        &mut app,
        EditKind::TaskEdit(Box::new(task.clone())),
        EditorOutcome::Saved(edited_text.into()),
    )
    .await;

    let updated = db.get_task(task.id).await.unwrap().unwrap();
    assert_eq!(updated.plan_path, None, "DB plan_path should be cleared");
    assert_eq!(app.tasks()[0].plan_path, None);
}

#[tokio::test]
async fn finalize_task_edit_clears_tag_when_section_emptied() {
    // Regression: blanking the TAG section must clear the tag in the DB,
    // not just the in-memory snapshot.
    use crate::models::TaskTag;
    let runner: Arc<dyn ProcessRunner> = Arc::new(MockProcessRunner::new(vec![]));
    let db = Arc::new(Store::open_in_memory().unwrap());
    let task = seed_task(&*db).await;

    let (tx, _rx) = unbounded_channel();
    let rt = editor_runtime(db.clone(), runner.clone(), tx);
    // Pre-set a tag on the task.
    rt.task_svc
        .update_task(
            UpdateTaskParams::for_task(task.id).tag(Some(Some(TaskTag::Bug))),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
    let task = db.get_task(task.id).await.unwrap().unwrap();
    assert_eq!(task.tag, Some(TaskTag::Bug), "precondition: task has a tag");
    let mut app = App::new(vec![task.clone()]);

    // TAG section present but empty → clear.
    let edited_text = "--- TITLE ---\n\n--- TAG ---\n\n";
    rt.exec_finalize_editor_result(
        &mut app,
        EditKind::TaskEdit(Box::new(task.clone())),
        EditorOutcome::Saved(edited_text.into()),
    )
    .await;

    let updated = db.get_task(task.id).await.unwrap().unwrap();
    assert_eq!(updated.tag, None, "DB tag should be cleared");
    assert_eq!(app.tasks()[0].tag, None);
}

#[tokio::test]
async fn finalize_task_edit_persists_new_repo_path_to_known_list() {
    // Edits that change repo_path must also add the new path to the
    // saved repo_paths list, so sibling feed items (e.g. other
    // Dependabot PRs in the same repo) can be auto-resolved.
    let runner: Arc<dyn ProcessRunner> = Arc::new(MockProcessRunner::new(vec![]));
    let db = Arc::new(Store::open_in_memory().unwrap());
    let task = seed_task(&*db).await;
    // Precondition: known repo_paths does not contain the new path.
    assert!(
        !db.list_repo_paths().await.iter().any(|p| p == "/new/repo"),
        "precondition: /new/repo should not be in known list yet"
    );

    let (tx, _rx) = unbounded_channel();
    let rt = editor_runtime(db.clone(), runner.clone(), tx);
    let mut app = App::new(vec![task.clone()]);

    let edited_text = "--- TITLE ---\n\n\
            --- DESCRIPTION ---\n\n\
            --- REPO_PATH ---\n/new/repo\n\
            --- STATUS ---\n\n\
            --- PLAN ---\n\n\
            --- TAG ---\n\n\
            --- BASE_BRANCH ---\n\n";

    rt.exec_finalize_editor_result(
        &mut app,
        EditKind::TaskEdit(Box::new(task.clone())),
        EditorOutcome::Saved(edited_text.into()),
    )
    .await;

    let paths = db.list_repo_paths().await;
    assert!(
        paths.iter().any(|p| p == "/new/repo"),
        "expected /new/repo in known repo_paths, got {paths:?}"
    );
}

#[tokio::test]
async fn finalize_task_edit_unchanged_repo_path_does_not_save() {
    // When repo_path is unchanged (empty section preserves the prior
    // value), we must not re-save it. Avoids spurious writes when
    // editing unrelated fields.
    let runner: Arc<dyn ProcessRunner> = Arc::new(MockProcessRunner::new(vec![]));
    let db = Arc::new(Store::open_in_memory().unwrap());
    let task = seed_task(&*db).await;

    let (tx, _rx) = unbounded_channel();
    let rt = editor_runtime(db.clone(), runner.clone(), tx);
    let mut app = App::new(vec![task.clone()]);

    // Title change only — REPO_PATH section is empty so the editor
    // applier preserves the prior /orig/repo value.
    let edited_text = "--- TITLE ---\nNew title\n\
            --- DESCRIPTION ---\n\n\
            --- REPO_PATH ---\n\n\
            --- STATUS ---\n\n\
            --- PLAN ---\n\n\
            --- TAG ---\n\n\
            --- BASE_BRANCH ---\n\n";

    rt.exec_finalize_editor_result(
        &mut app,
        EditKind::TaskEdit(Box::new(task.clone())),
        EditorOutcome::Saved(edited_text.into()),
    )
    .await;

    // /orig/repo was never in the known list, and a no-op edit must
    // not add it.
    let paths = db.list_repo_paths().await;
    assert!(
        !paths.iter().any(|p| p == "/orig/repo"),
        "unchanged repo_path must not be added to known list, got {paths:?}"
    );
}

#[tokio::test]
async fn finalize_task_edit_keeps_a_status_change_made_while_the_editor_was_open() {
    // W3: the snapshot is taken at open. A description-only save must not put
    // the status back to the snapshot's value.
    let runner: Arc<dyn ProcessRunner> = Arc::new(MockProcessRunner::new(vec![]));
    let db = Arc::new(Store::open_in_memory().unwrap());
    let snapshot = seed_task(&*db).await;
    let text =
        crate::editor::format_editor_content(&snapshot).replace("Original desc", "Edited desc");

    let (tx, _rx) = unbounded_channel();
    let rt = editor_runtime(db.clone(), runner.clone(), tx);
    rt.task_svc
        .update_task(
            UpdateTaskParams::for_task(snapshot.id)
                .status(TaskStatus::Review)
                .model(Some(crate::models::TaskModel::Opus)),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
    let mut app = App::new(vec![snapshot.clone()]);

    rt.exec_finalize_editor_result(
        &mut app,
        EditKind::TaskEdit(Box::new(snapshot.clone())),
        EditorOutcome::Saved(text),
    )
    .await;

    let updated = db.get_task(snapshot.id).await.unwrap().unwrap();
    assert_eq!(updated.description, "Edited desc");
    assert_eq!(updated.status, TaskStatus::Review, "status was reverted");
    assert_eq!(
        updated.model,
        Some(crate::models::TaskModel::Opus),
        "model was reverted"
    );
}

#[tokio::test]
async fn finalize_task_edit_does_not_show_a_refused_edit() {
    // W4: when the write fails, the board must not show the edit and the
    // repo path must not be saved.
    let runner: Arc<dyn ProcessRunner> = Arc::new(MockProcessRunner::new(vec![]));
    let db = Arc::new(Store::open_in_memory().unwrap());
    let task = seed_task(&*db).await;

    let (tx, _rx) = unbounded_channel();
    let rt = editor_runtime(db.clone(), runner.clone(), tx);
    rt.task_svc
        .update_task(
            UpdateTaskParams::for_task(task.id).status(TaskStatus::Done),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
    rt.task_svc.delete_task(task.id).await.unwrap();
    let mut app = App::new(vec![task.clone()]);

    let text = crate::editor::format_editor_content(&task)
        .replace("Original title", "Refused title")
        .replace("/orig/repo", "/refused/repo");
    rt.exec_finalize_editor_result(
        &mut app,
        EditKind::TaskEdit(Box::new(task.clone())),
        EditorOutcome::Saved(text),
    )
    .await;

    assert_eq!(app.tasks()[0].title, "Original title");
    assert!(!db
        .list_repo_paths()
        .await
        .contains(&"/refused/repo".to_string()));
}

#[tokio::test]
async fn finalize_task_edit_cancelled_does_not_change_db() {
    let runner: Arc<dyn ProcessRunner> = Arc::new(MockProcessRunner::new(vec![]));
    let db = Arc::new(Store::open_in_memory().unwrap());
    let task = seed_task(&*db).await;

    let (tx, _rx) = unbounded_channel();
    let rt = editor_runtime(db.clone(), runner.clone(), tx);
    let mut app = App::new(vec![task.clone()]);

    rt.exec_finalize_editor_result(
        &mut app,
        EditKind::TaskEdit(Box::new(task.clone())),
        EditorOutcome::Cancelled,
    )
    .await;

    let still = db.get_task(task.id).await.unwrap().unwrap();
    assert_eq!(still.title, task.title);
    assert_eq!(still.description, task.description);
}

#[tokio::test]
async fn finalize_description_kind_is_noop() {
    // Description edits are finalized inside App::update (not here).
    // If a FinalizeEditorResult with Description leaks through, it
    // should not crash or produce commands.
    let runner: Arc<dyn ProcessRunner> = Arc::new(MockProcessRunner::new(vec![]));
    let (rt, mut app) = runtime_with_runner(runner).await;
    let cmds = rt
        .exec_finalize_editor_result(
            &mut app,
            EditKind::Description { is_epic: false },
            EditorOutcome::Saved("ignored".into()),
        )
        .await;
    assert!(cmds.is_empty());
}

#[tokio::test]
async fn finalize_task_edit_keeps_newer_board_data_it_did_not_send() {
    // An accepted save changes only the sent fields on the board's current
    // row: a status that arrived while the editor was open stays on the card.
    let runner: Arc<dyn ProcessRunner> = Arc::new(MockProcessRunner::new(vec![]));
    let db = Arc::new(Store::open_in_memory().unwrap());
    let snapshot = seed_task(&*db).await;
    let text =
        crate::editor::format_editor_content(&snapshot).replace("Original desc", "Edited desc");

    let (tx, _rx) = unbounded_channel();
    let rt = editor_runtime(db.clone(), runner.clone(), tx);
    rt.task_svc
        .update_task(
            UpdateTaskParams::for_task(snapshot.id).status(TaskStatus::Review),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
    let mut current = snapshot.clone();
    current.status = TaskStatus::Review;
    let mut app = App::new(vec![current]);

    rt.exec_finalize_editor_result(
        &mut app,
        EditKind::TaskEdit(Box::new(snapshot.clone())),
        EditorOutcome::Saved(text),
    )
    .await;

    assert_eq!(app.tasks()[0].description, "Edited desc");
    assert_eq!(
        app.tasks()[0].status,
        TaskStatus::Review,
        "status was reverted"
    );
}

// --- A save with a parse error is refused whole (tasks.allium:
// EditorParseErrorsRefuseTheSave) ---

fn task_text_with(task: &models::Task, section: &str, value: &str) -> String {
    let text = crate::editor::format_editor_content(task).replace("Original title", "Retitled");
    task_text_with_on(&text, section, value)
}

async fn refusing_runtime() -> (Arc<Store>, TuiRuntime, models::Task, App) {
    let runner: Arc<dyn ProcessRunner> = Arc::new(MockProcessRunner::new(vec![]));
    let db = Arc::new(Store::open_in_memory().unwrap());
    let task = seed_task(&*db).await;
    let (tx, _rx) = unbounded_channel();
    let rt = editor_runtime(db.clone(), runner, tx);
    let app = App::new(vec![task.clone()]);
    (db, rt, task, app)
}

#[tokio::test]
async fn a_task_save_with_any_parse_error_writes_nothing() {
    let cases = [
        ("STATUS", "sideways"),
        ("TAG", "bgu"),
        ("WRAP_UP_MODE", "eventually"),
        ("MODEL", "opuss"),
        ("PHOENIX", "ture"),
    ];
    for (section, value) in cases {
        let (db, rt, task, mut app) = refusing_runtime().await;
        let text = task_text_with(&task, section, value);
        rt.exec_finalize_editor_result(
            &mut app,
            EditKind::TaskEdit(Box::new(task.clone())),
            EditorOutcome::Saved(text),
        )
        .await;

        let after = db.get_task(task.id).await.unwrap().unwrap();
        assert_eq!(
            after.title, "Original title",
            "{section}: the save was applied"
        );
        assert_eq!(
            app.tasks()[0].title,
            "Original title",
            "{section}: the board shows it"
        );
        let shown = app.error_popup().unwrap_or_default().to_string();
        assert!(
            shown.contains("not saved") && shown.contains(section),
            "{section}: the refusal names the section, got {shown:?}"
        );
    }
}

#[tokio::test]
async fn a_task_save_with_an_unparseable_url_type_writes_nothing() {
    let (db, rt, task, mut app) = refusing_runtime().await;
    let text = task_text_with(&task, "URL", "https://github.com/o/r/pull/1");
    let text = task_text_with_on(&text, "URL_TYPE", "nope");
    rt.exec_finalize_editor_result(
        &mut app,
        EditKind::TaskEdit(Box::new(task.clone())),
        EditorOutcome::Saved(text),
    )
    .await;

    let after = db.get_task(task.id).await.unwrap().unwrap();
    assert_eq!(after.title, "Original title");
    assert_eq!(after.url, None);
}

/// `text` with `section`'s value replaced by `value`.
pub(super) fn task_text_with_on(text: &str, section: &str, value: &str) -> String {
    let header = format!("--- {section} ---\n");
    let start = text.find(&header).expect("section present") + header.len();
    let end = text[start..].find("--- ").map_or(text.len(), |i| start + i);
    format!("{}{value}\n{}", &text[..start], &text[end..])
}

#[tokio::test]
async fn a_refused_task_save_keeps_its_text_for_the_next_open() {
    let (_db, rt, task, mut app) = refusing_runtime().await;
    let text = task_text_with(&task, "TAG", "bgu");
    rt.exec_finalize_editor_result(
        &mut app,
        EditKind::TaskEdit(Box::new(task.clone())),
        EditorOutcome::Saved(text.clone()),
    )
    .await;

    let (_, _, content) = rt.editor_opening(EditKind::TaskEdit(Box::new(task.clone())));
    assert_eq!(content, text);
}

#[tokio::test]
async fn a_task_save_without_parse_errors_keeps_no_text() {
    let (_db, rt, task, mut app) = refusing_runtime().await;
    let text = task_text_with(&task, "TAG", "bug");
    rt.exec_finalize_editor_result(
        &mut app,
        EditKind::TaskEdit(Box::new(task.clone())),
        EditorOutcome::Saved(text),
    )
    .await;

    let (_, _, content) = rt.editor_opening(EditKind::TaskEdit(Box::new(task.clone())));
    assert_eq!(content, crate::editor::format_editor_content(&task));
}

#[tokio::test]
async fn kept_text_opens_only_for_its_own_task() {
    let (db, rt, task, mut app) = refusing_runtime().await;
    let other = seed_task(&*db).await;
    rt.exec_finalize_editor_result(
        &mut app,
        EditKind::TaskEdit(Box::new(task.clone())),
        EditorOutcome::Saved(task_text_with(&task, "TAG", "bgu")),
    )
    .await;

    let (_, _, content) = rt.editor_opening(EditKind::TaskEdit(Box::new(other.clone())));
    assert_eq!(content, crate::editor::format_editor_content(&other));
}

/// The reopened editor diffs against the snapshot the refused one opened
/// with, so a status an agent moved meanwhile, which the text leaves alone,
/// is not reverted.
#[tokio::test]
async fn a_reopened_save_compares_with_the_first_snapshot() {
    let (db, rt, task, mut app) = refusing_runtime().await;
    let refused = task_text_with(&task, "TAG", "bgu");
    rt.exec_finalize_editor_result(
        &mut app,
        EditKind::TaskEdit(Box::new(task.clone())),
        EditorOutcome::Saved(refused.clone()),
    )
    .await;
    rt.task_svc
        .update_task(
            UpdateTaskParams::for_task(task.id).status(TaskStatus::Review),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
    let fresh = db.get_task(task.id).await.unwrap().unwrap();

    let (kind, _, content) = rt.editor_opening(EditKind::TaskEdit(Box::new(fresh)));
    let fixed = task_text_with_on(&content, "TAG", "bug");
    rt.exec_finalize_editor_result(&mut app, kind, EditorOutcome::Saved(fixed))
        .await;

    let after = db.get_task(task.id).await.unwrap().unwrap();
    assert_eq!(after.title, "Retitled");
    assert_eq!(after.tag, Some(models::TaskTag::Bug));
    assert_eq!(after.status, TaskStatus::Review, "status was reverted");
}

/// Closing the reopened editor untouched gives the kept text up.
#[tokio::test]
async fn an_untouched_reopened_save_drops_the_kept_text() {
    let (db, rt, task, mut app) = refusing_runtime().await;
    let refused = task_text_with(&task, "TAG", "bgu");
    rt.exec_finalize_editor_result(
        &mut app,
        EditKind::TaskEdit(Box::new(task.clone())),
        EditorOutcome::Saved(refused.clone()),
    )
    .await;

    let (kind, _, content) = rt.editor_opening(EditKind::TaskEdit(Box::new(task.clone())));
    rt.exec_finalize_editor_result(&mut app, kind, EditorOutcome::Saved(content))
        .await;

    assert_eq!(
        db.get_task(task.id).await.unwrap().unwrap().title,
        "Original title"
    );
    let (_, _, content) = rt.editor_opening(EditKind::TaskEdit(Box::new(task.clone())));
    assert_eq!(content, crate::editor::format_editor_content(&task));
}

/// A save the store refuses keeps its text too, so a title the operator
/// typed is not lost (tasks.allium: EditorParseErrorsRefuseTheSave).
#[tokio::test]
async fn a_task_save_the_store_refuses_keeps_its_text() {
    let (_db, rt, task, mut app) = refusing_runtime().await;
    rt.task_svc
        .update_task(
            UpdateTaskParams::for_task(task.id).status(TaskStatus::Done),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
    rt.task_svc.delete_task(task.id).await.unwrap();
    let text = task_text_with(&task, "TAG", "bug");
    rt.exec_finalize_editor_result(
        &mut app,
        EditKind::TaskEdit(Box::new(task.clone())),
        EditorOutcome::Saved(text.clone()),
    )
    .await;

    assert!(app.error_popup().is_some(), "the refusal is reported");
    let (_, _, content) = rt.editor_opening(EditKind::TaskEdit(Box::new(task.clone())));
    assert_eq!(content, text);
}
