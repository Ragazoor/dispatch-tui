use serde::Deserialize;
use serde_json::{json, Value};

use crate::mcp::identity::CallerIdentity;
use crate::mcp::McpState;
use crate::models::{
    LearningId, LearningKind, LearningScope, LearningStatus, LearningVerdict, TaskId,
};
use crate::store::LearningFilter;

use super::types::{
    deserialize_flexible_id, deserialize_optional_flexible_i64, parse_args,
    service_err_to_response, JsonRpcResponse, INTERNAL_ERROR, INVALID_PARAMS,
};

// ---------------------------------------------------------------------------
// Typed argument structs
// ---------------------------------------------------------------------------

/// The `task_id` of learning_search and learning_record: a task, or an
/// orchestrator's name, kept as a name by the resolver
/// (`learnings.allium: LearningCaller`).
#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum CallerArg {
    Task(#[serde(deserialize_with = "deserialize_flexible_id")] TaskId),
    Orchestrator(String),
}

/// Who calls: a task, or an orchestrator standing for its epic.
enum LearningCaller {
    Task(Box<crate::models::Task>),
    Orchestrator(crate::models::EpicId),
}

/// `LearningCaller`'s identity check: a task's agent names its own task and
/// an orchestrator its own name; a session, with no identity of its own, may
/// name any.
fn check_caller_is_identity(
    identity: &CallerIdentity,
    arg: &CallerArg,
) -> Result<(), crate::service::ServiceError> {
    match (identity, arg) {
        (CallerIdentity::Session, _) => Ok(()),
        (CallerIdentity::Task(own), CallerArg::Task(named)) if own == named => Ok(()),
        (CallerIdentity::Orchestrator(own), CallerArg::Orchestrator(named)) if own == named => {
            Ok(())
        }
        (CallerIdentity::Task(own), _) => Err(crate::service::ServiceError::Validation(format!(
            "task_id must be your own task {}: an agent uses the knowledge base as its own task",
            own.0
        ))),
        (CallerIdentity::Orchestrator(own), _) => {
            Err(crate::service::ServiceError::Validation(format!(
                "task_id must be your own name {own}: an orchestrator uses the knowledge base as itself"
            )))
        }
        (CallerIdentity::BoardOrchestrator(_), _) => Err(crate::service::ServiceError::Validation(
            "the board orchestrator has no task or epic to use the knowledge base as".into(),
        )),
    }
}

async fn resolve_caller(
    state: &McpState,
    identity: &CallerIdentity,
    arg: CallerArg,
) -> Result<LearningCaller, crate::service::ServiceError> {
    check_caller_is_identity(identity, &arg)?;
    match arg {
        CallerArg::Task(id) => Ok(LearningCaller::Task(Box::new(
            state.task_svc.get_task(id).await?,
        ))),
        CallerArg::Orchestrator(name) => super::orchestration::orchestrator_named(state, &name)
            .await?
            .map(|o| LearningCaller::Orchestrator(o.epic_id))
            .ok_or_else(|| {
                crate::service::ServiceError::NotFound(
                    super::task_refs::UnknownTaskRef::NoAgent(name).message(),
                )
            }),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RecordLearningArgs {
    pub(super) task_id: CallerArg,
    pub(super) kind: LearningKind,
    pub(super) summary: String,
    pub(super) scope: LearningScope,
    #[serde(default)]
    pub(super) detail: Option<String>,
    #[serde(default)]
    pub(super) scope_ref: Option<String>,
    #[serde(default)]
    pub(super) tags: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct QueryLearningsArgs {
    pub(super) task_id: CallerArg,
    /// The list form (`ListLearningsViaMcp`).
    #[serde(default)]
    pub(super) list: bool,
    #[serde(default, deserialize_with = "deserialize_optional_flexible_i64")]
    pub(super) epic_id: Option<i64>,
    #[serde(default)]
    pub(super) include_sorted: bool,
    /// Optional semantic query string. When omitted, task title + description
    /// are used as the query text fed into the embedding model.
    #[serde(default)]
    pub(super) query: Option<String>,
    /// Optional list of tags; learnings whose tags overlap receive a soft score
    /// boost but entries without matching tags are **not** excluded.
    #[serde(default)]
    pub(super) tag_filter: Option<Vec<String>>,
    #[serde(default, deserialize_with = "deserialize_optional_flexible_i64")]
    pub(super) limit: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RateLearningArgs {
    #[serde(deserialize_with = "deserialize_flexible_id")]
    pub(super) task_id: TaskId,
    pub(super) ratings: Vec<Rating>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Rating {
    #[serde(deserialize_with = "deserialize_flexible_id")]
    pub(super) learning_id: LearningId,
    pub(super) verdict: LearningVerdict,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SortLearningsArgs {
    pub(super) learning_ids: Vec<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DeleteLearningArgs {
    #[serde(deserialize_with = "deserialize_flexible_id")]
    pub(super) learning_id: LearningId,
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

/// The `scope_ref` a new learning is filed under: the caller's explicit one, else
/// the one its `scope` implies for `task`.
/// A repo `scope_ref` as stored: `~` expanded and no trailing `/`, so it
/// compares equal to the task's `repo_path`.
fn normalise_repo_scope_ref(
    raw: &str,
    home: Option<&str>,
) -> Result<String, crate::service::ServiceError> {
    let expanded = crate::models::expand_tilde(raw.trim(), home)
        .map_err(crate::service::ServiceError::Validation)?;
    Ok(match expanded.trim_end_matches('/') {
        "" if expanded.starts_with('/') => "/".to_string(),
        trimmed => trimmed.to_string(),
    })
}

fn resolve_scope_ref(
    home: Option<&str>,
    task: &crate::models::Task,
    scope: LearningScope,
    explicit: Option<String>,
) -> Result<Option<String>, crate::service::ServiceError> {
    if let Some(explicit) = explicit {
        return Ok(Some(match scope {
            LearningScope::Repo => normalise_repo_scope_ref(&explicit, home)?,
            _ => explicit,
        }));
    }
    match scope {
        LearningScope::User => Ok(None),
        LearningScope::Repo => Ok(Some(task.repo_path.clone())),
        LearningScope::Epic => match task.epic_id {
            Some(eid) => Ok(Some(eid.0.to_string())),
            None => Err(crate::service::ServiceError::Validation(
                "scope=epic requires the task to belong to an epic".to_string(),
            )),
        },
    }
}

/// An orchestrator's `scope_ref`: it has no repo and records at no epic
/// scope (`RecordLearningViaMcp`).
fn orchestrator_scope_ref(
    home: Option<&str>,
    scope: LearningScope,
    explicit: Option<String>,
) -> Result<Option<String>, crate::service::ServiceError> {
    let refuse = |why: &str| Err(crate::service::ServiceError::Validation(why.to_string()));
    match (scope, explicit) {
        (LearningScope::Epic, _) => refuse(
            "an orchestrator records at repo or user scope; keep an epic fact as an epic note",
        ),
        (LearningScope::Repo, None) => refuse("an orchestrator has no repo: pass scope_ref"),
        (LearningScope::Repo, Some(r)) => normalise_repo_scope_ref(&r, home).map(Some),
        (LearningScope::User, explicit) => Ok(explicit),
    }
}

/// Up to five approved learnings of the same kind and scope as a new one, so the
/// recorder can prefer an existing entry over a duplicate.
async fn similar_learnings(
    state: &McpState,
    kind: LearningKind,
    scope: LearningScope,
    scope_ref: Option<String>,
    new_id: LearningId,
) -> Result<Vec<crate::models::Learning>, crate::service::ServiceError> {
    let entries = state
        .learning_svc
        .list_learnings(LearningFilter {
            status: Some(LearningStatus::Approved),
            scope: Some(scope),
            scope_ref,
            ..Default::default()
        })
        .await?;
    Ok(entries
        .into_iter()
        .filter(|l| l.kind == kind && l.id != new_id)
        .take(5)
        .collect())
}

pub(super) async fn handle_record_learning(
    state: &McpState,
    id: Option<Value>,
    identity: &CallerIdentity,
    args: Value,
) -> JsonRpcResponse {
    // The task scope is gone (learnings.allium: Scope Model). Say so, and say
    // where the learning belongs, instead of serde's bare "unknown variant".
    if args.get("scope").and_then(Value::as_str) == Some("task") {
        return JsonRpcResponse::err(
            id,
            INVALID_PARAMS,
            "scope=task is not supported; record the learning with scope=repo or scope=epic"
                .to_string(),
        );
    }
    let parsed = match parse_args::<RecordLearningArgs>(&id, args) {
        Ok(a) => a,
        Err(e) => return e,
    };

    // The target task, not the caller: a typo'd id gets the standard not-found
    // answer rather than "Unknown caller task".
    let caller = match resolve_caller(state, identity, parsed.task_id).await {
        Ok(c) => c,
        Err(e) => return service_err_to_response(id, e),
    };
    let home = state.home.to_str();
    let resolved = match &caller {
        LearningCaller::Task(task) => resolve_scope_ref(home, task, parsed.scope, parsed.scope_ref)
            .map(|r| (r, Some(task.id))),
        LearningCaller::Orchestrator(_) => {
            orchestrator_scope_ref(home, parsed.scope, parsed.scope_ref).map(|r| (r, None))
        }
    };
    let (scope_ref, source_task_id) = match resolved {
        Ok(r) => r,
        Err(e) => return service_err_to_response(id, e),
    };

    let scope_filter = scope_ref.clone();
    let created = state
        .learning_svc
        .create_learning(crate::service::CreateLearningParams {
            kind: parsed.kind,
            summary: parsed.summary,
            detail: parsed.detail,
            scope: parsed.scope,
            scope_ref,
            tags: parsed.tags,
            source_task_id,
        })
        .await;
    let learning_id = match created {
        Ok(learning_id) => learning_id,
        Err(e) => return service_err_to_response(id, e),
    };

    let similar = match similar_learnings(
        state,
        parsed.kind,
        parsed.scope,
        scope_filter,
        learning_id,
    )
    .await
    {
        Ok(similar) => similar,
        Err(e) => {
            return JsonRpcResponse::err(
                id,
                INTERNAL_ERROR,
                format!(
                    "Learning {learning_id} was recorded, but the check for similar \
                         learnings failed: {e}. Do not record it again; learning_search finds it."
                ),
            )
        }
    };
    let text = recorded_text(learning_id, parsed.kind, parsed.scope, &similar);
    JsonRpcResponse::ok(id, json!({"content": [{"type": "text", "text": text}]}))
}

/// The confirmation text for a recorded learning, with a duplicate warning
/// when approved entries of the same kind and scope already exist.
fn recorded_text(
    learning_id: LearningId,
    kind: LearningKind,
    scope: LearningScope,
    similar: &[crate::models::Learning],
) -> String {
    let mut text = format!("Learning {learning_id} recorded and active; learning_search finds it.");
    if similar.is_empty() {
        return text;
    }
    text.push_str(&format!(
        "\n\nSimilar approved learnings already exist for \
         (kind={kind}, scope={scope}):",
    ));
    for l in similar {
        text.push_str(&format!(
            "\n  [{}] {} (upvoted {}x)",
            l.id, l.summary, l.upvote_count
        ));
    }
    text.push_str(
        "\n\nIf one of these already captures what you intended, \
         prefer it over keeping this duplicate.",
    );
    text
}

/// Entries `learning_search` returns when `limit` is omitted. Replies had a
/// 90th percentile of 16.5 KB at the old default of 50.
const DEFAULT_SEARCH_LIMIT: i64 = 10;

pub(super) async fn handle_query_learnings(
    state: &McpState,
    id: Option<Value>,
    identity: &CallerIdentity,
    args: Value,
) -> JsonRpcResponse {
    let parsed = match parse_args::<QueryLearningsArgs>(&id, args) {
        Ok(a) => a,
        Err(e) => return e,
    };

    if parsed.list {
        return list_learnings(state, id, identity, parsed).await;
    }
    if parsed.epic_id.is_some() || parsed.include_sorted {
        return JsonRpcResponse::err(
            id,
            INVALID_PARAMS,
            "epic_id and include_sorted belong to the list form: pass list=true".to_string(),
        );
    }
    let caller = match resolve_caller(state, identity, parsed.task_id).await {
        Ok(c) => c,
        Err(e) => return service_err_to_response(id, e),
    };
    let whose = match caller {
        LearningCaller::Task(_) => "task",
        LearningCaller::Orchestrator(_) => "epic",
    };
    let query_note = parsed.query.clone();
    let tag_note = parsed.tag_filter.clone().unwrap_or_default();
    let limit = parsed.limit.unwrap_or(DEFAULT_SEARCH_LIMIT).clamp(1, 50) as usize;

    let ranked = match caller {
        LearningCaller::Task(task) => {
            state
                .learning_svc
                .query_learnings(crate::service::QueryLearningsParams {
                    task_id: task.id,
                    query: parsed.query,
                    tag_filter: parsed.tag_filter.unwrap_or_default(),
                    limit,
                })
                .await
        }
        LearningCaller::Orchestrator(epic) => {
            state
                .learning_svc
                .query_learnings_for_epic(
                    epic,
                    parsed.query,
                    parsed.tag_filter.unwrap_or_default(),
                    limit,
                )
                .await
        }
    };
    let ranked = match ranked {
        Ok(r) => r,
        Err(e) => return service_err_to_response(id, e),
    };

    if ranked.is_empty() {
        return JsonRpcResponse::ok(
            id,
            json!({
                "content": [{
                    "type": "text",
                    "text": format!(
                        "No approved learnings found for this {whose}'s context (query: {}; tag_filter: {}).",
                        query_note.unwrap_or_else(|| format!("{whose} title and description")),
                        if tag_note.is_empty() { "none".to_string() } else { tag_note.join(", ") }
                    )
                }]
            }),
        );
    }

    let text = ranked
        .iter()
        .map(|l| {
            let tags = if l.tags.is_empty() {
                "none".to_string()
            } else {
                l.tags.join(", ")
            };
            format!(
                "[{}] ({}/{}) {}\n  Tags: {} | Upvotes: {}",
                l.id, l.kind, l.scope, l.summary, tags, l.upvote_count
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    let text = if ranked.len() == limit && limit < 50 {
        format!(
            "{text}\n\nShowing {limit} entries; there may be more. Pass limit (max 50) for more."
        )
    } else {
        text
    };

    JsonRpcResponse::ok(id, json!({"content": [{"type": "text", "text": text}]}))
}

/// Entries the list form returns when `limit` is omitted.
const DEFAULT_LIST_LIMIT: i64 = 20;

/// learning_search's list form (`learnings.allium: ListLearningsViaMcp`).
async fn list_learnings(
    state: &McpState,
    id: Option<Value>,
    identity: &CallerIdentity,
    parsed: QueryLearningsArgs,
) -> JsonRpcResponse {
    if parsed.query.is_some() || parsed.tag_filter.is_some() {
        return JsonRpcResponse::err(
            id,
            INVALID_PARAMS,
            "list=true reads every entry: pass no query or tag_filter with it".to_string(),
        );
    }
    if let Err(e) = resolve_caller(state, identity, parsed.task_id).await {
        return service_err_to_response(id, e);
    }
    let limit = parsed.limit.unwrap_or(DEFAULT_LIST_LIMIT).clamp(1, 50) as usize;
    let listing = match state
        .learning_svc
        .list_for_curation(
            parsed.epic_id.map(crate::models::EpicId),
            parsed.include_sorted,
            limit,
        )
        .await
    {
        Ok(l) => l,
        Err(e) => return service_err_to_response(id, e),
    };
    let mut text = if listing.rows.is_empty() {
        "No entries to list.".to_string()
    } else {
        listing
            .rows
            .iter()
            .map(listed_line)
            .collect::<Vec<_>>()
            .join("\n\n")
    };
    let n = listing.unsorted_cut;
    if n > 0 {
        text.push_str(&format!(
            "\n\n{n} more unsorted {} {}; pass limit (max 50) or sort these first.",
            plural(n, "entry", "entries"),
            plural(n, "remains", "remain"),
        ));
    }
    let n = listing.unsorted_held;
    if n > 0 {
        text.push_str(&format!(
            "\n\n{n} unsorted {} {} for an orchestrated epic; its orchestrator sorts {} when the epic is done.",
            plural(n, "entry", "entries"),
            plural(n, "waits", "wait"),
            plural(n, "it", "them"),
        ));
    }
    JsonRpcResponse::ok(id, json!({"content": [{"type": "text", "text": text}]}))
}

fn plural<'a>(n: usize, one: &'a str, many: &'a str) -> &'a str {
    if n == 1 {
        one
    } else {
        many
    }
}

/// One row of the list form: what the curator needs to sort the entry.
fn listed_line(row: &crate::service::ListedLearning) -> String {
    let l = &row.learning;
    let scope = match &l.scope_ref {
        Some(r) => format!("{} {r}", l.scope),
        None => l.scope.to_string(),
    };
    let sorted = l
        .sorted_at
        .map(|t| t.format("%Y-%m-%d").to_string())
        .unwrap_or_else(|| "no".to_string());
    let source = match &row.source {
        None => "none".to_string(),
        Some(s) => {
            let repo = s.repo.as_deref().unwrap_or("gone");
            let epic = match s.epic {
                None => "no epic".to_string(),
                Some((e, Some(status))) => format!("epic #{} {}", e.0, status.as_str()),
                Some((e, None)) => format!("epic #{} gone", e.0),
            };
            format!("task #{} (repo {repo}, {epic})", s.task.0)
        }
    };
    format!(
        "[{}] ({}/{scope}) {}\n  Created: {} | Upvotes: {} | Sorted: {sorted} | Source: {source}",
        l.id,
        l.kind,
        l.summary,
        l.created_at.format("%Y-%m-%d"),
        l.upvote_count
    )
}

/// `learnings.allium: MarkSortedViaMcp`.
pub(super) async fn handle_sort_learnings(
    state: &McpState,
    id: Option<Value>,
    _identity: &CallerIdentity,
    args: Value,
) -> JsonRpcResponse {
    let parsed = match parse_args::<SortLearningsArgs>(&id, args) {
        Ok(a) => a,
        Err(e) => return e,
    };
    let ids: Vec<LearningId> = parsed
        .learning_ids
        .iter()
        .copied()
        .map(LearningId)
        .collect();
    match state.learning_svc.mark_sorted(ids).await {
        Ok(()) => JsonRpcResponse::ok(
            id,
            json!({"content": [{"type": "text", "text": format!(
                "Marked {} learning(s) sorted.",
                parsed.learning_ids.len()
            )}]}),
        ),
        Err(e) => service_err_to_response(id, e),
    }
}

pub(super) async fn handle_rate_learning(
    state: &McpState,
    id: Option<Value>,
    identity: &CallerIdentity,
    args: Value,
) -> JsonRpcResponse {
    let parsed = match parse_args::<RateLearningArgs>(&id, args) {
        Ok(a) => a,
        Err(e) => return e,
    };

    if parsed.ratings.is_empty() {
        return JsonRpcResponse::err(
            id,
            -32602,
            "ratings must hold at least one {learning_id, verdict} pair".to_string(),
        );
    }
    let mut seen = std::collections::HashSet::new();
    for r in &parsed.ratings {
        if !seen.insert(r.learning_id) {
            return JsonRpcResponse::err(
                id,
                -32602,
                format!(
                    "learning {} appears twice in ratings; give one verdict per learning",
                    r.learning_id.0
                ),
            );
        }
    }

    if let Err(e) = check_caller_is_identity(identity, &CallerArg::Task(parsed.task_id)) {
        return service_err_to_response(id, e);
    }
    tracing::info!(
        task_id = parsed.task_id.0,
        count = parsed.ratings.len(),
        "MCP learning_rate"
    );

    let verdicts: Vec<_> = parsed
        .ratings
        .iter()
        .map(|r| (r.learning_id, r.verdict))
        .collect();
    if let Err(e) = state
        .learning_svc
        .apply_verdicts(parsed.task_id, verdicts)
        .await
    {
        return service_err_to_response(id, e);
    }
    let text = parsed
        .ratings
        .iter()
        .map(|r| {
            let note = match r.verdict {
                LearningVerdict::Helped => "recorded as helped (upvoted)",
                LearningVerdict::Wrong => "recorded as wrong (downvoted; no review step)",
                LearningVerdict::NotApplicable => "recorded as not_applicable (score unchanged)",
            };
            format!("Learning {} {note}.", r.learning_id.0)
        })
        .collect::<Vec<_>>()
        .join("\n");
    JsonRpcResponse::ok(id, json!({"content": [{"type": "text", "text": text}]}))
}

pub(super) async fn handle_delete_learning(
    state: &McpState,
    id: Option<Value>,
    _identity: &CallerIdentity,
    args: Value,
) -> JsonRpcResponse {
    let parsed = match parse_args::<DeleteLearningArgs>(&id, args) {
        Ok(a) => a,
        Err(e) => return e,
    };

    let learning_id = parsed.learning_id;

    tracing::info!(learning_id = learning_id.0, "MCP learning_delete");

    match state.learning_svc.delete_learning(learning_id).await {
        Ok(()) => JsonRpcResponse::ok(
            id,
            json!({
                "content": [{
                    "type": "text",
                    "text": format!("Learning {} deleted.", learning_id.0)
                }]
            }),
        ),
        Err(e) => service_err_to_response(id, e),
    }
}

#[cfg(test)]
mod scope_ref_tests {
    use super::normalise_repo_scope_ref as norm;

    #[test]
    fn a_repo_scope_ref_loses_its_trailing_slash_and_expands_tilde() {
        let norm = |raw, home| norm(raw, home).unwrap();
        assert_eq!(norm("/a/repo/", Some("/home/u")), "/a/repo");
        assert_eq!(norm("~/a/repo", Some("/home/u")), "/home/u/a/repo");
        assert_eq!(norm("~/a/repo/", Some("/home/u")), "/home/u/a/repo");
        assert_eq!(norm("/a/repo", Some("/home/u")), "/a/repo");
        assert_eq!(norm("/", Some("/home/u")), "/");
    }

    /// A non-UTF-8 home reaches here as no home: a `~` scope_ref is refused,
    /// not filed under a literal `~`.
    #[test]
    fn a_tilde_scope_ref_without_a_usable_home_is_refused() {
        assert!(matches!(
            norm("~/a/repo", None),
            Err(crate::service::ServiceError::Validation(why)) if why.contains("~/a/repo")
        ));
    }
}
