//! mcp-task-tools.allium: ListTasksViaMcp, "agent_state narrows by the
//! display agent's state" and the empty reply's sub-epic hint.

use super::*;
use crate::models::{EpicId, TaskId};

async fn tool(state: &Arc<McpState>, arguments: Value) -> JsonRpcResponse {
    call(
        state,
        "tools/call",
        Some(json!({ "name": "task_search", "arguments": arguments })),
    )
    .await
}

fn ids(text: &str) -> Vec<i64> {
    let mut out: Vec<i64> = text
        .lines()
        .filter_map(|l| l.strip_prefix("- ["))
        .filter_map(|l| l.split(']').next())
        .filter_map(|n| n.parse().ok())
        .collect();
    out.sort_unstable();
    out
}

async fn backlog_task(state: &Arc<McpState>, epic_id: Option<EpicId>) -> TaskId {
    state
        .db_write()
        .create_task(
            CreateTaskRequest {
                epic_id,
                ..CreateTaskRequest::fixture("Backlog", "/repo")
            },
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap()
}

async fn paused_task(state: &Arc<McpState>, epic_id: Option<EpicId>) -> TaskId {
    detached_in(state, "/repo", epic_id).await
}

async fn close(state: &Arc<McpState>, id: TaskId) {
    let resp = call(
        state,
        "tools/call",
        Some(json!({
            "name": "task_update",
            "arguments": { "task_ids": [id.0], "status": "done" }
        })),
    )
    .await;
    assert!(resp.error.is_none(), "{:?}", resp.error);
}

/// agents.allium: EndAgentWhenWorktreeGoes.
async fn ended_task(state: &Arc<McpState>) -> TaskId {
    let id = create_running_task_with_window_in(state, "/repo", None).await;
    close(state, id).await;
    state
        .db_write()
        .patch_task(
            id,
            &crate::store::TaskPatch::new().worktree(None),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
    id
}

/// agents.allium: AgentIdentity, a done task's windowless agent.
async fn kept_task(state: &Arc<McpState>) -> TaskId {
    let id = create_running_task_with_window_in(state, "/repo", None).await;
    close(state, id).await;
    id
}

/// core.allium: Task.is_unprovisioned, with a current agent: running, no
/// worktree and no window.
async fn unprovisioned_task(state: &Arc<McpState>) -> TaskId {
    let id = state
        .db_write()
        .create_task(
            CreateTaskRequest {
                status: crate::models::TaskStatus::Running,
                ..CreateTaskRequest::fixture("Unprovisioned", "/repo")
            },
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
    state.db_write().give_agent(id);
    id
}

struct Board {
    not_started: TaskId,
    live: TaskId,
    paused: TaskId,
    unprovisioned: TaskId,
    kept: TaskId,
    ended: TaskId,
}

async fn board(state: &Arc<McpState>) -> Board {
    Board {
        not_started: backlog_task(state, None).await,
        live: create_running_task_with_window_in(state, "/repo", None).await,
        paused: paused_task(state, None).await,
        unprovisioned: unprovisioned_task(state).await,
        kept: kept_task(state).await,
        ended: ended_task(state).await,
    }
}

#[tokio::test]
async fn each_state_keeps_only_the_tasks_whose_row_shows_it() {
    let state = test_state().await;
    let b = board(&state).await;

    for (value, label, want) in [
        ("live", "live", b.live),
        ("paused", "paused", b.paused),
        ("unprovisioned", "unprovisioned", b.unprovisioned),
        ("kept", "kept", b.kept),
        ("not_started", "not started", b.not_started),
        ("ended", "ended", b.ended),
    ] {
        let resp = tool(&state, json!({ "agent_state": value })).await;
        assert!(resp.error.is_none(), "{value}: {:?}", resp.error);
        let text = extract_response_text(&resp);
        assert_eq!(ids(&text), vec![want.0], "{value}: {text}");
        assert!(text.contains(&format!("({label})")), "{value}: {text}");
    }
}

#[tokio::test]
async fn an_array_keeps_tasks_in_any_of_the_states() {
    let state = test_state().await;
    let b = board(&state).await;

    let resp = tool(&state, json!({ "agent_state": ["live", "paused"] })).await;
    let text = extract_response_text(&resp);
    let mut want = vec![b.live.0, b.paused.0];
    want.sort_unstable();
    assert_eq!(ids(&text), want, "{text}");
}

#[tokio::test]
async fn it_combines_with_epic_id_and_recursive() {
    let state = test_state().await;
    let root = state
        .db_write()
        .create_epic("Root", "", None)
        .await
        .unwrap()
        .id;
    let sub = state
        .db_write()
        .create_epic("Sub", "", Some(root))
        .await
        .unwrap()
        .id;
    let in_sub = paused_task(&state, Some(sub)).await;
    let _live_in_sub = create_running_task_with_window_in(&state, "/repo", Some(sub)).await;
    let _paused_elsewhere = paused_task(&state, None).await;

    let resp = tool(
        &state,
        json!({ "epic_id": root.0, "recursive": true, "agent_state": "paused" }),
    )
    .await;
    assert_eq!(ids(&extract_response_text(&resp)), vec![in_sub.0]);
}

#[tokio::test]
async fn a_done_task_with_its_worktree_reads_kept_and_never_matches_paused() {
    let state = test_state().await;
    let done = kept_task(&state).await;
    let running = paused_task(&state, None).await;

    let resp = tool(&state, json!({ "agent_state": "paused" })).await;
    assert_eq!(ids(&extract_response_text(&resp)), vec![running.0]);

    let resp = tool(&state, json!({ "task_id": done.0 })).await;
    let text = extract_response_text(&resp);
    assert!(text.contains(" (kept)\n"), "{text}");
}

#[tokio::test]
async fn a_running_task_with_no_worktree_reads_unprovisioned_and_never_matches_paused() {
    let state = test_state().await;
    let bare = unprovisioned_task(&state).await;
    let running = paused_task(&state, None).await;

    let resp = tool(&state, json!({ "agent_state": "paused" })).await;
    assert_eq!(ids(&extract_response_text(&resp)), vec![running.0]);

    let resp = tool(&state, json!({ "task_id": bare.0 })).await;
    let text = extract_response_text(&resp);
    assert!(text.contains(" (unprovisioned)\n"), "{text}");
}

#[tokio::test]
async fn a_backlog_task_that_kept_its_worktree_reads_kept() {
    let state = test_state().await;
    let id = paused_task(&state, None).await;
    state
        .db_write()
        .patch_task(
            id,
            &crate::store::TaskPatch::new().status(crate::models::TaskStatus::Backlog),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();

    let resp = tool(&state, json!({ "agent_state": "kept" })).await;
    assert_eq!(ids(&extract_response_text(&resp)), vec![id.0]);
}

#[tokio::test]
async fn the_cut_line_counts_only_matching_tasks() {
    let state = test_state().await;
    for _ in 0..3 {
        paused_task(&state, None).await;
    }
    for _ in 0..2 {
        backlog_task(&state, None).await;
    }

    let resp = tool(&state, json!({ "agent_state": "paused", "limit": 2 })).await;
    let text = extract_response_text(&resp);
    assert!(text.contains("Showing 2 of 3"), "{text}");
}

#[tokio::test]
async fn an_unknown_state_is_invalid_params_naming_the_valid_ones() {
    let state = test_state().await;
    let resp = tool(&state, json!({ "agent_state": "detached" })).await;
    let message = match &resp.error {
        Some(err) => {
            assert_eq!(err.code, -32602);
            err.message.clone()
        }
        None => {
            assert_eq!(resp.result.as_ref().unwrap()["isError"], json!(true));
            extract_response_text(&resp)
        }
    };
    for valid in [
        "live",
        "paused",
        "unprovisioned",
        "kept",
        "not_started",
        "ended",
    ] {
        assert!(message.contains(valid), "{message}");
    }
}

#[tokio::test]
async fn it_is_refused_with_archived_and_with_task_id() {
    let state = test_state().await;
    let id = backlog_task(&state, None).await;
    for args in [
        json!({ "archived": true, "agent_state": "paused" }),
        json!({ "task_id": id.0, "agent_state": "paused" }),
    ] {
        let resp = tool(&state, args.clone()).await;
        let refused = resp.error.as_ref().map(|e| e.code) == Some(-32602)
            || resp.result.as_ref().map(|r| r["isError"] == json!(true)) == Some(true);
        assert!(refused, "{args}: {:?}", resp);
        assert!(
            format!("{:?}", resp).contains("agent_state"),
            "{args}: the refusal names agent_state: {:?}",
            resp
        );
    }
}

#[tokio::test]
async fn the_empty_reply_names_the_filter() {
    let state = test_state().await;
    backlog_task(&state, None).await;
    let resp = tool(&state, json!({ "agent_state": "paused" })).await;
    let text = extract_response_text(&resp);
    assert_eq!(text, "No tasks match agent_state=[paused]");
}

#[tokio::test]
async fn an_empty_reply_for_an_epic_with_sub_epics_points_at_recursive() {
    let state = test_state().await;
    let root = state
        .db_write()
        .create_epic("Root", "", None)
        .await
        .unwrap()
        .id;
    for title in ["A", "B"] {
        state
            .db_write()
            .create_epic(title, "", Some(root))
            .await
            .unwrap();
    }

    let resp = tool(&state, json!({ "epic_id": root.0, "status": "review" })).await;
    let text = extract_response_text(&resp);
    assert_eq!(
        text,
        format!(
            "No tasks match epic_id={0}, status=[review]\n\
             Epic {0} has 2 sub-epics; pass recursive=true to include their tasks.",
            root.0
        )
    );
}

#[tokio::test]
async fn an_empty_reply_for_an_epic_with_one_sub_epic_says_its_tasks() {
    let state = test_state().await;
    let root = state
        .db_write()
        .create_epic("Root", "", None)
        .await
        .unwrap()
        .id;
    state
        .db_write()
        .create_epic("Only", "", Some(root))
        .await
        .unwrap();

    let resp = tool(&state, json!({ "epic_id": root.0 })).await;
    assert_eq!(
        extract_response_text(&resp),
        format!(
            "No tasks match epic_id={0}\n\
             Epic {0} has 1 sub-epic; pass recursive=true to include its tasks.",
            root.0
        )
    );
}

#[tokio::test]
async fn an_empty_reply_without_sub_epics_or_with_recursive_has_no_hint() {
    let state = test_state().await;
    let leaf = state
        .db_write()
        .create_epic("Leaf", "", None)
        .await
        .unwrap()
        .id;
    let resp = tool(&state, json!({ "epic_id": leaf.0 })).await;
    assert_eq!(
        extract_response_text(&resp),
        format!("No tasks match epic_id={}", leaf.0)
    );

    let root = state
        .db_write()
        .create_epic("Root", "", None)
        .await
        .unwrap()
        .id;
    state
        .db_write()
        .create_epic("Sub", "", Some(root))
        .await
        .unwrap();
    let resp = tool(&state, json!({ "epic_id": root.0, "recursive": true })).await;
    assert_eq!(
        extract_response_text(&resp),
        format!("No tasks match epic_id={}, recursive=true", root.0)
    );
}
