use super::*;
use crate::dispatch::mock_sequence::DispatchScript;
use crate::models::test_tmux_window;

// -- update_task boundary parity ---------------------------------------------
//
// These guard the `mcp_args!` generation itself (see `src/mcp/handlers/args.rs`
// for what it emits and why): that the schema is well-formed, that every name it
// advertises is one the parser accepts, and that every advertised field still
// reaches the service params.

fn update_task_schema() -> serde_json::Value {
    crate::mcp::handlers::tasks::update_task_schema()
}

/// The advertised property set is exactly the struct's field set. A schema
/// property the struct does not have would be a runtime `-32602` on the first
/// agent that believed the schema.
#[test]
fn update_task_schema_properties_match_the_args_struct() {
    let schema = update_task_schema();
    let mut advertised: Vec<&str> = schema["properties"]
        .as_object()
        .expect("properties must be an object")
        .keys()
        .map(String::as_str)
        .collect();
    advertised.sort_unstable();

    let mut declared: Vec<&str> = crate::mcp::handlers::tasks::UpdateTaskArgs::FIELD_NAMES.to_vec();
    declared.sort_unstable();

    assert_eq!(advertised, declared);
}

/// The JSON type a property really is, ignoring a nullable field's `"null"`
/// alternative. `"type"` is either a bare string or an array of them.
fn nominal_type(ty: &serde_json::Value) -> Option<&str> {
    match ty {
        serde_json::Value::String(s) => Some(s.as_str()),
        serde_json::Value::Array(members) => members
            .iter()
            .filter_map(serde_json::Value::as_str)
            .find(|m| *m != "null"),
        _ => None,
    }
}

/// Every advertised field name is one `deny_unknown_fields` accepts. This is
/// the leg that used to fail at runtime: a schema/struct name mismatch was a
/// `-32602 Invalid arguments` rather than a build or test failure.
#[test]
fn every_advertised_update_task_field_is_accepted_by_the_parser() {
    let schema = update_task_schema();
    let properties = schema["properties"].as_object().unwrap();

    // One representative valid value per JSON type the schema advertises. The
    // point is name acceptance, not value validation, so enums use their first
    // advertised member.
    for (name, spec) in properties {
        let value = match spec.get("enum").and_then(|e| e.as_array()) {
            Some(members) => members
                .iter()
                .find(|m| !m.is_null())
                .expect("an enum must advertise at least one non-null member")
                .clone(),
            // A nullable field advertises `["<type>", "null"]`. Clearing is
            // covered elsewhere; here the representative value is the
            // non-null half.
            None => match nominal_type(&spec["type"]) {
                Some("integer") => json!(1),
                Some("boolean") => json!(true),
                Some("string") if name.ends_with("_id") => {
                    json!("0194ed5b-f38a-71a7-93fe-7d246f200001")
                }
                Some("string") => json!("x"),
                other => panic!("field {name} has unhandled schema type {other:?}"),
            },
        };
        let args =
            json!({ "task_id": "0194ed5b-f38a-71a7-93fe-7d246f200001", (name.as_str()): value });
        let parsed = serde_json::from_value::<crate::mcp::handlers::tasks::UpdateTaskArgs>(args);
        assert!(
            parsed.is_ok(),
            "schema advertises {name} but the args struct rejects it: {:?}",
            parsed.err()
        );
    }
}

/// `task_id` must stay the only required field — every other one is a no-op
/// when absent, so it is the only one the tool cannot work without.
/// (`tool_schemas_have_consistent_required_fields` in `tests/mod.rs` already
/// checks registry-wide that `required` names real properties.)
#[test]
fn update_task_schema_required_list_is_task_id_only() {
    assert_eq!(update_task_schema()["required"], json!(["task_id"]));
}

/// Every property carries a description — the schema is the only documentation
/// an agent sees for these fields.
#[test]
fn every_update_task_property_is_documented() {
    for (name, spec) in update_task_schema()["properties"].as_object().unwrap() {
        assert!(
            spec.get("description")
                .and_then(|d| d.as_str())
                .is_some_and(|d| !d.is_empty()),
            "field {name} has no description"
        );
    }
}

/// The mapping leg: sending every advertised field in one call must report
/// every corresponding params field as updated. A field present in the struct
/// and the schema but dropped on the way to `UpdateTaskParams` would be
/// silently ignored — the failure mode this whole boundary exists to prevent.
#[tokio::test]
async fn update_task_maps_every_advertised_field_to_params() {
    let state = test_state().await;
    let task_id = create_task_fixture(&state).await;
    let epic = state.db_write().create_epic("E", "", None).await.unwrap();

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "task_update",
            "arguments": {
                "task_ids": [task_id],
                "status": "running",
                "plan_path": "/plans/p.md",
                "title": "new title",
                "description": "new description",
                "repo_path": "/repo",
                "sort_order": 3,
                "url": "https://github.com/org/repo/pull/1",
                "url_type": "pr",
                "tag": "bug",
                "sub_status": "active",
                "epic_id": epic.id,
                "base_branch": "develop",
                "wrap_up_mode": "pr",
                "model": "opus",
                "code_mode_off": true,
                "auto_run_plan": true,
                "phoenix": true,
                "schedule": "0 9 * * 1",
            }
        })),
    )
    .await;

    let text = resp.result.as_ref().unwrap()["content"][0]["text"]
        .as_str()
        .unwrap()
        .to_string();

    // Only the `[manual]` fields are exempt, and the exemption set is derived
    // from the macro rather than hand-listed — so declaring a new `[manual]`
    // field cannot quietly widen what this test forgives.
    let manual = crate::mcp::handlers::tasks::UpdateTaskArgs::manual_fields();
    for field in crate::mcp::handlers::tasks::UpdateTaskArgs::FIELD_NAMES {
        if manual.contains(field) {
            continue;
        }
        assert!(
            text.contains(field),
            "update_task did not report {field} as updated: {text}"
        );
    }

    // `url` is `[manual]` but the handler does map it, so assert it explicitly
    // rather than letting the exemption above cover for a regression there.
    // (`url_type` has no params field of its own — it folds into `url`.)
    assert!(
        text.contains("url"),
        "update_task did not report url as updated: {text}"
    );
}

// -- update_task tests -------------------------------------------------------

#[tokio::test]
async fn update_task_valid() {
    let state = test_state().await;
    let task_id = create_task_fixture(&state).await;

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "task_update",
            "arguments": { "task_ids": [task_id], "status": "running" }
        })),
    )
    .await;
    assert!(resp.result.is_some());
    assert!(resp.error.is_none());

    let task = state.db.get_task(task_id).await.unwrap().unwrap();
    assert_eq!(task.status, crate::models::TaskStatus::Running);
}

#[tokio::test]
async fn update_task_invalid_status() {
    let state = test_state().await;
    let task_id = create_task_fixture(&state).await;

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "task_update",
            "arguments": { "task_ids": [task_id], "status": "bogus" }
        })),
    )
    .await;
    assert_error(&resp, "unknown variant `bogus`");
}

/// mcp-task-tools.allium: UpdateTaskViaMcp no longer names `archived` at
/// all — it is not a TaskStatus any more (core.allium), so the value fails
/// to decode exactly like any other unknown status, and the task is unchanged.
#[tokio::test]
async fn update_task_rejects_archived_as_an_unknown_status() {
    let state = test_state().await;
    let task_id = create_task_fixture(&state).await;
    let before = state.db.get_task(task_id).await.unwrap().unwrap().status;

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "task_update",
            "arguments": { "task_ids": [task_id], "status": "archived" }
        })),
    )
    .await;
    assert_error(&resp, "unknown variant `archived`");

    let task = state.db.get_task(task_id).await.unwrap().unwrap();
    assert_eq!(task.status, before);
}

// -- task_update(status="done") — MarkTaskDoneViaMcp ------------------------
//
// A dedicated close-only path (mcp-task-tools.allium: MarkTaskDoneViaMcp),
// distinct from ExitSessionViaMcp: no exit token, reachable for a session
// caller or a dispatched agent acting on a task other than its own, never for
// a dispatched agent closing itself. See dispatch.rs's CloseFixture-based
// tests for the tmux-teardown parity with exit_session.

#[tokio::test]
async fn update_task_done_marks_task_done_for_session_caller() {
    let state = test_state().await;
    let task_id = create_task_fixture(&state).await;

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "task_update",
            "arguments": { "task_ids": [task_id], "status": "done" }
        })),
    )
    .await;
    assert!(
        resp.error.is_none(),
        "expected success, got: {:?}",
        resp.error
    );
    assert_eq!(
        extract_response_text(&resp),
        format!("{} marked done.", task_ref_of(&state, task_id).await)
    );

    let task = state.db.get_task(task_id).await.unwrap().unwrap();
    assert_eq!(task.status, crate::models::TaskStatus::Done);
    assert_eq!(
        task.sub_status,
        crate::models::SubStatus::default_for(crate::models::TaskStatus::Done)
    );
    assert!(
        task.completed_at.is_some(),
        "entering done should stamp the completion time"
    );
}

/// Re-closing an already-done task is a no-op for its completion time:
/// the module's `close_task` treats done -> done as no transition
/// (`RequestCloseTask`), so the first completion stands. A task that was
/// already finished did not finish again.
#[tokio::test]
async fn update_task_done_reclose_keeps_existing_completed_at() {
    let state = test_state().await;
    let task_id = create_task_fixture(&state).await;

    call(
        &state,
        "tools/call",
        Some(json!({
            "name": "task_update",
            "arguments": { "task_ids": [task_id], "status": "done" }
        })),
    )
    .await;
    let first_completed_at = state
        .db
        .get_task(task_id)
        .await
        .unwrap()
        .unwrap()
        .completed_at;

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "task_update",
            "arguments": { "task_ids": [task_id], "status": "done" }
        })),
    )
    .await;
    assert!(
        resp.error.is_none(),
        "re-closing an already-done task must succeed"
    );

    let second_completed_at = state
        .db
        .get_task(task_id)
        .await
        .unwrap()
        .unwrap()
        .completed_at;
    assert_eq!(
        first_completed_at, second_completed_at,
        "re-closing an already-done task must not re-date it"
    );
}

#[tokio::test]
async fn update_task_done_rejects_when_combined_with_other_fields() {
    let state = test_state().await;
    let task_id = create_task_fixture(&state).await;

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "task_update",
            "arguments": { "task_ids": [task_id], "status": "done", "title": "new title" }
        })),
    )
    .await;
    assert_error(&resp, "must be the only field set");
    assert_error(&resp, "title");

    let task = state.db.get_task(task_id).await.unwrap().unwrap();
    assert_ne!(task.status, crate::models::TaskStatus::Done);
    assert_eq!(
        task.title, "Test Task",
        "a rejected close must not mutate the task"
    );
}

/// `url_type` has no params-level slot without a `url` alongside it (it is a
/// `[manual]` field only ever consumed inside the non-empty-`url` branch), so
/// checking field-exclusivity against `UpdateTaskParams` would let this
/// combination through unnoticed. This exercises the fix: the raw-args check
/// in `other_update_task_fields_set` catches it directly.
#[tokio::test]
async fn update_task_done_rejects_when_combined_with_bare_url_type() {
    let state = test_state().await;
    let task_id = create_task_fixture(&state).await;

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "task_update",
            "arguments": { "task_ids": [task_id], "status": "done", "url_type": "pr" }
        })),
    )
    .await;
    assert_error(&resp, "must be the only field set");
    assert_error(&resp, "url_type");

    let task = state.db.get_task(task_id).await.unwrap().unwrap();
    assert_ne!(task.status, crate::models::TaskStatus::Done);
}

/// The done-only check runs before the url/url_type pairing validation, so a
/// `status="done"` call combined with `url` (missing its required `url_type`)
/// still gets MarkTaskDoneViaMcp's own close-only error naming `url` — not
/// the sibling rule's "url_type is required when url is set" — and the task
/// is untouched either way.
#[tokio::test]
async fn update_task_done_combined_with_url_reports_the_close_only_error_first() {
    let state = test_state().await;
    let task_id = create_task_fixture(&state).await;

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "task_update",
            "arguments": {
                "task_ids": [task_id],
                "status": "done",
                "url": "https://github.com/acme/repo/pull/1"
            }
        })),
    )
    .await;
    assert_error(&resp, "must be the only field set");
    assert_error(&resp, "url");

    let task = state.db.get_task(task_id).await.unwrap().unwrap();
    assert_ne!(task.status, crate::models::TaskStatus::Done);
}

#[tokio::test]
async fn update_task_done_rejects_dispatched_agent_closing_its_own_task() {
    let state = test_state().await;
    let task_id = create_task_fixture(&state).await;

    let resp = call_as(
        &state,
        "tools/call",
        Some(json!({
            "name": "task_update",
            "arguments": { "task_ids": [task_id], "status": "done" }
        })),
        CallerIdentity::Task(task_id),
    )
    .await;
    assert_error(&resp, "Cannot mark your own task done");

    let task = state.db.get_task(task_id).await.unwrap().unwrap();
    assert_ne!(task.status, crate::models::TaskStatus::Done);
}

#[tokio::test]
async fn update_task_done_allows_dispatched_agent_closing_a_different_task() {
    let state = test_state().await;
    let caller_task = create_task_fixture(&state).await;
    let other_task = create_task_fixture(&state).await;

    let resp = call_as(
        &state,
        "tools/call",
        Some(json!({
            "name": "task_update",
            "arguments": { "task_ids": [other_task], "status": "done" }
        })),
        CallerIdentity::Task(caller_task),
    )
    .await;
    assert!(
        resp.error.is_none(),
        "expected success, got: {:?}",
        resp.error
    );

    let task = state.db.get_task(other_task).await.unwrap().unwrap();
    assert_eq!(task.status, crate::models::TaskStatus::Done);
}

#[tokio::test]
async fn update_task_done_unknown_task_errors() {
    let state = test_state().await;

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "task_update",
            "arguments": { "task_ids": ["0194ed5b-f38a-71a7-93fe-7d246f20270f"], "status": "done" }
        })),
    )
    .await;
    assert_error(&resp, "Task 0194ed5b-f38a-71a7-93fe-7d246f20270f not found");
}

/// UpdateTaskViaMcp: a bookmark-only call on an unknown task gets the same
/// NotFound every other task lookup answers.
#[tokio::test]
async fn update_task_bookmark_only_unknown_task_is_not_found() {
    let state = test_state().await;

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "task_update",
            "arguments": { "task_ids": ["0194ed5b-f38a-71a7-93fe-7d246f20270f"], "bookmarked": true }
        })),
    )
    .await;
    assert_error(&resp, "Task 0194ed5b-f38a-71a7-93fe-7d246f20270f not found");
}

#[tokio::test]
async fn update_task_done_reachable_from_backlog_with_no_window_or_epic() {
    let state = test_state().await;
    // create_task_fixture leaves the task in Backlog with no worktree/epic —
    // the dedicated close path has no precondition on either.
    let task_id = create_task_fixture(&state).await;
    let task = state.db.get_task(task_id).await.unwrap().unwrap();
    assert_eq!(task.status, crate::models::TaskStatus::Backlog);
    assert!(task.tmux_window.is_none());
    assert!(task.epic_id.is_none());

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "task_update",
            "arguments": { "task_ids": [task_id], "status": "done" }
        })),
    )
    .await;
    assert!(
        resp.error.is_none(),
        "expected success, got: {:?}",
        resp.error
    );
    assert_eq!(
        state.db.get_task(task_id).await.unwrap().unwrap().status,
        crate::models::TaskStatus::Done
    );
}

#[tokio::test]
async fn update_task_still_allows_other_statuses() {
    let state = test_state().await;
    let task_id = create_task_fixture(&state).await;

    for status in &["running", "review", "ready", "backlog"] {
        let resp = call(
            &state,
            "tools/call",
            Some(json!({
                "name": "task_update",
                "arguments": { "task_ids": [task_id], "status": status }
            })),
        )
        .await;
        assert!(
            resp.error.is_none(),
            "status={status} should be allowed, got: {:?}",
            resp.error
        );
    }
}

/// The done-status rejection above is one-directional: it blocks moving a task
/// INTO done, but not out of it. So every destination this tool accepts is
/// reachable from a done task, and none of them may be refused by the gate.
/// What leaving done does to the completion fields is the other half: nothing
/// at all. `completed_at` records the LAST completion and survives the move
/// (tasks.allium, ConfirmDone), and `sort_order` is manual ordering no status
/// write touches — so a task's hand-set position survives a round trip.
/// Spec: `UpdateTaskViaMcp` in docs/specs/mcp-task-tools.allium.
#[tokio::test]
async fn update_task_done_rejection_does_not_block_leaving_done() {
    let state = test_state().await;
    let finished = chrono::DateTime::from_timestamp(1_700_000_000, 0).unwrap();

    for status in &["backlog", "running", "review"] {
        let task_id = create_task_fixture(&state).await;

        state
            .db_write()
            .patch_task(
                task_id,
                &store::TaskPatch::new()
                    .status(TaskStatus::Done)
                    .completed_at(Some(finished))
                    .sort_order(Some(7)),
                &crate::models::ChangeActor::Operator,
            )
            .await
            .unwrap();

        let resp = call(
            &state,
            "tools/call",
            Some(json!({
                "name": "task_update",
                "arguments": { "task_ids": [task_id], "status": status }
            })),
        )
        .await;
        assert!(!is_error(&resp), "status={status}: {:?}", resp);

        let task = state.db.get_task(task_id).await.unwrap().unwrap();
        assert_eq!(
            task.completed_at,
            Some(finished),
            "leaving done -> {status} must keep completed_at"
        );
        assert_eq!(
            task.sort_order,
            Some(7),
            "leaving done -> {status} must keep the manual sort_order"
        );
    }
}

#[tokio::test]
async fn update_task_missing_args() {
    let state = test_state().await;
    let resp = call(
        &state,
        "tools/call",
        Some(json!({ "name": "task_update", "arguments": {} })),
    )
    .await;
    assert!(is_error(&resp));
}

#[tokio::test]
async fn get_task_found() {
    let state = test_state().await;
    let task_id = state
        .db_write()
        .create_task(
            CreateTaskRequest {
                description: "desc",
                ..CreateTaskRequest::fixture("My Task", "/repo")
            },
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "task_search",
            "arguments": { "task_id": task_id }
        })),
    )
    .await;
    let result = resp.result.unwrap();
    let text = result["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("My Task"));
}

#[tokio::test]
async fn get_task_not_found() {
    let state = test_state().await;
    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "task_search",
            "arguments": { "task_id": "0194ed5b-f38a-71a7-93fe-7d246f20270f" }
        })),
    )
    .await;
    assert!(is_error(&resp));
    assert!(error_message(&resp).contains("not found"));
}

#[tokio::test]
async fn create_task_minimal() {
    let state = test_state().await;
    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "task_create",
            "arguments": {
                "title": "New Task",
                "repo_path": "/my/repo",
                "epic_id": null,
            }
        })),
    )
    .await;
    assert!(resp.error.is_none());
    let result = resp.result.unwrap();
    let text = result["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("created"));

    // Verify task was created in DB
    let tasks = state.db.list_all().await;
    assert_eq!(tasks.len(), 1);
    // The reply keeps the id and adds the display name and title.
    assert_eq!(
        text,
        format!("{} created", task_ref_of(&state, tasks[0].id).await)
    );
    assert!(text.contains("\"New Task\""), "{text}");
    assert_eq!(tasks[0].title, "New Task");
    assert_eq!(tasks[0].status, TaskStatus::Backlog);
    assert!(tasks[0].plan_path.is_none());
}

#[tokio::test]
async fn create_task_with_plan_stays_backlog() {
    let dir = tempfile::tempdir().unwrap();
    let plan_file = dir.path().join("plan.md");
    std::fs::write(&plan_file, "# Plan").unwrap();

    let state = test_state().await;
    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "task_create",
            "arguments": {
                "title": "Planned Task",
                "repo_path": "/my/repo",
                "epic_id": null,
                "plan_path": plan_file.to_string_lossy(),
            }
        })),
    )
    .await;
    assert!(resp.error.is_none());

    let tasks = state.db.list_all().await;
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].status, TaskStatus::Backlog);
    let stored = tasks[0].plan_path.as_deref().unwrap();
    assert!(
        std::path::Path::new(stored).is_absolute(),
        "plan path should be absolute, got: {stored}"
    );
    assert_eq!(
        stored,
        std::fs::canonicalize(&plan_file).unwrap().to_string_lossy()
    );
}

#[tokio::test]
async fn create_task_with_description() {
    let state = test_state().await;
    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "task_create",
            "arguments": {
                "title": "Described Task",
                "repo_path": "/repo",
                "epic_id": null,
                "description": "Some details",
            }
        })),
    )
    .await;
    assert!(resp.error.is_none());

    let tasks = state.db.list_all().await;
    assert_eq!(tasks[0].description, "Some details");
}

/// `CreateTaskViaMcp`'s `signal`: advertised in the schema as a boolean.
#[test]
fn create_task_schema_advertises_a_boolean_signal() {
    let def = tool_def("task_create");
    assert_eq!(
        def["inputSchema"]["properties"]["signal"]["type"],
        "boolean"
    );
    let required = def["inputSchema"]["required"].as_array().unwrap();
    assert!(
        !required.iter().any(|r| r == "signal"),
        "signal is optional"
    );
}

/// A state over a concrete in-memory store the test can also subscribe and read
/// unseen marks through, with one epic its user does not follow.
async fn signal_fixture() -> (Arc<McpState>, Arc<Store>, crate::models::EpicId) {
    let store = Arc::new(Store::open_in_memory().unwrap());
    let (state, _) = state_over(
        store.clone(),
        Arc::new(MockProcessRunner::new(vec![]).with_no_default_branch()),
        None,
        None,
        None,
    );
    let epic = crate::store::EpicCrud::create_epic(&*store, "E", "", None)
        .await
        .unwrap()
        .id;
    (state, store, epic)
}

async fn create_in_epic(state: &Arc<McpState>, epic: crate::models::EpicId, extra: Value) {
    let mut arguments = json!({ "title": "T", "repo_path": "/repo", "epic_id": epic });
    arguments
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    let resp = call(
        state,
        "tools/call",
        Some(json!({ "name": "task_create", "arguments": arguments })),
    )
    .await;
    assert!(resp.error.is_none(), "{:?}", resp.error);
}

#[tokio::test]
async fn create_task_with_signal_marks_it_unseen_for_whoever_sees_the_epic() {
    let (state, store, epic) = signal_fixture().await;

    create_in_epic(&state, epic, json!({ "signal": true })).await;

    let tasks = state.db.list_all().await;
    assert_eq!(
        crate::store::BoardReads::unseen_task_ids(&*store).await,
        vec![tasks[0].id]
    );
}

#[tokio::test]
async fn create_task_without_signal_marks_nothing() {
    let (state, store, epic) = signal_fixture().await;

    create_in_epic(&state, epic, json!({})).await;
    create_in_epic(&state, epic, json!({ "signal": false })).await;

    assert!(crate::store::BoardReads::unseen_task_ids(&*store)
        .await
        .is_empty());
}

#[tokio::test]
async fn create_task_with_signal_and_no_epic_is_created_unmarked() {
    let (state, store, _) = signal_fixture().await;

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "task_create",
            "arguments": { "title": "T", "repo_path": "/repo", "epic_id": null, "signal": true }
        })),
    )
    .await;

    assert!(resp.error.is_none());
    assert_eq!(state.db.list_all().await.len(), 1);
    assert!(crate::store::BoardReads::unseen_task_ids(&*store)
        .await
        .is_empty());
}

#[tokio::test]
async fn create_task_missing_title() {
    let state = test_state().await;
    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "task_create",
            "arguments": { "repo_path": "/repo", "epic_id": null }
        })),
    )
    .await;
    assert!(is_error(&resp));
}

// An unknown argument name is a typo or a stale/removed field — without
// `deny_unknown_fields` it is silently dropped instead of surfacing as an error.
#[tokio::test]
async fn create_task_unknown_field_returns_error() {
    let state = test_state().await;
    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "task_create",
            "arguments": { "title": "t", "repo_path": "/repo", "epic_id": null, "bogus_field": "x" }
        })),
    )
    .await;
    assert_error(&resp, "bogus_field");
}

// -- String task_id coercion (Claude Code sends integers as strings) ------

#[tokio::test]
async fn update_task_accepts_string_task_id() {
    let state = test_state().await;
    let task_id = state
        .db_write()
        .create_task(
            CreateTaskRequest {
                description: "desc",
                ..CreateTaskRequest::fixture("Test", "/repo")
            },
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "task_update",
            "arguments": { "task_ids": [task_id.to_string()], "status": "running" }
        })),
    )
    .await;
    assert!(
        resp.error.is_none(),
        "update_task should accept string task_id, got: {:?}",
        resp.error
    );

    let task = state.db.get_task(task_id).await.unwrap().unwrap();
    assert_eq!(task.status, crate::models::TaskStatus::Running);
}

pub(super) fn extract_created_task_id(resp: &JsonRpcResponse) -> crate::models::TaskId {
    let result = resp.result.as_ref().expect("expected ok response");
    let text = result["content"][0]["text"].as_str().expect("text field");
    // `Task <id> (<name>, "<title>") created`
    let id_str = text
        .strip_prefix("Task ")
        .and_then(|s| s.strip_suffix(" created"))
        .and_then(|s| s.split(' ').next())
        .expect("expected 'Task <id> (...) created'");
    id_str.parse().expect("task UUID")
}

mod agent_state;
mod archived;
mod base_branch;
mod code_mode;
mod epic_tree;
mod mock_service;
mod model;
mod query;
mod repo_history;
mod schedule;
mod sub_status;
mod task_search;

// -- Bookmarks (`tasks.allium: SetBookmark`; `mcp-task-tools.allium:
//    UpdateTaskViaMcp`'s `bookmarked`) ---------------------------------------

async fn tool_call(state: &Arc<McpState>, name: &str, arguments: Value) -> JsonRpcResponse {
    call(
        state,
        "tools/call",
        Some(json!({ "name": name, "arguments": arguments })),
    )
    .await
}

fn text_of(resp: &JsonRpcResponse) -> String {
    assert!(!is_error(resp), "{}", error_message(resp));
    extract_response_text(resp)
}

#[test]
fn update_and_list_schemas_advertise_a_boolean_bookmarked() {
    for tool in ["task_update", "task_search"] {
        let def = tool_def(tool);
        assert_eq!(
            def["inputSchema"]["properties"]["bookmarked"]["type"], "boolean",
            "{tool}"
        );
    }
}

#[tokio::test]
async fn update_tasks_bookmarked_sets_and_clears_this_persons_bookmark() {
    let (state, store, epic) = signal_fixture().await;
    create_in_epic(&state, epic, json!({})).await;
    let task = state.db.list_all().await[0].id;

    let set = tool_call(
        &state,
        "task_update",
        json!({ "task_ids": [task], "bookmarked": true }),
    )
    .await;
    assert!(text_of(&set).contains("bookmarked"), "{}", text_of(&set));
    assert_eq!(
        crate::store::TaskRead::bookmarked_task_ids(&*store).await,
        vec![task]
    );
    let detail = text_of(&tool_call(&state, "task_search", json!({ "task_id": task })).await);
    assert!(detail.contains("\nBookmarked: yes"), "{detail}");
    let rows = text_of(&tool_call(&state, "task_search", json!({})).await);
    assert!(rows.contains(" bookmarked"), "{rows}");

    tool_call(
        &state,
        "task_update",
        json!({ "task_ids": [task], "bookmarked": false }),
    )
    .await;
    assert!(crate::store::TaskRead::bookmarked_task_ids(&*store)
        .await
        .is_empty());
    let detail = text_of(&tool_call(&state, "task_search", json!({ "task_id": task })).await);
    assert!(!detail.contains("Bookmarked"), "{detail}");
}

#[tokio::test]
async fn list_tasks_bookmarked_filter_keeps_only_this_persons_bookmarks() {
    let (state, _store, epic) = signal_fixture().await;
    create_in_epic(&state, epic, json!({ "title": "marked" })).await;
    create_in_epic(&state, epic, json!({ "title": "plain" })).await;
    let marked = state
        .db
        .list_all()
        .await
        .into_iter()
        .find(|t| t.title == "marked")
        .unwrap()
        .id;
    tool_call(
        &state,
        "task_update",
        json!({ "task_ids": [marked], "bookmarked": true }),
    )
    .await;

    let only = text_of(&tool_call(&state, "task_search", json!({ "bookmarked": true })).await);
    assert!(only.contains("marked") && !only.contains("plain"), "{only}");
    let others = text_of(&tool_call(&state, "task_search", json!({ "bookmarked": false })).await);
    assert!(
        others.contains("plain") && !others.contains("marked"),
        "{others}"
    );
}

#[tokio::test]
async fn bookmarking_a_done_task_is_refused() {
    let (state, store, epic) = signal_fixture().await;
    create_in_epic(&state, epic, json!({})).await;
    let task = state.db.list_all().await[0].id;
    let done = tool_call(
        &state,
        "task_update",
        json!({ "task_ids": [task], "status": "done" }),
    )
    .await;
    assert!(!is_error(&done), "{}", error_message(&done));

    let resp = tool_call(
        &state,
        "task_update",
        json!({ "task_ids": [task], "bookmarked": true }),
    )
    .await;

    assert!(is_error(&resp));
    assert!(
        error_message(&resp).contains("done"),
        "{}",
        error_message(&resp)
    );
    assert!(crate::store::TaskRead::bookmarked_task_ids(&*store)
        .await
        .is_empty());
}

#[tokio::test]
async fn bookmarked_cannot_travel_with_status_done() {
    let (state, _store, epic) = signal_fixture().await;
    create_in_epic(&state, epic, json!({})).await;
    let task = state.db.list_all().await[0].id;

    let resp = tool_call(
        &state,
        "task_update",
        json!({ "task_ids": [task], "status": "done", "bookmarked": true }),
    )
    .await;

    assert!(is_error(&resp));
    assert!(
        error_message(&resp).contains("bookmarked"),
        "{}",
        error_message(&resp)
    );
}

/// A call that sets no task field and no bookmark (a lone `url_type`) is still
/// refused, as it was before `bookmarked` could stand alone.
#[tokio::test]
async fn update_tasks_with_only_url_type_is_still_refused() {
    let (state, _store, epic) = signal_fixture().await;
    create_in_epic(&state, epic, json!({})).await;
    let task = state.db.list_all().await[0].id;

    let resp = tool_call(
        &state,
        "task_update",
        json!({ "task_ids": [task], "url_type": "pr" }),
    )
    .await;

    assert!(is_error(&resp), "{resp:?}");
}

/// B3: a lone `url_type` next to `bookmarked` is refused too, not dropped
/// ("Task N updated (bookmarked)" with the url_type neither applied nor refused).
#[tokio::test]
async fn update_tasks_url_type_with_bookmarked_but_no_url_is_refused() {
    let (state, store, epic) = signal_fixture().await;
    create_in_epic(&state, epic, json!({})).await;
    let task = state.db.list_all().await[0].id;

    let resp = tool_call(
        &state,
        "task_update",
        json!({ "task_ids": [task], "url_type": "pr", "bookmarked": true }),
    )
    .await;

    assert!(is_error(&resp), "{resp:?}");
    assert!(
        error_message(&resp).contains("url_type"),
        "{}",
        error_message(&resp)
    );
    assert!(crate::store::TaskRead::bookmarked_task_ids(&*store)
        .await
        .is_empty());
}

/// B2: fields and `bookmarked` are one change (`UpdateTaskViaMcp`). A refused
/// bookmark leaves the title as it was.
#[tokio::test]
async fn update_tasks_refused_bookmark_leaves_the_fields_unwritten() {
    let (state, _store, epic) = signal_fixture().await;
    create_in_epic(&state, epic, json!({ "title": "before" })).await;
    let task = state.db.list_all().await[0].id;
    let done = tool_call(
        &state,
        "task_update",
        json!({ "task_ids": [task], "status": "done" }),
    )
    .await;
    assert!(!is_error(&done), "{}", error_message(&done));

    let resp = tool_call(
        &state,
        "task_update",
        json!({ "task_ids": [task], "title": "after", "bookmarked": true }),
    )
    .await;

    assert!(is_error(&resp), "{resp:?}");
    let title = state.db.get_task(task).await.unwrap().unwrap().title;
    assert_eq!(title, "before", "the refused call must write nothing");
}

// -- task_search time filters (mcp-task-tools.allium: TimeFilterInput) --------

fn hours_from_now(hours: i64) -> String {
    (chrono::Utc::now() + chrono::Duration::hours(hours))
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// The value after `label` in a row, up to the next ` |` or the end of line.
fn field_after<'a>(row: &'a str, label: &str) -> &'a str {
    let rest = row
        .split(label)
        .nth(1)
        .unwrap_or_else(|| panic!("{label} in {row}"));
    rest.split(" |").next().unwrap_or(rest).trim()
}

async fn one_done_one_open() -> (Arc<McpState>, crate::models::TaskId, crate::models::TaskId) {
    let (state, _store, epic) = signal_fixture().await;
    create_in_epic(&state, epic, json!({ "title": "finished" })).await;
    create_in_epic(&state, epic, json!({ "title": "open" })).await;
    let all = state.db.list_all().await;
    let done = all.iter().find(|t| t.title == "finished").unwrap().id;
    let open = all.iter().find(|t| t.title == "open").unwrap().id;
    let resp = tool_call(
        &state,
        "task_update",
        json!({ "task_ids": [done], "status": "done" }),
    )
    .await;
    assert!(!is_error(&resp), "{}", error_message(&resp));
    (state, done, open)
}

#[tokio::test]
async fn list_tasks_rows_show_updated_and_completed_as_iso_utc() {
    let (state, _done, _open) = one_done_one_open().await;
    let text = text_of(&tool_call(&state, "task_search", json!({})).await);
    let finished = text.lines().find(|l| l.contains("finished")).unwrap();
    let open = text.lines().find(|l| l.contains("open")).unwrap();

    for time in [
        field_after(finished, "| Updated: "),
        field_after(finished, "| Completed: "),
        field_after(open, "| Updated: "),
    ] {
        assert!(
            chrono::DateTime::parse_from_rfc3339(time).is_ok() && time.ends_with('Z'),
            "{time} is not ISO 8601 UTC with a Z: {text}"
        );
    }
    assert_eq!(field_after(open, "| Completed: "), "-", "{open}");
}

#[tokio::test]
async fn list_tasks_completed_filters_keep_only_tasks_completed_in_the_window() {
    let (state, _done, _open) = one_done_one_open().await;

    let in_window = text_of(
        &tool_call(
            &state,
            "task_search",
            json!({ "completed_after": hours_from_now(-1), "completed_before": hours_from_now(1) }),
        )
        .await,
    );
    assert!(
        in_window.contains("finished") && !in_window.contains("open"),
        "a task that never completed is excluded by any completed_* bound: {in_window}"
    );

    let before_window = text_of(
        &tool_call(
            &state,
            "task_search",
            json!({ "completed_before": hours_from_now(-1) }),
        )
        .await,
    );
    assert!(before_window.contains("No tasks match"), "{before_window}");

    let after_window = text_of(
        &tool_call(
            &state,
            "task_search",
            json!({ "completed_after": hours_from_now(1) }),
        )
        .await,
    );
    assert!(after_window.contains("No tasks match"), "{after_window}");
}

#[tokio::test]
async fn list_tasks_updated_filters_bound_updated_at_and_combine_with_status() {
    let (state, _done, _open) = one_done_one_open().await;

    let both = text_of(
        &tool_call(
            &state,
            "task_search",
            json!({ "updated_after": hours_from_now(-1), "updated_before": hours_from_now(1) }),
        )
        .await,
    );
    assert!(both.contains("finished") && both.contains("open"), "{both}");

    let none = text_of(
        &tool_call(
            &state,
            "task_search",
            json!({ "updated_before": hours_from_now(-1) }),
        )
        .await,
    );
    assert!(none.contains("No tasks match"), "{none}");

    let done_only = text_of(
        &tool_call(
            &state,
            "task_search",
            json!({ "updated_after": hours_from_now(-1), "status": "done" }),
        )
        .await,
    );
    assert!(
        done_only.contains("finished") && !done_only.contains("open"),
        "{done_only}"
    );
}

#[tokio::test]
async fn list_tasks_after_is_inclusive_and_before_is_exclusive() {
    let (state, done, _open) = one_done_one_open().await;
    let completed = state
        .db
        .get_task(done)
        .await
        .unwrap()
        .unwrap()
        .completed_at
        .unwrap();
    let exact = completed.to_rfc3339_opts(chrono::SecondsFormat::Nanos, true);

    let at_after =
        text_of(&tool_call(&state, "task_search", json!({ "completed_after": exact })).await);
    assert!(
        at_after.contains("finished"),
        "after includes the bound: {at_after}"
    );

    let at_before =
        text_of(&tool_call(&state, "task_search", json!({ "completed_before": exact })).await);
    assert!(
        at_before.contains("No tasks match"),
        "before excludes the bound: {at_before}"
    );
}

#[tokio::test]
async fn list_tasks_accepts_a_numeric_offset_and_compares_in_utc() {
    let (state, _done, _open) = one_done_one_open().await;
    // The same instant as one hour ago, written at +02:00.
    let two_hours_east = (chrono::Utc::now() - chrono::Duration::hours(1))
        .with_timezone(&chrono::FixedOffset::east_opt(2 * 3600).unwrap())
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, false);
    let resp = tool_call(
        &state,
        "task_search",
        json!({ "completed_after": two_hours_east }),
    )
    .await;
    assert!(!is_error(&resp), "{}", error_message(&resp));
    assert!(text_of(&resp).contains("finished"), "{}", text_of(&resp));
}

#[tokio::test]
async fn list_tasks_rejects_a_time_without_a_zone_or_a_bare_date() {
    let (state, _done, _open) = one_done_one_open().await;
    for (param, value) in [
        ("updated_after", "2026-11-09"),
        ("updated_before", "2026-11-09T00:00:00"),
        ("completed_after", "last week"),
        ("completed_before", ""),
    ] {
        let resp = tool_call(&state, "task_search", json!({ param: value })).await;
        assert!(is_error(&resp), "{param}={value:?} must be refused");
        assert!(
            error_message(&resp).contains(param),
            "the error names {param}: {}",
            error_message(&resp)
        );
    }
}

#[tokio::test]
async fn list_tasks_rejects_a_range_whose_after_is_not_before_before() {
    let (state, _done, _open) = one_done_one_open().await;
    let t = "2026-11-09T00:00:00Z";
    for (after, before) in [
        ("updated_after", "updated_before"),
        ("completed_after", "completed_before"),
    ] {
        for (a, b) in [("2026-11-16T00:00:00Z", t), (t, t)] {
            let resp = tool_call(&state, "task_search", json!({ after: a, before: b })).await;
            assert!(is_error(&resp), "{after}={a} {before}={b} must be refused");
            let msg = error_message(&resp);
            assert!(
                msg.contains(after) && msg.contains(before),
                "names both: {msg}"
            );
        }
    }
}

#[tokio::test]
async fn list_tasks_archived_rejects_the_time_filters() {
    let (state, _done, _open) = one_done_one_open().await;
    for param in [
        "updated_after",
        "updated_before",
        "completed_after",
        "completed_before",
    ] {
        let resp = tool_call(
            &state,
            "task_search",
            json!({ "archived": true, param: "2026-11-09T00:00:00Z" }),
        )
        .await;
        assert!(is_error(&resp), "archived + {param} must be refused");
    }
}

#[test]
fn list_tasks_schema_advertises_the_four_time_filters_as_strings() {
    let def = tool_def("task_search");
    for param in [
        "updated_after",
        "updated_before",
        "completed_after",
        "completed_before",
    ] {
        assert_eq!(
            def["inputSchema"]["properties"][param]["type"], "string",
            "{param}"
        );
    }
}
