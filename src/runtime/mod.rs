use crate::notify::notify;
use crate::unpoisoned::Unpoisoned;
use anyhow::Result;
use crossterm::event::Event;
use std::os::fd::AsFd;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::time::interval;

/// Interval between TUI tick events (captures tmux output, checks staleness, etc.).
const TICK_INTERVAL: Duration = Duration::from_secs(2);

/// Sleep duration when the input thread is paused (e.g. while an editor is open).
const INPUT_PAUSE_SLEEP: Duration = Duration::from_millis(100);

/// Poll timeout for crossterm input events.
const EVENT_POLL_INTERVAL: Duration = Duration::from_millis(50);

/// How long shutdown waits for the split-pane restore a quit issued before
/// abandoning it. Matches `config.quit_restore_timeout` in
/// `docs/specs/split-pane.allium`.
const QUIT_RESTORE_TIMEOUT: Duration = Duration::from_secs(2);

/// Name used for the TUI's tmux window (visible in tmux status bar).
/// The board's own tmux window name. One definition, shared with the launch
/// path that retires it — see [`crate::startup::BOARD_WINDOW_NAME`].
const TUI_WINDOW_NAME: TmuxWindow = crate::startup::BOARD_WINDOW_NAME;

mod prefix_keys;
pub use prefix_keys::{
    bind_prefix_keys, jump_back_command, unbind_prefix_keys, BoundPrefixKeys, PrefixKeys,
};
#[cfg(test)]
pub(crate) use prefix_keys::{AGENT_TREE_TOGGLE_COMMAND, AGENT_TREE_TOGGLE_KEY, JUMP_BACK_KEY};

use crate::embeddings::EmbeddingService;
use crate::models::{PaneId, TaskId, TmuxWindow, WorkPackageId};
use crate::process::{ProcessRunner, RealProcessRunner};
use crate::service::FieldUpdate;
use crate::store::{RepoConfigRead, TaskRead};
use crate::store_connection::{on_store_connected, StoreParts};
use crate::tui::{
    self, App, Command, EpicFoldState, Message, SectionFoldState, COLLAPSED_EPICS_KEY,
    COLLAPSED_SECTIONS_KEY, HIDDEN_PACKAGES_KEY,
};
use crate::{dispatch, mcp, models, store, tmux};

/// Fold `(repo_path, branch)` pairs (as returned by `list_all_base_branches`,
/// ordered by `last_used DESC`) into a per-repo history map, preserving
/// recency order within each repo's `Vec`.
pub(super) fn group_base_branches_by_repo(
    pairs: Vec<(String, String)>,
) -> std::collections::HashMap<String, Vec<String>> {
    let mut map: std::collections::HashMap<String, Vec<String>> = std::collections::HashMap::new();
    for (repo, branch) in pairs {
        map.entry(repo).or_default().push(branch);
    }
    map
}

/// Publish the store address on the board's own tmux session, under the
/// board's own variable (`BOARD_STORE_ENV`, never the operator's
/// `DISPATCH_SPACETIME_SERVER`, which `dispatch tui` reads: task #28729), so the
/// processes the board starts there — agent windows, the agent-tree and diff
/// panes, a `dispatch` command an agent runs — reach the same store without
/// being told. Best-effort like the rest of the tmux setup: a process that
/// does not inherit it falls back to the managed store's address
/// (`startup::store_server_or_managed`), which is where a board without a named
/// store keeps its own. Skipped when the session is unknown, since an
/// empty target would land on whichever session tmux picks.
fn publish_store_server(session: &str, server: &str, runner: &dyn ProcessRunner) {
    if session.is_empty() {
        return;
    }
    if let Err(e) =
        tmux::set_session_environment(session, crate::startup::BOARD_STORE_ENV, server, runner)
    {
        tracing::warn!("could not publish the store address on the tmux session: {e:#}");
    }
}

/// Publish the port the board serves on, beside the store address, so the
/// companion panes it starts ask this board rather than the default port
/// (`PaneRenderersAskTheBoard`). Best-effort, like the store address.
fn publish_board_port(session: &str, port: u16, runner: &dyn ProcessRunner) {
    if session.is_empty() {
        return;
    }
    if let Err(e) =
        tmux::set_session_environment(session, "DISPATCH_PORT", &port.to_string(), runner)
    {
        tracing::warn!("could not publish the board port on the tmux session: {e:#}");
    }
}

/// Publish the data directory the board runs on, under a variable
/// `dispatch tui` never reads (`BOARD_DATA_DIR_ENV`), so the companion panes
/// and the toggle command load their keys and write their log there. Best-effort.
fn publish_board_data_dir(session: &str, data_dir: &Path, runner: &dyn ProcessRunner) {
    if session.is_empty() {
        return;
    }
    if let Err(e) = tmux::set_session_environment(
        session,
        crate::startup::BOARD_DATA_DIR_ENV,
        &data_dir.to_string_lossy(),
        runner,
    ) {
        tracing::warn!("could not publish the data directory on the tmux session: {e:#}");
    }
}

/// Set up tmux for the TUI: rename the current window and bind Prefix+Space
/// to jump back to the TUI window.
/// `session` and `self_pane` are read by the caller rather than here: the
/// session comes from the probe `run_tui` already makes, and reading
/// `$TMUX_PANE` here would leave every test at the mercy of an environment the
/// harness shares across threads.
fn setup_tmux_for_tui(
    session: &str,
    self_pane: Option<&PaneId>,
    keys: &PrefixKeys,
    runner: &dyn ProcessRunner,
) -> (BoundPrefixKeys, Vec<String>) {
    let mut errors = Vec::new();
    // The rename must target this process's own pane, and only that. Every
    // fallback resolves to the session's *active* pane instead — `-t ""` and
    // an untargeted `display-message` alike (`tmux::self_pane_id`) — so without `$TMUX_PANE`
    // the choice is between renaming the wrong window and renaming none. The
    // name assigned here is the one the next launch retires by, so a wrong
    // rename is worse than none; and both window-creating paths already pass
    // `-n`, which leaves this path rare.
    //
    // The keybindings below are session-wide and do not depend on the pane, so
    // they are set either way.
    if let Some(target) = self_pane {
        // Scoped to this session, not the whole server: the board's window name
        // is unique per session (startup.allium's `config.board_window_name`),
        // so a `TUI` window in a session dispatch does not own must not stop
        // this board adopting the name — a board that never adopts it is one
        // the next launch in this session retires nothing of, starting a rival
        // beside it. The helper leaves a name the window already carries alone.
        match tmux::rename_window_in_session(session, target.as_str(), &TUI_WINDOW_NAME, runner) {
            Err(e) => errors.push(format!(
                "Could not rename this window to \"{}\", the name the next launch finds this board by: {e:#}.",
                TUI_WINDOW_NAME.as_str()
            )),
            Ok(()) => {
                if let Err(e) = tmux::mark_board_window(target, runner) {
                    errors.push(format!(
                        "Could not mark this window as the board's, so the next launch will refuse to replace it: {e:#}."
                    ));
                }
            }
        }
    } else {
        tracing::warn!("no $TMUX_PANE: leaving this window's name alone");
    }
    let (bound, bind_errors) = bind_prefix_keys(keys, runner);
    errors.extend(bind_errors);
    (bound, errors)
}

/// What the board undoes in tmux when it exits: the keys it bound and the
/// name its window had before it was renamed.
#[derive(Clone)]
pub(super) struct TmuxTeardown {
    pub(super) session: String,
    pub(super) self_pane: Option<PaneId>,
    pub(super) original_window_name: Option<TmuxWindow>,
    pub(super) prefix_keys: BoundPrefixKeys,
}

impl TmuxTeardown {
    fn run(&self, runner: &dyn ProcessRunner) {
        teardown_tmux_for_tui(
            &self.session,
            self.self_pane.as_ref(),
            self.original_window_name.as_ref(),
            &self.prefix_keys,
            runner,
        );
    }
}

/// The board's tmux teardown once it has wired tmux. Its lock is held across
/// the wiring, so a signalled exit never runs while the board is half wired.
pub(super) type TmuxWiredSlot = std::sync::Mutex<Option<TmuxTeardown>>;

/// The signalled exit's tmux teardown (`startup.allium`:
/// `ASignalledBoardRunsItsExit`), only once the board has wired tmux, so a
/// board signalled while starting leaves another board's bindings alone.
pub(super) fn tear_down_tmux_on_termination(wired: &TmuxWiredSlot, runner: &dyn ProcessRunner) {
    if let Some(teardown) = wired.lock_unpoisoned().as_ref() {
        teardown.run(runner);
    }
}

/// `OneExitPerBoard`: run `wire` and store its teardown, unless an exit has
/// already been claimed. `None` means the board is exiting and wired nothing.
fn wire_tmux_unless_exiting(
    claim: &OnceLock<ExitCause>,
    wired: &TmuxWiredSlot,
    wire: impl FnOnce() -> TmuxWiring,
) -> Option<TmuxWiring> {
    let mut slot = wired.lock_unpoisoned();
    if claim.get().is_some() {
        return None;
    }
    let wiring = wire();
    *slot = Some(wiring.teardown.clone());
    Some(wiring)
}

/// Tear down tmux TUI state: unbind the keys and restore the original window
/// name, unless a pinned agent still shares the window.
fn teardown_tmux_for_tui(
    session: &str,
    self_pane: Option<&PaneId>,
    original_name: Option<&TmuxWindow>,
    keys: &BoundPrefixKeys,
    runner: &dyn ProcessRunner,
) {
    unbind_prefix_keys(keys, runner);
    // Targets this board's own pane, like the outbound rename. A lookup of
    // the name `TUI` is server-wide: with two boards in two sessions it
    // fails on the duplicate, or renames the other board's window. Without
    // `$TMUX_PANE` there is no safe target, and nothing was renamed or marked.
    let Some(pane) = self_pane else {
        if original_name.is_some() {
            tracing::warn!("no $TMUX_PANE: not restoring this window's name");
        }
        return;
    };
    if original_name == Some(&TUI_WINDOW_NAME) {
        tracing::debug!("this window was created for the board: it stays the board's");
        return;
    }
    match tmux::panes_with_home_in_window_of(pane, runner) {
        Ok(panes) if panes.iter().all(|(_, home)| home.is_none()) => {
            clear_board_window_mark(pane, runner);
            let restored =
                original_name.is_some_and(|name| restore_window_name(session, pane, name, runner));
            if !restored {
                hand_window_name_back_to_tmux(pane, runner);
            }
        }
        Ok(_) => {
            tracing::debug!("a pinned agent shares this window: it stays TUI for the next launch");
        }
        Err(e) if tmux::is_no_server_error(&e) => {
            tracing::debug!("this window's name and mark went with the tmux server: {e:#}");
        }
        Err(e) => {
            clear_board_window_mark(pane, runner);
            tracing::warn!(
                "leaving this window named TUI without the board's mark: its panes could not be listed: {e:#}"
            );
        }
    }
}

/// Clear the board's mark from its window before giving the window up.
fn clear_board_window_mark(pane: &PaneId, runner: &dyn ProcessRunner) {
    match tmux::clear_board_window_mark(pane, runner) {
        Ok(()) => {}
        Err(e) if tmux::is_no_server_error(&e) => {
            tracing::debug!("this window's mark went with the tmux server: {e:#}");
        }
        Err(e) => tracing::warn!("could not clear the board's mark from this window: {e:#}"),
    }
}

/// Put back the name this board's window had before it was renamed to TUI.
/// `false` only when the window is still there under the name TUI.
fn restore_window_name(
    session: &str,
    pane: &PaneId,
    name: &TmuxWindow,
    runner: &dyn ProcessRunner,
) -> bool {
    match tmux::rename_window_in_session(session, pane.as_str(), name, runner) {
        Ok(()) => true,
        Err(e) if tmux::is_no_server_error(&e) => {
            tracing::debug!("this window's name {name} went with the tmux server: {e:#}");
            true
        }
        Err(e) if matches!(tmux::pane_exists(pane, runner), Ok(false)) => {
            tracing::debug!(
                "not restoring this window's name {name}: this board's pane is gone: {e:#}"
            );
            true
        }
        Err(e) => {
            tracing::warn!("could not restore this window's name: {name}: {e:#}");
            false
        }
    }
}

/// The window keeps no name TUI without the board's mark: tmux names it.
fn hand_window_name_back_to_tmux(pane: &PaneId, runner: &dyn ProcessRunner) {
    if let Err(e) = tmux::hand_window_name_back_to_tmux(pane, runner) {
        tracing::warn!("could not hand this window's name back to tmux: {e:#}");
    }
}

// ---------------------------------------------------------------------------
// Bootstrap — composition root for TuiRuntime startup
// ---------------------------------------------------------------------------

/// The `$HOME`-derived locations TUI startup needs, resolved once by
/// [`StartupPaths::resolve`] and then passed around.
///
/// Startup never looks these up itself: it is handed them. That is what keeps
/// a run which is not the operator's own session — a test booting the runtime
/// above all — off the operator's real configuration, with no lookup left
/// inside `bootstrap` to reach it. See docs/specs/startup.allium:
/// OperatorConfigurationLocations, `SettingsLocationIsAnExplicitStartupInput`.
///
/// The same shape, and the same reason, as `setup::SetupPaths` and
/// `setup::UninstallPaths`.
pub struct StartupPaths {
    /// Claude Code's configuration directory (`~/.claude`), holding the
    /// dispatch-owned statusLine settings file and dispatch's own plugin. The
    /// startup configuration check is handed it via [`StartupPaths::setup_paths`];
    /// nothing downstream looks it up again.
    claude_dir: std::path::PathBuf,
    /// Claude Code's trust store (`~/.claude.json`), read and written by the
    /// trust-gated dispatch arms via `TuiRuntime::claude_json_path`.
    claude_json_path: std::path::PathBuf,
    /// The operator's tmux configuration file (`~/.tmux.conf`), which the
    /// startup configuration check edits (the focus-events line).
    tmux_conf_path: std::path::PathBuf,
    /// The machine-wide budget snapshot (`<default data dir>/rate-limits.json`),
    /// written by the decorator and read by the budget indicator. Resolved here
    /// with the rest, so nothing downstream composes it from the working
    /// directory.
    budget_snapshot_path: std::path::PathBuf,
    /// The operator's home directory, for expanding and shortening `~` in
    /// paths the board handles.
    home: std::path::PathBuf,
    /// The managed store's data directory, the same for every `--data-dir`.
    managed_store_dir: std::path::PathBuf,
    /// The operator's rules folder for orchestrators
    /// (`orchestrator-rules.allium: FolderComesFromTheEnvironment`).
    orchestrator_rules: std::path::PathBuf,
}

impl StartupPaths {
    /// Resolve the real `$HOME`-derived locations used in production. The one
    /// call site is `src/main.rs`; everything downstream takes the resolved
    /// struct.
    ///
    /// The home directory is read once here — the outermost edge of the flow —
    /// and both locations are composed from that one reading, so they cannot
    /// disagree about whether it was available. See docs/specs/startup.allium:
    /// `AnUnavailableHomeDirectoryIsAFailureNotAPath`.
    pub fn resolve() -> Result<Self> {
        let home = crate::setup::home_dir()?;
        Ok(Self {
            claude_dir: crate::setup::claude_dir_in(&home),
            claude_json_path: crate::setup::user_global_config_path_in(&home),
            tmux_conf_path: crate::tmux::tmux_conf_path_in(&home),
            budget_snapshot_path: crate::budget_snapshot_path()?,
            managed_store_dir: crate::default_data_dir()?.join("spacetime"),
            orchestrator_rules: crate::dispatch::orchestrator_rules_folder(
                crate::env::env_var(crate::dispatch::ORCHESTRATOR_RULES_ENV_VAR).as_deref(),
                &home,
            ),
            home,
        })
    }

    /// The configuration locations the startup drift check reads and writes,
    /// composed from the two this struct was handed plus the two that are fixed
    /// per machine rather than per configuration directory.
    ///
    /// This is what keeps `SettingsLocationIsAnExplicitStartupInput` true now
    /// that the settings file is written by the drift check rather than by
    /// `bootstrap`: the check is *handed* the directory too, through the same
    /// one resolved set, and goes looking for none of it. A run that is not the
    /// operator's session is handed locations of its own and so cannot reach
    /// theirs.
    pub fn setup_paths(&self) -> crate::setup::SetupPaths {
        crate::setup::SetupPaths::under(
            &self.home,
            &self.claude_dir,
            &self.claude_json_path,
            &self.tmux_conf_path,
            &self.budget_snapshot_path,
        )
    }
}

/// What the composition root (`TuiRuntime::bootstrap`) starts from. A new
/// startup input is a field here, so it reaches every step of the root
/// without changing a signature.
struct BootstrapInputs<'a> {
    /// The directory the operator named with `--data-dir`.
    data_dir: &'a Path,
    /// The MCP port to claim; `0` lets the OS choose.
    port: u16,
    paths: &'a StartupPaths,
    target: StoreTarget,
    /// The store's wiring. Production passes [`StoreParts::build`]; the tests
    /// pass a stand-in over the in-memory reducers, whose connector accepts
    /// without a server, so the startup wiring runs without one.
    build_store: fn(&Path, &str) -> StoreParts,
    accept_store_switch: bool,
}

/// Everything built by `TuiRuntime::bootstrap` that `run_tui` needs after
/// the composition root returns.
struct Bootstrap {
    /// The store the board connected to: the one named, or the managed
    /// store's address once it was brought up.
    store_server: String,
    /// The connection to it, which every exit releases before it stops a
    /// managed store.
    connector: Arc<dyn crate::sync::StoreConnector>,
    app: App,
    runtime: TuiRuntime,
    mcp_notify_rx: mpsc::UnboundedReceiver<crate::board_event::BoardEvent>,
    msg_rx: mpsc::UnboundedReceiver<Message>,
}

/// The host identity read at launch, on a blocking thread.
///
/// ONE read of the host identity: the board needs its own host id and the
/// writer needs it for the claim. The abort is the strict one on purpose —
/// a board that cannot read its own identity must not draw.
///
/// Mint (or read back) this install's Host identity — see
/// host.allium: MintHostIdentity. A failure here is NOT best-effort:
/// it aborts the launch (startup.allium:
/// AbortWhenTheHostIdentityStoreIsUnusable) rather than leaving
/// `local_host_id` empty and drawing anyway. Tolerating it does not
/// degrade, it corrupts — the store's dispatch claim applies
/// `is_locally_owned`'s two arms (nobody holds this task, or this
/// machine does), and an undetermined identity fails only the second
/// arm, so the claim still succeeds on every never-dispatched task —
/// exactly the ones a first dispatch acts on. A worktree then gets
/// provisioned while the host stamp is skipped for want of an id: a
/// silent, durable violation of core.allium's `HostTracksWorktree`. A
/// board that cannot read its own host file at startup is not
/// going to stay useful either way, so this fails loudly here instead.
async fn read_launch_identity(data_dir: &Path) -> Result<(String, Option<String>)> {
    let dir = data_dir.to_path_buf();
    let identity =
        tokio::task::spawn_blocking(move || crate::host_file::resolve_for_launch(&dir)).await??;
    Ok((identity.host_id, identity.label))
}

/// What starts once the first connection answers: seed and provision the feed
/// epics, backfill embeddings, and serve agents.
async fn start_services_after_connect(
    database: &Arc<store::Store>,
    emb_svc: Arc<EmbeddingService>,
    mcp_listener: tokio::net::TcpListener,
    mcp_deps: mcp::McpDeps,
    services: crate::service::Services,
    mcp_notify_tx: mpsc::UnboundedSender<crate::board_event::BoardEvent>,
) {
    // Provision the managed feed-epic tree from the reviews/CVE config. It
    // creates shared rows, which needs the identity settled just above
    // (sync.allium: CreatesRequireASettledIdentity) — which is why it runs
    // here rather than when the database opens. Idempotent and best-effort:
    // a failure here must not block startup.
    provision_managed_feeds(database).await;

    // Backfill embeddings for any learnings that were created before the model
    // was available. Fire-and-forget: partial work is retried on next startup.
    // After the connection, because the learnings it backfills are the
    // store's.
    spawn_embedding_backfill(database.clone(), emb_svc);

    // Re-save this host's repo paths that never learned their GitHub path, once
    // per start and off the command drain (`core.allium: SavedRepoPath`).
    let resave = database.clone();
    tokio::spawn(async move {
        resave.stamp_github_paths_of_this_host().await;
    });

    // Serve agents now that their reads have something to answer from.
    // The port was claimed above, before the board could take the screen;
    // a connection that arrived in between waited in the listen backlog.
    tokio::spawn(async move {
        if let Err(e) = mcp::serve_on(mcp_listener, mcp_deps, services, mcp_notify_tx).await {
            eprintln!("MCP server error: {e}");
        }
    });
}

/// Whether the input thread should leave: the board dropped the key receiver.
fn input_loop_should_stop(key_tx: &mpsc::UnboundedSender<crossterm::event::KeyEvent>) -> bool {
    key_tx.is_closed()
}

/// Read terminal events on a dedicated blocking thread. Keys go to `key_tx`;
/// resizes and focus changes become system messages on `msg_tx`. The thread
/// idles while `input_paused` is set (e.g. an external editor owns the
/// terminal) and ends when `key_tx` is closed.
fn spawn_input_thread(
    tty: std::os::fd::OwnedFd,
    mut events: impl terminal::TerminalEvents,
    key_tx: mpsc::UnboundedSender<crossterm::event::KeyEvent>,
    msg_tx: mpsc::UnboundedSender<Message>,
    input_paused: Arc<AtomicBool>,
) {
    let back_off = |what: &str, e: &std::io::Error| {
        tracing::warn!("could not use the board's terminal: {what}: {e}");
        std::thread::sleep(EVENT_POLL_INTERVAL);
    };
    tokio::task::spawn_blocking(move || {
        let mut crossterm_may_hold_events = false;
        loop {
            // Quit drops the key receiver. Check it every pass, so the thread
            // leaves on its own instead of waiting for one more keypress.
            if input_loop_should_stop(&key_tx) {
                break;
            }
            if input_paused.load(Ordering::Relaxed) {
                std::thread::sleep(INPUT_PAUSE_SLEEP);
                continue;
            }
            // crossterm's own wait never returns on a hung-up terminal: its
            // reader retries the failing read in a loop.
            let crossterm_wait = if crossterm_may_hold_events {
                Duration::ZERO
            } else {
                match terminal::wait_for_terminal(tty.as_fd(), EVENT_POLL_INTERVAL) {
                    Ok(terminal::TerminalWait::HungUp) => {
                        tracing::info!("the board's terminal hung up; leaving");
                        notify(
                            &msg_tx,
                            Message::System(crate::tui::messages::SystemMessage::TerminalLost),
                        );
                        break;
                    }
                    Ok(terminal::TerminalWait::Ready) => EVENT_POLL_INTERVAL,
                    // Still asked: a resize reaches crossterm as a signal, not as input.
                    Ok(terminal::TerminalWait::Quiet) => Duration::ZERO,
                    Err(e) => {
                        back_off("wait", &e);
                        continue;
                    }
                }
            };
            crossterm_may_hold_events = false;
            match events.poll(crossterm_wait) {
                Ok(true) => {}
                Ok(false) => continue,
                Err(e) => {
                    back_off("poll", &e);
                    continue;
                }
            }
            // One read of the terminal can queue several events in crossterm,
            // where the terminal's own wait cannot see them.
            crossterm_may_hold_events = true;
            match events.read() {
                Ok(Event::Key(key)) if key_tx.send(key).is_err() => break,
                Ok(Event::Key(_)) => {}
                Ok(Event::Resize(..)) => {
                    notify(
                        &msg_tx,
                        Message::System(crate::tui::messages::SystemMessage::TerminalResized),
                    );
                }
                Ok(Event::FocusGained) => {
                    notify(
                        &msg_tx,
                        Message::System(crate::tui::messages::SystemMessage::FocusChanged(true)),
                    );
                }
                Ok(Event::FocusLost) => {
                    notify(
                        &msg_tx,
                        Message::System(crate::tui::messages::SystemMessage::FocusChanged(false)),
                    );
                }
                Ok(_) => {}
                // A failing read says nothing about queued events; the next
                // pass waits on the terminal, which is what sees a hang-up.
                Err(e) => {
                    crossterm_may_hold_events = false;
                    back_off("read", &e);
                }
            }
        }
    });
}

// ---------------------------------------------------------------------------
// run_tui — entry point for the TUI mode
// ---------------------------------------------------------------------------

/// `paths` carries the operator's `$HOME`-derived locations, resolved by the
/// caller — see [`StartupPaths`].
pub async fn run_tui(
    data_dir: &Path,
    port: u16,
    paths: &StartupPaths,
    spacetime_server: Option<String>,
    accept_store_switch: bool,
) -> Result<()> {
    // Defence in depth. `src/main.rs` puts the process inside a session before
    // this is reached, so on the real path this never fires — but the board's
    // tmux work (window naming, keybindings, agent panes) is meaningless
    // without one, and a future caller that skips the handoff should be told
    // rather than half-work. Shares the launch path's predicate so the two
    // cannot disagree about what "inside tmux" means.
    if !crate::startup::inside_tmux_session() {
        anyhow::bail!("dispatch tui must be run inside a tmux session (TMUX is not set)");
    }

    // Which store this launch uses. `src/main.rs` already ran this check on the
    // operator's own terminal before the tmux handoff; it is repeated here
    // because this process is the one that owns a managed store -- the
    // re-exec'd board, the only process that draws and so the only one whose
    // exit can stop it (`BringUpTheManagedStoreOnceTheHostIsNamed`). The
    // process that hands off to tmux never gets this far, so exactly one
    // process starts a store.
    let target = select_store_target(
        data_dir,
        &paths.managed_store_dir,
        spacetime_server,
        crate::spacetime::managed_store::spacetime_cli_on_path,
    )?;
    // Every way out of this function from here on -- a quit, an early `?`, a
    // panic unwinding -- drops this, which stops a managed store this board
    // holds (`StopTheManagedStoreWhenTheBoardExits`).
    let store_connection = Arc::new(OnceLock::new());
    let _store_guard = ManagedStoreGuard::new(target.managed().cloned(), store_connection.clone());
    // A record left by an earlier named board must not outlive this managed
    // launch, and a named board's own record goes when this function does.
    forget_stale_store_record_for(&target, data_dir);
    let _record_guard = StoreRecordGuard::for_target(&target, data_dir);
    let tmux_wired = Arc::new(TmuxWiredSlot::default());
    let exit_claim: ExitClaim = Arc::new(OnceLock::new());
    let terminal_slot = TerminalSlot::default();
    clean_up_on_termination(
        exit_claim.clone(),
        SignalledExit {
            store: target.managed().cloned(),
            record_db: target.is_named().then(|| data_dir.to_path_buf()),
            tmux: tmux_wired.clone(),
            store_connection: store_connection.clone(),
            runner: Arc::new(RealProcessRunner::default()),
        },
        terminal_slot.clone(),
    );
    let bootstrapped = TuiRuntime::bootstrap(BootstrapInputs {
        data_dir,
        port,
        paths,
        target: target.clone(),
        build_store: StoreParts::build,
        accept_store_switch,
    })
    .await;
    let Bootstrap {
        store_server: server,
        connector,
        mut app,
        mut runtime,
        mut mcp_notify_rx,
        mut msg_rx,
    } = match bootstrapped {
        Ok(bootstrap) => bootstrap,
        // `StopTheManagedStoreWhenStartupAborts`: the abort keeps its reason.
        Err(e) => {
            if !claim_exit(&exit_claim, ExitCause::StartupAborted) {
                return std::future::pending().await;
            }
            return Err(abort_managed_startup(target.managed(), e));
        }
    };
    #[expect(
        clippy::let_underscore_must_use,
        reason = "set only here, once per run, so it never already holds a value"
    )]
    let _ = store_connection.set(connector);

    let take = || {
        let input_tty = terminal::input_terminal()?;
        let input_thread_tty = input_tty.try_clone()?;
        Ok((enter_tui_terminal()?, input_tty, input_thread_tty))
    };
    let (mut terminal, input_tty, input_thread_tty) = match take_terminal(&terminal_slot, take) {
        Ok(Some(taken)) => taken,
        // `OneExitPerBoard`: the signalled exit has run and ends the process.
        Ok(None) => return std::future::pending().await,
        // `OneExitPerBoard`: the drop guards run this exit, so it claims it.
        Err(e) => {
            if !claim_exit(&exit_claim, ExitCause::StartupAborted) {
                return std::future::pending().await;
            }
            return Err(e);
        }
    };
    let tmux_runner = runtime.runner.clone();
    let (prefix_keys, key_problems) = PrefixKeys::from_table(app.key_table());
    let Some(mut tmux_wiring) = wire_tmux_unless_exiting(&exit_claim, &tmux_wired, || {
        wire_tmux_for_tui(
            &server,
            port,
            data_dir,
            &prefix_keys,
            tmux::self_pane_id(),
            &*tmux_runner,
        )
    }) else {
        return std::future::pending().await;
    };
    let setup_errors: Vec<String> = key_problems
        .into_iter()
        .chain(std::mem::take(&mut tmux_wiring.setup_errors))
        .collect();
    if !setup_errors.is_empty() {
        let error = setup_errors.join(" ");
        tracing::warn!("tmux setup: {error}");
        notify(
            &runtime.msg_tx,
            Message::System(crate::tui::messages::SystemMessage::Error(error)),
        );
    }

    // Create two channels:
    //    - key_rx: raw crossterm KeyEvents from the blocking poll thread
    //    - msg_rx: higher-level Messages (e.g. from dispatch results)
    let (key_tx, mut key_rx) = mpsc::unbounded_channel::<crossterm::event::KeyEvent>();

    // crossterm::event::poll/read are blocking; run them in a dedicated thread
    // so they don't block the async runtime. The thread can be paused (e.g. when
    // opening an external editor) via the input_paused flag.
    let input_paused = Arc::new(AtomicBool::new(false));
    spawn_input_thread(
        input_thread_tty,
        terminal::CrosstermEvents,
        key_tx,
        runtime.msg_tx.clone(),
        input_paused,
    );
    if let Some(store) = target.managed() {
        watch_managed_store(store.clone(), runtime.msg_tx.clone());
    }

    // Tick interval (2 seconds)
    let mut tick_interval = interval(TICK_INTERVAL);

    tracing::info!(port, db = %data_dir.display(), "TUI started, MCP server on port {port}");

    let result = run_loop(
        &mut app,
        &mut *terminal,
        &mut key_rx,
        &mut msg_rx,
        &mut mcp_notify_rx,
        &mut tick_interval,
        &mut runtime,
    )
    .await;
    let result = terminal::excuse_a_lost_terminal(result, input_tty.as_fd());

    // `OneExitPerBoard`: a signal caught first owns the exit and ends the
    // process itself.
    if !claim_exit(&exit_claim, ExitCause::Quit) {
        return std::future::pending().await;
    }

    // Before anything else touches tmux. A quit with a task pinned issued a
    // break-pane that moves a live agent's pane between windows; the board's own
    // tidying below must not interleave with it, and the process must not go
    // away while it is still running. See `QuitAwaitsSplitPaneRestore` in
    // docs/specs/split-pane.allium.
    //
    // The alternate screen is still up here, so a tmux that has stopped
    // answering leaves the last frame on screen for up to QUIT_RESTORE_TIMEOUT
    // with no feedback. Accepted: the alternative is tearing the terminal down
    // around a rearrangement that is moving a live agent.
    await_split_restores(runtime.take_split_restores(), QUIT_RESTORE_TIMEOUT).await;

    // Tear down tmux keybinding and restore the original window name.
    tmux_wiring.teardown.run(&*tmux_runner);

    // `ADeadTerminalDoesNotStopTheExit`.
    if let Err(e) = hand_back_terminal(terminal.backend_mut()) {
        tracing::debug!("could not hand the terminal back: {e:#}");
    }

    if let Some(store) = target.managed() {
        stop_managed_store_on_exit(store, store_connection).await;
    }

    // `sync.allium: StopOnAUserIdentityConflict`: the board left on its own,
    // and the reason is printed now the terminal is back. It wins over a loop
    // error, which is the less useful thing to show.
    if let Some(reason) = app.fatal_exit() {
        anyhow::bail!("{reason}");
    }
    result
}

/// What `run_tui` needs back from the tmux setup to undo it on exit.
struct TmuxWiring {
    teardown: TmuxTeardown,
    /// What tmux refused while the board set it up, for the board to show.
    setup_errors: Vec<String>,
}

/// Set up the tmux keybinding (Prefix+Space → jump back to this window) and
/// publish the store address and board port. Best-effort: failures don't
/// prevent the TUI from starting.
fn wire_tmux_for_tui(
    server: &str,
    port: u16,
    data_dir: &Path,
    keys: &PrefixKeys,
    self_pane: Option<PaneId>,
    tmux_runner: &dyn ProcessRunner,
) -> TmuxWiring {
    // One probe for the session and the window name together, rather than one
    // each: they are read for the same purpose and a window renamed between two
    // calls would be described by neither answer. See
    // `tmux::current_window_context`.
    let here = tmux::current_window_context(self_pane.as_ref(), tmux_runner);
    #[expect(
        clippy::disallowed_methods,
        reason = "the error is pushed to setup_errors below"
    )]
    let original_window_name = here
        .as_ref()
        .ok()
        .and_then(|c| TmuxWindow::parse(&c.window_name));
    #[expect(
        clippy::disallowed_methods,
        reason = "the error is pushed to setup_errors below"
    )]
    let session = here
        .as_ref()
        .map_or(String::new(), |c| c.session_name.clone());
    // A rename scoped to an unknown session has nothing to scope it.
    #[expect(
        clippy::disallowed_methods,
        reason = "the error is pushed to setup_errors below"
    )]
    let rename_pane = here.as_ref().ok().and(self_pane);
    let (prefix_keys, mut setup_errors) =
        setup_tmux_for_tui(&session, rename_pane.as_ref(), keys, tmux_runner);
    match &here {
        Ok(_) => tmux::hide_open_agent_windows(&session, tmux_runner),
        Err(e) => setup_errors.push(format!(
            "tmux would not say which session the board is in, so this window was not renamed and \
             the store address, board port and data directory were not published to it; companion \
             panes and dispatch commands started there use the default store and port: {e:#}"
        )),
    }
    publish_store_server(&session, server, tmux_runner);
    publish_board_port(&session, port, tmux_runner);
    publish_board_data_dir(&session, data_dir, tmux_runner);
    TmuxWiring {
        teardown: TmuxTeardown {
            session,
            // Only the pane this board renamed through: teardown names what setup named.
            self_pane: rename_pane,
            original_window_name,
            prefix_keys,
        },
        setup_errors,
    }
}

// ---------------------------------------------------------------------------
// Embedding backfill — run at startup to embed learnings missing vectors
// ---------------------------------------------------------------------------

/// The pending model load. Production loads the real model on a blocking
/// thread; tests have nothing to wait for.
#[cfg(not(test))]
type EmbeddingLoad = tokio::task::JoinHandle<Result<Arc<EmbeddingService>>>;
#[cfg(test)]
struct EmbeddingLoad;

/// Start loading the embedding model (blocks until loaded; may download on
/// first run). Tests bypass run_tui entirely and construct TuiRuntime
/// directly, so the real load is only reached in production.
#[cfg(not(test))]
fn start_embedding_load() -> EmbeddingLoad {
    eprintln!("Loading embedding model...");
    tokio::task::spawn_blocking(EmbeddingService::new)
}
#[cfg(test)]
fn start_embedding_load() -> EmbeddingLoad {
    EmbeddingLoad
}

/// Wait for the load [`start_embedding_load`] began.
#[cfg(not(test))]
async fn finish_embedding_load(load: EmbeddingLoad) -> Result<Arc<EmbeddingService>> {
    load.await
        .map_err(|e| anyhow::anyhow!("Embedding thread panicked: {e}"))?
        .map_err(|e| {
            anyhow::anyhow!(
                "Failed to initialise embedding model: {e}\n\
                 Clear cache with: rm -rf ~/.cache/huggingface/hub/"
            )
        })
}
#[cfg(test)]
async fn finish_embedding_load(_load: EmbeddingLoad) -> Result<Arc<EmbeddingService>> {
    Ok(EmbeddingService::new_test())
}

/// Provision the managed feed-epic tree. Idempotent and best-effort: a
/// failure is logged and never blocks startup.
async fn provision_managed_feeds(database: &Arc<store::Store>) {
    if let Err(e) = crate::service::provision_managed_feeds_from_settings(&**database).await {
        tracing::warn!("Managed feed provisioning failed: {e:#}");
    }
}

/// Fire-and-forget: partial work is retried on the next startup.
fn spawn_embedding_backfill(database: Arc<store::Store>, emb: Arc<EmbeddingService>) {
    tokio::spawn(async move {
        if let Err(e) = backfill_embeddings(database, emb).await {
            tracing::warn!("Embedding backfill failed: {e}");
        }
    });
}

/// Backfills embeddings for any learnings that have no embedding stored.
///
/// Runs at startup in a background task. Failures are logged via `tracing::warn`
/// by the caller; this function propagates errors so the caller can decide.
pub(crate) async fn backfill_embeddings(
    db: Arc<dyn crate::store::LearningStore + Send + Sync>,
    emb_svc: Arc<EmbeddingService>,
) -> Result<()> {
    use crate::embeddings::{embed_text_for_learning, serialize_embedding};

    let missing = db.list_learnings_missing_embedding().await?;
    if missing.is_empty() {
        return Ok(());
    }
    tracing::info!("Backfilling embeddings for {} learnings", missing.len());
    let texts: Vec<String> = missing
        .iter()
        .map(|l| embed_text_for_learning(l.kind, &l.summary, &l.tags, l.detail.as_deref()))
        .collect();
    let embeddings = emb_svc.embed_batch(texts).await?;
    for (learning, emb_vec) in missing.iter().zip(embeddings.iter()) {
        let emb_bytes = serialize_embedding(emb_vec);
        db.patch_learning(
            learning.id,
            &crate::store::LearningPatch::new().embedding(&emb_bytes),
        )
        .await?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// TuiRuntime — shared context for command execution
// ---------------------------------------------------------------------------

struct TuiRuntime {
    // Read-only DB handle: queries only. Task/epic mutations go through
    // `task_svc` / `epic_svc`; the module rolls up the epic chain in its own
    // transactions (`store-split.allium` S1) — calling a mutating method on `database` is a compile error. See the
    // mutation-boundary section of docs/conventions.md.
    database: Arc<dyn store::TaskReadStore>,
    /// Where the board's CARDS come from — see
    /// [`crate::store::BoardReads`] and `docs/specs/sync.allium`'s
    /// `AConnectedBoardDrawsOnlyDeliveredRows`.
    ///
    /// The same `Store` as `database`, typed for drawing: this one answers
    /// "what is on the board?" — the reads the row-change pump and the
    /// revision guard refresh — and `database` answers everything else. Both
    /// read the same subscription rows; see `crate::store::board_reads`.
    board_reads: Arc<dyn crate::store::BoardReads>,
    /// This machine's own `Host.id` — minted locally on first run, immutable
    /// afterwards (`host.allium: MintHostIdentity`). Needed by
    /// `exec_check_status_if_owned`/the feed-tick ownership check to compare
    /// against `core/PollOwner.host`, the same value the `Store` claims as.
    host_id: String,
    /// Write-capable handle reserved for the feed subsystem (the manual
    /// `exec_trigger_epic_feed` path), which upserts tasks and recalculates epic
    /// status itself — exactly like `FeedRunner`. This is the one sanctioned
    /// direct-mutation handle on the runtime; general command handlers hold only
    /// the read-only `database` above. See the mutation-boundary section of
    /// docs/conventions.md. In test builds it also backs the `#[cfg(test)]`
    /// `db_write()` accessor used to seed fixtures.
    feed_db: Arc<dyn store::TaskStore>,
    task_svc: Arc<dyn crate::service::TaskServiceApi>,
    epic_svc: Arc<dyn crate::service::EpicServiceApi>,
    work_package_svc: Arc<dyn crate::service::WorkPackageServiceApi>,
    people_svc: Arc<crate::service::PeopleService>,
    learning_svc: Arc<dyn crate::service::LearningServiceApi>,
    msg_tx: mpsc::UnboundedSender<Message>,
    runner: Arc<dyn ProcessRunner>,
    /// Holds the in-flight pop-out editor session, if any. `None` means no
    /// editor is currently open. We enforce "at most one editor at a time"
    /// by refusing to start a new one while this slot is populated.
    editor_session: Arc<std::sync::Mutex<Option<editor::EditorSession>>>,
    /// The latest editor save refused for a parse error, reopened by the next
    /// edit of the same task or epic (`tasks.allium:
    /// EditorParseErrorsRefuseTheSave`).
    kept_edit: std::sync::Mutex<Option<editor::KeptEdit>>,
    /// The keep-awake hold, while one is requested or held
    /// (docs/specs/keep-awake.allium). Dropping it releases the hold, so the
    /// runtime's own drop releases it on exit (ReleaseKeepAwakeOnExit).
    keep_awake: std::sync::Mutex<Option<crate::keep_awake::Hold>>,
    feed_runner: Option<crate::feed::FeedRunner>,
    /// The orchestrator runner (`orchestrators.allium:
    /// BoardRunsItsOrchestrators`), started beside the feed runner.
    orchestrator_host: Option<orchestrator_host::OrchestratorHost>,
    /// Asks the runner for a session and its window now (`OrchestratorKey`).
    orchestrator_opener: orchestrator_host::OrchestratorOpener,
    /// Fires the `FeedRunner`'s feed-command cache invalidation. Cloned from
    /// `feed_runner.epic_invalidate_tx()` at construction so both mutation-
    /// carrying MCP events (`Refresh` and `EpicChanged`) can reset the cache
    /// through `invalidate_feed_cache()` — keeping the runner from stranding a
    /// freshly-enabled feed behind `any_feed_cmds == Some(false)`.
    feed_invalidate_tx: Option<tokio::sync::watch::Sender<()>>,
    /// Per-epic feed-cycle claims, shared with `feed_runner` so a manual "r"
    /// refresh and an auto-poll tick serialise against each other
    /// (feeds.allium: SerialisedFeedCycle).
    ///
    /// This MUST be the same `Arc` the `FeedRunner` holds. A separate registry
    /// type-checks and compiles, and silently serialises nothing — always take
    /// it from `FeedRunner::sync_guard()`, never construct one here.
    feed_sync_guard: std::sync::Arc<crate::feed::FeedSyncGuard>,
    /// The revision the board was last refreshed at
    /// ([`crate::store::BoardReads::revision`]).
    ///
    /// `-1` is "no snapshot yet", so the first tick always refreshes; the value
    /// is otherwise a `u64` widened, and the store is `Relaxed` because this is
    /// a hint, not a lock — a lost race costs one extra refresh.
    ///
    /// **Written by the row pump too, not only by the tick.** A pushed row
    /// already redraws the whole board, so leaving the pump's read unrecorded
    /// made the next tick see a moved revision and do the same two reads again
    /// — a doubled refresh on every teammate edit, forever.
    last_change_count: Arc<AtomicI64>,
    /// Path to the budget snapshot file (`<data_dir>/rate-limits.json`), written
    /// by the statusLine hook of every dispatch-spawned Claude session. Read off
    /// the event loop by `exec_refresh_budget`. See docs/specs/dispatch.allium:
    /// TokenBudgetIndicator.
    budget_snapshot_path: std::path::PathBuf,
    /// Path the trust-gated `TaskCommand` arms (`TrustAndDispatch`,
    /// `CheckTrustAndDispatch`, `QuickDispatch`, `TrustAndQuickDispatch`) read
    /// and write via `dispatch::is_trusted_at`/`dispatch::trust_at`. Defaults
    /// to the real `$HOME/.claude.json` in production, via
    /// [`StartupPaths::resolve`]; a test overrides it with a tempfile so
    /// exercising these arms never touches the machine's actual trust store.
    claude_json_path: std::path::PathBuf,
    /// From [`StartupPaths`]; a test hands in a path of its own.
    home: std::path::PathBuf,
    /// The tmux work split-mode exits have issued and that has not yet reported
    /// back — the runtime's form of `SplitPane.restores_in_flight` in
    /// `docs/specs/split-pane.allium`. Held rather than dropped because quitting
    /// with a task pinned breaks that agent's pane back out to a standalone
    /// window, and issuing that break is not the same as completing it.
    ///
    /// A list, not one slot: exit is deliberately not gated while an exit is in
    /// flight, so a second exit can be issued while the first is still moving a
    /// pane, and keeping only the newest would quit out from under the older
    /// one.
    split_restores: std::sync::Mutex<Vec<tokio::task::JoinHandle<()>>>,
    /// This process's own pane (`$TMUX_PANE`), read once at the entry point.
    /// Split mode targets it rather than the session's active pane, which is
    /// another window's whenever the board is in the background. `None` outside
    /// tmux; split entry then falls back to the active pane.
    self_pane: Option<PaneId>,
    /// Detached tasks that serve this runtime (the row pump, the shared-store
    /// connection loop). Aborted when the runtime drops, so a dropped runtime
    /// cannot keep reconnecting behind a later launch on the same address.
    background_tasks: std::sync::Mutex<Vec<tokio::task::AbortHandle>>,
    /// Which of this host's `requested` dispatch request rows the reactor has
    /// already handed out (`dispatch_host`). Shared with the row pump, so a
    /// redelivered row is served once.
    dispatch_observer: Arc<std::sync::Mutex<crate::dispatch::DispatchRequestObserver>>,
    /// Which of this host's session request rows the reactor has already handed
    /// out, and which exit_session rows it has seen open (`session_host`).
    /// Shared with the row pump, so a redelivered row is served once.
    session_observer: Arc<std::sync::Mutex<crate::dispatch::SessionRequestObserver>>,
}

mod budget;
mod commands;
mod dispatch_host;
mod editor;
mod epics;
mod event_loop;
mod keep_awake;
mod learnings;
mod orchestrator_host;
mod orchestrator_inbox;
mod orchestrator_wake;
mod orchestrators;
mod people;
mod pr;
mod session_host;
mod settings;
mod split;
mod store_target;
mod tasks;
mod terminal;
#[cfg(test)]
mod tests;
mod work_packages;

#[cfg(test)]
use event_loop::{
    apply_loop_event, execute_commands, frame_ready, frame_wait, next_loop_event, startup_commands,
    LoopEvent, MIN_FRAME_INTERVAL,
};
use event_loop::{await_split_restores, run_loop};
#[cfg(test)]
use store_target::record_store_server_for;
use store_target::{
    abort_managed_startup, claim_exit, clean_up_on_termination, connect_to_store,
    forget_stale_store_record_for, select_store_target, stop_managed_store_on_exit,
    watch_managed_store, ExitCause, ExitClaim, ManagedStoreGuard, SignalledExit, StoreRecordGuard,
    StoreTarget,
};
use terminal::{enter_tui_terminal, hand_back_terminal, take_terminal, TerminalSlot};

impl TuiRuntime {
    fn db_error(action: &str, e: impl std::fmt::Display) -> String {
        format!("DB error {action}: {e}")
    }

    /// Test-only write handle for seeding DB fixtures directly. Backed by the
    /// feed subsystem's write handle; not available in production builds, so
    /// command handlers keep going through the services.
    #[cfg(test)]
    pub(super) fn db_write(&self) -> &Arc<dyn store::TaskStore> {
        &self.feed_db
    }

    fn send_system_error(&self, msg: impl Into<String>) {
        notify(
            &self.msg_tx,
            Message::System(crate::tui::messages::SystemMessage::Error(msg.into())),
        );
    }

    /// Build a fully-initialised runtime and its companion `App` from
    /// `inputs`. Encapsulates all startup I/O — database open, embedding
    /// model load, MCP server spawn, and settings hydration — so `run_tui` reads
    /// as a sequence of named steps rather than an inline setup blob.
    ///
    /// A managed store is brought up between the host being named and the
    /// first connection (`BringUpTheManagedStoreOnceTheHostIsNamed`).
    async fn bootstrap(inputs: BootstrapInputs<'_>) -> Result<Bootstrap> {
        let mcp_listener = claim_agent_port(inputs.port).await?;
        let data_dir = inputs.data_dir.to_path_buf();
        let (host_id, host_label) = read_launch_identity(&data_dir).await?;
        // Fixed at construction: which backing a read or write goes to cannot
        // change under a caller. Nothing connects yet — that is
        // `connect_first` below, once the host is named.
        let parts = (inputs.build_store)(&data_dir, &host_id);
        let database = parts.database.clone();

        // `data_dir` (above) is the directory the operator named with `--data-dir`:
        // the example feed epic's script lives there (seeded once the store is
        // up, below).

        // Initialise the embedding model (blocks until loaded; may download on first run).
        // Tests bypass run_tui entirely and construct TuiRuntime directly, so
        // the non-test branch is only reached in production.
        //
        // Started now and awaited after the first store connection: the two
        // are independent, so a cold start costs the slower of them rather
        // than both.
        let emb_load = start_embedding_load();

        // Spawn MCP server with notification channel.
        // Handed the operator's config location rather than looking it up — see
        // `SettingsLocationIsAnExplicitStartupInput`. This one runner backs the
        // MCP server, the feed runner and `TaskService`, so every launch path
        // gets the same answer.
        let runner: Arc<dyn ProcessRunner> = Arc::new(RealProcessRunner::with_claude_json(
            inputs.paths.claude_json_path.clone(),
        ));
        let (mcp_notify_tx, mcp_notify_rx) =
            mpsc::unbounded_channel::<crate::board_event::BoardEvent>();
        let feed_notify_tx = mcp_notify_tx.clone();

        name_the_host(host_label, &database).await?;

        // THE FIRST CONNECTION, before anything reads a shared row and before
        // the board draws. startup.allium: ConnectToTheNamedStoreOnceTheHostIsNamed,
        // BringUpTheManagedStoreOnceTheHostIsNamed
        // and AbortWhenTheStoreCannotBeReached; sync.allium:
        // OpenBoardConnection. Everything below — the tasks the board opens
        // with, the example feed epic, the managed feeds, the repo paths and
        // every setting the loaders read — is a shared row, and would read
        // nothing from a store that had not answered yet.
        let (store_server, session, registration) = connect_to_store(
            &inputs.target,
            &data_dir,
            &parts,
            inputs.accept_store_switch,
        )
        .await?;
        let sync_store: Arc<dyn crate::sync::SyncStore> = database.clone();

        let emb_svc = finish_embedding_load(emb_load).await?;

        let home_str = inputs.paths.home.to_str().map(str::to_owned);
        // Built once, shared by the MCP server and the TUI runtime.
        let services = crate::service::Services::new(
            database.clone(),
            runner.clone(),
            emb_svc.clone(),
            home_str.clone(),
            crate::setup::installed_script_path(&data_dir, "bots.conf"),
        );

        // keybindings.allium: LoadKeyTable. Once, before the MCP server
        // answers keybinding_search or the board reads a key or binds a tmux
        // key; both read this one load. A bad file never stops the board
        // starting.
        let key_table = crate::keybindings::load_key_table(
            &data_dir,
            crate::keybindings::KeyTableReader::Board,
        );

        let mcp_deps = mcp::McpDeps {
            db: database.clone(),
            runner: runner.clone(),
            embedding_service: emb_svc.clone(),
            data_dir: data_dir.clone(),
            key_table: key_table.clone(),
            home: inputs.paths.home.clone(),
            usage_limit_snapshot: inputs.paths.budget_snapshot_path.clone(),
            orchestrator_rules: inputs.paths.orchestrator_rules.clone(),
        };

        let tasks = database.list_all().await;

        start_services_after_connect(
            &database,
            emb_svc.clone(),
            mcp_listener,
            mcp_deps,
            services.clone(),
            mcp_notify_tx,
        )
        .await;

        let mut app = hydrate_app(tasks, &host_id, &database, &*runner).await;
        app.set_home(home_str);
        app.install_key_table(&key_table);
        app.set_store_server(Some(store_server.clone()));
        // The App's first look at this host's dispatch requests is its
        // BASELINE: finished rows in it are history and raise nothing. Taken
        // before the restart sweep below, so the rows that sweep fails ("host
        // restarted") are reported like any later failure.
        app.update(Message::Task(
            crate::tui::messages::TaskMessage::DispatchRequestsRefreshed(
                store::DispatchRequestRead::dispatch_requests(&*database).await,
            ),
        ));

        // WHERE THIS BOARD'S CARDS COME FROM: the subscription, always. There
        // is deliberately no fallback to the local copy when the store is down:
        // the shared tables have exactly one copy, and a fallback would be the
        // read-through cache `crate::sync::rows` exists not to be. A board whose
        // store drops mid-session draws empty and says why
        // (`ConnectionIndicator`).

        let (runtime, msg_rx) =
            Self::build_runtime(&runner, services, &parts, &host_id, feed_notify_tx, &inputs);

        // store-split.allium: HostRestartFailsInterrupted, then the D5
        // catch-up — on this first connection only, before the row pump can
        // serve anything (sync.allium: FirstConnectionLetsTheBoardDraw).
        drop(runtime.recover_dispatch_requests().await);
        // store-split.allium: HostRestartFailsInterruptedSessionRequests, then
        // the W8 catch-up, on the same terms.
        drop(runtime.recover_session_requests().await);

        runtime.start_background_tasks(&parts, session, sync_store, registration);

        Ok(Bootstrap {
            store_server,
            connector: parts.connector.clone(),
            app,
            runtime,
            mcp_notify_rx,
            msg_rx,
        })
    }

    /// Start the tasks that keep the board live behind the first connection.
    fn start_background_tasks(
        &self,
        parts: &StoreParts,
        session: crate::sync::SyncSession,
        sync_store: Arc<dyn crate::sync::SyncStore>,
        registration: anyhow::Result<()>,
    ) {
        // Keep the board redrawing behind the connection, and keep the
        // connection up: the first attempt is already answered (above), so the
        // loop starts from `connected` and only ever handles later drops.
        self.abort_on_drop(&self.spawn_row_change_pump(parts.rows.clone()));
        self.abort_on_drop(&self.spawn_shared_store_connection(
            session,
            sync_store,
            parts.settled_identity.clone(),
            parts.reducer_caller.clone(),
            registration,
        ));
    }

    /// Tie a detached task's life to this runtime: it is aborted on drop.
    fn abort_on_drop(&self, handle: &tokio::task::JoinHandle<()>) {
        self.background_tasks
            .lock_unpoisoned()
            .push(handle.abort_handle());
    }

    /// Wire the services, the feed runner and the message channel around an
    /// already-connected store. Nothing here touches the network or the terminal.
    fn build_runtime(
        runner: &Arc<dyn ProcessRunner>,
        services: crate::service::Services,
        parts: &StoreParts,
        host_id: &str,
        feed_notify_tx: mpsc::UnboundedSender<crate::board_event::BoardEvent>,
        inputs: &BootstrapInputs<'_>,
    ) -> (TuiRuntime, mpsc::UnboundedReceiver<Message>) {
        let database = &parts.database;
        let (msg_tx, msg_rx) = mpsc::unbounded_channel::<Message>();
        // Hoisted above `FeedRunner::new` so both it and the runtime's own
        // `board_reads` field share one handle — `FeedTick`'s host-scoping
        // (feeds.allium: FeedTick) needs to read `core/PollOwner`, which is
        // exactly what this seam answers.
        let board_reads: Arc<dyn crate::store::BoardReads> = parts.database.clone();
        let feed_runner = crate::feed::FeedRunner::new(
            database.clone(),
            feed_notify_tx,
            runner.clone(),
            board_reads.clone(),
            host_id.to_string(),
        );
        let feed_invalidate_tx = Some(feed_runner.epic_invalidate_tx());
        let feed_sync_guard = feed_runner.sync_guard();
        let orchestrators = orchestrator_host::OrchestratorHost::new(
            database.clone(),
            runner.clone(),
            inputs.data_dir.to_path_buf(),
            inputs.paths.claude_json_path.clone(),
            inputs.paths.claude_dir.join("sessions"),
            inputs.paths.orchestrator_rules.clone(),
        )
        .reporting_to(msg_tx.clone());
        let runtime = TuiRuntime {
            task_svc: services.tasks,
            epic_svc: services.epics,
            work_package_svc: services.work_packages,
            people_svc: services.people,
            learning_svc: services.learnings,
            feed_runner: Some(feed_runner),
            orchestrator_opener: orchestrators.opener(),
            orchestrator_host: Some(orchestrators),
            feed_invalidate_tx,
            feed_sync_guard,
            feed_db: database.clone(),
            board_reads,
            host_id: host_id.to_string(),
            database: database.clone(),
            msg_tx,
            runner: runner.clone(),
            editor_session: Arc::new(std::sync::Mutex::new(None)),
            kept_edit: std::sync::Mutex::new(None),
            keep_awake: std::sync::Mutex::new(None),
            last_change_count: Arc::new(AtomicI64::new(-1)),
            // Deliberately not derived from `data_dir`: the subscription windows
            // are account-global, so a run against a throwaway data directory must
            // publish and read the same location as every other session. See
            // docs/specs/observability.allium:
            // SnapshotLocationIsFixedPerMachine.
            budget_snapshot_path: inputs.paths.budget_snapshot_path.clone(),
            claude_json_path: inputs.paths.claude_json_path.clone(),
            home: inputs.paths.home.clone(),
            split_restores: std::sync::Mutex::new(Vec::new()),
            self_pane: tmux::self_pane_id(),
            background_tasks: std::sync::Mutex::new(Vec::new()),
            dispatch_observer: Arc::new(std::sync::Mutex::new(
                crate::dispatch::DispatchRequestObserver::new(host_id),
            )),
            session_observer: Arc::new(std::sync::Mutex::new(
                crate::dispatch::SessionRequestObserver::new(host_id),
            )),
        };
        (runtime, msg_rx)
    }

    /// Invalidate the `FeedRunner`'s `any_feed_cmds` cache so its next tick
    /// re-queries for feed commands. Call after any managed-feed mutation that
    /// may have enabled the first feed on a previously feed-less instance —
    /// otherwise the runner short-circuits on a stale `Some(false)` and never
    /// starts polling until an unrelated event or a restart. Best-effort: a
    /// dropped receiver (no running runner) is a no-op.
    fn invalidate_feed_cache(&self) {
        if let Some(tx) = &self.feed_invalidate_tx {
            #[expect(
                clippy::let_underscore_must_use,
                reason = "with no feed runner subscribed there is no cache to invalidate"
            )]
            let _ = tx.send(());
        }
    }

    async fn create_task(
        &self,
        app: &mut App,
        params: crate::service::CreateTaskParams,
    ) -> Option<models::Task> {
        match self
            .task_svc
            .create_task_returning(params, &crate::models::ChangeActor::Operator)
            .await
        {
            Ok(task) => Some(task),
            Err(e) => {
                app.update(Message::System(crate::tui::messages::SystemMessage::Error(
                    Self::db_error("creating task", e),
                )));
                None
            }
        }
    }
}

impl Drop for TuiRuntime {
    fn drop(&mut self) {
        let tasks = std::mem::take(self.background_tasks.get_mut_unpoisoned());
        for task in tasks {
            task.abort();
        }
    }
}

/// Persist a newly accepted host label — `host.allium`'s `RenameHost`,
/// handed the operator's answer by `startup.allium`'s
/// `NameHostFromStartupPrompt` — mapping a failed write onto the
/// `host_identity_unavailable` `StartupAbortReason` instead of letting it
/// propagate as a raw, unclassified error. This is the mapping
/// `NameHostFromStartupPrompt`'s own `ensures` describes (its `else` arm);
/// `AbortWhenTheHostIdentityStoreIsUnusable` is the sibling rule that raises
/// the same reason for a failed read/mint instead.
///
/// Factored out of `bootstrap` so this mapping is exercisable directly
/// against a real (possibly corrupted) host file: reaching it through the
/// full interactive prompt needs `bootstrap`'s `interactive` flag to read
/// true, which it can only do against a real terminal — `cargo test`'s
/// stdin never reports one.
///
/// One `StartupAbortReason` rather than a second: this failure and a failed
/// `ensure_host_identity` read/mint are the same broken host file and
/// share the same remedy (repair it), so they share the message
/// `HostIdentityUnavailable` already carries.
///
/// No registry push here: the startup prompt runs before the first
/// connection (`startup.allium: ConnectToTheNamedStoreOnceTheHostIsNamed`,
/// `BringUpTheManagedStoreOnceTheHostIsNamed`), and
/// `sync.allium: RegisterHostOnConnect` pushes the new label as that
/// connection settles. A rename surface reachable while connected would push
/// itself, via [`crate::sync::push_host_registration`]
/// (`sync.allium: RegisterHostOnRename`).
async fn persist_host_label(
    db: &dyn store::HostStore,
    label: &str,
) -> std::result::Result<(), crate::startup::StartupAbort> {
    db.rename_host(label).await.map_err(|e| {
        tracing::error!("Failed to persist host label: {e:#}");
        crate::startup::StartupAbort::HostIdentityUnavailable
    })?;
    Ok(())
}

/// Claim the agent port before the board takes the screen.
///
/// The agent port is claimed first, so a launch that is going to abort
/// on a port somebody else holds mints no host file
/// (`CheckHostLabelAfterStartupConfigResolves`: `requires:
/// agent_port_available`, then `FirstRun`). Claimed here, before the
/// board takes the screen, so a port another
/// process still holds aborts the launch where the operator can read it
/// — `startup.allium`'s `AbortWhenTheAgentPortIsTaken`. Bound inside the
/// spawned task instead, the failure would land on a stderr the drawn
/// board has already covered, leaving a board no agent can reach.
async fn claim_agent_port(port: u16) -> Result<tokio::net::TcpListener> {
    mcp::bind(port).await.map_err(|e| {
        // allow-warn-head: the port folds to N in the feed head
        tracing::error!("agent port {port} unavailable: {e}");
        anyhow::anyhow!(
            "{}",
            crate::startup::StartupAbort::AgentPortUnavailable { port }.message()
        )
    })
}

/// Resolve the host's label, prompting if it is unset, and persist a new one.
///
/// startup.allium: CheckHostLabel and its remaining children. Runs
/// here — after the port claim above, before the terminal is touched
/// (`EnterAlternateScreen` is in `run_tui`, after this function
/// returns) — so the operator answers on an ordinary terminal and,
/// unlike the configuration-drift check, an unnamed host aborts the
/// whole launch rather than degrading: `TheBoardNeverDrawsForAnUnnamedHost`
/// has no non-fatal counterpart. Blocking (may wait on stdin), so it
/// runs on a blocking thread rather than inline on this async runtime.
///
/// Skipped outright once the host has a label, which is every launch
/// after the first: `resolve_host_label`'s first act is to return on a
/// label that is already set, so entering it would cost a blocking-pool
/// hop and a `/proc` read (the prompt's default, evaluated eagerly as an
/// argument) only to discard both.
async fn name_the_host(label: Option<String>, database: &store::Store) -> Result<()> {
    let resolved = if label.is_none() {
        // Tests never prompt: under `cargo test` in a terminal, stdin is the
        // developer's tty, and a verify run once inherited it and hung.
        let interactive = !cfg!(test) && std::io::IsTerminal::is_terminal(&std::io::stdin());
        tokio::task::spawn_blocking(move || {
            crate::startup::resolve_host_label_interactively(label, interactive)
        })
        .await
        .map_err(|e| anyhow::anyhow!("host-label prompt thread panicked: {e}"))?
    } else {
        Ok(None)
    };
    match resolved {
        // A failed persist here used to be left as a raw propagated
        // error rather than mapped through `StartupAbort` — resolved by
        // startup.allium's `NameHostFromStartupPrompt`, which aborts with
        // the same `host_identity_unavailable` reason a failed read/mint
        // gets (`AbortWhenTheHostIdentityStoreIsUnusable`) rather than a
        // second `StartupAbortReason`: both failures are the same broken
        // settings store and share the same remedy, ensured by two
        // separate rules rather than one rule with a widened guard — see
        // `persist_host_label` for the mapping.
        Ok(Some(new_label)) => persist_host_label(database, &new_label).await?,
        Ok(None) => {}
        Err(abort) => return Err(anyhow::anyhow!("{}", abort.message())),
    }
    Ok(())
}

/// Create the `App` and hydrate all persisted settings.
async fn hydrate_app(
    tasks: Vec<models::Task>,
    host_id: &str,
    database: &store::Store,
    runner: &dyn ProcessRunner,
) -> App {
    let mut app = App::new(tasks);
    app.set_local_host_id(host_id.to_string());
    let (repo_paths, base_branch_pairs, wrap_up_defaults) = tokio::join!(
        database.list_repo_paths(),
        database.list_all_base_branches(),
        database.list_repo_wrap_up_defaults()
    );
    app.update(Message::RepoPathsUpdated(repo_paths));
    app.update(Message::RepoWrapUpDefaultsUpdated(wrap_up_defaults));
    app.update(Message::BaseBranchesUpdated(group_base_branches_by_repo(
        base_branch_pairs,
    )));
    load_notifications_pref(database, &mut app).await;
    load_board_filter(database, &mut app).await;
    load_collapsed_sections(database, &mut app).await;
    load_collapsed_epics(database, &mut app).await;
    if let Some(msg) = apply_tmux_focus_warning(runner) {
        app.update(msg);
    }
    app
}

// ---------------------------------------------------------------------------
// init load helpers — extracted from run_tui's startup block
// ---------------------------------------------------------------------------

async fn load_notifications_pref(db: &dyn store::SettingsStore, app: &mut App) {
    match db.get_setting_bool("notifications_enabled").await {
        Ok(enabled) => app.set_notifications_enabled(enabled.unwrap_or(false)),
        Err(e) => {
            app.set_notifications_enabled(false);
            app.update(Message::System(crate::tui::messages::SystemMessage::Error(
                format!("Notifications are off: {e:#}"),
            )));
        }
    }
}

/// Restore the repo filter, its mode and the hidden epics and work packages the
/// board filter overlay saved (board-layout.allium: "Hidden Epics and Work
/// Packages"). The first three come from the same reader the pane handler uses
/// (`store::load_saved_board_filter`), so the board and the pane cannot read
/// them differently. An unreadable or absent row leaves that part empty; an
/// unreadable epic hide-list is also said on the board.
async fn load_board_filter(db: &dyn store::SettingsStore, app: &mut App) {
    let saved = store::load_saved_board_filter(db).await;
    app.set_repo_filter(saved.repos);
    app.set_repo_filter_mode(saved.mode);
    #[expect(
        clippy::disallowed_methods,
        reason = "a malformed saved package hide-list hides nothing"
    )]
    let packages: Vec<i64> = match db.get_setting_string(HIDDEN_PACKAGES_KEY).await {
        Ok(Some(val)) => serde_json::from_str(&val).unwrap_or_default(),
        _ => vec![],
    };
    let epics = match saved.hidden_epics {
        Ok(epics) => epics,
        Err(unreadable) => {
            tracing::warn!("the board starts with no epic hidden: {unreadable}");
            app.hide_list_was_unreadable(&unreadable);
            std::collections::HashSet::new()
        }
    };
    app.set_board_hides(epics, packages.into_iter().map(WorkPackageId).collect());
}

/// Restore the folded sub-status sections. Unlike the flat-view toggle, a fold
/// is a standing preference and survives a restart (board-layout.allium:
/// "Collapsed Sections"). An unreadable or absent row simply leaves everything
/// unfolded.
async fn load_collapsed_sections(db: &dyn store::SettingsStore, app: &mut App) {
    if let Ok(Some(val)) = db.get_setting_string(COLLAPSED_SECTIONS_KEY).await {
        app.set_section_folds(SectionFoldState::parse(&val));
    }
}

/// Restore the folded epic groups, on the same terms as
/// `load_collapsed_sections` (board-layout.allium: "Epic Folding").
async fn load_collapsed_epics(db: &dyn store::SettingsStore, app: &mut App) {
    if let Ok(Some(val)) = db.get_setting_string(COLLAPSED_EPICS_KEY).await {
        app.set_epic_folds(EpicFoldState::parse(&val));
    }
}

fn apply_tmux_focus_warning(runner: &dyn ProcessRunner) -> Option<Message> {
    if !crate::tmux::focus_events_enabled(runner) {
        Some(Message::System(crate::tui::messages::SystemMessage::StatusInfo(
            "tmux focus-events is off \u{2014} split-view focus indicator won't work. Run: tmux set -g focus-events on".to_string(),
        )))
    } else {
        None
    }
}
