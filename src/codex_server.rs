//! The Codex server behind one agent's session: the board adds a message to
//! the session's queue and starts the queue, over JSON-RPC on the session's
//! own socket (`mcp-task-tools.allium:
//! MessageReachesACodexSessionThroughItsQueue`,
//! `WaitingMessageSurvivesAnInterrupt`).

use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use tungstenite::{Message, WebSocket};

use crate::models::DispatchSessionId;

/// How long one exchange with the server may take before it counts as failed.
const TIMEOUT: Duration = Duration::from_secs(10);

/// Codex keeps at most this many messages in one session's queue, and lists
/// at most this many at once.
const QUEUE_PAGE: usize = 100;

/// The session whose queue takes a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodexSession {
    pub(crate) socket: PathBuf,
    pub(crate) thread: String,
}

impl CodexSession {
    pub(crate) fn new(home: &Path, id: DispatchSessionId, thread: String) -> Self {
        Self {
            socket: socket(home, id),
            thread,
        }
    }
}

/// The two approval reads that can precede a ready Codex session.
#[derive(Debug, thiserror::Error)]
pub(crate) enum ApprovalStartupError {
    #[error("missing harness for session {0}")]
    MissingHarness(DispatchSessionId),
    #[error("unavailable Codex thread status: \"notLoaded\"")]
    ThreadNotLoaded,
}

/// Only a request routed to a person sets this flag. PermissionRequest
/// itself runs before routing, including for automatic reviews.
pub(crate) fn waiting_on_approval(session: &CodexSession) -> Result<bool> {
    let mut server = Server::connect(&session.socket)?;
    let status = server.thread_status(session)?;
    match status["type"].as_str() {
        Some("notLoaded") => Err(ApprovalStartupError::ThreadNotLoaded.into()),
        Some("idle") => Ok(false),
        Some("active") => {
            let flags = status["activeFlags"]
                .as_array()
                .context("missing Codex activeFlags")?;
            anyhow::ensure!(
                flags.iter().all(Value::is_string),
                "invalid Codex activeFlags"
            );
            Ok(flags.iter().any(|flag| flag == "waitingOnApproval"))
        }
        _ => bail!("unavailable Codex thread status: {}", status["type"]),
    }
}

/// What became of a message the server accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Sent {
    /// A turn started with it.
    Delivered,
    /// The session is busy: the message starts a turn after the current one.
    Waiting(String),
}

/// The board handed the message over, but could not learn what became of it, so
/// it may still arrive.
#[derive(Debug)]
pub(crate) struct OutcomeUnknown;

impl std::fmt::Display for OutcomeUnknown {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Codex did not say what became of the message; it may still arrive")
    }
}

impl std::error::Error for OutcomeUnknown {}

/// Where `codex-session` has the session's server listen, under the launching
/// user's home.
pub(crate) fn socket(home: &Path, id: DispatchSessionId) -> PathBuf {
    home.join(".local/state/dispatch/codex")
        .join(format!("{id}.sock"))
}

/// Check the exact socket the window will use. A successful server start
/// alone does not tell us whether Codex honoured the plugin flag.
pub fn check_codex_skills(socket: &Path, home: &Path) -> Result<()> {
    crate::setup::codex_skills::preflight(home, None)?;
    let root = crate::setup::codex_skills::dir(home)
        .join("skills")
        .canonicalize()?;
    let cwd = std::env::current_dir()?;
    let mut server = Server::connect(socket).context("could not connect to check Codex skills")?;
    let listed = server
        .call("skills/list", json!({"cwds":[cwd],"forceReload":true}))
        .context("could not list Codex skills")?;
    let data = listed["data"]
        .as_array()
        .context("missing Codex skills/list data")?;
    let [entry] = data.as_slice() else {
        bail!(
            "expected a single Codex skills/list result for {}",
            cwd.display()
        )
    };
    anyhow::ensure!(
        entry["cwd"].as_str() == cwd.to_str(),
        "Codex listed skills for the wrong working directory: {}",
        entry["cwd"]
    );
    let rows = entry["skills"]
        .as_array()
        .context("Codex did not return a skills list")?;
    validate_skills(&root, rows).context(
        "Codex could not load the Dispatch plugin. Check the Codex version and plugin settings",
    )
}

fn validate_skills(root: &Path, rows: &[Value]) -> Result<()> {
    let mut expected = std::collections::BTreeMap::new();
    for dir in crate::setup::built_in_skills_dir()
        .context("missing embedded Dispatch skills")?
        .dirs()
    {
        let name = dir
            .path()
            .file_name()
            .and_then(|n| n.to_str())
            .context("invalid embedded skill name")?;
        expected.insert(format!("dispatch:{name}"), root.join(name).join("SKILL.md"));
    }
    for row in rows {
        let name = row["name"]
            .as_str()
            .context("Codex returned a skill without a name")?;
        if !name.starts_with("dispatch:") {
            continue;
        }
        let path = expected
            .remove(name)
            .with_context(|| format!("unexpected or duplicate Codex skill {name}"))?;
        anyhow::ensure!(row["enabled"] == true, "disabled Codex skill {name}");
        anyhow::ensure!(
            row["path"].as_str().map(Path::new) == Some(path.as_path()),
            "wrong location for {name}: {} (expected {})",
            row["path"],
            path.display()
        );
    }
    if !expected.is_empty() {
        bail!(
            "missing Codex skills: {}",
            expected.into_keys().collect::<Vec<_>>().join(", ")
        );
    }
    Ok(())
}

/// Open a session for a fresh window to join, and return its id
/// (`dispatch.allium: CodexApprovalLevel`).
pub fn open_codex_session(socket: &Path) -> Result<String> {
    let cwd = std::env::current_dir()?;
    let mut server = Server::connect(socket)?;
    let started = server.call(
        "thread/start",
        json!({"cwd": cwd, "historyMode": "paginated", "threadSource": "user"}),
    )?;
    let profile = &started["activePermissionProfile"]["id"];
    anyhow::ensure!(
        profile == crate::dispatch::CODEX_PERMISSION_PROFILE,
        "Codex did not apply the dispatch permission profile to the session (active: {profile})"
    );
    let thread = started["thread"]["id"]
        .as_str()
        .context("Codex named no new session")?;
    // Codex 0.177.4 writes a new session to disk, where a window can join it,
    // only once it holds an item. A thread name would do too, but shows in the
    // window's status line.
    server.call(
        "thread/inject_items",
        json!({"threadId": thread, "items": [{
            "type": "message",
            "role": "developer",
            "content": [{"type": "input_text", "text": "Dispatch opened this session."}],
        }]}),
    )?;
    Ok(thread.to_owned())
}

/// Add `text` to the session's queue and start the queue. The queue decides
/// the answer: a message that has left it started a turn.
pub(crate) fn send(session: &CodexSession, text: &str) -> Result<Sent> {
    let mut server = Server::connect(&session.socket)?;
    let params = json!({
        "threadId": session.thread,
        "clientUserMessageId": uuid::Uuid::now_v7().to_string(),
        "input": [{"type": "text", "text": text}],
    });
    let added = match server.call("thread/queue/add", params) {
        Err(e) if e.downcast_ref::<Refused>().is_none() => return Err(e.context(OutcomeUnknown)),
        added => added?,
    };
    Ok(outcome(&mut server, session, &added).context(OutcomeUnknown)??)
}

/// The inner error is Codex's reason for not starting a turn, once the
/// message is out of the queue again.
fn outcome(
    server: &mut Server,
    session: &CodexSession,
    added: &Value,
) -> Result<Result<Sent, Refused>> {
    let id = added["queuedSubmission"]["id"]
        .as_str()
        .context("Codex named no queued message")?;
    let started = server.start(session)?;
    if !server.contains(session, id)? {
        return Ok(Ok(Sent::Delivered));
    }
    let Err(why) = started else {
        return Ok(Ok(Sent::Waiting(id.to_owned())));
    };
    if server.is_active(session)? {
        return Ok(Ok(Sent::Waiting(id.to_owned())));
    }
    let deleted = server.call(
        "thread/queue/delete",
        json!({"threadId": session.thread, "queuedSubmissionId": id}),
    )?;
    match deleted["deleted"].as_bool() {
        Some(true) => Ok(Err(why)),
        Some(false) => Ok(Ok(Sent::Delivered)),
        None => bail!("Codex did not say whether it deleted the message"),
    }
}

/// A read-only snapshot for an agent about to close. Retry a broken
/// connection once, without starting or changing the queue.
pub(crate) fn queued_text(session: &CodexSession) -> Result<Vec<String>> {
    let read = || Server::connect(&session.socket)?.queue(session);
    let mut lines = Vec::new();
    for submission in read().or_else(|_| read())? {
        let input = submission["input"]
            .as_array()
            .context("missing queued input")?;
        // Every Dispatch send consists of exactly one text input.
        let [part] = input.as_slice() else { continue };
        if part["type"].as_str().context("missing queued input type")? == "text" {
            lines.push(
                part["text"]
                    .as_str()
                    .context("missing queued text")?
                    .to_owned(),
            );
        }
    }
    Ok(lines)
}

/// One queue listing for all the inputs just read from the rollout.
pub(crate) struct QueueCheck<'a> {
    server: Server,
    session: &'a CodexSession,
    ids: Vec<String>,
}

impl<'a> QueueCheck<'a> {
    pub(crate) fn read(session: &'a CodexSession) -> Result<Self> {
        let mut server = Server::connect(&session.socket)?;
        let ids = server
            .queue(session)?
            .into_iter()
            .map(|item| {
                item["id"]
                    .as_str()
                    .map(str::to_owned)
                    .context("missing queued submission id")
            })
            .collect::<Result<_>>()?;
        Ok(Self {
            server,
            session,
            ids,
        })
    }

    pub(crate) fn contains(&self, id: &str) -> bool {
        self.ids.iter().any(|item| item == id)
    }

    /// Only restart a paused queue while it still contains this submission.
    pub(crate) fn absent_and_idle(mut self, id: &str, interrupted: bool) -> Result<bool> {
        if !self.contains(id) {
            return Ok(!self.server.is_active(self.session)?);
        }
        if !interrupted {
            return Ok(false);
        }
        let Err(why) = self.server.start(self.session)? else {
            return Ok(false);
        };
        if self.server.is_active(self.session)? {
            return Ok(false);
        }
        if self.server.contains(self.session, id)? {
            return Err(why.into());
        }
        Ok(true)
    }
}

/// An error the server answered a request with.
#[derive(Debug)]
struct Refused {
    method: &'static str,
    message: String,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Codex refused {}: {}", self.method, self.message)
    }
}

impl std::error::Error for Refused {}

struct Server {
    ws: WebSocket<UnixStream>,
    deadline: Instant,
    last_id: u64,
}

impl Server {
    fn connect(socket: &Path) -> Result<Self> {
        let path = socket.display();
        let stream = UnixStream::connect(socket).with_context(|| {
            format!(
                "the session's Codex server does not answer on {path}. A session from before \
dispatch gave each one a server has none, until the operator closes its window and resumes it"
            )
        })?;
        stream.set_read_timeout(Some(TIMEOUT))?;
        stream.set_write_timeout(Some(TIMEOUT))?;
        let (ws, _) = tungstenite::client("ws://localhost/", stream)
            .map_err(|e| anyhow::anyhow!("the Codex server on {path} did not shake hands: {e}"))?;
        let mut server = Self {
            ws,
            deadline: Instant::now() + TIMEOUT,
            last_id: 0,
        };
        server.call(
            "initialize",
            json!({
                "clientInfo": {"name": "dispatch", "version": env!("CARGO_PKG_VERSION")},
                "capabilities": {"experimentalApi": true},
            }),
        )?;
        server.write(&json!({"method": "initialized"}))?;
        Ok(server)
    }

    /// The inner error is Codex's reason for not starting a turn.
    fn start(&mut self, session: &CodexSession) -> Result<Result<(), Refused>> {
        match self.call("thread/queue/start", json!({"threadId": session.thread})) {
            Ok(_) => Ok(Ok(())),
            Err(e) => e.downcast::<Refused>().map(Err),
        }
    }

    fn queue(&mut self, session: &CodexSession) -> Result<Vec<Value>> {
        let mut listed = self.call(
            "thread/queue/list",
            json!({"threadId": session.thread, "limit": QUEUE_PAGE}),
        )?;
        match listed["data"].take() {
            Value::Array(items) => Ok(items),
            _ => bail!("Codex listed no queue"),
        }
    }

    fn contains(&mut self, session: &CodexSession, id: &str) -> Result<bool> {
        Ok(self.queue(session)?.iter().any(|item| item["id"] == id))
    }

    fn thread_status(&mut self, session: &CodexSession) -> Result<Value> {
        let read = self.call("thread/read", json!({"threadId": session.thread}))?;
        Ok(read["thread"]["status"].clone())
    }

    fn is_active(&mut self, session: &CodexSession) -> Result<bool> {
        let thread = self.thread_status(session)?;
        let status = thread["type"]
            .as_str()
            .context("Codex gave no thread status")?;
        Ok(status == "active")
    }

    fn call(&mut self, method: &'static str, params: Value) -> Result<Value> {
        self.last_id += 1;
        let id = self.last_id;
        self.write(&json!({"id": id, "method": method, "params": params}))?;
        loop {
            if Instant::now() >= self.deadline {
                bail!("no answer to {method} within {}s", TIMEOUT.as_secs());
            }
            let Message::Text(text) = self
                .ws
                .read()
                .with_context(|| format!("no answer to {method}"))?
            else {
                continue;
            };
            let mut answer: Value = serde_json::from_str(&text)
                .with_context(|| format!("unreadable answer to {method}"))?;
            // The server also sends notifications and requests of its own.
            if answer["id"] != id || answer.get("method").is_some() {
                continue;
            }
            if let Some(error) = answer.get("error") {
                return Err(Refused {
                    method,
                    message: error["message"].as_str().unwrap_or("no reason").to_owned(),
                }
                .into());
            }
            return Ok(answer["result"].take());
        }
    }

    fn write(&mut self, frame: &Value) -> Result<()> {
        self.ws
            .send(Message::text(frame.to_string()))
            .context("cannot write to the Codex server")
    }
}

/// A Codex server as its socket shows it, for the tests of this module,
/// `message_send` and the orchestrator host.
#[cfg(test)]
pub(crate) mod fake {
    use super::*;
    use std::os::unix::net::UnixListener;
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Copy, PartialEq, Eq)]
    pub(crate) enum Turn {
        Idle,
        /// Idle after an interrupt: only an explicit start runs the queue.
        Interrupted,
        Running,
    }

    pub(crate) struct State {
        pub(crate) turn: Turn,
        pub(crate) status: Option<Value>,
        pub(crate) queue: Vec<(String, String)>,
        /// The messages that started a turn, oldest first.
        pub(crate) started: Vec<String>,
        /// The threads messages were added to.
        pub(crate) threads: Vec<String>,
        pub(crate) refuse_start: Option<&'static str>,
        /// Close the connection instead of answering this method.
        pub(crate) hang_up_on: Option<&'static str>,
        /// The permission profile a new thread reports.
        pub(crate) profile: Option<&'static str>,
        /// New threads Codex has written to disk, so a window can join them.
        pub(crate) saved: Vec<String>,
        next_id: usize,
    }

    impl State {
        pub(crate) fn start_oldest(&mut self) {
            let (_, text) = self.queue.remove(0);
            self.started.push(text);
            self.turn = Turn::Running;
        }

        fn add(&mut self, text: &str) -> String {
            self.next_id += 1;
            let id = format!("q{}", self.next_id);
            self.queue.push((id.clone(), text.to_owned()));
            id
        }

        fn answer(&mut self, method: &str, params: &Value) -> Result<Value, String> {
            Ok(match method {
                "initialize" => json!({}),
                "thread/start" => json!({
                    "thread": {"id": "new"},
                    "activePermissionProfile": self.profile.map(|id| json!({"id": id})),
                }),
                "thread/inject_items" => {
                    let thread = params["threadId"].as_str().unwrap();
                    self.saved.push(thread.to_owned());
                    json!({})
                }
                "thread/queue/add" => {
                    let thread = params["threadId"].as_str().unwrap();
                    self.threads.push(thread.to_owned());
                    let id = self.add(params["input"][0]["text"].as_str().unwrap());
                    if self.turn == Turn::Idle && self.refuse_start.is_none() {
                        self.start_oldest();
                    }
                    json!({"queuedSubmission": {"id": id}})
                }
                "thread/queue/start" => {
                    if self.queue.is_empty() {
                        return Err("queue is empty".into());
                    }
                    if self.turn == Turn::Running {
                        return Err("thread already has an active or pending turn".into());
                    }
                    if let Some(why) = self.refuse_start {
                        return Err(why.into());
                    }
                    self.start_oldest();
                    json!({"turn": {"id": "t"}})
                }
                "thread/queue/list" => {
                    let data: Vec<_> = self
                        .queue
                        .iter()
                        .map(|(id, text)| {
                            json!({
                                "id": id, "input": [{"type": "text", "text": text}]
                            })
                        })
                        .collect();
                    json!({"data": data, "nextCursor": null})
                }
                "thread/queue/delete" => {
                    let before = self.queue.len();
                    self.queue
                        .retain(|(id, _)| params["queuedSubmissionId"] != *id);
                    json!({"deleted": self.queue.len() < before})
                }
                "thread/read" => {
                    if let Some(status) = &self.status {
                        return Ok(json!({"thread": {"status": status}}));
                    }
                    let status = if self.turn == Turn::Running {
                        "active"
                    } else {
                        "idle"
                    };
                    json!({"thread": {"status": {"type": status}}})
                }
                other => return Err(format!("unknown method {other}")),
            })
        }
    }

    pub(crate) type Shared = Arc<Mutex<State>>;

    /// A server on `socket` for a session in state `turn`, whose queue
    /// already holds `queued`.
    pub(crate) fn serve(socket: &Path, turn: Turn, queued: &[&str]) -> Shared {
        std::fs::create_dir_all(socket.parent().unwrap()).unwrap();
        let listener = UnixListener::bind(socket).unwrap();
        let mut state = State {
            turn,
            status: None,
            queue: Vec::new(),
            started: Vec::new(),
            threads: Vec::new(),
            refuse_start: None,
            hang_up_on: None,
            profile: None,
            saved: Vec::new(),
            next_id: 0,
        };
        for text in queued {
            state.add(text);
        }
        let shared = Arc::new(Mutex::new(state));
        let served = shared.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                answer_all(stream.unwrap(), &served);
            }
        });
        shared
    }

    fn answer_all(stream: UnixStream, state: &Shared) {
        let mut ws = tungstenite::accept(stream).unwrap();
        while let Ok(message) = ws.read() {
            let Message::Text(text) = message else {
                continue;
            };
            let call: Value = serde_json::from_str(&text).unwrap();
            let Some(id) = call.get("id") else { continue };
            let method = call["method"].as_str().unwrap();
            let mut state = state.lock().unwrap();
            if state.hang_up_on == Some(method) {
                return;
            }
            let answer = match state.answer(method, &call["params"]) {
                Ok(result) => json!({"id": id, "result": result}),
                Err(message) => json!({"id": id, "error": {"code": -32600, "message": message}}),
            };
            let noise = json!({"method": "thread/queue/changed", "params": {}});
            ws.send(Message::text(noise.to_string())).unwrap();
            ws.send(Message::text(answer.to_string())).unwrap();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::{serve, Turn};
    use super::*;

    fn session(dir: &tempfile::TempDir) -> CodexSession {
        CodexSession {
            socket: dir.path().join("s.sock"),
            thread: "thread".into(),
        }
    }

    // obligation: rule-success.MessageReachesACodexSessionThroughItsQueue
    #[test]
    fn an_idle_session_takes_the_message_also_after_an_interrupt() {
        for turn in [Turn::Idle, Turn::Interrupted] {
            let dir = tempfile::tempdir().unwrap();
            let session = session(&dir);
            let server = serve(&session.socket, turn, &[]);
            assert_eq!(send(&session, "ping").unwrap(), Sent::Delivered);
            assert_eq!(server.lock().unwrap().started, ["ping"]);
        }
    }

    #[test]
    fn a_busy_session_keeps_the_message_waiting() {
        let dir = tempfile::tempdir().unwrap();
        let session = session(&dir);
        let server = serve(&session.socket, Turn::Running, &[]);
        assert_eq!(send(&session, "ping").unwrap(), Sent::Waiting("q1".into()));
        assert_eq!(server.lock().unwrap().queue.len(), 1);
    }

    #[test]
    fn an_older_waiting_message_starts_first() {
        let dir = tempfile::tempdir().unwrap();
        let session = session(&dir);
        let server = serve(&session.socket, Turn::Interrupted, &["older"]);
        assert_eq!(send(&session, "ping").unwrap(), Sent::Waiting("q2".into()));
        assert_eq!(server.lock().unwrap().started, ["older"]);
    }

    // obligation: rule-failure.MessageReachesACodexSessionThroughItsQueue
    #[test]
    fn a_refused_start_takes_the_message_back_and_carries_codexs_reason() {
        let dir = tempfile::tempdir().unwrap();
        let session = session(&dir);
        let server = serve(&session.socket, Turn::Interrupted, &[]);
        server.lock().unwrap().refuse_start = Some("no such provider");
        let why = send(&session, "ping").unwrap_err();
        assert!(format!("{why:#}").contains("no such provider"), "{why:#}");
        assert!(why.downcast_ref::<OutcomeUnknown>().is_none());
        assert!(server.lock().unwrap().queue.is_empty());
    }

    #[test]
    fn a_connection_lost_from_the_add_on_leaves_the_outcome_unknown() {
        for method in ["thread/queue/add", "thread/queue/start"] {
            let dir = tempfile::tempdir().unwrap();
            let session = session(&dir);
            let server = serve(&session.socket, Turn::Running, &[]);
            server.lock().unwrap().hang_up_on = Some(method);
            let why = send(&session, "ping").unwrap_err();
            assert!(why.downcast_ref::<OutcomeUnknown>().is_some(), "{why:#}");
        }
    }

    #[test]
    fn a_session_with_no_server_says_how_to_give_it_one() {
        let dir = tempfile::tempdir().unwrap();
        let why = send(&session(&dir), "ping").unwrap_err();
        assert!(
            format!("{why:#}").contains("closes its window and resumes it"),
            "{why:#}"
        );
    }

    // obligation: rule-success.WaitingMessageSurvivesAnInterrupt
    #[test]
    fn starting_the_queue_runs_the_oldest_message_and_needs_no_work_when_busy_or_empty() {
        let dir = tempfile::tempdir().unwrap();
        let session = session(&dir);
        let server = serve(&session.socket, Turn::Interrupted, &["a", "b"]);
        let check = |id| QueueCheck::read(&session)?.absent_and_idle(id, true);
        assert!(!check("q2").unwrap());
        assert_eq!(server.lock().unwrap().started, ["a"]);
        assert!(!check("q2").unwrap(), "busy");
        {
            let mut state = server.lock().unwrap();
            state.turn = Turn::Interrupted;
            state.queue.clear();
        }
        assert!(check("q2").unwrap(), "empty");
        let mut state = server.lock().unwrap();
        assert_eq!(state.started, ["a"]);
        state.queue.push(("z".into(), "z".into()));
        state.refuse_start = Some("broken");
        drop(state);
        assert!(check("z").is_err());
    }

    // obligation: CodexAgentLaunch.CodexApprovalLevel
    #[test]
    fn a_new_session_opens_only_under_the_dispatch_permission_profile() {
        for (profile, opens) in [
            (Some("dispatch"), true),
            (Some(":workspace"), false),
            (None, false),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let socket = dir.path().join("s.sock");
            let state = fake::serve(&socket, fake::Turn::Idle, &[]);
            state.lock().unwrap().profile = profile;
            let opened = open_codex_session(&socket);
            if opens {
                assert_eq!(opened.unwrap(), "new");
                assert_eq!(state.lock().unwrap().saved, ["new"]);
            } else {
                let why = opened.unwrap_err().to_string();
                assert!(why.contains("permission profile"), "{why}");
            }
        }
    }
}

#[cfg(test)]
mod skill_tests {
    use super::*;

    // obligation: CodexAgentLaunch.CodexSessionSkills
    #[test]
    fn codex_skills_must_match_by_name_path_and_enabled_state() {
        let root = Path::new("/cache/local/skills");
        let mut skills: Vec<_> = crate::setup::built_in_skills_dir()
            .unwrap()
            .dirs()
            .map(|dir| {
                let name = dir.path().file_name().unwrap().to_str().unwrap();
                json!({
                    "name": format!("dispatch:{name}"),
                    "enabled": true,
                    "path": root.join(name).join("SKILL.md")
                })
            })
            .collect();
        skills.push(json!({"name":"grill","enabled":true,"path":"/personal/grill/SKILL.md"}));
        let check = |rows: &[Value]| validate_skills(root, rows);
        check(&skills).unwrap();
        let name = skills[0]["name"].as_str().unwrap();
        assert!(check(&skills[1..]).unwrap_err().to_string().contains(name));
        for (field, value) in [
            ("path", json!("/other")),
            ("enabled", json!(false)),
            ("name", json!("dispatch:extra")),
        ] {
            let mut rows = skills.clone();
            rows[0][field] = value;
            let err = check(&rows).unwrap_err().to_string();
            assert!(err.contains(rows[0]["name"].as_str().unwrap()), "{err}");
        }
        skills.push(skills[0].clone());
        assert!(check(&skills).is_err());
    }
}
