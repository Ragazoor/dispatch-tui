//! startup.allium: ALostTerminalEndsTheBoard — the input thread's wait on its
//! terminal, against a real pty.
#![cfg(target_os = "linux")]

use crate::runtime::spawn_input_thread;
use crate::runtime::terminal::{
    excuse_a_lost_terminal, wait_for_terminal, TerminalEvents, TerminalWait,
};
use crate::tui::messages::SystemMessage;
use crate::tui::types::Message;
use crossterm::event::{Event, KeyCode, KeyEvent};
use std::collections::VecDeque;
use std::io::Write;
use std::os::fd::{AsFd, FromRawFd, OwnedFd};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;

/// A real pty pair: (master, slave).
fn open_pty() -> (OwnedFd, OwnedFd) {
    let mut master = -1;
    let mut slave = -1;
    // SAFETY: openpty writes two descriptors into the two ints and reads the
    // null name, termios and winsize pointers as "none".
    let rc = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null(),
        )
    };
    assert_eq!(rc, 0, "openpty: {}", std::io::Error::last_os_error());
    // SAFETY: openpty succeeded, so both are open descriptors this test owns.
    unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) }
}

#[test]
fn a_pty_closed_under_the_board_reads_as_hung_up_at_once() {
    let (master, slave) = open_pty();
    drop(master);
    let wait = wait_for_terminal(slave.as_fd(), Duration::from_secs(60)).unwrap();
    assert_eq!(wait, TerminalWait::HungUp);
}

#[test]
fn a_hung_up_pty_stays_hung_up_with_its_input_unread() {
    let (master, slave) = open_pty();
    let mut master = std::fs::File::from(master);
    master.write_all(b"a").unwrap();
    drop(master);
    let wait = wait_for_terminal(slave.as_fd(), Duration::from_secs(5)).unwrap();
    assert_eq!(wait, TerminalWait::HungUp);
}

#[test]
fn a_quiet_terminal_waits_out_its_timeout() {
    let (_master, slave) = open_pty();
    let wait = wait_for_terminal(slave.as_fd(), Duration::from_millis(10)).unwrap();
    assert_eq!(wait, TerminalWait::Quiet);
}

#[test]
fn a_key_on_a_live_terminal_is_ready_to_read() {
    let (master, slave) = open_pty();
    let mut master = std::fs::File::from(master);
    master.write_all(b"a\n").unwrap();
    let wait = wait_for_terminal(slave.as_fd(), Duration::from_secs(5)).unwrap();
    assert_eq!(wait, TerminalWait::Ready);
}

#[test]
fn a_run_loop_that_failed_on_a_hung_up_terminal_ends_with_success() {
    let (master, slave) = open_pty();
    drop(master);
    let result = excuse_a_lost_terminal(Err(anyhow::anyhow!("draw: EIO")), slave.as_fd());
    assert!(result.is_ok());
}

#[test]
fn a_run_loop_that_failed_on_a_live_terminal_keeps_its_error() {
    let (_master, slave) = open_pty();
    let result = excuse_a_lost_terminal(Err(anyhow::anyhow!("draw: EIO")), slave.as_fd());
    assert!(result.is_err());
}

/// crossterm's side of the terminal, scripted. Its first read closes the pty's
/// master, so the terminal hangs up under whatever crossterm still holds.
struct ScriptedEvents {
    queued: VecDeque<Event>,
    reads_fail: bool,
    master: Option<std::fs::File>,
}

impl TerminalEvents for ScriptedEvents {
    fn poll(&mut self, _timeout: Duration) -> std::io::Result<bool> {
        Ok(self.reads_fail || !self.queued.is_empty())
    }

    fn read(&mut self) -> std::io::Result<Event> {
        self.master = None;
        match self.queued.pop_front() {
            Some(event) if !self.reads_fail => Ok(event),
            _ => Err(std::io::Error::other("read failed")),
        }
    }
}

fn key(c: char) -> KeyEvent {
    KeyEvent::from(KeyCode::Char(c))
}

/// Run the input thread on `slave` until it ends; the keys it sent and
/// whether it reported the terminal lost.
async fn run_input_thread(slave: OwnedFd, events: ScriptedEvents) -> (Vec<KeyEvent>, bool) {
    let (key_tx, mut key_rx) = mpsc::unbounded_channel();
    let (msg_tx, mut msg_rx) = mpsc::unbounded_channel();
    spawn_input_thread(
        slave,
        events,
        key_tx,
        msg_tx,
        Arc::new(AtomicBool::new(false)),
    );
    let mut keys = Vec::new();
    let ended = tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(key) = key_rx.recv().await {
            keys.push(key);
        }
    })
    .await;
    assert!(
        ended.is_ok(),
        "the input thread never ended; keys so far: {keys:?}"
    );
    let lost = std::iter::from_fn(|| msg_rx.try_recv().ok())
        .any(|m| matches!(m, Message::System(SystemMessage::TerminalLost)));
    (keys, lost)
}

#[tokio::test]
async fn the_input_thread_reports_a_hung_up_terminal_and_ends() {
    let (master, slave) = open_pty();
    drop(master);
    let events = ScriptedEvents {
        queued: VecDeque::new(),
        reads_fail: false,
        master: None,
    };
    let (keys, lost) = run_input_thread(slave, events).await;
    assert!(keys.is_empty());
    assert!(lost, "TerminalLost");
}

#[tokio::test]
async fn two_keys_crossterm_read_in_one_burst_both_arrive() {
    let (master, slave) = open_pty();
    let mut master = std::fs::File::from(master);
    master.write_all(b"ab").unwrap();
    let events = ScriptedEvents {
        queued: VecDeque::from([Event::Key(key('a')), Event::Key(key('b'))]),
        reads_fail: false,
        master: Some(master),
    };
    let (keys, lost) = run_input_thread(slave, events).await;
    assert_eq!(keys, vec![key('a'), key('b')]);
    assert!(lost, "the hang-up after the burst still ends the thread");
}

#[tokio::test]
async fn a_terminal_whose_reads_fail_still_ends_when_it_hangs_up() {
    let (master, slave) = open_pty();
    let mut master = std::fs::File::from(master);
    master.write_all(b"a").unwrap();
    let events = ScriptedEvents {
        queued: VecDeque::new(),
        reads_fail: true,
        master: Some(master),
    };
    let (keys, lost) = run_input_thread(slave, events).await;
    assert!(keys.is_empty());
    assert!(lost, "TerminalLost");
}
