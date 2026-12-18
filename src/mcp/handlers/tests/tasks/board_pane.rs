//! epic-pane.allium: BoardBoardPaneView. The board answers its board
//! orchestrator's pane with this machine's slot holders and the inbox.

use super::pane_filter::orchestrator_of;
use super::*;
use crate::hooks::wire::{BoardPaneOrchestrator, BoardPaneView};

async fn board_pane_view_for(state: &Arc<McpState>) -> BoardPaneView {
    let axum::Json(view) = crate::mcp::handlers::handle_board_pane_view(
        axum::extract::State(state.clone()),
        axum::Json(crate::hooks::wire::BoardPaneViewRequest::default()),
    )
    .await
    .unwrap();
    view
}

async fn orchestrator_name(state: &Arc<McpState>, epic: crate::models::EpicId) -> String {
    state
        .db
        .list_orchestrators()
        .await
        .into_iter()
        .find(|o| o.epic_id == epic)
        .unwrap()
        .name
}

fn option(label: &str, recommended: bool) -> crate::models::ItemOption {
    crate::models::ItemOption {
        label: label.into(),
        leads_to: "x".into(),
        recommended,
    }
}

#[tokio::test]
async fn the_board_pane_lists_the_slot_holders_and_the_inbox() {
    let state = test_state().await;
    let zeta = orchestrator_of(&state, "Zeta", None, true).await;
    let alpha = orchestrator_of(&state, "Alpha", None, false).await;
    let _resting = orchestrator_of(&state, "Resting", None, false).await;
    // Open work and no session: Alpha is down.
    let _work = state
        .db_write()
        .create_task(
            CreateTaskRequest {
                epic_id: Some(alpha.id),
                ..CreateTaskRequest::fixture("Work", "/r")
            },
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
    let zeta_name = orchestrator_name(&state, zeta.id).await;
    let item = state
        .db
        .raise_waiting_item(
            &zeta_name,
            None,
            "ship it?",
            "tests pass",
            &[option("yes", true), option("no", false)],
        )
        .await
        .unwrap();

    let view = board_pane_view_for(&state).await;

    let rows: Vec<(String, &str, usize, bool)> = view
        .rows
        .iter()
        .map(|r: &BoardPaneOrchestrator| {
            (
                r.epic_title.clone(),
                r.state.as_str(),
                r.waiting,
                r.tmux_window.is_some(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        vec![
            ("Alpha".to_string(), "down", 0, false),
            ("Zeta".to_string(), "idle", 1, true),
        ]
    );
    assert_eq!(view.rows[1].name, zeta_name);
    assert_eq!(view.limit, crate::models::BOARD_MAX_ORCHESTRATORS);
    assert_eq!(view.slots_taken, 2);
    let ids: Vec<i64> = view.items.iter().map(|i| i.id).collect();
    assert_eq!(ids, vec![item]);
    assert_eq!(
        view.groups,
        vec![crate::models::InboxGroupLabel {
            kind: crate::models::InboxGroupKind::Epic(zeta.id),
            header: Some("Zeta".to_string()),
        }]
    );
    assert_eq!(view.waiting, 1);
}

#[tokio::test]
async fn an_empty_board_has_every_slot_free_and_nothing_waiting() {
    let state = test_state().await;

    let view = board_pane_view_for(&state).await;

    assert!(view.rows.is_empty());
    assert_eq!(view.slots_taken, 0);
    assert_eq!(view.limit, crate::models::BOARD_MAX_ORCHESTRATORS);
    assert_eq!(view.waiting, 0);
}

// obligation: rule-success.OpenBoardDecisions
#[tokio::test]
async fn inbox_key_reaches_only_the_requested_pane_and_survives_repeat_reads() {
    let state = test_state().await;
    let read = |pane: &str| {
        crate::mcp::handlers::handle_board_pane_view(
            axum::extract::State(state.clone()),
            axum::Json(crate::hooks::wire::BoardPaneViewRequest {
                pane: Some(pane.into()),
            }),
        )
    };
    state
        .decisions_requests
        .request(None, crate::models::test_pane_id("%2"));
    let first = read("%2").await.unwrap().0.decisions_request.unwrap();
    assert_eq!(
        read("%2").await.unwrap().0.decisions_request,
        Some(first.clone())
    );
    assert!(read("%3").await.unwrap().0.decisions_request.is_none());
    state
        .decisions_requests
        .request(None, crate::models::test_pane_id("%2"));
    assert_ne!(
        read("%2").await.unwrap().0.decisions_request.unwrap(),
        first
    );
}
