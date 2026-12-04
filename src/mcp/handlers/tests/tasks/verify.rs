use super::*;

#[tokio::test]
async fn set_verify_command_stores_and_returns_confirmation() {
    let state = test_state().await;
    state.db_write().save_repo_path("/my/repo").await.unwrap();

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "verify-command_set",
            "arguments": { "repo_path": "/my/repo", "command": "make test" }
        })),
    )
    .await;

    let text = extract_response_text(&resp);
    assert!(
        text.contains("make test"),
        "response should echo the command; got: {text}"
    );

    let stored = state.db.get_verify_command("/my/repo").await.unwrap();
    assert_eq!(stored, Some("make test".to_string()));
}

#[tokio::test]
async fn set_verify_command_rejects_multiline_command() {
    let state = test_state().await;

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "verify-command_set",
            "arguments": { "repo_path": "/my/repo", "command": "cargo test\ncargo clippy" }
        })),
    )
    .await;

    assert_error(&resp, "single line");
}

/// SetVerifyCommandViaMcp: an omitted or blank command clears the stored one,
/// and the reply says "cleared", not "set".
#[tokio::test]
async fn set_verify_command_clears_when_command_omitted_or_blank() {
    for args in [
        json!({ "repo_path": "/my/repo" }),
        json!({ "repo_path": "/my/repo", "command": "   " }),
    ] {
        let state = test_state().await;
        state.db_write().save_repo_path("/my/repo").await.unwrap();
        state
            .db
            .set_verify_command("/my/repo", Some("old-cmd"))
            .await
            .unwrap();

        let resp = call(
            &state,
            "tools/call",
            Some(json!({ "name": "verify-command_set", "arguments": args })),
        )
        .await;

        let text = extract_response_text(&resp);
        assert!(text.contains("cleared"), "{args}: got {text}");
        assert_eq!(
            state.db.get_verify_command("/my/repo").await.unwrap(),
            None,
            "{args}"
        );
    }
}

/// `mcp-task-tools.allium: SetDefaultWrapUpModeViaMcp` — sets the repository's
/// default, and the reply says it applies to new tasks only.
#[tokio::test]
async fn default_wrap_up_mode_set_stores_the_mode_and_says_new_tasks_only() {
    let state = test_state().await;
    state.db_write().save_repo_path("/my/repo").await.unwrap();

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "default-wrap-up-mode_set",
            "arguments": { "repo_path": "/my/repo", "mode": "rebase" }
        })),
    )
    .await;

    let text = extract_response_text(&resp);
    assert!(text.contains("rebase"), "got: {text}");
    assert!(text.contains("new tasks"), "got: {text}");
    assert_eq!(
        state
            .db
            .list_repo_wrap_up_defaults()
            .await
            .get("/my/repo")
            .copied(),
        Some(crate::models::WrapUpMode::Rebase)
    );
}

/// An omitted or null mode clears the default, and the reply says "cleared".
#[tokio::test]
async fn default_wrap_up_mode_set_clears_when_mode_omitted_or_null() {
    for args in [
        json!({ "repo_path": "/my/repo" }),
        json!({ "repo_path": "/my/repo", "mode": null }),
    ] {
        let state = test_state().await;
        state.db_write().save_repo_path("/my/repo").await.unwrap();
        state
            .db
            .set_default_wrap_up_mode("/my/repo", Some(crate::models::WrapUpMode::Pr))
            .await
            .unwrap();

        let resp = call(
            &state,
            "tools/call",
            Some(json!({ "name": "default-wrap-up-mode_set", "arguments": args })),
        )
        .await;

        let text = extract_response_text(&resp);
        assert!(text.contains("cleared"), "{args}: got {text}");
        assert_eq!(
            state
                .db
                .list_repo_wrap_up_defaults()
                .await
                .get("/my/repo")
                .copied(),
            None
        );
    }
}

/// A mode outside `core/WrapUpMode` is refused before the store is called.
#[tokio::test]
async fn default_wrap_up_mode_set_refuses_an_unknown_mode() {
    let state = test_state().await;
    state.db_write().save_repo_path("/my/repo").await.unwrap();
    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "default-wrap-up-mode_set",
            "arguments": { "repo_path": "/my/repo", "mode": "merge" }
        })),
    )
    .await;
    assert_error(&resp, "merge");
}

/// A path this host has not saved is refused with the store's reason.
#[tokio::test]
async fn default_wrap_up_mode_set_refuses_an_unsaved_path() {
    let state = test_state().await;
    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "default-wrap-up-mode_set",
            "arguments": { "repo_path": "/nowhere", "mode": "rebase" }
        })),
    )
    .await;
    assert_error(&resp, "no repo path");
}

/// `tasks.allium: NewTaskTakesItsRepositoryWrapUpDefault` through the tools:
/// a task_create with no wrap_up_mode shows the default on task_search.
#[tokio::test]
async fn task_create_without_a_mode_takes_the_repository_default() {
    let state = test_state().await;
    state.db_write().save_repo_path("/my/repo").await.unwrap();
    state
        .db
        .set_default_wrap_up_mode("/my/repo", Some(crate::models::WrapUpMode::Rebase))
        .await
        .unwrap();
    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "task_create",
            "arguments": { "title": "t", "repo_path": "/my/repo", "epic_id": null }
        })),
    )
    .await;
    assert!(resp.error.is_none(), "{:?}", resp.error);
    let tasks = state.db.list_all().await;
    let task = tasks.iter().find(|t| t.title == "t").expect("created");
    assert_eq!(task.wrap_up_mode, Some(crate::models::WrapUpMode::Rebase));
}
