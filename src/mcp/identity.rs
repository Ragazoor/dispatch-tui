use crate::models::TaskId;

pub const HEADER_TASK_ID: &str = "X-Caller-Task-Id";
pub const HEADER_KIND: &str = "X-Caller-Kind";
pub const KIND_SESSION: &str = "session";
/// The orchestrator's caller header (`orchestrators.allium:
/// ItsOwnCallerIdentity`), carrying its name.
pub const HEADER_ORCHESTRATOR: &str = "X-Caller-Orchestrator";
/// The board orchestrator's caller header (`board-orchestrator.allium:
/// BoardOrchestratorIdentity`), carrying its name.
pub const HEADER_BOARD_ORCHESTRATOR: &str = "X-Caller-Board-Orchestrator";

/// Why a write that is not the board orchestrator's own refuses it
/// (`mcp-task-tools.allium: BoardOrchestratorToolsOnly`).
pub const BOARD_ORCHESTRATOR_WRITES_NOTHING: &str =
    "the board orchestrator does not call this: it edits no task, epic or file";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CallerIdentity {
    Task(TaskId),
    /// An epic's orchestrator on this machine, by its name.
    Orchestrator(String),
    /// This machine's board orchestrator, by its name.
    BoardOrchestrator(String),
    Session,
}

impl CallerIdentity {
    /// Parse caller identity from the four optional header values.
    ///
    /// Exactly one of the four headers must be set:
    /// - the task id → `Task(TaskId)`, or `InvalidTaskId` on bad parse.
    /// - the kind `"session"` → `Session`; any other value → `UnknownKind`.
    /// - the orchestrator's name → `Orchestrator`; a blank one →
    ///   `InvalidOrchestrator`.
    /// - the board orchestrator's name → `BoardOrchestrator`; a blank one →
    ///   `InvalidBoardOrchestrator`.
    /// - More than one present → `Conflict`.
    /// - None present → `Missing`.
    pub fn from_headers(
        task_id_header: Option<&str>,
        kind_header: Option<&str>,
        orchestrator_header: Option<&str>,
        board_header: Option<&str>,
    ) -> Result<Self, IdentityError> {
        let present = [
            task_id_header,
            kind_header,
            orchestrator_header,
            board_header,
        ]
        .iter()
        .filter(|h| h.is_some())
        .count();
        if present > 1 {
            return Err(IdentityError::Conflict);
        }
        if let Some(name) = board_header {
            if name.trim().is_empty() {
                return Err(IdentityError::InvalidBoardOrchestrator(name.to_string()));
            }
            return Ok(CallerIdentity::BoardOrchestrator(name.trim().to_string()));
        }
        match (task_id_header, kind_header, orchestrator_header) {
            #[expect(
                clippy::map_err_ignore,
                reason = "the header's own value is what the caller needs to see; the parse error only restates that it is not a number"
            )]
            (Some(raw), _, _) => raw
                .parse::<TaskId>()
                .map(CallerIdentity::Task)
                .map_err(|_| IdentityError::InvalidTaskId(raw.to_string())),
            (_, Some(k), _) if k == KIND_SESSION => Ok(CallerIdentity::Session),
            (_, Some(other), _) => Err(IdentityError::UnknownKind(other.to_string())),
            (_, _, Some(name)) if name.trim().is_empty() => {
                Err(IdentityError::InvalidOrchestrator(name.to_string()))
            }
            (_, _, Some(name)) => Ok(CallerIdentity::Orchestrator(name.trim().to_string())),
            (None, None, None) => Err(IdentityError::Missing),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IdentityError {
    Missing,
    Conflict,
    UnknownKind(String),
    InvalidTaskId(String),
    InvalidOrchestrator(String),
    InvalidBoardOrchestrator(String),
    /// A present header whose value is not visible ASCII.
    Unreadable(&'static str),
}

impl std::fmt::Display for IdentityError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            IdentityError::Missing => write!(f, "missing X-Caller-* identity header"),
            IdentityError::Conflict => {
                write!(f, "more than one of X-Caller-Task-Id, X-Caller-Kind, X-Caller-Orchestrator and X-Caller-Board-Orchestrator set")
            }
            IdentityError::UnknownKind(k) => write!(f, "unknown X-Caller-Kind: {k}"),
            IdentityError::InvalidTaskId(s) => write!(f, "invalid X-Caller-Task-Id: {s}"),
            IdentityError::InvalidOrchestrator(s) => {
                write!(f, "invalid X-Caller-Orchestrator: {s:?}")
            }
            IdentityError::InvalidBoardOrchestrator(s) => {
                write!(f, "invalid X-Caller-Board-Orchestrator: {s:?}")
            }
            IdentityError::Unreadable(header) => {
                write!(f, "unreadable {header}: its value is not visible ASCII")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_header_parses_to_task() {
        assert_eq!(
            CallerIdentity::from_headers(Some("42"), None, None, None),
            Ok(CallerIdentity::Task(TaskId(42)))
        );
    }

    #[test]
    fn kind_session_parses() {
        assert_eq!(
            CallerIdentity::from_headers(None, Some("session"), None, None),
            Ok(CallerIdentity::Session)
        );
    }

    #[test]
    fn missing_headers_rejected() {
        assert_eq!(
            CallerIdentity::from_headers(None, None, None, None),
            Err(IdentityError::Missing)
        );
    }

    #[test]
    fn conflicting_headers_rejected() {
        assert!(matches!(
            CallerIdentity::from_headers(Some("1"), Some("session"), None, None),
            Err(IdentityError::Conflict)
        ));
    }

    #[test]
    fn non_numeric_task_id_rejected() {
        assert!(matches!(
            CallerIdentity::from_headers(Some("not-a-number"), None, None, None),
            Err(IdentityError::InvalidTaskId(_))
        ));
    }

    #[test]
    fn unknown_kind_rejected() {
        assert!(matches!(
            CallerIdentity::from_headers(None, Some("bogus"), None, None),
            Err(IdentityError::UnknownKind(_))
        ));
    }

    #[test]
    fn empty_task_id_header_rejected() {
        assert!(matches!(
            CallerIdentity::from_headers(Some(""), None, None, None),
            Err(IdentityError::InvalidTaskId(s)) if s.is_empty()
        ));
    }

    #[test]
    fn empty_kind_header_rejected() {
        assert!(matches!(
            CallerIdentity::from_headers(None, Some(""), None, None),
            Err(IdentityError::UnknownKind(s)) if s.is_empty()
        ));
    }

    #[test]
    fn orchestrator_header_parses_to_its_name() {
        assert_eq!(
            CallerIdentity::from_headers(None, None, Some("zlata2"), None),
            Ok(CallerIdentity::Orchestrator("zlata2".into()))
        );
    }

    #[test]
    fn orchestrator_beside_another_header_conflicts() {
        assert_eq!(
            CallerIdentity::from_headers(Some("1"), None, Some("zlata2"), None),
            Err(IdentityError::Conflict)
        );
        assert_eq!(
            CallerIdentity::from_headers(None, Some("session"), Some("zlata2"), None),
            Err(IdentityError::Conflict)
        );
    }

    #[test]
    fn blank_orchestrator_header_rejected() {
        assert!(matches!(
            CallerIdentity::from_headers(None, None, Some("  "), None),
            Err(IdentityError::InvalidOrchestrator(_))
        ));
    }

    #[test]
    fn board_orchestrator_header_parses_to_its_name() {
        assert_eq!(
            CallerIdentity::from_headers(None, None, None, Some(" ines ")),
            Ok(CallerIdentity::BoardOrchestrator("ines".into()))
        );
    }

    #[test]
    fn board_orchestrator_beside_another_header_conflicts() {
        for (task, kind, orchestrator) in [
            (Some("1"), None, None),
            (None, Some("session"), None),
            (None, None, Some("zlata2")),
        ] {
            assert_eq!(
                CallerIdentity::from_headers(task, kind, orchestrator, Some("ines")),
                Err(IdentityError::Conflict)
            );
        }
    }

    #[test]
    fn blank_board_orchestrator_header_rejected() {
        assert!(matches!(
            CallerIdentity::from_headers(None, None, None, Some(" ")),
            Err(IdentityError::InvalidBoardOrchestrator(_))
        ));
    }

    #[test]
    fn whitespace_padded_task_id_is_rejected() {
        // Rust's i64::parse rejects leading/trailing whitespace.
        assert!(matches!(
            CallerIdentity::from_headers(Some(" 42 "), None, None, None),
            Err(IdentityError::InvalidTaskId(_))
        ));
    }
}
