//! Claude Code's inbox for one session (`agent-health.allium:
//! WakeGoesToTheInbox`): the board sends a wake to the session registered
//! under the orchestrator's name, never through its window's keys.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};

/// How long a write to a session's socket may block before it counts as
/// failed.
const WRITE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// The only peer protocol whose message line this module writes.
const PEER_PROTOCOL: u64 = 1;

/// One session's entry in Claude Code's registry (`<pid>.json`).
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Registered {
    name: Option<String>,
    messaging_socket_path: Option<PathBuf>,
    peer_protocol: Option<u64>,
    #[serde(default)]
    started_at: i64,
}

/// Send `text` to the inbox of the session named `name` in Claude Code's
/// session registry `sessions` (`<claude dir>/sessions`).
pub(super) fn send(sessions: &Path, name: &str, text: &str) -> Result<()> {
    let session = newest_named(sessions, name)?;
    match session.peer_protocol {
        Some(PEER_PROTOCOL) => {}
        other => bail!("session {name} speaks peer protocol {other:?}, not {PEER_PROTOCOL}"),
    }
    let Some(socket) = session.messaging_socket_path else {
        bail!("session {name} has no inbox socket");
    };
    let frame = serde_json::json!({
        "type": "user",
        "message": {"role": "user", "content": text},
    });
    let mut stream = std::os::unix::net::UnixStream::connect(&socket)
        .with_context(|| format!("cannot connect to {name}'s inbox {}", socket.display()))?;
    stream.set_write_timeout(Some(WRITE_TIMEOUT))?;
    let mut line = frame.to_string();
    line.push('\n');
    std::io::Write::write_all(&mut stream, line.as_bytes())
        .with_context(|| format!("cannot write to {name}'s inbox {}", socket.display()))?;
    stream.shutdown(std::net::Shutdown::Write)?;
    Ok(())
}

/// The most recently started session registered under `name`.
fn newest_named(sessions: &Path, name: &str) -> Result<Registered> {
    let entries = std::fs::read_dir(sessions)
        .with_context(|| format!("cannot read the session registry {}", sessions.display()))?;
    entries
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .filter_map(|p| std::fs::read(p).ok())
        .filter_map(|bytes| serde_json::from_slice::<Registered>(&bytes).ok())
        .filter(|r| r.name.as_deref() == Some(name))
        .max_by_key(|r| r.started_at)
        .with_context(|| {
            format!(
                "no Claude Code session named {name} in {}",
                sessions.display()
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::BufRead;
    use std::os::unix::net::UnixListener;

    fn register(sessions: &Path, pid: u32, name: &str, socket: &Path, started_at: i64) {
        std::fs::create_dir_all(sessions).unwrap();
        let entry = serde_json::json!({
            "pid": pid,
            "name": name,
            "messagingSocketPath": socket,
            "peerProtocol": 1,
            "startedAt": started_at,
        });
        std::fs::write(sessions.join(format!("{pid}.json")), entry.to_string()).unwrap();
    }

    /// Accepts one connection and returns the line it carried.
    fn listen(socket: &Path) -> std::thread::JoinHandle<String> {
        let listener = UnixListener::bind(socket).unwrap();
        std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut line = String::new();
            std::io::BufReader::new(stream)
                .read_line(&mut line)
                .unwrap();
            line
        })
    }

    #[test]
    fn the_line_reaches_the_named_sessions_socket_as_a_user_message() {
        let tmp = tempfile::tempdir().unwrap();
        let sessions = tmp.path().join("sessions");
        let socket = tmp.path().join("a.sock");
        register(&sessions, 10, "orch-ada", &socket, 1);
        let other = tmp.path().join("b.sock");
        register(&sessions, 11, "someone-else", &other, 2);
        let heard = listen(&socket);

        send(&sessions, "orch-ada", "[dispatch] Epic #1: wake up.").unwrap();

        let line = heard.join().unwrap();
        assert!(line.ends_with('\n'), "{line:?}");
        let frame: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(
            frame,
            serde_json::json!({
                "type": "user",
                "message": {"role": "user", "content": "[dispatch] Epic #1: wake up."}
            })
        );
    }

    #[test]
    fn the_newest_session_of_the_name_is_the_one_sent_to() {
        let tmp = tempfile::tempdir().unwrap();
        let sessions = tmp.path().join("sessions");
        let old = tmp.path().join("old.sock");
        let new = tmp.path().join("new.sock");
        register(&sessions, 20, "orch-ada", &old, 100);
        register(&sessions, 21, "orch-ada", &new, 200);
        let heard = listen(&new);

        send(&sessions, "orch-ada", "hello").unwrap();

        assert!(heard.join().unwrap().contains("hello"));
    }

    #[test]
    fn no_session_of_that_name_is_an_error_that_names_it() {
        let tmp = tempfile::tempdir().unwrap();
        let sessions = tmp.path().join("sessions");
        register(&sessions, 30, "someone-else", &tmp.path().join("x.sock"), 1);

        let err = send(&sessions, "orch-ada", "hello").unwrap_err();

        assert!(format!("{err:#}").contains("orch-ada"), "{err:#}");
    }

    #[test]
    fn a_session_with_no_inbox_socket_is_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        let sessions = tmp.path().join("sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        std::fs::write(
            sessions.join("40.json"),
            serde_json::json!({"pid": 40, "name": "orch-ada", "peerProtocol": 1}).to_string(),
        )
        .unwrap();

        assert!(send(&sessions, "orch-ada", "hello").is_err());
    }

    #[test]
    fn another_peer_protocol_is_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        let sessions = tmp.path().join("sessions");
        let socket = tmp.path().join("p.sock");
        std::fs::create_dir_all(&sessions).unwrap();
        std::fs::write(
            sessions.join("50.json"),
            serde_json::json!({
                "pid": 50, "name": "orch-ada",
                "messagingSocketPath": socket, "peerProtocol": 2
            })
            .to_string(),
        )
        .unwrap();
        let _listener = UnixListener::bind(&socket).unwrap();

        let err = send(&sessions, "orch-ada", "hello").unwrap_err();

        assert!(format!("{err:#}").contains("protocol"), "{err:#}");
    }

    #[test]
    fn a_socket_nobody_listens_on_is_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        let sessions = tmp.path().join("sessions");
        register(&sessions, 60, "orch-ada", &tmp.path().join("gone.sock"), 1);

        assert!(send(&sessions, "orch-ada", "hello").is_err());
    }

    #[test]
    fn an_unreadable_registry_entry_is_skipped() {
        let tmp = tempfile::tempdir().unwrap();
        let sessions = tmp.path().join("sessions");
        let socket = tmp.path().join("ok.sock");
        register(&sessions, 70, "orch-ada", &socket, 1);
        std::fs::write(sessions.join("71.json"), "not json").unwrap();
        std::fs::write(sessions.join("70.abc.key"), "secret").unwrap();
        let heard = listen(&socket);

        send(&sessions, "orch-ada", "hello").unwrap();

        assert!(heard.join().unwrap().contains("hello"));
    }
}
