//! The curators' learning tools over MCP: the orchestrator as a caller of
//! learning_search and learning_record, learning_search's list form and
//! learning_sort (`learnings.allium`: LearningCaller, RecordLearningViaMcp,
//! QueryLearningsViaMcp, ListLearningsViaMcp, MarkSortedViaMcp).

use super::*;
use crate::models::{EpicId, LearningId, LearningScope, TaskId};

async fn tool(state: &Arc<McpState>, name: &str, arguments: Value) -> JsonRpcResponse {
    call(
        state,
        "tools/call",
        Some(json!({ "name": name, "arguments": arguments })),
    )
    .await
}

async fn tool_as_orchestrator(
    state: &Arc<McpState>,
    orchestrator: &str,
    name: &str,
    arguments: Value,
) -> JsonRpcResponse {
    call_as(
        state,
        "tools/call",
        Some(json!({ "name": name, "arguments": arguments })),
        CallerIdentity::Orchestrator(orchestrator.to_string()),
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

async fn task_in(state: &Arc<McpState>, epic: Option<EpicId>, repo: &str) -> TaskId {
    let mut req = CreateTaskRequest::fixture("T", repo);
    req.epic_id = epic;
    state
        .db_write()
        .create_task(req, &crate::models::ChangeActor::Operator)
        .await
        .unwrap()
}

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

/// An approved learning with the stub embedding `EmbeddingService::new_test()`
/// answers, so a ranked search finds it whenever its scope fits.
async fn learning(
    state: &Arc<McpState>,
    summary: &str,
    scope: LearningScope,
    scope_ref: Option<&str>,
    source_task_id: Option<TaskId>,
) -> LearningId {
    let emb = serialize_embedding(&vec![0.1f32; 384]);
    state
        .db
        .create_learning(CreateLearningRow {
            kind: crate::models::LearningKind::Landscape,
            summary,
            detail: None,
            scope,
            scope_ref,
            tags: &[],
            source_task_id,
            embedding: Some(&emb),
        })
        .await
        .unwrap()
}

async fn finish(state: &Arc<McpState>, epic: EpicId) {
    state
        .db_write()
        .update_epic(
            epic,
            &crate::models::EpicPatch::new().status(crate::models::TaskStatus::Done),
        )
        .await
        .unwrap();
}

async fn sorted_at(state: &Arc<McpState>, id: LearningId) -> Option<chrono::DateTime<chrono::Utc>> {
    state.db.get_learning(id).await.unwrap().unwrap().sorted_at
}

// -- the orchestrator as a caller (LearningCaller) ----------------------------

#[tokio::test]
async fn an_orchestrator_records_at_user_scope_with_no_source_task() {
    let state = test_state().await;
    let e = epic(&state, "E", None).await;
    let name = orchestrator_of(&state, e).await;

    ok_text(
        &tool_as_orchestrator(
            &state,
            &name,
            "learning_record",
            json!({
                "task_id": e,
                "kind": "landscape",
                "summary": "The vendor API pages at 100 rows",
                "scope": "user"
            }),
        )
        .await,
    );

    let all = state
        .db
        .list_learnings(crate::store::LearningFilter::default())
        .await
        .unwrap();
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].scope, LearningScope::User);
    assert_eq!(all[0].source_task_id, None);
}

#[tokio::test]
async fn an_orchestrator_records_at_repo_scope_only_with_a_scope_ref() {
    let state = test_state().await;
    let e = epic(&state, "E", None).await;
    let name = orchestrator_of(&state, e).await;
    let record = |scope: &'static str, scope_ref: Option<&'static str>| {
        let mut args = json!({
            "task_id": e,
            "kind": "landscape",
            "summary": "The vendor API pages at 100 rows",
            "scope": scope
        });
        if let Some(r) = scope_ref {
            args["scope_ref"] = json!(r);
        }
        args
    };

    let epic_scoped =
        tool_as_orchestrator(&state, &name, "learning_record", record("epic", Some("1"))).await;
    assert!(is_error(&epic_scoped));
    assert_eq!(
        error_message(&epic_scoped),
        "an orchestrator records at repo or user scope; keep an epic fact as an epic note"
    );
    let no_ref = tool_as_orchestrator(&state, &name, "learning_record", record("repo", None)).await;
    assert!(is_error(&no_ref));
    assert_eq!(
        error_message(&no_ref),
        "an orchestrator has no repo: pass scope_ref"
    );
    ok_text(
        &tool_as_orchestrator(
            &state,
            &name,
            "learning_record",
            record("repo", Some("/work/vendor")),
        )
        .await,
    );
}

/// The orchestrator's scope union: the user scope, its epic and every epic
/// above it, and the repo of every task in its subtree. Nothing it finds
/// becomes rateable.
#[tokio::test]
async fn an_orchestrators_search_covers_its_subtree_and_records_no_retrieval() {
    let state = test_state().await;
    let top = epic(&state, "Top", None).await;
    let e = epic(&state, "E", Some(top)).await;
    let sub = epic(&state, "Sub", Some(e)).await;
    let other = epic(&state, "Other", None).await;
    let t = task_in(&state, Some(sub), "/repo/sub").await;
    let name = orchestrator_of(&state, e).await;

    let on_top = learning(
        &state,
        "on top",
        LearningScope::Epic,
        Some(&top.to_string()),
        None,
    )
    .await;
    let on_e = learning(
        &state,
        "on e",
        LearningScope::Epic,
        Some(&e.to_string()),
        None,
    )
    .await;
    let in_repo = learning(
        &state,
        "in repo",
        LearningScope::Repo,
        Some("/repo/sub"),
        None,
    )
    .await;
    let user = learning(&state, "user", LearningScope::User, None, None).await;
    let elsewhere = learning(
        &state,
        "elsewhere",
        LearningScope::Repo,
        Some("/repo/other"),
        None,
    )
    .await;
    let other_epic = learning(
        &state,
        "other epic",
        LearningScope::Epic,
        Some(&other.to_string()),
        None,
    )
    .await;

    let text = ok_text(
        &tool_as_orchestrator(&state, &name, "learning_search", json!({ "task_id": e })).await,
    );

    for found in [on_top, on_e, in_repo, user] {
        assert!(
            text.contains(&json!([found]).to_string()),
            "{found:?} in {text}"
        );
    }
    for missing in [elsewhere, other_epic] {
        assert!(
            !text.contains(&json!([missing]).to_string()),
            "{missing:?} in {text}"
        );
    }
    assert!(state
        .db
        .list_retrievals_for_task(t)
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn an_orchestrators_name_is_still_no_task_for_learning_rate() {
    let state = test_state().await;
    let e = epic(&state, "E", None).await;
    let name = orchestrator_of(&state, e).await;
    let l = learning(&state, "x", LearningScope::User, None, None).await;

    let resp = tool(
        &state,
        "learning_rate",
        json!({ "task_id": name, "ratings": [{ "learning_id": l.0, "verdict": "helped" }] }),
    )
    .await;

    assert!(is_error(&resp));
    assert!(
        error_message(&resp).contains("UUIDv7"),
        "{}",
        error_message(&resp)
    );
}

// -- the list form (ListLearningsViaMcp) ---------------------------------------

#[tokio::test]
async fn the_list_form_shows_unsorted_entries_with_their_source() {
    let state = test_state().await;
    let e = epic(&state, "E", None).await;
    let t = task_in(&state, Some(e), "/repo/a").await;
    finish(&state, e).await;
    let first = learning(
        &state,
        "first",
        LearningScope::Repo,
        Some("/repo/a"),
        Some(t),
    )
    .await;
    let second = learning(&state, "second", LearningScope::User, None, None).await;
    let sorted = learning(&state, "sorted", LearningScope::User, None, None).await;
    ok_text(
        &tool(
            &state,
            "learning_sort",
            json!({ "learning_ids": [sorted.0] }),
        )
        .await,
    );

    let text = ok_text(
        &tool(
            &state,
            "learning_search",
            json!({ "task_id": t, "list": true }),
        )
        .await,
    );

    assert!(text.contains(&json!([first]).to_string()), "{text}");
    assert!(text.contains(&json!([second]).to_string()), "{text}");
    assert!(!text.contains(&json!([sorted]).to_string()), "{text}");
    assert!(
        text.contains(&format!("task #{} (repo /repo/a, epic #{} done)", t, e)),
        "{text}"
    );

    let with_sorted = ok_text(
        &tool(
            &state,
            "learning_search",
            json!({ "task_id": t, "list": true, "include_sorted": true }),
        )
        .await,
    );
    assert!(
        with_sorted.contains(&json!([sorted]).to_string()),
        "{with_sorted}"
    );
}

fn position(text: &str, id: LearningId) -> usize {
    text.find(&json!([id]).to_string())
        .unwrap_or_else(|| panic!("{id:?} not listed in {text}"))
}

/// gardener_batch_of: entries with no epic first, then the rest, oldest first
/// within each; none an orchestrated open epic holds, its own or an ancestor,
/// and the last line counts those.
#[tokio::test]
async fn the_list_form_without_an_epic_is_the_gardeners_batch() {
    let state = test_state().await;
    let open = epic(&state, "Open", None).await;
    let done_under_open = epic(&state, "Done child", Some(open)).await;
    let done = epic(&state, "Done", None).await;
    let in_done = task_in(&state, Some(done), "/repo/a").await;
    let in_open = task_in(&state, Some(open), "/repo/a").await;
    let in_none = task_in(&state, None, "/repo/a").await;
    finish(&state, done_under_open).await;
    finish(&state, done).await;

    let done_source = learning(
        &state,
        "done source",
        LearningScope::User,
        None,
        Some(in_done),
    )
    .await;
    let done_scope = learning(
        &state,
        "done scope",
        LearningScope::Epic,
        Some(&done.to_string()),
        None,
    )
    .await;
    let open_source = learning(
        &state,
        "open source",
        LearningScope::User,
        None,
        Some(in_open),
    )
    .await;
    let open_ancestor = learning(
        &state,
        "open ancestor",
        LearningScope::Epic,
        Some(&done_under_open.to_string()),
        None,
    )
    .await;
    let no_epic = learning(&state, "no epic", LearningScope::User, None, None).await;
    let no_epic_task = learning(
        &state,
        "no epic task",
        LearningScope::Repo,
        Some("/repo/a"),
        Some(in_none),
    )
    .await;
    orchestrator_of(&state, open).await;

    let text = ok_text(
        &tool(
            &state,
            "learning_search",
            json!({ "task_id": in_none, "list": true }),
        )
        .await,
    );

    let order: Vec<usize> = [no_epic, no_epic_task, done_source, done_scope]
        .into_iter()
        .map(|id| position(&text, id))
        .collect();
    assert!(order.windows(2).all(|w| w[0] < w[1]), "{text}");
    for held in [open_source, open_ancestor] {
        assert!(
            !text.contains(&json!([held]).to_string()),
            "{held:?} in {text}"
        );
    }
    assert!(
        text.ends_with(
            "2 unsorted entries wait for an orchestrated epic; its orchestrator sorts them when the epic is done."
        ),
        "{text}"
    );

    let cut = ok_text(
        &tool(
            &state,
            "learning_search",
            json!({ "task_id": in_none, "list": true, "limit": 3 }),
        )
        .await,
    );
    assert!(
        cut.contains("1 more unsorted entry remains; pass limit (max 50) or sort these first."),
        "{cut}"
    );
}

/// An open epic holds an entry only while its orchestrator switch is on: an
/// open epic with no switch, such as a long-lived area epic, holds nothing,
/// and its entries fall in with the others by age. A switch on an ancestor
/// holds an open sub-epic's entries.
#[tokio::test]
async fn only_an_orchestrated_open_epic_holds_entries() {
    let state = test_state().await;
    let area = epic(&state, "Area", None).await;
    let project = epic(&state, "Project", None).await;
    let sub = epic(&state, "Sub", Some(project)).await;
    let done = epic(&state, "Done", None).await;
    let in_area = task_in(&state, Some(area), "/repo/a").await;
    let in_sub = task_in(&state, Some(sub), "/repo/a").await;
    let in_done = task_in(&state, Some(done), "/repo/a").await;
    let in_none = task_in(&state, None, "/repo/a").await;
    finish(&state, done).await;
    orchestrator_of(&state, project).await;

    let area_source = learning(
        &state,
        "area source",
        LearningScope::User,
        None,
        Some(in_area),
    )
    .await;
    let done_source = learning(
        &state,
        "done source",
        LearningScope::User,
        None,
        Some(in_done),
    )
    .await;
    let area_scope = learning(
        &state,
        "area scope",
        LearningScope::Epic,
        Some(&area.to_string()),
        None,
    )
    .await;
    let no_epic = learning(&state, "no epic", LearningScope::User, None, None).await;
    let sub_source = learning(
        &state,
        "sub source",
        LearningScope::User,
        None,
        Some(in_sub),
    )
    .await;

    let list = || async {
        ok_text(
            &tool(
                &state,
                "learning_search",
                json!({ "task_id": in_none, "list": true }),
            )
            .await,
        )
    };
    let text = list().await;

    let order: Vec<usize> = [no_epic, area_source, done_source, area_scope]
        .into_iter()
        .map(|id| position(&text, id))
        .collect();
    assert!(order.windows(2).all(|w| w[0] < w[1]), "{text}");
    assert!(!text.contains(&json!([sub_source]).to_string()), "{text}");
    assert!(
        text.ends_with(
            "1 unsorted entry waits for an orchestrated epic; its orchestrator sorts it when the epic is done."
        ),
        "{text}"
    );

    state
        .db_write()
        .switch_orchestrator_off(project)
        .await
        .unwrap();
    let released = list().await;
    position(&released, sub_source);
    assert!(
        !released.contains("waits for an orchestrated epic"),
        "{released}"
    );
}

/// A done orchestrated epic keeps holding its entries while its orchestrator
/// curates: until a summary entry at or after the epic's completed_at, or
/// until config.orchestrator_summary_wait has passed since it.
#[tokio::test]
async fn a_done_epic_holds_its_entries_until_its_summary() {
    let state = test_state().await;
    let project = epic(&state, "Project", None).await;
    let late = epic(&state, "Late", None).await;
    let in_project = task_in(&state, Some(project), "/repo/a").await;
    let in_late = task_in(&state, Some(late), "/repo/a").await;
    let gardener = task_in(&state, None, "/repo/a").await;
    let name = orchestrator_of(&state, project).await;
    orchestrator_of(&state, late).await;
    finish(&state, project).await;
    finish(&state, late).await;
    let long_ago = chrono::Utc::now() - chrono::Duration::minutes(31);
    state
        .db_write()
        .update_epic(
            late,
            &crate::models::EpicPatch::new().completed_at(Some(long_ago)),
        )
        .await
        .unwrap();
    let curating = learning(
        &state,
        "curating",
        LearningScope::User,
        None,
        Some(in_project),
    )
    .await;
    let waited_out = learning(
        &state,
        "waited out",
        LearningScope::User,
        None,
        Some(in_late),
    )
    .await;

    let list = || async {
        ok_text(
            &tool(
                &state,
                "learning_search",
                json!({ "task_id": gardener, "list": true }),
            )
            .await,
        )
    };
    let text = list().await;
    assert!(!text.contains(&json!([curating]).to_string()), "{text}");
    position(&text, waited_out);
    assert!(
        text.ends_with(
            "1 unsorted entry waits for an orchestrated epic; its orchestrator sorts it when the epic is done."
        ),
        "{text}"
    );

    state
        .db
        .record_orchestrator_summary(&name, "all sorted")
        .await
        .unwrap();
    let released = list().await;
    position(&released, curating);
}

/// curation_set(epic): the entries scoped to an epic of its subtree and the
/// entries a task of its subtree recorded, whatever their scope.
#[tokio::test]
async fn the_list_form_with_an_epic_lists_its_curation_set() {
    let state = test_state().await;
    let e = epic(&state, "E", None).await;
    let sub = epic(&state, "Sub", Some(e)).await;
    let other = epic(&state, "Other", None).await;
    let t = task_in(&state, Some(sub), "/repo/a").await;
    let outside = task_in(&state, Some(other), "/repo/a").await;
    let name = orchestrator_of(&state, e).await;

    let scoped = learning(
        &state,
        "scoped",
        LearningScope::Epic,
        Some(&sub.to_string()),
        None,
    )
    .await;
    let recorded = learning(&state, "recorded", LearningScope::User, None, Some(t)).await;
    let not_ours = learning(
        &state,
        "not ours",
        LearningScope::Repo,
        Some("/repo/a"),
        Some(outside),
    )
    .await;

    let text = ok_text(
        &tool_as_orchestrator(
            &state,
            &name,
            "learning_search",
            json!({ "task_id": e, "list": true, "epic_id": e }),
        )
        .await,
    );

    assert!(text.contains(&json!([scoped]).to_string()), "{text}");
    assert!(text.contains(&json!([recorded]).to_string()), "{text}");
    assert!(!text.contains(&json!([not_ours]).to_string()), "{text}");
}

#[tokio::test]
async fn the_list_form_says_how_many_unsorted_entries_remain_when_cut() {
    let state = test_state().await;
    let t = task_in(&state, None, "/repo/a").await;
    for i in 0..3 {
        learning(
            &state,
            &format!("entry {i}"),
            LearningScope::User,
            None,
            None,
        )
        .await;
    }

    let text = ok_text(
        &tool(
            &state,
            "learning_search",
            json!({ "task_id": t, "list": true, "limit": 2 }),
        )
        .await,
    );

    assert!(
        text.ends_with("1 more unsorted entry remains; pass limit (max 50) or sort these first."),
        "{text}"
    );
}

#[tokio::test]
async fn the_list_form_refuses_a_query_or_tag_filter() {
    let state = test_state().await;
    let t = task_in(&state, None, "/repo/a").await;
    for extra in [json!({ "query": "q" }), json!({ "tag_filter": ["x"] })] {
        let mut args = json!({ "task_id": t, "list": true });
        args.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let resp = tool(&state, "learning_search", args).await;
        assert!(is_error(&resp));
        assert_eq!(
            error_message(&resp),
            "list=true reads every entry: pass no query or tag_filter with it"
        );
    }
}

#[tokio::test]
async fn the_list_form_with_an_unknown_epic_answers_not_found() {
    let state = test_state().await;
    let t = task_in(&state, None, "/repo/a").await;

    let resp = tool(
        &state,
        "learning_search",
        json!({ "task_id": t, "list": true, "epic_id": "0194ed5b-f38a-71a7-93fe-7d246f20270f" }),
    )
    .await;

    assert!(is_error(&resp));
    assert_eq!(
        error_message(&resp),
        "Epic 0194ed5b-f38a-71a7-93fe-7d246f20270f not found"
    );
}

#[tokio::test]
async fn the_list_form_records_no_retrieval() {
    let state = test_state().await;
    let t = task_in(&state, None, "/repo/a").await;
    learning(&state, "x", LearningScope::User, None, None).await;

    ok_text(
        &tool(
            &state,
            "learning_search",
            json!({ "task_id": t, "list": true }),
        )
        .await,
    );

    assert!(state
        .db
        .list_retrievals_for_task(t)
        .await
        .unwrap()
        .is_empty());
}

// -- learning_sort (MarkSortedViaMcp) -------------------------------------------

/// The handler's own answer: `tools/call` re-wraps any error as an `isError`
/// result and drops the code.
async fn sort(state: &Arc<McpState>, args: Value) -> JsonRpcResponse {
    crate::mcp::handlers::learnings::handle_sort_learnings(
        state,
        Some(json!(1)),
        &CallerIdentity::Session,
        args,
    )
    .await
}

#[tokio::test]
async fn learning_sort_marks_every_entry_it_names() {
    let state = test_state().await;
    let e = epic(&state, "E", None).await;
    let name = orchestrator_of(&state, e).await;
    let a = learning(&state, "a", LearningScope::User, None, None).await;
    let b = learning(&state, "b", LearningScope::User, None, None).await;
    let c = learning(&state, "c", LearningScope::User, None, None).await;

    ok_text(
        &tool_as_orchestrator(
            &state,
            &name,
            "learning_sort",
            json!({ "learning_ids": [a.0, b.0] }),
        )
        .await,
    );

    assert!(sorted_at(&state, a).await.is_some());
    assert!(sorted_at(&state, b).await.is_some());
    assert!(sorted_at(&state, c).await.is_none());
}

#[tokio::test]
async fn learning_sort_with_an_unknown_id_marks_none() {
    let state = test_state().await;
    let a = learning(&state, "a", LearningScope::User, None, None).await;

    let resp = sort(&state, json!({ "learning_ids": [a.0, 9999] })).await;

    assert_eq!(error_message(&resp), "learning 9999 not found");
    assert_eq!(resp.error.as_ref().map(|e| e.code), Some(-32001));
    assert!(sorted_at(&state, a).await.is_none());
}

#[tokio::test]
async fn learning_sort_refuses_an_empty_list() {
    let state = test_state().await;
    let resp = sort(&state, json!({ "learning_ids": [] })).await;
    assert_eq!(resp.error.as_ref().map(|e| e.code), Some(-32602));
}

/// O18: the orchestrator's one delete is of knowledge-base entries.
#[tokio::test]
async fn an_orchestrator_may_delete_an_entry() {
    let state = test_state().await;
    let e = epic(&state, "E", None).await;
    let name = orchestrator_of(&state, e).await;
    let a = learning(&state, "a", LearningScope::User, None, None).await;

    ok_text(
        &tool_as_orchestrator(
            &state,
            &name,
            "learning_delete",
            json!({ "learning_id": a.0 }),
        )
        .await,
    );

    assert!(state.db.get_learning(a).await.unwrap().is_none());
}
