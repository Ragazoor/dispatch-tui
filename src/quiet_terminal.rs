//! A ratatui `Terminal` whose drop never prints
//! (`startup.allium: ALostTerminalEndsTheBoard`).

use std::mem::ManuallyDrop;
use std::ops::{Deref, DerefMut};

use ratatui::backend::Backend;
use ratatui::Terminal;

/// Shows the cursor when dropped, and then never runs ratatui's own drop:
/// that one `eprintln!`s a failure to show the cursor, and `eprintln!`
/// panics when stderr is a terminal that has hung up. The inner terminal is
/// left unfreed; one is made per process.
pub struct QuietTerminal<B: Backend>(ManuallyDrop<Terminal<B>>);

impl<B: Backend> QuietTerminal<B> {
    pub fn new(terminal: Terminal<B>) -> Self {
        Self(ManuallyDrop::new(terminal))
    }
}

impl<B: Backend> Deref for QuietTerminal<B> {
    type Target = Terminal<B>;

    fn deref(&self) -> &Terminal<B> {
        &self.0
    }
}

impl<B: Backend> DerefMut for QuietTerminal<B> {
    fn deref_mut(&mut self) -> &mut Terminal<B> {
        &mut self.0
    }
}

impl<B: Backend> Drop for QuietTerminal<B> {
    fn drop(&mut self) {
        if let Err(e) = self.0.show_cursor() {
            tracing::debug!("could not show the cursor: {e}");
        }
    }
}

#[cfg(test)]
mod tests;
