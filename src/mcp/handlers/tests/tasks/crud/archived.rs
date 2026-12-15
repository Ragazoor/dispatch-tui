//! Soft delete over MCP: `task_search` and `task_search(archived: true)` read
//! archived records, and the write tools refuse an archived id
//! (mcp-task-tools.allium: GetArchivedTaskViaMcp, ListArchivedTasksViaMcp,
//! ArchivedTaskIsReadOnly).

use super::*;
use crate::models::TaskId;

/// Create a task in `repo`, finish it and delete it. Returns its id.
async fn archived_task(state: &Arc<McpState>, title: &str, repo: &str) -> TaskId {
    let id = state
        .db_write()
        .create_task(
            CreateTaskRequest {
                description: "what it did",
                ..CreateTaskRequest::fixture(title, repo)
            },
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
    state
        .db_write()
        .patch_task(
            id,
            &crate::store::TaskPatch::new().status(TaskStatus::Done),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
    state.db_write().delete_task(id).await.unwrap();
    id
}

async fn tool(state: &Arc<McpState>, name: &str, args: Value) -> JsonRpcResponse {
    call(
        state,
        "tools/call",
        Some(json!({ "name": name, "arguments": args })),
    )
    .await
}

#[tokio::test]
async fn get_task_reads_an_archived_task() {
    let state = test_state().await;
    let id = archived_task(&state, "Old work", "/a").await;

    let resp = tool(&state, "task_search", json!({ "task_id": id })).await;
    assert!(resp.error.is_none(), "{:?}", resp.error);
    let text = extract_response_text(&resp);
    assert!(text.contains(&format!("Task {}: Old work", id)), "{text}");
    assert!(text.contains("Status: archived"), "{text}");
    assert!(text.contains("Archived: "), "{text}");
    assert!(text.contains("what it did"), "{text}");
    // A name is reusable once its task is gone, so the record says which task
    // the archived agent worked.
    let agent = text
        .lines()
        .find(|l| l.starts_with("Agent: "))
        .unwrap_or_else(|| panic!("{text}"));
    assert!(
        agent.ends_with(&format!("(archived, task {})", id)),
        "{agent}"
    );
}

#[tokio::test]
async fn get_task_on_an_id_never_used_is_still_not_found() {
    let state = test_state().await;
    let resp = tool(
        &state,
        "task_search",
        json!({ "task_id": "0194ed5b-f38a-71a7-93fe-7d246f20270f" }),
    )
    .await;
    assert!(is_error(&resp), "{resp:?}");
}

#[tokio::test]
async fn list_tasks_archived_lists_only_archived_records() {
    let state = test_state().await;
    let gone = archived_task(&state, "Gone task", "/a").await;
    state
        .db_write()
        .create_task(
            CreateTaskRequest::fixture("Live task", "/a"),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();

    let resp = tool(&state, "task_search", json!({ "archived": true })).await;
    assert!(resp.error.is_none(), "{:?}", resp.error);
    let text = extract_response_text(&resp);
    assert!(text.contains(&format!("#{}: Gone task", gone)), "{text}");
    assert!(text.contains("archived "), "{text}");
    assert!(!text.contains("Live task"), "{text}");

    let live = extract_response_text(&tool(&state, "task_search", json!({})).await);
    assert!(
        !live.contains("Gone task"),
        "the default lists live tasks only: {live}"
    );
}

#[tokio::test]
async fn list_tasks_archived_applies_repo_and_query_filters_newest_first() {
    let state = test_state().await;
    let first = archived_task(&state, "Login fix", "/a").await;
    archived_task(&state, "Other repo", "/b").await;
    let second = archived_task(&state, "Login polish", "/a").await;

    let text = extract_response_text(
        &tool(
            &state,
            "task_search",
            json!({ "archived": true, "repo_paths": ["/a"], "query": "login" }),
        )
        .await,
    );
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2, "{text}");
    assert!(
        lines[0].starts_with(&format!("#{}:", second)),
        "newest first: {text}"
    );
    assert!(lines[1].starts_with(&format!("#{}:", first)), "{text}");
}

#[tokio::test]
async fn list_tasks_archived_with_nothing_says_so() {
    let state = test_state().await;
    let text =
        extract_response_text(&tool(&state, "task_search", json!({ "archived": true })).await);
    assert_eq!(text, "No archived tasks match (no filters)");
}

#[tokio::test]
async fn list_tasks_archived_rejects_live_only_filters() {
    let state = test_state().await;
    for extra in [
        json!({ "status": "done" }),
        json!({ "bookmarked": true }),
        json!({ "recursive": true, "epic_id": "0194ed5b-f38a-71a7-93fe-7d246f200001" }),
    ] {
        let mut args = extra.clone();
        args["archived"] = json!(true);
        let resp = tool(&state, "task_search", args).await;
        assert_error(&resp, "archived");
    }
}

#[tokio::test]
async fn write_tools_refuse_an_archived_task_as_archived() {
    let state = test_state().await;
    let id = archived_task(&state, "Done and gone", "/a").await;

    for (name, args, verb) in [
        ("task_resume", json!({ "task_id": id }), "resumed"),
        ("task_dispatch", json!({ "task_id": id }), "dispatched"),
        (
            "task_update",
            json!({ "task_ids": [id], "title": "x" }),
            "changed",
        ),
    ] {
        let resp = tool(&state, name, args).await;
        let text = if is_error(&resp) {
            error_message(&resp)
        } else {
            extract_response_text(&resp)
        };
        assert!(
            text.contains(&format!("task {} is archived and cannot be {verb}", id)),
            "{name}: {text}"
        );
    }
}
