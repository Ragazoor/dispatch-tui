//! Which store the board connects to, and the guards that tidy up after it:
//! a named store or dispatch's managed one, brought up, health-watched and
//! stopped (or its record forgotten) on every way out of `run_tui`.

use crate::notify::notify;
use crate::unpoisoned::Unpoisoned;
use anyhow::Result;
use std::path::Path;
use std::sync::Arc;
use tokio::sync::mpsc;
use tokio::time::interval;

use crate::store_connection::{
    check_store_identity, connect_first, on_store_connected, pin_store_after_connect, StoreParts,
};
use crate::tui::Message;

/// The first connection: resolve the store's address, refuse a store this
/// install does not use, connect, and record the address that answered.
/// Returns the address, the open session, and whether this host's
/// registration was sent (`sync.allium: RegisterHostOnConnect`): a
/// registration that could not be built does not stop the board, whose
/// connection loop shows it and retries.
pub(super) async fn connect_to_store(
    target: &StoreTarget,
    data_dir: &Path,
    parts: &StoreParts,
    accept_store_switch: bool,
) -> Result<(String, crate::sync::SyncSession, Result<()>)> {
    let server = resolve_store_server(target).await?;
    // Before connecting: the first connection already writes, so a store
    // holding a different database from the one this install last used is
    // refused here (`AbortWhenTheStoreIsNotTheOneThisInstallUses`, task
    // #28710).
    let found = check_store_identity(parts, data_dir, &server, accept_store_switch).await?;
    let session = connect_first(server.clone(), parts).await?;
    let registration = on_store_connected(
        &*parts.database,
        &parts.settled_identity,
        &*parts.reducer_caller,
    )
    .await;
    pin_store_after_connect(data_dir, found.as_deref());
    // Only an address that answered is worth recording; failing to write
    // it is a warning, not an abort.
    record_store_server_for(target, data_dir, &server);
    Ok((server, session, registration))
}

/// The store a board connects to: one the operator named, or dispatch's own.
#[derive(Clone)]
pub(super) enum StoreTarget {
    Named(String),
    Managed(Arc<crate::spacetime::managed_store::ManagedStore>),
}

impl StoreTarget {
    pub(super) fn is_named(&self) -> bool {
        matches!(self, Self::Named(_))
    }

    pub(super) fn managed(&self) -> Option<&Arc<crate::spacetime::managed_store::ManagedStore>> {
        match self {
            Self::Named(_) => None,
            Self::Managed(store) => Some(store),
        }
    }
}

/// Releases the board's store connection, then stops the managed store this
/// board holds, when dropped: an early return or a panic out of `run_tui`
/// runs the same exit sequence as a quit (`startup.allium:
/// CloseTheStoreConnectionWhenTheBoardExits`). Idempotent with the quit and
/// abort paths: `ManagedStore` stops a store once, and a connector releases
/// once.
pub(super) struct ManagedStoreGuard {
    store: Option<Arc<crate::spacetime::managed_store::ManagedStore>>,
    connection: StoreConnectionSlot,
}

impl ManagedStoreGuard {
    pub(super) fn new(
        store: Option<Arc<crate::spacetime::managed_store::ManagedStore>>,
        connection: StoreConnectionSlot,
    ) -> Self {
        Self { store, connection }
    }
}

impl Drop for ManagedStoreGuard {
    fn drop(&mut self) {
        let Some(store) = &self.store else { return };
        match tokio::runtime::Handle::try_current() {
            // `block_in_place` needs a worker thread to hand the others to.
            Ok(handle) if handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread => {
                let slot = Arc::clone(&self.connection);
                tokio::task::block_in_place(|| {
                    handle.block_on(stop_managed_store_on_exit(store, slot));
                });
            }
            _ => {
                store.stop_on_exit();
            }
        }
    }
}

/// `RecordTheNamedStoreOnceItAnswers`: record `server` beside `data_dir` for a
/// named store; a managed board records nothing. True when a record was kept.
/// Best-effort: a board that cannot write it still runs.
pub(super) fn record_store_server_for(target: &StoreTarget, data_dir: &Path, server: &str) -> bool {
    target.is_named() && crate::startup::record_store_server(data_dir, server)
}

/// `ForgetAStaleStoreRecordOnAManagedLaunch`: a managed launch clears any
/// record beside `data_dir`; a named launch leaves it for its own record to
/// replace.
pub(super) fn forget_stale_store_record_for(target: &StoreTarget, data_dir: &Path) {
    if matches!(target, StoreTarget::Managed(_)) {
        crate::startup::forget_store_server(data_dir);
    }
}

/// `ForgetTheStoreRecordWhenTheBoardExits`: removes a named board's record
/// when dropped, so every way out of `run_tui` -- a quit, an abort, an
/// unwinding panic -- takes the record with it. A managed board's guard does
/// nothing.
pub(super) struct StoreRecordGuard(Option<std::path::PathBuf>);

impl StoreRecordGuard {
    pub(super) fn for_target(target: &StoreTarget, data_dir: &Path) -> Self {
        Self(target.is_named().then(|| data_dir.to_path_buf()))
    }
}

impl Drop for StoreRecordGuard {
    fn drop(&mut self) {
        if let Some(data_dir) = &self.0 {
            crate::startup::forget_store_server(data_dir);
        }
    }
}

/// A later startup failure, with the managed store (if this board holds one)
/// stopped first and the failure's reason kept.
pub(super) fn abort_managed_startup(
    store: Option<&Arc<crate::spacetime::managed_store::ManagedStore>>,
    error: anyhow::Error,
) -> anyhow::Error {
    let Some(store) = store else { return error };
    // Blocks for up to the stop timeout, on a launch that is already failing.
    tokio::task::block_in_place(|| match error.downcast::<crate::startup::StartupAbort>() {
        Ok(abort) => store.abort_startup(abort).into(),
        Err(other) => {
            store.stop_on_exit();
            other
        }
    })
}

/// The board's store connection, once the bootstrap has made one. Set after
/// the signal handler is installed, so it is shared rather than passed.
pub(super) type StoreConnectionSlot =
    Arc<std::sync::OnceLock<Arc<dyn crate::sync::StoreConnector>>>;

/// `CloseTheStoreConnectionWhenTheBoardExits`: release the connection in
/// `slot`, if the board got as far as making one.
async fn release_store_connection(slot: StoreConnectionSlot) {
    if let Some(connector) = slot.get() {
        connector.release().await;
    }
}

/// `CloseTheStoreConnectionWhenTheBoardExits`, then
/// `StopTheManagedStoreWhenTheBoardExits`: the one exit sequence both the quit
/// and a signal run.
pub(super) async fn stop_managed_store_on_exit(
    store: &Arc<crate::spacetime::managed_store::ManagedStore>,
    slot: StoreConnectionSlot,
) {
    store
        .stop_on_exit_after_closing(
            release_store_connection(slot),
            crate::spacetime::managed_store::STORE_CLOSE_TIMEOUT,
        )
        .await;
}

/// `startup.allium: BoardExitCause`, as the exit that claimed it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ExitCause {
    Quit,
    Signalled,
    StartupAborted,
}

/// Which exit the board runs (`OneExitPerBoard`), once one has started.
pub(super) type ExitClaim = Arc<std::sync::OnceLock<ExitCause>>;

/// Claim the board's one exit for `cause`. False when another exit already
/// has it, which this one then leaves to run.
pub(super) fn claim_exit(claim: &std::sync::OnceLock<ExitCause>, cause: ExitCause) -> bool {
    claim.set(cause).is_ok()
}

/// What a signalled exit tears down: the managed store, a named board's store
/// record, and the tmux wiring once the board has made it.
pub(super) struct SignalledExit {
    pub(super) store: Option<Arc<crate::spacetime::managed_store::ManagedStore>>,
    pub(super) record_db: Option<std::path::PathBuf>,
    pub(super) tmux: Arc<std::sync::OnceLock<super::TmuxTeardown>>,
    pub(super) store_connection: StoreConnectionSlot,
    pub(super) runner: Arc<dyn crate::process::ProcessRunner>,
}

/// The signalled exit, when it wins `claim`. Returns whether it ran; the
/// caller then ends the process.
pub(super) async fn signalled_exit(
    claim: &std::sync::OnceLock<ExitCause>,
    exit: SignalledExit,
) -> bool {
    if !claim_exit(claim, ExitCause::Signalled) {
        return false;
    }
    let SignalledExit {
        store,
        record_db,
        tmux,
        store_connection,
        runner,
    } = exit;
    // First, before the store's stop can take its timeout: a retiring
    // launch waits only so long for this board to go, and must not bind
    // its keys before this board has unbound its own.
    #[allow(
        clippy::let_underscore_must_use,
        reason = "the teardown has nothing to return, and a join error means it panicked"
    )]
    let _ = tokio::task::spawn_blocking(move || {
        super::tear_down_tmux_on_termination(&tmux, &*runner);
    })
    .await;
    if let Some(store) = store {
        stop_managed_store_on_exit(&store, store_connection).await;
    }
    if let Some(data_dir) = record_db {
        crate::startup::forget_store_server(&data_dir);
    }
    true
}

/// A board that is signalled -- SIGHUP is what tmux sends when a later launch
/// retires this board's window (`kill-window`), SIGTERM what `kill` sends --
/// would otherwise die on the default disposition without running its exit,
/// and leave its managed store, a named board's store record, its tmux key
/// bindings, its window's TUI name or its terminal on the alternate screen
/// behind. Catch both and run the
/// signalled exit, unless a quit already runs the board's one exit.
pub(super) fn clean_up_on_termination(
    claim: ExitClaim,
    exit: SignalledExit,
    terminal: TerminalSlot,
) {
    use tokio::signal::unix::{signal, SignalKind};
    let (Ok(mut hangup), Ok(mut terminate)) = (
        signal(SignalKind::hangup()),
        signal(SignalKind::terminate()),
    ) else {
        tracing::warn!(
            "could not listen for SIGHUP/SIGTERM; a managed store outlives a signalled board"
        );
        return;
    };
    tokio::spawn(async move {
        tokio::select! {
            _ = hangup.recv() => {}
            _ = terminate.recv() => {}
        }
        if signalled_exit(&claim, exit).await {
            // Held to the exit: the run loop is still drawing, and blocks on
            // stdout rather than draw over the shell's screen.
            let _stdout = release_terminal_on_termination(&terminal, || std::io::stdout().lock());
            std::process::exit(0);
        }
    });
}

/// Whether the board holds its terminal, for the signalled exit to hand back.
#[derive(Default)]
pub(super) enum TerminalState {
    #[default]
    Untouched,
    Taken,
    Released,
}

pub(super) type TerminalSlot = Arc<std::sync::Mutex<TerminalState>>;

/// Take the terminal over with `enter`, unless a signalled exit has already
/// released it: then `None`, and the board leaves the process to that exit.
pub(super) fn take_terminal<T>(
    slot: &std::sync::Mutex<TerminalState>,
    enter: impl FnOnce() -> Result<T>,
) -> Result<Option<T>> {
    let mut state = slot.lock_unpoisoned();
    if matches!(*state, TerminalState::Released) {
        return Ok(None);
    }
    let terminal = enter()?;
    *state = TerminalState::Taken;
    Ok(Some(terminal))
}

/// The signalled exit's last step: hand a taken terminal back to the writer
/// `open` returns, keep the board from taking it afterwards, and return that
/// writer. `open` runs under the slot, the order `take_terminal` locks in, so
/// the two cannot deadlock on the slot and stdout.
pub(super) fn release_terminal_on_termination<W: std::io::Write>(
    slot: &std::sync::Mutex<TerminalState>,
    open: impl FnOnce() -> W,
) -> W {
    let mut state = slot.lock_unpoisoned();
    let mut out = open();
    if matches!(*state, TerminalState::Taken) {
        if let Err(e) = super::hand_back_terminal(&mut out) {
            tracing::debug!("could not hand the terminal back: {e:#}");
        }
    }
    *state = TerminalState::Released;
    out
}

/// Pick the store this launch uses: the one the operator named, or dispatch's
/// own managed one. `cli_on_path` is consulted only when none is named.
pub(super) fn select_store_target(
    data_dir: &Path,
    managed_store_dir: &Path,
    spacetime_server: Option<String>,
    cli_on_path: impl FnOnce() -> bool,
) -> Result<StoreTarget> {
    Ok(
        match crate::spacetime::managed_store::select_store(spacetime_server, cli_on_path)? {
            crate::spacetime::managed_store::StoreSelection::Named(server) => {
                StoreTarget::Named(server)
            }
            crate::spacetime::managed_store::StoreSelection::Managed => {
                // Fixed, not derived from `--db`: a throwaway database must not
                // start a second store or lose sight of the module hash the first
                // recorded.
                let log_dir = data_dir;
                StoreTarget::Managed(Arc::new(
                    crate::spacetime::managed_store::ManagedStore::for_launch(
                        managed_store_dir.to_path_buf(),
                        log_dir,
                    ),
                ))
            }
        },
    )
}

/// `RestartTheManagedStoreWhenItStopsSaving`: every health interval, ask the
/// managed store this board holds whether it is still saving, and tell the
/// board when it had to be restarted. Ends with the board's message channel.
pub(super) fn watch_managed_store(
    store: Arc<crate::spacetime::managed_store::ManagedStore>,
    msg_tx: mpsc::UnboundedSender<Message>,
) {
    use crate::spacetime::managed_store::{HealthOutcome, MANAGED_STORE_HEALTH_INTERVAL};
    tokio::spawn(async move {
        let mut ticker = interval(MANAGED_STORE_HEALTH_INTERVAL);
        ticker.tick().await; // the first tick is immediate
        loop {
            ticker.tick().await;
            if msg_tx.is_closed() {
                return;
            }
            let checked = store.clone();
            let Ok(outcome) = tokio::task::spawn_blocking(move || checked.check_health()).await
            else {
                continue;
            };
            let text = match outcome {
                HealthOutcome::Healthy => continue,
                HealthOutcome::Restarted => {
                    "The local store had stopped saving (disk full?) and was restarted. \
                     Changes made since it failed were lost."
                        .to_string()
                }
                HealthOutcome::RestartFailed(reason) => {
                    format!("The local store stopped saving and could not be restarted: {reason}")
                }
            };
            tracing::warn!("the local store stopped saving: {text}");
            notify(
                &msg_tx,
                Message::System(crate::tui::messages::SystemMessage::Error(text)),
            );
        }
    });
}

/// The store address to connect to, bringing a managed store up first.
async fn resolve_store_server(target: &StoreTarget) -> Result<String> {
    match target {
        StoreTarget::Named(server) => Ok(server.clone()),
        StoreTarget::Managed(store) => {
            // Blocking: probes, a process start, a publish. Off the async
            // threads so the runtime keeps turning meanwhile.
            let store = store.clone();
            eprintln!("Starting the local store...");
            let ready = tokio::task::spawn_blocking(move || store.bring_up())
                .await
                .map_err(|e| anyhow::anyhow!("managed store thread panicked: {e}"))??;
            Ok(ready.server)
        }
    }
}
