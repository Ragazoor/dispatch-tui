//! epic-pane.allium: BoardEpicPaneView. The board answers an orchestrator's
//! pane with its epic's open work by stage, unnarrowed by the board filter.

use super::*;
use crate::hooks::wire::EpicPaneView;
use crate::models::{EpicId, EpicPaneStage, TaskId};

async fn epic_pane_view_for(state: &Arc<McpState>, epic_id: EpicId) -> EpicPaneView {
    let axum::Json(view) = crate::mcp::handlers::handle_epic_pane_view(
        axum::extract::State(state.clone()),
        axum::Json(crate::hooks::wire::EpicPaneViewRequest { epic_id }),
    )
    .await;
    view
}

async fn backlog_in(state: &Arc<McpState>, epic: EpicId) -> TaskId {
    state
        .db_write()
        .create_task(
            CreateTaskRequest {
                epic_id: Some(epic),
                ..CreateTaskRequest::fixture("Backlog Task", "/r")
            },
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap()
}

#[tokio::test]
async fn the_epic_pane_view_lists_the_subtrees_open_work_by_stage() {
    let state = test_state().await;
    let root = state
        .db_write()
        .create_epic("Root", "", None)
        .await
        .unwrap();
    let sub = state
        .db_write()
        .create_epic("Sub", "", Some(root.id))
        .await
        .unwrap();
    let running = create_running_task_with_window_in(&state, "/r", Some(sub.id)).await;
    let ready = backlog_in(&state, root.id).await;
    let unmarked = backlog_in(&state, root.id).await;
    state
        .db_write()
        .mark_task_ready(ready, crate::models::ReadyMarker::Operator, None)
        .await
        .unwrap();
    // The board's hide-list does not narrow the Epic view (E4).
    state
        .db
        .set_setting_string("hidden_epics", &format!("[{}]", sub.id.0))
        .await
        .unwrap();

    let view = epic_pane_view_for(&state, root.id).await;

    assert_eq!(view.epic_title.as_deref(), Some("Root"));
    let rows: Vec<(TaskId, EpicPaneStage)> = view.rows.iter().map(|r| (r.id, r.stage)).collect();
    assert_eq!(
        rows,
        vec![
            (running, EpicPaneStage::Running),
            (ready, EpicPaneStage::Ready)
        ]
    );
    assert_eq!(view.rows[0].sub_status.as_deref(), Some("active"));
    assert!(view.rows[0].tmux_window.is_some());
    assert_eq!(view.rows[1].sub_status, None);
    assert!(view.agents.task.is_none());
    let _ = unmarked;
}

#[tokio::test]
async fn an_epic_the_board_does_not_hold_has_no_title_and_no_rows() {
    let state = test_state().await;

    let view = epic_pane_view_for(&state, EpicId(999)).await;

    assert_eq!(view.epic_title, None);
    assert!(view.rows.is_empty());
}

// -- epic-pane.allium: AgentsAreTheSubtreesAgents (E5) ------------------------

fn sorted_ids(agents: &[crate::hooks::wire::PaneAgent]) -> Vec<TaskId> {
    let mut ids: Vec<_> = agents.iter().map(|a| a.id).collect();
    ids.sort();
    ids
}

#[tokio::test]
async fn the_agents_view_lists_only_the_subtrees_task_agents() {
    let state = test_state().await;
    let root = state
        .db_write()
        .create_epic("Root", "", None)
        .await
        .unwrap();
    let sub = state
        .db_write()
        .create_epic("Sub", "", Some(root.id))
        .await
        .unwrap();
    let deeper = state
        .db_write()
        .create_epic("Deeper", "", Some(sub.id))
        .await
        .unwrap();
    let other = state
        .db_write()
        .create_epic("Other", "", None)
        .await
        .unwrap();
    let in_root = create_running_task_with_window_in(&state, "/r", Some(root.id)).await;
    let in_deeper = create_running_task_with_window_in(&state, "/r", Some(deeper.id)).await;
    let detached_in_sub = detached_in(&state, "/r", Some(sub.id)).await;
    let _elsewhere = create_running_task_with_window_in(&state, "/r", Some(other.id)).await;
    let _detached_elsewhere = detached_in(&state, "/r", Some(other.id)).await;
    let _epicless = create_running_task_with_window_in(&state, "/r", None).await;

    let view = epic_pane_view_for(&state, root.id).await;

    assert_eq!(
        sorted_ids(&view.agents.live_agents),
        vec![in_root, in_deeper]
    );
    assert_eq!(
        sorted_ids(&view.agents.detached_agents),
        vec![detached_in_sub]
    );
}

#[tokio::test]
async fn the_agents_view_lists_the_subtrees_orchestrators_only() {
    let state = test_state().await;
    let own = super::pane_filter::orchestrator_of(&state, "Own", None, true).await;
    let _other = super::pane_filter::orchestrator_of(&state, "Other", None, true).await;

    let view = epic_pane_view_for(&state, own.id).await;

    let mut epics: Vec<EpicId> = view
        .agents
        .orchestrators
        .iter()
        .map(|o| o.epic.id)
        .collect();
    assert_eq!(epics, vec![own.id]);
}

#[tokio::test]
async fn the_board_filter_does_not_narrow_the_agents_view() {
    let state = test_state().await;
    let root = state
        .db_write()
        .create_epic("Root", "", None)
        .await
        .unwrap();
    let sub = super::pane_filter::orchestrator_of(&state, "Sub", Some(root.id), true).await;
    let live = create_running_task_with_window_in(&state, "/dropped", Some(sub.id)).await;
    let detached = detached_in(&state, "/dropped", Some(root.id)).await;
    for (key, value) in [
        ("hidden_epics", format!("[{}]", root.id.0)),
        ("repo_filter", r#"["/dropped"]"#.to_string()),
        ("repo_filter_mode", "exclude".to_string()),
    ] {
        state.db.set_setting_string(key, &value).await.unwrap();
    }

    let view = epic_pane_view_for(&state, root.id).await;

    assert_eq!(sorted_ids(&view.agents.live_agents), vec![live]);
    assert_eq!(sorted_ids(&view.agents.detached_agents), vec![detached]);
    assert_eq!(view.agents.orchestrators.len(), 1, "{:?}", view.agents);
    assert_eq!(view.agents.hidden_agents, 0);
    assert_eq!(view.agents.hidden_detached_agents, 0);
}

#[tokio::test]
async fn an_unreadable_hide_list_is_not_reported_by_the_agents_view() {
    let state = test_state().await;
    let root = state
        .db_write()
        .create_epic("Root", "", None)
        .await
        .unwrap();
    state
        .db
        .set_setting_string("hidden_epics", "{")
        .await
        .unwrap();

    let view = epic_pane_view_for(&state, root.id).await;

    assert!(!view.agents.hide_list_unreadable);
}
