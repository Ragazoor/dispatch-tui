//! A throwaway, standalone SpacetimeDB server for integration tests, shared
//! by the tests of one binary, with a database and a CLI identity per test.
//!
//! Used by `tests/spacetime_module.rs` and `tests/memory_caller_conformance.rs`.

#![expect(
    clippy::expect_used,
    reason = "test code: a hung child or a failed step fails the run, not a board"
)]

use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::time::{Duration, Instant};

/// How long to wait for a freshly spawned standalone instance to accept a
/// connection. Generous: it is a failure timeout, not a delay — the poll below
/// returns as soon as the port answers.
const STARTUP_TIMEOUT: Duration = Duration::from_secs(30);

/// Whether a test that needs a live instance should run.
///
/// Under CI a missing CLI is a hard failure instead of a skip, the same rule as
/// `tmux_available_or_skip` in `tests/tmux_harness/mod.rs`. Skipping there
/// would be a silent pass — `eprintln!` is swallowed by the default test
/// harness — so a broken `Install spacetime CLI` step would quietly turn this
/// file and `tests/memory_caller_conformance.rs` into a no-op, and with them
/// the only coverage of the SDK glue in `src/sync/sdk_connector/`.
///
/// Pure so the CI arm can be tested without unsetting `CI` or `PATH`.
pub fn instance_tests_should_run(cli_present: bool, in_ci: bool) -> bool {
    assert!(
        cli_present || !in_ci,
        "spacetime is required in CI but was not found on PATH — the workflow's \
         `Install spacetime CLI` step must run before the tests (see \
         .github/workflows/ci.yml). Refusing to skip and report green."
    );
    cli_present
}

pub fn spacetime_available_or_skip() -> bool {
    let present = spacetime_command(None, &["--version"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    let run = instance_tests_should_run(present, std::env::var_os("CI").is_some());
    if !run {
        eprintln!("skipping: spacetime not available on PATH");
    }
    run
}

/// A port nothing is listening on, released immediately so the server can take
/// it. Racy in principle; in practice the window is microseconds and the
/// alternative is a fixed port that collides with a developer's own instance.
fn free_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind an ephemeral port");
    listener.local_addr().expect("read the bound port").port()
}

/// The test binary's one standalone server, with its own port, data and JWT
/// key pair.
///
/// Isolated through `--data-dir`, `--config-path` and its own JWT key pair
/// rather than `--root-dir`:
/// that flag also relocates where the CLI looks for its own binary, so passing
/// a temp directory makes every later invocation fail with "exec failed".
///
/// Its first publish of a module compiles the wasm, and later databases with
/// the same wasm reuse that compile. That is why the tests share it.
pub struct Server {
    /// The reaper shell ([`REAPER`]) the server runs under.
    child: Child,
    /// The write end of the reaper's stdin. Closing it, by a drop or by the
    /// test process exiting, stops the server and removes [`Self::dir`].
    reaper: Option<ChildStdin>,
    port: u16,
    dir: tempfile::TempDir,
    /// The first upload of the working-tree module, after which the server
    /// holds its compile.
    first_upload: std::sync::Once,
}

/// The server the live tests of this binary share, for the whole process. A
/// `static` is never dropped: the server stops when the process exits and its
/// end of the reaper's pipe closes.
static SERVER: std::sync::OnceLock<std::sync::Arc<Server>> = std::sync::OnceLock::new();

/// Runs `spacetime start` (`$2` on) until it exits or this shell's stdin
/// reaches end of file, then removes the server's directory `$1`.
///
/// A background list's stdin is /dev/null unless redirected, hence fd 3.
const REAPER: &str = r#"dir=$1; shift
exec 3<&0
"$@" </dev/null &
server=$!
{ read -r _ <&3; kill -KILL "$server"; } &
reader=$!
wait "$server"
status=$?
kill "$reader"
rm -rf "$dir"
exit "$status""#;

/// The working-tree module, built once per test binary by [`Instance::published`].
static MODULE_WASM: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();

/// One test's view of the shared server: a database and a CLI identity of its
/// own, so two tests never share rows or a `cli.toml`.
pub struct Instance {
    server: std::sync::Arc<Server>,
    dir: tempfile::TempDir,
    database: String,
    token: String,
}

impl Server {
    /// The binary's running server, or a new one.
    fn shared() -> std::sync::Arc<Self> {
        SERVER
            .get_or_init(|| std::sync::Arc::new(Self::start()))
            .clone()
    }

    pub fn start() -> Self {
        // `free_port` can hand two concurrently starting servers (another test
        // binary, another worktree) the same port, and only one of them gets
        // it. Retry on a fresh port and a fresh directory
        // rather than failing the test.
        const ATTEMPTS: usize = 5;
        for _ in 0..ATTEMPTS {
            if let Some(server) = Self::try_start_on(free_port()) {
                return server;
            }
        }
        panic!(
            "the test spacetime server lost its port to another process on each \
             of {ATTEMPTS} attempts"
        );
    }

    /// One start attempt on `port`. `None` when the server that answers there
    /// is not the one this call spawned: it lost a race for its port.
    pub fn try_start_on(port: u16) -> Option<Self> {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut child = reaped_spacetime_command(
            dir.path(),
            &[
                &format!("--config-path={}", dir.path().join("cli.toml").display()),
                "start",
                &format!("--listen-addr=127.0.0.1:{port}"),
                &format!("--data-dir={}", dir.path().join("data").display()),
                // Without these, `spacetime start` signs with the operator's
                // `~/.config/spacetime/id_ecdsa`, creating it if missing.
                &format!(
                    "--jwt-priv-key-path={}",
                    dir.path().join("keys/id_ecdsa").display()
                ),
                &format!(
                    "--jwt-pub-key-path={}",
                    dir.path().join("keys/id_ecdsa.pub").display()
                ),
                "--non-interactive",
            ],
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn spacetime start");

        let mut server = Server {
            reaper: child.stdin.take(),
            child,
            port,
            dir,
            first_upload: std::sync::Once::new(),
        };
        if !server.await_ready() {
            return None;
        }

        // `await_ready` only proves that SOMETHING answers on the port. On a
        // collision it can be another run's server while ours is still booting;
        // adopted, it vanishes when that run ends, and every later call here
        // gets "Connection refused" (task #99742).
        server.signs_with_our_key().then_some(server)
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// The directory holding the server's data, config and keys.
    pub fn dir(&self) -> &Path {
        self.dir.path()
    }

    /// Whether the server answering on the port signs with the key pair this
    /// process's child was started with.
    fn signs_with_our_key(&self) -> bool {
        let Ok(ours) = std::fs::read_to_string(self.dir.path().join("keys/id_ecdsa.pub")) else {
            return false;
        };
        let answered = retry_transport(|| {
            ureq::get(format!("{}/v1/identity/public-key", self.host()))
                .call()?
                .body_mut()
                .read_to_string()
        });
        matches!(answered, Ok((theirs, _)) if theirs.trim() == ours.trim())
    }

    fn host(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// Block until the server SERVES. Returns `false` if its own process
    /// exits first, and panics on the deadline.
    ///
    /// A poll against a real condition, not a fixed wait: the common path costs
    /// one failed request, and only a genuinely dead server pays the timeout.
    ///
    /// **A bare TCP connect is not enough**, and finding that out cost two
    /// flakes. The listener is up before the HTTP API is, so a connect that
    /// succeeds can be followed immediately by `publish` failing with
    /// `client error (Connect)` on `/v1/identity` — which reads as a bug in
    /// whichever test drew the short straw. So this asks for an actual
    /// response, and any HTTP status counts: what is being waited for is a
    /// server that answers, not a particular answer.
    fn await_ready(&mut self) -> bool {
        let deadline = Instant::now() + STARTUP_TIMEOUT;
        loop {
            if self
                .child
                .try_wait()
                .expect("poll the server process")
                .is_some()
            {
                return false;
            }
            if self.answers_http() {
                return true;
            }
            assert!(
                Instant::now() < deadline,
                "the test server never served HTTP on port {}",
                self.port
            );
            // Backs off between attempts; only the failure path waits.
            // allow-test-sleep: deadline-bounded poll, not a fixed wait.
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// One `GET /v1/identity`, written by hand.
    ///
    /// By hand rather than through an HTTP client because the whole question is
    /// "does anything answer", and pulling a client crate into the dev-tree for
    /// one request would be the larger change.
    fn answers_http(&self) -> bool {
        use std::io::{Read, Write};

        let Ok(mut stream) = std::net::TcpStream::connect(("127.0.0.1", self.port)) else {
            return false;
        };
        #[expect(
            clippy::let_underscore_must_use,
            reason = "a socket without a timeout still answers the probe"
        )]
        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
        let request = format!(
            "GET /v1/identity HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n",
            self.port
        );
        if stream.write_all(request.as_bytes()).is_err() {
            return false;
        }
        let mut answer = Vec::new();
        // Any status line means the API is serving. A reset mid-startup gives
        // an error or an empty read, both of which are "not yet".
        matches!(stream.read_to_end(&mut answer), Ok(n) if n > 0) && answer.starts_with(b"HTTP/")
    }
}

impl Instance {
    /// A database name and a CLI identity of this test's own, on the binary's
    /// shared server. Nothing is published yet.
    ///
    /// `label` distinguishes this test's databases from another test file's,
    /// purely for readability in `spacetime` CLI output — collisions are
    /// already ruled out by [`NEXT_DATABASE_ID`].
    pub fn start(label: &str) -> Self {
        Self::start_on(Server::shared(), label)
    }

    /// [`Self::start`] on `server` rather than the shared one.
    pub fn start_on(server: std::sync::Arc<Server>, label: &str) -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        let issued = retry_transport(|| {
            ureq::post(format!("{}/v1/identity", server.host()))
                .send_empty()?
                .body_mut()
                .read_to_string()
        });
        let issued: serde_json::Value = match issued {
            Ok((body, _)) => serde_json::from_str(&body)
                .unwrap_or_else(|e| panic!("POST /v1/identity answer {body}: {e}")),
            Err(e) => panic!("POST /v1/identity: {e}"),
        };
        let token = issued["token"]
            .as_str()
            .unwrap_or_else(|| panic!("no token in {issued}"))
            .to_string();
        let database = format!(
            "dispatch-{label}-{}",
            NEXT_DATABASE_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        );
        let instance = Instance {
            server,
            dir,
            database,
            token,
        };
        let login = run(
            None,
            &[&instance.config_arg(), "login", "--token", &instance.token],
        );
        assert!(login.status.success(), "{}", describe(&login));
        instance
    }

    /// [`Self::start`] with the working-tree module published into the
    /// database, the fixture every test that is not about publishing uses.
    ///
    /// Uploads over HTTP the wasm [`module_wasm`] built, as this test's
    /// identity. The `spacetime publish` CLI spends about 10 CPU-seconds per
    /// call even on a built wasm; the upload costs next to none.
    ///
    /// The first upload to a server goes alone: started together, every
    /// upload compiles the wasm before any of them is cached.
    pub fn published(label: &str) -> Self {
        Self::published_on(Server::shared(), label)
    }

    /// [`Self::published`] on `server` rather than the shared one.
    pub fn published_on(server: std::sync::Arc<Server>, label: &str) -> Self {
        let instance = Self::start_on(server, label);
        let mut uploaded = false;
        // `_force`: a first upload that panicked leaves the next test to try
        // again, not to fail on a poisoned `Once`.
        instance.server.first_upload.call_once_force(|_| {
            instance.upload_module();
            uploaded = true;
        });
        if !uploaded {
            instance.upload_module();
        }
        instance
    }

    fn upload_module(&self) {
        let upload = retry_transport(|| {
            ureq::put(format!("{}/v1/database/{}", self.host(), self.database()))
                .header("Authorization", &format!("Bearer {}", self.token))
                .header("Content-Type", "application/wasm")
                .send(module_wasm())?
                .body_mut()
                .read_to_string()
        });
        let (answer, retried) =
            upload.unwrap_or_else(|e| panic!("uploading the module to {}: {e}", self.database()));
        let op = serde_json::from_str::<serde_json::Value>(&answer)
            .unwrap_or_else(|e| panic!("upload answer {answer}: {e}"))["Success"]["op"]
            .clone();
        // `created`, not `updated`: an update would mean another test
        // already holds this database. A retry may find the database its
        // lost first attempt created.
        assert!(
            op == "created" || (retried && op == "updated"),
            "the upload did not create a new database: {answer}"
        );
    }

    /// Where the server's JWT signing key pair lives.
    pub fn keys_dir(&self) -> std::path::PathBuf {
        self.server.dir.path().join("keys")
    }

    pub fn database(&self) -> &str {
        &self.database
    }

    /// The CLI config file path this instance's every invocation uses —
    /// for a caller that needs to point ANOTHER tool (not the `spacetime`
    /// CLI) at the same config, e.g. `SpacetimeCliStore::with_config_path`.
    pub fn config_path(&self) -> String {
        self.dir.path().join("cli.toml").display().to_string()
    }

    pub fn host(&self) -> String {
        self.server.host()
    }

    pub fn config_arg(&self) -> String {
        format!("--config-path={}", self.config_path())
    }

    /// Publish `module_path`, refusing any migration the store cannot perform
    /// without destroying data.
    ///
    /// `target_dir` pins cargo's output for the build `spacetime publish` runs
    /// inside itself; `None` leaves the module's default. Two flag placements
    /// are easy to get wrong and both make the CLI reject the invocation: `-s`
    /// and `-y` belong to the SUBCOMMAND rather than to `spacetime`, and
    /// `--delete-data` takes an optional value, so `--delete-data never` is
    /// parsed as the database name.
    ///
    /// A publish that fails with a transport error (a reset or refused
    /// connection) is retried once. A real failure is returned as it is.
    pub fn publish(&self, module_path: &Path, target_dir: Option<&Path>) -> std::process::Output {
        self.retry_once(is_transport_error, || {
            self.publish_once(module_path, target_dir)
        })
    }

    /// Run `once`; when it fails with stderr `retryable` accepts, run it
    /// again and return that second result.
    fn retry_once(
        &self,
        retryable: fn(&str) -> bool,
        once: impl Fn() -> std::process::Output,
    ) -> std::process::Output {
        let first = once();
        if !first.status.success() && retryable(&String::from_utf8_lossy(&first.stderr)) {
            let second = once();
            self.report_a_lost_server(&second);
            return second;
        }
        first
    }

    /// After a retry that still got no answer, say on the failing test's output
    /// whether the server it was talking to is gone.
    fn report_a_lost_server(&self, out: &std::process::Output) {
        if !out.status.success()
            && is_transport_error(&String::from_utf8_lossy(&out.stderr))
            && !self.server.signs_with_our_key()
        {
            eprintln!(
                "the shared spacetime server on port {} no longer answers with \
                 this run's key",
                self.server.port
            );
        }
    }

    fn publish_once(&self, module_path: &Path, target_dir: Option<&Path>) -> std::process::Output {
        run(
            target_dir,
            &[
                &self.config_arg(),
                "publish",
                "-p",
                &module_path.display().to_string(),
                "-s",
                &self.host(),
                "-y",
                // The load-bearing flag. Without it a schema change the store
                // cannot automigrate is "resolved" by dropping the database,
                // and the publish reports success either way.
                "--delete-data=never",
                self.database(),
            ],
        )
    }

    /// The identity [`Self::call`] sends reducer calls as, in the hex spelling
    /// the module stamps (`ctx.sender().to_hex()`) — what a `Host.owner` must
    /// hold for this instance's calls to act for that host
    /// (`store-split.allium`, D11). Read off `spacetime login show`, which
    /// names the CLI's current identity.
    pub fn identity(&self) -> String {
        self.identity_with(&self.config_arg())
    }

    /// The `--config-path` argument of a SECOND CLI identity, `who`, on this
    /// instance — another person, for a test of what one identity may do to
    /// another's rows (`store-split.allium`, D11).
    fn other_config_arg(&self, who: &str) -> String {
        format!(
            "--config-path={}",
            self.dir.path().join(format!("{who}.toml")).display()
        )
    }

    /// [`Self::call`], as the second identity `who`, with the same retry.
    pub fn call_as(&self, who: &str, reducer: &str, args: &[&str]) -> std::process::Output {
        let config = self.other_config_arg(who);
        self.retry_once(call_failed_before_send, || {
            self.call_once(&config, reducer, args)
        })
    }

    /// [`Self::identity`] of the second identity `who`; valid once it has
    /// made a call.
    pub fn identity_as(&self, who: &str) -> String {
        self.identity_with(&self.other_config_arg(who))
    }

    fn identity_with(&self, config_arg: &str) -> String {
        let shown = run(None, &[config_arg, "login", "show"]);
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&shown.stdout),
            String::from_utf8_lossy(&shown.stderr)
        );
        text.split(|c: char| !c.is_ascii_hexdigit())
            .find(|word| word.len() == 64)
            .unwrap_or_else(|| panic!("no identity in `spacetime login show`: {text}"))
            .to_lowercase()
    }

    /// One-off SQL as the second identity `who`, returned as it came, success
    /// or not: a refusal is what a test of what `who` may read looks for. A
    /// transport error is retried once, as [`Self::sql`] does.
    pub fn sql_as(&self, who: &str, query: &str) -> std::process::Output {
        let config = self.other_config_arg(who);
        self.retry_once(is_transport_error, || self.sql_once(&config, query))
    }

    /// Subscribe as `who` (`None` is this instance's own identity) to
    /// `queries` and return the initial update the store sends, printed.
    ///
    /// `-n 0` makes the CLI exit once the initial update is printed. The
    /// `--timeout` bounds a store that never sends one; the CLI enforces it,
    /// so it is not a test sleep. A caller reads the stdout.
    pub fn subscribe_as(&self, who: Option<&str>, queries: &[String]) -> std::process::Output {
        let config = match who {
            Some(who) => self.other_config_arg(who),
            None => self.config_arg(),
        };
        let mut argv = vec![
            config,
            "subscribe".into(),
            "-s".into(),
            self.host(),
            "-y".into(),
            "--print-initial-update".into(),
            "-n".into(),
            "0".into(),
            "-t".into(),
            "5".into(),
            self.database().to_string(),
        ];
        argv.extend(queries.iter().cloned());
        run(None, &argv.iter().map(String::as_str).collect::<Vec<_>>())
    }

    /// Call `reducer`. A transport error on the CLI's lookups before the
    /// reducer request (see [`call_failed_before_send`]) is retried once; one
    /// on the reducer request itself is returned as it is, since the store may
    /// have applied it.
    pub fn call(&self, reducer: &str, args: &[&str]) -> std::process::Output {
        let config = self.config_arg();
        self.retry_once(call_failed_before_send, || {
            self.call_once(&config, reducer, args)
        })
    }

    fn call_once(&self, config_arg: &str, reducer: &str, args: &[&str]) -> std::process::Output {
        let mut argv = vec![
            config_arg.to_string(),
            "call".into(),
            "-s".into(),
            self.host(),
            "-y".into(),
            self.database().to_string(),
            reducer.into(),
        ];
        argv.extend(args.iter().map(|a| (*a).to_string()));
        run(None, &argv.iter().map(String::as_str).collect::<Vec<_>>())
    }

    /// Run `query` and return its JSON output, failing the test on an error.
    ///
    /// Like [`Instance::publish`], a transport error is retried once. A SQL
    /// error is never retried: it fails the test as it is.
    pub fn sql(&self, query: &str) -> String {
        let config = self.config_arg();
        let out = self.retry_once(is_transport_error, || self.sql_once(&config, query));
        assert!(out.status.success(), "{}", describe(&out));
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    fn sql_once(&self, config_arg: &str, query: &str) -> std::process::Output {
        run(
            None,
            &[
                config_arg,
                "sql",
                "-s",
                &self.host(),
                "--format",
                "json",
                self.database(),
                query,
            ],
        )
    }
}

/// Distinguishes the databases of the tests that share one server, across
/// every caller of [`Instance::start`] regardless of file.
static NEXT_DATABASE_ID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// `call`, and once more when it fails with no answer from the server, the
/// transport errors [`Instance::publish`] also retries once. The flag says
/// whether the retry ran.
fn retry_transport<T>(call: impl Fn() -> Result<T, ureq::Error>) -> Result<(T, bool), ureq::Error> {
    match call() {
        Err(e @ ureq::Error::StatusCode(_)) => Err(e),
        Err(_) => call().map(|answer| (answer, true)),
        Ok(answer) => Ok((answer, false)),
    }
}

/// The working-tree module as `spacetime build` compiles it, built on first
/// use and kept for the rest of the test binary.
///
/// Built here, never read from an earlier build or the committed
/// `module.wasm`: these tests are about the module this tree has.
fn module_wasm() -> &'static [u8] {
    MODULE_WASM.get_or_init(|| {
        let target = module_path().join("target");
        let module = module_path().display().to_string();
        let built = spacetime_command(Some(&target), &["build", "-p", &module])
            .output()
            .unwrap_or_else(|e| panic!("running `spacetime build`: {e}"));
        assert!(
            built.status.success(),
            "building the module: {}",
            describe(&built)
        );
        let wasm = target.join("wasm32-unknown-unknown/release/dispatch_spacetime_module.wasm");
        std::fs::read(&wasm).unwrap_or_else(|e| panic!("reading {}: {e}", wasm.display()))
    })
}

impl Drop for Server {
    fn drop(&mut self) {
        drop(self.reaper.take());
        #[expect(
            clippy::let_underscore_must_use,
            reason = "a drop has no caller; the reaper ends once the server has"
        )]
        let _ = self.child.wait();
    }
}

/// Run `spacetime` to completion, or kill it and fail by name.
///
/// **`CARGO_TARGET_DIR` goes on the CHILD, never on this process.** It used to
/// be set with `std::env::set_var` around the call, which is process-global:
/// two tests running as threads of one binary at the same time would silently
/// make one test's target directory become the other's for however long the
/// window lasted. The visible symptom was a publish of an UNCHANGED module
/// refused for "removing a column" — a migration neither test asked for,
/// reported against a wasm one test built and the other uploaded.
pub fn run(target_dir: Option<&Path>, args: &[&str]) -> std::process::Output {
    spacetime_command(target_dir, args)
        .output()
        .unwrap_or_else(|e| panic!("running `spacetime {}`: {e}", args.join(" ")))
}

/// A `spacetime` invocation, without the test binary's coverage flags.
///
/// Under tarpaulin the tests run with `RUSTFLAGS=-Cinstrument-coverage` and an
/// `LLVM_PROFILE_FILE`. `spacetime publish -p` builds the module with cargo, so
/// inheriting them makes the wasm build fail with "can't find crate for
/// `profiler_builtins`" (task #4909). The module is never what is measured, so
/// they are dropped for every call.
pub const COVERAGE_ENV_VARS: [&str; 3] =
    ["RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS", "LLVM_PROFILE_FILE"];

/// A `spacetime` invocation with [`COVERAGE_ENV_VARS`] removed.
pub fn spacetime_command(target_dir: Option<&Path>, args: &[&str]) -> Command {
    let mut command = Command::new("spacetime");
    command.args(args);
    without_coverage(&mut command, target_dir);
    command
}

/// [`spacetime_command`] under the [`REAPER`] shell, which removes `dir`
/// once the server ends. Give it a piped stdin.
fn reaped_spacetime_command(dir: &Path, args: &[&str]) -> Command {
    let mut command = Command::new("sh");
    command
        .args(["-c", REAPER, "sh"])
        .arg(dir)
        .arg("spacetime")
        .args(args);
    without_coverage(&mut command, None);
    command
}

fn without_coverage(command: &mut Command, target_dir: Option<&Path>) {
    for var in COVERAGE_ENV_VARS {
        command.env_remove(var);
    }
    if let Some(dir) = target_dir {
        command.env("CARGO_TARGET_DIR", dir);
    }
}

/// Whether `stderr` from a failed `spacetime` call shows a dropped connection
/// rather than a rejected request.
///
/// "error sending request" is the HTTP client's wording when no response came
/// back at all; a request the store rejected comes back as a response, so it
/// never carries it.
pub fn is_transport_error(stderr: &str) -> bool {
    let lower = stderr.to_lowercase();
    [
        "connection reset",
        "connection refused",
        "broken pipe",
        "connection error",
        "error sending request",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

/// Whether a failed `spacetime call` lost its connection before it sent the
/// reducer request.
///
/// The CLI first fetches the database's `/identity` and `/schema`, then posts
/// to `/call/<reducer>`; its transport errors name the URL they were sending
/// to.
pub fn call_failed_before_send(stderr: &str) -> bool {
    let Some(rest) = stderr.split("error sending request for url (").nth(1) else {
        return false;
    };
    let url = rest.split(')').next().unwrap_or_default();
    let path = url.split('?').next().unwrap_or_default();
    is_transport_error(stderr) && (path.ends_with("/identity") || path.ends_with("/schema"))
}

pub fn describe(out: &std::process::Output) -> String {
    format!(
        "status {:?}\n--- stdout ---\n{}\n--- stderr ---\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

pub fn module_path() -> PathBuf {
    [env!("CARGO_MANIFEST_DIR"), "spacetime", "module"]
        .iter()
        .collect()
}

/// Read the single column of a single-row, single-column query, as a string.
///
/// Over SQL rather than over a subscription, deliberately: what is being
/// asserted is what the STORE holds, and a subscription is one client's view of
/// it filtered by what that client asked for.
///
/// Rows come back as positional ARRAYS rather than as objects, so the query has
/// to project exactly one column and this reads position zero. A query that
/// selects more silently asserts about whichever column came first.
pub fn column(instance: &Instance, query: &str) -> String {
    let raw = instance.sql(query);
    let line = raw
        .lines()
        .find(|l| l.trim_start().starts_with('['))
        .unwrap_or_else(|| panic!("no JSON in sql output:\n{raw}"));
    let parsed: serde_json::Value = serde_json::from_str(line).expect("parse sql output");
    let rows = parsed[0]["rows"]
        .as_array()
        .unwrap_or_else(|| panic!("no rows in {parsed}"));
    assert_eq!(rows.len(), 1, "expected exactly one row in {parsed}");
    match &rows[0][0] {
        serde_json::Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// Every value of the first column of `query`, sorted, as text.
pub fn column_values(instance: &Instance, query: &str) -> Vec<String> {
    let raw = instance.sql(query);
    let line = raw
        .lines()
        .find(|l| l.trim_start().starts_with('['))
        .unwrap_or_else(|| panic!("no JSON in sql output:\n{raw}"));
    let parsed: serde_json::Value = serde_json::from_str(line).expect("parse sql output");
    let mut values: Vec<String> = parsed[0]["rows"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .map(|row| match &row[0] {
                    serde_json::Value::String(s) => s.clone(),
                    other => other.to_string(),
                })
                .collect()
        })
        .unwrap_or_default();
    values.sort();
    values
}

/// Whether a query returned nothing.
pub fn no_rows(instance: &Instance, query: &str) -> bool {
    let raw = instance.sql(query);
    let line = raw
        .lines()
        .find(|l| l.trim_start().starts_with('['))
        .unwrap_or_else(|| panic!("no JSON in sql output:\n{raw}"));
    let parsed: serde_json::Value = serde_json::from_str(line).expect("parse sql output");
    parsed[0]["rows"]
        .as_array()
        .is_none_or(|rows| rows.is_empty())
}
