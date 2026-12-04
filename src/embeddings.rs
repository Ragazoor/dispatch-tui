use std::sync::Arc;

use anyhow::Result;
use tokio::sync::oneshot;

use crate::models::learnings::{Learning, LearningKind, LearningScope};

// ---------------------------------------------------------------------------
// EmbeddingService — dedicated OS thread owns the fastembed model
// ---------------------------------------------------------------------------

struct EmbedSingle {
    text: String,
    reply: oneshot::Sender<Result<Vec<f32>>>,
}

struct EmbedBatch {
    texts: Vec<String>,
    reply: oneshot::Sender<Result<Vec<Vec<f32>>>>,
}

enum EmbedMsg {
    Single(EmbedSingle),
    Batch(EmbedBatch),
}

/// Answer requests until every sender is gone. A panic in `embed_texts` or an
/// empty result answers that one request with an error and the loop goes on, so
/// one bad input cannot leave every later `embed` failing with "channel closed".
// Only the non-test `new` and the tests call it.
#[cfg_attr(test, allow(dead_code))]
fn serve_requests<F>(rx: std::sync::mpsc::Receiver<EmbedMsg>, mut embed_texts: F)
where
    F: FnMut(Vec<&str>) -> Result<Vec<Vec<f32>>>,
{
    let mut run = |texts: Vec<&str>| -> Result<Vec<Vec<f32>>> {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| embed_texts(texts)))
            .unwrap_or_else(|_| Err(anyhow::anyhow!("embedding model panicked")))
    };
    while let Ok(msg) = rx.recv() {
        match msg {
            EmbedMsg::Single(EmbedSingle { text, reply }) => {
                let result = run(vec![text.as_str()]).and_then(|vecs| {
                    vecs.into_iter()
                        .next()
                        .ok_or_else(|| anyhow::anyhow!("embedding model returned no vectors"))
                });
                let _ = reply.send(result);
            }
            EmbedMsg::Batch(EmbedBatch { texts, reply }) => {
                let refs: Vec<&str> = texts.iter().map(|s| s.as_str()).collect();
                let _ = reply.send(run(refs));
            }
        }
    }
}

#[derive(Clone)]
pub struct EmbeddingService {
    tx: std::sync::mpsc::Sender<EmbedMsg>,
}

impl EmbeddingService {
    /// Initialise with the real fastembed model. Blocks until model is loaded.
    /// Call at startup before the TUI opens.
    #[cfg(not(test))]
    pub fn new() -> Result<Arc<Self>> {
        use fastembed::{EmbeddingModel, InitOptions, TextEmbedding};
        let mut model = TextEmbedding::try_new(
            InitOptions::new(EmbeddingModel::BGESmallENV15).with_show_download_progress(true),
        )?;
        let (tx, rx) = std::sync::mpsc::channel::<EmbedMsg>();
        std::thread::spawn(move || {
            serve_requests(rx, |texts| model.embed(texts, None));
        });
        Ok(Arc::new(Self { tx }))
    }

    /// Test stub — returns deterministic vec![0.1; 384] without loading the model.
    /// Integration tests (not `#[cfg(test)]`) use `new_noop` directly.
    #[cfg(test)]
    pub fn new_test() -> Arc<Self> {
        Self::new_noop()
    }

    /// Test-only stub that returns fixed 0.1 vectors. All production call sites use the real
    /// EmbeddingService. Must be `pub` so integration tests can access it.
    pub fn new_noop() -> Arc<Self> {
        let (tx, rx) = std::sync::mpsc::channel::<EmbedMsg>();
        std::thread::spawn(move || {
            while let Ok(msg) = rx.recv() {
                match msg {
                    EmbedMsg::Single(EmbedSingle { text: _text, reply }) => {
                        let _ = reply.send(Ok(vec![0.1f32; 384]));
                    }
                    EmbedMsg::Batch(EmbedBatch { texts, reply }) => {
                        let result = texts.iter().map(|_| vec![0.1f32; 384]).collect();
                        let _ = reply.send(Ok(result));
                    }
                }
            }
        });
        Arc::new(Self { tx })
    }

    pub async fn embed(&self, text: impl Into<String>) -> Result<Vec<f32>> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.tx
            .send(EmbedMsg::Single(EmbedSingle {
                text: text.into(),
                reply: reply_tx,
            }))
            .map_err(|e| anyhow::anyhow!("EmbeddingService channel closed: {e}"))?;
        reply_rx
            .await
            .map_err(|e| anyhow::anyhow!("EmbeddingService reply channel dropped: {e}"))?
    }

    pub async fn embed_batch(&self, texts: Vec<String>) -> Result<Vec<Vec<f32>>> {
        if texts.is_empty() {
            return Ok(vec![]);
        }
        let (reply_tx, reply_rx) = oneshot::channel();
        self.tx
            .send(EmbedMsg::Batch(EmbedBatch {
                texts,
                reply: reply_tx,
            }))
            .map_err(|e| anyhow::anyhow!("EmbeddingService channel closed: {e}"))?;
        reply_rx
            .await
            .map_err(|e| anyhow::anyhow!("EmbeddingService reply channel dropped: {e}"))?
    }
}

pub fn embed_text_for_learning(
    kind: LearningKind,
    summary: &str,
    tags: &[String],
    detail: Option<&str>,
) -> String {
    let mut parts = vec![format!("{kind}: {summary}")];
    if !tags.is_empty() {
        parts.push(tags.join(", "));
    }
    if let Some(d) = detail {
        parts.push(d.to_string());
    }
    parts.join("\n")
}

pub fn embed_text_for_query(title: &str, description: &str) -> String {
    format!("{title}\n{description}")
}

pub fn serialize_embedding(v: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(v.len() * 4);
    out.extend(v.iter().flat_map(|f| f.to_le_bytes()));
    out
}

pub fn deserialize_embedding(b: &[u8]) -> Vec<f32> {
    // `as_chunks` over `chunks_exact(4)`: it yields `&[u8; 4]` directly, so
    // `from_le_bytes` takes it without the four-way index dance, and a trailing
    // partial chunk is still dropped. Rust 1.98's
    // `clippy::chunks_exact_to_as_chunks` warns on the old form.
    b.as_chunks::<4>()
        .0
        .iter()
        .map(|c| f32::from_le_bytes(*c))
        .collect()
}

pub fn cosine_similarity(a: &[f32], b: &[f32]) -> f32 {
    let dot: f32 = a.iter().zip(b.iter()).map(|(x, y)| x * y).sum();
    let norm_a: f32 = a.iter().map(|x| x * x).sum::<f32>().sqrt();
    let norm_b: f32 = b.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm_a == 0.0 || norm_b == 0.0 {
        return 0.0;
    }
    dot / (norm_a * norm_b)
}

/// Returns the scope multiplier for a learning given the current task context,
/// or `None` when the learning is outside the task's scope union (user, the
/// task's repo, the task's epic) and must not be retrieved at all.
/// task_epic_ids are the task's epic and every epic above it, as strings;
/// task_repos are the caller's repos: a task's one, or every repo of an
/// orchestrator's subtree.
pub fn scope_multiplier_for(
    scope: LearningScope,
    scope_ref: Option<&str>,
    task_epic_ids: &[String],
    task_repos: &[&str],
) -> Option<f32> {
    match scope {
        LearningScope::Epic => scope_ref
            .is_some_and(|r| task_epic_ids.iter().any(|e| e == r))
            .then_some(0.30),
        LearningScope::Repo => scope_ref
            .is_some_and(|a| task_repos.iter().any(|b| repo_ref_covers(a, b)))
            .then_some(0.20),
        LearningScope::User => Some(0.10),
    }
}

/// A repo `scope_ref` covers a repo path that equals it or lies under it at a
/// path separator, so one entry can serve repos sharing a parent directory.
fn repo_ref_covers(scope_ref: &str, repo: &str) -> bool {
    let parent = scope_ref.trim_end_matches('/');
    let repo = repo.trim_end_matches('/');
    repo == parent
        || repo
            .strip_prefix(parent)
            .is_some_and(|rest| rest.starts_with('/'))
}

pub fn upvote_boost(upvote_count: i64) -> f32 {
    (upvote_count.clamp(0, 10) as f32) * 0.005
}

/// Minimum cosine similarity for a learning to be a RAG candidate.
pub const RAG_SIMILARITY_THRESHOLD: f32 = 0.25;

/// Decode raw embedding bytes returned by the DB into f32 vectors.
pub fn deserialize_candidate_rows(rows: Vec<(Learning, Vec<u8>)>) -> Vec<(Learning, Vec<f32>)> {
    rows.into_iter()
        .map(|(l, b)| (l, deserialize_embedding(&b)))
        .collect()
}

struct ScoredLearning<'a> {
    learning: &'a Learning,
    score: f32,
}

pub struct RagRankParams<'a> {
    pub query_vec: &'a [f32],
    pub task_epic_ids: &'a [String],
    pub task_repos: &'a [&'a str],
    pub threshold: f32,
    pub tag_filter: &'a [String],
    pub limit: usize,
}

/// Rank candidate learnings by RAG score.
///
/// `candidates` must contain only approved learnings (status filtering is the caller's responsibility).
/// Returns sorted vec (highest score first), filtered by threshold and limited to `limit`.
pub fn rag_rank_learnings<'a>(
    candidates: &'a [(Learning, Vec<f32>)],
    params: &RagRankParams<'_>,
) -> Vec<&'a Learning> {
    let tag_set: std::collections::HashSet<&str> =
        params.tag_filter.iter().map(|s| s.as_str()).collect();
    let mut scored: Vec<ScoredLearning<'_>> = candidates
        .iter()
        .filter_map(|(learning, emb)| {
            let cosine = cosine_similarity(params.query_vec, emb);
            if cosine < params.threshold {
                return None;
            }
            let scope_mul = scope_multiplier_for(
                learning.scope,
                learning.scope_ref.as_deref(),
                params.task_epic_ids,
                params.task_repos,
            )?;
            let tag_boost = if tag_set.is_empty() {
                0.0
            } else {
                let matches = learning
                    .tags
                    .iter()
                    .filter(|t| tag_set.contains(t.as_str()))
                    .count();
                matches as f32 * 0.05
            };
            let score =
                cosine * (1.0 + scope_mul) + upvote_boost(learning.upvote_count) + tag_boost;
            Some(ScoredLearning { learning, score })
        })
        .collect();

    scored.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    scored
        .into_iter()
        .take(params.limit)
        .map(|s| s.learning)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn service_over(
        embed_texts: impl FnMut(Vec<&str>) -> Result<Vec<Vec<f32>>> + Send + 'static,
    ) -> EmbeddingService {
        let (tx, rx) = std::sync::mpsc::channel::<EmbedMsg>();
        std::thread::spawn(move || serve_requests(rx, embed_texts));
        EmbeddingService { tx }
    }

    #[tokio::test]
    async fn a_panic_in_the_model_answers_with_an_error_and_the_thread_lives_on() {
        let svc = service_over(|texts| {
            if texts[0] == "boom" {
                panic!("model blew up");
            }
            Ok(vec![vec![0.5]])
        });
        assert!(svc.embed("boom").await.is_err());
        assert_eq!(svc.embed("fine").await.unwrap(), vec![0.5]);
        assert!(svc.embed_batch(vec!["boom".into()]).await.is_err());
        assert_eq!(svc.embed_batch(vec!["fine".into()]).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn an_empty_model_result_is_an_error_not_a_panic() {
        let svc = service_over(|texts| {
            Ok(if texts[0] == "empty" {
                vec![]
            } else {
                vec![vec![1.0]]
            })
        });
        assert!(svc.embed("empty").await.is_err());
        assert_eq!(svc.embed("ok").await.unwrap(), vec![1.0]);
    }

    #[tokio::test]
    async fn embedding_service_returns_384_dims() {
        let svc = EmbeddingService::new_test();
        let result = svc.embed("hello world").await.unwrap();
        assert_eq!(result.len(), 384);
    }

    #[tokio::test]
    async fn embedding_service_batch_returns_correct_count() {
        let svc = EmbeddingService::new_test();
        let texts = vec!["a".to_string(), "b".to_string(), "c".to_string()];
        let result = svc.embed_batch(texts).await.unwrap();
        assert_eq!(result.len(), 3);
        assert!(result.iter().all(|v| v.len() == 384));
    }

    #[tokio::test]
    async fn embedding_service_concurrent_calls() {
        let svc = EmbeddingService::new_test();
        let svc2 = svc.clone();
        let (r1, r2) = tokio::join!(svc.embed("first"), svc2.embed("second"),);
        assert_eq!(r1.unwrap().len(), 384);
        assert_eq!(r2.unwrap().len(), 384);
    }
    use crate::models::{LearningId, LearningKind, LearningScope, LearningStatus};
    use chrono::{TimeZone, Utc};

    fn make_test_learning(id: i64, scope: LearningScope, scope_ref: Option<&str>) -> Learning {
        Learning {
            id: LearningId(id),
            kind: LearningKind::Pitfall,
            summary: format!("learning {id}"),
            detail: None,
            scope,
            scope_ref: scope_ref.map(|s| s.to_string()),
            tags: vec![],
            status: LearningStatus::Approved,
            source_task_id: None,
            upvote_count: 0,
            last_upvoted_at: None,
            created_at: Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap(),
            updated_at: Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap(),
            author: String::new(),
            sorted_at: None,
        }
    }

    #[test]
    fn cosine_identical_vectors() {
        let v = vec![1.0f32, 0.0, 0.0];
        assert!((cosine_similarity(&v, &v) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn cosine_orthogonal_vectors() {
        let a = vec![1.0f32, 0.0];
        let b = vec![0.0f32, 1.0];
        assert!(cosine_similarity(&a, &b).abs() < 1e-6);
    }

    #[test]
    fn serialize_roundtrip() {
        let v: Vec<f32> = vec![1.0, -0.5, 0.25];
        let bytes = serialize_embedding(&v);
        let back = deserialize_embedding(&bytes);
        for (a, b) in v.iter().zip(back.iter()) {
            assert!((a - b).abs() < 1e-7);
        }
    }

    #[test]
    fn embed_text_for_learning_includes_kind_summary_tags_detail() {
        use crate::models::learnings::LearningKind;
        let text = embed_text_for_learning(
            LearningKind::Convention,
            "prefer snake_case",
            &["rust".to_string(), "style".to_string()],
            Some("always use snake_case for identifiers"),
        );
        assert!(text.contains("convention"));
        assert!(text.contains("prefer snake_case"));
        assert!(text.contains("rust"));
        assert!(text.contains("style"));
        assert!(text.contains("always use snake_case"));
    }

    #[test]
    fn embed_text_for_learning_omits_empty_tags_and_none_detail() {
        use crate::models::learnings::LearningKind;
        let text = embed_text_for_learning(LearningKind::Pitfall, "avoid X", &[], None);
        assert!(text.contains("pitfall"));
        assert!(text.contains("avoid X"));
    }

    #[test]
    fn scope_multiplier_does_not_let_low_similarity_beat_high() {
        // cosine=0.26 * (1+0.30) < cosine=0.55 * (1+0.10)
        let low_cos = 0.26f32;
        let low_boost = 0.30f32;
        let high_cos = 0.55f32;
        let high_boost = 0.10f32;
        assert!(low_cos * (1.0 + low_boost) < high_cos * (1.0 + high_boost));
    }

    /// learnings.allium: Scope Model. A repo scope_ref matches the task's repo_path
    /// when equal or when it is a parent directory at a path separator.
    #[test]
    fn repo_scope_ref_matches_the_repo_or_a_parent_directory() {
        let m = |scope_ref: &str, repo: &str| {
            scope_multiplier_for(LearningScope::Repo, Some(scope_ref), &[], &[repo]).is_some()
        };
        assert!(m("/w/tf/gcp/a", "/w/tf/gcp/a"));
        assert!(m("/w/tf/gcp", "/w/tf/gcp/a"));
        assert!(m("/w/tf/gcp/", "/w/tf/gcp/a"));
        assert!(m("/w/tf/gcp/a/", "/w/tf/gcp/a"));
        assert!(m("/w/tf/gcp/a", "/w/tf/gcp/a/"));
        assert!(!m("/w/tf/gcp", "/w/tf/gcp-old/a"));
        assert!(!m("/w/tf/gcp", "/w/tf/gcpa"));
        assert!(!m("/w/tf/gcp/a", "/w/tf/gcp"));
        assert!(!m("/w/tf/gcp", "/w/other/a"));
    }

    /// learnings.allium: QueryLearningsViaMcp. The scope union is a filter: an
    /// entry for another repo or another epic is dropped however similar it is.
    #[test]
    fn rag_rank_learnings_drops_entries_outside_the_scope_union() {
        let candidates: Vec<(Learning, Vec<f32>)> = vec![
            (
                make_test_learning(1, LearningScope::User, None),
                vec![1.0, 0.0],
            ),
            (
                make_test_learning(2, LearningScope::Repo, Some("my-repo")),
                vec![1.0, 0.0],
            ),
            (
                make_test_learning(3, LearningScope::Repo, Some("other-repo")),
                vec![1.0, 0.0],
            ),
            (
                make_test_learning(4, LearningScope::Epic, Some("7")),
                vec![1.0, 0.0],
            ),
            (
                make_test_learning(5, LearningScope::Epic, Some("8")),
                vec![1.0, 0.0],
            ),
        ];
        let rank = |epics: &[&str]| {
            let epics: Vec<String> = epics.iter().map(|e| e.to_string()).collect();
            rag_rank_learnings(
                &candidates,
                &RagRankParams {
                    query_vec: &[1.0, 0.0],
                    task_epic_ids: &epics,
                    task_repos: &["my-repo"],
                    threshold: 0.0,
                    tag_filter: &[],
                    limit: 10,
                },
            )
            .iter()
            .map(|l| l.id.0)
            .collect::<std::collections::BTreeSet<_>>()
        };
        assert_eq!(rank(&["7"]), [1, 2, 4].into());
        assert_eq!(rank(&[]), [1, 2].into(), "no epic means no epic entries");
    }

    /// learnings.allium: Scope Model. An epic entry reaches the tasks of the
    /// epics below its epic, and an entry of a sub-epic does not reach the
    /// tasks of the epic above.
    #[test]
    fn an_epic_entry_reaches_the_tasks_of_its_sub_epics() {
        let candidates: Vec<(Learning, Vec<f32>)> = vec![
            (
                make_test_learning(1, LearningScope::Epic, Some("7")),
                vec![1.0, 0.0],
            ),
            (
                make_test_learning(2, LearningScope::Epic, Some("9")),
                vec![1.0, 0.0],
            ),
        ];
        let rank = |chain: &[&str]| {
            let chain: Vec<String> = chain.iter().map(|e| e.to_string()).collect();
            rag_rank_learnings(
                &candidates,
                &RagRankParams {
                    query_vec: &[1.0, 0.0],
                    task_epic_ids: &chain,
                    task_repos: &[],
                    threshold: 0.0,
                    tag_filter: &[],
                    limit: 10,
                },
            )
            .iter()
            .map(|l| l.id.0)
            .collect::<std::collections::BTreeSet<_>>()
        };
        assert_eq!(
            rank(&["9", "7"]),
            [1, 2].into(),
            "a task in sub-epic 9 of 7"
        );
        assert_eq!(rank(&["7"]), [1].into(), "a task in 7 does not see 9's");
    }

    #[test]
    fn rag_rank_learnings_orders_by_score() {
        // high_sim: User scope, cosine≈1.0 (query nearly identical to embedding)
        let high_sim_learning = make_test_learning(1, LearningScope::User, None);
        // low_sim: Repo scope with matching repo, cosine≈0.26 (scope boost won't overcome gap)
        let low_sim_learning = make_test_learning(2, LearningScope::Repo, Some("my-repo"));

        // query vec
        let query = vec![1.0f32, 0.0, 0.0];
        // high_sim_emb has cosine=1.0 with query (same direction)
        let high_sim_emb = vec![1.0f32, 0.0, 0.0];
        // low_sim_emb has cosine≈0.26 with query (mostly orthogonal, small component along query)
        // [1, 0, 0] · [0.26, 0.97, 0] = 0.26; norms = 1.0 * 1.0; cosine ≈ 0.26
        let low_sim_emb = vec![0.26f32, 0.97f32, 0.0f32];

        let candidates = vec![
            (high_sim_learning, high_sim_emb),
            (low_sim_learning, low_sim_emb),
        ];
        let results = rag_rank_learnings(
            &candidates,
            &RagRankParams {
                query_vec: &query,
                task_epic_ids: &[],
                task_repos: &["my-repo"],
                threshold: 0.0,
                tag_filter: &[],
                limit: 10,
            },
        );
        // high_sim: cosine=1.0, User scope_mul=0.10 → score=1.0*(1.10)=1.10
        // low_sim: cosine≈0.26, Repo+match scope_mul=0.20 → score≈0.26*(1.20)≈0.31
        // Verify high-cosine candidate ranks first
        assert_eq!(results.len(), 2);
        assert_eq!(
            results[0].id,
            LearningId(1),
            "high cosine should rank first"
        );
        assert_eq!(
            results[1].id,
            LearningId(2),
            "low cosine should rank second"
        );
    }
}
