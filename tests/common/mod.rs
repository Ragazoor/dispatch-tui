#![allow(
    dead_code,
    reason = "shared test support: not every test crate uses every helper"
)]
#![expect(
    clippy::unwrap_used,
    reason = "test code: a failed step fails the run, not a board"
)]

pub mod spacetime_instance;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use axum::{
    body::{to_bytes, Body},
    http::Request,
};
use serde_json::Value;
use tokio::sync::mpsc;
use tower::ServiceExt;

use dispatch_tui::embeddings::EmbeddingService;
use dispatch_tui::mcp::BackgroundWrite;
use dispatch_tui::process::{MockProcessRunner, ProcessRunner};
use dispatch_tui::store::{self, Store};

/// An embedding service that answers `vec![0.1; 384]` without loading the model.
pub fn fixed_embeddings() -> Arc<EmbeddingService> {
    EmbeddingService::serving(|texts| Ok(texts.iter().map(|_| vec![0.1f32; 384]).collect()))
}

pub async fn test_router() -> (axum::Router, Arc<dyn store::TaskStore>) {
    test_router_with_data_dir(std::env::temp_dir().as_path()).await
}

pub async fn test_router_with_data_dir(
    data_dir: &Path,
) -> (axum::Router, Arc<dyn store::TaskStore>) {
    let db: Arc<dyn store::TaskStore> = Arc::new(Store::open_in_memory().unwrap());
    let runner: Arc<dyn ProcessRunner> =
        Arc::new(MockProcessRunner::new(vec![]).with_no_default_branch());
    let router = dispatch_tui::mcp::router(
        dispatch_tui::mcp::McpDeps {
            db: db.clone(),
            runner,
            embedding_service: fixed_embeddings(),
            data_dir: data_dir.to_path_buf(),
            key_table: dispatch_tui::keybindings::KeyTableLoad::defaults(data_dir),
            home: std::path::PathBuf::from("/nonexistent-test-home"),
            usage_limit_snapshot: std::path::PathBuf::from(
                "/nonexistent-test-home/rate-limits.json",
            ),
            orchestrator_rules: std::path::PathBuf::from(
                "/nonexistent-test-home/orchestrator-context",
            ),
        },
        None,
    );
    (router, db)
}

/// Like [`test_router_with_data_dir`], but installs a completion signal that
/// fires after each fire-and-forget background write. Returns the receiver so
/// tests can await a specific write (e.g. trajectory) deterministically instead
/// of sleeping.
pub async fn test_router_with_bg_done(
    data_dir: &Path,
) -> (
    axum::Router,
    Arc<dyn store::TaskStore>,
    mpsc::UnboundedReceiver<BackgroundWrite>,
) {
    let db: Arc<dyn store::TaskStore> = Arc::new(Store::open_in_memory().unwrap());
    let runner: Arc<dyn ProcessRunner> =
        Arc::new(MockProcessRunner::new(vec![]).with_no_default_branch());
    let (tx, rx) = mpsc::unbounded_channel();
    let router = dispatch_tui::mcp::router_with_bg_done(
        dispatch_tui::mcp::McpDeps {
            db: db.clone(),
            runner,
            embedding_service: fixed_embeddings(),
            data_dir: data_dir.to_path_buf(),
            key_table: dispatch_tui::keybindings::KeyTableLoad::defaults(data_dir),
            home: std::path::PathBuf::from("/nonexistent-test-home"),
            usage_limit_snapshot: std::path::PathBuf::from(
                "/nonexistent-test-home/rate-limits.json",
            ),
            orchestrator_rules: std::path::PathBuf::from(
                "/nonexistent-test-home/orchestrator-context",
            ),
        },
        None,
        Some(tx),
    );
    (router, db, rx)
}

/// Await a specific fire-and-forget background write, draining any other write
/// signals (e.g. usage) that arrive first. Fails if none arrives within 5s.
pub async fn await_bg_write(
    rx: &mut mpsc::UnboundedReceiver<BackgroundWrite>,
    want: BackgroundWrite,
) {
    loop {
        let got = tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .expect("timed out waiting for background write")
            .expect("bg_done channel closed");
        if got == want {
            return;
        }
    }
}

pub async fn post_mcp(router: axum::Router, headers: &[(&str, &str)], body: Value) -> Value {
    let mut builder = Request::post("/mcp").header("content-type", "application/json");
    for (k, v) in headers {
        builder = builder.header(*k, *v);
    }
    let resp = router
        .oneshot(builder.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let bytes = to_bytes(resp.into_body(), 65_536).await.unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

// ---------------------------------------------------------------------------
// Task fixtures
// ---------------------------------------------------------------------------

/// Seed a backlog task directly via the DB API. Task creation is not exposed
/// over the CLI, so every suite that needs a row to act on starts here.
pub async fn seed_task(db: &Store, title: &str) -> dispatch_tui::models::TaskId {
    use dispatch_tui::store::{CreateTaskRequest, TaskCrud};

    db.create_task(
        CreateTaskRequest::fixture(title, "/tmp/test-repo"),
        &dispatch_tui::models::ChangeActor::Operator,
    )
    .await
    .unwrap()
}

/// [`seed_task`], then moved to Running with the given sub-status — the state
/// most hook rules require before they do anything.
pub async fn seed_running_task(
    db: &Store,
    title: &str,
    sub: dispatch_tui::models::SubStatus,
) -> dispatch_tui::models::TaskId {
    use dispatch_tui::store::{TaskCrud, TaskPatch};

    let id = seed_task(db, title).await;
    // The hook facts are the current agent's (agents A4).
    db.give_agent(id);
    db.patch_task(
        id,
        &TaskPatch::new()
            .status(dispatch_tui::models::TaskStatus::Running)
            .sub_status(sub),
        &dispatch_tui::models::ChangeActor::Operator,
    )
    .await
    .unwrap();
    id
}

// ---------------------------------------------------------------------------
// A real board on a real port
// ---------------------------------------------------------------------------

/// A board serving `/mcp` and `/hook` against an in-memory store, plus the
/// temp directory the board writes trajectories into. `db` is the same handle
/// the board serves from, so a test seeds and inspects rows through it.
pub struct Board {
    pub port: u16,
    pub dir: tempfile::TempDir,
    pub db: Arc<Store>,
    bg_writes: tokio::sync::Mutex<mpsc::UnboundedReceiver<BackgroundWrite>>,
}

impl Board {
    pub async fn task(&self, id: dispatch_tui::models::TaskId) -> dispatch_tui::models::Task {
        use dispatch_tui::store::TaskRead;

        self.db.get_task(id).await.unwrap().unwrap()
    }

    /// Await one detached background write of `want`. See [`await_bg_write`].
    pub async fn await_bg_write(&self, want: BackgroundWrite) {
        await_bg_write(&mut *self.bg_writes.lock().await, want).await
    }
}

/// Stand a board up on an OS-allocated port. The listener is claimed before
/// the server is spawned, so the returned port is serving by the time this
/// returns and no caller has to poll for readiness.
pub async fn spawn_board() -> Board {
    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(Store::open_in_memory().unwrap());
    let runner: Arc<dyn ProcessRunner> =
        Arc::new(MockProcessRunner::new(vec![]).with_no_default_branch());
    let (bg_tx, bg_rx) = mpsc::unbounded_channel();
    let router = dispatch_tui::mcp::router_with_bg_done(
        dispatch_tui::mcp::McpDeps {
            db: db.clone(),
            runner,
            embedding_service: fixed_embeddings(),
            data_dir: dir.path().to_path_buf(),
            key_table: dispatch_tui::keybindings::KeyTableLoad::defaults(dir.path()),
            home: std::path::PathBuf::from("/nonexistent-test-home"),
            usage_limit_snapshot: std::path::PathBuf::from(
                "/nonexistent-test-home/rate-limits.json",
            ),
            orchestrator_rules: std::path::PathBuf::from(
                "/nonexistent-test-home/orchestrator-context",
            ),
        },
        None,
        Some(bg_tx),
    );
    let listener = dispatch_tui::mcp::bind(0).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    Board {
        port,
        dir,
        db,
        bg_writes: tokio::sync::Mutex::new(bg_rx),
    }
}

/// A port nothing is listening on: claimed from the OS, then released.
pub async fn dead_port() -> u16 {
    let listener = dispatch_tui::mcp::bind(0).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    port
}

/// Every `.rs` file under `dir`, recursively. With `production_only`, test
/// code is left out: `tests/` directories and files whose name contains
/// `test`. The source-scanning guard tests share this walk.
pub fn rust_files(dir: &Path, production_only: bool) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if path.is_dir() {
                if !(production_only && name == "tests") {
                    stack.push(path);
                }
            } else if path.extension().is_some_and(|e| e == "rs")
                && !(production_only && name.contains("test"))
            {
                out.push(path);
            }
        }
    }
    out
}

/// Read a file by its path relative to the repository root.
pub fn repo_file(rel: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(rel);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("reading {}: {e}", path.display()))
}

pub async fn activate_session(
    db: &dyn store::TaskStore,
    task: dispatch_tui::models::TaskId,
) -> dispatch_tui::models::DispatchSessionId {
    db.give_agent(task);
    let window = dispatch_tui::models::TmuxWindow::legacy_for_task(task);
    db.patch_task(
        task,
        &store::TaskPatch::new().tmux_window(Some(&window)),
        &dispatch_tui::models::ChangeActor::Operator,
    )
    .await
    .unwrap();
    db.current_agent(task)
        .await
        .unwrap()
        .dispatch_session_id
        .unwrap()
}
