//! The managed local store: the SpacetimeDB instance the board brings up,
//! adopts, publishes to and stops for itself when the launch names no store.
//!
//! Spec: `docs/specs/startup.allium` — the `ManagedStoreHost` contract and the
//! rules from `AbortWhenTheManagedStoreHasNoCli` through
//! `StopTheManagedStoreWhenStartupAborts`, plus the invariants
//! `ANamedStoreIsNeverManaged`, `TheManagedStoreStopsWithItsBoard` and
//! `TheManagedStoreRunsTheEmbeddedModule`.
//!
//! # Shape
//!
//! The decisions are pure functions ([`select_store`], [`address_action`],
//! [`module_action`], [`after_publish`]) and [`ManagedStore`] sequences them
//! over two small ports, so the orchestration is unit-testable with fakes:
//!
//! - [`ManagedStorePorts`] — probe the address, start, check the database
//!   exists, publish, stop. [`SpacetimeCliPublisher`] is the `spacetime publish`
//!   half of the real implementation, driven through [`ProcessRunner`].
//! - [`ModuleHashRecord`] — where the published module's hash is kept.
//!   [`FileModuleHashRecord`] keeps it in a small file in the MANAGED STORE's
//!   own data directory (task #12296's decision) -- not the board's `--db`
//!   directory -- so every board on the managed store sees the same record and
//!   a worktree build with a throwaway `--db` cannot desync it. A store
//!   missing the `dispatch` database is published to regardless of what that
//!   file says.
//!
//! # Accepted edges (task #12296)
//!
//! - A store orphaned by a board that could not run its exit (crash, SIGKILL)
//!   keeps running until the next managed board adopts it and stops it on
//!   exit. Accepted; nothing bounds its lifetime.
//! - Two managed boards on one machine share one store, and whichever exits
//!   first stops it under the other. Accepted as an edge reached on purpose.
//!
//! [`SpacetimeManagedStore`] is the real [`ManagedStorePorts`]: it starts
//! `spacetime start` detached through a [`StoreSpawner`] seam, tracks the pid of
//! a store it spawned, and stops it (or an adopted one, found through
//! `ss`/`lsof`) with SIGTERM -- the CLI has no stop command.

use crate::unpoisoned::Unpoisoned;
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::process::{ProcessRunner, SUBPROCESS_TIMEOUT};

/// Bound on a `spacetime publish`: generous, since the store compiles and
/// migrates the module, but finite, so a store that accepts connections and
/// then stalls cannot hang the bring-up.
const PUBLISH_TIMEOUT: Duration = Duration::from_secs(300);
/// Bound on the small helpers (`ss`, `lsof`, `kill`).
const HELPER_TIMEOUT: Duration = Duration::from_secs(10);
use crate::startup_abort::StartupAbort;

/// `startup.allium`'s `config.managed_store_address`. Loopback only.
pub const MANAGED_STORE_ADDRESS: &str = "127.0.0.1:3000";
/// `startup.allium`'s `config.managed_database_name`.
pub const MANAGED_DATABASE_NAME: &str = "dispatch";
/// `startup.allium`'s `config.managed_store_start_timeout`.
pub const MANAGED_STORE_START_TIMEOUT: Duration = Duration::from_secs(15);
/// `startup.allium`'s `config.managed_store_stop_timeout`.
pub const MANAGED_STORE_STOP_TIMEOUT: Duration = Duration::from_secs(5);
/// `config.store_close_timeout`.
pub const STORE_CLOSE_TIMEOUT: Duration = Duration::from_millis(250);
/// `startup.allium`'s `config.managed_store_kill_grace`.
pub const MANAGED_STORE_KILL_GRACE: Duration = Duration::from_secs(1);
/// `startup.allium`'s `config.managed_store_health_interval`.
pub const MANAGED_STORE_HEALTH_INTERVAL: Duration = Duration::from_secs(10);
/// What SpacetimeDB logs when it cannot write its commit log (a full disk).
/// The store keeps its process and port after it, so the log is the only place
/// the failure shows.
const COMMITLOG_FAILURE_MARKER: &str = "error flushing commitlog";
/// The file, in the managed store's own data directory (the `spacetime`
/// directory in dispatch's default data directory), that holds the hash of the module
/// last published to the managed store.
pub const MODULE_HASH_FILE: &str = "managed-module.sha256";

/// `startup.allium`'s `ManagedAddressState`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManagedAddressState {
    StoreAnswering,
    NothingListening,
    HeldBySomethingElse,
}

/// `startup.allium`'s `ModulePublishOutcome`. The failures carry the CLI's own
/// error, which is attached to the abort.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModulePublishOutcome {
    Published,
    NeedsManualMigration { error: String },
    LoginTokenRejected { error: String },
    PublishFailed { error: String },
}

/// What one health check did. `startup.allium`'s
/// `RestartTheManagedStoreWhenItStopsSaving`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HealthOutcome {
    /// Nothing to do: not held, or still saving.
    Healthy,
    /// The store had stopped saving and was stopped and started again.
    Restarted,
    /// The store had stopped saving and the start that followed failed.
    RestartFailed(String),
}

/// Which store this launch uses. `Named` is never managed
/// (`ANamedStoreIsNeverManaged`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreSelection {
    Named(String),
    Managed,
}

/// What the address probe tells the board to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AddressAction {
    Adopt,
    Start,
    Abort(StartupAbort),
}

/// What the module check tells the board to do once the store is ready.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModuleAction {
    Connect,
    Publish,
}

/// Where the first connection goes once the managed store is ready.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedStoreReady {
    /// The server URL, e.g. `http://127.0.0.1:3000`.
    pub server: String,
    /// The database name, [`MANAGED_DATABASE_NAME`].
    pub database: String,
}

/// A named server address, trimmed. Blank is none: a shell that exports
/// `DISPATCH_SPACETIME_SERVER=` means "unset".
pub fn normalize_server(server: Option<String>) -> Option<String> {
    server
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

/// `AbortWhenTheManagedStoreHasNoCli` and the choice between the named and the
/// managed store. The CLI check is consulted only when no store is named --
/// a launch that names one is not asked for the CLI. Blank is none: a shell
/// that exports `DISPATCH_SPACETIME_SERVER=` means "unset".
pub fn select_store(
    explicit: Option<String>,
    cli_on_path: impl FnOnce() -> bool,
) -> Result<StoreSelection, StartupAbort> {
    match normalize_server(explicit) {
        Some(named) => Ok(StoreSelection::Named(named)),
        None if cli_on_path() => Ok(StoreSelection::Managed),
        None => Err(StartupAbort::SpacetimeCliMissing),
    }
}

/// The three `ManagedStoreRequested` rules: adopt, start, or abort.
/// `address` is the managed store's own (`OneManagedStoreAddress`).
pub fn address_action(state: ManagedAddressState, address: &str) -> AddressAction {
    match state {
        ManagedAddressState::StoreAnswering => AddressAction::Adopt,
        ManagedAddressState::NothingListening => AddressAction::Start,
        ManagedAddressState::HeldBySomethingElse => {
            AddressAction::Abort(StartupAbort::ManagedStorePortTaken {
                address: address.to_string(),
            })
        }
    }
}

/// `ConnectWhenTheManagedModuleIsCurrent` vs
/// `PublishTheEmbeddedModuleWhenTheStoreDiffers`. A store missing the
/// `dispatch` database is published to whatever hash is recorded.
pub fn module_action(
    recorded: Option<&str>,
    embedded: &str,
    database_exists: bool,
) -> ModuleAction {
    if database_exists && recorded == Some(embedded) {
        ModuleAction::Connect
    } else {
        ModuleAction::Publish
    }
}

/// The `ModulePublishFinished` rules: `Ok` means connect.
pub fn after_publish(outcome: &ModulePublishOutcome) -> Result<(), StartupAbort> {
    match outcome {
        ModulePublishOutcome::Published => Ok(()),
        ModulePublishOutcome::NeedsManualMigration { error } => {
            Err(StartupAbort::ModuleNeedsManualMigration {
                reason: error.clone(),
            })
        }
        ModulePublishOutcome::LoginTokenRejected { error } => {
            Err(StartupAbort::PublishLoginTokenRejected {
                reason: error.clone(),
            })
        }
        ModulePublishOutcome::PublishFailed { error } => Err(StartupAbort::ModulePublishFailed {
            reason: error.clone(),
        }),
    }
}

/// The hash `embedded_module_hash` / `recorded_module_hash` compare: a sha256
/// of the module `.wasm` bytes, as `sha256:<hex>`.
pub fn module_hash(wasm: &[u8]) -> String {
    format!(
        "sha256:{}",
        crate::models::hex::encode(&hmac_sha256::Hash::hash(wasm))
    )
}

/// Whether a `spacetime` executable is on `PATH`. The managed store is started,
/// published to and (for a store that was not spawned by this board) found
/// through it.
pub fn spacetime_cli_on_path() -> bool {
    crate::process::program_on_path("spacetime")
}

/// The module this binary publishes: the committed, prebuilt
/// `src/spacetime/module.wasm`, built by `scripts/build-managed-module.sh`.
pub const EMBEDDED_MODULE: &[u8] = include_bytes!("module.wasm");

/// [`module_hash`] of [`EMBEDDED_MODULE`].
pub fn embedded_module_hash() -> String {
    module_hash(EMBEDDED_MODULE)
}

// ---------------------------------------------------------------------------
// The address probe
// ---------------------------------------------------------------------------

/// What one `GET` to an address came back as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HttpReply {
    /// Nothing accepted the connection.
    NotListening,
    /// Something accepted it and did not answer with an HTTP status line in
    /// time.
    NotHttp,
    Status(u16),
    /// A 200 whose headers carry the store's HTTP-layer signature.
    StoreOk,
}

/// One `GET path`, written by hand: the question is "does anything answer, and
/// with what status", and a client crate for one request would be the larger
/// change. Reads only as far as the status line, so a server that keeps the
/// connection open is still decided within `timeout`.
fn http_get(address: &str, path: &str, timeout: Duration) -> HttpReply {
    #[expect(
        clippy::disallowed_methods,
        reason = "an address that does not resolve is not listening"
    )]
    let Some(target) = address.to_socket_addrs().ok().and_then(|mut a| a.next()) else {
        return HttpReply::NotListening;
    };
    let Ok(mut stream) = TcpStream::connect_timeout(&target, timeout) else {
        return HttpReply::NotListening;
    };
    #[expect(
        clippy::let_underscore_must_use,
        reason = "it fails only for a zero duration, which connect_timeout above already refused"
    )]
    let _ = stream.set_read_timeout(Some(timeout));
    #[expect(
        clippy::let_underscore_must_use,
        reason = "it fails only for a zero duration, which connect_timeout above already refused"
    )]
    let _ = stream.set_write_timeout(Some(timeout));
    let request = format!("GET {path} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n");
    if stream.write_all(request.as_bytes()).is_err() {
        return HttpReply::NotHttp;
    }
    let mut seen = Vec::new();
    let mut chunk = [0u8; 256];
    while !seen.windows(4).any(|w| w == b"\r\n\r\n") && seen.len() < 2048 {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => seen.extend_from_slice(&chunk[..n]),
        }
    }
    let text = String::from_utf8_lossy(&seen);
    let mut words = text.split_whitespace();
    let version = words.next();
    #[expect(
        clippy::disallowed_methods,
        reason = "a status line without a numeric code is not an HTTP reply"
    )]
    let code = words.next().and_then(|c| c.parse::<u16>().ok());
    match (version, code) {
        (Some(version), Some(code)) if version.starts_with("HTTP/") => {
            if code == 200 && has_store_signature(&text) {
                HttpReply::StoreOk
            } else {
                HttpReply::Status(code)
            }
        }
        _ => HttpReply::NotHttp,
    }
}

/// The text of a `200` reply to `GET path`, headers included, read to the end
/// (capped). `None` for anything else. The database's description is small, so
/// the cap is generous; the body is searched, not decoded, so a chunked reply
/// reads the same as a plain one.
fn http_get_body(address: &str, path: &str, timeout: Duration) -> Option<String> {
    #[expect(
        clippy::disallowed_methods,
        reason = "a probe: any failure answers None, \"no body\""
    )]
    let seen = read_http_reply(address, path, timeout).ok()?;
    let text = String::from_utf8_lossy(&seen).into_owned();
    #[expect(
        clippy::disallowed_methods,
        reason = "a probe: a status line with no number answers None, \"no body\""
    )]
    let code = text.split_whitespace().nth(1)?.parse::<u16>().ok()?;
    (code == 200).then_some(text)
}

/// The raw reply to a GET of `path` on `address`, at most 64 KiB.
fn read_http_reply(address: &str, path: &str, timeout: Duration) -> std::io::Result<Vec<u8>> {
    let target = address
        .to_socket_addrs()?
        .next()
        .ok_or_else(|| std::io::Error::other("the address resolves to nothing"))?;
    let mut stream = TcpStream::connect_timeout(&target, timeout)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    let request = format!("GET {path} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes())?;
    let mut seen = Vec::new();
    stream.take(64 * 1024).read_to_end(&mut seen)?;
    Ok(seen)
}

/// The hex identity after `owner_identity` in the store's description of a
/// database (`"owner_identity":{"__identity__":"0x<hex>"}`), without the `0x`.
pub fn parse_database_owner(body: &str) -> Option<String> {
    let after = &body[body.find("owner_identity")?..];
    let hex = &after[after.find("0x")? + 2..];
    let end = hex
        .find(|c: char| !c.is_ascii_hexdigit())
        .unwrap_or(hex.len());
    (end > 0).then(|| hex[..end].to_ascii_lowercase())
}

/// The identity in `spacetime login show`'s `You are logged in as <hex>`.
pub fn parse_login_identity(output: &str) -> Option<String> {
    let rest = output.split("logged in as").nth(1)?;
    let word = rest.split_whitespace().next()?;
    let word = word.strip_prefix("0x").unwrap_or(word);
    (!word.is_empty() && word.chars().all(|c| c.is_ascii_hexdigit()))
        .then(|| word.to_ascii_lowercase())
}

/// Whether an HTTP reply head is what the store's HTTP layer produces for a
/// ping: an empty body and the CORS headers it adds to every answer. Another
/// server's bare 200 has neither, so it is not adopted as a store.
fn has_store_signature(head: &str) -> bool {
    let head = head.to_ascii_lowercase();
    head.contains("\ncontent-length: 0") && head.contains("\naccess-control-allow-origin:")
}

/// What answers on `address` (`host:port`), deciding within `timeout`. A store
/// is something that answers `GET /v1/ping` with an empty HTTP 200 carrying
/// the store's CORS headers; any other answer is something else.
pub fn probe_address(address: &str, timeout: Duration) -> ManagedAddressState {
    match http_get(address, "/v1/ping", timeout) {
        HttpReply::NotListening => ManagedAddressState::NothingListening,
        HttpReply::StoreOk => ManagedAddressState::StoreAnswering,
        HttpReply::Status(_) | HttpReply::NotHttp => ManagedAddressState::HeldBySomethingElse,
    }
}

/// The CLI half of the `ManagedStoreHost` contract.
pub trait ManagedStorePorts: Send + Sync {
    /// The `host:port` every other port acts on, and the one the first
    /// connection goes to (`startup.allium`: `OneManagedStoreAddress`).
    fn managed_address(&self) -> String;
    fn probe_managed_address(&self) -> ManagedAddressState;
    /// Start detached, and return once it serves HTTP or the start timeout
    /// passes. `Err` carries the store's own failure message.
    fn start_managed_store(&self) -> Result<(), String>;
    /// Whether the store holds [`MANAGED_DATABASE_NAME`] at all.
    fn managed_database_exists(&self) -> bool;
    /// The identity that owns [`MANAGED_DATABASE_NAME`], hex without a `0x`
    /// prefix; `None` when the database is absent or the store does not say.
    fn managed_database_owner(&self) -> Option<String>;
    /// The identity the `spacetime` CLI is logged in as, hex; `None` when it
    /// cannot say.
    fn cli_identity(&self) -> Option<String>;
    fn publish_embedded_module(&self) -> ModulePublishOutcome;
    /// Record the CLI login as the store's publisher, as
    /// [`SpacetimeCliPublisher::claim_store_owner`] does; a store that already
    /// has one counts as done. Best-effort: a failure is logged, not returned.
    /// Run on a bring-up that did not publish, so a claim that failed after
    /// the publish is retried (`spacetime-seed.allium`).
    fn claim_store_owner(&self);
    /// True when it stopped within the stop timeout.
    fn stop_managed_store(&self) -> bool;
    /// Like [`Self::stop_managed_store`] but for the store this board spawned
    /// only: it never looks at the port, so another board's store there is
    /// left alone. True when it stopped within the stop timeout.
    fn stop_spawned_store(&self) -> bool;
    /// Whether the store's log records a failed commit-log write since this
    /// board took the store on. Reads the log only.
    fn managed_store_failed_to_save(&self) -> bool;

    /// Serialise publish-and-record across launches that share the store's
    /// data directory. Held by the orchestrator from before the publish until
    /// the hash is recorded. `Err` says why it could not be taken.
    fn lock_publish(&self) -> Result<PublishLock, String>;
}

/// Where the published module's hash is kept.
pub trait ModuleHashRecord: Send + Sync {
    /// `Ok(None)` when nothing is recorded; `Err` when a record exists and
    /// cannot be read.
    fn recorded_module_hash(&self) -> Result<Option<String>, String>;
    /// True when the record was kept.
    fn record_module_hash(&self, hash: &str) -> bool;
}

/// [`ModuleHashRecord`] as [`MODULE_HASH_FILE`] in the managed store's data
/// directory.
pub struct FileModuleHashRecord {
    path: PathBuf,
}

impl FileModuleHashRecord {
    pub fn in_data_dir(data_dir: &Path) -> Self {
        Self {
            path: data_dir.join(MODULE_HASH_FILE),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl ModuleHashRecord for FileModuleHashRecord {
    fn recorded_module_hash(&self) -> Result<Option<String>, String> {
        match std::fs::read_to_string(&self.path) {
            Ok(text) => {
                let hash = text.trim();
                Ok((!hash.is_empty()).then(|| hash.to_string()))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!(
                "could not read the module hash record {}: {e}",
                self.path.display()
            )),
        }
    }

    fn record_module_hash(&self, hash: &str) -> bool {
        let write = || -> std::io::Result<()> {
            if let Some(dir) = self.path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            atomic_write(&self.path, format!("{hash}\n").as_bytes())
        };
        match write() {
            Ok(()) => true,
            Err(e) => {
                tracing::warn!("could not record the managed module hash: {e}");
                false
            }
        }
    }
}

/// `spacetime publish` of the embedded module, through [`ProcessRunner`].
pub struct SpacetimeCliPublisher {
    runner: Arc<dyn ProcessRunner>,
    wasm_path: PathBuf,
    server: String,
    config_path: Option<PathBuf>,
}

// A 401 needs HTTP context unless it is the entire response. A line number
// or a port in a different publish error can also contain those digits.
static LOGIN_TOKEN_REJECTED: LazyLock<regex::Regex> = LazyLock::new(|| {
    crate::patterns::hardcoded_regex(
        r"(?ix)
            \bInvalidSignature\b
          | ^401$
          | \b401\s+Unauthorized\b
          | \b(?:HTTP(?:/[0-9.]+)?|status(?:\s+code)?)[\s:=]+401\b",
    )
});

impl SpacetimeCliPublisher {
    pub fn new(runner: Arc<dyn ProcessRunner>, wasm_path: impl Into<PathBuf>) -> Self {
        Self {
            runner,
            wasm_path: wasm_path.into(),
            server: format!("http://{MANAGED_STORE_ADDRESS}"),
            config_path: None,
        }
    }

    /// Publish to `server` (a URL) instead of [`MANAGED_STORE_ADDRESS`].
    pub fn with_server(mut self, server: impl Into<String>) -> Self {
        self.server = server.into();
        self
    }

    /// Run the CLI against this config file instead of the operator's own.
    pub fn with_config_path(mut self, config_path: impl Into<PathBuf>) -> Self {
        self.config_path = Some(config_path.into());
        self
    }

    /// Publish `wasm_path` to [`MANAGED_DATABASE_NAME`] on the managed store,
    /// never with an option that clears data (`PublishingNeverClearsData`).
    ///
    /// `--delete-data=never` is the load-bearing flag: without it a schema
    /// change the store cannot automigrate is "resolved" by dropping the
    /// database. It takes an optional value, so it must be attached with `=`
    /// (`--delete-data never` would name a database called `never`). `-y`
    /// skips the confirmation prompts, which have nobody to answer them.
    pub fn publish(&self) -> ModulePublishOutcome {
        let wasm = self.wasm_path.display().to_string();
        let mut argv: Vec<String> = Vec::new();
        if let Some(config) = &self.config_path {
            argv.push(format!("--config-path={}", config.display()));
        }
        argv.extend(
            [
                "publish",
                "-b",
                &wasm,
                "-s",
                &self.server,
                "-y",
                "--delete-data=never",
                MANAGED_DATABASE_NAME,
            ]
            .map(String::from),
        );
        let args: Vec<&str> = argv.iter().map(String::as_str).collect();
        match self
            .runner
            .run_with_timeout("spacetime", &args, PUBLISH_TIMEOUT)
        {
            Err(e) => ModulePublishOutcome::PublishFailed {
                error: format!("{e:#}"),
            },
            Ok(output) if output.status.success() => ModulePublishOutcome::Published,
            Ok(output) => {
                let error = String::from_utf8_lossy(&output.stderr).trim().to_string();
                let error = if error.is_empty() {
                    String::from_utf8_lossy(&output.stdout).trim().to_string()
                } else {
                    error
                };
                if error.to_lowercase().contains("manual migration") {
                    ModulePublishOutcome::NeedsManualMigration { error }
                } else if LOGIN_TOKEN_REJECTED.is_match(&error) {
                    ModulePublishOutcome::LoginTokenRejected { error }
                } else {
                    ModulePublishOutcome::PublishFailed { error }
                }
            }
        }
    }
}

impl SpacetimeCliPublisher {
    /// Record the CLI login as the store's publisher, for a store published
    /// before the module recorded one (`spacetime-seed.allium: Operator`).
    ///
    /// Run as the same login, straight after [`Self::publish`], so the
    /// publisher is the identity that owns the database. A store that already
    /// has a publisher refuses the call; that is the wanted end state, so it is
    /// `Ok`. Any other failure is returned for the caller to report.
    pub fn claim_store_owner(&self) -> Result<(), String> {
        let mut argv: Vec<String> = Vec::new();
        if let Some(config) = &self.config_path {
            argv.push(format!("--config-path={}", config.display()));
        }
        argv.extend(
            [
                "call",
                "-s",
                &self.server,
                "-y",
                MANAGED_DATABASE_NAME,
                "claim_store_owner",
            ]
            .map(String::from),
        );
        let args: Vec<&str> = argv.iter().map(String::as_str).collect();
        // Bounded: a store that accepts connections but stalls on reducers must
        // not hang startup. A timeout is an `Err`, reported as a warning.
        match self
            .runner
            .run_with_timeout("spacetime", &args, SUBPROCESS_TIMEOUT)
        {
            Err(e) => Err(format!("{e:#}")),
            Ok(output) if output.status.success() => Ok(()),
            Ok(output) => {
                let text = format!(
                    "{}{}",
                    String::from_utf8_lossy(&output.stderr),
                    String::from_utf8_lossy(&output.stdout)
                );
                if text.contains("already has a recorded publisher") {
                    Ok(())
                } else {
                    Err(text.trim().to_string())
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// The real ports
// ---------------------------------------------------------------------------

/// How the store process is started. The seam that lets the start and stop
/// paths run against a stand-in process.
pub trait StoreSpawner: Send + Sync {
    fn spawn(&self, address: &str, data_dir: &Path, log_path: &Path) -> std::io::Result<Child>;

    /// Whether the process listening on `address` is in the process group
    /// `group`, which the child `spawn` started leads. A port picked by
    /// bind-and-drop can be taken by another store before the child binds it,
    /// and an old store can still hold it; either would answer in its place.
    /// `Err` says why it cannot tell.
    fn listener_is_ours(&self, address: &str, group: u32) -> Result<bool, String>;
}

/// The pids listening on `address`'s port: `ss` names them on Linux, `lsof`
/// where there is no `ss`. `Ok`, possibly empty, once either has answered;
/// `Err` names both tools and what each said when neither could.
pub fn listener_pids(runner: &dyn ProcessRunner, address: &str) -> Result<Vec<u32>, String> {
    let port = address.rsplit(':').next().unwrap_or(address);
    let filter = format!("sport = :{port}");
    let ss_failure = match runner.run_with_timeout("ss", &["-ltnpH", &filter], HELPER_TIMEOUT) {
        Ok(out) if out.status.success() => {
            let pids = parse_ss_pids(&String::from_utf8_lossy(&out.stdout));
            if !pids.is_empty() {
                return Ok(pids);
            }
            None
        }
        Ok(out) => Some(format!("exited with {}", out.status)),
        Err(e) => Some(format!("{e:#}")),
    };
    let target = format!("-iTCP:{port}");
    let lsof = runner.run_with_timeout("lsof", &["-t", &target, "-sTCP:LISTEN"], HELPER_TIMEOUT);
    let lsof_failure = match lsof {
        // `lsof` exits 1 when nothing matches.
        Ok(out) if out.status.success() || out.status.code() == Some(1) => {
            return Ok(parse_lsof_pids(&String::from_utf8_lossy(&out.stdout)));
        }
        Ok(out) => format!("exited with {}", out.status),
        Err(e) => format!("{e:#}"),
    };
    match ss_failure {
        None => Ok(Vec::new()),
        Some(ss) => Err(format!(
            "neither `ss` ({ss}) nor `lsof` ({lsof_failure}) could list port {port}"
        )),
    }
}

/// The process group `pid` is in, from `ps`; `None` when `ps` cannot say.
pub fn process_group_of(runner: &dyn ProcessRunner, pid: u32) -> Option<u32> {
    #[expect(
        clippy::disallowed_methods,
        reason = "a failed helper answers None, the caller's \"unknown\""
    )]
    let out = runner
        .run_with_timeout(
            "ps",
            &["-o", "pgid=", "-p", &pid.to_string()],
            HELPER_TIMEOUT,
        )
        .ok()?;
    if !out.status.success() {
        return None;
    }
    #[expect(
        clippy::disallowed_methods,
        reason = "a parser: an input that does not parse answers None, which is this function's result"
    )]
    String::from_utf8_lossy(&out.stdout).trim().parse().ok()
}

/// Whether any of the listener `pids` is in `group`. `Err` when the pids
/// could not be found, or no pid is in `group` and one's group could not be
/// read: a listener that cannot be placed is never counted as ours or as
/// somebody else's.
pub fn listener_in_group(
    pids: Result<Vec<u32>, String>,
    group: u32,
    group_of: impl Fn(u32) -> Option<u32>,
) -> Result<bool, String> {
    let pids = pids?;
    if pids.is_empty() {
        return Err("neither `ss` nor `lsof` named the process listening there".to_string());
    }
    let mut unplaced = Vec::new();
    for pid in pids {
        match group_of(pid) {
            Some(g) if g == group => return Ok(true),
            Some(_) => {}
            None => unplaced.push(pid),
        }
    }
    if unplaced.is_empty() {
        Ok(false)
    } else {
        Err(format!(
            "`ps` could not say which process group listener {unplaced:?} is in"
        ))
    }
}

/// `spacetime start --listen-addr=<address> --data-dir=<dir> --non-interactive`,
/// detached: its own process group, so a signal aimed at the board's terminal
/// or foreground group (closing the pane, detaching tmux) never reaches it, and
/// stdio pointed at a log file rather than the TUI's terminal.
pub struct SpacetimeStartSpawner {
    config_path: Option<PathBuf>,
    key_dir: Option<PathBuf>,
}

impl SpacetimeStartSpawner {
    pub fn new() -> Self {
        Self {
            config_path: None,
            key_dir: None,
        }
    }

    /// Sign with the JWT key pair in `dir` (created there when absent)
    /// instead of the operator's `~/.config/spacetime/id_ecdsa`, which
    /// `spacetime start` falls back to.
    #[cfg(test)]
    pub fn with_key_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.key_dir = Some(dir.into());
        self
    }

    /// Run the CLI against this config file instead of the operator's own.
    pub fn with_config_path(mut self, config_path: impl Into<PathBuf>) -> Self {
        self.config_path = Some(config_path.into());
        self
    }

    /// The command, unspawned, so its argv can be asserted.
    pub fn command(&self, address: &str, data_dir: &Path) -> Command {
        let mut command = Command::new("spacetime");
        if let Some(config) = &self.config_path {
            command.arg(format!("--config-path={}", config.display()));
        }
        command
            .arg("start")
            .arg(format!("--listen-addr={address}"))
            .arg(format!("--data-dir={}", data_dir.display()));
        if let Some(keys) = &self.key_dir {
            command
                .arg(format!(
                    "--jwt-priv-key-path={}",
                    keys.join("id_ecdsa").display()
                ))
                .arg(format!(
                    "--jwt-pub-key-path={}",
                    keys.join("id_ecdsa.pub").display()
                ));
        }
        command.arg("--non-interactive");
        command
    }
}

impl Default for SpacetimeStartSpawner {
    fn default() -> Self {
        Self::new()
    }
}

impl StoreSpawner for SpacetimeStartSpawner {
    fn spawn(&self, address: &str, data_dir: &Path, log_path: &Path) -> std::io::Result<Child> {
        use std::os::unix::process::CommandExt;

        std::fs::create_dir_all(data_dir)?;
        if let Some(dir) = log_path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log_path)?;
        let mut command = self.command(address, data_dir);
        command
            .stdin(Stdio::null())
            .stdout(log.try_clone()?)
            .stderr(log)
            .process_group(0);
        command.spawn()
    }

    fn listener_is_ours(&self, address: &str, group: u32) -> Result<bool, String> {
        let runner = crate::process::RealProcessRunner::default();
        listener_in_group(listener_pids(&runner, address), group, |pid| {
            process_group_of(&runner, pid)
        })
    }
}

/// Where the managed store lives on disk.
#[derive(Debug, Clone)]
pub struct ManagedStoreLayout {
    /// `host:port` the store listens on.
    pub address: String,
    /// The store's `--data-dir`, which also holds the module hash record and
    /// the extracted module.
    pub data_dir: PathBuf,
    /// Where the store's stdout and stderr go.
    pub log_path: PathBuf,
}

impl ManagedStoreLayout {
    /// The layout a real launch uses: the fixed [`MANAGED_STORE_ADDRESS`], the
    /// store's data under `store_data_dir`, its log beside `log_dir`'s
    /// `app.log`.
    pub fn for_launch(store_data_dir: PathBuf, log_dir: &Path) -> Self {
        Self {
            address: MANAGED_STORE_ADDRESS.to_string(),
            data_dir: store_data_dir,
            log_path: log_dir.join("managed-store.log"),
        }
    }
}

/// How long one probe or request may take while waiting on the store.
const PROBE_TIMEOUT: Duration = Duration::from_millis(500);
/// Gap between polls while waiting for the store to start or stop. Only a
/// store that is not there yet pays it.
const POLL_STEP: Duration = Duration::from_millis(50);
/// The file, in the store's data directory, the extracted module is written to
/// for `spacetime publish -b`.
const EXTRACTED_MODULE_FILE: &str = "dispatch_module.wasm";

/// The real [`ManagedStorePorts`].
pub struct SpacetimeManagedStore {
    runner: Arc<dyn ProcessRunner>,
    spawner: Arc<dyn StoreSpawner>,
    layout: ManagedStoreLayout,
    wasm: &'static [u8],
    config_path: Option<PathBuf>,
    start_timeout: Duration,
    stop_timeout: Duration,
    /// The store this board spawned, if it spawned one.
    child: Mutex<Option<Child>>,
    /// How much of the store's log was already written when this board took
    /// the store on (or last started it). Only what follows is read for a
    /// failure, so a failure an earlier restart already answered is not
    /// answered again.
    log_mark: Mutex<u64>,
}

impl SpacetimeManagedStore {
    pub fn new(
        runner: Arc<dyn ProcessRunner>,
        spawner: Arc<dyn StoreSpawner>,
        layout: ManagedStoreLayout,
        wasm: &'static [u8],
    ) -> Self {
        #[expect(
            clippy::disallowed_methods,
            reason = "a store log that does not exist yet is read from its start"
        )]
        let log_mark = std::fs::metadata(&layout.log_path).map_or(0, |m| m.len());
        Self {
            runner,
            spawner,
            layout,
            wasm,
            config_path: None,
            start_timeout: MANAGED_STORE_START_TIMEOUT,
            stop_timeout: MANAGED_STORE_STOP_TIMEOUT,
            child: Mutex::new(None),
            log_mark: Mutex::new(log_mark),
        }
    }

    /// Publish with the CLI against this config file instead of the operator's.
    pub fn with_config_path(mut self, config_path: impl Into<PathBuf>) -> Self {
        self.config_path = Some(config_path.into());
        self
    }

    #[cfg(test)]
    pub fn with_timeouts(mut self, start: Duration, stop: Duration) -> Self {
        self.start_timeout = start;
        self.stop_timeout = stop;
        self
    }

    fn signal(&self, signal: &str, pid: u32) -> bool {
        self.kill(&[signal, &pid.to_string()]) == Some(true)
    }

    /// `signal` to every process in the group `pgid` leads. The spawner puts
    /// the store in its own group, so this reaches a server the `spacetime`
    /// wrapper forked.
    fn signal_group(&self, signal: &str, pgid: u32) -> bool {
        self.kill(&[signal, "--", &format!("-{pgid}")]) == Some(true)
    }

    /// Whether `pid` is alive: `kill -0` succeeding says yes, failing says
    /// no. `None` when `kill` could not be run or timed out.
    fn alive(&self, pid: u32) -> Option<bool> {
        self.kill(&["-0", &pid.to_string()])
    }

    /// [`Self::alive`] for any process in the group `pgid` leads.
    fn group_alive(&self, pgid: u32) -> Option<bool> {
        self.kill(&["-0", "--", &format!("-{pgid}")])
    }

    /// `kill` with `args`: whether it succeeded, `None` when it could not be
    /// run or timed out.
    fn kill(&self, args: &[&str]) -> Option<bool> {
        #[expect(
            clippy::disallowed_methods,
            reason = "a kill that could not run did not succeed, which is what None-to-false says"
        )]
        self.runner
            .run_with_timeout("kill", args, HELPER_TIMEOUT)
            .ok()
            .map(|out| out.status.success())
    }
}

/// The pids in `ss -ltnp` output: every `pid=<n>` of the `users:(...)` column.
pub fn parse_ss_pids(output: &str) -> Vec<u32> {
    let mut pids = Vec::new();
    for part in output.split("pid=").skip(1) {
        let digits: String = part.chars().take_while(char::is_ascii_digit).collect();
        if let Ok(pid) = digits.parse::<u32>() {
            if !pids.contains(&pid) {
                pids.push(pid);
            }
        }
    }
    pids
}

/// The pids in `lsof -t` output: one per line.
pub fn parse_lsof_pids(output: &str) -> Vec<u32> {
    let mut pids: Vec<u32> = Vec::new();
    #[expect(
        clippy::disallowed_methods,
        reason = "lsof prints a header and other lines that are not pids"
    )]
    for pid in output.lines().filter_map(|l| l.trim().parse::<u32>().ok()) {
        if !pids.contains(&pid) {
            pids.push(pid);
        }
    }
    pids
}

impl SpacetimeManagedStore {
    /// The CLI publisher aimed at this store, with the operator's config path.
    fn cli_publisher(&self, wasm_path: std::path::PathBuf) -> SpacetimeCliPublisher {
        let mut publisher = SpacetimeCliPublisher::new(self.runner.clone(), wasm_path)
            .with_server(format!("http://{}", self.layout.address));
        if let Some(config) = &self.config_path {
            publisher = publisher.with_config_path(config);
        }
        publisher
    }
}

impl ManagedStorePorts for SpacetimeManagedStore {
    fn managed_address(&self) -> String {
        self.layout.address.clone()
    }
    fn probe_managed_address(&self) -> ManagedAddressState {
        probe_address(&self.layout.address, PROBE_TIMEOUT)
    }

    fn start_managed_store(&self) -> Result<(), String> {
        #[expect(
            clippy::disallowed_methods,
            reason = "a store log that does not exist yet is read from its start"
        )]
        let mark = std::fs::metadata(&self.layout.log_path).map_or(0, |m| m.len());
        *self.log_mark.lock_unpoisoned() = mark;
        let child = self
            .spawner
            .spawn(
                &self.layout.address,
                &self.layout.data_dir,
                &self.layout.log_path,
            )
            .map_err(|e| format!("could not run `spacetime start`: {e}"))?;
        // The spawner makes the child the leader of its own group.
        let group = child.id();
        // Tracked from the moment it exists, so a store that then misses the
        // deadline is still stopped.
        *self.child.lock_unpoisoned() = Some(child);

        let deadline = Instant::now() + self.start_timeout;
        loop {
            // The answer only counts while our own child is alive: another
            // board's store on the port would otherwise pass for ours.
            let answering = probe_address(&self.layout.address, PROBE_TIMEOUT)
                == ManagedAddressState::StoreAnswering;
            if let Some(child) = self.child.lock_unpoisoned().as_mut() {
                if let Ok(Some(status)) = child.try_wait() {
                    return Err(format!(
                        "`spacetime start` exited with {status} (see {})",
                        self.layout.log_path.display()
                    ));
                }
            }
            // And only when the listener is ours: an old store that still
            // holds the port answers before our child has failed to bind it.
            if answering {
                match self.spawner.listener_is_ours(&self.layout.address, group) {
                    Ok(true) => return Ok(()),
                    Ok(false) => {}
                    Err(why) => {
                        return Err(format!(
                            "a store answers on {}, but whether it is the one this board \
                             started cannot be told: {why}",
                            self.layout.address
                        ))
                    }
                }
            }
            if Instant::now() >= deadline {
                return Err(format!(
                    "did not serve HTTP within {}s (see {})",
                    self.start_timeout.as_secs(),
                    self.layout.log_path.display()
                ));
            }
            std::thread::sleep(POLL_STEP);
        }
    }

    fn managed_database_exists(&self) -> bool {
        let path = format!("/v1/database/{MANAGED_DATABASE_NAME}");
        matches!(
            http_get(&self.layout.address, &path, PROBE_TIMEOUT),
            HttpReply::Status(200) | HttpReply::StoreOk
        )
    }

    fn managed_database_owner(&self) -> Option<String> {
        let path = format!("/v1/database/{MANAGED_DATABASE_NAME}");
        let body = http_get_body(&self.layout.address, &path, PROBE_TIMEOUT)?;
        parse_database_owner(&body)
    }

    fn cli_identity(&self) -> Option<String> {
        let mut argv: Vec<String> = Vec::new();
        if let Some(config) = &self.config_path {
            argv.push(format!("--config-path={}", config.display()));
        }
        argv.extend(["login", "show"].map(String::from));
        let args: Vec<&str> = argv.iter().map(String::as_str).collect();
        #[expect(
            clippy::disallowed_methods,
            reason = "a failed spacetime call answers None, the caller's \"unknown\""
        )]
        let output = self
            .runner
            .run_with_timeout("spacetime", &args, SUBPROCESS_TIMEOUT)
            .ok()?;
        if !output.status.success() {
            return None;
        }
        parse_login_identity(&String::from_utf8_lossy(&output.stdout))
    }

    fn claim_store_owner(&self) {
        let wasm_path = self.layout.data_dir.join(EXTRACTED_MODULE_FILE);
        if let Err(e) = self.cli_publisher(wasm_path).claim_store_owner() {
            tracing::warn!("could not record the store's publisher: {e}");
        }
    }

    fn publish_embedded_module(&self) -> ModulePublishOutcome {
        // A file of this process's own: another launch's publish never reads
        // bytes this one is still writing.
        let wasm_path = self
            .layout
            .data_dir
            .join(format!("dispatch_module.{}.wasm", std::process::id()));
        let written = std::fs::create_dir_all(&self.layout.data_dir)
            .and_then(|()| atomic_write(&wasm_path, self.wasm));
        if let Err(e) = written {
            return ModulePublishOutcome::PublishFailed {
                error: format!("could not write the module to {}: {e}", wasm_path.display()),
            };
        }
        let publisher = self.cli_publisher(wasm_path.clone());
        let outcome = publisher.publish();
        #[expect(
            clippy::let_underscore_must_use,
            reason = "the publish outcome is the result worth reporting; a leftover module file is harmless"
        )]
        let _ = std::fs::remove_file(&wasm_path);
        if outcome == ModulePublishOutcome::Published {
            // A store published before the module recorded its publisher has
            // none, and `dispatch store import` would be refused. Not fatal:
            // only a restore needs it.
            if let Err(e) = publisher.claim_store_owner() {
                tracing::warn!("could not record the store's publisher: {e}");
            }
        }
        outcome
    }

    fn lock_publish(&self) -> Result<PublishLock, String> {
        let path = self.layout.data_dir.join(PUBLISH_LOCK_FILE);
        std::fs::create_dir_all(&self.layout.data_dir).map_err(|e| {
            format!(
                "could not create {} for the publish lock: {e}",
                self.layout.data_dir.display()
            )
        })?;
        // Bring-up runs before the board takes the screen, so stderr is still
        // the operator's terminal.
        PublishLock::acquire(&path, PUBLISH_TIMEOUT, |waited| {
            let line = if waited.is_zero() {
                format!(
                    "Waiting for another dispatch launch to finish publishing to the local \
                     store (lock {}, up to {}s)...",
                    path.display(),
                    PUBLISH_TIMEOUT.as_secs()
                )
            } else {
                format!(
                    "Still waiting for the publish lock ({}s of {}s)...",
                    waited.as_secs(),
                    PUBLISH_TIMEOUT.as_secs()
                )
            };
            tracing::info!("{line}");
            eprintln!("{line}");
        })
        .map_err(|e| e.to_string())
    }

    fn managed_store_failed_to_save(&self) -> bool {
        use std::io::{Seek, SeekFrom};
        let mut mark = self.log_mark.lock_unpoisoned();
        let Ok(mut file) = std::fs::File::open(&self.layout.log_path) else {
            return false;
        };
        #[expect(
            clippy::disallowed_methods,
            reason = "an unreadable length reads the log from its start, which only rereads lines"
        )]
        let len = file.metadata().map_or(0, |m| m.len());
        // A log shorter than the mark was replaced: read it from the start.
        let from = if len < *mark { 0 } else { *mark };
        let mut fresh = Vec::new();
        if file.seek(SeekFrom::Start(from)).is_err() || file.read_to_end(&mut fresh).is_err() {
            return false;
        }
        *mark = from + fresh.len() as u64;
        String::from_utf8_lossy(&fresh).contains(COMMITLOG_FAILURE_MARKER)
    }

    /// SIGTERM to the store this board spawned and to whatever else listens on
    /// its port (an adopted store, or the real server behind a wrapper), then
    /// wait -- bounded by the stop timeout -- for all of them to be gone. The
    /// CLI has no stop command.
    fn stop_managed_store(&self) -> bool {
        self.stop(true)
    }

    /// SIGTERM to the store this board spawned and to nothing else.
    fn stop_spawned_store(&self) -> bool {
        self.stop(false)
    }
}

impl SpacetimeManagedStore {
    fn stop(&self, scan_port: bool) -> bool {
        let mut tracked = self.child.lock_unpoisoned().take();
        let (mut pids, unlisted) =
            match scan_port.then(|| listener_pids(&*self.runner, &self.layout.address)) {
                Some(Ok(pids)) => (pids, None),
                Some(Err(why)) => (Vec::new(), Some(why)),
                None => (Vec::new(), None),
            };
        if let Some(child) = &tracked {
            if !pids.contains(&child.id()) {
                pids.push(child.id());
            }
        }
        // The group the spawner made leads with the child's pid. A group
        // signal reaches a server the wrapper forked; a child outside its own
        // group (a stand-in) falls back to the single pid.
        let mut grouped = None;
        for pid in &pids {
            if tracked.as_ref().map(Child::id) == Some(*pid) {
                if self.signal_group("-TERM", *pid) {
                    grouped = Some(*pid);
                } else {
                    self.signal("-TERM", *pid);
                }
            } else {
                self.signal("-TERM", *pid);
            }
        }

        let gone = if self.wait_gone(&mut tracked, &pids, grouped, self.stop_timeout) {
            true
        } else {
            let own_pid = tracked.as_ref().map(Child::id);
            for pid in &pids {
                if Some(*pid) == own_pid && grouped == Some(*pid) {
                    self.signal_group("-KILL", *pid);
                } else {
                    self.signal("-KILL", *pid);
                }
            }
            self.wait_gone(&mut tracked, &pids, grouped, MANAGED_STORE_KILL_GRACE)
        };
        if let Some(why) = &unlisted {
            tracing::warn!("could not tell what listens on the managed store's port: {why}");
        }
        gone && unlisted.is_none()
    }

    /// Poll until the child, the group it leads and the other `pids` are all
    /// known to be gone, for at most `within`. A process whose liveness
    /// cannot be read counts as still there.
    fn wait_gone(
        &self,
        tracked: &mut Option<Child>,
        pids: &[u32],
        grouped: Option<u32>,
        within: Duration,
    ) -> bool {
        let deadline = Instant::now() + within;
        loop {
            // Our own child is reaped rather than probed: a zombie still
            // answers `kill -0`.
            let child_gone = match tracked.as_mut() {
                Some(child) => matches!(child.try_wait(), Ok(Some(_)) | Err(_)),
                None => true,
            };
            let own_pid = tracked.as_ref().map(Child::id);
            let others_gone = pids
                .iter()
                .filter(|pid| Some(**pid) != own_pid)
                .all(|pid| self.alive(*pid) == Some(false));
            let group_gone = grouped.is_none_or(|pgid| self.group_alive(pgid) == Some(false));
            if child_gone && others_gone && group_gone {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(POLL_STEP);
        }
    }
}

const PUBLISH_LOCK_FILE: &str = "publish.lock";

const PUBLISH_LOCK_NOTICE_STEP: Duration = Duration::from_secs(30);

/// An exclusive advisory lock on a file, released when dropped (or when the
/// process dies).
pub struct PublishLock {
    _file: std::fs::File,
}

/// Why [`PublishLock::acquire`] could not take the lock.
#[derive(Debug)]
pub enum PublishLockError {
    /// The lock file could not be opened or created.
    Open {
        path: PathBuf,
        error: std::io::Error,
    },
    /// Another launch still held it when the wait ran out.
    Held { path: PathBuf, waited: Duration },
    /// `flock` failed for a reason other than the lock being held.
    Lock {
        path: PathBuf,
        error: std::io::Error,
    },
}

impl std::fmt::Display for PublishLockError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Open { path, error } => {
                write!(
                    f,
                    "could not open the publish lock {}: {error}",
                    path.display()
                )
            }
            Self::Held { path, waited } => write!(
                f,
                "another launch has held the publish lock {} for {}s",
                path.display(),
                waited.as_secs()
            ),
            Self::Lock { path, error } => {
                write!(
                    f,
                    "could not lock the publish lock {}: {error}",
                    path.display()
                )
            }
        }
    }
}

impl PublishLock {
    /// Take the lock on `path`, polling until `timeout`; `on_wait` gets how
    /// long the wait has run.
    pub fn acquire(
        path: &Path,
        timeout: Duration,
        mut on_wait: impl FnMut(Duration),
    ) -> Result<Self, PublishLockError> {
        use std::os::unix::io::AsRawFd;
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(path)
            .map_err(|error| PublishLockError::Open {
                path: path.to_path_buf(),
                error,
            })?;
        let started = Instant::now();
        let deadline = started + timeout;
        let mut next_notice = Duration::ZERO;
        loop {
            // SAFETY: `file` owns a valid open descriptor for the whole call.
            if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
                return Ok(Self { _file: file });
            }
            let error = std::io::Error::last_os_error();
            match error.kind() {
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted => {}
                _ => {
                    return Err(PublishLockError::Lock {
                        path: path.to_path_buf(),
                        error,
                    })
                }
            }
            let now = Instant::now();
            if now - started >= next_notice {
                on_wait(next_notice);
                next_notice += PUBLISH_LOCK_NOTICE_STEP;
            }
            if now >= deadline {
                return Err(PublishLockError::Held {
                    path: path.to_path_buf(),
                    waited: timeout,
                });
            }
            std::thread::sleep(POLL_STEP);
        }
    }
}

/// Write `bytes` to `path` through a temporary file of this process's own and
/// a rename, so a reader never sees a half-written file.
fn atomic_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_default();
    let tmp = path.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        #[expect(
            clippy::let_underscore_must_use,
            reason = "the rename error is the one returned"
        )]
        let _ = std::fs::remove_file(&tmp);
    })
}

// ---------------------------------------------------------------------------
// The orchestrator
// ---------------------------------------------------------------------------

/// Who runs a bring-up, which decides what an abort inside it stops.
#[derive(Clone, Copy)]
enum Holder {
    /// A board: every managed store it takes on is its own to stop.
    Board,
    /// `dispatch store import`: only a store it started is its own.
    Import,
}

/// The orchestrator: `BringUpTheManagedStoreOnceTheHostFileIsRead` through
/// `StopTheManagedStoreWhenStartupAborts`.
pub struct ManagedStore {
    ports: Arc<dyn ManagedStorePorts>,
    hashes: Arc<dyn ModuleHashRecord>,
    embedded_hash: String,
    held: AtomicBool,
    /// Set when `bring_up` started the store itself, not when it adopted one.
    spawned: AtomicBool,
    /// The first stop's result, so an abort inside `bring_up` followed by the
    /// exit path (or a signal racing a quit) stops the store once and every
    /// later call reports that same result.
    stopped: OnceLock<bool>,
    /// Held by a health restart for its stop and start, and by every stop, so
    /// an exit that lands mid-restart waits for the new store and stops it.
    restart: Mutex<()>,
}

impl ManagedStore {
    pub fn new(
        ports: Arc<dyn ManagedStorePorts>,
        hashes: Arc<dyn ModuleHashRecord>,
        embedded_hash: impl Into<String>,
    ) -> Self {
        Self {
            ports,
            hashes,
            embedded_hash: embedded_hash.into(),
            held: AtomicBool::new(false),
            spawned: AtomicBool::new(false),
            stopped: OnceLock::new(),
            restart: Mutex::new(()),
        }
    }

    /// The store a real launch runs: `spacetime start` in `store_data_dir`, its
    /// log beside `log_dir`'s `app.log`, the module hash recorded in the same
    /// data directory, and [`EMBEDDED_MODULE`] as the module.
    pub fn for_launch(store_data_dir: PathBuf, log_dir: &Path) -> Self {
        let layout = ManagedStoreLayout::for_launch(store_data_dir, log_dir);
        let hashes = Arc::new(FileModuleHashRecord::in_data_dir(&layout.data_dir));
        let ports = SpacetimeManagedStore::new(
            Arc::new(crate::process::RealProcessRunner::default()),
            Arc::new(SpacetimeStartSpawner::new()),
            layout,
            EMBEDDED_MODULE,
        );
        Self::new(Arc::new(ports), hashes, embedded_module_hash())
    }

    fn stop_once(&self, stop: impl FnOnce() -> bool) -> bool {
        let _restart = self.restart.lock_unpoisoned();
        *self.stopped.get_or_init(|| {
            let in_time = stop();
            if !in_time {
                tracing::warn!(
                    "the managed store could not be confirmed stopped and may still be running"
                );
            }
            in_time
        })
    }

    /// Probe, adopt or start, check the module, publish if needed. Every abort
    /// it returns has already stopped a store this board holds.
    pub fn bring_up(&self) -> Result<ManagedStoreReady, StartupAbort> {
        self.bring_up_as(Holder::Board)
    }

    /// [`Self::bring_up`] for `dispatch store import`
    /// (`startup.allium`: `ImportBringsUpTheManagedStore`): an abort stops
    /// only a store the import started, never one it adopted, which a board
    /// may be using.
    pub fn bring_up_for_import(&self) -> Result<ManagedStoreReady, StartupAbort> {
        self.bring_up_as(Holder::Import)
    }

    /// `StopTheManagedStoreWhenStartupAborts` for an abort inside bring-up
    /// after a publish was sent. Before one, only `stop_spawned_on_exit`.
    fn stop_after_publish_abort(&self, holder: Holder) -> bool {
        match holder {
            Holder::Board => self.stop_once(|| self.ports.stop_managed_store()),
            Holder::Import => self.stop_spawned_on_exit(),
        }
    }

    fn bring_up_as(&self, holder: Holder) -> Result<ManagedStoreReady, StartupAbort> {
        let address = self.ports.managed_address();
        match address_action(self.ports.probe_managed_address(), &address) {
            AddressAction::Abort(abort) => return Err(abort),
            // Held only once this launch publishes to it or chooses it: an
            // exit before then leaves it running.
            AddressAction::Adopt => {}
            AddressAction::Start => {
                // Held from the moment the start is attempted: a store that
                // launched and then missed the deadline must not come up
                // unowned a moment after the abort.
                self.held.store(true, Ordering::SeqCst);
                self.spawned.store(true, Ordering::SeqCst);
                if let Err(reason) = self.ports.start_managed_store() {
                    // Only the child this board just spawned: the port may be
                    // held by another board's healthy store.
                    let stopped = self.stop_once(|| self.ports.stop_spawned_store());
                    return Err(StartupAbort::ManagedStoreDidNotStart { reason, stopped });
                }
            }
        }

        // `AbortWhenTheCliDoesNotOwnTheManagedDatabase`: on every launch, so a
        // changed login is noticed before the publish that would fail on it.
        if let (Some(owner), Some(cli)) = (
            self.ports.managed_database_owner(),
            self.ports.cli_identity(),
        ) {
            if owner != cli {
                self.stop_spawned_on_exit();
                return Err(StartupAbort::ManagedDatabaseNotOwned { cli, owner });
            }
        }

        if !self.publish_if_due(holder)? {
            // No publish this launch, so nothing claimed: a claim that failed
            // after an earlier publish is retried here. Idempotent: "already
            // recorded" is success.
            self.ports.claim_store_owner();
        }
        self.held.store(true, Ordering::SeqCst);
        Ok(ManagedStoreReady {
            server: format!("http://{address}"),
            database: MANAGED_DATABASE_NAME.to_string(),
        })
    }

    /// Whether the store must be published to, from the hash record and,
    /// only when the hash would otherwise say "current", the database: a
    /// differing hash publishes regardless.
    fn publish_due(&self) -> Result<bool, String> {
        let recorded = self.hashes.recorded_module_hash()?;
        let database_exists = recorded.as_deref() != Some(self.embedded_hash.as_str())
            || self.ports.managed_database_exists();
        Ok(
            module_action(recorded.as_deref(), &self.embedded_hash, database_exists)
                == ModuleAction::Publish,
        )
    }

    /// Publish and record the embedded module when the store needs it, under
    /// the publish lock. `Ok(true)` when it published.
    fn publish_if_due(&self, holder: Holder) -> Result<bool, StartupAbort> {
        let abort = |reason: String| {
            self.stop_spawned_on_exit();
            StartupAbort::ModulePublishFailed { reason }
        };
        if !self.publish_due().map_err(abort)? {
            return Ok(false);
        }
        // Held until the hash is recorded: two launches never interleave a
        // publish with the other's record.
        let _publish_lock = self.ports.lock_publish().map_err(abort)?;
        // Again under the lock: the launch that held it may have published.
        if !self.publish_due().map_err(abort)? {
            return Ok(false);
        }
        self.held.store(true, Ordering::SeqCst);
        let outcome = self.ports.publish_embedded_module();
        if let Err(abort) = after_publish(&outcome) {
            self.stop_after_publish_abort(holder);
            return Err(abort);
        }
        // A hash names only a module the store runs, so it is recorded after
        // the publish was accepted. A record that cannot be kept costs the
        // next launch one redundant publish.
        if !self.hashes.record_module_hash(&self.embedded_hash) {
            tracing::warn!("the managed module hash could not be recorded");
        }
        Ok(true)
    }

    /// `RestartTheManagedStoreWhenItStopsSaving`. A store this board does not
    /// hold is never looked at. Blocks for up to the stop and start timeouts
    /// when it restarts, so call it off the async threads.
    pub fn check_health(&self) -> HealthOutcome {
        // A store the exit has already stopped is no longer this board's to
        // check: the health watcher can run once more after the stop, and a
        // restart then would leave a store nobody holds.
        if self.stopped.get().is_some() {
            return HealthOutcome::Healthy;
        }
        if !self.held_by_this_board() || !self.ports.managed_store_failed_to_save() {
            return HealthOutcome::Healthy;
        }
        let _restart = self.restart.lock_unpoisoned();
        // Again under the lock: an exit may have stopped the store between
        // the check above and here, and a start now would leave a store
        // nobody holds.
        if self.stopped.get().is_some() {
            return HealthOutcome::Healthy;
        }
        if !self.ports.stop_managed_store() {
            // The old store may still hold the port and answer, so a start
            // could not be told from it: leave it alone and say so.
            return HealthOutcome::RestartFailed(
                "the old managed store could not be confirmed stopped and may still be running; \
                 restart it by hand"
                    .to_string(),
            );
        }
        match self.ports.start_managed_store() {
            Ok(()) => HealthOutcome::Restarted,
            Err(reason) => HealthOutcome::RestartFailed(reason),
        }
    }

    /// `managed_store_held_by_this_board`.
    pub fn held_by_this_board(&self) -> bool {
        self.held.load(Ordering::SeqCst)
    }

    /// `StopTheManagedStoreWhenTheBoardExits`. Stops only a held store;
    /// returns whether a stop was attempted and completed in time (`true`
    /// when nothing was held).
    pub fn stop_on_exit(&self) -> bool {
        if !self.held_by_this_board() {
            return true;
        }
        self.stop_once(|| self.ports.stop_managed_store())
    }

    /// `CloseTheStoreConnectionWhenTheBoardExits`, then
    /// `StopTheManagedStoreWhenTheBoardExits`: `close` releases the board's
    /// own connection, and the stop follows once it finishes or `bound`
    /// passes, whichever is first. Returns what [`Self::stop_on_exit`] does.
    pub async fn stop_on_exit_after_closing(
        self: &Arc<Self>,
        close: impl std::future::Future<Output = ()>,
        bound: Duration,
    ) -> bool {
        if !self.held_by_this_board() {
            return true;
        }
        if tokio::time::timeout(bound, close).await.is_err() {
            tracing::info!(
                "the store connection did not close within {bound:?}; stopping the store anyway"
            );
        }
        let store = Arc::clone(self);
        crate::app_log::join_logged(
            tokio::task::spawn_blocking(move || store.stop_on_exit()),
            "managed store stop on exit",
        )
        .await
        .unwrap_or(false)
    }

    /// The import's exit (`ImportBringsUpTheManagedStore`): stops a store
    /// `bring_up` started and leaves an adopted one running, since a board may
    /// be using it. Returns whether a stop completed in time (`true` when
    /// nothing was started).
    pub fn stop_spawned_on_exit(&self) -> bool {
        if !self.spawned.load(Ordering::SeqCst) {
            return true;
        }
        self.stop_once(|| self.ports.stop_spawned_store())
    }

    /// `StopTheManagedStoreWhenStartupAborts`, for an abort discovered after
    /// `bring_up` (the first connection failing, say). Stops a held store and
    /// hands the reason back.
    pub fn abort_startup(&self, reason: StartupAbort) -> StartupAbort {
        self.stop_on_exit();
        reason
    }
}
