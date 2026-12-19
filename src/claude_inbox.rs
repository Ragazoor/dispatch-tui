//! Claude Code's inbox for one session: the board sends a line to the session
//! bound to the Dispatch session UUID, never through its window's keys. The orchestrator
//! wake (`agent-health.allium: WakeGoesToTheInbox`) and `message_send`
//! (`mcp-task-tools.allium: MessageReachesAClaudeSessionThroughItsInbox`)
//! both send through it.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};

use crate::models::{PaneId, TmuxWindow};
use crate::process::ProcessRunner;

type TaskWindow<'a> = (&'a TmuxWindow, &'a dyn ProcessRunner);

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
    session_id: Option<String>,
    parked_job_id: Option<String>,
    // Unknown location formats must not hide a matching conversation.
    #[serde(default)]
    tmux: serde_json::Value,
    messaging_socket_path: Option<PathBuf>,
    peer_protocol: Option<u64>,
}

pub(crate) fn send_bound(
    sessions: &Path,
    name: &str,
    conversation: &str,
    text: &str,
    task: Option<TaskWindow<'_>>,
) -> Result<()> {
    deliver(
        registered_session(sessions, name, conversation, task)?,
        name,
        text,
    )
}

fn deliver(session: Registered, name: &str, text: &str) -> Result<()> {
    // A parked session can still accept a line and close silently without
    // waking the window. Its background copy is a different conversation.
    if let Some(job) = session.parked_job_id {
        bail!(
            "Claude session {name} is parked for background job {job}. Retry once the operator \
             brings the original conversation back to the foreground. If that window shows \
             Claude's agent view after a switch, press Esc there to undo it."
        );
    }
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
pub(crate) struct Held {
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
pub(crate) struct NoAnswer;

impl std::fmt::Display for NoAnswer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "no answer within {}s", ANSWER_WAIT.as_secs())
    }
}

impl std::error::Error for NoAnswer {}

/// Whether a failed send's message may still reach the session: it was held,
/// or the session gave no answer.
pub(crate) fn may_still_arrive(e: &anyhow::Error) -> bool {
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

/// SessionStart binds a conversation, independent of its display name.
fn registered_session(
    sessions: &Path,
    name: &str,
    conversation: &str,
    task: Option<TaskWindow<'_>>,
) -> Result<Registered> {
    let entries = std::fs::read_dir(sessions)
        .with_context(|| format!("cannot read the session registry {}", sessions.display()))?;
    let mut unreadable = Vec::new();
    let mut matched = Vec::new();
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
        if registered.session_id.as_deref() == Some(conversation) {
            matched.push((path, registered));
        }
    }
    if matched.len() > 1 {
        let Some((window, runner)) = task else {
            bail!("ambiguous Claude session binding {conversation}");
        };
        return in_task_window(matched, conversation, window, runner);
    }
    match matched.pop() {
        Some((_, session)) => Ok(session),
        None if unreadable.is_empty() => bail!(
            "unknown Claude session binding {conversation} for {name} in {}",
            sessions.display()
        ),
        None => bail!(
            "unknown Claude session binding {conversation} for {name} in {}; could not read {}",
            sessions.display(),
            unreadable.join(", ")
        ),
    }
}

fn in_task_window(
    matches: Vec<(PathBuf, Registered)>,
    conversation: &str,
    window: &TmuxWindow,
    runner: &dyn ProcessRunner,
) -> Result<Registered> {
    let listing = crate::tmux::pane_windows(runner);
    let mut candidate = None;
    let mut count = 0;
    let mut details = Vec::new();
    for (path, session) in matches {
        let pid = path.file_stem().unwrap_or_default().to_string_lossy();
        // Claude records session:@window.%pane. Only the pane id follows
        // the process through join-pane, break-pane and swap-pane.
        let location = session.tmux.as_str().unwrap_or("unknown");
        let pane = location
            .rsplit_once('.')
            .and_then(|(_, id)| PaneId::parse(id));
        let current = match (&listing, pane) {
            (Ok(windows), Some(pane)) => windows.get_key_value(&pane),
            _ => None,
        };
        if let Some((pane, (id, name))) = current {
            details.push(format!("pid {pid} in {name} ({id}.{pane})"));
            if name == window.as_str() {
                candidate = Some(session);
                count += 1;
            }
        } else {
            details.push(format!("pid {pid} window unknown (registered {location})"));
        }
    }
    let why = match listing {
        Err(e) => format!("tmux lookup failed: {e:#}"),
        Ok(windows) => {
            let ids: std::collections::HashSet<_> = windows
                .values()
                .filter(|(_, name)| name == window.as_str())
                .map(|(id, _)| id)
                .collect();
            if let (1, 1, Some(session)) = (ids.len(), count, candidate) {
                return Ok(session);
            }
            format!(
                "{} windows named {window}, {count} matching processes",
                ids.len()
            )
        }
    };
    bail!(
        "ambiguous Claude session binding {conversation} for window {window} ({why}): {}",
        details.join(", ")
    )
}

/// A Claude Code session as its registry entry and inbox show it, for the
/// tests of this module and of the orchestrator host.
#[cfg(test)]
pub(crate) mod fake {
    use std::io::BufRead;
    use std::path::Path;
    use std::sync::{Arc, Mutex};

    /// Write `entry` as session `pid`'s registry entry.
    pub(crate) fn bind(home: &Path, id: crate::models::DispatchSessionId, conversation: &str) {
        let dir = home.join(".local/state/dispatch/bindings");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(id.to_string()), conversation).unwrap();
    }

    pub(crate) fn register(sessions: &Path, pid: u32, entry: serde_json::Value) {
        std::fs::create_dir_all(sessions).unwrap();
        std::fs::write(sessions.join(format!("{pid}.json")), entry.to_string()).unwrap();
    }

    /// The message contents an inbox received. It records each before it
    /// closes the connection, and `send` returns only once the connection is
    /// closed, so a sent line is here by the time `send` returns.
    pub(crate) type Inbox = Arc<Mutex<Vec<String>>>;

    /// A live session named `name` whose inbox accepts every message.
    pub(crate) fn session(sessions: &Path, name: &str) -> Inbox {
        serve(sessions, name, Some(""))
    }

    /// Change the live session's registry entry without closing its socket.
    pub(crate) fn set_parked_job(sessions: &Path, job: Option<&str>) {
        let mut entry: serde_json::Value =
            serde_json::from_slice(&std::fs::read(sessions.join("1.json")).unwrap()).unwrap();
        entry["parkedJobId"] = serde_json::json!(job);
        register(sessions, 1, entry);
    }

    /// A live session named `name` whose inbox holds every message: it
    /// records each and answers it with a `peer_message_hold` line.
    pub(crate) fn holding_session(sessions: &Path, name: &str) -> Inbox {
        serve(
            sessions,
            name,
            Some("{\"type\":\"system\",\"subtype\":\"peer_message_hold\",\"state\":\"held\",\"cause\":\"mode-mismatch\"}\n"),
        )
    }

    /// A live session named `name` whose inbox records every message and
    /// keeps its connection open without a word.
    pub(crate) fn silent_session(sessions: &Path, name: &str) -> Inbox {
        serve(sessions, name, None)
    }

    fn serve(sessions: &Path, name: &str, reply: Option<&'static str>) -> Inbox {
        std::fs::create_dir_all(sessions).unwrap();
        let socket = sessions.join(format!("{name}.sock"));
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        register(
            sessions,
            1,
            serde_json::json!({
                "name": name, "sessionId": name, "messagingSocketPath": socket, "peerProtocol": 1, "startedAt": 1,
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
                "name": name, "sessionId": name,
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

        send_bound(
            &sessions,
            "orch-ada",
            "orch-ada",
            "[dispatch] Epic #1: wake up.",
            None,
        )
        .unwrap();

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
    fn duplicate_conversation_bindings_are_rejected() {
        let tmp = tempfile::tempdir().unwrap();
        let sessions = tmp.path().join("sessions");
        let old = tmp.path().join("old.sock");
        let new = tmp.path().join("new.sock");
        register(&sessions, 20, "orch-ada", &old, 100);
        register(&sessions, 21, "orch-ada", &new, 200);
        let err = send_bound(&sessions, "orch-ada", "orch-ada", "hello", None).unwrap_err();
        assert!(err.to_string().contains("ambiguous"));
    }

    #[test]
    fn no_session_of_that_name_is_an_error_that_names_it() {
        let tmp = tempfile::tempdir().unwrap();
        let sessions = tmp.path().join("sessions");
        register(&sessions, 30, "someone-else", &tmp.path().join("x.sock"), 1);

        let err = send_bound(&sessions, "orch-ada", "orch-ada", "hello", None).unwrap_err();

        assert!(format!("{err:#}").contains("orch-ada"), "{err:#}");
    }

    #[test]
    fn a_session_with_no_inbox_socket_is_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        let sessions = tmp.path().join("sessions");
        fake::register(
            &sessions,
            40,
            serde_json::json!({"name": "orch-ada", "sessionId":"orch-ada", "peerProtocol": 1}),
        );

        assert!(send_bound(&sessions, "orch-ada", "orch-ada", "hello", None).is_err());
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
                "name": "orch-ada", "sessionId":"orch-ada", "messagingSocketPath": socket, "peerProtocol": 2
            }),
        );
        let _listener = UnixListener::bind(&socket).unwrap();

        let err = send_bound(&sessions, "orch-ada", "orch-ada", "hello", None).unwrap_err();

        assert!(format!("{err:#}").contains("protocol"), "{err:#}");
    }

    #[test]
    fn a_socket_nobody_listens_on_is_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        let sessions = tmp.path().join("sessions");
        register(&sessions, 60, "orch-ada", &tmp.path().join("gone.sock"), 1);

        assert!(send_bound(&sessions, "orch-ada", "orch-ada", "hello", None).is_err());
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

        let err = send_bound(&sessions, "orch-ada", "orch-ada", "hello", None).unwrap_err();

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

        let err = send_bound(&sessions, "orch-ada", "orch-ada", "hello", None).unwrap_err();

        peer.join().unwrap();
        assert!(format!("{err:#}").contains("refused"), "{err:#}");
        assert!(err.downcast_ref::<Held>().is_none(), "{err:#}");
    }

    #[test]
    fn a_connection_left_open_with_no_answer_is_an_error_that_may_still_arrive() {
        let tmp = tempfile::tempdir().unwrap();
        let sessions = tmp.path().join("sessions");
        let _inbox = fake::silent_session(&sessions, "orch-ada");

        let err = send_bound(&sessions, "orch-ada", "orch-ada", "hello", None).unwrap_err();

        assert!(err.downcast_ref::<NoAnswer>().is_some(), "{err:#}");
        assert!(may_still_arrive(&err), "{err:#}");
    }

    #[test]
    fn a_connection_closed_with_no_answer_is_delivered() {
        let tmp = tempfile::tempdir().unwrap();
        let sessions = tmp.path().join("sessions");
        let socket = tmp.path().join("c.sock");
        register(&sessions, 82, "orch-ada", &socket, 1);
        let peer = answer(&socket, "");

        send_bound(&sessions, "orch-ada", "orch-ada", "hello", None).unwrap();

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

        send_bound(&sessions, "orch-ada", "orch-ada", "hello", None).unwrap();

        assert!(heard.join().unwrap().contains("hello"));
    }

    #[test]
    fn no_session_of_that_name_names_the_registry_entries_it_could_not_read() {
        let tmp = tempfile::tempdir().unwrap();
        let sessions = tmp.path().join("sessions");
        register(&sessions, 30, "someone-else", &tmp.path().join("x.sock"), 1);
        std::fs::write(sessions.join("71.json"), "not json").unwrap();

        let err = send_bound(&sessions, "orch-ada", "orch-ada", "hello", None).unwrap_err();

        assert!(format!("{err:#}").contains("71.json"), "{err:#}");
    }
}

#[test]
fn same_name_replacement_cannot_take_bound_inbox_message() {
    let registry = tempfile::tempdir().unwrap();
    for (id, started) in [("original", 1), ("replacement", 2)] {
        let row = serde_json::json!({"sessionId":id,"startedAt":started,"name":"sam"});
        std::fs::write(registry.path().join(format!("{id}.json")), row.to_string()).unwrap();
    }
    assert_eq!(
        registered_session(registry.path(), "sam", "original", None)
            .unwrap()
            .session_id
            .as_deref(),
        Some("original")
    );
    assert!(registered_session(registry.path(), "sam", "missing", None).is_err());
}
