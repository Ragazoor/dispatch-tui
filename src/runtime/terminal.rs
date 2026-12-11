//! The board's terminal: taking it over, handing it back, and who holds it
//! when a signalled exit ends the process.

use crate::quiet_terminal::QuietTerminal;
use crate::unpoisoned::Unpoisoned;
use anyhow::Result;
use crossterm::{
    cursor::Show,
    event::{DisableFocusChange, EnableFocusChange},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;
use std::io::{self, IsTerminal, Write};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Take over the terminal: raw mode, alternate screen, focus events.
pub(super) fn enter_tui_terminal() -> Result<QuietTerminal<CrosstermBackend<io::Stdout>>> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, EnableFocusChange)?;
    Ok(QuietTerminal::new(Terminal::new(CrosstermBackend::new(
        stdout,
    ))?))
}

/// Undo [`enter_tui_terminal`] on `out`, for a quit and a signalled exit
/// alike.
pub(super) fn hand_back_terminal(out: &mut impl Write) -> io::Result<()> {
    let raw = disable_raw_mode();
    execute!(out, DisableFocusChange, LeaveAlternateScreen, Show)?;
    raw
}

/// The terminal crossterm reads keys from: stdin when it is a terminal,
/// else `/dev/tty`.
// allow-phantom-symbol: a crossterm function, not this crate's
/// That is crossterm's own rule (`terminal::sys::file_descriptor::tty_fd`).
pub(super) fn input_terminal() -> io::Result<OwnedFd> {
    let stdin = io::stdin();
    if stdin.is_terminal() {
        return stdin.as_fd().try_clone_to_owned();
    }
    Ok(std::fs::File::open("/dev/tty")?.into())
}

/// What the input thread's terminal did while it waited on it
/// (`startup.allium: ALostTerminalEndsTheBoard`).
#[derive(Debug, PartialEq, Eq)]
#[cfg_attr(
    not(target_os = "linux"),
    allow(dead_code, reason = "only Linux waits on the terminal itself")
)]
pub(super) enum TerminalWait {
    Ready,
    Quiet,
    HungUp,
}

/// crossterm's reads of the terminal, which it opens itself rather than
/// through the descriptor the input thread waits on.
pub(super) trait TerminalEvents: Send + 'static {
    fn poll(&mut self, timeout: Duration) -> io::Result<bool>;
    fn read(&mut self) -> io::Result<crossterm::event::Event>;
}

pub(super) struct CrosstermEvents;

impl TerminalEvents for CrosstermEvents {
    fn poll(&mut self, timeout: Duration) -> io::Result<bool> {
        crossterm::event::poll(timeout)
    }

    fn read(&mut self) -> io::Result<crossterm::event::Event> {
        crossterm::event::read()
    }
}

/// Wait up to `timeout` for input on `tty`.
#[cfg(target_os = "linux")]
pub(super) fn wait_for_terminal(
    tty: BorrowedFd<'_>,
    timeout: Duration,
) -> io::Result<TerminalWait> {
    let mut poll_fd = libc::pollfd {
        fd: tty.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    #[expect(
        clippy::disallowed_methods,
        reason = "a timeout too long for poll waits as long as poll allows"
    )]
    let timeout_ms = libc::c_int::try_from(timeout.as_millis()).unwrap_or(libc::c_int::MAX);
    // SAFETY: one pollfd, alive for the whole call, on a descriptor the
    // borrow keeps open.
    let ready = unsafe { libc::poll(&mut poll_fd, 1, timeout_ms) };
    if ready < 0 {
        let error = io::Error::last_os_error();
        return if error.kind() == io::ErrorKind::Interrupted {
            Ok(TerminalWait::Quiet)
        } else {
            Err(error)
        };
    }
    Ok(
        if poll_fd.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0 {
            TerminalWait::HungUp
        } else if poll_fd.revents & libc::POLLIN != 0 {
            TerminalWait::Ready
        } else {
            TerminalWait::Quiet
        },
    )
}

/// Outside Linux the input thread leaves the waiting to crossterm: macOS's
/// `poll(2)` does not work on terminals (the `filedescriptor` crate uses
/// `select` there for that reason).
#[cfg(not(target_os = "linux"))]
pub(super) fn wait_for_terminal(
    _tty: BorrowedFd<'_>,
    _timeout: Duration,
) -> io::Result<TerminalWait> {
    Ok(TerminalWait::Ready)
}

/// A run loop that failed on a terminal that has hung up ends as
/// `ALostTerminalEndsTheBoard` asks: with success, and nothing printed.
pub(super) fn excuse_a_lost_terminal(result: Result<()>, tty: BorrowedFd<'_>) -> Result<()> {
    match result {
        Err(e)
            if matches!(
                wait_for_terminal(tty, Duration::ZERO),
                Ok(TerminalWait::HungUp)
            ) =>
        {
            tracing::info!("the board's terminal hung up under its run loop: {e:#}");
            Ok(())
        }
        other => other,
    }
}

/// Whether the board holds its terminal, for the signalled exit to hand back.
#[derive(Default)]
pub(super) enum TerminalState {
    #[default]
    Untouched,
    Taken,
    Released,
}

pub(super) type TerminalSlot = Arc<Mutex<TerminalState>>;

/// Take the terminal over with `enter`, unless a signalled exit has already
/// released it: then `None`, and the board leaves the process to that exit.
pub(super) fn take_terminal<T>(
    slot: &Mutex<TerminalState>,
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
pub(super) fn release_terminal_on_termination<W: Write>(
    slot: &Mutex<TerminalState>,
    open: impl FnOnce() -> W,
) -> W {
    let mut state = slot.lock_unpoisoned();
    let mut out = open();
    if matches!(*state, TerminalState::Taken) {
        if let Err(e) = hand_back_terminal(&mut out) {
            tracing::debug!("could not hand the terminal back: {e:#}");
        }
    }
    *state = TerminalState::Released;
    out
}
