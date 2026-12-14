use super::*;

// --- SystemCommand -----------------------------------------------------

#[tokio::test]
async fn dispatch_system_send_notification_shells_out_to_notify_send() {
    let mut h = harness(MockProcessRunner::new(vec![MockProcessRunner::ok()])).await;

    h.dispatch(Command::System(SystemCommand::SendNotification {
        title: "Task #1: Fix bug".into(),
        body: "Ready for review".into(),
        urgent: true,
    }))
    .await;

    let call = h.await_call("notify-send").await;
    assert!(call.contains("Task #1: Fix bug"), "got: {call}");
    assert!(call.contains("Ready for review"), "got: {call}");
    assert!(
        call.contains("critical"),
        "an urgent notification must carry the critical urgency: {call}"
    );
    assert_eq!(
        h.mock.recorded_timeouts(),
        [Some(crate::runtime::settings::NOTIFY_TIMEOUT)]
    );
}

#[tokio::test]
async fn dispatch_system_open_in_browser_shells_out_to_xdg_open() {
    let mut h = harness(MockProcessRunner::new(vec![MockProcessRunner::ok()])).await;

    h.dispatch(Command::System(SystemCommand::OpenInBrowser {
        url: "https://github.com/org/repo/pull/1".into(),
    }))
    .await;

    let call = h.await_call("xdg-open").await;
    assert!(
        call.contains("https://github.com/org/repo/pull/1"),
        "got: {call}"
    );
    assert_eq!(
        h.mock.recorded_timeouts(),
        [Some(crate::runtime::settings::OPEN_IN_BROWSER_WAIT)]
    );
    // Never run_with_timeout, whose deadline would kill the browser.
    assert_eq!(h.mock.recorded_launches(), ["xdg-open"]);
}

// --- PrCommand ---------------------------------------------------------

#[tokio::test]
async fn dispatch_pr_check_status_reports_the_state_gh_returned() {
    let mut h = harness(MockProcessRunner::new(vec![
        MockProcessRunner::ok_with_stdout(b"OPEN\nAPPROVED\n"),
    ]))
    .await;

    h.dispatch(Command::Pr(PrCommand::CheckStatus {
        id: TaskId(1),
        url: "https://github.com/org/repo/pull/42".into(),
    }))
    .await;

    match h.next_msg().await {
        Message::Pr(crate::tui::messages::PrMessage::ReviewState(id)) => {
            assert_eq!(id, TaskId(1));
        }
        other => panic!("expected a PR review state, got {other:?}"),
    }
}

/// A task dispatched since the store stopped writing a host reaches the board
/// with none, and a PR in review on it is still polled: the tick sends it
/// through `CheckStatus`, which runs `gh` (`pr-workflow.allium: PollPrStatus`).
#[tokio::test]
async fn a_newly_dispatched_pr_task_with_no_host_is_polled() {
    use crate::store::{DispatchRequestStore, RequestDispatchAnswer};
    let mut h = harness(MockProcessRunner::new(vec![
        MockProcessRunner::ok_with_stdout(b"OPEN\nAPPROVED\n"),
    ]))
    .await;
    let task =
        h.db.create_task(
            crate::store::CreateTaskRequest::fixture("T", "/repo"),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
    let RequestDispatchAnswer::Requested(request) =
        h.db.request_dispatch(
            task,
            crate::models::DispatchOrigin::User,
            Some(crate::models::DispatchMode::Dispatch),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap()
    else {
        panic!("the request was refused");
    };
    assert!(h.db.claim_dispatch_request(request).await.unwrap());
    assert!(h
        .db
        .report_dispatch_provisioned(
            request,
            "/repo/.worktrees/1-t",
            &crate::models::TmuxWindow::legacy_for_task(task),
            false,
        )
        .await
        .unwrap());
    let pr = crate::models::TaskUrl::new(
        "https://github.com/org/repo/pull/42",
        crate::models::UrlType::Pr,
    );
    h.db.patch_task(
        task,
        &crate::models::TaskPatch::new()
            .status(crate::models::TaskStatus::Review)
            .url(Some(&pr)),
        &crate::models::ChangeActor::Operator,
    )
    .await
    .unwrap();
    let tasks = h.db.list_all().await;
    assert_eq!(
        tasks.iter().find(|t| t.id == task).unwrap().host,
        None,
        "a dispatch writes no host"
    );

    let mut app = App::new(tasks);
    let poll = app
        .update(Message::System(crate::tui::messages::SystemMessage::Tick))
        .into_iter()
        .find(|c| matches!(c, Command::Pr(_)))
        .expect("the tick polls the PR");
    assert!(
        matches!(poll, Command::Pr(PrCommand::CheckStatus { id, .. }) if id == task),
        "got {poll:?}"
    );
    h.dispatch(poll).await;

    match h.next_msg().await {
        Message::Pr(crate::tui::messages::PrMessage::ReviewState(id)) => assert_eq!(id, task),
        other => panic!("expected a PR review state, got {other:?}"),
    }
}

// --- FeedCommand -------------------------------------------------------

#[tokio::test]
async fn dispatch_feed_trigger_epic_runs_the_epics_own_feed_command() {
    let mut h = quiet_harness().await;
    let epic =
        h.db.create_epic("Security Vulnerabilities", "", None)
            .await
            .unwrap();
    set_feed_command(
            &h.db,
            epic.id,
            r#"echo '[{"external_id":"vuln:1","title":"CVE-1","description":"d","status":"backlog","tag":"fix"}]'"#,
        )
        .await;

    h.dispatch(Command::Feed(FeedCommand::TriggerEpic {
        epic_id: epic.id,
        epic_title: "Security Vulnerabilities".into(),
    }))
    .await;

    let msg = h.next_msg().await;
    assert_feed_failed_because_not_applicable(&msg);
    assert!(
        matches!(
            msg,
            Message::Feed(crate::tui::messages::FeedMessage::Refreshed { count: 1, .. })
        ),
        "expected one synced item, got: {msg:?}"
    );
    assert_eq!(
        h.db.list_tasks_for_epic(epic.id).await.len(),
        1,
        "the cycle must have upserted the emitted item"
    );
}

/// A feed cycle that failed for a *configuration* reason never reached the
/// command, so it proves nothing about the wire. Kept as its own assertion
/// rather than folded into the match so the failure names the cause.
fn assert_feed_failed_because_not_applicable(msg: &Message) {
    if let Message::Feed(crate::tui::messages::FeedMessage::Failed { error, .. }) = msg {
        panic!("the feed cycle failed before it ran the command: {error}");
    }
}

#[tokio::test]
async fn dispatch_learning_archive_stale_sweeps_through_the_learning_service() {
    let mut h = quiet_harness().await;
    let svc = Arc::new(CountingSweep {
        calls: std::sync::atomic::AtomicUsize::new(0),
    });
    h.rt.learning_svc = svc.clone();

    h.dispatch(Command::Learning(
        crate::tui::commands::LearningCommand::ArchiveStale,
    ))
    .await;

    assert_eq!(
        svc.calls.load(Ordering::Relaxed),
        1,
        "the arm must reach the injected learning seam exactly once"
    );
}

// --- UsageCommand ------------------------------------------------------

/// Await the fire-and-forget usage write by re-reading until it lands.
///
/// `Usage::Record` spawns its write and keeps no handle, sends no message
/// and has no test hook, so the row appearing is the only observable there
/// is. Each iteration awaits a real DB round-trip — which yields to the
/// runtime rather than spinning — and the whole loop is bounded by
/// `TEST_TIMEOUT` structurally, never by the wall clock (docs/conventions.md,
/// "No `tokio::time::sleep` in tests").
async fn await_usage_row(rt: &TuiRuntime, action: &str) -> crate::models::UsageSummary {
    tokio::time::timeout(TEST_TIMEOUT, async {
        loop {
            let rows = rt
                .database
                .query_usage(&store::UsageQuery::default())
                .await
                .unwrap();
            if let Some(row) = rows.into_iter().find(|r| r.action == action) {
                return row;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the spawned usage write must land well within the timeout")
}

#[tokio::test]
async fn dispatch_usage_record_writes_the_event_in_the_background() {
    let mut h = quiet_harness().await;

    h.dispatch(Command::Usage(crate::tui::commands::UsageCommand::Record(
        crate::models::UsageEvent {
            category: crate::models::UsageCategory::Keybinding,
            action: "move_task_right".into(),
            detail: Some("l".into()),
            actor: crate::models::UsageActor::Human,
        },
    )))
    .await;

    let row = await_usage_row(&h.rt, "move_task_right").await;
    assert_eq!(row.detail.as_deref(), Some("l"));
    assert_eq!(row.count, 1);
}

// --- BudgetCommand -----------------------------------------------------

#[tokio::test]
async fn dispatch_budget_refresh_reports_a_corrupt_snapshot_naming_the_file() {
    let mut h = quiet_harness().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rate-limits.json");
    std::fs::write(&path, "{not json").unwrap();
    h.rt.budget_snapshot_path = path.clone();

    h.dispatch(Command::Budget(
        crate::tui::commands::BudgetCommand::Refresh,
    ))
    .await;

    match h.next_msg().await {
        Message::Budget(crate::tui::messages::BudgetMessage::Updated(Err(error), _)) => {
            assert!(error.contains(&path.display().to_string()), "{error}");
        }
        other => panic!("expected an unreadable snapshot, got {other:?}"),
    }
}

#[tokio::test]
async fn dispatch_budget_refresh_reads_the_snapshot_file_off_the_event_loop() {
    let mut h = quiet_harness().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rate-limits.json");
    std::fs::write(
        &path,
        r#"{"five_hour":{"used_percentage":42.5,"resets_at":1000},"captured_at":900}"#,
    )
    .unwrap();
    h.rt.budget_snapshot_path = path;

    h.dispatch(Command::Budget(
        crate::tui::commands::BudgetCommand::Refresh,
    ))
    .await;

    match h.next_msg().await {
        Message::Budget(crate::tui::messages::BudgetMessage::Updated(Ok(Some(snapshot)), _)) => {
            assert_eq!(snapshot.captured_at, 900);
            assert_eq!(
                snapshot.five_hour.map(|w| w.used_percentage),
                Some(42.5),
                "the parsed window must be the one on disk"
            );
        }
        other => panic!("expected a parsed budget snapshot, got {other:?}"),
    }
}

// --- KeepAwakeCommand ---------------------------------------------------

/// ReleaseKeepAwake: the release command drops the runtime's hold, and
/// dropping it ends the helper. A fake helper stands in for the real one so
/// the test never holds the machine awake.
#[tokio::test]
async fn dispatch_keep_awake_release_drops_the_hold_and_ends_the_helper() {
    let mut h = quiet_harness().await;
    let fake = crate::keep_awake::HoldCommand {
        program: "sh".into(),
        args: vec!["-c".into(), "echo ready; exec cat".into()],
    };
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let hold = crate::keep_awake::start(&fake, move |e| {
        let _ = tx.send(e);
    });
    assert_eq!(rx.recv().await, Some(crate::keep_awake::HoldEvent::Granted));
    *h.rt.keep_awake.lock().unwrap() = Some(hold);

    h.dispatch(Command::KeepAwake(
        crate::tui::commands::KeepAwakeCommand::Release,
    ))
    .await;

    assert!(h.rt.keep_awake.lock().unwrap().is_none());
    assert!(
        matches!(
            rx.recv().await,
            Some(crate::keep_awake::HoldEvent::Ended(_))
        ),
        "dropping the hold must end the helper"
    );
}

#[tokio::test]
async fn codex_budget_refresh_renders_both_accounts_from_local_files() {
    let mut h = quiet_harness().await;
    let home = tempfile::tempdir().unwrap();
    h.rt.runner = Arc::new(MockProcessRunner::new(vec![]).with_codex_home(home.path()));
    h.rt.budget_snapshot_path = home.path().join("claude.json");
    std::fs::write(
        &h.rt.budget_snapshot_path,
        r#"{"five_hour":{"used_percentage":42,"resets_at":1000},"captured_at":900}"#,
    )
    .unwrap();
    let dir = home.path().join("sessions/2026/12");
    std::fs::create_dir_all(&dir).unwrap();
    let event = r#"{"timestamp":"2026-01-01T10:00:00Z","type":"event_msg","payload":{"type":"token_count","rate_limits":{"limit_id":"codex","primary":{"window_minutes":10080,"used_percent":9,"resets_at":123},"secondary":{"window_minutes":300,"used_percent":55,"resets_at":456}}}}"#;
    std::fs::write(dir.join("rollout-a.jsonl"), format!("{event}\n{{")).unwrap();
    std::fs::write(
        dir.join("rollout-b.jsonl"),
        event.replace("10:00", "09:00").replace("55", "77"),
    )
    .unwrap();
    let text = budget_row(&mut h).await;
    for badge in ["Claude 5h 42%", "Codex 5h 55%", "7d 9%"] {
        assert!(text.contains(badge), "missing {badge}: {}", text);
    }
}

async fn budget_row(h: &mut Harness) -> String {
    h.dispatch(Command::Budget(
        crate::tui::commands::BudgetCommand::Refresh,
    ))
    .await;
    let msg = h.next_msg().await;
    h.app.update(msg);
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 24)).unwrap();
    term.draw(|frame| crate::tui::ui::render(frame, &mut h.app))
        .unwrap();
    term.backend()
        .buffer()
        .content
        .iter()
        .take(200)
        .map(|c| c.symbol())
        .collect()
}

#[tokio::test]
async fn codex_budget_distinguishes_absent_unreported_and_unreadable() {
    let mut h = quiet_harness().await;
    let home = tempfile::tempdir().unwrap();
    h.rt.runner = Arc::new(MockProcessRunner::new(vec![]).with_codex_home(home.path()));
    assert!(!budget_row(&mut h).await.contains("Codex"));
    let dir = home.path().join("sessions");
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("rollout-test.jsonl");
    std::fs::write(&file, "{}\n").unwrap();
    assert!(budget_row(&mut h).await.contains("Codex —"));
    std::fs::write(file, "bad data\n").unwrap();
    assert!(budget_row(&mut h).await.contains("Codex !"));
}
