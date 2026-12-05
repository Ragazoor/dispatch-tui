//! Writing an executable a test then runs.
//!
//! Linux refuses to exec a file that any process holds open for writing
//! (`ETXTBSY`, "Text file busy"). In a multithreaded test binary another
//! thread can fork while this one holds the write fd; the child keeps a copy
//! until its own exec closes it, so writing the file in-process and running it
//! at once fails now and then. [`write_executable`] has a short-lived child
//! process write the file, so this process never holds a write fd on it.
//! `tests/` targets reach it through the `test-support` feature.

#![expect(
    clippy::expect_used,
    reason = "test support: a write that fails here is a broken fixture, and the test should stop"
)]

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

/// Write `contents` to `path` with mode 0755. Panics when the write fails.
pub fn write_executable(path: &Path, contents: &str) {
    let mut child = Command::new("sh")
        .args(["-c", "cat > \"$0\" && chmod 755 \"$0\""])
        .arg(path)
        .stdin(Stdio::piped())
        .spawn()
        .expect("spawn sh to write an executable");
    child
        .stdin
        .take()
        .expect("piped stdin")
        .write_all(contents.as_bytes())
        .expect("write executable contents");
    #[expect(
        clippy::disallowed_methods,
        reason = "test support: a hung child fails the test run"
    )]
    let status = child.wait().expect("wait for sh");
    assert!(
        status.success(),
        "writing {} failed: {status}",
        path.display()
    );
}
