pub mod handlers;
pub mod identity;
pub mod middleware;
pub mod trajectory;

use crate::notify::notify;
use std::sync::Arc;

use axum::{routing::post, Router};
use tokio::sync::mpsc;

use crate::board_event::BoardEvent;
use crate::embeddings::EmbeddingService;
use crate::models::{DispatchSessionId, EpicId, TaskId};
use crate::process::ProcessRunner;
use crate::service::{EpicServiceApi, LearningServiceApi, Services, TaskServiceApi};
use crate::store;

/// Identifies a fire-and-forget background write performed by the MCP handler.
///
/// Production code never observes these; the variants exist so tests can await
/// a specific detached write deterministically (via `bg_write_done_tx`) instead
/// of sleeping. See `docs/conventions.md` ("No `tokio::time::sleep` in tests").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackgroundWrite {
    /// A usage event was recorded.
    Usage,
    /// A trajectory entry was appended.
    Trajectory,
}

/// The wrap-up action a task is being closed out with. Shared between
/// `session_wrap-up` (whose request row records it) and `session_exit` (whose call must
/// name the same one), so it lives here rather than in a handler submodule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum WrapUpAction {
    Rebase,
    Done,
    Pr,
}

impl WrapUpAction {
    /// The domain value the request rows carry.
    pub(crate) fn mode(self) -> crate::models::WrapUpMode {
        match self {
            WrapUpAction::Rebase => crate::models::WrapUpMode::Rebase,
            WrapUpAction::Done => crate::models::WrapUpMode::Done,
            WrapUpAction::Pr => crate::models::WrapUpMode::Pr,
        }
    }

    pub(crate) const ALL: &'static [WrapUpAction] =
        &[WrapUpAction::Rebase, WrapUpAction::Done, WrapUpAction::Pr];

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            WrapUpAction::Rebase => "rebase",
            WrapUpAction::Done => "done",
            WrapUpAction::Pr => "pr",
        }
    }
}

/// Shared dependencies threaded through the MCP entry points.
/// Bundles the four fields that appear in every signature so callers
/// construct one struct instead of passing a 5–6-argument list.
pub struct McpDeps {
    pub db: Arc<dyn store::TaskStore>,
    pub runner: Arc<dyn ProcessRunner>,
    pub embedding_service: Arc<EmbeddingService>,
    pub data_dir: std::path::PathBuf,
    /// The board's load of the key table (`LoadKeyTable`), which
    /// `keybinding_search` answers from (`CatalogueIsTheDispatchTable`).
    pub key_table: crate::keybindings::KeyTableLoad,
    /// The operator's home directory, which `~` in a learning's repo
    /// `scope_ref` expands against.
    pub home: std::path::PathBuf,
    /// The per-machine Claude subscription snapshot (`crate::budget_snapshot_path`)
    /// that `usage-limit_read` answers from.
    pub usage_limit_snapshot: std::path::PathBuf,
    /// The operator's rules folder for orchestrators, which
    /// `orchestrator-rules_read` and `orchestrator-rule_write` use.
    pub orchestrator_rules: std::path::PathBuf,
}

/// `mcp-task-tools.allium: config.dispatch_task_wait_cap`: how long
/// `task_dispatch` waits on its dispatch request before answering with the
/// request's id and pending state. Shorter than the request's own deadline
/// (`crate::models::DISPATCH_REQUEST_TIMEOUT`), so a slow provisioning
/// answers pending rather than holding the call open to the end.
pub const DISPATCH_TASK_WAIT_CAP: std::time::Duration = std::time::Duration::from_secs(30);

/// How long `session_wrap-up(rebase)` waits on its request row before answering that it
/// is still open: `config.wrap_up_rebase_timeout` plus
/// `config.session_request_backstop_grace` (`mcp-task-tools.allium:
/// WrapUpViaMcp`), by which time this board's host or the module's backstop
/// has finished the row.
pub const WRAP_UP_WAIT_CAP: std::time::Duration = std::time::Duration::from_secs(120 + 10);

pub struct McpState {
    pub(crate) decisions_requests: crate::hooks::DecisionsRequests,
    /// Last incomplete subscription for which a task hook logged a warning.
    hook_outage_warned: std::sync::atomic::AtomicU64,
    /// Order message delivery and self-close for the same recipient.
    session_locks: tokio::sync::Mutex<
        std::collections::HashMap<DispatchSessionId, Arc<tokio::sync::Mutex<()>>>,
    >,
    /// Read-only DB handle. Task/epic *mutations* must go through `task_svc` /
    /// `epic_svc` — calling a mutating method here is a compile error. See the
    /// mutation-boundary section of `docs/conventions.md`.
    pub db: Arc<dyn store::TaskReadStore>,
    pub task_svc: Arc<dyn TaskServiceApi>,
    pub epic_svc: Arc<dyn EpicServiceApi>,
    pub learning_svc: Arc<dyn LearningServiceApi>,
    pub work_package_svc: Arc<dyn crate::service::WorkPackageServiceApi>,
    pub people_svc: Arc<crate::service::PeopleService>,
    /// When set, MCP sends events after mutations to trigger TUI updates.
    pub notify_tx: Option<mpsc::UnboundedSender<BoardEvent>>,
    // Deliberately no `runner`: no handler shells out. Every subprocess a
    // handler used to reach for — the dispatch provisioning, the wrap-up
    // rebase, the session-close tmux teardown — now happens behind
    // `TaskServiceApi`, which owns the runner `McpDeps` supplies. Keeping the
    // field would let the next handler quietly reach past the service layer
    // again; its absence makes that a compile error.
    /// Embedding service used for RAG-based learning_search and for computing
    /// embeddings when a learning is recorded via MCP.
    pub embedding_service: Arc<EmbeddingService>,
    /// Dispatch data directory (where the store's local files live). Trajectory files are
    /// written here under `trajectories/<task_id>.jsonl`.
    pub data_dir: std::path::PathBuf,
    /// The board's load of the key table: the table its key handlers look
    /// keys up in, so `keybinding_search` shows the user's keys
    /// (`CatalogueIsTheDispatchTable`).
    pub(crate) key_table: crate::keybindings::KeyTableLoad,
    /// From [`McpDeps::home`].
    pub(crate) home: std::path::PathBuf,
    /// From [`McpDeps::usage_limit_snapshot`].
    pub(crate) usage_limit_snapshot: std::path::PathBuf,
    /// From [`McpDeps::orchestrator_rules`].
    pub(crate) orchestrator_rules: std::path::PathBuf,
    /// How long `task_dispatch` waits on its request — [`DISPATCH_TASK_WAIT_CAP`]
    /// outside tests, which shorten it to drive the pending answer.
    pub(crate) dispatch_task_wait_cap: std::time::Duration,
    /// How long `session_wrap-up(rebase)` waits on its request — [`WRAP_UP_WAIT_CAP`]
    /// outside tests, which shorten it to drive the still-open answer.
    pub(crate) wrap_up_wait_cap: std::time::Duration,
    /// Fields that exist only to make async tests deterministic. See [`TestHooks`].
    pub(crate) test_hooks: TestHooks,
}

/// Test-support fields grouped out of [`McpState`]'s field list. Not all of
/// these are `#[cfg(test)]` — `bg_write_done_tx` is read unconditionally by
/// production code (`handlers/dispatch.rs`) and is
/// simply always `None` outside tests, whereas `db_write` is compiled only
/// under `#[cfg(test)]`.
pub(crate) struct TestHooks {
    /// Fires with a [`BackgroundWrite`] tag after each fire-and-forget
    /// background write (usage, trajectory) lands, so tests can await it
    /// deterministically instead of sleeping.
    pub(crate) bg_write_done_tx: Option<mpsc::UnboundedSender<BackgroundWrite>>,
    /// Write-capable handle for seeding DB fixtures directly (production
    /// mutations go through `task_svc`/`epic_svc`). Reachable only via
    /// [`McpState::db_write`].
    #[cfg(test)]
    pub(crate) db_write: Arc<dyn store::TaskStore>,
}

impl McpState {
    async fn lock_session(&self, id: DispatchSessionId) -> tokio::sync::OwnedMutexGuard<()> {
        let lock = {
            let mut locks = self.session_locks.lock().await;
            // Only keep locks with a holder or a waiter outside the map.
            locks.retain(|_, lock| Arc::strong_count(lock) > 1);
            locks.entry(id).or_default().clone()
        };
        lock.lock_owned().await
    }

    /// A state with its own services, built from `deps`. Test-only: the
    /// board shares its own through [`with_services`](Self::with_services),
    /// and gating this keeps a production caller from building a second set.
    #[cfg(any(test, feature = "test-support"))]
    pub fn new(deps: McpDeps, notify_tx: Option<mpsc::UnboundedSender<BoardEvent>>) -> Self {
        let services = Services::new(
            deps.db.clone(),
            deps.runner.clone(),
            deps.embedding_service.clone(),
            deps.home.to_str().map(str::to_owned),
            crate::setup::installed_script_path(&deps.data_dir, "bots.conf"),
        );
        Self::with_services(deps, services, notify_tx)
    }

    /// A state over services the caller already built — the board's, so the
    /// MCP server and the TUI share one set (`Services`).
    pub fn with_services(
        deps: McpDeps,
        services: Services,
        notify_tx: Option<mpsc::UnboundedSender<BoardEvent>>,
    ) -> Self {
        let Services {
            tasks: task_svc,
            epics: epic_svc,
            learnings: learning_svc,
            work_packages: work_package_svc,
            people: people_svc,
        } = services;
        // Narrow the write-capable dependency handle to the read-only surface
        // consumers are allowed to touch. Mutations go through the services above.
        let db: Arc<dyn store::TaskReadStore> = deps.db.clone();
        Self {
            decisions_requests: Default::default(),
            hook_outage_warned: Default::default(),
            session_locks: Default::default(),
            db,
            task_svc,
            epic_svc,
            learning_svc,
            work_package_svc,
            people_svc,
            notify_tx,
            embedding_service: deps.embedding_service,
            data_dir: deps.data_dir,
            key_table: deps.key_table,
            home: deps.home,
            usage_limit_snapshot: deps.usage_limit_snapshot,
            orchestrator_rules: deps.orchestrator_rules,
            dispatch_task_wait_cap: DISPATCH_TASK_WAIT_CAP,
            wrap_up_wait_cap: WRAP_UP_WAIT_CAP,
            test_hooks: TestHooks {
                bg_write_done_tx: None,
                #[cfg(test)]
                db_write: deps.db,
            },
        }
    }

    pub fn notify(&self) {
        if let Some(tx) = &self.notify_tx {
            notify(tx, BoardEvent::Refresh);
        }
    }

    /// Test-only write handle for seeding DB fixtures directly. Not available in
    /// production builds, so handler code keeps going through the services.
    #[cfg(test)]
    pub(crate) fn db_write(&self) -> &Arc<dyn store::TaskStore> {
        &self.test_hooks.db_write
    }

    /// Notify the runtime that a single task changed. Prefer this over
    /// `notify()` whenever the affected `task_id` is known: it lets the
    /// runtime reload one row instead of all tasks.
    pub fn notify_task_changed(&self, task_id: TaskId) {
        if let Some(tx) = &self.notify_tx {
            notify(tx, BoardEvent::TaskChanged(task_id));
        }
    }

    /// Notify the runtime that a single epic changed. Use this for epic
    /// updates and for feed-sync batches (one event per sync, not per task).
    pub fn notify_epic_changed(&self, epic_id: EpicId) {
        if let Some(tx) = &self.notify_tx {
            notify(tx, BoardEvent::EpicChanged(epic_id));
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
pub fn router(deps: McpDeps, notify_tx: Option<mpsc::UnboundedSender<BoardEvent>>) -> Router {
    router_with_bg_done(deps, notify_tx, None)
}

/// Like [`router`], but installs a test-only completion signal that fires after
/// each fire-and-forget background write (usage, trajectory). Lets integration
/// tests await detached writes deterministically instead of sleeping.
#[cfg(any(test, feature = "test-support"))]
pub fn router_with_bg_done(
    deps: McpDeps,
    notify_tx: Option<mpsc::UnboundedSender<BoardEvent>>,
    bg_write_done_tx: Option<mpsc::UnboundedSender<BackgroundWrite>>,
) -> Router {
    let mut state = McpState::new(deps, notify_tx);
    state.test_hooks.bg_write_done_tx = bg_write_done_tx;
    router_over(state, None)
}

/// `bound_port` is the port the guard holds `Host` and `Origin` to; `None`
/// (test routers, which have no listener) accepts any.
fn router_over(state: McpState, bound_port: Option<u16>) -> Router {
    let state = Arc::new(state);
    Router::new()
        .route("/mcp", post(handlers::handle_mcp))
        // Claude Code hooks deliver here rather than opening the database
        // themselves — see `HookDelivery` in `docs/specs/agent-health.allium`.
        .route(
            crate::hooks::wire::HOOK_PATH,
            post(handlers::handle_hook_body),
        )
        // The companion panes read here instead of opening the store
        // themselves -- `PanesReadThroughTheBoard` in `docs/specs/agent-tree.allium`.
        .route(
            crate::hooks::wire::PANE_VIEW_PATH,
            post(handlers::handle_pane_view),
        )
        // An orchestrator's pane reads here -- `BoardEpicPaneView` in
        // `docs/specs/epic-pane.allium`.
        .route(
            crate::hooks::wire::EPIC_PANE_VIEW_PATH,
            post(handlers::handle_epic_pane_view),
        )
        // The board orchestrator's pane reads here -- `BoardBoardPaneView`.
        .route(
            crate::hooks::wire::BOARD_PANE_VIEW_PATH,
            post(handlers::handle_board_pane_view),
        )
        // ...and send the operator's answer to an item -- `AnswerIsTheStoresAnswer`.
        .route(
            crate::hooks::wire::EPIC_PANE_ANSWER_PATH,
            post(handlers::handle_epic_pane_answer),
        )
        // ...and ask it to resume a detached agent -- `ResumeIsTheBoardsOwnResume`.
        .route(
            crate::hooks::wire::PANE_RESUME_PATH,
            post(handlers::handle_pane_resume),
        )
        .layer(axum::middleware::from_fn_with_state(
            state.db.clone(),
            middleware::extract_caller_identity,
        ))
        // Outermost: a rejected origin never reaches identity or a handler.
        .layer(axum::middleware::from_fn_with_state(
            bound_port,
            middleware::require_loopback_origin,
        ))
        .with_state(state)
}

/// Claim the port agents reach this board on.
///
/// Separate from [`serve_on`] so the claim happens on the startup path, where a
/// failure can still abort before the board takes the screen — see
/// `startup.allium`'s `AbortWhenTheAgentPortIsTaken`. Bound inside `serve` (as
/// it once was) the failure lands on a stderr the drawn board has already
/// covered, leaving a board no agent can reach and nothing saying so.
///
/// The operator-facing wording for a taken port belongs to the caller
/// (`startup::StartupAbort::AgentPortUnavailable`), which is where every other
/// startup abort is worded; this reports the port and the underlying error.
pub async fn bind(port: u16) -> anyhow::Result<tokio::net::TcpListener> {
    use anyhow::Context;
    tokio::net::TcpListener::bind(format!("127.0.0.1:{port}"))
        .await
        .with_context(|| format!("binding agent port {port}"))
}

/// Serve the MCP API on a listener [`bind`] already claimed, through the
/// board's own `services`.
pub async fn serve_on(
    listener: tokio::net::TcpListener,
    deps: McpDeps,
    services: Services,
    notify_tx: mpsc::UnboundedSender<BoardEvent>,
    decisions_requests: crate::hooks::DecisionsRequests,
) -> anyhow::Result<()> {
    let bound_port = listener.local_addr()?.port();
    let mut state = McpState::with_services(deps, services, Some(notify_tx));
    state.decisions_requests = decisions_requests;
    let app = router_over(state, Some(bound_port));
    axum::serve(listener, app).await?;
    Ok(())
}

#[cfg(test)]
mod port_tests {
    use super::*;

    #[tokio::test]
    async fn bind_fails_when_the_port_is_already_held() {
        let held = bind(0).await.expect("a free port binds");
        let port = held
            .local_addr()
            .expect("bound listener has an address")
            .port();

        let err = bind(port)
            .await
            .expect_err("AbortWhenTheAgentPortIsTaken: a port another process holds must not bind");
        assert!(
            err.to_string().contains(&port.to_string()),
            "the operator must be told which port is taken, got: {err}"
        );
    }
}

#[cfg(test)]
mod services_tests {
    use super::*;

    /// The board builds its services once and hands the same ones to the MCP
    /// server, so an agent's call and a keypress go through one `TaskService`
    /// (one clock, one runner) rather than two built from the same handles.
    #[tokio::test]
    async fn with_services_uses_the_services_it_is_given() {
        let db: Arc<dyn store::TaskStore> = Arc::new(store::Store::open_in_memory().unwrap());
        let runner = crate::process::MockProcessRunner::unused();
        let embedding_service = EmbeddingService::new_test();
        let services = crate::service::Services::new(
            db.clone(),
            runner.clone(),
            embedding_service.clone(),
            Some("/nonexistent-test-home".to_string()),
            std::path::PathBuf::from("/nonexistent-test-home/bots.conf"),
        );

        let state = McpState::with_services(
            McpDeps {
                db,
                runner,
                embedding_service,
                data_dir: std::env::temp_dir(),
                key_table: crate::keybindings::KeyTableLoad::defaults(&std::env::temp_dir()),
                home: std::path::PathBuf::from("/nonexistent-test-home"),
                usage_limit_snapshot: std::path::PathBuf::from(
                    "/nonexistent-test-home/rate-limits.json",
                ),
                orchestrator_rules: std::path::PathBuf::from(
                    "/nonexistent-test-home/orchestrator-context",
                ),
            },
            services.clone(),
            None,
        );

        assert!(Arc::ptr_eq(&state.task_svc, &services.tasks));
        assert!(Arc::ptr_eq(&state.epic_svc, &services.epics));
        assert!(Arc::ptr_eq(&state.learning_svc, &services.learnings));
    }
}

#[cfg(test)]
mod origin_tests {
    use super::*;
    use axum::{body::Body, http::Request, http::StatusCode};
    use tower::util::ServiceExt;

    fn app() -> Router {
        let db: Arc<dyn store::TaskStore> = Arc::new(store::Store::open_in_memory().unwrap());
        router(
            McpDeps {
                db,
                runner: crate::process::MockProcessRunner::unused(),
                embedding_service: EmbeddingService::new_test(),
                data_dir: std::env::temp_dir(),
                key_table: crate::keybindings::KeyTableLoad::defaults(&std::env::temp_dir()),
                home: std::path::PathBuf::from("/nonexistent-test-home"),
                usage_limit_snapshot: std::path::PathBuf::from(
                    "/nonexistent-test-home/rate-limits.json",
                ),
                orchestrator_rules: std::path::PathBuf::from(
                    "/nonexistent-test-home/orchestrator-context",
                ),
            },
            None,
        )
    }

    /// The guard sits on the real router, ahead of every route
    /// (`NonLoopbackRequestsAreRefused`).
    #[tokio::test]
    async fn every_route_rejects_a_foreign_host_and_origin() {
        for path in [
            "/mcp",
            crate::hooks::wire::HOOK_PATH,
            crate::hooks::wire::PANE_VIEW_PATH,
            crate::hooks::wire::PANE_RESUME_PATH,
        ] {
            for (name, value) in [("host", "evil.example"), ("origin", "http://evil.example")] {
                let resp = app()
                    .oneshot(
                        Request::post(path)
                            .header(name, value)
                            .header("content-type", "application/json")
                            .body(Body::from("{}"))
                            .unwrap(),
                    )
                    .await
                    .unwrap();
                assert_eq!(resp.status(), StatusCode::FORBIDDEN, "{path} with {name}");
            }
        }
    }
}
