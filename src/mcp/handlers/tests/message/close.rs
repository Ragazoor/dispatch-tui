//! AgentReadsWaitingMessagesBeforeClosing
use super::*;

async fn close_call(
    state: &Arc<McpState>,
    id: TaskId,
    action: &str,
    token: Option<&str>,
) -> JsonRpcResponse {
    let mut args = json!({"task_id": id, "action": action});
    let tool = if let Some(token) = token {
        args["token"] = json!(token);
        "session_exit"
    } else {
        "session_wrap-up"
    };
    call_as(
        state,
        "tools/call",
        Some(json!({"name": tool, "arguments": args})),
        CallerIdentity::Task(id),
    )
    .await
}

fn runner(home: &tempfile::TempDir) -> Arc<MockProcessRunner> {
    Arc::new(
        MockProcessRunner::new(vec![MockProcessRunner::ok(), MockProcessRunner::ok()])
            .with_codex_home(home.path()),
    )
}

// obligation: rule-failure.WrapUpViaMcp.6
// obligation: rule-success.WrapUpViaMcp
// obligation: rule-success.WrapUpWaitsForMessages
#[tokio::test]
async fn wrap_up_reads_the_queue_even_without_a_board_watch() {
    let codex_home = tempfile::tempdir().unwrap();
    let (state, _home) = state_at_home(runner(&codex_home));
    let (id, _) = codex_agent(&state).await;
    let to = address(&state, id).await;
    // As after a board restart, only Codex knows what is waiting.
    let socket = crate::codex_server::socket(&state.home, to.parse().unwrap());
    let server = serve(
        &socket,
        Turn::Running,
        &[
            "[message from orchestrator kim; answer with message_send to abc] private",
            "[message from a session] hello",
            "operator prompt mentioning [message from someone] in the middle",
        ],
    );
    let before = state.db.current_agent(id).await;
    let why = refused(&close_call(&state, id, "done", None).await);
    for expected in [
        "2 messages",
        "orchestrator kim",
        "a session",
        "end your turn now",
        "act on",
        "session_wrap-up",
    ] {
        assert!(why.to_lowercase().contains(expected), "{why}");
    }
    assert!(!why.contains("private"), "{why}");
    assert!(state.db.session_requests().await.is_empty());
    assert_eq!(state.db.current_agent(id).await, before);
    assert_eq!(
        state.db.get_task(id).await.unwrap().unwrap().status,
        TaskStatus::Running
    );
    {
        let mut server = server.lock().unwrap();
        assert_eq!(server.queue.len(), 3);
        server.start_oldest();
        server.start_oldest();
    }
    let text = extract_response_text(&close_call(&state, id, "done", None).await);
    let token = token_in_response(&text);
    let exit = close_call(&state, id, "done", Some(&token)).await;
    assert_eq!(extract_response_text(&exit), "Session closed.");
    assert_eq!(server.lock().unwrap().queue.len(), 1);
}

// obligation: rule-failure.ExitSessionViaMcp.3
// obligation: rule-success.ExitSessionViaMcp
#[tokio::test]
async fn a_message_during_rebase_defers_only_exit_until_the_message_starts() {
    let codex_home = tempfile::tempdir().unwrap();
    let (state, _home) = state_at_home(runner(&codex_home));
    let (id, worktree) = codex_agent(&state).await;
    let to = address(&state, id).await;
    bind(&state, &to, "thread");
    rollout(codex_home.path(), "now", "thread", &worktree);
    let server = codex_server(&state, &to, Turn::Running);
    let mut changes = state.db.session_request_changes();
    let host = async {
        changes.changed().await.unwrap();
        let row = state.db.session_requests().await.pop().unwrap();
        assert!(state
            .db_write()
            .claim_session_request(row.id)
            .await
            .unwrap());
        let reply = send(&state, CallerIdentity::Session, &to, "check this").await;
        assert!(extract_response_text(&reply).starts_with("Waiting for"));
        assert!(state
            .db_write()
            .report_session_request_done(row.id)
            .await
            .unwrap());
    };
    let (wrap, ()) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        tokio::join!(close_call(&state, id, "rebase", None), host)
    })
    .await
    .unwrap();
    let token = token_in_response(&extract_response_text(&wrap));
    let before = state.db.current_agent(id).await;
    let why = refused(&close_call(&state, id, "rebase", Some(&token)).await);
    for expected in [
        "1 message",
        "a session",
        "landed",
        "session_exit",
        "same token",
    ] {
        assert!(why.contains(expected), "{why}");
    }
    assert_eq!(state.db.session_requests().await.len(), 1);
    assert_eq!(state.db.current_agent(id).await, before);
    assert_eq!(
        state.db.get_task(id).await.unwrap().unwrap().status,
        TaskStatus::Running
    );
    {
        let mut server = server.lock().unwrap();
        server.start_oldest();
        assert_eq!(server.started, ["[message from a session] check this"]);
    }
    let exit = close_call(&state, id, "rebase", Some(&token)).await;
    assert_eq!(extract_response_text(&exit), "Session closed.");
    assert_eq!(state.db.session_requests().await.len(), 2);
    let task = state.db.get_task(id).await.unwrap().unwrap();
    assert_eq!(task.status, TaskStatus::Done);
    assert!(task.tmux_window.is_none());
    let late = send(&state, CallerIdentity::Session, &to, "too late").await;
    assert!(refused(&late).contains("inactive"));
}

// obligation: rule-failure.WrapUpViaMcp.6
#[tokio::test]
async fn an_unreadable_queue_refuses_without_a_request_and_can_be_retried() {
    let codex_home = tempfile::tempdir().unwrap();
    let (state, _home) = state_at_home(runner(&codex_home));
    let (id, _) = codex_agent(&state).await;
    let to = address(&state, id).await;
    let server = codex_server(&state, &to, Turn::Running);
    server.lock().unwrap().hang_up_on = Some("thread/queue/list");
    let why = refused(&close_call(&state, id, "done", None).await);
    for expected in ["queue", "retry", "operator", "board"] {
        assert!(why.to_lowercase().contains(expected), "{why}");
    }
    assert!(state.db.session_requests().await.is_empty());
    server.lock().unwrap().hang_up_on = None;
    let wrap = close_call(&state, id, "done", None).await;
    assert!(!is_error(&wrap), "{wrap:?}");
}

// obligation: rule-failure.ExitSessionViaMcp.3
// obligation: rule-failure.SendAgentMessageViaMcp.3
#[tokio::test]
async fn racing_exit_and_send_cannot_both_succeed() {
    let codex_home = tempfile::tempdir().unwrap();
    let (state, _home) = state_at_home(runner(&codex_home));
    let (id, worktree) = codex_agent(&state).await;
    let to = address(&state, id).await;
    bind(&state, &to, "thread");
    rollout(codex_home.path(), "now", "thread", &worktree);
    let server = codex_server(&state, &to, Turn::Running);
    let text = extract_response_text(&close_call(&state, id, "done", None).await);
    let token = token_in_response(&text);
    let (exit, message) = tokio::join!(
        biased;
        close_call(&state, id, "done", Some(&token)),
        send(&state, CallerIdentity::Session, &to, "late")
    );
    if is_error(&message) {
        assert!(refused(&message).contains("inactive"));
        assert_eq!(extract_response_text(&exit), "Session closed.");
        assert!(server.lock().unwrap().queue.is_empty());
    } else {
        assert!(extract_response_text(&message).starts_with("Waiting for"));
        assert!(refused(&exit).contains("1 message"));
        assert!(state.db.current_agent(id).await.unwrap().is_live());
    }
}
