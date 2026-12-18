//! epic-pane.allium: BoardEpicPaneView. The board answers an orchestrator's
//! pane with the agents in its subtree, independent of the board filter.

use super::pane_filter::{ids, orchestrator_of, save};
use super::*;
use crate::hooks::wire::EpicPaneView;
use crate::models::EpicId;

async fn epic_pane_view_for(state: &Arc<McpState>, epic_id: EpicId) -> EpicPaneView {
    let axum::Json(view) = crate::mcp::handlers::handle_epic_pane_view(
        axum::extract::State(state.clone()),
        axum::Json(crate::hooks::wire::EpicPaneViewRequest {
            epic_id,
            pane: None,
        }),
    )
    .await
    .unwrap();
    view
}

#[tokio::test]
async fn an_epic_the_board_does_not_hold_has_no_agents_or_decisions() {
    let state = test_state().await;
    let view = epic_pane_view_for(&state, EpicId(999)).await;
    assert_eq!(view, EpicPaneView::default());
}

#[tokio::test]
async fn decisions_request_reaches_only_the_requested_epic_and_pane() {
    let state = test_state().await;
    let read = |epic_id, pane: &str| {
        crate::mcp::handlers::handle_epic_pane_view(
            axum::extract::State(state.clone()),
            axum::Json(crate::hooks::wire::EpicPaneViewRequest {
                epic_id,
                pane: Some(pane.into()),
            }),
        )
    };
    for (epic, pane) in [(10, "%1"), (20, "%2")] {
        state
            .decisions_requests
            .request(Some(EpicId(epic)), crate::models::test_pane_id(pane));
    }
    let first = read(EpicId(10), "%1")
        .await
        .unwrap()
        .0
        .decisions_request
        .unwrap();
    assert_eq!(
        read(EpicId(10), "%1").await.unwrap().0.decisions_request,
        Some(first)
    );
    assert!(read(EpicId(10), "%2")
        .await
        .unwrap()
        .0
        .decisions_request
        .is_none());
    assert!(read(EpicId(20), "%2")
        .await
        .unwrap()
        .0
        .decisions_request
        .is_some());
}

// -- epic-pane.allium: AgentsAreTheSubtreesAgents (E5) ------------------------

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

    assert!(view.agents.task.is_none());
    assert_eq!(ids(&view.agents.live_agents), vec![in_root, in_deeper]);
    assert_eq!(ids(&view.agents.detached_agents), vec![detached_in_sub]);
}

#[tokio::test]
async fn the_agents_view_lists_the_subtrees_orchestrators_only() {
    let state = test_state().await;
    let own = orchestrator_of(&state, "Own", None, true).await;
    let _other = orchestrator_of(&state, "Other", None, true).await;

    let view = epic_pane_view_for(&state, own.id).await;

    let epics: Vec<EpicId> = view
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
    let root = orchestrator_of(&state, "Root", None, true).await;
    let sub = state
        .db_write()
        .create_epic("Sub", "", Some(root.id))
        .await
        .unwrap();
    let live = create_running_task_with_window_in(&state, "/dropped", Some(sub.id)).await;
    let detached = detached_in(&state, "/dropped", Some(root.id)).await;
    save(&state, "hidden_epics", &json!([root.id]).to_string()).await;
    save(&state, "repo_filter", r#"["/dropped"]"#).await;
    save(&state, "repo_filter_mode", "exclude").await;

    let view = epic_pane_view_for(&state, root.id).await;

    assert_eq!(ids(&view.agents.live_agents), vec![live]);
    assert_eq!(ids(&view.agents.detached_agents), vec![detached]);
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
    save(&state, "hidden_epics", "{").await;

    let view = epic_pane_view_for(&state, root.id).await;

    assert!(!view.agents.hide_list_unreadable);
}
