//! The orchestrator switch and the ready mark over MCP
//! (`mcp-task-tools.allium`: UpdateTaskViaMcp, CreateTaskViaMcp,
//! GetTaskViaMcp, ListTasksViaMcp `ready`; `epics.allium`: UpdateEpicViaMcp,
//! GetEpicViaMcp, the orchestrator arguments).

use super::*;
use crate::models::{EpicId, Orchestrator, ReadyMarker, StartRule, TaskId, TaskModel};

async fn tool(state: &Arc<McpState>, name: &str, arguments: Value) -> JsonRpcResponse {
    call(
        state,
        "tools/call",
        Some(json!({ "name": name, "arguments": arguments })),
    )
    .await
}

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

fn ok_text(resp: &JsonRpcResponse) -> String {
    assert!(!is_error(resp), "{}", error_message(resp));
    extract_response_text(resp)
}

async fn epic(state: &Arc<McpState>, title: &str, parent: Option<EpicId>) -> EpicId {
    state
        .db_write()
        .create_epic(title, "", parent)
        .await
        .unwrap()
        .id
}

async fn task_in(state: &Arc<McpState>, epic: EpicId, extra: Value) -> TaskId {
    let mut arguments = json!({ "title": "T", "repo_path": "/repo", "epic_id": epic });
    arguments
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    ok_text(&tool(state, "task_create", arguments).await);
    state
        .db
        .list_all()
        .await
        .into_iter()
        .map(|t| t.id)
        .max()
        .unwrap()
}

async fn detail(state: &Arc<McpState>, task: TaskId) -> String {
    ok_text(&tool(state, "task_search", json!({ "task_id": task })).await)
}

async fn epic_detail(state: &Arc<McpState>, epic: EpicId) -> String {
    ok_text(&tool(state, "epic_search", json!({ "epic_id": epic })).await)
}

async fn agent_name(state: &Arc<McpState>, task: TaskId) -> String {
    let agents = state.db.list_agents().await;
    crate::models::display_agent(agents.iter().filter(|a| a.task_id == task))
        .unwrap()
        .name
        .clone()
}

// -- the ready argument --------------------------------------------------------

#[test]
fn create_and_update_advertise_a_boolean_ready() {
    for name in ["task_create", "task_update"] {
        let def = tool_def(name);
        assert_eq!(
            def["inputSchema"]["properties"]["ready"]["type"], "boolean",
            "{name}"
        );
    }
}

/// orchestrators.allium: TaskAgentUnderAnOrchestrator, MarksReadyOnlyWhatIsWanted.
#[test]
fn the_ready_argument_says_to_mark_only_what_is_wanted() {
    for name in ["task_create", "task_update"] {
        let def = tool_def(name);
        let text = def["inputSchema"]["properties"]["ready"]["description"]
            .as_str()
            .unwrap();
        for needle in [
            "the operator asked for it, or it is a step of the epic's plan",
            "A new idea or a side finding is not marked ready",
        ] {
            assert!(
                text.contains(needle),
                "{name}: missing {needle:?} in {text}"
            );
        }
    }
}

#[tokio::test]
async fn a_new_task_is_not_ready_unless_asked() {
    let state = test_state().await;
    let e = epic(&state, "E", None).await;
    let task = task_in(&state, e, json!({})).await;

    assert!(state.db.ready_mark(task).await.unwrap().is_none());
    assert!(detail(&state, task).await.contains("\nReady: no"));
}

#[tokio::test]
async fn a_session_marks_a_new_task_ready_as_the_operator() {
    let state = test_state().await;
    let e = epic(&state, "E", None).await;
    let task = task_in(&state, e, json!({ "ready": true })).await;

    let mark = state.db.ready_mark(task).await.unwrap().expect("marked");
    assert_eq!(mark.marked_by, ReadyMarker::Operator);
    assert_eq!(mark.agent_name, None);
    assert!(detail(&state, task)
        .await
        .contains("\nReady: yes (marked by the operator)"));
    let rows = ok_text(&tool(&state, "task_search", json!({})).await);
    assert!(rows.contains("T ready"), "{rows}");
}

#[tokio::test]
async fn an_agent_marks_a_task_ready_under_its_own_name_and_clears_it() {
    let state = test_state().await;
    let e = epic(&state, "E", None).await;
    state
        .db_write()
        .switch_orchestrator_on(e, Some(StartRule::MarkedOnly), None)
        .await
        .unwrap();
    let caller = task_in(&state, e, json!({})).await;
    let task = task_in(&state, e, json!({ "title": "other" })).await;
    let name = agent_name(&state, caller).await;

    let set = tool_as(
        &state,
        "task_update",
        json!({ "task_ids": [task], "ready": true }),
        CallerIdentity::Task(caller),
    )
    .await;
    assert!(ok_text(&set).contains("ready"), "{}", ok_text(&set));
    let mark = state.db.ready_mark(task).await.unwrap().expect("marked");
    assert_eq!(mark.marked_by, ReadyMarker::Agent);
    assert_eq!(mark.agent_name.as_deref(), Some(name.as_str()));
    assert!(detail(&state, task)
        .await
        .contains(&format!("\nReady: yes (marked by agent {name})")));

    ok_text(
        &tool(
            &state,
            "task_update",
            json!({ "task_ids": [task], "ready": false }),
        )
        .await,
    );
    assert!(state.db.ready_mark(task).await.unwrap().is_none());
}

#[tokio::test]
async fn a_ready_only_call_leaves_updated_at_alone() {
    let state = test_state().await;
    let e = epic(&state, "E", None).await;
    let task = task_in(&state, e, json!({})).await;
    let before = state.db.get_task(task).await.unwrap().unwrap().updated_at;

    ok_text(
        &tool(
            &state,
            "task_update",
            json!({ "task_ids": [task], "ready": true }),
        )
        .await,
    );

    assert_eq!(
        state.db.get_task(task).await.unwrap().unwrap().updated_at,
        before
    );
}

#[tokio::test]
async fn ready_on_a_task_leaving_backlog_is_refused_before_any_write() {
    let state = test_state().await;
    let e = epic(&state, "E", None).await;
    let task = task_in(&state, e, json!({})).await;

    let resp = tool(
        &state,
        "task_update",
        json!({ "task_ids": [task], "status": "review", "ready": true }),
    )
    .await;
    assert!(is_error(&resp));
    assert!(
        error_message(&resp).contains("backlog"),
        "{}",
        error_message(&resp)
    );
    assert_eq!(
        state.db.get_task(task).await.unwrap().unwrap().status,
        crate::models::TaskStatus::Backlog
    );
    assert!(state.db.ready_mark(task).await.unwrap().is_none());
}

#[tokio::test]
async fn ready_on_a_task_outside_backlog_is_refused() {
    let state = test_state().await;
    let e = epic(&state, "E", None).await;
    let task = task_in(&state, e, json!({})).await;
    ok_text(
        &tool(
            &state,
            "task_update",
            json!({ "task_ids": [task], "status": "review" }),
        )
        .await,
    );

    let resp = tool(
        &state,
        "task_update",
        json!({ "task_ids": [task], "ready": true }),
    )
    .await;
    assert!(is_error(&resp));
    assert!(state.db.ready_mark(task).await.unwrap().is_none());
    assert!(!detail(&state, task).await.contains("Ready:"));
}

#[tokio::test]
async fn moving_back_to_backlog_and_marking_ready_is_one_call() {
    let state = test_state().await;
    let e = epic(&state, "E", None).await;
    let task = task_in(&state, e, json!({})).await;
    ok_text(
        &tool(
            &state,
            "task_update",
            json!({ "task_ids": [task], "status": "review" }),
        )
        .await,
    );

    ok_text(
        &tool(
            &state,
            "task_update",
            json!({ "task_ids": [task], "status": "backlog", "ready": true }),
        )
        .await,
    );
    assert!(state.db.ready_mark(task).await.unwrap().is_some());
}

#[tokio::test]
async fn ready_cannot_travel_with_status_done() {
    let state = test_state().await;
    let e = epic(&state, "E", None).await;
    let task = task_in(&state, e, json!({})).await;

    let resp = tool(
        &state,
        "task_update",
        json!({ "task_ids": [task], "status": "done", "ready": false }),
    )
    .await;
    assert!(is_error(&resp));
    assert!(
        error_message(&resp).contains("ready"),
        "{}",
        error_message(&resp)
    );
}

// -- the orchestrator arguments ------------------------------------------------

#[test]
fn epic_update_advertises_the_orchestrator_arguments() {
    let props = &tool_def("epic_update")["inputSchema"]["properties"];
    assert_eq!(props["orchestrator"]["type"], "boolean");
    assert_eq!(
        props["start_rule"]["enum"],
        json!(["marked_only", "may_mark_ready"])
    );
    assert_eq!(props["max_parallel"]["type"], "integer");
}

// obligation: rule-success.SwitchOrchestratorOn
#[tokio::test]
async fn switching_on_takes_the_defaults_and_the_read_shows_them() {
    let state = test_state().await;
    let e = epic(&state, "E", None).await;

    let reply = ok_text(
        &tool(
            &state,
            "epic_update",
            json!({ "epic_id": e, "orchestrator": true }),
        )
        .await,
    );
    assert!(reply.contains("orchestrator"), "{reply}");

    let on = state.db.epic_orchestration(e).await.unwrap().expect("on");
    assert_eq!(on.start_rule, StartRule::MayMarkReady);
    assert_eq!(on.max_parallel, None);
    assert!(epic_detail(&state, e)
        .await
        .contains("\nOrchestrator: on, start rule may_mark_ready, limit 3 (default)"));
}

#[tokio::test]
async fn switching_on_with_settings_and_changing_them() {
    let state = test_state().await;
    let e = epic(&state, "E", None).await;
    ok_text(
        &tool(
            &state,
            "epic_update",
            json!({ "epic_id": e, "orchestrator": true, "start_rule": "marked_only", "max_parallel": 2 }),
        )
        .await,
    );
    assert!(epic_detail(&state, e)
        .await
        .contains("\nOrchestrator: on, start rule marked_only, limit 2"));

    ok_text(
        &tool(
            &state,
            "epic_update",
            json!({ "epic_id": e, "max_parallel": 5 }),
        )
        .await,
    );
    let on = state.db.epic_orchestration(e).await.unwrap().unwrap();
    assert_eq!(
        (on.start_rule, on.max_parallel),
        (StartRule::MarkedOnly, Some(5))
    );
}

#[tokio::test]
async fn settings_on_an_epic_that_is_off_are_refused() {
    let state = test_state().await;
    let e = epic(&state, "E", None).await;
    let resp = tool(
        &state,
        "epic_update",
        json!({ "epic_id": e, "start_rule": "may_mark_ready" }),
    )
    .await;
    assert!(is_error(&resp));
    assert!(
        error_message(&resp).contains("has no orchestrator"),
        "{}",
        error_message(&resp)
    );
}

#[tokio::test]
async fn switching_on_twice_is_refused_with_the_stores_wording() {
    let state = test_state().await;
    let e = epic(&state, "E", None).await;
    ok_text(
        &tool(
            &state,
            "epic_update",
            json!({ "epic_id": e, "orchestrator": true }),
        )
        .await,
    );
    let resp = tool(
        &state,
        "epic_update",
        json!({ "epic_id": e, "orchestrator": true }),
    )
    .await;
    assert!(
        error_message(&resp).contains("already has an orchestrator"),
        "{}",
        error_message(&resp)
    );
}

#[tokio::test]
async fn a_limit_below_one_is_refused() {
    let state = test_state().await;
    let e = epic(&state, "E", None).await;
    let resp = tool(
        &state,
        "epic_update",
        json!({ "epic_id": e, "orchestrator": true, "max_parallel": 0 }),
    )
    .await;
    assert!(is_error(&resp));
    assert!(state.db.epic_orchestration(e).await.unwrap().is_none());
}

#[tokio::test]
async fn switching_off_removes_the_switch_and_takes_no_settings() {
    let state = test_state().await;
    let e = epic(&state, "E", None).await;
    ok_text(
        &tool(
            &state,
            "epic_update",
            json!({ "epic_id": e, "orchestrator": true }),
        )
        .await,
    );

    let mixed = tool(
        &state,
        "epic_update",
        json!({ "epic_id": e, "orchestrator": false, "max_parallel": 2 }),
    )
    .await;
    assert!(is_error(&mixed));
    assert!(state.db.epic_orchestration(e).await.unwrap().is_some());

    ok_text(
        &tool(
            &state,
            "epic_update",
            json!({ "epic_id": e, "orchestrator": false }),
        )
        .await,
    );
    assert!(state.db.epic_orchestration(e).await.unwrap().is_none());
    assert!(!epic_detail(&state, e).await.contains("Orchestrator:"));
}

#[tokio::test]
async fn the_orchestrator_arguments_go_in_a_call_of_their_own() {
    let state = test_state().await;
    let e = epic(&state, "E", None).await;
    let resp = tool(
        &state,
        "epic_update",
        json!({ "epic_id": e, "orchestrator": true, "title": "renamed" }),
    )
    .await;
    assert!(is_error(&resp));
    assert!(
        error_message(&resp).contains("the orchestrator arguments go in a call of their own"),
        "{}",
        error_message(&resp)
    );
    assert!(state.db.epic_orchestration(e).await.unwrap().is_none());
    assert_eq!(state.db.get_epic(e).await.unwrap().unwrap().title, "E");
}

#[tokio::test]
async fn a_covered_epic_and_task_name_the_epic_that_orchestrates_them() {
    let state = test_state().await;
    let root = epic(&state, "Root", None).await;
    let child = epic(&state, "Child", Some(root)).await;
    let task = task_in(&state, child, json!({})).await;
    ok_text(
        &tool(
            &state,
            "epic_update",
            json!({ "epic_id": root, "orchestrator": true, "start_rule": "may_mark_ready" }),
        )
        .await,
    );

    assert!(epic_detail(&state, child)
        .await
        .contains(&format!("\nOrchestrator: covered by epic {} (Root)", root)));
    let text = detail(&state, task).await;
    assert!(
        text.contains(&format!("\nOrchestrated by: epic {} (Root)", root)),
        "{text}"
    );
    assert!(text.contains("\nReady: no\n"), "{text}");
}

#[tokio::test]
async fn a_move_under_an_orchestrated_epic_names_the_switch_it_turned_off() {
    let state = test_state().await;
    let above = epic(&state, "Above", None).await;
    let moved = epic(&state, "Moved", None).await;
    for e in [above, moved] {
        ok_text(
            &tool(
                &state,
                "epic_update",
                json!({ "epic_id": e, "orchestrator": true }),
            )
            .await,
        );
    }

    let reply = ok_text(
        &tool(
            &state,
            "epic_update",
            json!({ "epic_id": moved, "parent_epic_id": above }),
        )
        .await,
    );
    assert!(
        reply.contains(&format!(
            "Switched off the orchestrator of epic {} (Moved): epic {} above it has one.",
            moved, above
        )),
        "{reply}"
    );
    assert!(state.db.epic_orchestration(moved).await.unwrap().is_none());
}

// -- one switch per epic, whatever host its row names (orchestrators.allium, O3)

/// A state over an in-memory store the test keeps, to seed a switch whose
/// row names another host.
fn state_with_store() -> (Arc<McpState>, Arc<Store>) {
    let store = Arc::new(Store::open_in_memory().unwrap());
    let runner: Arc<dyn ProcessRunner> =
        Arc::new(MockProcessRunner::new(vec![]).with_no_default_branch());
    let (state, _) = state_over(store.clone(), runner, None, None, None);
    (state, store)
}

async fn switched(state: &Arc<McpState>) -> Vec<EpicId> {
    let mut all: Vec<_> = state
        .db
        .list_epic_orchestrations()
        .await
        .into_iter()
        .map(|o| o.epic_id)
        .collect();
    all.sort();
    all
}

#[tokio::test]
async fn a_switch_whose_row_names_another_host_is_shown_and_turned_here() {
    let (state, store) = state_with_store();
    let e = epic(&state, "E", None).await;
    store.seed_foreign_switch(e, "host-b").await;

    assert!(state.db.epic_orchestration(e).await.unwrap().is_some());
    assert!(epic_detail(&state, e).await.contains("Orchestrator:"));
    let board = crate::store::BoardReads::orchestration_board(&*store).await;
    assert_eq!(board.orchestrations.len(), 1, "{board:?}");
    ok_text(
        &tool(
            &state,
            "epic_update",
            json!({ "epic_id": e, "orchestrator": false }),
        )
        .await,
    );
    assert!(switched(&state).await.is_empty());
}

#[tokio::test]
async fn a_move_turns_off_a_switch_whatever_host_its_row_names() {
    let (state, store) = state_with_store();
    let above = epic(&state, "Above", None).await;
    let moved = epic(&state, "Moved", None).await;
    ok_text(
        &tool(
            &state,
            "epic_update",
            json!({ "epic_id": above, "orchestrator": true }),
        )
        .await,
    );
    store.seed_foreign_switch(moved, "host-b").await;

    let reply = ok_text(
        &tool(
            &state,
            "epic_update",
            json!({ "epic_id": moved, "parent_epic_id": above }),
        )
        .await,
    );
    assert!(
        reply.contains(&format!(
            "Switched off the orchestrator of epic {} (Moved): epic {} above it has one.",
            moved, above
        )),
        "{reply}"
    );
    assert_eq!(switched(&state).await, vec![above]);
}

#[tokio::test]
async fn the_epics_read_shows_its_memory_whatever_host_the_rows_name() {
    let (state, store) = state_with_store();
    let e = epic(&state, "E", None).await;
    store.seed_foreign_switch(e, "host-b").await;
    let db = state.db_write();
    db.ensure_orchestrator(e).await.unwrap();
    let theirs = state
        .db
        .list_orchestrators()
        .await
        .into_iter()
        .find(|o| o.epic_id == e)
        .unwrap()
        .name;
    db.write_epic_note(&theirs, None, "their fact")
        .await
        .unwrap();
    let task = task_in(&state, e, json!({})).await;
    let option = |label: &str, recommended| crate::models::ItemOption {
        label: label.into(),
        leads_to: "x".into(),
        recommended,
    };
    db.raise_waiting_item(
        &theirs,
        Some(task),
        "their question",
        "nothing",
        &[option("yes", true), option("no", false)],
    )
    .await
    .unwrap();
    db.record_orchestrator_answer(&theirs, task, "rebase?", "their answer", "why")
        .await
        .unwrap();

    let read = epic_detail(&state, e).await;
    let their_line = format!("Orchestrator {theirs}: ");
    for shown in ["their fact", "their question", their_line.as_str()] {
        assert!(read.contains(shown), "{shown}: {read}");
    }
    let log = ok_text(&tool(&state, "orchestrator-log_search", json!({ "epic_id": e })).await);
    assert!(log.contains("their answer"), "{log}");
    let board = crate::store::BoardReads::orchestration_board(&*store).await;
    assert_eq!(board.open_items.len(), 1, "{board:?}");
}

// -- refusals the handler owns -------------------------------------------------

#[tokio::test]
async fn an_agent_with_no_name_cannot_mark_and_nothing_is_written() {
    let state = test_state().await;
    let e = epic(&state, "E", None).await;
    let task = task_in(&state, e, json!({})).await;

    let resp = tool_as(
        &state,
        "task_update",
        json!({ "task_ids": [task], "title": "renamed", "ready": true }),
        CallerIdentity::Task(TaskId(9999)),
    )
    .await;
    assert!(is_error(&resp));
    assert!(
        error_message(&resp).contains("no agent name"),
        "{}",
        error_message(&resp)
    );
    assert!(state.db.ready_mark(task).await.unwrap().is_none());
    assert_eq!(state.db.get_task(task).await.unwrap().unwrap().title, "T");
}

/// The real task service, with `mark_task_ready` refused as the store would
/// refuse it after the fields have landed.
struct RefusesTheMark(Arc<dyn crate::service::TaskServiceApi>);

#[async_trait::async_trait]
impl crate::service::TaskServiceApiStub for RefusesTheMark {
    async fn update_task(
        &self,
        params: crate::service::UpdateTaskParams,
        actor: &crate::models::ChangeActor,
    ) -> Result<crate::service::UpdateTaskResult, crate::service::ServiceError> {
        self.0.update_task(params, actor).await
    }
    async fn create_task(
        &self,
        params: crate::service::CreateTaskParams,
        actor: &crate::models::ChangeActor,
    ) -> Result<TaskId, crate::service::ServiceError> {
        self.0.create_task(params, actor).await
    }
    async fn get_task(
        &self,
        id: TaskId,
    ) -> Result<crate::models::Task, crate::service::ServiceError> {
        self.0.get_task(id).await
    }
    async fn mark_task_ready(
        &self,
        _: TaskId,
        _: ReadyMarker,
        _: Option<&str>,
    ) -> Result<(), crate::service::ServiceError> {
        Err(crate::service::ServiceError::Validation(
            "only a backlog task can be marked ready".into(),
        ))
    }
}

crate::task_service_api!(service_api_stub_bridge, RefusesTheMark);

async fn state_refusing_the_mark() -> Arc<McpState> {
    let real = test_state().await;
    let (state, _) = state_over(
        real.db_write().clone(),
        Arc::new(crate::process::MockProcessRunner::new(vec![]).with_no_default_branch()),
        None,
        Some(Arc::new(RefusesTheMark(real.task_svc.clone()))),
        None,
    );
    state
}

#[tokio::test]
async fn a_refused_mark_after_the_fields_says_the_fields_landed() {
    let state = state_refusing_the_mark().await;
    let e = epic(&state, "E", None).await;
    let task = task_in(&state, e, json!({})).await;

    let resp = tool(
        &state,
        "task_update",
        json!({ "task_ids": [task], "title": "renamed", "ready": true }),
    )
    .await;
    assert!(is_error(&resp));
    let message = error_message(&resp);
    assert!(
        message.contains("the fields were written (title), but the ready mark was not"),
        "{message}"
    );
    assert_eq!(
        state.db.get_task(task).await.unwrap().unwrap().title,
        "renamed"
    );
}

#[tokio::test]
async fn a_refused_mark_after_creation_names_the_created_task() {
    let state = state_refusing_the_mark().await;
    let e = epic(&state, "E", None).await;

    let resp = tool(
        &state,
        "task_create",
        json!({ "title": "T", "repo_path": "/repo", "epic_id": e, "ready": true }),
    )
    .await;
    assert!(is_error(&resp));
    assert!(
        error_message(&resp).contains("was created, but not marked ready"),
        "{}",
        error_message(&resp)
    );
    assert_eq!(state.db.list_all().await.len(), 1);
}

// -- the orchestrator's name and identity (OrchestratorIdentity) ---------------

async fn orchestrator_of(state: &Arc<McpState>, epic: EpicId) -> String {
    state
        .db_write()
        .switch_orchestrator_on(epic, None, None)
        .await
        .unwrap();
    state.db.ensure_orchestrator(epic).await.unwrap();
    state
        .db
        .list_orchestrators()
        .await
        .into_iter()
        .find(|o| o.epic_id == epic)
        .unwrap()
        .name
}

#[tokio::test]
async fn orchestrator_names_are_neither_task_nor_epic_ids() {
    let state = test_state().await;
    let e = epic(&state, "Orchestrated", None).await;
    let name = orchestrator_of(&state, e).await;
    for (op, key) in [("epic_search", "epic_id"), ("task_search", "task_id")] {
        let response = tool(&state, op, json!({key:name})).await;
        assert_error(&response, "UUIDv7");
    }
}

// obligation: rule-failure.DispatchTaskViaMcp.2
// obligation: rule-failure.OrchestratorStartsATask.3
// obligation: rule-success.DispatchTaskViaMcp
// obligation: rule-success.OrchestratorStartsATask
#[tokio::test]
async fn start_rules_always_require_a_real_mark() {
    for board in [false, true] {
        for rule in ["marked_only", "may_mark_ready"] {
            let mut state = test_state().await;
            Arc::get_mut(&mut state).unwrap().dispatch_task_wait_cap = std::time::Duration::ZERO;
            let root = epic(&state, "root", None).await;
            let child = epic(&state, "child", Some(root)).await;
            let name = orchestrator_of(&state, root).await;
            ok_text(
                &tool(
                    &state,
                    "epic_update",
                    json!({"epic_id": root, "start_rule": rule}),
                )
                .await,
            );
            let task = task_in(&state, child, json!({})).await;
            let mut args = json!({"task_id": task});
            let caller = if board {
                CallerIdentity::BoardOrchestrator(board_orchestrator(&state).await)
            } else {
                args["reason"] = json!("next step");
                as_orchestrator(&name)
            };
            let start = || tool_as(&state, "task_dispatch", args.clone(), caller.clone());
            assert_error(&start().await, "not marked ready");
            assert!(state.db.dispatch_requests().await.is_empty());
            assert!(state.db.orchestrator_log_of_epic(root).await.is_empty());
            ok_text(
                &tool(
                    &state,
                    "task_update",
                    json!({"task_ids":[task], "ready":true}),
                )
                .await,
            );
            ok_text(&start().await);
            assert!(state.db.ready_mark(task).await.unwrap().is_none());
        }
    }
}

// obligation: rule-failure.UpdateTaskViaMcp.9
// obligation: rule-failure.CreateTaskViaMcp.1
// obligation: rule-success.UpdateTaskViaMcp
// obligation: rule-success.CreateTaskViaMcp
#[tokio::test]
async fn start_rules_guard_both_marking_tools_before_any_write() {
    let state = test_state().await;
    let root = epic(&state, "root", None).await;
    let child = epic(&state, "child", Some(root)).await;
    let outside = epic(&state, "outside", None).await;
    let name = orchestrator_of(&state, root).await;
    let board = board_orchestrator(&state).await;
    let task = task_in(&state, outside, json!({})).await;
    let create = |caller, epic| {
        tool_as(
            &state,
            "task_create",
            json!({
                "title":"step","repo_path":"/repo","epic_id":epic,"ready":true
            }),
            caller,
        )
    };
    let mark = |caller, epic| {
        tool_as(
            &state,
            "task_update",
            json!({
                "task_ids":[task],"epic_id":epic,"ready":true
            }),
            caller,
        )
    };
    let callers = [
        as_orchestrator(&name),
        CallerIdentity::BoardOrchestrator(board),
    ];
    ok_text(
        &tool(
            &state,
            "epic_update",
            json!({"epic_id":root,"start_rule":"marked_only"}),
        )
        .await,
    );
    let settings = json!({"epic_id": root, "start_rule":"may_mark_ready"});
    assert_error(
        &tool_as(&state, "epic_update", settings.clone(), callers[0].clone()).await,
        "start_rule",
    );
    for caller in &callers {
        assert_error(&create(caller.clone(), child).await, "marked_only");
        assert_error(&mark(caller.clone(), child).await, "marked_only");
    }
    assert_eq!(state.db.list_all().await.len(), 1);
    assert_eq!(
        state.task_svc.get_task(task).await.unwrap().epic_id,
        Some(outside)
    );
    for caller in &callers {
        ok_text(&tool(&state, "epic_update", settings.clone()).await);
        ok_text(&create(caller.clone(), child).await);
        ok_text(&mark(caller.clone(), child).await);
        assert!(state.db.ready_mark(task).await.unwrap().is_some());
        assert_error(&mark(caller.clone(), outside).await, "covering");
        assert_eq!(
            state.task_svc.get_task(task).await.unwrap().epic_id,
            Some(child)
        );
        ok_text(
            &tool(
                &state,
                "epic_update",
                json!({"epic_id":root,"start_rule":"marked_only"}),
            )
            .await,
        );
        assert_error(&mark(caller.clone(), child).await, "marked_only");
        assert!(state.db.ready_mark(task).await.unwrap().is_some());
        ok_text(
            &tool_as(
                &state,
                "task_update",
                json!({"task_ids":[task],"ready":false}),
                caller.clone(),
            )
            .await,
        );
    }
    ok_text(
        &tool(
            &state,
            "epic_update",
            json!({"epic_id":outside,"orchestrator":true,"start_rule":"may_mark_ready"}),
        )
        .await,
    );
    assert_error(&create(callers[0].clone(), outside).await, "own");
}

// obligation: rule-failure.UpdateTaskViaMcp.9
#[tokio::test]
async fn start_rules_follow_repo_group_routing_before_a_repo_edit() {
    let state = test_state().await;
    let root = epic(&state, "root", None).await;
    ok_text(
        &tool(
            &state,
            "epic_update",
            json!({"epic_id":root,"group_by_repo":true}),
        )
        .await,
    );
    let task = task_in(&state, root, json!({})).await;
    let group = state
        .task_svc
        .get_task(task)
        .await
        .unwrap()
        .epic_id
        .unwrap();
    let name = orchestrator_of(&state, group).await;
    ok_text(
        &tool(
            &state,
            "epic_update",
            json!({"epic_id":group,"start_rule":"may_mark_ready"}),
        )
        .await,
    );
    let caller = as_orchestrator(&name);
    ok_text(
        &tool_as(
            &state,
            "task_create",
            json!({"title":"next","repo_path":"/repo","epic_id":root,"ready":true}),
            caller.clone(),
        )
        .await,
    );
    let moved = tool_as(
        &state,
        "task_update",
        json!({"task_ids":[task],"repo_path":"/other","ready":true}),
        caller,
    )
    .await;
    assert_error(&moved, "covering");
    assert_eq!(
        state.task_svc.get_task(task).await.unwrap().repo_path,
        "/repo"
    );
}

/// mcp-task-tools.allium, UpdateTaskViaMcp's "Who marked it": an orchestrator
/// marks as an agent, under its own name.
#[tokio::test]
async fn an_orchestrators_ready_mark_names_it() {
    let state = test_state().await;
    let e = epic(&state, "Orchestrated", None).await;
    let name = orchestrator_of(&state, e).await;
    let task = task_in(&state, e, json!({})).await;

    ok_text(
        &tool_as(
            &state,
            "task_update",
            json!({ "task_ids": [task], "ready": true }),
            CallerIdentity::Orchestrator(name.clone()),
        )
        .await,
    );

    assert!(
        detail(&state, task)
            .await
            .contains(&format!("Ready: yes (marked by agent {name})")),
        "{}",
        detail(&state, task).await
    );
}

/// The caller's name must be an orchestrator's: a header carries any string.
#[tokio::test]
async fn a_ready_mark_from_an_unknown_orchestrator_is_refused() {
    let state = test_state().await;
    let e = epic(&state, "Orchestrated", None).await;
    let task = task_in(&state, e, json!({})).await;

    let resp = tool_as(
        &state,
        "task_update",
        json!({ "task_ids": [task], "ready": true }),
        CallerIdentity::Orchestrator("nobody".into()),
    )
    .await;

    assert!(is_error(&resp));
    assert!(
        extract_response_text(&resp).contains("no orchestrator is named nobody"),
        "{}",
        extract_response_text(&resp)
    );
}

/// orchestrators.allium: OrchestratorStartsATask; store-split.allium:
/// RequestDispatch's limit. The orchestrator starts a task with
/// task_dispatch, and a start past its epic's limit is refused with the
/// store's reason.
#[tokio::test]
async fn an_orchestrator_starts_tasks_up_to_its_limit() {
    let mut state = test_state().await;
    Arc::get_mut(&mut state)
        .expect("the fixture's state is not shared yet")
        .dispatch_task_wait_cap = std::time::Duration::ZERO;
    let e = epic(&state, "Orchestrated", None).await;
    let name = orchestrator_of(&state, e).await;
    state
        .db_write()
        .change_orchestrator_settings(e, None, Some(1))
        .await
        .unwrap();
    let first = task_in(&state, e, json!({"ready":true})).await;
    let second = task_in(&state, e, json!({"ready":true})).await;
    let start = |task: TaskId| {
        tool_as(
            &state,
            "task_dispatch",
            json!({ "task_id": task, "reason": "next in the plan" }),
            CallerIdentity::Orchestrator(name.clone()),
        )
    };

    ok_text(&start(first).await);
    let request = state
        .db
        .dispatch_requests()
        .await
        .into_iter()
        .find(|r| r.task_id == first)
        .expect("the request");
    assert_eq!(request.origin, crate::models::DispatchOrigin::Mcp);

    let refused = start(second).await;
    assert!(is_error(&refused));
    assert!(
        error_message(&refused).contains(&format!("epic {} already runs 1 of 1 tasks", e)),
        "{}",
        error_message(&refused)
    );
}

// -- the orchestrator's memory (OrchestratorMemoryViaMcp) ----------------------

fn as_orchestrator(name: &str) -> CallerIdentity {
    CallerIdentity::Orchestrator(name.to_string())
}

/// The id a write's reply names after "#".
fn named_id(text: &str) -> i64 {
    let at = text.find('#').expect("an id in the reply") + 1;
    text[at..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect::<String>()
        .parse()
        .unwrap()
}

/// mcp-task-tools.allium: DispatchTaskViaMcp's reason. An orchestrator's
/// start is logged with its reason; a start without one, or a reason from
/// anyone else, is refused before anything is written.
#[tokio::test]
async fn an_orchestrators_start_is_logged_with_its_reason() {
    let mut state = test_state().await;
    Arc::get_mut(&mut state)
        .expect("the fixture's state is not shared yet")
        .dispatch_task_wait_cap = std::time::Duration::ZERO;
    let e = epic(&state, "Orchestrated", None).await;
    let name = orchestrator_of(&state, e).await;
    let task = task_in(&state, e, json!({"ready":true})).await;

    let missing = tool_as(
        &state,
        "task_dispatch",
        json!({ "task_id": task }),
        as_orchestrator(&name),
    )
    .await;
    assert!(
        error_message(&missing).contains("an orchestrator gives a reason"),
        "{}",
        error_message(&missing)
    );
    let foreign = tool(
        &state,
        "task_dispatch",
        json!({ "task_id": task, "reason": "r" }),
    )
    .await;
    assert!(
        error_message(&foreign).contains("only an epic's orchestrator gives a reason"),
        "{}",
        error_message(&foreign)
    );
    assert!(state.db.dispatch_requests().await.is_empty());

    ok_text(
        &tool_as(
            &state,
            "task_dispatch",
            json!({ "task_id": task, "reason": "first step of the plan" }),
            as_orchestrator(&name),
        )
        .await,
    );

    let log = state.db.orchestrator_log_of_epic(e).await;
    assert_eq!(log.len(), 1, "{log:?}");
    assert_eq!(log[0].kind, crate::models::LogEntryKind::StartedTask);
    assert_eq!(log[0].task_id, Some(task));
    assert_eq!(log[0].text, "first step of the plan");
    let detail = detail(&state, task).await;
    assert!(detail.contains("Orchestrator log:"), "{detail}");
    assert!(detail.contains("started_task task #"), "{detail}");
    assert!(
        detail
            .lines()
            .any(|line| line.ends_with(&format!(", orchestrator {name}"))),
        "{detail}"
    );
}

/// mcp-task-tools.allium: MarkTaskDoneViaMcp's reason
/// (orchestrators.allium: OrchestratorClosesATask). An orchestrator closes a
/// task of its epic's subtree with a reason, which the epic's log keeps; a
/// close without one, a reason from anyone else, a reason on any other update
/// and a close outside its epic are refused before anything is written.
#[tokio::test]
async fn an_orchestrators_close_is_logged_with_its_reason() {
    let state = test_state().await;
    let e = epic(&state, "Orchestrated", None).await;
    let child = epic(&state, "Child", Some(e)).await;
    let other = epic(&state, "Other", None).await;
    let name = orchestrator_of(&state, e).await;
    let task = task_in(&state, e, json!({})).await;
    let in_child = task_in(&state, child, json!({})).await;
    let outside = task_in(&state, other, json!({})).await;
    let status = |id: TaskId| {
        let state = state.clone();
        async move { state.db.get_task(id).await.unwrap().unwrap().status }
    };

    let missing = tool_as(
        &state,
        "task_update",
        json!({ "task_ids": [task], "status": "done" }),
        as_orchestrator(&name),
    )
    .await;
    assert!(
        error_message(&missing).contains("an orchestrator gives a reason with every close"),
        "{}",
        error_message(&missing)
    );
    let foreign = tool(
        &state,
        "task_update",
        json!({ "task_ids": [task], "status": "done", "reason": "r" }),
    )
    .await;
    assert!(
        error_message(&foreign).contains("only an epic's orchestrator gives a reason"),
        "{}",
        error_message(&foreign)
    );
    let not_a_close = tool_as(
        &state,
        "task_update",
        json!({ "task_ids": [task], "title": "x", "reason": "r" }),
        as_orchestrator(&name),
    )
    .await;
    assert!(
        error_message(&not_a_close).contains("reason goes only with status done"),
        "{}",
        error_message(&not_a_close)
    );
    let refused = tool_as(
        &state,
        "task_update",
        json!({ "task_ids": [outside], "status": "done", "reason": "r" }),
        as_orchestrator(&name),
    )
    .await;
    assert!(
        error_message(&refused).contains(&format!("is not in epic {}", e)),
        "{}",
        error_message(&refused)
    );
    assert_eq!(status(task).await, TaskStatus::Backlog);
    assert_eq!(status(outside).await, TaskStatus::Backlog);
    assert!(state.db.orchestrator_log_of_epic(e).await.is_empty());

    ok_text(
        &tool_as(
            &state,
            "task_update",
            json!({
                "task_ids": [task, in_child],
                "status": "done",
                "reason": "the operator scoped it out"
            }),
            as_orchestrator(&name),
        )
        .await,
    );

    assert_eq!(status(task).await, TaskStatus::Done);
    assert_eq!(status(in_child).await, TaskStatus::Done);
    let log = state.db.orchestrator_log_of_epic(e).await;
    assert_eq!(log.len(), 2, "{log:?}");
    for entry in &log {
        assert_eq!(entry.kind, crate::models::LogEntryKind::ClosedTask);
        assert_eq!(entry.text, "the operator scoped it out");
    }
}

/// orchestrators.allium: OrchestratorClosesATask, D6. The store's refusal of
/// a close that would close a PR reaches the orchestrator in the store's
/// words, which point it at a waiting item.
#[tokio::test]
async fn an_orchestrators_close_of_a_task_with_a_pr_is_refused() {
    let state = test_state().await;
    let e = epic(&state, "Orchestrated", None).await;
    let name = orchestrator_of(&state, e).await;
    let task = task_in(&state, e, json!({})).await;
    ok_text(
        &tool(
            &state,
            "task_update",
            json!({
                "task_ids": [task],
                "url": "https://github.com/a/b/pull/1",
                "url_type": "pr"
            }),
        )
        .await,
    );

    let refused = tool_as(
        &state,
        "task_update",
        json!({ "task_ids": [task], "status": "done", "reason": "obsolete" }),
        as_orchestrator(&name),
    )
    .await;

    let message = error_message(&refused);
    assert!(
        message.contains(&format!("task {} has a PR", task)),
        "{message}"
    );
    assert!(message.contains("raise a waiting item"), "{message}");
    assert_eq!(
        state.db.get_task(task).await.unwrap().unwrap().status,
        TaskStatus::Backlog
    );
    assert!(state.db.orchestrator_log_of_epic(e).await.is_empty());
}

// obligation: BoardOrchestratorIdentity.NoEpicNoTask
#[tokio::test]
async fn board_orchestrator_moves_only_between_backlog_and_running() {
    let state = test_state().await;
    let board = CallerIdentity::BoardOrchestrator(board_orchestrator(&state).await);
    let e = epic(&state, "Plain", None).await;
    let args = |status: &str| json!({"epic_id": e, "status": status});

    for status in ["running", "backlog"] {
        ok_text(&tool_as(&state, "epic_update", args(status), board.clone()).await);
        assert_eq!(
            state.epic_svc.get_epic(e).await.unwrap().status.as_str(),
            status
        );
    }
    for source in ["review", "done"] {
        ok_text(&tool(&state, "epic_update", args(source)).await);
        for target in ["backlog", "running"] {
            let resp = tool_as(&state, "epic_update", args(target), board.clone()).await;
            assert_error(&resp, source);
            assert_eq!(
                state.epic_svc.get_epic(e).await.unwrap().status.as_str(),
                source
            );
        }
    }
}

// obligation: rule-success.EpicNotesViaMcp
#[tokio::test]
async fn board_orchestrator_manages_notes_even_without_an_epic_orchestrator() {
    let state = test_state().await;
    let board = CallerIdentity::BoardOrchestrator(board_orchestrator(&state).await);
    let e = epic(&state, "Plain", None).await;
    let create = json!({"epic_id": e, "text": "first"});
    let note = named_id(&ok_text(
        &tool_as(&state, "epic-note_create", create.clone(), board.clone()).await,
    ));
    assert!(epic_detail(&state, e)
        .await
        .contains(&format!("#{note} first")));

    let other = epic(&state, "Other", None).await;
    let orch = as_orchestrator(&orchestrator_of(&state, other).await);
    let by_id = json!({"epic_note_id": note});
    assert_error(
        &tool_as(&state, "epic-note_create", create, orch.clone()).await,
        "epic_id",
    );
    assert_error(
        &tool_as(&state, "epic-note_delete", by_id.clone(), orch).await,
        "belongs to epic",
    );

    let edit = json!({"epic_note_id": note, "text": "second", "done": true});
    ok_text(&tool_as(&state, "epic-note_update", edit, board.clone()).await);
    assert!(epic_detail(&state, e)
        .await
        .contains(&format!("#{note} [done] second")));
    ok_text(&tool_as(&state, "epic-note_delete", by_id, board).await);
    assert!(state.db.list_epic_notes().await.is_empty());
}

// obligation: BoardOrchestratorIdentity.NoEpicNoTask
#[tokio::test]
async fn board_orchestrator_must_name_an_epic_to_create_a_note() {
    let state = test_state().await;
    let board = CallerIdentity::BoardOrchestrator(board_orchestrator(&state).await);
    let missing = "0194ed5b-f38a-71a7-93fe-7d246f200001";
    for (args, why) in [
        (json!({"text": "first"}), "epic_id"),
        (json!({"text": "first", "epic_id": missing}), missing),
    ] {
        let resp = tool_as(&state, "epic-note_create", args, board.clone()).await;
        assert_error(&resp, why);
    }
    assert!(state.db.list_epic_notes().await.is_empty());
}

// obligation: rule-failure.EpicNotesViaMcp.1
/// orchestrators.allium: OnlyTheOrchestratorWritesItsLog. A plain session
/// cannot write an orchestrator's memory.
#[tokio::test]
async fn the_memory_tools_are_an_orchestrators() {
    let state = test_state().await;
    let e = epic(&state, "Orchestrated", None).await;
    orchestrator_of(&state, e).await;

    for (tool_name, args) in [
        ("epic-note_create", json!({ "text": "x" })),
        (
            "waiting-item_create",
            json!({ "about": "a", "tried": "t", "options": two_options() }),
        ),
        ("orchestrator-summary_record", json!({ "text": "s" })),
    ] {
        let resp = tool(&state, tool_name, args).await;
        assert!(
            error_message(&resp).contains(&format!("{tool_name} is an orchestrator's tool")),
            "{tool_name}: {}",
            error_message(&resp)
        );
    }
    assert!(state.db.list_epic_notes().await.is_empty());
}

/// mcp-task-tools.allium: OrchestratorMemoryViaMcp, ResolveWaitingItemViaMcp;
/// epics.allium: GetEpicViaMcp's orchestrator lines.
#[tokio::test]
async fn notes_items_and_answers_show_on_the_epics_read() {
    let state = test_state().await;
    let e = epic(&state, "Orchestrated", None).await;
    let name = orchestrator_of(&state, e).await;
    let task = task_in(&state, e, json!({})).await;
    let me = as_orchestrator(&name);

    let note = named_id(&ok_text(
        &tool_as(
            &state,
            "epic-note_create",
            json!({ "text": "use v3" }),
            me.clone(),
        )
        .await,
    ));
    let other = named_id(&ok_text(
        &tool_as(
            &state,
            "epic-note_create",
            json!({ "text": "a stale fact" }),
            me.clone(),
        )
        .await,
    ));
    ok_text(
        &tool_as(
            &state,
            "epic-note_update",
            json!({ "epic_note_id": note, "done": true }),
            me.clone(),
        )
        .await,
    );
    ok_text(
        &tool_as(
            &state,
            "epic-note_delete",
            json!({ "epic_note_id": other }),
            me.clone(),
        )
        .await,
    );
    let item = named_id(&ok_text(
        &tool_as(
            &state,
            "waiting-item_create",
            json!({ "task_id": task, "about": "may I drop it?", "tried": "read it", "options": two_options() }),
            me.clone(),
        )
        .await,
    ));
    ok_text(
        &tool_as(
            &state,
            "orchestrator-answer_record",
            json!({ "task_id": task, "question": "rebase?", "answer": "yes", "reason": "the epic says so" }),
            me.clone(),
        )
        .await,
    );

    let read = epic_detail(&state, e).await;
    assert!(read.contains(&format!("Orchestrator {name}: ")), "{read}");
    assert!(read.contains("Waiting for the operator:"), "{read}");
    assert!(
        read.contains(&format!("#{item} task #{}: may I drop it?", task)),
        "{read}"
    );
    assert!(
        read.contains("options: 1. keep it: nothing breaks; the column stays a release (recommended); 2. drop it now: the migration runs today"),
        "{read}"
    );
    assert!(read.contains(&format!("#{note} [done] use v3")), "{read}");
    assert!(!read.contains("a stale fact"), "{read}");
    assert!(read.contains("answered task #"), "{read}");
    assert!(read.contains("yes — the epic says so"), "{read}");

    // Anyone resolves an item; a second resolve is refused and changes nothing.
    ok_text(
        &tool(
            &state,
            "waiting-item_resolve",
            json!({ "waiting_item_id": item }),
        )
        .await,
    );
    let again = tool(
        &state,
        "waiting-item_resolve",
        json!({ "waiting_item_id": item }),
    )
    .await;
    assert!(is_error(&again));
    assert!(
        error_message(&again).contains(&format!("waiting item {item} is already resolved")),
        "{}",
        error_message(&again)
    );
    assert!(!epic_detail(&state, e)
        .await
        .contains("Waiting for the operator:"));
}

fn two_options() -> serde_json::Value {
    json!([{"label": "keep it", "leads_to": "nothing breaks; the column stays a release", "recommended": true}, {"label": "drop it now", "leads_to": "the migration runs today", "recommended": false}])
}

/// mcp-task-tools.allium: AnswerWaitingItemViaMcp; orchestrators.allium:
/// OperatorAnswersAWaitingItem. Any caller answers once; the item stays open,
/// no longer waits for the operator, and the epic's read shows the answer.
#[tokio::test]
async fn the_operator_answers_an_item_once() {
    let state = test_state().await;
    let e = epic(&state, "Orchestrated", None).await;
    let name = orchestrator_of(&state, e).await;
    let task = task_in(&state, e, json!({})).await;
    let item = named_id(&ok_text(
        &tool_as(
            &state,
            "waiting-item_create",
            json!({ "task_id": task, "about": "may I drop it?", "tried": "read it", "options": two_options() }),
            as_orchestrator(&name),
        )
        .await,
    ));

    let reply = ok_text(
        &tool(
            &state,
            "waiting-item_answer",
            json!({ "waiting_item_id": item, "option": 2, "text": "tell the team" }),
        )
        .await,
    );
    assert!(
        reply.contains(&format!("Answered waiting item #{item}")),
        "{reply}"
    );
    assert!(
        reply.contains("its orchestrator acts on the answer"),
        "{reply}"
    );

    let stored = state
        .db
        .list_waiting_items()
        .await
        .into_iter()
        .find(|i| i.id == item)
        .expect("the item");
    assert!(stored.is_open() && !stored.waits_for_operator());
    let answer = stored.answer.expect("an answer");
    assert_eq!(
        (answer.by, answer.rule.as_deref()),
        (crate::models::AnsweredBy::Operator, None),
        "the operator's session answers as the operator"
    );
    assert_eq!(
        (answer.option, answer.text.as_deref()),
        (Some(2), Some("tell the team"))
    );

    let read = epic_detail(&state, e).await;
    assert!(
        read.contains(
            "answered: option 2 (drop it now), \"tell the team\"; waiting for the orchestrator"
        ),
        "{read}"
    );

    let again = tool(
        &state,
        "waiting-item_answer",
        json!({ "waiting_item_id": item, "text": "no, keep it" }),
    )
    .await;
    assert!(
        error_message(&again).contains(&format!("waiting item {item} is already answered")),
        "{}",
        error_message(&again)
    );
}

/// orchestrators.allium: OrchestratorPassesOnToTheOperator. An item that is
/// not a real choice is refused in the store's words.
#[tokio::test]
async fn an_item_needs_two_to_four_options_with_one_recommended() {
    let state = test_state().await;
    let e = epic(&state, "Orchestrated", None).await;
    let name = orchestrator_of(&state, e).await;

    let resp = tool_as(
        &state,
        "waiting-item_create",
        json!({ "about": "a", "tried": "t", "options": [{"label": "only", "leads_to": "x", "recommended": true}] }),
        as_orchestrator(&name),
    )
    .await;

    assert!(
        error_message(&resp).contains("a waiting item needs 2 to 4 options, not 1"),
        "{}",
        error_message(&resp)
    );
    assert!(state.db.list_waiting_items().await.is_empty());
}

/// mcp-task-tools.allium: ReadOrchestratorLogViaMcp. The log reads newest
/// first, by page.
#[tokio::test]
async fn the_log_reads_newest_first_by_page() {
    let state = test_state().await;
    let e = epic(&state, "Orchestrated", None).await;
    let name = orchestrator_of(&state, e).await;
    let task = task_in(&state, e, json!({})).await;
    for n in 0..3 {
        ok_text(
            &tool_as(
                &state,
                "orchestrator-answer_record",
                json!({ "task_id": task, "question": format!("q{n}"), "answer": format!("a{n}"), "reason": "r" }),
                as_orchestrator(&name),
            )
            .await,
        );
    }

    let page = ok_text(
        &tool(
            &state,
            "orchestrator-log_search",
            json!({ "epic_id": e, "limit": 2 }),
        )
        .await,
    );
    let log_part = page
        .split("\n\nBoard changes")
        .next()
        .expect("the log's own entries");
    let lines: Vec<&str> = log_part.lines().collect();
    assert_eq!(lines.len(), 3, "{page}");
    assert!(
        lines[0].contains("a2 — r") && lines[1].contains("a1 — r"),
        "{page}"
    );
    let before = lines[2]
        .split("before=")
        .nth(1)
        .and_then(|s| s.split(' ').next())
        .expect("the next page's cursor");
    let next = ok_text(
        &tool(
            &state,
            "orchestrator-log_search",
            json!({ "epic_id": e, "before": before.parse::<i64>().unwrap() }),
        )
        .await,
    );
    assert!(
        next.contains("a0 — r") && !next.contains("a1 — r"),
        "{next}"
    );
}

/// tasks.allium: TaskWriteRecordsItsChange, ActorOfAClientWrite;
/// mcp-task-tools.allium: ReadOrchestratorLogViaMcp's "Board changes" and
/// GetTaskViaMcp's `Changes`. A move an agent makes through MCP names the
/// agent; the log's own entries stay the orchestrator's.
#[tokio::test]
async fn a_move_an_agent_makes_names_the_agent_in_the_log_and_the_task() {
    let state = test_state().await;
    let e = epic(&state, "Orchestrated", None).await;
    let _name = orchestrator_of(&state, e).await;
    let caller = task_in(&state, e, json!({})).await;
    let task = task_in(&state, e, json!({ "title": "other" })).await;
    let agent = agent_name(&state, caller).await;

    ok_text(
        &tool_as(
            &state,
            "task_update",
            json!({ "task_ids": [task], "status": "review" }),
            CallerIdentity::Task(caller),
        )
        .await,
    );

    let moved = format!("status backlog -> review (by {agent})");
    let page = ok_text(&tool(&state, "orchestrator-log_search", json!({ "epic_id": e })).await);
    let (log_part, changes) = page
        .split_once("\n\nBoard changes, newest first:")
        .expect("a Board changes section");
    assert!(!log_part.contains("->"), "{page}");
    assert!(
        changes.contains(&format!("task #{} {moved}", task)),
        "{page}"
    );
    assert!(changes.contains("created (by a session)"), "{page}");

    let one_task = ok_text(
        &tool(
            &state,
            "orchestrator-log_search",
            json!({ "epic_id": e, "task_id": caller }),
        )
        .await,
    );
    assert!(!one_task.contains(&moved), "{one_task}");

    let read = detail(&state, task).await;
    assert!(read.contains("\nChanges:"), "{read}");
    assert!(read.contains(&moved), "{read}");
}

/// orchestrators.allium: OrchestratorRecordsItsSummary, over MCP. Refused
/// while the epic has open work; recorded once it is done.
#[tokio::test]
async fn the_summary_is_recorded_once_the_epic_is_done() {
    let state = test_state().await;
    let e = epic(&state, "Orchestrated", None).await;
    let name = orchestrator_of(&state, e).await;
    let task = task_in(&state, e, json!({})).await;

    let early = tool_as(
        &state,
        "orchestrator-summary_record",
        json!({ "text": "all in" }),
        as_orchestrator(&name),
    )
    .await;
    assert!(
        error_message(&early).contains("is not done"),
        "{}",
        error_message(&early)
    );

    ok_text(
        &tool(
            &state,
            "task_update",
            json!({ "task_ids": [task], "status": "done" }),
        )
        .await,
    );
    ok_text(
        &tool(
            &state,
            "epic_update",
            json!({"epic_id": e, "status": "done"}),
        )
        .await,
    );
    ok_text(
        &tool_as(
            &state,
            "orchestrator-summary_record",
            json!({ "text": "all in" }),
            as_orchestrator(&name),
        )
        .await,
    );

    let read = epic_detail(&state, e).await;
    assert!(read.contains("summary — all in"), "{read}");
}

/// GetTaskViaMcp's [Orchestrator log] and GetEpicViaMcp's Log: the newest
/// entries, and a last line naming the tool when there are more.
#[tokio::test]
async fn a_long_log_is_cut_and_says_how_to_read_the_rest() {
    let state = test_state().await;
    let e = epic(&state, "Orchestrated", None).await;
    let name = orchestrator_of(&state, e).await;
    let task = task_in(&state, e, json!({})).await;
    for n in 0..12 {
        ok_text(
            &tool_as(
                &state,
                "orchestrator-answer_record",
                json!({ "task_id": task, "question": "q", "answer": format!("a{n}"), "reason": "r" }),
                as_orchestrator(&name),
            )
            .await,
        );
    }

    let task_read = detail(&state, task).await;
    assert!(
        task_read.contains("a11 — r") && !task_read.contains("a1 — r"),
        "{task_read}"
    );
    assert!(
        task_read.contains(&format!(
            "(10 of 12 shown; orchestrator-log_search(epic_id={}, task_id={}) reads the rest)",
            e, task
        )),
        "{task_read}"
    );
    let epic_read = epic_detail(&state, e).await;
    assert!(
        epic_read.contains(&format!(
            "(10 of 12 shown; orchestrator-log_search(epic_id={}) reads the rest)",
            e
        )),
        "{epic_read}"
    );
}

/// orchestrators.allium: OrchestratorRecordsATroubleAction. One retry per
/// bout: the second record of the same trouble is refused with the advice to
/// raise an item, and a plain session cannot record one.
#[tokio::test]
async fn a_trouble_action_is_recorded_once_then_refused() {
    let state = test_state().await;
    let e = epic(&state, "Orchestrated", None).await;
    let name = orchestrator_of(&state, e).await;
    let task = task_in(&state, e, json!({})).await;
    let args = json!({ "task_id": task, "trouble": "crashed", "text": "resumed the agent" });

    let first = ok_text(
        &tool_as(
            &state,
            "orchestrator-trouble_record",
            args.clone(),
            as_orchestrator(&name),
        )
        .await,
    );
    assert!(first.contains("crashed"), "{first}");
    let log = state.db.orchestrator_log_of_epic(e).await;
    assert_eq!(log.len(), 1, "{log:?}");
    assert_eq!(log[0].kind, crate::models::LogEntryKind::ActedOnTrouble);
    assert_eq!(log[0].trouble.as_deref(), Some("crashed"));

    let second = tool_as(
        &state,
        "orchestrator-trouble_record",
        args.clone(),
        as_orchestrator(&name),
    )
    .await;
    assert!(
        error_message(&second).contains("waiting-item_create"),
        "{}",
        error_message(&second)
    );

    let plain = tool(&state, "orchestrator-trouble_record", args).await;
    assert!(
        error_message(&plain).contains("orchestrator-trouble_record is an orchestrator's tool"),
        "{}",
        error_message(&plain)
    );
}

#[tokio::test]
async fn a_limit_of_zero_sets_it_back_to_the_default() {
    let state = test_state().await;
    let e = epic(&state, "E", None).await;
    ok_text(
        &tool(
            &state,
            "epic_update",
            json!({ "epic_id": e, "orchestrator": true, "max_parallel": 2 }),
        )
        .await,
    );

    ok_text(
        &tool(
            &state,
            "epic_update",
            json!({ "epic_id": e, "max_parallel": 0 }),
        )
        .await,
    );

    assert_eq!(
        state
            .db
            .epic_orchestration(e)
            .await
            .unwrap()
            .unwrap()
            .max_parallel,
        None
    );
}

// -- orchestrator_restart --------------------------------------------------------

/// mcp-task-tools.allium: RestartOrchestratorViaMcp, an orchestrator whose epic
/// is hidden here. Its epic detail reads hidden for this machine's
/// orchestrator, not down.
#[tokio::test]
async fn a_hidden_epics_orchestrator_is_refused_a_restart_and_reads_hidden() {
    let state = test_state().await;
    let e = epic(&state, "E", None).await;
    let db = state.db_write();
    db.switch_orchestrator_on(e, None, None).await.unwrap();
    db.create_task(
        CreateTaskRequest {
            epic_id: Some(e),
            ..CreateTaskRequest::fixture("open work", "/repo")
        },
        &crate::models::ChangeActor::Operator,
    )
    .await
    .unwrap();
    db.ensure_orchestrator(e).await.unwrap();
    state
        .db
        .set_setting_string(crate::models::HIDDEN_EPICS_KEY, &json!([e]).to_string())
        .await
        .unwrap();

    let refused = tool(&state, "orchestrator_restart", json!({ "epic_id": e })).await;
    assert!(
        error_message(&refused).contains(&format!(
            "has no session while epic {} (E) is hidden on this machine's board",
            e
        )),
        "{}",
        error_message(&refused)
    );
    let detail = ok_text(&tool(&state, "epic_search", json!({ "epic_id": e })).await);
    assert!(detail.contains(": hidden"), "{detail}");
}

/// mcp-task-tools.allium: RestartOrchestratorViaMcp, while this machine's
/// hide-list cannot be read: the board's tick holds, so a restart is refused.
#[tokio::test]
async fn a_restart_is_refused_while_the_hide_list_is_unreadable() {
    let state = test_state().await;
    let e = epic(&state, "E", None).await;
    let db = state.db_write();
    db.switch_orchestrator_on(e, None, None).await.unwrap();
    db.create_task(
        CreateTaskRequest {
            epic_id: Some(e),
            ..CreateTaskRequest::fixture("open work", "/repo")
        },
        &crate::models::ChangeActor::Operator,
    )
    .await
    .unwrap();
    db.ensure_orchestrator(e).await.unwrap();
    state
        .db
        .set_setting_string(crate::models::HIDDEN_EPICS_KEY, "{")
        .await
        .unwrap();

    let refused = tool(&state, "orchestrator_restart", json!({ "epic_id": e })).await;
    assert!(
        error_message(&refused).contains("this machine's saved epic hide-list cannot be read"),
        "{}",
        error_message(&refused)
    );
}

/// mcp-task-tools.allium: RestartOrchestratorViaMcp.
#[tokio::test]
async fn the_restart_gives_a_down_orchestrator_a_fresh_restart() {
    let state = test_state().await;
    let e = epic(&state, "E", None).await;
    let sub = epic(&state, "Sub", Some(e)).await;
    let elsewhere = epic(&state, "Elsewhere", None).await;
    let refused = tool(&state, "orchestrator_restart", json!({ "epic_id": e })).await;
    assert!(
        error_message(&refused).contains("no orchestrator covers"),
        "{}",
        error_message(&refused)
    );

    let db = state.db_write();
    db.switch_orchestrator_on(e, None, None).await.unwrap();
    let refused = tool(&state, "orchestrator_restart", json!({ "epic_id": e })).await;
    assert!(
        error_message(&refused).contains("has no orchestrator yet"),
        "{}",
        error_message(&refused)
    );

    db.ensure_orchestrator(e).await.unwrap();
    let id = state.db.list_orchestrators().await[0].id;
    for _ in 0..2 {
        db.start_orchestrator_session(id, false).await.unwrap();
        db.end_orchestrator_session(id, true).await.unwrap();
    }
    assert!(
        db.start_orchestrator_session(id, false).await.is_err(),
        "down"
    );

    let reply = ok_text(&tool(&state, "orchestrator_restart", json!({ "epic_id": sub })).await);
    assert!(reply.contains("Restarted orchestrator"), "{reply}");
    assert!(!state.db.list_orchestrators().await[0].restarted_once);

    db.start_orchestrator_session(id, false).await.unwrap();
    let refused = tool(&state, "orchestrator_restart", json!({ "epic_id": e })).await;
    assert!(
        error_message(&refused).contains("is running"),
        "{}",
        error_message(&refused)
    );
    let refused = tool(
        &state,
        "orchestrator_restart",
        json!({ "epic_id": elsewhere }),
    )
    .await;
    assert!(is_error(&refused));
}

/// An orchestrated epic with open work whose orchestrator's session runs.
async fn running_orchestrator(state: &Arc<McpState>, title: &str) -> (EpicId, Orchestrator) {
    let e = epic(state, title, None).await;
    let db = state.db_write();
    db.switch_orchestrator_on(e, None, None).await.unwrap();
    db.create_task(
        CreateTaskRequest {
            epic_id: Some(e),
            ..CreateTaskRequest::fixture("open work", "/repo")
        },
        &crate::models::ChangeActor::Operator,
    )
    .await
    .unwrap();
    db.ensure_orchestrator(e).await.unwrap();
    let id = orchestrator_row(state, e).await.id;
    db.start_orchestrator_session(id, false).await.unwrap();
    (e, orchestrator_row(state, e).await)
}

async fn orchestrator_row(state: &Arc<McpState>, e: EpicId) -> Orchestrator {
    state
        .db
        .list_orchestrators()
        .await
        .into_iter()
        .find(|o| o.epic_id == e)
        .expect("the epic's orchestrator")
}

/// mcp-task-tools.allium: RestartOrchestratorViaMcp on a running
/// orchestrator (orchestrators.allium: AskToRestartARunningOrchestrator).
#[tokio::test]
async fn a_running_orchestrators_restart_needs_confirm_and_waits_for_its_turn() {
    let state = test_state().await;
    let (e, o) = running_orchestrator(&state, "E").await;

    let refused = tool(&state, "orchestrator_restart", json!({ "epic_id": e })).await;
    let why = error_message(&refused);
    assert!(
        why.contains("is running") && why.contains("confirm"),
        "{why}"
    );
    assert!(orchestrator_row(&state, e).await.restart_asked_at.is_none());

    let reply = ok_text(
        &tool(
            &state,
            "orchestrator_restart",
            json!({ "epic_id": e, "confirm": true }),
        )
        .await,
    );
    assert!(reply.contains("when its current turn ends"), "{reply}");
    let asked = orchestrator_row(&state, e).await;
    assert!(asked.restart_asked_at.is_some());
    assert!(asked.is_live(), "the session runs until its turn ends");

    let again = ok_text(
        &tool(
            &state,
            "orchestrator_restart",
            json!({ "epic_id": e, "confirm": true }),
        )
        .await,
    );
    assert!(again.contains("already asked"), "{again}");
    assert_eq!(
        orchestrator_row(&state, e).await.restart_asked_at,
        asked.restart_asked_at
    );
    assert!(o.restart_asked_at.is_none());
}

/// An orchestrator restarts itself, and one orchestrator another.
#[tokio::test]
async fn an_orchestrator_restarts_itself_or_another_with_confirm() {
    let state = test_state().await;
    let (mine, me) = running_orchestrator(&state, "Mine").await;
    let (theirs, _) = running_orchestrator(&state, "Theirs").await;

    let reply = ok_text(
        &tool_as(
            &state,
            "orchestrator_restart",
            json!({ "epic_id": mine, "confirm": true }),
            as_orchestrator(&me.name),
        )
        .await,
    );
    assert!(reply.contains("end your turn now"), "{reply}");

    let refused = tool_as(
        &state,
        "orchestrator_restart",
        json!({ "epic_id": theirs }),
        as_orchestrator(&me.name),
    )
    .await;
    assert!(
        error_message(&refused).contains("confirm"),
        "{}",
        error_message(&refused)
    );
    let reply = ok_text(
        &tool_as(
            &state,
            "orchestrator_restart",
            json!({ "epic_id": theirs, "confirm": true }),
            as_orchestrator(&me.name),
        )
        .await,
    );
    assert!(reply.contains("when its current turn ends"), "{reply}");
    assert!(orchestrator_row(&state, theirs)
        .await
        .restart_asked_at
        .is_some());
}

#[test]
fn orchestrator_restart_advertises_confirm() {
    let props = &tool_def("orchestrator_restart")["inputSchema"]["properties"];
    assert_eq!(props["confirm"]["type"], "boolean");
}

// -- the orchestrator's model (epics.allium: CreateEpicViaMcp, UpdateEpicViaMcp,
// GetEpicViaMcp; orchestrators.allium: OrchestratorLaunchesOnItsEpicsModel) ---

#[test]
fn epic_create_and_epic_update_advertise_the_orchestrator_model() {
    for (name, values) in [
        (
            "epic_create",
            json!(["haiku", "sonnet", "opus", "fable", "gpt-6.3-astra"]),
        ),
        (
            "epic_update",
            json!(["haiku", "sonnet", "opus", "fable", "gpt-6.3-astra", null]),
        ),
    ] {
        let props = &tool_def(name)["inputSchema"]["properties"];
        assert_eq!(props["orchestrator_model"]["enum"], values, "{name}");
    }
}

#[tokio::test]
async fn epic_create_sets_the_orchestrator_model() {
    let state = test_state().await;
    ok_text(
        &tool(
            &state,
            "epic_create",
            json!({ "title": "E", "orchestrator_model": "gpt-6.3-astra" }),
        )
        .await,
    );
    let created = state
        .db
        .list_epics()
        .await
        .into_iter()
        .max_by_key(|e| e.id)
        .unwrap();
    assert_eq!(created.orchestrator_model, Some(TaskModel::Gpt63Astra));

    ok_text(&tool(&state, "epic_create", json!({ "title": "F" })).await);
    let plain = state
        .db
        .list_epics()
        .await
        .into_iter()
        .max_by_key(|e| e.id)
        .unwrap();
    assert_eq!(plain.orchestrator_model, None);
}

#[tokio::test]
async fn an_unknown_orchestrator_model_is_refused_naming_the_valid_ones() {
    let state = test_state().await;
    let resp = tool(
        &state,
        "epic_create",
        json!({ "title": "E", "orchestrator_model": "gpt" }),
    )
    .await;
    assert!(is_error(&resp));
    assert!(
        error_message(&resp).contains("haiku"),
        "{}",
        error_message(&resp)
    );
}

#[tokio::test]
async fn epic_update_sets_and_clears_the_orchestrator_model_on_or_off() {
    let state = test_state().await;
    let e = epic(&state, "E", None).await;

    ok_text(
        &tool(
            &state,
            "epic_update",
            json!({ "epic_id": e, "orchestrator_model": "gpt-6.3-astra", "title": "E2" }),
        )
        .await,
    );
    let epic_now = state.db.get_epic(e).await.unwrap().unwrap();
    assert_eq!(epic_now.orchestrator_model, Some(TaskModel::Gpt63Astra));
    assert_eq!(epic_now.title, "E2");
    assert!(epic_detail(&state, e)
        .await
        .contains("\nOrchestrator: off, model gpt-6.3-astra"));

    ok_text(
        &tool(
            &state,
            "epic_update",
            json!({ "epic_id": e, "orchestrator": true }),
        )
        .await,
    );
    assert!(epic_detail(&state, e).await.contains(
        "\nOrchestrator: on, start rule may_mark_ready, limit 3 (default), model gpt-6.3-astra"
    ));

    ok_text(
        &tool(
            &state,
            "epic_update",
            json!({ "epic_id": e, "orchestrator_model": null }),
        )
        .await,
    );
    assert_eq!(
        state
            .db
            .get_epic(e)
            .await
            .unwrap()
            .unwrap()
            .orchestrator_model,
        None
    );
    assert!(epic_detail(&state, e).await.contains(
        "\nOrchestrator: on, start rule may_mark_ready, limit 3 (default), model Claude Code's default"
    ));
}

#[tokio::test]
async fn the_model_outlives_a_switch_off() {
    let state = test_state().await;
    let e = epic(&state, "E", None).await;
    for args in [
        json!({ "epic_id": e, "orchestrator_model": "fable" }),
        json!({ "epic_id": e, "orchestrator": true }),
        json!({ "epic_id": e, "orchestrator": false }),
    ] {
        ok_text(&tool(&state, "epic_update", args).await);
    }
    assert_eq!(
        state
            .db
            .get_epic(e)
            .await
            .unwrap()
            .unwrap()
            .orchestrator_model,
        Some(TaskModel::Fable)
    );
}

#[tokio::test]
async fn the_orchestrator_model_does_not_travel_with_the_switch() {
    let state = test_state().await;
    let e = epic(&state, "E", None).await;
    let resp = tool(
        &state,
        "epic_update",
        json!({ "epic_id": e, "orchestrator": true, "orchestrator_model": "opus" }),
    )
    .await;
    assert!(is_error(&resp));
    assert!(state.db.epic_orchestration(e).await.unwrap().is_none());
    assert_eq!(
        state
            .db
            .get_epic(e)
            .await
            .unwrap()
            .unwrap()
            .orchestrator_model,
        None
    );
}

#[tokio::test]
async fn a_sub_epic_shows_its_own_model_under_its_parents_orchestrator() {
    let state = test_state().await;
    let parent = epic(&state, "P", None).await;
    let child = epic(&state, "C", Some(parent)).await;
    ok_text(
        &tool(
            &state,
            "epic_update",
            json!({ "epic_id": parent, "orchestrator_model": "sonnet" }),
        )
        .await,
    );
    ok_text(
        &tool(
            &state,
            "epic_update",
            json!({ "epic_id": parent, "orchestrator": true }),
        )
        .await,
    );
    assert_eq!(
        state
            .db
            .get_epic(child)
            .await
            .unwrap()
            .unwrap()
            .orchestrator_model,
        None
    );
    let plain = epic_detail(&state, child).await;
    assert!(
        plain
            .lines()
            .any(|line| line == format!("Orchestrator: covered by epic {parent} (P)")),
        "{plain}"
    );
    assert!(
        plain.contains("Task model: unset (effective: opus)"),
        "{plain}"
    );

    ok_text(
        &tool(
            &state,
            "epic_update",
            json!({ "epic_id": child, "orchestrator_model": "haiku" }),
        )
        .await,
    );
    assert!(epic_detail(&state, child).await.contains(&format!(
        "\nOrchestrator: covered by epic {} (P), model haiku",
        parent
    )));
}

async fn pane_items(state: &Arc<McpState>, epic: EpicId) -> Vec<crate::hooks::wire::EpicPaneItem> {
    let axum::Json(view) = crate::mcp::handlers::handle_epic_pane_view(
        axum::extract::State(state.clone()),
        axum::Json(crate::hooks::wire::EpicPaneViewRequest {
            epic_id: epic,
            pane: None,
        }),
    )
    .await
    .unwrap();
    view.items
}

async fn pane_answer(
    state: &Arc<McpState>,
    item_id: i64,
    option: Option<u32>,
    text: Option<&str>,
) -> crate::hooks::wire::PaneItemAnswer {
    let axum::Json(answer) = crate::mcp::handlers::handle_epic_pane_answer(
        axum::extract::State(state.clone()),
        axum::Json(crate::hooks::wire::EpicPaneAnswerRequest {
            item_id,
            option,
            text: text.map(str::to_string),
        }),
    )
    .await;
    answer
}

/// epic-pane.allium: ItemsAreThisMachinesUnresolvedItems and
/// AnswerIsTheStoresAnswer. The pane lists the epic's items with their
/// options, and its answer is the store's, refusals in the store's words.
#[tokio::test]
async fn the_pane_lists_the_epics_items_and_answers_them() {
    let state = test_state().await;
    let e = epic(&state, "Orchestrated", None).await;
    let name = orchestrator_of(&state, e).await;
    let task = task_in(&state, e, json!({})).await;
    let raise = |about: &'static str| {
        let state = state.clone();
        let name = name.clone();
        async move {
            named_id(&ok_text(
                &tool_as(
                    &state,
                    "waiting-item_create",
                    json!({ "task_id": task, "about": about, "tried": "read it", "options": two_options() }),
                    as_orchestrator(&name),
                )
                .await,
            ))
        }
    };
    let first = raise("may I drop it?").await;
    let second = raise("may I keep it?").await;

    let items = pane_items(&state, e).await;
    let ids: Vec<i64> = items.iter().map(|i| i.id).collect();
    assert_eq!(ids, vec![first, second]);
    assert_eq!(items[0].about, "may I drop it?");
    assert_eq!(items[0].tried, "read it");
    assert_eq!(items[0].options.len(), 2);
    assert!(items[0].answer.is_none());

    assert_eq!(
        pane_answer(&state, first, Some(2), Some(" tell the team ")).await,
        crate::hooks::wire::PaneItemAnswer::Accepted
    );

    let items = pane_items(&state, e).await;
    let ids: Vec<i64> = items.iter().map(|i| i.id).collect();
    assert_eq!(ids, vec![second, first], "the answered item goes last");
    let answer = items[1].answer.clone().expect("an answer");
    assert_eq!(
        (answer.option, answer.text.as_deref()),
        (Some(2), Some("tell the team"))
    );

    let crate::hooks::wire::PaneItemAnswer::Refused { reason } =
        pane_answer(&state, first, Some(1), None).await
    else {
        panic!("took a second answer");
    };
    assert!(reason.contains("already answered"), "{reason}");

    let crate::hooks::wire::PaneItemAnswer::Refused { reason } =
        pane_answer(&state, second, Some(0), Some("go")).await
    else {
        panic!("took option 0");
    };
    assert!(
        reason.contains(&format!(
            "waiting item {second} has 2 options; there is no option 0"
        )),
        "{reason}"
    );
}

// -- the operator's rules for orchestrators (orchestrator-rules.allium) ---------

/// A state whose rules folder is a fresh temp dir.
async fn state_with_rules() -> (Arc<McpState>, tempfile::TempDir) {
    let db: Arc<dyn store::TaskStore> = Arc::new(
        Store::open_in_memory()
            .unwrap()
            .with_runner(Arc::new(crate::process::RealProcessRunner::default())),
    );
    rules_over(db)
}

fn rules_over(db: Arc<dyn store::TaskStore>) -> (Arc<McpState>, tempfile::TempDir) {
    let mut state = test_state_over_db(db);
    let rules = tempfile::tempdir().unwrap();
    Arc::get_mut(&mut state)
        .expect("the fixture's state is not shared yet")
        .orchestrator_rules = rules.path().join("rules");
    (state, rules)
}

/// A git clone at a temp path whose origin is on GitHub, saved as a repo path.
async fn saved_clone(state: &Arc<McpState>, github_path: &str) -> (tempfile::TempDir, String) {
    let dir = tempfile::tempdir().unwrap();
    for args in [
        vec!["init", "-q"],
        vec![
            "remote",
            "add",
            "origin",
            &format!("git@github.com:{github_path}.git"),
        ],
    ] {
        let status = std::process::Command::new("git")
            .args(&args)
            .current_dir(dir.path())
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }
    let path = dir.path().to_str().unwrap().to_string();
    state.db_write().save_repo_path(&path).await.unwrap();
    (dir, path)
}

/// OrchestratorRulesMcp: both tools are an orchestrator's own.
#[tokio::test]
async fn the_rules_tools_refuse_a_caller_that_is_no_orchestrator() {
    let (state, _rules) = state_with_rules().await;
    for (name, args) in [
        ("orchestrator-rules_read", json!({})),
        (
            "orchestrator-rule_propose",
            json!({"correction": "c", "reason": "r", "file": "general", "lines": "- x"}),
        ),
        (
            "orchestrator-rule_write",
            json!({"waiting_item_id": 1, "file": "general", "lines": "- x"}),
        ),
    ] {
        let resp = tool(&state, name, args).await;
        assert!(is_error(&resp), "{name} was not refused");
        assert!(
            error_message(&resp).contains("only an epic's orchestrator calls it"),
            "{}",
            error_message(&resp)
        );
    }
}

/// Proposes a rule change through orchestrator-rule_propose and returns
/// the item's id.
async fn propose(state: &Arc<McpState>, name: &str, change: Value) -> i64 {
    let mut args = json!({"correction": "rule general.md:1 covers this", "reason": "widen it"});
    args.as_object_mut()
        .unwrap()
        .extend(change.as_object().unwrap().clone());
    let raised = ok_text(
        &tool_as(
            state,
            "orchestrator-rule_propose",
            args,
            as_orchestrator(name),
        )
        .await,
    );
    named_id(&raised)
}

async fn answer(state: &Arc<McpState>, item: i64, option: u32) {
    ok_text(
        &tool(
            state,
            "waiting-item_answer",
            json!({"waiting_item_id": item, "option": option}),
        )
        .await,
    );
}

async fn read_rules(state: &Arc<McpState>, name: &str) -> String {
    ok_text(
        &tool_as(
            state,
            "orchestrator-rules_read",
            json!({}),
            as_orchestrator(name),
        )
        .await,
    )
}

async fn write_rule(
    state: &Arc<McpState>,
    name: &str,
    item: i64,
    change: Value,
) -> JsonRpcResponse {
    let mut args = json!({"waiting_item_id": item});
    args.as_object_mut()
        .unwrap()
        .extend(change.as_object().unwrap().clone());
    tool_as(
        state,
        "orchestrator-rule_write",
        args,
        as_orchestrator(name),
    )
    .await
}

#[tokio::test]
async fn rule_write_requires_the_exact_spaces_for_replacement_and_removal() {
    let (state, _rules) = state_with_rules().await;
    let e = epic(&state, "Orchestrated", None).await;
    let name = orchestrator_of(&state, e).await;
    std::fs::create_dir_all(&state.orchestrator_rules).unwrap();
    let path = state.orchestrator_rules.join("general.md");
    for (before, old, lines, other_old, other_lines, after) in [
        ("online", "on", "off", "on", "off ", "offline"),
        ("online", "on", "off \n", "on", "off", "off line"),
        ("on line", "on", "", "on ", "", " line"),
        ("on line", "on ", "", "on", "", "line"),
    ] {
        std::fs::write(&path, before).unwrap();
        let change = json!({"file":"general", "replaces":old, "lines":lines});
        let item = propose(&state, &name, change.clone()).await;
        answer(&state, item, 1).await;
        let other = json!({"file":"general", "replaces":other_old, "lines":other_lines});
        let refused = write_rule(&state, &name, item, other).await;
        assert!(is_error(&refused));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
        ok_text(&write_rule(&state, &name, item, change).await);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), after);
    }
}

async fn item_is_open(state: &McpState, id: i64) -> bool {
    state.db.waiting_item(id).await.unwrap().unwrap().is_open()
}

#[tokio::test]
async fn rule_write_retries_only_resolution_after_publication_and_refuses_drift() {
    use std::os::unix::fs::MetadataExt;
    let db = Arc::new(Store::open_in_memory().unwrap());
    let (state, _rules) = rules_over(db.clone());
    let e = epic(&state, "Orchestrated", None).await;
    let name = orchestrator_of(&state, e).await;
    let path = state.orchestrator_rules.join("general.md");
    std::fs::create_dir_all(&state.orchestrator_rules).unwrap();
    for (before, change, after) in [
        ("", json!({"file":"general","lines":"one "}), "one \n"),
        (
            "a",
            json!({"file":"general","replaces":"a","lines":"b"}),
            "b",
        ),
        (
            "a\nb",
            json!({"file":"general","replaces":"a","lines":""}),
            "b",
        ),
    ] {
        std::fs::write(&path, before).unwrap();
        let item = propose(&state, &name, change.clone()).await;
        answer(&state, item, 1).await;
        db.fail_next_item_resolution();
        let failed = write_rule(&state, &name, item, change.clone()).await;
        assert!(error_message(&failed).contains("could not resolve"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), after);
        assert!(item_is_open(&state, item).await);

        for drift in ["other", before] {
            std::fs::write(&path, drift).unwrap();
            let refused = write_rule(&state, &name, item, change.clone()).await;
            assert!(is_error(&refused));
            assert!(error_message(&refused).contains("general.md"));
            assert_eq!(std::fs::read_to_string(&path).unwrap(), drift);
            assert!(item_is_open(&state, item).await);
        }

        std::fs::write(&path, after).unwrap();
        let published = std::fs::File::open(&path).unwrap();
        ok_text(&write_rule(&state, &name, item, change).await);
        assert_eq!(
            std::fs::metadata(&path).unwrap().ino(),
            published.metadata().unwrap().ino()
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), after);
        assert!(!item_is_open(&state, item).await);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn rule_write_racing_appends_publish_each_approval_once() {
    let (state, _rules) = state_with_rules().await;
    let e = epic(&state, "Orchestrated", None).await;
    let name = orchestrator_of(&state, e).await;
    let a = json!({"file":"general","lines":"one"});
    let b = json!({"file":"general","lines":"two"});
    let first = propose(&state, &name, a.clone()).await;
    let second = propose(&state, &name, b.clone()).await;
    answer(&state, first, 1).await;
    answer(&state, second, 1).await;
    let start = Arc::new(tokio::sync::Barrier::new(3));
    let launch = |item, change| {
        let (state, name, start) = (state.clone(), name.clone(), start.clone());
        tokio::spawn(async move {
            start.wait().await;
            write_rule(&state, &name, item, change).await
        })
    };
    let (one, duplicate, two) = (
        launch(first, a.clone()),
        launch(first, a),
        launch(second, b),
    );
    assert_ne!(
        is_error(&one.await.unwrap()),
        is_error(&duplicate.await.unwrap())
    );
    ok_text(&two.await.unwrap());
    let bytes = std::fs::read_to_string(state.orchestrator_rules.join("general.md")).unwrap();
    assert!(
        matches!(bytes.as_str(), "one\ntwo\n" | "two\none\n"),
        "{bytes:?}"
    );
    for id in [first, second] {
        assert!(!item_is_open(&state, id).await);
    }
}

/// ProposeRuleChange, ProposalsShowPathAndLines: the item's Write it option
/// shows the file's absolute path and the change, and says what was said.
#[tokio::test]
async fn a_proposal_raises_an_item_showing_the_change() {
    let (state, rules) = state_with_rules().await;
    let e = epic(&state, "Orchestrated", None).await;
    let name = orchestrator_of(&state, e).await;

    let item = propose(
        &state,
        &name,
        json!({"file": "general", "lines": "- Answer wrap-up with rebase"}),
    )
    .await;

    let stored = state
        .db
        .list_waiting_items()
        .await
        .into_iter()
        .find(|i| i.id == item)
        .unwrap();
    assert_eq!(stored.epic_id, Some(e));
    assert_eq!(
        stored.about,
        "Change your rules for orchestrators in general.md?"
    );
    assert_eq!(
        stored.tried,
        "You said: rule general.md:1 covers this\nwiden it"
    );
    assert_eq!(stored.options[0].label, "Write it");
    assert!(stored.options[0].recommended);
    assert_eq!(
        stored.options[0].leads_to,
        format!(
            "In {}, add:\n    - Answer wrap-up with rebase",
            rules.path().join("rules/general.md").display()
        )
    );
    assert_eq!(stored.options[1].label, "Do not");
}

/// ProposeRuleChange: a change that would not apply is refused before any item.
// obligation: rule-failure.ProposeRuleChange.2
#[tokio::test]
async fn a_proposal_that_would_not_apply_is_refused() {
    let (state, _rules) = state_with_rules().await;
    let e = epic(&state, "Orchestrated", None).await;
    let name = orchestrator_of(&state, e).await;

    for (change, why) in [
        (json!({"file": "general", "lines": ""}), "lines is empty"),
        (
            json!({"file": "this_epic", "github_path": "acme/api", "lines": "- x"}),
            "github_path belongs only to file repo",
        ),
        (
            json!({"file": "this_epic", "epic_id": e, "lines": "- x"}),
            "epic_id",
        ),
        (
            json!({"file": "epic", "lines": "- x", "replaces": "- not there"}),
            "does not contain the replaces text",
        ),
        (json!({"file": "board", "lines": "- x"}), "board"),
        (
            json!({"file": "repo", "lines": "- x"}),
            "file repo needs github_path",
        ),
    ] {
        let mut args = json!({"correction": "c", "reason": "r"});
        args.as_object_mut()
            .unwrap()
            .extend(change.as_object().unwrap().clone());
        let resp = tool_as(
            &state,
            "orchestrator-rule_propose",
            args.clone(),
            as_orchestrator(&name),
        )
        .await;
        assert!(is_error(&resp), "{args} was not refused");
        assert!(
            error_message(&resp).contains(why),
            "{args}: {}",
            error_message(&resp)
        );
    }
    assert!(state.db.list_waiting_items().await.is_empty());
}

// obligation: enum-comparable.RulesFile
#[test]
fn both_rule_tools_offer_this_epic_separately_from_epic() {
    for name in ["orchestrator-rule_propose", "orchestrator-rule_write"] {
        let def = tool_def(name);
        let files = def["inputSchema"]["properties"]["file"]["enum"]
            .as_array()
            .unwrap();
        assert!(
            files.contains(&json!("epic")) && files.contains(&json!("this_epic")),
            "{name}"
        );
    }
}

// obligation: config-default.this_epic_file_pattern
// obligation: rule-success.ProposeRuleChange
// obligation: rule-success.OperatorApprovesRule
// obligation: rule-success.OperatorDeclinesRule
// obligation: surface-actor.OrchestratorRulesMcp
#[tokio::test]
async fn this_epic_binds_the_approval_and_the_numbered_read_to_the_callers_epic() {
    let (state, _rules) = state_with_rules().await;
    let parent = epic(&state, "Parent", None).await;
    let child = epic(&state, "Child", Some(parent)).await;
    let name = orchestrator_of(&state, parent).await;
    let unrelated = epic(&state, "Other", None).await;
    let other = orchestrator_of(&state, unrelated).await;
    let change = json!({"file": "this_epic", "lines": "Parent only\n\nAnother instruction"});
    let path = state.orchestrator_rules.join(format!("epics/{parent}.md"));
    let declined = propose(&state, &name, change.clone()).await;
    answer(&state, declined, 2).await;
    assert!(is_error(
        &write_rule(&state, &name, declined, change.clone()).await
    ));

    let item = propose(&state, &name, change.clone()).await;
    let proposal = state.db.waiting_item(item).await.unwrap().unwrap();
    assert!(proposal.options[0]
        .leads_to
        .contains(&path.display().to_string()));
    assert!(!path.exists());
    answer(&state, item, 1).await;
    assert!(is_error(
        &write_rule(&state, &other, item, change.clone()).await
    ));
    let mut redirected = change.clone();
    redirected["epic_id"] = json!(child);
    assert!(is_error(&write_rule(&state, &name, item, redirected).await));
    ok_text(&write_rule(&state, &name, item, change).await);
    assert_eq!(
        std::fs::read_to_string(path).unwrap(),
        "Parent only\n\nAnother instruction\n"
    );

    std::fs::write(
        state.orchestrator_rules.join(format!("epics/{child}.md")),
        "Child only\n",
    )
    .unwrap();
    let read = read_rules(&state, &name).await;
    assert!(
        read.contains(&format!(
            "epics/{parent}.md\n1: Parent only\n3: Another instruction"
        )),
        "{read}"
    );
    assert!(!read.contains("Child only"), "{read}");

    state
        .db_write()
        .switch_orchestrator_off(parent)
        .await
        .unwrap();
    let child_name = orchestrator_of(&state, child).await;
    let read = read_rules(&state, &child_name).await;
    assert!(
        read.contains(&format!("epics/{child}.md\n1: Child only")),
        "{read}"
    );
    assert!(!read.contains("Parent only"), "{read}");
}

/// NoFolderIsNormal, RuleWriteLandsInTheNamedFile, ThePromptAndTheReadAgree,
/// WriteNeedsTheOperatorsAnswer: once the operator picked Write it, the write
/// lands in the repo file of a repository the epic's tasks use, resolves the
/// item, and the next read shows it numbered.
#[tokio::test]
async fn an_orchestrator_writes_an_approved_repo_rule_and_reads_it_back() {
    let (state, rules) = state_with_rules().await;
    let e = epic(&state, "Orchestrated", None).await;
    let name = orchestrator_of(&state, e).await;
    let (_clone, path) = saved_clone(&state, "acme/api").await;
    task_in(&state, e, json!({ "repo_path": path })).await;

    let empty = read_rules(&state, &name).await;
    assert!(
        empty.contains("The operator has no rules for orchestrators yet"),
        "{empty}"
    );

    let change =
        json!({"file": "repo", "github_path": "acme/api", "lines": "- Answer wrap-up with rebase"});
    let item = propose(&state, &name, change.clone()).await;
    answer(&state, item, 1).await;
    let wrote = ok_text(&write_rule(&state, &name, item, change).await);
    let file = rules.path().join("rules/repos/acme__api.md");
    assert!(wrote.contains("repos/acme__api.md"), "{wrote}");
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "- Answer wrap-up with rebase\n"
    );
    assert!(state
        .db
        .list_waiting_items()
        .await
        .iter()
        .all(|i| i.id != item || !i.is_open()));

    let read = read_rules(&state, &name).await;
    assert!(
        read.contains("repos/acme__api.md\n1: - Answer wrap-up with rebase\n"),
        "{read}"
    );
}

/// WriteNeedsTheOperatorsAnswer: no answer, a no, a change other than the one
/// shown (a shorter wording, a removal, another file), or another epic's item
/// each refuse the write; a write uses its item up.
#[tokio::test]
async fn a_rule_write_without_the_operators_yes_is_refused() {
    let (state, rules) = state_with_rules().await;
    let e = epic(&state, "Orchestrated", None).await;
    let other = epic(&state, "Other", None).await;
    let name = orchestrator_of(&state, e).await;
    let other_name = orchestrator_of(&state, other).await;
    std::fs::create_dir_all(rules.path().join("rules")).unwrap();
    std::fs::write(
        rules.path().join("rules/general.md"),
        "- Answer merge questions\n",
    )
    .unwrap();
    let change = json!({"file": "general", "replaces": "- Answer merge questions", "lines": "- Answer merge questions when checks pass"});

    let unanswered = propose(&state, &name, change.clone()).await;
    let declined = propose(&state, &name, change.clone()).await;
    answer(&state, declined, 2).await;
    let approved = propose(&state, &name, change.clone()).await;
    answer(&state, approved, 1).await;
    let elsewhere = propose(&state, &other_name, change.clone()).await;
    answer(&state, elsewhere, 1).await;
    let with_text = propose(&state, &name, change.clone()).await;
    ok_text(
        &tool(
            &state,
            "waiting-item_answer",
            json!({"waiting_item_id": with_text, "option": 1, "text": "but say merge, not approve"}),
        )
        .await,
    );

    for (item, attempt, why) in [
        (
            unanswered,
            change.clone(),
            "has no answer from the operator yet",
        ),
        (
            declined,
            change.clone(),
            "the operator did not pick Write it",
        ),
        (
            approved,
            json!({"file": "general", "replaces": "- Answer merge questions", "lines": "- Answer merge questions when"}),
            "proposed a different change",
        ),
        (
            approved,
            json!({"file": "general", "replaces": "- Answer merge questions", "lines": ""}),
            "proposed a different change",
        ),
        (
            approved,
            json!({"file": "epic", "replaces": "- Answer merge questions", "lines": "- Answer merge questions when checks pass"}),
            "proposed a different change",
        ),
        (elsewhere, change.clone(), "is not an item of epic"),
        (with_text, change.clone(), "the operator typed an answer"),
    ] {
        let resp = write_rule(&state, &name, item, attempt.clone()).await;
        assert!(is_error(&resp), "{attempt} was not refused");
        assert!(
            error_message(&resp).contains(why),
            "{attempt}: {}",
            error_message(&resp)
        );
    }
    assert_eq!(
        std::fs::read_to_string(rules.path().join("rules/general.md")).unwrap(),
        "- Answer merge questions\n"
    );

    ok_text(&write_rule(&state, &name, approved, change.clone()).await);
    let again = write_rule(&state, &name, approved, change).await;
    assert!(is_error(&again));
    assert!(
        error_message(&again).contains("one answer allows one write"),
        "{}",
        error_message(&again)
    );
    assert_eq!(
        std::fs::read_to_string(rules.path().join("rules/general.md")).unwrap(),
        "- Answer merge questions when checks pass\n"
    );
}

/// mcp-task-tools.allium: AnswerWaitingItemViaMcp — an epic orchestrator or a
/// task agent cannot answer an item, so neither can approve a rule change.
#[tokio::test]
async fn only_the_operator_answers_a_waiting_item() {
    let (state, _rules) = state_with_rules().await;
    let e = epic(&state, "Orchestrated", None).await;
    let name = orchestrator_of(&state, e).await;
    let task = task_in(&state, e, json!({})).await;
    let item = propose(&state, &name, json!({"file": "general", "lines": "- x"})).await;

    for identity in [as_orchestrator(&name), CallerIdentity::Task(task)] {
        let resp = tool_as(
            &state,
            "waiting-item_answer",
            json!({"waiting_item_id": item, "option": 1}),
            identity,
        )
        .await;
        assert!(is_error(&resp));
        assert!(
            error_message(&resp).contains("only the operator answers waiting items"),
            "{}",
            error_message(&resp)
        );
    }
}

/// RuleWriteLandsInTheNamedFile: github_path goes with repo only, and must be
/// a repository of the caller's epic; board.md is not an epic orchestrator's.
#[tokio::test]
async fn a_rule_write_to_the_wrong_file_is_refused_and_writes_nothing() {
    let (state, rules) = state_with_rules().await;
    let e = epic(&state, "Orchestrated", None).await;
    let name = orchestrator_of(&state, e).await;
    let (_clone, path) = saved_clone(&state, "acme/api").await;
    task_in(&state, e, json!({ "repo_path": path })).await;
    let item = propose(&state, &name, json!({"file": "general", "lines": "- x"})).await;
    answer(&state, item, 1).await;

    for (change, why) in [
        (
            json!({"file": "repo", "lines": "- x"}),
            "file repo needs github_path",
        ),
        (
            json!({"file": "repo", "github_path": "acme/other", "lines": "- x"}),
            "is not a repository a task of epic",
        ),
        (
            json!({"file": "general", "github_path": "acme/api", "lines": "- x"}),
            "github_path belongs only to file repo",
        ),
        (json!({"file": "board", "lines": "- x"}), "board"),
    ] {
        let resp = write_rule(&state, &name, item, change.clone()).await;
        assert!(is_error(&resp), "{change} was not refused");
        assert!(
            error_message(&resp).contains(why),
            "{change}: {}",
            error_message(&resp)
        );
    }
    assert!(!rules.path().join("rules").exists());
}

#[test]
fn epic_tools_advertise_only_the_new_completion_setting() {
    for name in ["epic_create", "epic_update"] {
        assert_eq!(
            tool_def(name)["inputSchema"]["properties"]["ephemeral"]["type"],
            "boolean"
        );
        assert!(tool_def(name)["inputSchema"]["properties"]
            .get("ongoing")
            .is_none());
    }
}

// obligation: rule-success.BoardOrchestratorClosesEpic
// obligation: rule-entity-creation.BoardOrchestratorClosesEpic.1
// obligation: rule-failure.BoardOrchestratorClosesEpic.1
// obligation: rule-failure.BoardOrchestratorClosesEpic.2
// obligation: rule-failure.BoardOrchestratorClosesEpic.3
#[tokio::test]
async fn explicit_close_by_board_requires_an_idle_subtree_and_logs_the_reason_once() {
    let state = test_state().await;
    let e = epic(&state, "Owner", None).await;
    let child = epic(&state, "Below", Some(e)).await;
    let board = CallerIdentity::BoardOrchestrator(board_orchestrator(&state).await);
    let close = |reason: &str| {
        tool_as(
            &state,
            "epic_update",
            json!({"epic_id": e, "status":"done", "reason":reason}),
            board.clone(),
        )
    };
    assert!(is_error(&close("   ").await));
    let t = task_in(&state, child, json!({})).await;
    assert!(is_error(&close("too early").await));
    ok_text(
        &tool(
            &state,
            "task_update",
            json!({"task_ids":[t],"status":"done"}),
        )
        .await,
    );
    for id in [child, e] {
        assert_eq!(
            state.db.get_epic(id).await.unwrap().unwrap().status,
            TaskStatus::Backlog
        );
    }
    ok_text(&close("retiring project").await);
    assert!(is_error(&close("retiring project").await));
    assert_eq!(
        state.db.get_epic(e).await.unwrap().unwrap().status,
        TaskStatus::Done
    );
    let log = ok_text(&tool(&state, "board-orchestrator-log_search", json!({})).await);
    assert_eq!(log.matches("retiring project").count(), 1, "{log}");
    assert!(!log.contains("too early"));
}

// obligation: rule-failure.BoardOrchestratorClosesEpic.5
#[tokio::test]
async fn explicit_close_by_board_respects_descendant_items() {
    let state = test_state().await;
    let e = epic(&state, "Owner", None).await;
    let child = epic(&state, "Below", Some(e)).await;
    let name = orchestrator_of(&state, child).await;
    let board = CallerIdentity::BoardOrchestrator(board_orchestrator(&state).await);
    let option = |label: &str, recommended| crate::models::ItemOption {
        label: label.into(),
        leads_to: "x".into(),
        recommended,
    };
    let id = state
        .db
        .raise_waiting_item(
            &name,
            None,
            "which?",
            "asked",
            &[option("yes", true), option("no", false)],
        )
        .await
        .unwrap();
    let close = || {
        tool_as(
            &state,
            "epic_update",
            json!({"epic_id":e,"status":"done","reason":"retire"}),
            board.clone(),
        )
    };
    assert!(is_error(&close().await));
    state.db.resolve_waiting_item(id).await.unwrap();
    ok_text(&close().await);
}
#[test]
fn epic_tools_advertise_the_default_task_model() {
    let aliases =
        |name| tool_def(name)["inputSchema"]["properties"]["default_task_model"]["enum"].clone();
    assert_eq!(
        aliases("epic_create"),
        json!(["haiku", "sonnet", "opus", "fable", "gpt-6.3-astra"])
    );
    assert_eq!(
        aliases("epic_update"),
        json!(["haiku", "sonnet", "opus", "fable", "gpt-6.3-astra", null])
    );
}

// obligation: entity-optional.Epic.default_task_model
#[tokio::test]
async fn default_task_model_is_independent_and_clearable() {
    let state = test_state().await;
    let args = json!({
        "title": "Models",
        "default_task_model": "gpt-6.3-astra",
        "orchestrator_model": "haiku"
    });
    ok_text(&tool(&state, "epic_create", args).await);
    let parent = state
        .db
        .list_epics()
        .await
        .into_iter()
        .find(|e| e.title == "Models")
        .unwrap()
        .id;
    let child = epic(&state, "Sub", Some(parent)).await;
    let detail = epic_detail(&state, child).await;
    assert!(
        detail.contains("Task model: unset (effective: gpt-6.3-astra)"),
        "{detail}"
    );
    ok_text(
        &tool(
            &state,
            "epic_update",
            json!({"epic_id":child,"default_task_model":"opus"}),
        )
        .await,
    );
    ok_text(
        &tool(
            &state,
            "epic_update",
            json!({"epic_id":child,"title":"Changed"}),
        )
        .await,
    );
    assert!(epic_detail(&state, child)
        .await
        .contains("Task model: opus (effective: opus)"));
    ok_text(
        &tool(
            &state,
            "epic_update",
            json!({"epic_id":child,"default_task_model":null}),
        )
        .await,
    );
    assert!(epic_detail(&state, child)
        .await
        .contains("Task model: unset (effective: gpt-6.3-astra)"));
    assert!(epic_detail(&state, parent)
        .await
        .contains("Orchestrator: off, model haiku"));
}

#[tokio::test]
async fn epic_create_marks_an_epic_ephemeral_and_the_read_says_so() {
    let state = test_state().await;
    ok_text(
        &tool(
            &state,
            "epic_create",
            json!({ "title": "Hexed", "ephemeral": true }),
        )
        .await,
    );
    let created = state
        .db
        .list_epics()
        .await
        .into_iter()
        .max_by_key(|e| e.id)
        .unwrap();
    assert!(created.ephemeral);
    assert!(epic_detail(&state, created.id)
        .await
        .contains("\nEphemeral: yes"));

    let plain = epic(&state, "Plain", None).await;
    assert!(epic_detail(&state, plain).await.contains("Ephemeral: no"));
    let list = ok_text(&tool(&state, "epic_search", json!({})).await);
    assert!(list
        .lines()
        .any(|l| l.contains("Hexed") && l.contains("[ephemeral]")));
    ok_text(
        &tool(
            &state,
            "epic_update",
            json!({"epic_id":created.id,"ephemeral":false}),
        )
        .await,
    );
    assert!(
        !state
            .db
            .get_epic(created.id)
            .await
            .unwrap()
            .unwrap()
            .ephemeral
    );
}

#[tokio::test]
async fn board_edit_that_would_close_by_lifetime_requires_a_separate_close() {
    let state = test_state().await;
    let board = CallerIdentity::BoardOrchestrator(board_orchestrator(&state).await);
    let e = epic(&state, "Owner", None).await;
    let child = epic(&state, "Below", Some(e)).await;
    ok_text(
        &tool(
            &state,
            "epic_update",
            json!({"epic_id": child, "status": "done"}),
        )
        .await,
    );
    let enable = json!({"epic_id": e, "ephemeral": true});
    let refusal = tool_as(&state, "epic_update", enable.clone(), board.clone()).await;
    assert_error(&refusal, "status done alone with a reason");
    let row = state.epic_svc.get_epic(e).await.unwrap();
    assert!(!row.ephemeral);
    assert_eq!(row.status, TaskStatus::Backlog);
    let close = json!({"epic_id": e, "status": "done", "reason": "retired"});
    ok_text(&tool_as(&state, "epic_update", close, board.clone()).await);
    ok_text(&tool_as(&state, "epic_update", enable, board).await);
    assert!(state.epic_svc.get_epic(e).await.unwrap().ephemeral);
}
