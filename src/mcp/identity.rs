use crate::models::{DispatchSessionId, TaskId};

pub const HEADER_SESSION_ID: &str = "X-Caller-Session-Id";
pub const HEADER_KIND: &str = "X-Caller-Kind";
pub const KIND_SESSION: &str = "session";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CallerIdentity {
    Task(TaskId),
    /// An epic's orchestrator, by its name.
    Orchestrator(String),
    /// This machine's board orchestrator, by its name.
    BoardOrchestrator(String),
    Session,
}

/// Keep the session that authenticated this request beside its role. A
/// fresh launch can occupy the same role while a tool waits for a lock.
#[derive(Clone, Debug)]
pub struct Caller {
    pub role: CallerIdentity,
    pub address: Option<(DispatchSessionId, String)>,
}

impl Caller {
    pub fn session() -> Self {
        Self {
            role: CallerIdentity::Session,
            address: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum IdentityError {
    #[error("missing X-Caller-* identity header")]
    Missing,
    #[error("more than one caller identity header set")]
    Conflict,
    #[error("unknown X-Caller-Kind: {0}")]
    UnknownKind(String),
    #[error("invalid X-Caller-Session-Id: {0}")]
    InvalidSession(String),
    #[error("obsolete caller header, supply X-Caller-Session-Id")]
    Obsolete,
    #[error("unreadable {0}: its value is not visible ASCII")]
    Unreadable(&'static str),
    #[error("unknown, stale or ambiguous Dispatch session UUID {0}")]
    Stale(DispatchSessionId),
    #[error("cannot resolve Dispatch session: {0}")]
    Store(String),
}

pub(super) async fn resolve(
    db: &dyn crate::store::TaskReadStore,
    key: DispatchSessionId,
) -> Result<Caller, IdentityError> {
    let ((agents, orchestrators, board), complete) = crate::store::read_whole(db, async {
        (
            db.list_agents().await,
            db.list_orchestrators().await,
            db.board_orchestrator().await,
        )
    })
    .await;
    if !complete {
        return Err(IdentityError::Store("incomplete session list".into()));
    }
    let mut roles = agents
        .into_iter()
        .filter(|a| a.dispatch_session_id == Some(key) && a.is_live())
        .map(|a| (CallerIdentity::Task(a.task_id), a.name))
        .chain(
            orchestrators
                .into_iter()
                .filter(|o| o.dispatch_session_id == Some(key) && o.is_live())
                .map(|o| (CallerIdentity::Orchestrator(o.name.clone()), o.name)),
        )
        .chain(
            board
                .map_err(|e| IdentityError::Store(e.to_string()))?
                .into_iter()
                .filter(|o| o.dispatch_session_id == Some(key) && o.is_live())
                .map(|o| (CallerIdentity::BoardOrchestrator(o.name.clone()), o.name)),
        );
    match (roles.next(), roles.next()) {
        (Some((role, name)), None) => Ok(Caller {
            role,
            address: Some((key, name)),
        }),
        _ => Err(IdentityError::Stale(key)),
    }
}
