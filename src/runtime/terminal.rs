//! The board's terminal: taking it over, handing it back, and who holds it
//! when a signalled exit ends the process.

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
use std::io::{self, Write};
use std::sync::{Arc, Mutex};

/// Take over the terminal: raw mode, alternate screen, focus events.
pub(super) fn enter_tui_terminal() -> Result<Terminal<CrosstermBackend<io::Stdout>>> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, EnableFocusChange)?;
    Ok(Terminal::new(CrosstermBackend::new(stdout))?)
}

/// Undo [`enter_tui_terminal`] on `out`, for a quit and a signalled exit
/// alike.
pub(super) fn hand_back_terminal(out: &mut impl Write) -> io::Result<()> {
    let raw = disable_raw_mode();
    execute!(out, DisableFocusChange, LeaveAlternateScreen, Show)?;
    raw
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
