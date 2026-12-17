//! Where `message_send` pushes one message (`mcp-task-tools.allium:
//! MessageRecipient`).

use std::path::PathBuf;

/// A running session a message can be pushed into.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MessageDestination {
    /// A bound Claude conversation. Only a task has a window to break a tie.
    ClaudeSession {
        sessions: PathBuf,
        name: String,
        conversation: String,
        task_window: Option<super::TmuxWindow>,
    },
    /// The bound Codex session that ran in a task worktree or epic session directory.
    CodexWorktree {
        worktree: PathBuf,
        session: crate::codex_server::CodexSession,
    },
}

#[test]
fn unknown_binding_stops_delivery() {
    let home = tempfile::tempdir().unwrap();
    let id = crate::models::DispatchSessionId(uuid::Uuid::now_v7().as_u128());
    assert!(binding(home.path(), id)
        .unwrap_err()
        .contains("unknown session binding"));
}

/// Older SessionStart hooks published only the conversation token.
pub(crate) fn launched_harness(
    home: &std::path::Path,
    id: super::DispatchSessionId,
) -> Result<super::Harness, String> {
    let path = home
        .join(".local/state/dispatch/bindings")
        .join(format!("{id}.harness"));
    match std::fs::read_to_string(path) {
        Ok(raw) => match raw.trim_end_matches('\n') {
            "claude_code" => Ok(super::Harness::ClaudeCode),
            "codex" => Ok(super::Harness::Codex),
            _ => Err(format!("invalid harness for session {id}")),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(format!(
            "missing harness for session {id}: cannot route a task message"
        )),
        Err(e) => Err(format!("cannot read harness for session {id}: {e}")),
    }
}

/// SessionStart publishes a write-once binding under the launching user's home.
pub(crate) fn binding(
    home: &std::path::Path,
    id: super::DispatchSessionId,
) -> Result<String, String> {
    let path = home
        .join(".local/state/dispatch/bindings")
        .join(id.to_string());
    let raw = std::fs::read_to_string(path)
        .map_err(|e| format!("unknown session binding for {id}: {e}"))?;
    let token = raw.trim_end_matches('\n');
    if token.is_empty()
        || token.starts_with('-')
        || !token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return Err(format!("invalid session binding for {id}"));
    }
    Ok(token.to_owned())
}

#[test]
fn first_resume_includes_notice_until_session_start() {
    let tmp = tempfile::tempdir().unwrap();
    let session = crate::models::DispatchSessionId(uuid::Uuid::now_v7().as_u128());
    let dir = tmp.path().join(".local/state/dispatch/first-resume");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(session.to_string()), "Migration instructions").unwrap();
    assert_eq!(
        resume_prompt(tmp.path(), session, Some("question"))
            .unwrap()
            .unwrap(),
        "Migration instructions\n\nquestion"
    );
    std::fs::remove_file(dir.join(session.to_string())).unwrap();
    assert_eq!(
        resume_prompt(tmp.path(), session, Some("next"))
            .unwrap()
            .as_deref(),
        Some("next")
    );
}

/// Only SessionStart acknowledges delivery. A failed launch leaves the
/// pending notice in place for the next attempt.
pub(crate) fn resume_prompt(
    home: &std::path::Path,
    session: super::DispatchSessionId,
    message: Option<&str>,
) -> std::io::Result<Option<String>> {
    let path = home
        .join(".local/state/dispatch/first-resume")
        .join(session.to_string());
    match std::fs::read_to_string(path) {
        Ok(notice) => Ok(Some(match message {
            Some(m) => format!("{notice}\n\n{m}"),
            None => notice,
        })),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(message.map(str::to_owned)),
        Err(e) => Err(e),
    }
}
