//! The board orchestrator manages this machine's epic orchestrators over
//! MCP (`mcp-task-tools.allium: SetOrchestratorSwitchViaMcp`,
//! `RestartOrchestratorViaMcp`; `board-orchestrator.allium:
//! BoardOrchestratorSwitchesOn`, `BoardOrchestratorSwitchesOff`,
//! `BoardOrchestratorRestartsAnOrchestrator`).

use super::*;
use crate::models::{CreateTaskRequest, EpicId};

async fn tool_as(
    state: &Arc<McpState>,
    name: &str,
    arguments: Value,
    identity: CallerIdentity,
) -> JsonRpcResponse {
    call_as(
        state,
        "tools/call",
        Some(json!({ "name": name, "arguments": arguments })),
        identity,
    )
    .await
}

async fn board(state: &Arc<McpState>) -> CallerIdentity {
    state.db.ensure_board_orchestrator().await.unwrap();
    let name = state
        .db
        .board_orchestrator_here()
        .await
        .unwrap()
        .expect("the row")
        .name;
    CallerIdentity::BoardOrchestrator(name)
}

fn text_of(resp: &JsonRpcResponse) -> String {
    assert!(!is_error(resp), "{}", error_message(resp));
    extract_response_text(resp)
}

/// An epic with one backlog task, so a switch of it needs a session.
async fn epic_with_work(state: &Arc<McpState>, title: &str) -> EpicId {
    let db = state.db_write();
    let epic = db.create_epic(title, "", None).await.unwrap().id;
    db.create_task(
        CreateTaskRequest {
            epic_id: Some(epic),
            ..CreateTaskRequest::fixture("open work", "/repo")
        },
        &crate::models::ChangeActor::Operator,
    )
    .await
    .unwrap();
    epic
}

async fn switch(
    state: &Arc<McpState>,
    who: &CallerIdentity,
    epic: EpicId,
    on: bool,
    restructure: bool,
) -> JsonRpcResponse {
    tool_as(
        state,
        "orchestrator-switch_set",
        json!({ "epic_id": epic.0, "on": on, "reason": "task 4 is ready", "restructure": restructure }),
        who.clone(),
    )
    .await
}

fn switched(orchestrations: &[crate::models::EpicOrchestration], epic: EpicId) -> bool {
    orchestrations.iter().any(|o| o.epic_id == epic)
}

#[tokio::test]
async fn only_the_board_orchestrator_switches() {
    let state = test_state().await;
    let epic = epic_with_work(&state, "E").await;

    let resp = switch(&state, &CallerIdentity::Session, epic, true, false).await;

    assert!(
        error_message(&resp).contains("only the board orchestrator calls orchestrator-switch_set"),
        "{}",
        error_message(&resp)
    );
    assert!(!switched(&state.db.list_epic_orchestrations().await, epic));
}

#[tokio::test]
async fn a_switch_on_with_a_free_slot_switches_and_logs_its_reason() {
    let state = test_state().await;
    let who = board(&state).await;
    let epic = epic_with_work(&state, "E").await;

    let reply = text_of(&switch(&state, &who, epic, true, false).await);

    assert!(reply.contains(&format!("epic {} on", epic.0)), "{reply}");
    assert!(switched(&state.db.list_epic_orchestrations().await, epic));
    let log = state.db.board_log_here().await;
    assert!(
        log.iter()
            .any(|e| e.epic_id == Some(epic) && e.text == "task 4 is ready"),
        "{log:?}"
    );
    let read = text_of(&tool_as(&state, "board-orchestrator_read", json!({}), who).await);
    assert!(read.contains("1 of 4 slots taken"), "{read}");
}

/// B18: the switches that need a session fill the limit; the next
/// switch-on raises the limit-full item once.
#[tokio::test]
async fn a_full_limit_raises_the_limit_full_item_once() {
    let state = test_state().await;
    let who = board(&state).await;
    for i in 0..crate::models::BOARD_MAX_ORCHESTRATORS {
        let epic = epic_with_work(&state, &format!("E{i}")).await;
        text_of(&switch(&state, &who, epic, true, false).await);
    }
    let fifth = epic_with_work(&state, "Fifth").await;

    let reply = text_of(&switch(&state, &who, fifth, true, false).await);
    assert!(reply.starts_with("Raised item #"), "{reply}");
    assert!(
        reply.contains(&format!(
            "limit full: no slot to switch on the orchestrator of epic #{} (Fifth)",
            fifth.0
        )),
        "{reply}"
    );
    assert!(!switched(&state.db.list_epic_orchestrations().await, fifth));

    let again = text_of(&switch(&state, &who, fifth, true, false).await);
    assert!(again.contains("already waits for the operator"), "{again}");
}

#[tokio::test]
async fn a_hidden_epic_is_refused() {
    let state = test_state().await;
    let who = board(&state).await;
    let epic = epic_with_work(&state, "E").await;
    state
        .db
        .set_setting_string(crate::models::HIDDEN_EPICS_KEY, &format!("[{}]", epic.0))
        .await
        .unwrap();

    let resp = switch(&state, &who, epic, true, false).await;

    assert!(
        error_message(&resp).contains(&format!("epic {} is hidden on this machine", epic.0)),
        "{}",
        error_message(&resp)
    );
}

#[tokio::test]
async fn an_unfinished_epic_goes_off_only_as_a_restructuring_move() {
    let state = test_state().await;
    let who = board(&state).await;
    let epic = epic_with_work(&state, "E").await;
    text_of(&switch(&state, &who, epic, true, false).await);

    let refused = switch(&state, &who, epic, false, false).await;
    assert!(
        error_message(&refused).contains("not finished"),
        "{}",
        error_message(&refused)
    );

    let reply = text_of(&switch(&state, &who, epic, false, true).await);
    assert!(reply.contains(&format!("epic {} off", epic.0)), "{reply}");
    assert!(!switched(&state.db.list_epic_orchestrations().await, epic));
}

/// B24: the keeps-dying item resolves through waiting-item_resolve once
/// the orchestrator completed a turn after the board orchestrator's restart.
#[tokio::test]
async fn the_board_orchestrator_resolves_the_keeps_dying_item_after_a_turn() {
    let state = test_state().await;
    let who = board(&state).await;
    let epic = epic_with_work(&state, "E").await;
    text_of(&switch(&state, &who, epic, true, false).await);
    let host = crate::store::HostStore::host_id(&*state.db).to_string();
    let db = state.db_write();
    db.ensure_orchestrator(epic, &host).await.unwrap();
    let o = state.db.list_orchestrators().await.remove(0);
    for _ in 0..2 {
        db.start_orchestrator_session(o.id, &host, false)
            .await
            .unwrap();
        db.end_orchestrator_session(o.id, &host, true)
            .await
            .unwrap();
    }
    db.raise_orchestrator_down_item(o.id, &host).await.unwrap();
    let item = state
        .db
        .list_waiting_items()
        .await
        .into_iter()
        .find(|i| i.epic_id == Some(epic))
        .expect("the keeps-dying item")
        .id;
    let resolve = |who: CallerIdentity| {
        let state = state.clone();
        async move {
            tool_as(
                &state,
                "waiting-item_resolve",
                json!({ "waiting_item_id": item }),
                who,
            )
            .await
        }
    };

    let refused = resolve(who.clone()).await;
    assert!(
        error_message(&refused).contains("you did not restart"),
        "{}",
        error_message(&refused)
    );
    text_of(
        &tool_as(
            &state,
            "orchestrator_restart",
            json!({ "epic_id": epic.0 }),
            who.clone(),
        )
        .await,
    );
    let refused = resolve(who.clone()).await;
    assert!(
        error_message(&refused).contains("has completed no turn since you restarted it"),
        "{}",
        error_message(&refused)
    );
    db.start_orchestrator_session(o.id, &host, false)
        .await
        .unwrap();
    db.orchestrator_turn_completed(&o.name).await.unwrap();

    let reply = text_of(&resolve(who).await);
    assert!(reply.contains("works again"), "{reply}");
    assert!(!state
        .db
        .list_waiting_items()
        .await
        .iter()
        .any(|i| i.id == item && i.is_open()));
}

/// After a second death the restart is refused and the keeps-dying item
/// goes on to the operator, notified at the pass-on.
#[tokio::test]
async fn after_a_second_death_the_board_orchestrator_passes_the_item_on() {
    let state = test_state().await;
    let who = board(&state).await;
    let epic = epic_with_work(&state, "E").await;
    text_of(&switch(&state, &who, epic, true, false).await);
    let host = crate::store::HostStore::host_id(&*state.db).to_string();
    let db = state.db_write();
    db.ensure_orchestrator(epic, &host).await.unwrap();
    let id = state.db.list_orchestrators().await[0].id;
    let die_twice = || async {
        for _ in 0..2 {
            db.start_orchestrator_session(id, &host, false)
                .await
                .unwrap();
            db.end_orchestrator_session(id, &host, true).await.unwrap();
        }
    };
    die_twice().await;
    db.raise_orchestrator_down_item(id, &host).await.unwrap();
    let item = state
        .db
        .list_waiting_items()
        .await
        .into_iter()
        .find(|i| i.is_keeps_dying_item())
        .expect("the keeps-dying item");
    assert!(item.notified_at.is_none(), "the board orchestrator is up");
    let restart = || {
        tool_as(
            &state,
            "orchestrator_restart",
            json!({ "epic_id": epic.0 }),
            who.clone(),
        )
    };
    text_of(&restart().await);
    db.start_orchestrator_session(id, &host, false)
        .await
        .unwrap();
    db.end_orchestrator_session(id, &host, true).await.unwrap();

    let refused = restart().await;
    assert!(
        error_message(&refused).contains("once already"),
        "{}",
        error_message(&refused)
    );
    text_of(
        &tool_as(
            &state,
            "waiting-item_pass",
            json!({ "waiting_item_id": item.id, "reason": "it died again after my restart" }),
            who,
        )
        .await,
    );
    let passed = state
        .db
        .list_waiting_items()
        .await
        .into_iter()
        .find(|i| i.id == item.id)
        .expect("the item");
    assert!(passed.notified_at.is_some(), "{passed:?}");
}

#[test]
fn the_keeps_dying_about_is_the_stores() {
    assert_eq!(
        crate::models::KEEPS_DYING_ABOUT,
        dispatch_spacetime_module::DOWN_ABOUT
    );
}

#[tokio::test]
async fn a_blank_reason_is_refused() {
    let state = test_state().await;
    let who = board(&state).await;
    let epic = epic_with_work(&state, "E").await;

    let resp = tool_as(
        &state,
        "orchestrator-switch_set",
        json!({ "epic_id": epic.0, "on": true, "reason": "  " }),
        who,
    )
    .await;

    assert!(
        error_message(&resp).contains("gives a reason for each switch"),
        "{}",
        error_message(&resp)
    );
    assert!(!switched(&state.db.list_epic_orchestrations().await, epic));
}

#[tokio::test]
async fn a_restructure_flag_on_a_switch_on_is_refused() {
    let state = test_state().await;
    let who = board(&state).await;
    let epic = epic_with_work(&state, "E").await;

    let resp = switch(&state, &who, epic, true, true).await;

    assert!(error_message(&resp).contains("restructure is for a switch-off only"));
}

/// B10: the board orchestrator's restart of a keeps-dying orchestrator is
/// its restart once more, and a second one is refused.
#[tokio::test]
async fn the_board_orchestrators_restart_is_once_more() {
    let state = test_state().await;
    let who = board(&state).await;
    let epic = epic_with_work(&state, "E").await;
    text_of(&switch(&state, &who, epic, true, false).await);
    let host = crate::store::HostStore::host_id(&*state.db).to_string();
    let db = state.db_write();
    db.ensure_orchestrator(epic, &host).await.unwrap();
    let id = state.db.list_orchestrators().await[0].id;
    for _ in 0..2 {
        db.start_orchestrator_session(id, &host, false)
            .await
            .unwrap();
        db.end_orchestrator_session(id, &host, true).await.unwrap();
    }

    let reply = text_of(
        &tool_as(
            &state,
            "orchestrator_restart",
            json!({ "epic_id": epic.0 }),
            who.clone(),
        )
        .await,
    );
    assert!(reply.contains("once more"), "{reply}");
    let log = state.db.board_log_here().await;
    assert!(
        log.iter().any(|e| e.text == "restarted once more"),
        "{log:?}"
    );

    db.start_orchestrator_session(id, &host, false)
        .await
        .unwrap();
    db.end_orchestrator_session(id, &host, true).await.unwrap();
    let refused = tool_as(
        &state,
        "orchestrator_restart",
        json!({ "epic_id": epic.0 }),
        who,
    )
    .await;
    assert!(
        error_message(&refused).contains("once already"),
        "{}",
        error_message(&refused)
    );
}
