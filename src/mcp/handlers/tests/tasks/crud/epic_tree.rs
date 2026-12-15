use super::*;
use crate::models::{EpicId, TaskId};

// ---------------------------------------------------------------------------
// Walking an epic tree and changing many tasks at once: epic_search
// (parent_epic_id, recursive), task_search (recursive, base_branch) and
// task_update. See ListEpicsViaMcp in docs/specs/epics.allium and
// ListTasksViaMcp / UpdateTasksViaMcp in docs/specs/mcp-task-tools.allium.
// ---------------------------------------------------------------------------

/// root ─┬─ child ── grandchild
///       └─ sibling
/// plus an unrelated root `other`.
struct Tree {
    root: EpicId,
    child: EpicId,
    grandchild: EpicId,
    sibling: EpicId,
    other: EpicId,
}

async fn make_tree(state: &Arc<McpState>) -> Tree {
    let db = state.db_write();
    let root = db.create_epic("Root", "", None).await.unwrap().id;
    let child = db.create_epic("Child", "", Some(root)).await.unwrap().id;
    let grandchild = db
        .create_epic("Grandchild", "", Some(child))
        .await
        .unwrap()
        .id;
    let sibling = db.create_epic("Sibling", "", Some(root)).await.unwrap().id;
    let other = db.create_epic("Other", "", None).await.unwrap().id;
    Tree {
        root,
        child,
        grandchild,
        sibling,
        other,
    }
}

async fn make_task(
    state: &Arc<McpState>,
    title: &str,
    epic_id: Option<EpicId>,
    status: TaskStatus,
    base_branch: &str,
) -> TaskId {
    state
        .db_write()
        .create_task(
            CreateTaskRequest {
                status,
                base_branch,
                epic_id,
                ..CreateTaskRequest::fixture(title, "/repo")
            },
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap()
}

async fn tool(state: &Arc<McpState>, name: &str, arguments: Value) -> JsonRpcResponse {
    call(
        state,
        "tools/call",
        Some(json!({ "name": name, "arguments": arguments })),
    )
    .await
}

fn row(text: &str, id: impl std::fmt::Display) -> Option<&str> {
    let prefix = format!("- [{id}] ");
    text.lines().find(|l| l.starts_with(&prefix))
}

// -- epic_search ---------------------------------------------------------------

#[tokio::test]
async fn list_epics_with_parent_returns_direct_children_only() {
    let state = test_state().await;
    let t = make_tree(&state).await;

    let resp = tool(&state, "epic_search", json!({ "parent_epic_id": t.root })).await;
    let text = extract_response_text(&resp);

    assert!(row(&text, t.child).is_some(), "{text}");
    assert!(row(&text, t.sibling).is_some(), "{text}");
    assert!(row(&text, t.grandchild).is_none(), "{text}");
    assert!(row(&text, t.root).is_none(), "{text}");
    assert!(row(&text, t.other).is_none(), "{text}");
}

#[tokio::test]
async fn list_epics_recursive_returns_every_descendant_but_not_the_parent() {
    let state = test_state().await;
    let t = make_tree(&state).await;

    let resp = tool(
        &state,
        "epic_search",
        json!({ "parent_epic_id": t.root, "recursive": true }),
    )
    .await;
    let text = extract_response_text(&resp);

    for e in [t.child, t.grandchild, t.sibling] {
        assert!(row(&text, e).is_some(), "missing {e}: {text}");
    }
    assert!(row(&text, t.root).is_none(), "{text}");
    assert!(row(&text, t.other).is_none(), "{text}");
}

#[tokio::test]
async fn list_epics_rows_name_their_parent() {
    let state = test_state().await;
    let t = make_tree(&state).await;

    let text = extract_response_text(&tool(&state, "epic_search", json!({})).await);

    let grandchild = row(&text, t.grandchild).unwrap();
    assert!(
        grandchild.contains(&format!("(parent:{} Child)", t.child)),
        "{grandchild}"
    );
    let root = row(&text, t.root).unwrap();
    assert!(!root.contains("(parent:"), "{root}");
}

#[tokio::test]
async fn list_epics_recursive_without_parent_is_invalid_params() {
    let state = test_state().await;
    make_tree(&state).await;

    let resp = tool(&state, "epic_search", json!({ "recursive": true })).await;
    assert_error(&resp, "parent_epic_id");
}

#[tokio::test]
async fn list_epics_with_unknown_parent_is_not_found() {
    let state = test_state().await;

    let resp = tool(
        &state,
        "epic_search",
        json!({ "parent_epic_id": "0194ed5b-f38a-71a7-93fe-7d246f20270f" }),
    )
    .await;
    assert!(is_error(&resp), "{:?}", resp.result);
}

#[tokio::test]
async fn list_epics_with_childless_parent_reports_none_found() {
    let state = test_state().await;
    let t = make_tree(&state).await;

    let resp = tool(&state, "epic_search", json!({ "parent_epic_id": t.other })).await;
    assert!(extract_response_text(&resp)
        .contains(&format!("No epics match parent_epic_id={}", t.other)));
}

// -- task_search ---------------------------------------------------------------

#[tokio::test]
async fn list_tasks_recursive_includes_tasks_of_descendant_epics() {
    let state = test_state().await;
    let t = make_tree(&state).await;
    let in_root = make_task(&state, "in root", Some(t.root), TaskStatus::Backlog, "main").await;
    let in_grandchild = make_task(
        &state,
        "in grandchild",
        Some(t.grandchild),
        TaskStatus::Backlog,
        "main",
    )
    .await;
    let in_sibling = make_task(
        &state,
        "in sibling",
        Some(t.sibling),
        TaskStatus::Done,
        "main",
    )
    .await;
    let in_other = make_task(
        &state,
        "in other",
        Some(t.other),
        TaskStatus::Backlog,
        "main",
    )
    .await;

    let resp = tool(
        &state,
        "task_search",
        json!({ "epic_id": t.root, "recursive": true }),
    )
    .await;
    let text = extract_response_text(&resp);

    for id in [in_root, in_grandchild, in_sibling] {
        assert!(row(&text, id).is_some(), "missing {id}: {text}");
    }
    assert!(row(&text, in_other).is_none(), "{text}");
}

#[tokio::test]
async fn list_tasks_without_recursive_stays_on_the_named_epic() {
    let state = test_state().await;
    let t = make_tree(&state).await;
    let in_root = make_task(&state, "in root", Some(t.root), TaskStatus::Backlog, "main").await;
    let in_child = make_task(
        &state,
        "in child",
        Some(t.child),
        TaskStatus::Backlog,
        "main",
    )
    .await;

    let text =
        extract_response_text(&tool(&state, "task_search", json!({ "epic_id": t.root })).await);

    assert!(row(&text, in_root).is_some(), "{text}");
    assert!(row(&text, in_child).is_none(), "{text}");
}

#[tokio::test]
async fn list_tasks_recursive_follows_an_explicit_epic_for_an_agent_and_keeps_its_own_task() {
    let state = test_state().await;
    let t = make_tree(&state).await;
    let caller = make_task(&state, "caller", Some(t.root), TaskStatus::Running, "main").await;
    let in_child = make_task(
        &state,
        "in child",
        Some(t.child),
        TaskStatus::Backlog,
        "main",
    )
    .await;

    let resp = call_as(
        &state,
        "tools/call",
        Some(json!({
            "name": "task_search",
            "arguments": { "epic_id": t.root, "recursive": true }
        })),
        CallerIdentity::Task(caller),
    )
    .await;
    let text = extract_response_text(&resp);

    assert!(row(&text, in_child).is_some(), "{text}");
    assert!(row(&text, caller).is_some(), "{text}");
}

#[tokio::test]
async fn list_tasks_recursive_without_epic_scope_is_invalid_params() {
    let state = test_state().await;

    let resp = tool(&state, "task_search", json!({ "recursive": true })).await;
    assert_error(&resp, "epic_id");
}

#[tokio::test]
async fn list_tasks_base_branch_filters_by_exact_match() {
    let state = test_state().await;
    let on_main = make_task(&state, "on main", None, TaskStatus::Backlog, "main").await;
    let on_master = make_task(&state, "on master", None, TaskStatus::Backlog, "master").await;

    let text = extract_response_text(
        &tool(&state, "task_search", json!({ "base_branch": "master" })).await,
    );

    assert!(row(&text, on_master).is_some(), "{text}");
    assert!(row(&text, on_main).is_none(), "{text}");
}

#[tokio::test]
async fn list_tasks_rows_show_base_branch() {
    let state = test_state().await;
    let id = make_task(&state, "t", None, TaskStatus::Backlog, "develop").await;

    let text = extract_response_text(&tool(&state, "task_search", json!({})).await);

    let line = row(&text, id).unwrap();
    assert!(line.contains(" | Base: develop"), "{line}");
}

// -- task_update -------------------------------------------------------------

#[tokio::test]
async fn update_tasks_updates_every_named_task_whatever_its_status() {
    let state = test_state().await;
    let backlog = make_task(&state, "b", None, TaskStatus::Backlog, "main").await;
    let running = make_task(&state, "r", None, TaskStatus::Running, "main").await;
    let done = make_task(&state, "d", None, TaskStatus::Done, "main").await;

    let resp = tool(
        &state,
        "task_update",
        json!({ "task_ids": [backlog, running, done], "base_branch": "master" }),
    )
    .await;
    let text = extract_response_text(&resp);

    for id in [backlog, running, done] {
        let task = state.db.get_task(id).await.unwrap().unwrap();
        assert_eq!(task.base_branch, "master", "task {id}");
        assert!(
            text.contains(&format!(
                "{} updated (base_branch)",
                task_ref_of(&state, id).await
            )),
            "{text}"
        );
    }
    assert!(text.ends_with("Updated 3 of 3 tasks."), "{text}");
}

#[tokio::test]
async fn update_tasks_reports_a_failure_and_carries_on() {
    let state = test_state().await;
    let first = make_task(&state, "a", None, TaskStatus::Backlog, "main").await;
    let last = make_task(&state, "c", None, TaskStatus::Backlog, "main").await;

    let resp = tool(
        &state,
        "task_update",
        json!({ "task_ids": [first, "0194ed5b-f38a-71a7-93fe-7d246f20270f", last], "base_branch": "master" }),
    )
    .await;
    let text = extract_response_text(&resp);
    let lines: Vec<&str> = text.lines().collect();

    assert!(
        lines[0].starts_with(&format!("{} updated", task_ref_of(&state, first).await)),
        "{text}"
    );
    assert!(
        lines[1].starts_with("Task 0194ed5b-f38a-71a7-93fe-7d246f20270f failed: "),
        "{text}"
    );
    assert!(
        lines[2].starts_with(&format!("{} updated", task_ref_of(&state, last).await)),
        "{text}"
    );
    assert_eq!(lines[3], "Updated 2 of 3 tasks.");
    for id in [first, last] {
        assert_eq!(
            state.db.get_task(id).await.unwrap().unwrap().base_branch,
            "master"
        );
    }
}

#[tokio::test]
async fn update_tasks_handles_a_repeated_id_once() {
    let state = test_state().await;
    let id = make_task(&state, "a", None, TaskStatus::Backlog, "main").await;

    let resp = tool(
        &state,
        "task_update",
        json!({ "task_ids": [id, id], "title": "renamed" }),
    )
    .await;
    let text = extract_response_text(&resp);

    assert_eq!(
        text,
        format!("{} updated (title)", task_ref_of(&state, id).await)
    );
}

#[tokio::test]
async fn update_tasks_applies_the_done_guard_to_a_single_id_as_an_error() {
    // status=done must be the only field set. With one id the failure is a
    // real error response, not a "failed:" line inside a success.
    let state = test_state().await;
    let id = make_task(&state, "a", None, TaskStatus::Review, "main").await;

    let resp = tool(
        &state,
        "task_update",
        json!({ "task_ids": [id], "status": "done", "title": "x" }),
    )
    .await;

    assert_error(&resp, "only field set");
    assert_eq!(
        state.db.get_task(id).await.unwrap().unwrap().status,
        TaskStatus::Review
    );
}

#[tokio::test]
async fn update_tasks_applies_the_done_guard_per_task_with_several_ids() {
    let state = test_state().await;
    let a = make_task(&state, "a", None, TaskStatus::Review, "main").await;
    let b = make_task(&state, "b", None, TaskStatus::Review, "main").await;

    let resp = tool(
        &state,
        "task_update",
        json!({ "task_ids": [a, b], "status": "done", "title": "x" }),
    )
    .await;
    let text = extract_response_text(&resp);

    assert!(
        text.contains(&format!("{} failed: ", task_ref_of(&state, a).await)),
        "{text}"
    );
    assert!(text.contains("only field set"), "{text}");
    assert!(text.ends_with("Updated 0 of 2 tasks."), "{text}");
}

/// UpdateTasksViaMcp: with one id the reply is the single-task line, with no
/// count trailer.
#[tokio::test]
async fn update_tasks_with_one_id_replies_with_the_single_task_line() {
    let state = test_state().await;
    let id = make_task(&state, "a", None, TaskStatus::Backlog, "main").await;

    let resp = tool(
        &state,
        "task_update",
        json!({ "task_ids": [id], "base_branch": "master" }),
    )
    .await;

    assert!(!is_error(&resp), "{:?}", resp.result);
    assert_eq!(
        extract_response_text(&resp),
        format!("{} updated (base_branch)", task_ref_of(&state, id).await)
    );
}

/// UpdateTasksViaMcp: with one id a failure is an error response, so a caller
/// that checks for errors sees it.
#[tokio::test]
async fn update_tasks_with_one_unknown_id_is_an_error() {
    let state = test_state().await;

    let resp = tool(
        &state,
        "task_update",
        json!({ "task_ids": ["0194ed5b-f38a-71a7-93fe-7d246f20270f"], "base_branch": "master" }),
    )
    .await;

    assert!(is_error(&resp), "{:?}", resp.result);
    assert!(!extract_response_text(&resp).contains("failed:"));
}

/// UpdateTasksViaMcp: update_task is gone — one tool updates tasks.
#[tokio::test]
async fn update_task_is_not_a_tool() {
    let state = test_state().await;
    let resp = call(&state, "tools/list", None).await;
    let tools = resp.result.unwrap()["tools"].clone();
    assert!(tools
        .as_array()
        .unwrap()
        .iter()
        .all(|t| t["name"] != "update_task"));
}

#[tokio::test]
async fn update_tasks_rejects_empty_task_ids() {
    let state = test_state().await;

    let resp = tool(
        &state,
        "task_update",
        json!({ "task_ids": [], "base_branch": "master" }),
    )
    .await;
    assert_error(&resp, "task_ids");
}

#[tokio::test]
async fn update_tasks_rejects_a_call_with_no_field() {
    let state = test_state().await;
    let id = make_task(&state, "a", None, TaskStatus::Backlog, "main").await;

    let resp = tool(&state, "task_update", json!({ "task_ids": [id] })).await;
    assert!(is_error(&resp), "{:?}", resp.result);
}

#[tokio::test]
async fn update_tasks_rejects_task_id() {
    let state = test_state().await;
    let id = make_task(&state, "a", None, TaskStatus::Backlog, "main").await;

    let resp = tool(
        &state,
        "task_update",
        json!({ "task_ids": [id], "task_id": id, "title": "x" }),
    )
    .await;
    assert!(is_error(&resp), "{:?}", resp.result);
    assert_eq!(state.db.get_task(id).await.unwrap().unwrap().title, "a");
}

/// task_update advertises every field `UpdateTaskArgs` accepts, with task_ids
/// selecting the tasks and no task_id.
#[tokio::test]
async fn update_tasks_schema_is_update_task_args_with_task_ids() {
    let state = test_state().await;
    let resp = call(&state, "tools/list", None).await;
    let tools = resp.result.unwrap()["tools"].clone();
    let bulk = tools
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "task_update")
        .expect("task_update not listed")["inputSchema"]
        .clone();
    let mut keys: Vec<String> = bulk["properties"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    keys.sort();
    let mut expected: Vec<String> = crate::mcp::handlers::tasks::UpdateTaskArgs::FIELD_NAMES
        .iter()
        .filter(|k| **k != "task_id")
        .map(|k| k.to_string())
        .chain(std::iter::once("task_ids".to_string()))
        .collect();
    expected.sort();

    assert_eq!(keys, expected);
    assert_eq!(bulk["required"], json!(["task_ids"]));
}
