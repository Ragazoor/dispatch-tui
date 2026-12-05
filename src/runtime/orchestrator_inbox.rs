//! Claude Code's inbox for one session (`agent-health.allium:
//! WakeGoesToTheInbox`): the board sends a wake to the session registered
//! under the orchestrator's name, never through its window's keys.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};

/// How long a write to a session's socket may block before it counts as
/// failed.
const WRITE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// How long the board listens, after its line, for the session to answer
/// that it held or dropped the message. Claude Code answers nothing for a
/// message it delivers and closes the connection at once.
const ANSWER_WAIT: std::time::Duration = std::time::Duration::from_secs(1);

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
    stream.set_read_timeout(Some(ANSWER_WAIT))?;
    let mut answers = std::io::BufReader::new(stream);
    let mut answer = String::new();
    loop {
        answer.clear();
        match std::io::BufRead::read_line(&mut answers, &mut answer) {
            Ok(0) => return Ok(()),
            Ok(_) => {
                if let Some(why) = not_delivered(&answer) {
                    return Err(why.context(format!("{name}'s inbox did not deliver the message")));
                }
            }
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                return Err(anyhow::Error::new(NoAnswer)
                    .context(format!("{name}'s inbox did not deliver the message")))
            }
            Err(e) => {
                return Err(e).with_context(|| format!("cannot read {name}'s inbox's answer"))
            }
        }
    }
}

/// A `peer_message_hold` answer with state `held`: the session parked the
/// message, and may deliver it later or drop it without telling the board
/// (`agent-health.allium: WakeGoesToTheInbox`).
#[derive(Debug)]
pub(super) struct Held {
    cause: String,
}

impl std::fmt::Display for Held {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "held ({})", self.cause)
    }
}

impl std::error::Error for Held {}

/// The session took the line but neither answered nor closed the connection
/// within the answer wait. Claude Code closes it at once for a message it
/// delivers, so the message may arrive later or never
/// (`agent-health.allium: WakeGoesToTheInbox`).
#[derive(Debug)]
pub(super) struct NoAnswer;

impl std::fmt::Display for NoAnswer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "no answer within {}s", ANSWER_WAIT.as_secs())
    }
}

impl std::error::Error for NoAnswer {}

/// Whether a failed send's message may still reach the session: it was held,
/// or the session gave no answer.
pub(super) fn may_still_arrive(e: &anyhow::Error) -> bool {
    e.downcast_ref::<Held>().is_some() || e.downcast_ref::<NoAnswer>().is_some()
}

/// What a `peer_message_hold` answer says happened to a message that was
/// not delivered, or `None` for any other line.
fn not_delivered(line: &str) -> Option<anyhow::Error> {
    #[expect(
        clippy::disallowed_methods,
        reason = "a parser: an input that does not parse answers None, which is this function's result"
    )]
    let frame: serde_json::Value = serde_json::from_str(line).ok()?;
    if frame["subtype"] != "peer_message_hold" {
        return None;
    }
    let field = |key: &str| frame[key].as_str().unwrap_or("").to_owned();
    match field("state").as_str() {
        "held" => Some(anyhow::Error::new(Held {
            cause: field("cause"),
        })),
        "dropped" => Some(match field("reason").as_str() {
            "" => anyhow::anyhow!("dropped ({})", field("outcome")),
            reason => anyhow::anyhow!("dropped ({}: {reason})", field("outcome")),
        }),
        _ => None,
    }
}

/// The most recently started session registered under `name`.
fn newest_named(sessions: &Path, name: &str) -> Result<Registered> {
    let entries = std::fs::read_dir(sessions)
        .with_context(|| format!("cannot read the session registry {}", sessions.display()))?;
    let mut unreadable = Vec::new();
    let mut newest: Option<Registered> = None;
    for entry in entries {
        let path = match entry {
            Ok(entry) => entry.path(),
            Err(e) => {
                unreadable.push(format!("an entry ({e})"));
                continue;
            }
        };
        if path.extension().is_none_or(|x| x != "json") {
            continue;
        }
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            // A session that ended while the registry was read.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                unreadable.push(format!("{} ({e})", path.display()));
                continue;
            }
        };
        let registered = match serde_json::from_slice::<Registered>(&bytes) {
            Ok(registered) => registered,
            Err(e) => {
                unreadable.push(format!("{} ({e})", path.display()));
                continue;
            }
        };
        if registered.name.as_deref() == Some(name)
            && newest
                .as_ref()
                .is_none_or(|n| registered.started_at > n.started_at)
        {
            newest = Some(registered);
        }
    }
    match newest {
        Some(session) => Ok(session),
        None if unreadable.is_empty() => bail!(
            "no Claude Code session named {name} in {}",
            sessions.display()
        ),
        None => bail!(
            "no Claude Code session named {name} in {}; could not read {}",
            sessions.display(),
            unreadable.join(", ")
        ),
    }
}

/// A Claude Code session as its registry entry and inbox show it, for the
/// tests of this module and of the orchestrator host.
#[cfg(test)]
pub(super) mod fake {
    use std::io::BufRead;
    use std::path::Path;
    use std::sync::{Arc, Mutex};

    /// Write `entry` as session `pid`'s registry entry.
    pub(in crate::runtime) fn register(sessions: &Path, pid: u32, entry: serde_json::Value) {
        std::fs::create_dir_all(sessions).unwrap();
        std::fs::write(sessions.join(format!("{pid}.json")), entry.to_string()).unwrap();
    }

    /// The message contents an inbox received. It records each before it
    /// closes the connection, and `send` returns only once the connection is
    /// closed, so a sent line is here by the time `send` returns.
    pub(in crate::runtime) type Inbox = Arc<Mutex<Vec<String>>>;

    /// A live session named `name` whose inbox accepts every message.
    pub(in crate::runtime) fn session(sessions: &Path, name: &str) -> Inbox {
        serve(sessions, name, "")
    }

    /// A live session named `name` whose inbox holds every message: it
    /// records each and answers it with a `peer_message_hold` line.
    pub(in crate::runtime) fn holding_session(sessions: &Path, name: &str) -> Inbox {
        serve(
            sessions,
            name,
            "{\"type\":\"system\",\"subtype\":\"peer_message_hold\",\"state\":\"held\",\"cause\":\"mode-mismatch\"}\n",
        )
    }

    /// A live session named `name` whose inbox records every message and
    /// keeps its connection open without a word.
    pub(in crate::runtime) fn silent_session(sessions: &Path, name: &str) -> Inbox {
        listen(sessions, name, None)
    }

    fn serve(sessions: &Path, name: &str, reply: &'static str) -> Inbox {
        listen(sessions, name, Some(reply))
    }

    fn listen(sessions: &Path, name: &str, reply: Option<&'static str>) -> Inbox {
        std::fs::create_dir_all(sessions).unwrap();
        let socket = sessions.join(format!("{name}.sock"));
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        register(
            sessions,
            1,
            serde_json::json!({
                "name": name, "messagingSocketPath": socket, "peerProtocol": 1, "startedAt": 1,
            }),
        );
        let lines = Inbox::default();
        let into = lines.clone();
        std::thread::spawn(move || {
            let mut kept_open = Vec::new();
            for stream in listener.incoming() {
                let stream = stream.unwrap();
                let mut line = String::new();
                std::io::BufReader::new(&stream)
                    .read_line(&mut line)
                    .unwrap();
                let frame: serde_json::Value = serde_json::from_str(&line).unwrap();
                let content = frame["message"]["content"].as_str().unwrap().to_owned();
                into.lock().unwrap().push(content);
                match reply {
                    Some(reply) => {
                        std::io::Write::write_all(&mut &stream, reply.as_bytes()).unwrap()
                    }
                    None => kept_open.push(stream),
                }
            }
        });
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::BufRead;
    use std::os::unix::net::UnixListener;

    fn register(sessions: &Path, pid: u32, name: &str, socket: &Path, started_at: i64) {
        fake::register(
            sessions,
            pid,
            serde_json::json!({
                "name": name,
                "messagingSocketPath": socket,
                "peerProtocol": 1,
                "startedAt": started_at,
            }),
        );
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
        fake::register(
            &sessions,
            40,
            serde_json::json!({"name": "orch-ada", "peerProtocol": 1}),
        );

        assert!(send(&sessions, "orch-ada", "hello").is_err());
    }

    #[test]
    fn another_peer_protocol_is_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        let sessions = tmp.path().join("sessions");
        let socket = tmp.path().join("p.sock");
        fake::register(
            &sessions,
            50,
            serde_json::json!({
                "name": "orch-ada", "messagingSocketPath": socket, "peerProtocol": 2
            }),
        );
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

    /// Answers the one connection with `reply` once its line has arrived.
    fn answer(socket: &Path, reply: &'static str) -> std::thread::JoinHandle<()> {
        let listener = UnixListener::bind(socket).unwrap();
        std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut line = String::new();
            std::io::BufReader::new(&stream)
                .read_line(&mut line)
                .unwrap();
            std::io::Write::write_all(&mut &stream, reply.as_bytes()).unwrap();
        })
    }

    #[test]
    fn a_held_message_is_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        let sessions = tmp.path().join("sessions");
        let socket = tmp.path().join("h.sock");
        register(&sessions, 80, "orch-ada", &socket, 1);
        let peer = answer(
            &socket,
            "{\"type\":\"system\",\"subtype\":\"peer_message_hold\",\"state\":\"held\",\"cause\":\"mode\"}\n",
        );

        let err = send(&sessions, "orch-ada", "hello").unwrap_err();

        peer.join().unwrap();
        assert!(format!("{err:#}").contains("held"), "{err:#}");
        assert!(err.downcast_ref::<Held>().is_some(), "{err:#}");
    }

    #[test]
    fn a_dropped_message_is_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        let sessions = tmp.path().join("sessions");
        let socket = tmp.path().join("d.sock");
        register(&sessions, 81, "orch-ada", &socket, 1);
        let peer = answer(
            &socket,
            "{\"type\":\"system\",\"subtype\":\"peer_message_hold\",\"state\":\"dropped\",\"outcome\":\"refused\"}\n",
        );

        let err = send(&sessions, "orch-ada", "hello").unwrap_err();

        peer.join().unwrap();
        assert!(format!("{err:#}").contains("refused"), "{err:#}");
        assert!(err.downcast_ref::<Held>().is_none(), "{err:#}");
    }

    #[test]
    fn a_connection_left_open_with_no_answer_is_an_error_that_may_still_arrive() {
        let tmp = tempfile::tempdir().unwrap();
        let sessions = tmp.path().join("sessions");
        let socket = tmp.path().join("s.sock");
        register(&sessions, 83, "orch-ada", &socket, 1);
        let listener = UnixListener::bind(&socket).unwrap();
        let (release, released) = std::sync::mpsc::channel::<()>();
        let peer = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut line = String::new();
            std::io::BufReader::new(&stream)
                .read_line(&mut line)
                .unwrap();
            released.recv().unwrap();
            drop(stream);
        });

        let err = send(&sessions, "orch-ada", "hello").unwrap_err();

        release.send(()).unwrap();
        peer.join().unwrap();
        assert!(err.downcast_ref::<NoAnswer>().is_some(), "{err:#}");
        assert!(err.downcast_ref::<Held>().is_none(), "{err:#}");
        assert!(may_still_arrive(&err), "{err:#}");
        assert!(format!("{err:#}").contains("no answer"), "{err:#}");
    }

    #[test]
    fn a_connection_closed_with_no_answer_is_delivered() {
        let tmp = tempfile::tempdir().unwrap();
        let sessions = tmp.path().join("sessions");
        let socket = tmp.path().join("c.sock");
        register(&sessions, 82, "orch-ada", &socket, 1);
        let peer = answer(&socket, "");

        send(&sessions, "orch-ada", "hello").unwrap();

        peer.join().unwrap();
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

    #[test]
    fn no_session_of_that_name_names_the_registry_entries_it_could_not_read() {
        let tmp = tempfile::tempdir().unwrap();
        let sessions = tmp.path().join("sessions");
        register(&sessions, 30, "someone-else", &tmp.path().join("x.sock"), 1);
        std::fs::write(sessions.join("71.json"), "not json").unwrap();

        let err = send(&sessions, "orch-ada", "hello").unwrap_err();

        assert!(format!("{err:#}").contains("71.json"), "{err:#}");
    }
}
