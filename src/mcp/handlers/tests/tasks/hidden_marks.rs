//! Hidden work is marked (`mcp-task-tools.allium: ListTasksViaMcp`, "Hidden work
//! is marked"; GetTaskViaMcp's [Hidden]; `epics.allium: ListEpicsViaMcp`,
//! GetEpicViaMcp). The mark reads this machine's saved epic hide-list.

use super::*;
use crate::models::{EpicId, TaskId};

async fn tool(state: &Arc<McpState>, name: &str, args: Value) -> String {
    let resp = call(
        state,
        "tools/call",
        Some(json!({ "name": name, "arguments": args })),
    )
    .await;
    assert!(resp.error.is_none(), "{:?}", resp.error);
    extract_response_text(&resp)
}

async fn epic(state: &Arc<McpState>, title: &str, parent: Option<EpicId>) -> EpicId {
    state
        .db_write()
        .create_epic(title, "", parent)
        .await
        .unwrap()
        .id
}

async fn task(state: &Arc<McpState>, title: &str, epic: Option<EpicId>) -> TaskId {
    state
        .db_write()
        .create_task(
            CreateTaskRequest {
                epic_id: epic,
                ..CreateTaskRequest::fixture(title, "/repo")
            },
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap()
}

async fn hide(state: &Arc<McpState>, epics: &[EpicId]) {
    let ids: Vec<i64> = epics.iter().map(|e| e.0).collect();
    state
        .db
        .set_setting_string(
            crate::models::HIDDEN_EPICS_KEY,
            &serde_json::to_string(&ids).unwrap(),
        )
        .await
        .unwrap();
}

fn row_of(text: &str, id: TaskId) -> &str {
    text.lines()
        .find(|l| l.starts_with(&format!("- [{}]", id.0)))
        .unwrap_or_else(|| panic!("no row for {id:?} in {text}"))
}

#[tokio::test]
async fn a_task_under_a_hidden_epic_or_its_ancestor_is_marked_in_the_list() {
    let state = test_state().await;
    let root = epic(&state, "Root", None).await;
    let sub = epic(&state, "Sub", Some(root)).await;
    let shown = epic(&state, "Shown", None).await;
    let in_root = task(&state, "In root", Some(root)).await;
    let in_sub = task(&state, "In sub", Some(sub)).await;
    let in_shown = task(&state, "In shown", Some(shown)).await;
    let epicless = task(&state, "Epicless", None).await;
    hide(&state, &[root]).await;

    let text = tool(&state, "task_search", json!({})).await;

    assert!(row_of(&text, in_root).contains("In root hidden"), "{text}");
    assert!(row_of(&text, in_sub).contains("In sub hidden"), "{text}");
    assert!(!row_of(&text, in_shown).contains(" hidden"), "{text}");
    assert!(!row_of(&text, epicless).contains(" hidden"), "{text}");
}

#[tokio::test]
async fn nothing_is_marked_while_nothing_is_hidden() {
    let state = test_state().await;
    let root = epic(&state, "Root", None).await;
    let t = task(&state, "In root", Some(root)).await;

    let list = tool(&state, "task_search", json!({})).await;
    let detail = tool(&state, "task_search", json!({ "task_id": t.0 })).await;

    assert!(!row_of(&list, t).contains(" hidden"), "{list}");
    assert!(!detail.contains("Hidden:"), "{detail}");
}

#[tokio::test]
async fn the_task_detail_names_the_epic_that_hides_it() {
    let state = test_state().await;
    let root = epic(&state, "Root", None).await;
    let sub = epic(&state, "Sub", Some(root)).await;
    let t = task(&state, "In sub", Some(sub)).await;
    hide(&state, &[root]).await;

    let text = tool(&state, "task_search", json!({ "task_id": t.0 })).await;

    assert!(
        text.contains(&format!(
            "Hidden: yes — epic {} (Root) is hidden on this machine's board; leave this task alone unless the operator asks",
            root.0
        )),
        "{text}"
    );
}

#[tokio::test]
async fn a_hidden_epic_is_marked_in_the_epic_list_and_its_detail() {
    let state = test_state().await;
    let root = epic(&state, "Root", None).await;
    let sub = epic(&state, "Sub", Some(root)).await;
    let shown = epic(&state, "Shown", None).await;
    hide(&state, &[root]).await;

    let list = tool(&state, "epic_search", json!({})).await;
    let line = |id: EpicId| {
        list.lines()
            .find(|l| l.starts_with(&format!("- [{}]", id.0)))
            .unwrap_or_else(|| panic!("no row for {id:?} in {list}"))
            .to_string()
    };
    assert!(line(root).contains(" [hidden]"), "{list}");
    assert!(line(sub).contains(" [hidden]"), "{list}");
    assert!(!line(shown).contains("[hidden]"), "{list}");

    let detail = tool(&state, "epic_search", json!({ "epic_id": sub.0 })).await;
    assert!(
        detail.contains(&format!(
            "Hidden: yes — epic {} (Root) is hidden on this machine's board; leave its work alone unless the operator asks",
            root.0
        )),
        "{detail}"
    );
}

/// A saved hide-list this machine cannot read marks nothing hidden, and every
/// read that would mark hidden work says the marks are unknown.
#[tokio::test]
async fn an_unreadable_hide_list_is_said_in_every_read_that_marks_hidden_work() {
    let state = test_state().await;
    let root = epic(&state, "Root", None).await;
    let t = task(&state, "In root", Some(root)).await;
    state
        .db
        .set_setting_string(crate::models::HIDDEN_EPICS_KEY, "{")
        .await
        .unwrap();
    let unknown = "this machine's saved epic hide-list cannot be read";

    let list = tool(&state, "task_search", json!({})).await;
    assert!(!row_of(&list, t).contains(" hidden"), "{list}");
    assert!(
        list.lines()
            .last()
            .is_some_and(|l| l.starts_with("Hidden marks unknown: ") && l.contains(unknown)),
        "{list}"
    );
    let detail = tool(&state, "task_search", json!({ "task_id": t.0 })).await;
    assert!(
        detail.contains(&format!("Hidden: unknown — {unknown}")),
        "{detail}"
    );
    let epicless = task(&state, "Epicless", None).await;
    let detail = tool(&state, "task_search", json!({ "task_id": epicless.0 })).await;
    assert!(
        !detail.contains("Hidden:"),
        "an epicless task is never hidden: {detail}"
    );
    let epics = tool(&state, "epic_search", json!({})).await;
    assert!(epics.contains("Hidden marks unknown: "), "{epics}");
    let epic_detail = tool(&state, "epic_search", json!({ "epic_id": root.0 })).await;
    assert!(
        epic_detail.contains(&format!("Hidden: unknown — {unknown}")),
        "{epic_detail}"
    );
}
