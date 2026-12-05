//! startup.allium: ALostTerminalEndsTheBoard — the input thread's wait on its
//! terminal, against a real pty.
#![cfg(target_os = "linux")]

use crate::runtime::terminal::{excuse_a_lost_terminal, wait_for_terminal, TerminalWait};
use std::io::Write;
use std::os::fd::{AsFd, FromRawFd, OwnedFd};
use std::time::Duration;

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
    std::fs::File::from(master.try_clone().unwrap())
        .write_all(b"a")
        .unwrap();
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
    std::fs::File::from(master.try_clone().unwrap())
        .write_all(b"a\n")
        .unwrap();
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
