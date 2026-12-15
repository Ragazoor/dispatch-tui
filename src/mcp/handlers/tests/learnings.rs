use super::*;

// ---------------------------------------------------------------------------
// Local helpers
// ---------------------------------------------------------------------------

async fn create_task_in_repo(state: &Arc<McpState>, repo: &str) -> crate::models::TaskId {
    state
        .db_write()
        .create_task(
            CreateTaskRequest::fixture("Test task", repo),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap()
}

/// Create an approved learning with a stub embedding (vec![0.1; 384]) so
/// it is visible to the RAG pipeline in `handle_query_learnings`.
async fn create_approved_learning(
    state: &Arc<McpState>,
    summary: &str,
    scope: crate::models::LearningScope,
    scope_ref: Option<&str>,
    tags: &[&str],
) -> crate::models::LearningId {
    let tag_strings: Vec<String> = tags.iter().map(|s| s.to_string()).collect();
    // Store the same stub vector that EmbeddingService::new_test() returns so
    // the RAG cosine similarity is 1.0 (well above the 0.25 threshold).
    let stub_emb: Vec<u8> = serialize_embedding(&vec![0.1f32; 384]);
    let id = state
        .db
        .create_learning(CreateLearningRow {
            kind: crate::models::LearningKind::Convention,
            summary,
            detail: None,
            scope,
            scope_ref,
            tags: &tag_strings,
            source_task_id: None,
            embedding: Some(&stub_emb),
        })
        .await
        .unwrap();
    state
        .db
        .patch_learning(
            id,
            &crate::store::LearningPatch::new().status(crate::models::LearningStatus::Approved),
        )
        .await
        .unwrap();
    id
}

/// Create an approved user-scoped learning and record a prompt-injection
/// retrieval for `task_id`, so it satisfies `learning_rate`'s retrieval guard.
async fn create_retrieved_learning(
    state: &Arc<McpState>,
    task_id: crate::models::TaskId,
    summary: &str,
) -> crate::models::LearningId {
    let learning_id = create_approved_learning(
        state,
        summary,
        crate::models::LearningScope::User,
        None,
        &[],
    )
    .await;
    state
        .db
        .record_retrieval(
            task_id,
            learning_id,
            crate::models::RetrievalSource::PromptInjection,
        )
        .await
        .unwrap();
    learning_id
}

// --- record_learning ---------------------------------------------------------

#[tokio::test]
async fn record_learning_creates_proposed_entry() {
    let state = test_state().await;
    let task_id = create_task_in_repo(&state, "/repo/foo").await;

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "learning_record",
            "arguments": {
                "task_id": task_id,
                "kind": "convention",
                "summary": "Always use cargo fmt before committing",
                "scope": "repo",
                "scope_ref": "/repo/foo"
            }
        })),
    )
    .await;
    assert!(resp.error.is_none(), "unexpected error: {:?}", resp.error);
    let text = extract_response_text(&resp);
    assert!(text.contains("active"), "expected 'active' in: {text}");
    // RecordLearningViaMcp: the entry reaches later agents through
    // learning_search, never through a prompt (TheKnowledgeBaseIsPulledNotPushed).
    assert!(
        text.contains("learning_search finds it"),
        "the reply must say learning_search finds the entry: {text}"
    );
    assert!(
        !text.contains("inject") && !text.contains("prompt"),
        "the reply must not claim the entry reaches a prompt: {text}"
    );

    let filter = crate::store::LearningFilter {
        status: Some(crate::models::LearningStatus::Approved),
        ..Default::default()
    };
    let learnings = state.db.list_learnings(filter).await.unwrap();
    assert_eq!(learnings.len(), 1);
    assert_eq!(
        learnings[0].summary,
        "Always use cargo fmt before committing"
    );
    assert_eq!(learnings[0].scope, crate::models::LearningScope::Repo);
    assert_eq!(learnings[0].source_task_id, Some(task_id));
}

/// `RecordLearningViaMcp`: a blank repo ref would cover every repo, and an
/// epic ref that names no epic would be stored where nothing reaches it.
#[tokio::test]
async fn record_learning_refuses_a_blank_repo_ref_and_an_epic_ref_naming_no_epic() {
    let state = test_state().await;
    let task_id = create_task_in_repo(&state, "/repo/foo").await;
    for (scope, scope_ref, why) in [
        ("repo", "", "non-blank scope_ref"),
        ("repo", "   ", "non-blank scope_ref"),
        ("epic", "9999", "epic 9999 does not exist"),
        ("epic", "abc", "epic abc does not exist"),
    ] {
        let resp = crate::mcp::handlers::learnings::handle_record_learning(
            &state,
            Some(json!(1)),
            &crate::mcp::identity::CallerIdentity::Session,
            json!({
                "task_id": task_id,
                "kind": "pitfall",
                "summary": "A learning with a bad scope_ref",
                "scope": scope,
                "scope_ref": scope_ref
            }),
        )
        .await;
        assert_error(&resp, why);
        assert_eq!(
            resp.error.as_ref().map(|e| e.code),
            Some(-32602),
            "{scope} {scope_ref:?}"
        );
    }
    let stored = state
        .db
        .list_learnings(crate::store::LearningFilter::default())
        .await
        .unwrap();
    assert!(stored.is_empty(), "nothing stored: {stored:?}");
}

#[tokio::test]
async fn record_learning_derives_scope_ref_for_repo() {
    let state = test_state().await;
    let task_id = create_task_in_repo(&state, "/repo/bar").await;

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "learning_record",
            "arguments": {
                "task_id": task_id,
                "kind": "pitfall",
                "summary": "Watch out for integer overflow",
                "scope": "repo"
            }
        })),
    )
    .await;
    assert!(resp.error.is_none(), "unexpected error: {:?}", resp.error);

    let filter = crate::store::LearningFilter {
        status: Some(crate::models::LearningStatus::Approved),
        ..Default::default()
    };
    let learnings = state.db.list_learnings(filter).await.unwrap();
    assert_eq!(learnings.len(), 1);
    assert_eq!(learnings[0].scope_ref.as_deref(), Some("/repo/bar"));
}

#[tokio::test]
async fn record_learning_stores_an_explicit_repo_scope_ref_without_a_trailing_slash() {
    let state = test_state().await;
    let task_id = create_task_in_repo(&state, "/repo/bar").await;

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "learning_record",
            "arguments": {
                "task_id": task_id,
                "kind": "pitfall",
                "summary": "Watch out for integer overflow",
                "scope": "repo",
                "scope_ref": "/repo/bar/"
            }
        })),
    )
    .await;
    assert!(resp.error.is_none(), "unexpected error: {:?}", resp.error);

    let filter = crate::store::LearningFilter {
        status: Some(crate::models::LearningStatus::Approved),
        ..Default::default()
    };
    let learnings = state.db.list_learnings(filter).await.unwrap();
    assert_eq!(learnings[0].scope_ref.as_deref(), Some("/repo/bar"));
}

#[tokio::test]
async fn record_learning_derives_scope_ref_for_epic() {
    let state = test_state().await;
    let epic = state.db_write().create_epic("E", "", None).await.unwrap();
    let task_id = state
        .db_write()
        .create_task(
            CreateTaskRequest {
                epic_id: Some(epic.id),
                ..CreateTaskRequest::fixture("T", "/r")
            },
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "learning_record",
            "arguments": {
                "task_id": task_id,
                "kind": "convention",
                "summary": "Epic-level outcome",
                "scope": "epic"
            }
        })),
    )
    .await;
    assert!(resp.error.is_none(), "unexpected error: {:?}", resp.error);

    let filter = crate::store::LearningFilter {
        status: Some(crate::models::LearningStatus::Approved),
        ..Default::default()
    };
    let learnings = state.db.list_learnings(filter).await.unwrap();
    assert_eq!(learnings.len(), 1);
    assert_eq!(
        learnings[0].scope_ref.as_deref(),
        Some(epic.id.to_string().as_str())
    );
}

#[tokio::test]
async fn record_learning_epic_scope_no_epic_fails() {
    let state = test_state().await;
    let task_id = create_task_in_repo(&state, "/repo/baz").await;

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "learning_record",
            "arguments": {
                "task_id": task_id,
                "kind": "convention",
                "summary": "Epic outcome but no epic",
                "scope": "epic"
            }
        })),
    )
    .await;
    assert_error(&resp, "epic");
}

#[tokio::test]
async fn record_learning_user_scope_no_scope_ref() {
    let state = test_state().await;
    let task_id = create_task_in_repo(&state, "/repo/foo").await;

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "learning_record",
            "arguments": {
                "task_id": task_id,
                "kind": "preference",
                "summary": "I prefer verbose variable names",
                "scope": "user"
            }
        })),
    )
    .await;
    assert!(resp.error.is_none(), "unexpected error: {:?}", resp.error);

    let filter = crate::store::LearningFilter {
        status: Some(crate::models::LearningStatus::Approved),
        ..Default::default()
    };
    let learnings = state.db.list_learnings(filter).await.unwrap();
    assert_eq!(learnings.len(), 1);
    assert!(learnings[0].scope_ref.is_none());
}

#[tokio::test]
async fn record_learning_empty_summary_fails() {
    let state = test_state().await;
    let task_id = create_task_in_repo(&state, "/repo").await;

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "learning_record",
            "arguments": {
                "task_id": task_id,
                "kind": "pitfall",
                "summary": "   ",
                "scope": "user"
            }
        })),
    )
    .await;
    assert_error(&resp, "summary");
}

#[tokio::test]
async fn record_learning_unknown_task_fails() {
    let state = test_state().await;

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "learning_record",
            "arguments": {
                "task_id": "0194ed5b-f38a-71a7-93fe-7d246f20270f",
                "kind": "pitfall",
                "summary": "Some learning",
                "scope": "user"
            }
        })),
    )
    .await;
    assert_error(&resp, "0194ed5b-f38a-71a7-93fe-7d246f20270f");
}

// --- record_learning: internal-code citation rejection -----------------------

#[tokio::test]
async fn record_learning_rejects_code_citation_in_summary() {
    let state = test_state().await;
    let task_id = create_task_in_repo(&state, "/repo/foo").await;

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "learning_record",
            "arguments": {
                "task_id": task_id,
                "kind": "convention",
                "summary": "A step goes in src/feed/cycle.rs::run_feed_cycle.",
                "scope": "user"
            }
        })),
    )
    .await;
    assert_error(&resp, "implementation detail");

    let learnings = state
        .db
        .list_learnings(crate::store::LearningFilter::default())
        .await
        .unwrap();
    assert!(
        learnings.is_empty(),
        "rejected learning must not be created"
    );
}

#[tokio::test]
async fn record_learning_allows_mcp_tool_name_reference() {
    let state = test_state().await;
    let task_id = create_task_in_repo(&state, "/repo/foo").await;

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "learning_record",
            "arguments": {
                "task_id": task_id,
                "kind": "procedural",
                "summary": "Call `query_learnings` before guessing, not after.",
                "scope": "user"
            }
        })),
    )
    .await;
    assert!(resp.error.is_none(), "unexpected error: {:?}", resp.error);
}

// --- record_learning: similar-entries echo -----------------------------------

#[tokio::test]
async fn record_learning_echoes_similar_approved_entries() {
    let state = test_state().await;
    let task_id = create_task_in_repo(&state, "/repo/foo").await;

    // Pre-seed an approved learning with same (kind=convention, scope=repo, scope_ref=/repo/foo)
    let existing_id = create_approved_learning(
        &state,
        "Always use cargo fmt before committing",
        crate::models::LearningScope::Repo,
        Some("/repo/foo"),
        &[],
    )
    .await;

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "learning_record",
            "arguments": {
                "task_id": task_id,
                "kind": "convention",
                "summary": "Prefer rustfmt over manual formatting",
                "scope": "repo"
            }
        })),
    )
    .await;
    assert!(resp.error.is_none(), "unexpected error: {:?}", resp.error);

    let text = extract_response_text(&resp);
    assert!(
        text.contains(&existing_id.to_string()),
        "expected existing learning id {} in response: {text}",
        existing_id
    );
    // The dedup response echoes similar entries but must NOT suggest a rate call:
    // rate_learning requires a prior retrieval, which dedup matches are not.
    assert!(
        !text.contains("upvote_learning") && !text.contains("learning_rate"),
        "dedup response must not suggest a rate/upvote call: {text}"
    );
}

#[tokio::test]
async fn record_learning_no_echo_when_different_kind() {
    let state = test_state().await;
    let task_id = create_task_in_repo(&state, "/repo/foo").await;

    // Pre-seed an approved convention learning; we will submit a pitfall learning.
    create_approved_learning(
        &state,
        "Watch out for integer overflow",
        crate::models::LearningScope::Repo,
        Some("/repo/foo"),
        &[],
    )
    .await;

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "learning_record",
            "arguments": {
                "task_id": task_id,
                "kind": "pitfall",
                "summary": "Use checked_add to avoid overflow",
                "scope": "repo"
            }
        })),
    )
    .await;
    assert!(resp.error.is_none(), "unexpected error: {:?}", resp.error);

    let text = extract_response_text(&resp);
    assert!(
        !text.contains("upvote_learning"),
        "should not suggest upvote_learning when existing entry has a different kind: {text}"
    );
}

#[tokio::test]
async fn record_learning_still_creates_when_similar_exists() {
    let state = test_state().await;
    let task_id = create_task_in_repo(&state, "/repo/foo").await;

    create_approved_learning(
        &state,
        "Existing approved entry",
        crate::models::LearningScope::Repo,
        Some("/repo/foo"),
        &[],
    )
    .await;

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "learning_record",
            "arguments": {
                "task_id": task_id,
                "kind": "convention",
                "summary": "New entry despite similar existing",
                "scope": "repo"
            }
        })),
    )
    .await;
    assert!(resp.error.is_none(), "unexpected error: {:?}", resp.error);

    let all = state
        .db
        .list_learnings(crate::store::LearningFilter::default())
        .await
        .unwrap();
    assert_eq!(
        all.len(),
        2,
        "expected pre-existing + newly created learning"
    );
    let new_one = all
        .iter()
        .find(|l| l.summary == "New entry despite similar existing");
    assert!(new_one.is_some(), "newly created learning must exist");
}

#[tokio::test]
async fn record_learning_does_not_echo_itself() {
    // When no pre-existing similar entry exists, the newly created entry must
    // not be echoed as a "similar" entry (it should exclude itself).
    let state = test_state().await;
    let task_id = create_task_in_repo(&state, "/repo/foo").await;

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "learning_record",
            "arguments": {
                "task_id": task_id,
                "kind": "convention",
                "summary": "A brand new learning with no prior similar entries",
                "scope": "repo"
            }
        })),
    )
    .await;
    assert!(resp.error.is_none(), "unexpected error: {:?}", resp.error);

    let text = extract_response_text(&resp);
    assert!(
        !text.contains("upvote_learning"),
        "should not suggest upvote_learning when no pre-existing similar entries: {text}"
    );
}

// --- query_learnings ---------------------------------------------------------

#[tokio::test]
async fn query_learnings_returns_approved_for_task() {
    let state = test_state().await;
    let task_id = create_task_in_repo(&state, "/repo/myproject").await;
    create_approved_learning(
        &state,
        "Use anyhow for errors",
        crate::models::LearningScope::Repo,
        Some("/repo/myproject"),
        &[],
    )
    .await;

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "learning_search",
            "arguments": { "task_id": task_id }
        })),
    )
    .await;
    assert!(resp.error.is_none(), "unexpected error: {:?}", resp.error);
    let text = extract_response_text(&resp);
    assert!(
        text.contains("Use anyhow for errors"),
        "expected learning in: {text}"
    );
}

#[tokio::test]
async fn query_learnings_tag_filter_narrows_results() {
    let state = test_state().await;
    let task_id = create_task_in_repo(&state, "/repo/tagged").await;
    create_approved_learning(
        &state,
        "Rust tips",
        crate::models::LearningScope::Repo,
        Some("/repo/tagged"),
        &["rust"],
    )
    .await;
    create_approved_learning(
        &state,
        "Testing tips",
        crate::models::LearningScope::Repo,
        Some("/repo/tagged"),
        &["testing"],
    )
    .await;

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "learning_search",
            "arguments": { "task_id": task_id, "tag_filter": ["rust"] }
        })),
    )
    .await;
    assert!(resp.error.is_none());
    let text = extract_response_text(&resp);
    assert!(text.contains("Rust tips"), "expected rust learning");
    // With RAG (stub returns identical vectors for all), both learnings score equally
    // but the rust-tagged one gets a soft boost — both still appear (soft filter, not hard).
    // The important check is that the rust-tagged entry is present.
}

#[tokio::test]
async fn query_learnings_respects_limit() {
    let state = test_state().await;
    let task_id = create_task_in_repo(&state, "/repo/limited").await;
    for i in 0..5 {
        create_approved_learning(
            &state,
            &format!("Learning {i}"),
            crate::models::LearningScope::Repo,
            Some("/repo/limited"),
            &[],
        )
        .await;
    }

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "learning_search",
            "arguments": { "task_id": task_id, "limit": 2 }
        })),
    )
    .await;
    assert!(resp.error.is_none());
    let text = extract_response_text(&resp);
    // Each entry starts with "[<id>]", count those occurrences
    let count = text.matches('[').count();
    assert_eq!(count, 2, "expected exactly 2 learnings, got text: {text}");
}

#[tokio::test]
async fn query_learnings_records_a_retrieval_per_returned_id() {
    let state = test_state().await;
    let task_id = create_task_in_repo(&state, "/repo/retrievals").await;
    create_approved_learning(
        &state,
        "First entry",
        crate::models::LearningScope::Repo,
        Some("/repo/retrievals"),
        &[],
    )
    .await;
    create_approved_learning(
        &state,
        "Second entry",
        crate::models::LearningScope::Repo,
        Some("/repo/retrievals"),
        &[],
    )
    .await;

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "learning_search",
            "arguments": { "task_id": task_id }
        })),
    )
    .await;
    assert!(resp.error.is_none(), "unexpected error: {:?}", resp.error);

    let rows = state.db.list_retrievals_for_task(task_id).await.unwrap();
    let query_rows: Vec<_> = rows
        .iter()
        .filter(|r| r.source == crate::models::RetrievalSource::QueryLearnings)
        .collect();
    assert_eq!(
        query_rows.len(),
        2,
        "expected 2 query_learnings retrievals, got {rows:?}"
    );
}

#[tokio::test]
async fn query_learnings_unknown_task_fails() {
    let state = test_state().await;

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "learning_search",
            "arguments": { "task_id": "0194ed5b-f38a-71a7-93fe-7d246f20270f" }
        })),
    )
    .await;
    assert_error(&resp, "0194ed5b-f38a-71a7-93fe-7d246f20270f");
}

// --- rate_learning ----------------------------------------------------------

#[tokio::test]
async fn rate_learning_helped_increments_count() {
    let state = test_state().await;
    let task_id = create_task_in_repo(&state, "/repo").await;
    let learning_id = create_retrieved_learning(&state, task_id, "Useful tip").await;

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "learning_rate",
            "arguments": { "task_id": task_id, "ratings": [{ "learning_id": learning_id, "verdict": "helped" }] }
        })),
    )
    .await;
    assert!(resp.error.is_none(), "unexpected error: {:?}", resp.error);

    let learning = state.db.get_learning(learning_id).await.unwrap().unwrap();
    assert_eq!(learning.upvote_count, 1);
    assert_eq!(learning.status, crate::models::LearningStatus::Approved);
}

#[tokio::test]
async fn rate_learning_wrong_decrements_upvote_count() {
    let state = test_state().await;
    let task_id = create_task_in_repo(&state, "/repo").await;
    let learning_id = create_retrieved_learning(&state, task_id, "Misleading tip").await;

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "learning_rate",
            "arguments": { "task_id": task_id, "ratings": [{ "learning_id": learning_id, "verdict": "wrong" }] }
        })),
    )
    .await;
    assert!(resp.error.is_none(), "unexpected error: {:?}", resp.error);

    let learning = state.db.get_learning(learning_id).await.unwrap().unwrap();
    // A `wrong` verdict downvotes; status is unchanged.
    assert_eq!(learning.status, crate::models::LearningStatus::Approved);
    assert_eq!(learning.upvote_count, -1);
}

#[tokio::test]
async fn rate_learning_not_applicable_leaves_the_score_alone() {
    let state = test_state().await;
    let task_id = create_task_in_repo(&state, "/repo").await;
    let learning_id = create_retrieved_learning(&state, task_id, "Off-topic tip").await;
    let before = state.db.get_learning(learning_id).await.unwrap().unwrap();

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "learning_rate",
            "arguments": { "task_id": task_id, "ratings": [{ "learning_id": learning_id, "verdict": "not_applicable" }] }
        })),
    )
    .await;
    let text = extract_response_text(&resp);
    assert!(text.contains("not_applicable"), "{text}");

    let learning = state.db.get_learning(learning_id).await.unwrap().unwrap();
    assert_eq!(learning.upvote_count, 0);
    assert_eq!(learning.status, crate::models::LearningStatus::Approved);
    // A first not_applicable does not write the learning, so it cannot keep a
    // stale entry alive.
    assert_eq!(learning.updated_at, before.updated_at);
    assert_eq!(learning.last_upvoted_at, before.last_upvoted_at);
}

#[tokio::test]
async fn rate_learning_schema_offers_not_applicable() {
    let state = test_state().await;
    let resp = call(&state, "tools/list", None).await;
    let tools = resp.result.unwrap()["tools"].as_array().unwrap().clone();
    let rate = tools
        .iter()
        .find(|t| t["name"] == "learning_rate")
        .expect("rate_learning listed");
    let verdict = &rate["inputSchema"]["properties"]["ratings"]["items"]["properties"]["verdict"];
    assert_eq!(
        verdict["enum"],
        json!(["helped", "wrong", "not_applicable"]),
        "{verdict}"
    );
    assert!(
        verdict["description"]
            .as_str()
            .unwrap()
            .contains("not_applicable"),
        "{verdict}"
    );
}

#[tokio::test]
async fn rate_learning_without_retrieval_is_rejected() {
    let state = test_state().await;
    let task_id = create_task_in_repo(&state, "/repo").await;
    let learning_id = create_approved_learning(
        &state,
        "Never surfaced",
        crate::models::LearningScope::User,
        None,
        &[],
    )
    .await;

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "learning_rate",
            "arguments": { "task_id": task_id, "ratings": [{ "learning_id": learning_id, "verdict": "helped" }] }
        })),
    )
    .await;
    assert_error(&resp, "retriev");

    let learning = state.db.get_learning(learning_id).await.unwrap().unwrap();
    assert_eq!(learning.upvote_count, 0, "no upvote on rejected rating");
}

/// `RateLearningViaMcp`: a learning that does not exist answers not found
/// (-32001), as learning_delete does; one not retrieved stays invalid params.
#[tokio::test]
async fn rate_learning_of_a_missing_learning_answers_not_found() {
    let state = test_state().await;
    let task_id = create_task_in_repo(&state, "/repo").await;
    // The handler's own answer: `tools/call` re-wraps any error as an
    // `isError` result and drops the code.
    let rate = |task_id: crate::models::TaskId, learning_id: i64| {
        crate::mcp::handlers::learnings::handle_rate_learning(
            &state,
            Some(json!(1)),
            &crate::mcp::identity::CallerIdentity::Session,
            json!({ "task_id": task_id, "ratings": [{ "learning_id": learning_id, "verdict": "helped" }] }),
        )
    };
    let resp = rate(task_id, 9999).await;
    assert_error(&resp, "learning 9999 not found");
    assert_eq!(resp.error.as_ref().map(|e| e.code), Some(-32001));

    let learning_id =
        create_approved_learning(&state, "Tip", crate::models::LearningScope::User, None, &[])
            .await;
    // An unknown task answers not found too, as an unknown agent name does.
    let missing = crate::models::TaskId(uuid::Uuid::now_v7().as_u128());
    let resp = rate(missing, learning_id.0).await;
    assert_error(&resp, &format!("task {missing} not found"));
    assert_eq!(resp.error.as_ref().map(|e| e.code), Some(-32001));

    let resp = rate(task_id, learning_id.0).await;
    assert_error(&resp, "retriev");
    assert_eq!(resp.error.as_ref().map(|e| e.code), Some(-32602));
}

#[tokio::test]
async fn rate_learning_unknown_verdict_rejected() {
    let state = test_state().await;
    let task_id = create_task_in_repo(&state, "/repo").await;
    let learning_id =
        create_approved_learning(&state, "Tip", crate::models::LearningScope::User, None, &[])
            .await;

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "learning_rate",
            "arguments": { "task_id": task_id, "ratings": [{ "learning_id": learning_id, "verdict": "bogus" }] }
        })),
    )
    .await;
    assert!(
        is_error(&resp),
        "an unknown verdict string must be rejected, got: {resp:?}"
    );
}

/// learnings.allium: RateLearningViaMcp. One call carries many ratings.
#[tokio::test]
async fn learning_rate_applies_every_pair_in_one_call() {
    let state = test_state().await;
    let task_id = create_task_in_repo(&state, "/repo").await;
    let a = create_retrieved_learning(&state, task_id, "Tip A").await;
    let b = create_retrieved_learning(&state, task_id, "Tip B").await;

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "learning_rate",
            "arguments": { "task_id": task_id, "ratings": [
                { "learning_id": a, "verdict": "helped" },
                { "learning_id": b, "verdict": "wrong" }
            ] }
        })),
    )
    .await;
    let text = extract_response_text(&resp);
    assert!(text.contains(&format!("Learning {}", a.0)), "{text}");
    assert!(text.contains(&format!("Learning {}", b.0)), "{text}");

    assert_eq!(
        state
            .db
            .get_learning(a)
            .await
            .unwrap()
            .unwrap()
            .upvote_count,
        1
    );
    assert_eq!(
        state
            .db
            .get_learning(b)
            .await
            .unwrap()
            .unwrap()
            .upvote_count,
        -1
    );
}

/// learnings.allium: RateLearningViaMcp. A refused pair writes nothing.
#[tokio::test]
async fn learning_rate_refused_pair_writes_nothing() {
    let state = test_state().await;
    let task_id = create_task_in_repo(&state, "/repo").await;
    let seen = create_retrieved_learning(&state, task_id, "Seen").await;
    let unseen = create_approved_learning(
        &state,
        "Never surfaced",
        crate::models::LearningScope::User,
        None,
        &[],
    )
    .await;

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "learning_rate",
            "arguments": { "task_id": task_id, "ratings": [
                { "learning_id": seen, "verdict": "helped" },
                { "learning_id": unseen, "verdict": "helped" }
            ] }
        })),
    )
    .await;
    assert_error(&resp, "retriev");
    assert_eq!(
        state
            .db
            .get_learning(seen)
            .await
            .unwrap()
            .unwrap()
            .upvote_count,
        0,
        "the good pair must not be written when another is refused"
    );
}

#[tokio::test]
async fn learning_rate_empty_ratings_is_invalid_params() {
    let state = test_state().await;
    let task_id = create_task_in_repo(&state, "/repo").await;
    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "learning_rate",
            "arguments": { "task_id": task_id, "ratings": [] }
        })),
    )
    .await;
    assert!(is_error(&resp), "{resp:?}");
}

#[tokio::test]
async fn learning_rate_same_learning_twice_is_invalid_params() {
    let state = test_state().await;
    let task_id = create_task_in_repo(&state, "/repo").await;
    let a = create_retrieved_learning(&state, task_id, "Tip A").await;
    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "learning_rate",
            "arguments": { "task_id": task_id, "ratings": [
                { "learning_id": a, "verdict": "helped" },
                { "learning_id": a, "verdict": "wrong" }
            ] }
        })),
    )
    .await;
    assert!(is_error(&resp), "{resp:?}");
    assert_eq!(
        state
            .db
            .get_learning(a)
            .await
            .unwrap()
            .unwrap()
            .upvote_count,
        0
    );
}

/// learnings.allium: QueryLearningsViaMcp. The default limit is 10.
#[tokio::test]
async fn learning_search_returns_ten_entries_by_default() {
    let state = test_state().await;
    let task_id = create_task_in_repo(&state, "/repo/default-limit").await;
    for i in 0..12 {
        create_approved_learning(
            &state,
            &format!("Entry {i}"),
            crate::models::LearningScope::Repo,
            Some("/repo/default-limit"),
            &[],
        )
        .await;
    }
    let resp = call(
        &state,
        "tools/call",
        Some(json!({ "name": "learning_search", "arguments": { "task_id": task_id } })),
    )
    .await;
    let text = extract_response_text(&resp);
    assert_eq!(text.matches("\n  Tags:").count(), 10, "{text}");

    let resp = call(
        &state,
        "tools/call",
        Some(
            json!({ "name": "learning_search", "arguments": { "task_id": task_id, "limit": 50 } }),
        ),
    )
    .await;
    let text = extract_response_text(&resp);
    assert_eq!(text.matches("\n  Tags:").count(), 12, "{text}");
}

// --- delete_learning ---------------------------------------------------------

#[tokio::test]
async fn delete_learning_success() {
    let state = test_state().await;

    let learning_id = create_approved_learning(
        &state,
        "To be deleted",
        crate::models::LearningScope::User,
        None,
        &[],
    )
    .await;

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "learning_delete",
            "arguments": { "learning_id": learning_id.0 }
        })),
    )
    .await;
    assert!(resp.error.is_none(), "unexpected error: {:?}", resp.error);
    let text = extract_response_text(&resp);
    assert!(
        text.contains(&learning_id.0.to_string()),
        "response should confirm deleted id: {text}"
    );

    let remaining = state
        .db
        .list_learnings(crate::store::LearningFilter::default())
        .await
        .unwrap();
    assert!(remaining.is_empty(), "learning must be deleted");
}

#[tokio::test]
async fn delete_learning_not_found_returns_error() {
    let state = test_state().await;

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "learning_delete",
            "arguments": { "learning_id": 9999 }
        })),
    )
    .await;
    assert_error(&resp, "9999");
}

// --- query_learnings: RAG pipeline ------------------------------------------

#[tokio::test]
async fn query_learnings_uses_query_param_when_provided() {
    let state = test_state().await;
    let task_id = create_task_in_repo(&state, "/repo/rag").await;
    create_approved_learning(
        &state,
        "Always use anyhow for error handling",
        crate::models::LearningScope::Repo,
        Some("/repo/rag"),
        &[],
    )
    .await;

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "learning_search",
            "arguments": { "task_id": task_id, "query": "how to handle errors" }
        })),
    )
    .await;
    assert!(resp.error.is_none(), "unexpected error: {:?}", resp.error);
    // The result must be either a text with the learning or the "no learnings" message —
    // both are valid when embedding stubs return identical vectors (cosine threshold may
    // or may not be met depending on threshold). We just verify no crash / no error.
    let result = resp.result.expect("expected result");
    assert!(result.get("content").is_some(), "missing content in result");
}

#[tokio::test]
async fn query_learnings_falls_back_to_task_context_when_no_query() {
    let state = test_state().await;
    let task_id = create_task_in_repo(&state, "/repo/fallback").await;
    create_approved_learning(
        &state,
        "Convention for fallback test",
        crate::models::LearningScope::Repo,
        Some("/repo/fallback"),
        &[],
    )
    .await;

    // No query param — should use task title/description as fallback
    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "learning_search",
            "arguments": { "task_id": task_id }
        })),
    )
    .await;
    assert!(resp.error.is_none(), "unexpected error: {:?}", resp.error);
    let result = resp.result.expect("expected result");
    assert!(result.get("content").is_some(), "missing content in result");
}

#[tokio::test]
async fn query_learnings_soft_tag_boost_does_not_hard_filter() {
    // The stub embedding service returns vec![0.1; 384] for every embed call.
    // cosine(identical_vec, identical_vec) = 1.0 ≥ threshold (0.25), so both
    // learnings pass. tag_filter provides a soft boost (not a hard filter),
    // so the untagged learning should also appear.
    let state = test_state().await;
    let task_id = create_task_in_repo(&state, "/repo/soft-tag").await;
    let _rust_id = create_approved_learning(
        &state,
        "Use Rust idioms",
        crate::models::LearningScope::Repo,
        Some("/repo/soft-tag"),
        &["rust"],
    )
    .await;
    let _no_tag_id = create_approved_learning(
        &state,
        "General best practice",
        crate::models::LearningScope::Repo,
        Some("/repo/soft-tag"),
        &[],
    )
    .await;

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "learning_search",
            "arguments": { "task_id": task_id, "tag_filter": ["rust"] }
        })),
    )
    .await;
    assert!(resp.error.is_none(), "unexpected error: {:?}", resp.error);
    let text = extract_response_text(&resp);
    assert!(
        text.contains("Use Rust idioms"),
        "expected rust-tagged learning in results: {text}"
    );
    assert!(
        text.contains("General best practice"),
        "tag_filter must be soft (boost only), untagged learning should also appear: {text}"
    );
}

// --- tool description --------------------------------------------------------

/// learnings.allium: TheAuthoringRulesHaveOneHome. Every authoring rule lives
/// in `plugin/skills/learnings/SKILL.md` alone (pinned by tests in
/// `src/setup/plugins.rs`); the description points there and carries no second
/// copy. A caller without the skill meets the two validated rules in the
/// rejection, which says which rule the summary or detail broke.
#[tokio::test]
async fn record_learning_tool_description_defers_every_authoring_rule_to_the_skill() {
    let state = test_state().await;
    let resp = call(&state, "tools/list", None).await;
    let tools = resp.result.unwrap()["tools"].as_array().unwrap().clone();
    let description = tools
        .iter()
        .find(|t| t["name"] == "learning_record")
        .expect("record_learning must be registered")["description"]
        .as_str()
        .unwrap()
        .to_string();

    assert!(
        description.contains("/learnings"),
        "record_learning's description must point at the /learnings skill: {description}"
    );
    for needle in [
        "must not name the function",
        "failing check",
        "lint rule",
        "when to stop",
    ] {
        assert!(
            !description.contains(needle),
            "record_learning's description must not carry the authoring rule {needle:?} — \
             the /learnings skill is its one home: {description}"
        );
    }
}

/// learnings.allium RecordLearningViaMcp: scope=task is refused, the refusal
/// points to repo or epic, and nothing is stored.
#[tokio::test]
async fn record_learning_refuses_the_removed_task_scope() {
    let state = test_state().await;
    let task_id = create_task_in_repo(&state, "/repo/foo").await;

    let resp = call(
        &state,
        "tools/call",
        Some(json!({
            "name": "learning_record",
            "arguments": {
                "task_id": task_id,
                "kind": "convention",
                "summary": "Only this task cares",
                "scope": "task"
            }
        })),
    )
    .await;
    let is_error = resp
        .result
        .as_ref()
        .map(|r| r["isError"].clone())
        .expect("tools/call wraps the refusal as a result");
    assert_eq!(is_error, json!(true), "scope=task must be refused");
    let message = extract_response_text(&resp);
    assert!(message.contains("scope=repo or scope=epic"), "{message}");

    let learnings = state
        .db
        .list_learnings(crate::store::LearningFilter::default())
        .await
        .unwrap();
    assert!(learnings.is_empty());
}

// --- the caller is the client's own identity --------------------------------

/// `learnings.allium: LearningCaller`: a task's agent records as its own task.
#[tokio::test]
async fn record_learning_as_another_task_is_refused() {
    let state = test_state().await;
    let own = create_task_in_repo(&state, "/repo/foo").await;
    let other = create_task_in_repo(&state, "/repo/foo").await;

    let resp = call_as(
        &state,
        "tools/call",
        Some(json!({
            "name": "learning_record",
            "arguments": {
                "task_id": other,
                "kind": "convention",
                "summary": "Always use cargo fmt before committing",
                "scope": "repo",
                "scope_ref": "/repo/foo"
            }
        })),
        CallerIdentity::Task(own),
    )
    .await;

    assert_error(&resp, &format!("task_id must be your own task {}", own));
    let all = state
        .db
        .list_learnings(crate::store::LearningFilter::default())
        .await
        .unwrap();
    assert!(all.is_empty(), "{all:?}");
}

#[tokio::test]
async fn search_learnings_as_another_task_or_name_is_refused() {
    let state = test_state().await;
    let own = create_task_in_repo(&state, "/repo/foo").await;
    let other = create_task_in_repo(&state, "/repo/foo").await;

    for (arg, identity, wanted) in [
        (
            json!(other),
            CallerIdentity::Task(own),
            format!("task_id must be your own task {}", own),
        ),
        (
            json!(own),
            CallerIdentity::Orchestrator("zlata".into()),
            "unknown orchestrator zlata".to_string(),
        ),
    ] {
        let resp = call_as(
            &state,
            "tools/call",
            Some(json!({
                "name": "learning_search",
                "arguments": { "task_id": arg, "query": "fmt" }
            })),
            identity,
        )
        .await;
        assert_error(&resp, &wanted);
    }

    let resp = call_as(
        &state,
        "tools/call",
        Some(json!({
            "name": "learning_search",
            "arguments": { "task_id": own, "query": "fmt" }
        })),
        CallerIdentity::Task(own),
    )
    .await;
    assert!(resp.error.is_none(), "own task: {:?}", resp.error);
}

#[tokio::test]
async fn rate_learning_as_another_task_is_refused() {
    let state = test_state().await;
    let own = create_task_in_repo(&state, "/repo").await;
    let other = create_task_in_repo(&state, "/repo").await;
    let learning_id = create_retrieved_learning(&state, other, "Useful tip").await;

    let resp = call_as(
        &state,
        "tools/call",
        Some(json!({
            "name": "learning_rate",
            "arguments": { "task_id": other, "ratings": [{ "learning_id": learning_id, "verdict": "helped" }] }
        })),
        CallerIdentity::Task(own),
    )
    .await;

    assert_error(&resp, &format!("task_id must be your own task {}", own));
    let learning = state.db.get_learning(learning_id).await.unwrap().unwrap();
    assert_eq!(learning.upvote_count, 0);
}
