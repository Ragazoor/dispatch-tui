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

/// A missing record can predate SessionStart bindings. An unreadable one
/// cannot safely be treated as permission to discover a different session.
pub(crate) fn read_session_record(path: PathBuf) -> std::io::Result<Option<String>> {
    match std::fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
        Ok(_) => {
            let mut raw = std::fs::read_to_string(path)?;
            // SessionStart writes exactly one line. Extra whitespace changes
            // the binding the write-once hook will compare on the next start.
            if raw.ends_with('\n') {
                raw.pop();
            }
            Ok(Some(raw))
        }
    }
}

/// Older SessionStart hooks published only the conversation token.
pub(crate) fn recorded_harness(
    home: &std::path::Path,
    id: super::DispatchSessionId,
) -> Result<Option<super::Harness>, String> {
    let path = home
        .join(".local/state/dispatch/bindings")
        .join(format!("{id}.harness"));
    let Some(raw) = read_session_record(path)
        .map_err(|e| format!("cannot read harness for session {id}: {e}"))?
    else {
        return Ok(None);
    };
    match raw.as_str() {
        "claude_code" => Ok(Some(super::Harness::ClaudeCode)),
        "codex" => Ok(Some(super::Harness::Codex)),
        _ => Err(format!("invalid harness for session {id}")),
    }
}

pub(crate) fn launched_harness(
    home: &std::path::Path,
    id: super::DispatchSessionId,
) -> Result<super::Harness, String> {
    recorded_harness(home, id)?
        .ok_or_else(|| format!("missing harness for session {id}: cannot route a task message"))
}

pub(crate) fn resume_binding(
    home: &std::path::Path,
    id: super::DispatchSessionId,
    harness: super::Harness,
) -> Result<Option<String>, String> {
    if recorded_harness(home, id)?.is_some_and(|previous| previous != harness) {
        return Err(format!("the model has changed harness since session {id}"));
    }
    recorded_token(home, id)
}

/// SessionStart publishes a write-once binding under the launching user's home.
pub(crate) fn binding(
    home: &std::path::Path,
    id: super::DispatchSessionId,
) -> Result<String, String> {
    recorded_token(home, id)?.ok_or_else(|| format!("unknown session binding for {id}"))
}

fn recorded_token(
    home: &std::path::Path,
    id: super::DispatchSessionId,
) -> Result<Option<String>, String> {
    let path = home
        .join(".local/state/dispatch/bindings")
        .join(id.to_string());
    let Some(raw) =
        read_session_record(path).map_err(|e| format!("unknown session binding for {id}: {e}"))?
    else {
        return Ok(None);
    };
    if !valid_session_token(&raw) {
        return Err(format!("invalid session binding for {id}"));
    }
    Ok(Some(raw))
}

/// Match the token alphabet enforced by the SessionStart hook in hook-common.sh.
pub(crate) fn valid_session_token(token: &str) -> bool {
    !token.is_empty()
        && !token.starts_with('-')
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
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
