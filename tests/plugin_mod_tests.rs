#![expect(
    clippy::disallowed_methods,
    reason = "test code: a failed step fails the run, not a board"
)]
//! Runs the plugin mod's own tests (`plugin/tests/*.test.ts`) under
//! `claude plugin test`, so `cargo test` covers `plugin/hooks/session-state.ts`.
//! Skipped, with a line saying so, where no `claude` on `PATH` has the command.

use std::path::PathBuf;
use std::process::Command;

#[test]
fn the_plugin_mod_tests_pass() {
    let has_command = Command::new("claude")
        .args(["plugin", "test", "--help"])
        .output()
        .is_ok_and(|out| out.status.success());
    if !has_command {
        eprintln!("skipping: no `claude` on PATH with `claude plugin test`");
        return;
    }
    let plugin = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("plugin");
    let out = Command::new("claude")
        .arg("plugin")
        .arg("test")
        .arg(&plugin)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "claude plugin test failed:\n{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}
