use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use ratatui::backend::CrosstermBackend;
use ratatui::layout::Rect;
use ratatui::{Terminal, TerminalOptions, Viewport};

use super::QuietTerminal;

#[derive(Clone, Default)]
struct Pty {
    written: Arc<Mutex<Vec<u8>>>,
    hung_up: Arc<AtomicBool>,
    failed_writes: Arc<AtomicUsize>,
}

impl Write for Pty {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.hung_up.load(Ordering::SeqCst) {
            self.failed_writes.fetch_add(1, Ordering::SeqCst);
            return Err(io::Error::from_raw_os_error(libc::EIO));
        }
        self.written.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn terminal_with_hidden_cursor(pty: &Pty) -> QuietTerminal<CrosstermBackend<Pty>> {
    let backend = CrosstermBackend::new(pty.clone());
    let options = TerminalOptions {
        viewport: Viewport::Fixed(Rect::new(0, 0, 10, 2)),
    };
    let mut terminal = QuietTerminal::new(Terminal::with_options(backend, options).unwrap());
    terminal.draw(|_| {}).unwrap();
    terminal
}

#[test]
fn a_terminal_that_hung_up_is_asked_to_show_the_cursor_once() {
    let pty = Pty::default();
    let terminal = terminal_with_hidden_cursor(&pty);
    pty.hung_up.store(true, Ordering::SeqCst);

    drop(terminal);

    assert_eq!(pty.failed_writes.load(Ordering::SeqCst), 1);
}

#[test]
fn dropping_a_live_terminal_shows_its_cursor() {
    let pty = Pty::default();
    let terminal = terminal_with_hidden_cursor(&pty);
    pty.written.lock().unwrap().clear();

    drop(terminal);

    assert_eq!(*pty.written.lock().unwrap(), b"\x1b[?25h");
}
