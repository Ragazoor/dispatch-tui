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
