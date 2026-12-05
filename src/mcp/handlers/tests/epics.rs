use super::*;

// =======================================================================
// Epic tool tests
// =======================================================================

#[tokio::test]
async fn create_epic_minimal() {
    let state = test_state().await;
    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "epic_create",
            "arguments": { "title": "My Epic" }
        })),
    )
    .await;
    let text = extract_response_text(&resp);
    assert!(text.contains("Epic"));
    assert!(text.contains("created"));

    let epics = state.db.list_epics().await;
    assert_eq!(epics.len(), 1);
    assert_eq!(epics[0].title, "My Epic");
}

#[tokio::test]
async fn create_epic_with_all_fields() {
    let state = test_state().await;
    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "epic_create",
            "arguments": { "title": "Full Epic",
                "description": "Epic desc"
            }
        })),
    )
    .await;
    assert!(resp.error.is_none(), "{:?}", resp.error);

    let epics = state.db.list_epics().await;
    assert_eq!(epics[0].description, "Epic desc");
}

#[tokio::test]
async fn create_epic_missing_title() {
    let state = test_state().await;
    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "epic_create",
            "arguments": { }
        })),
    )
    .await;
    assert_error(&resp, "Invalid arguments");
}

#[tokio::test]
async fn get_epic_found() {
    let state = test_state().await;
    let epic = state
        .db_write()
        .create_epic("Get Me", "desc", None)
        .await
        .unwrap();

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "epic_search",
            "arguments": { "epic_id": epic.id.0 }
        })),
    )
    .await;
    let text = extract_response_text(&resp);
    assert!(text.contains("Get Me"));
    assert!(text.contains("desc"));
}

#[tokio::test]
async fn get_epic_not_found() {
    let state = test_state().await;
    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "epic_search",
            "arguments": { "epic_id": 9999 }
        })),
    )
    .await;
    assert_error(&resp, "not found");
}

// `epic_search` with `epic_id` must agree with its list rows on a `group_by_repo` epic's progress —
// both roll up descendant sub-epics rather than counting only direct subtasks.
#[tokio::test]
async fn get_epic_matches_list_epics_progress_for_grouped_epic() {
    let state = test_state().await;
    let root = state
        .db_write()
        .create_epic("Grouped Root", "", None)
        .await
        .unwrap();
    state
        .db_write()
        .patch_epic(root.id, &store::EpicPatch::new().group_by_repo(true))
        .await
        .unwrap();
    // A task for repo "alpha" under the grouped root, moved into its repo-group
    // sub-epic by the regroup.
    state
        .db_write()
        .create_task(
            CreateTaskRequest {
                epic_id: Some(root.id),
                ..CreateTaskRequest::fixture("t", "/x/alpha")
            },
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
    state.db_write().regroup_epic(root.id).await.unwrap();

    let list_resp = call(
        &state,
        "tools/call",
        Some(json!({ "name": "epic_search", "arguments": {} })),
    )
    .await;
    let list_text = extract_response_text(&list_resp);
    let list_line = list_text
        .lines()
        .find(|l| l.contains("Grouped Root"))
        .expect("epic_search should show Grouped Root");
    assert!(
        list_line.contains("0/1 done"),
        "epic_search should aggregate the sub-epic's task: {list_line}"
    );

    let get_resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "epic_search",
            "arguments": { "epic_id": root.id.0 }
        })),
    )
    .await;
    let get_text = extract_response_text(&get_resp);
    assert!(
        get_text.contains("0/1 done"),
        "get_epic should match epic_search' rollup (0/1 done), got: {get_text}"
    );
}

#[tokio::test]
async fn get_epic_shows_subtask_summary() {
    let state = test_state().await;
    let epic = state
        .db_write()
        .create_epic("With Tasks", "", None)
        .await
        .unwrap();
    let t1 = state
        .db_write()
        .create_task(
            CreateTaskRequest {
                status: TaskStatus::Done,
                ..CreateTaskRequest::fixture("Sub 1", "/repo")
            },
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
    let t2 = state
        .db_write()
        .create_task(
            CreateTaskRequest::fixture("Sub 2", "/repo"),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
    state
        .db_write()
        .set_task_epic_id(t1, Some(epic.id), &crate::models::ChangeActor::Operator)
        .await
        .unwrap();
    state
        .db_write()
        .set_task_epic_id(t2, Some(epic.id), &crate::models::ChangeActor::Operator)
        .await
        .unwrap();

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "epic_search",
            "arguments": { "epic_id": epic.id.0 }
        })),
    )
    .await;
    let text = extract_response_text(&resp);
    assert!(
        text.contains("1/2 done"),
        "expected subtask summary, got: {text}"
    );
}

#[tokio::test]
async fn get_epic_accepts_string_id() {
    let state = test_state().await;
    let epic = state
        .db_write()
        .create_epic("String ID", "", None)
        .await
        .unwrap();

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "epic_search",
            "arguments": { "epic_id": epic.id.0.to_string() }
        })),
    )
    .await;
    assert!(
        resp.error.is_none(),
        "should accept string epic_id: {:?}",
        resp.error
    );
    let text = extract_response_text(&resp);
    assert!(text.contains("String ID"));
}

#[tokio::test]
async fn list_epics_empty() {
    let state = test_state().await;
    let resp = call(
        &state,
        "tools/call",
        Some(json!({ "name": "epic_search", "arguments": {} })),
    )
    .await;
    let text = extract_response_text(&resp);
    assert!(text.contains("No epics match (no filters)"));
}

#[tokio::test]
async fn list_epics_with_items() {
    let state = test_state().await;
    state
        .db_write()
        .create_epic("Epic A", "desc a", None)
        .await
        .unwrap();
    state
        .db_write()
        .create_epic("Epic B", "desc b", None)
        .await
        .unwrap();

    let resp = call(
        &state,
        "tools/call",
        Some(json!({ "name": "epic_search", "arguments": {} })),
    )
    .await;
    let text = extract_response_text(&resp);
    assert!(text.contains("Epic A"));
    assert!(text.contains("Epic B"));
}

#[tokio::test]
async fn list_epics_shows_subtask_counts() {
    let state = test_state().await;
    let epic = state
        .db_write()
        .create_epic("Tracked", "", None)
        .await
        .unwrap();
    let t1 = state
        .db_write()
        .create_task(
            CreateTaskRequest {
                status: TaskStatus::Done,
                ..CreateTaskRequest::fixture("Done", "/repo")
            },
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
    let t2 = state
        .db_write()
        .create_task(
            CreateTaskRequest::fixture("Pending", "/repo"),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
    state
        .db_write()
        .set_task_epic_id(t1, Some(epic.id), &crate::models::ChangeActor::Operator)
        .await
        .unwrap();
    state
        .db_write()
        .set_task_epic_id(t2, Some(epic.id), &crate::models::ChangeActor::Operator)
        .await
        .unwrap();

    let resp = call(
        &state,
        "tools/call",
        Some(json!({ "name": "epic_search", "arguments": {} })),
    )
    .await;
    let text = extract_response_text(&resp);
    assert!(
        text.contains("1/2 done"),
        "expected subtask counts, got: {text}"
    );
}

#[tokio::test]
async fn update_epic_title() {
    let state = test_state().await;
    let epic = state
        .db_write()
        .create_epic("Old Title", "", None)
        .await
        .unwrap();

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "epic_update",
            "arguments": { "epic_id": epic.id.0, "title": "New Title" }
        })),
    )
    .await;
    let text = extract_response_text(&resp);
    assert!(text.contains("updated"));
    assert!(text.contains("title"));
    // The epic is named by its id and its (new) title.
    assert_eq!(
        text,
        format!("Epic {} (\"New Title\") updated (title)", epic.id)
    );

    let updated = state.db.get_epic(epic.id).await.unwrap();
    assert_eq!(updated.title, "New Title");
}

#[tokio::test]
async fn update_epic_mark_done() {
    let state = test_state().await;
    let epic = state
        .db_write()
        .create_epic("To Finish", "", None)
        .await
        .unwrap();

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "epic_update",
            "arguments": { "epic_id": epic.id.0, "status": "done" }
        })),
    )
    .await;
    let text = extract_response_text(&resp);
    assert!(
        text.contains("status"),
        "response should mention status field: {text}"
    );

    let updated = state.db.get_epic(epic.id).await.unwrap();
    assert_eq!(updated.status, crate::models::TaskStatus::Done);
}

#[tokio::test]
async fn update_epic_multiple_fields() {
    let state = test_state().await;
    let epic = state
        .db_write()
        .create_epic("Old", "old desc", None)
        .await
        .unwrap();

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "epic_update",
            "arguments": {
                "epic_id": epic.id.0,
                "title": "New",
                "description": "new desc"
            }
        })),
    )
    .await;
    assert!(resp.error.is_none());

    let updated = state.db.get_epic(epic.id).await.unwrap();
    assert_eq!(updated.title, "New");
    assert_eq!(updated.description, "new desc");
}

#[tokio::test]
async fn update_epic_accepts_string_id() {
    let state = test_state().await;
    let epic = state
        .db_write()
        .create_epic("Str Epic", "", None)
        .await
        .unwrap();

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "epic_update",
            "arguments": { "epic_id": epic.id.0.to_string(), "title": "Updated" }
        })),
    )
    .await;
    assert!(
        resp.error.is_none(),
        "should accept string epic_id: {:?}",
        resp.error
    );
}

#[tokio::test]
async fn update_epic_plan() {
    let state = test_state().await;
    let epic = state
        .db_write()
        .create_epic("Planned Epic", "", None)
        .await
        .unwrap();

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "epic_update",
            "arguments": { "epic_id": epic.id.0, "plan_path": "docs/plans/epic-plan.md" }
        })),
    )
    .await;
    let text = extract_response_text(&resp);
    assert!(
        text.contains("plan"),
        "response should mention plan: {text}"
    );

    let updated = state.db.get_epic(epic.id).await.unwrap();
    assert_eq!(
        updated.plan_path.as_deref(),
        Some("docs/plans/epic-plan.md")
    );
}

#[tokio::test]
async fn update_epic_no_fields_errors() {
    let state = test_state().await;
    let epic = state
        .db_write()
        .create_epic("Test", "", None)
        .await
        .unwrap();

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "epic_update",
            "arguments": { "epic_id": epic.id.0 }
        })),
    )
    .await;
    assert_error(&resp, "At least one");
}

#[tokio::test]
async fn update_epic_feed_command_set() {
    let state = test_state().await;
    let epic = state
        .db_write()
        .create_epic("Feed Epic", "", None)
        .await
        .unwrap();

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "epic_update",
            "arguments": { "epic_id": epic.id.0, "feed_command": "echo []" }
        })),
    )
    .await;
    assert!(resp.error.is_none(), "{:?}", resp.error);

    let updated = state.db.get_epic(epic.id).await.unwrap();
    assert_eq!(updated.feed_command.as_deref(), Some("echo []"));
}

#[tokio::test]
async fn update_epic_feed_command_clear() {
    let state = test_state().await;
    let epic = state
        .db_write()
        .create_epic("Feed Epic", "", None)
        .await
        .unwrap();
    state
        .db_write()
        .patch_epic(
            epic.id,
            &crate::store::EpicPatch::default().feed_command(Some("old cmd")),
        )
        .await
        .unwrap();

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "epic_update",
            "arguments": { "epic_id": epic.id.0, "feed_command": null }
        })),
    )
    .await;
    assert!(resp.error.is_none(), "{:?}", resp.error);

    let updated = state.db.get_epic(epic.id).await.unwrap();
    assert!(
        updated.feed_command.is_none(),
        "feed_command should be cleared"
    );
}

#[tokio::test]
async fn update_epic_feed_command_absent_preserves_existing() {
    let state = test_state().await;
    let epic = state
        .db_write()
        .create_epic("Feed Epic", "", None)
        .await
        .unwrap();
    state
        .db_write()
        .patch_epic(
            epic.id,
            &crate::store::EpicPatch::default().feed_command(Some("keep me")),
        )
        .await
        .unwrap();

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "epic_update",
            "arguments": { "epic_id": epic.id.0, "title": "Updated Title" }
        })),
    )
    .await;
    assert!(resp.error.is_none(), "{:?}", resp.error);

    let updated = state.db.get_epic(epic.id).await.unwrap();
    assert_eq!(updated.feed_command.as_deref(), Some("keep me"));
}

#[tokio::test]
async fn update_epic_feed_interval_secs_set() {
    let state = test_state().await;
    let epic = state
        .db_write()
        .create_epic("Feed Epic", "", None)
        .await
        .unwrap();

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "epic_update",
            "arguments": { "epic_id": epic.id.0, "feed_interval_secs": 60 }
        })),
    )
    .await;
    assert!(resp.error.is_none(), "{:?}", resp.error);

    let updated = state.db.get_epic(epic.id).await.unwrap();
    assert_eq!(updated.feed_interval_secs, Some(60));
}

/// The MCP integer path is the one that had no lower bound at all: it was how a
/// `0` reached the column and made the feed runner respawn the command on every
/// poll tick. The floor now binds it like every other write path.
#[tokio::test]
async fn update_epic_sub_floor_feed_interval_secs_rejected() {
    for bad in [0, -5, crate::models::MIN_FEED_INTERVAL_SECS - 1] {
        let state = test_state().await;
        let epic = state
            .db_write()
            .create_epic("Feed Epic", "", None)
            .await
            .unwrap();

        let resp = call(
            &state,
            "tools/call",
            Some(json!({
                "name": "epic_update",
                "arguments": { "epic_id": epic.id.0, "feed_interval_secs": bad }
            })),
        )
        .await;
        let result = resp
            .result
            .as_ref()
            .expect("expected isError result, got no result");
        assert_eq!(
            result["isError"],
            json!(true),
            "feed_interval_secs = {bad} should be rejected, got: {resp:?}"
        );
        let text = result["content"][0]["text"].as_str().unwrap_or("");
        assert!(
            text.contains("feed_interval_secs"),
            "the error must name the field, got: {text}"
        );

        let after = state.db.get_epic(epic.id).await.unwrap();
        assert_eq!(
            after.feed_interval_secs, None,
            "a rejected interval must not be persisted"
        );
    }
}

#[tokio::test]
async fn update_epic_feed_interval_secs_clear() {
    let state = test_state().await;
    let epic = state
        .db_write()
        .create_epic("Feed Epic", "", None)
        .await
        .unwrap();
    state
        .db_write()
        .patch_epic(
            epic.id,
            &crate::store::EpicPatch::default().feed_interval_secs(Some(120)),
        )
        .await
        .unwrap();

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "epic_update",
            "arguments": { "epic_id": epic.id.0, "feed_interval_secs": null }
        })),
    )
    .await;
    assert!(resp.error.is_none(), "{:?}", resp.error);

    let updated = state.db.get_epic(epic.id).await.unwrap();
    assert!(
        updated.feed_interval_secs.is_none(),
        "feed_interval_secs should be cleared"
    );
}

#[tokio::test]
async fn get_epic_shows_feed_command() {
    let state = test_state().await;
    let epic = state
        .db_write()
        .create_epic("Feed Epic", "", None)
        .await
        .unwrap();
    state
        .db_write()
        .patch_epic(
            epic.id,
            &crate::store::EpicPatch::default()
                .feed_command(Some("./scripts/feed.sh"))
                .feed_interval_secs(Some(300)),
        )
        .await
        .unwrap();

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "epic_search",
            "arguments": { "epic_id": epic.id.0 }
        })),
    )
    .await;
    let text = extract_response_text(&resp);
    assert!(
        text.contains("./scripts/feed.sh"),
        "get_epic should show feed_command: {text}"
    );
    assert!(
        text.contains("300"),
        "get_epic should show feed_interval_secs: {text}"
    );
}

#[tokio::test]
async fn get_epic_shows_parent_when_set() {
    let state = test_state().await;
    let parent = state
        .db_write()
        .create_epic("Parent Epic", "", None)
        .await
        .unwrap();
    let child = state
        .db_write()
        .create_epic("Child Epic", "", Some(parent.id))
        .await
        .unwrap();

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "epic_search",
            "arguments": { "epic_id": child.id.0 }
        })),
    )
    .await;
    let text = extract_response_text(&resp);
    assert!(
        text.contains(&format!("Parent: {} Parent Epic", parent.id.0)),
        "get_epic should show the parent's id and title: {text}"
    );
}

#[tokio::test]
async fn get_epic_shows_bare_parent_id_when_parent_is_missing() {
    // The store refuses to create an epic under a missing parent, so the
    // orphan is planted the way the subscription would deliver one.
    let store = crate::store::Store::open_in_memory().unwrap();
    store.plant_orphan_epic(7, "Orphan Epic", 999_999);
    let (state, _db) = state_over(
        Arc::new(store),
        Arc::new(MockProcessRunner::new(vec![])),
        None,
        None,
        None,
    );
    let child = state.db.get_epic(crate::models::EpicId(7)).await.unwrap();

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "epic_search",
            "arguments": { "epic_id": child.id.0 }
        })),
    )
    .await;
    let text = extract_response_text(&resp);
    assert!(
        text.lines().any(|l| l == "Parent: 999999"),
        "get_epic should show the bare parent id when the parent is gone: {text}"
    );
}

#[tokio::test]
async fn get_epic_omits_parent_line_when_unset() {
    let state = test_state().await;
    let epic = state
        .db_write()
        .create_epic("Root Epic", "", None)
        .await
        .unwrap();

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "epic_search",
            "arguments": { "epic_id": epic.id.0 }
        })),
    )
    .await;
    let text = extract_response_text(&resp);
    assert!(
        !text.contains("Parent:"),
        "get_epic should omit the Parent line when parent_epic_id is unset: {text}"
    );
}

// ---------------------------------------------------------------------------
// Step 6: MCP sub-epic creation
// ---------------------------------------------------------------------------

#[tokio::test]
async fn mcp_create_sub_epic() {
    let state = test_state().await;

    // Create parent epic first
    let parent = state
        .db_write()
        .create_epic("Parent Epic", "desc", None)
        .await
        .unwrap();

    // Create sub-epic via MCP with parent_epic_id
    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "epic_create",
            "arguments": {
                "title": "Sub Epic",
                "description": "child",
                "parent_epic_id": parent.id.0
            }
        })),
    )
    .await;

    assert!(
        resp.error.is_none(),
        "expected success, got: {:?}",
        resp.error
    );

    // Verify the sub-epic has the correct parent
    let epics = state.db.list_epics().await;
    let sub = epics
        .iter()
        .find(|e| e.title == "Sub Epic")
        .expect("sub epic should be created");
    assert_eq!(
        sub.parent_epic_id,
        Some(parent.id),
        "sub epic should have parent_epic_id set"
    );
}

#[tokio::test]
async fn update_epic_feed_append_only() {
    let state = test_state().await;
    let epic = state
        .db_write()
        .create_epic("Test", "", None)
        .await
        .unwrap();

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "epic_update",
            "arguments": { "epic_id": epic.id.0, "feed_append_only": true }
        })),
    )
    .await;
    assert!(resp.error.is_none(), "unexpected error: {:?}", resp.error);

    let updated = state.db.get_epic(epic.id).await.unwrap();
    assert!(updated.feed_append_only);
}

#[tokio::test]
async fn update_epic_group_by_repo() {
    let state = test_state().await;
    let epic = state
        .db_write()
        .create_epic("Test", "", None)
        .await
        .unwrap();

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "epic_update",
            "arguments": { "epic_id": epic.id.0, "group_by_repo": true }
        })),
    )
    .await;
    assert!(resp.error.is_none(), "unexpected error: {:?}", resp.error);

    let updated = state.db.get_epic(epic.id).await.unwrap();
    assert!(updated.group_by_repo);
}

// ---------------------------------------------------------------------------
// epic_update parent_epic_id tests
// ---------------------------------------------------------------------------

#[tokio::test]
async fn update_epic_parent_id_set() {
    let state = test_state().await;
    let parent = state
        .db_write()
        .create_epic("Parent", "", None)
        .await
        .unwrap();
    let child = state
        .db_write()
        .create_epic("Child", "", None)
        .await
        .unwrap();

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "epic_update",
            "arguments": { "epic_id": child.id.0, "parent_epic_id": parent.id.0 }
        })),
    )
    .await;
    assert!(resp.error.is_none(), "unexpected error: {:?}", resp.error);

    let updated = state.db.get_epic(child.id).await.unwrap();
    assert_eq!(updated.parent_epic_id, Some(parent.id));
}

#[tokio::test]
async fn update_epic_parent_id_clear() {
    let state = test_state().await;
    let parent = state
        .db_write()
        .create_epic("Parent", "", None)
        .await
        .unwrap();
    let child = state
        .db_write()
        .create_epic("Child", "", Some(parent.id))
        .await
        .unwrap();
    assert_eq!(child.parent_epic_id, Some(parent.id));

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "epic_update",
            "arguments": { "epic_id": child.id.0, "parent_epic_id": null }
        })),
    )
    .await;
    assert!(resp.error.is_none(), "unexpected error: {:?}", resp.error);

    let updated = state.db.get_epic(child.id).await.unwrap();
    assert!(
        updated.parent_epic_id.is_none(),
        "parent_epic_id should be cleared"
    );
}

#[tokio::test]
async fn update_epic_parent_id_absent_preserves_existing() {
    let state = test_state().await;
    let parent = state
        .db_write()
        .create_epic("Parent", "", None)
        .await
        .unwrap();
    let child = state
        .db_write()
        .create_epic("Child", "", Some(parent.id))
        .await
        .unwrap();

    // Update title only — parent_epic_id field absent
    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "epic_update",
            "arguments": { "epic_id": child.id.0, "title": "New Title" }
        })),
    )
    .await;
    assert!(resp.error.is_none(), "unexpected error: {:?}", resp.error);

    let updated = state.db.get_epic(child.id).await.unwrap();
    assert_eq!(
        updated.parent_epic_id,
        Some(parent.id),
        "parent_epic_id unchanged"
    );
}

#[tokio::test]
async fn update_epic_parent_id_cycle_returns_error() {
    let state = test_state().await;
    let a = state.db_write().create_epic("A", "", None).await.unwrap();
    let b = state
        .db_write()
        .create_epic("B", "", Some(a.id))
        .await
        .unwrap();

    // A → B already; setting A.parent = B would create B → A cycle
    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "epic_update",
            "arguments": { "epic_id": a.id.0, "parent_epic_id": b.id.0 }
        })),
    )
    .await;
    assert_error(&resp, "cycle");
}

#[tokio::test]
async fn update_epic_tool_schema_includes_parent_epic_id() {
    let state = test_state().await;
    let resp = call(&state, "tools/list", None).await;
    let tools = resp.result.as_ref().unwrap()["tools"].as_array().unwrap();
    let epic_update = tools
        .iter()
        .find(|t| t["name"] == "epic_update")
        .expect("epic_update not in tool list");
    let props = &epic_update["inputSchema"]["properties"];
    assert!(
        props.get("parent_epic_id").is_some(),
        "update_epic schema is missing parent_epic_id property"
    );
}

#[tokio::test]
async fn create_epic_tool_schema_includes_parent_epic_id() {
    let state = test_state().await;
    let resp = call(&state, "tools/list", None).await;
    let tools = resp.result.as_ref().unwrap()["tools"].as_array().unwrap();
    let create_epic = tools
        .iter()
        .find(|t| t["name"] == "epic_create")
        .expect("create_epic not in tool list");
    let props = &create_epic["inputSchema"]["properties"];
    assert!(
        props.get("parent_epic_id").is_some(),
        "create_epic schema is missing parent_epic_id property"
    );
}

// `Epic` has had no `repo_path` column since migration `v61_drop_epic_repo_path`,
// and `CreateEpicArgs`/`UpdateEpicArgs` have never carried the field — a schema
// that requires or accepts it makes every caller invent a value that is discarded.
#[tokio::test]
async fn create_epic_schema_excludes_repo_path() {
    let state = test_state().await;
    let resp = call(&state, "tools/list", None).await;
    let tools = resp.result.as_ref().unwrap()["tools"].as_array().unwrap();
    let create_epic = tools
        .iter()
        .find(|t| t["name"] == "epic_create")
        .expect("create_epic not in tool list");
    let schema = &create_epic["inputSchema"];
    assert!(
        schema["properties"].get("repo_path").is_none(),
        "create_epic schema should not declare repo_path — CreateEpicArgs has no such field"
    );
    let required = schema["required"].as_array().unwrap();
    assert!(
        !required.iter().any(|v| v == "repo_path"),
        "create_epic schema should not require repo_path"
    );
}

#[tokio::test]
async fn update_epic_schema_excludes_repo_path() {
    let state = test_state().await;
    let resp = call(&state, "tools/list", None).await;
    let tools = resp.result.as_ref().unwrap()["tools"].as_array().unwrap();
    let update_epic = tools
        .iter()
        .find(|t| t["name"] == "epic_update")
        .expect("update_epic not in tool list");
    assert!(
        update_epic["inputSchema"]["properties"]
            .get("repo_path")
            .is_none(),
        "update_epic schema should not declare repo_path — UpdateEpicArgs has no such field"
    );
}

// =======================================================================
// list_epics `query` (ListEpicsViaMcp, docs/specs/epics.allium)
// =======================================================================

async fn list_epics_text(state: &Arc<McpState>, args: Value) -> String {
    let resp = call(
        state,
        "tools/call",
        Some(json!({ "name": "epic_search", "arguments": args })),
    )
    .await;
    assert!(resp.error.is_none(), "{:?}", resp.error);
    extract_response_text(&resp)
}

#[tokio::test]
async fn list_epics_query_matches_title_and_description_words() {
    let state = test_state().await;
    let w = state.db_write();
    w.create_epic("Billing Revamp", "new invoice flow", None)
        .await
        .unwrap();
    w.create_epic("Search", "billing lookup", None)
        .await
        .unwrap();
    w.create_epic("Other", "nothing", None).await.unwrap();

    let text = list_epics_text(&state, json!({ "query": "BILLING" })).await;
    assert!(
        text.contains("Billing Revamp") && text.contains("Search"),
        "{text}"
    );
    assert!(!text.contains("Other"), "{text}");

    let text = list_epics_text(&state, json!({ "query": "lookup billing" })).await;
    assert!(
        text.contains("Search") && !text.contains("Billing Revamp"),
        "{text}"
    );

    let text = list_epics_text(&state, json!({ "query": "  " })).await;
    assert_eq!(text.lines().count(), 3, "{text}");

    assert_eq!(
        list_epics_text(&state, json!({ "query": "zzzz" })).await,
        "No epics match query=\"zzzz\""
    );
}

#[tokio::test]
async fn list_epics_query_is_anded_with_parent_scope() {
    let state = test_state().await;
    let w = state.db_write();
    let parent = w.create_epic("Parent", "", None).await.unwrap();
    w.create_epic("Child alpha", "", Some(parent.id))
        .await
        .unwrap();
    w.create_epic("Child beta", "", Some(parent.id))
        .await
        .unwrap();
    w.create_epic("Top alpha", "", None).await.unwrap();

    let text = list_epics_text(
        &state,
        json!({ "parent_epic_id": parent.id.0, "query": "alpha" }),
    )
    .await;
    assert!(text.contains("Child alpha"), "{text}");
    assert!(
        !text.contains("Top alpha") && !text.contains("Child beta"),
        "{text}"
    );
}

#[tokio::test]
async fn list_epics_limit_caps_rows_and_hints() {
    let state = test_state().await;
    let w = state.db_write();
    for t in ["A", "B", "C"] {
        w.create_epic(t, "", None).await.unwrap();
    }
    let text = list_epics_text(&state, json!({ "limit": 2 })).await;
    assert_eq!(text.lines().count(), 3, "{text}");
    assert_eq!(
        text.lines().last().unwrap(),
        "Showing 2 of 3, newest update first. Narrow with parent_epic_id, query or the time filters, or raise limit."
    );
    let text = list_epics_text(&state, json!({ "limit": 3 })).await;
    assert!(!text.contains("Showing"), "{text}");

    let resp = call(
        &state,
        "tools/call",
        Some(json!({ "name": "epic_search", "arguments": { "limit": 0 } })),
    )
    .await;
    let rejected = resp.error.is_some()
        || resp
            .result
            .as_ref()
            .is_some_and(|r| r["isError"] == json!(true));
    assert!(rejected, "limit 0 must be rejected: {resp:?}");
}

/// epics.allium: ListEpicsViaMcp, "limit defaults to 50". A call with no
/// arguments returns at most 50 rows and a final line says how to get the rest.
#[tokio::test]
async fn epic_search_without_a_limit_returns_the_first_fifty() {
    let state = test_state().await;
    let w = state.db_write();
    for i in 0..52 {
        w.create_epic(&format!("E{i}"), "", None).await.unwrap();
    }
    let text = list_epics_text(&state, json!({})).await;
    assert_eq!(text.lines().count(), 51, "{text}");
    assert_eq!(
        text.lines().last().unwrap(),
        "Showing 50 of 52, newest update first. Narrow with parent_epic_id, query or the time filters, or raise limit."
    );
    let text = list_epics_text(&state, json!({"limit": 52})).await;
    assert_eq!(text.lines().count(), 52, "{text}");
    assert!(!text.contains("Showing"), "{text}");
}

/// epics.allium: ListEpicsViaMcp, "the order decides which rows an agent
/// sees": newest update first, ties by id descending.
#[tokio::test]
async fn epic_search_lists_the_most_recently_updated_first() {
    let state = test_state().await;
    let w = state.db_write();
    for t in ["First", "Second", "Third"] {
        w.create_epic(t, "", None).await.unwrap();
    }
    let text = list_epics_text(&state, json!({"limit": 1})).await;
    assert!(text.lines().next().unwrap().contains("Third"), "{text}");
}

/// epics.allium: ListEpicsViaMcp, "an empty result names the filters". The
/// wording is task_search's, with the epic filters in the stated order.
#[tokio::test]
async fn epic_search_empty_result_names_the_filters() {
    let state = test_state().await;
    let parent = state.db_write().create_epic("P", "", None).await.unwrap();
    assert_eq!(
        list_epics_text(
            &state,
            json!({"parent_epic_id": parent.id.0, "recursive": true, "query": "none"})
        )
        .await,
        format!(
            "No epics match parent_epic_id={}, recursive=true, query=\"none\"",
            parent.id.0
        )
    );
    assert_eq!(
        list_epics_text(&state, json!({"updated_after": "2999-01-01T00:00:00Z"})).await,
        "No epics match updated_after=2999-01-01T00:00:00Z"
    );
}

/// epics.allium: GetEpicViaMcp. epic_id picks one epic, so no filter can
/// narrow it; a call that mixes it with one is refused, not silently ignored.
#[tokio::test]
async fn list_epics_with_epic_id_and_a_filter_is_refused() {
    let state = test_state().await;
    let epic = state.db_write().create_epic("One", "", None).await.unwrap();

    for extra in [
        json!({"parent_epic_id": epic.id.0}),
        json!({"recursive": true}),
        json!({"query": "One"}),
        json!({"limit": 1}),
    ] {
        let mut args = json!({"epic_id": epic.id.0});
        args.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let resp = call(
            &state,
            "tools/call",
            Some(json!({"name": "epic_search", "arguments": args})),
        )
        .await;
        assert_error(&resp, "epic_id");
    }
}

/// epics.allium: one epic is read through list_epics, so there is no get_epic
/// tool.
#[test]
fn there_is_no_get_epic_tool() {
    let defs = tool_definitions();
    assert!(!defs["tools"]
        .as_array()
        .unwrap()
        .iter()
        .any(|t| t["name"] == "get_epic"));
}

// =======================================================================
// Creating root and sub-epics (epics.allium: CreateEpicViaMcp)
// =======================================================================

fn is_error(resp: &JsonRpcResponse) -> bool {
    resp.result
        .as_ref()
        .and_then(|r| r.get("isError"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

async fn create_epic_call(state: &Arc<McpState>, arguments: Value) -> JsonRpcResponse {
    call(
        state,
        "tools/call",
        Some(json!({"name": "epic_create", "arguments": arguments})),
    )
    .await
}

#[tokio::test]
async fn a_root_epic_needs_only_a_title() {
    let state = test_state().await;
    let resp = create_epic_call(&state, json!({"title": "E"})).await;
    assert!(!is_error(&resp), "{}", extract_response_text(&resp));
    assert_eq!(
        extract_response_text(&resp),
        format!("Epic {} created: E", state.db.list_epics().await[0].id)
    );
}

#[tokio::test]
async fn a_sub_epic_is_created_under_its_parent() {
    let state = test_state().await;
    create_epic_call(&state, json!({"title": "Parent"})).await;
    let parent = state.db.list_epics().await.remove(0).id;

    let ok = create_epic_call(&state, json!({"title": "Sub", "parent_epic_id": parent.0})).await;
    assert!(!is_error(&ok), "{}", extract_response_text(&ok));
    let sub = state
        .db
        .list_epics()
        .await
        .into_iter()
        .find(|e| e.title == "Sub")
        .unwrap();
    assert_eq!(sub.parent_epic_id, Some(parent));
}

/// The retired workspace and visibility arguments are unknown fields now:
/// refused, and nothing is created.
#[tokio::test]
async fn a_retired_workspace_or_visibility_argument_is_refused() {
    let state = test_state().await;
    for retired in [json!({"workspace_id": 1}), json!({"visibility": "private"})] {
        let mut args = json!({"title": "E"});
        args.as_object_mut()
            .unwrap()
            .extend(retired.as_object().unwrap().clone());
        let resp = create_epic_call(&state, args).await;
        assert_error(&resp, "unknown field");
    }
    assert!(state.db.list_epics().await.is_empty());
}

// =======================================================================
// list_epics time filters (epics.allium: ListEpicsViaMcp)
// =======================================================================

fn epic_hours_from_now(hours: i64) -> String {
    (chrono::Utc::now() + chrono::Duration::hours(hours))
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

async fn list_epics_with(state: &Arc<McpState>, arguments: Value) -> JsonRpcResponse {
    call(
        state,
        "tools/call",
        Some(json!({ "name": "epic_search", "arguments": arguments })),
    )
    .await
}

#[tokio::test]
async fn list_epics_rows_show_updated_and_completed_as_iso_utc() {
    let state = test_state().await;
    state
        .db_write()
        .create_epic("Window", "", None)
        .await
        .unwrap();
    let text = extract_response_text(&list_epics_with(&state, json!({})).await);
    let row = text.lines().find(|l| l.contains("Window")).unwrap();
    assert!(row.contains("| Updated: "), "{row}");
    let updated = row
        .split("| Updated: ")
        .nth(1)
        .unwrap()
        .split(" |")
        .next()
        .unwrap();
    assert!(
        chrono::DateTime::parse_from_rfc3339(updated).is_ok() && updated.ends_with('Z'),
        "{row}"
    );
    assert!(
        row.contains("| Completed: -"),
        "an open epic has no completion: {row}"
    );
}

#[tokio::test]
async fn list_epics_updated_filters_bound_updated_at() {
    let state = test_state().await;
    state
        .db_write()
        .create_epic("Window", "", None)
        .await
        .unwrap();

    let inside = extract_response_text(
        &list_epics_with(
            &state,
            json!({ "updated_after": epic_hours_from_now(-1), "updated_before": epic_hours_from_now(1) }),
        )
        .await,
    );
    assert!(inside.contains("Window"), "{inside}");

    let outside = extract_response_text(
        &list_epics_with(&state, json!({ "updated_before": epic_hours_from_now(-1) })).await,
    );
    assert!(!outside.contains("Window"), "{outside}");
}

#[tokio::test]
async fn list_epics_completed_filter_excludes_an_epic_with_no_completion() {
    let state = test_state().await;
    state
        .db_write()
        .create_epic("Window", "", None)
        .await
        .unwrap();
    let text = extract_response_text(
        &list_epics_with(
            &state,
            json!({ "completed_after": epic_hours_from_now(-1) }),
        )
        .await,
    );
    assert!(!text.contains("Window"), "{text}");
}

#[tokio::test]
async fn list_epics_rejects_a_bad_time_and_a_bad_range() {
    let state = test_state().await;
    let bad_time = list_epics_with(&state, json!({ "completed_after": "2026-11-09" })).await;
    assert_error(&bad_time, "completed_after");

    let bad_range = list_epics_with(
        &state,
        json!({ "updated_after": "2026-11-16T00:00:00Z", "updated_before": "2026-11-09T00:00:00Z" }),
    )
    .await;
    assert_error(&bad_range, "updated_after");
    assert_error(&bad_range, "updated_before");
}

#[tokio::test]
async fn get_epic_by_id_rejects_the_time_filters() {
    let state = test_state().await;
    let id = state
        .db_write()
        .create_epic("Window", "", None)
        .await
        .unwrap()
        .id;
    let resp = list_epics_with(
        &state,
        json!({ "epic_id": id.0, "updated_after": "2026-11-09T00:00:00Z" }),
    )
    .await;
    assert!(
        is_error(&resp),
        "epic_id plus a time filter is invalid params: {resp:?}"
    );
}

// -- GetEpicViaMcp: the paused agents line -------------------------------------

async fn paused_in(state: &Arc<McpState>, epic: crate::models::EpicId) -> (i64, String) {
    let id = detached_in(state, "/repo", Some(epic)).await;
    let name = state.db.current_agent(id).await.unwrap().name;
    (id.0, name)
}

async fn epic_text(state: &Arc<McpState>, epic: crate::models::EpicId) -> String {
    let resp = call(
        state,
        "tools/call",
        Some(json!({ "name": "epic_search", "arguments": { "epic_id": epic.0 } })),
    )
    .await;
    extract_response_text(&resp)
}

#[tokio::test]
async fn get_epic_names_the_paused_agents_of_its_whole_subtree() {
    let state = test_state().await;
    let root = state
        .db_write()
        .create_epic("Root", "", None)
        .await
        .unwrap()
        .id;
    let mid = state
        .db_write()
        .create_epic("Mid", "", Some(root))
        .await
        .unwrap()
        .id;
    let leaf = state
        .db_write()
        .create_epic("Leaf", "", Some(mid))
        .await
        .unwrap()
        .id;
    let other = state
        .db_write()
        .create_epic("Other", "", None)
        .await
        .unwrap()
        .id;
    let deep = paused_in(&state, leaf).await;
    let own = paused_in(&state, root).await;
    let _live = create_running_task_with_window_in(&state, "/repo", Some(leaf)).await;
    let _elsewhere = paused_in(&state, other).await;

    let text = epic_text(&state, root).await;
    let (first, second) = if own.0 < deep.0 {
        (&own, &deep)
    } else {
        (&deep, &own)
    };
    let want = format!(
        "\nPaused agents (with sub-epics): {} (#{}), {} (#{})",
        first.1, first.0, second.1, second.0
    );
    let line = text
        .lines()
        .find(|l| l.starts_with("Paused agents"))
        .unwrap_or_else(|| panic!("no paused line in {text}"));
    assert_eq!(format!("\n{line}"), want, "{text}");
    let subtasks = text.find("\nSubtasks:").unwrap();
    assert!(text.find("\nPaused agents").unwrap() > subtasks, "{text}");
}

#[tokio::test]
async fn get_epic_with_no_paused_agent_has_no_paused_line() {
    let state = test_state().await;
    let epic = state
        .db_write()
        .create_epic("E", "", None)
        .await
        .unwrap()
        .id;
    let _live = create_running_task_with_window_in(&state, "/repo", Some(epic)).await;
    let text = epic_text(&state, epic).await;
    assert!(!text.contains("Paused agents"), "{text}");
}

#[tokio::test]
async fn get_epic_leaves_an_unprovisioned_task_out_of_the_paused_line() {
    let state = test_state().await;
    let epic = state
        .db_write()
        .create_epic("E", "", None)
        .await
        .unwrap()
        .id;
    let id = state
        .db_write()
        .create_task(
            CreateTaskRequest {
                status: TaskStatus::Running,
                epic_id: Some(epic),
                ..CreateTaskRequest::fixture("Unprovisioned", "/repo")
            },
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
    state.db_write().give_agent(id);

    let text = epic_text(&state, epic).await;
    assert!(!text.contains("Paused agents"), "{text}");
}

#[tokio::test]
async fn get_epic_names_ten_paused_agents_and_points_at_task_search_for_the_rest() {
    let state = test_state().await;
    let epic = state
        .db_write()
        .create_epic("E", "", None)
        .await
        .unwrap()
        .id;
    let mut paused = Vec::new();
    for _ in 0..12 {
        paused.push(paused_in(&state, epic).await);
    }
    paused.sort();

    let text = epic_text(&state, epic).await;
    let named: Vec<String> = paused[..10]
        .iter()
        .map(|(id, name)| format!("{name} (#{id})"))
        .collect();
    let want = format!(
        "Paused agents (with sub-epics): {}, +2 more: task_search epic_id={} recursive=true agent_state=paused",
        named.join(", "),
        epic.0
    );
    assert!(text.lines().any(|l| l == want), "want {want}\nin {text}");
}

#[tokio::test]
async fn get_epic_leaves_done_tasks_out_of_the_paused_line() {
    let state = test_state().await;
    let epic = state
        .db_write()
        .create_epic("E", "", None)
        .await
        .unwrap()
        .id;
    let done = create_running_task_with_window_in(&state, "/repo", Some(epic)).await;
    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "task_update",
            "arguments": { "task_ids": [done.0], "status": "done" }
        })),
    )
    .await;
    assert!(resp.error.is_none(), "{:?}", resp.error);
    let review = paused_in(&state, epic).await;
    state
        .db_write()
        .patch_task(
            crate::models::TaskId(review.0),
            &crate::store::TaskPatch::new().status(TaskStatus::Review),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();

    let text = epic_text(&state, epic).await;
    let want = format!(
        "Paused agents (with sub-epics): {} (#{})",
        review.1, review.0
    );
    assert!(text.lines().any(|l| l == want), "want {want}\nin {text}");
}

#[tokio::test]
async fn get_epic_leaves_a_backlog_task_that_kept_its_worktree_out_of_the_paused_line() {
    let state = test_state().await;
    let epic = state
        .db_write()
        .create_epic("E", "", None)
        .await
        .unwrap()
        .id;
    let (backlog, _) = paused_in(&state, epic).await;
    state
        .db_write()
        .patch_task(
            crate::models::TaskId(backlog),
            &crate::store::TaskPatch::new().status(TaskStatus::Backlog),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();

    let text = epic_text(&state, epic).await;
    assert!(!text.contains("Paused agents"), "{text}");
}
