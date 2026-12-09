# Runtime tests, terminal and window

**Goal:** The tick's window check and the input thread are tested, the status-line race is closed, and the board window and git locale leave the operator's setup intact.

## Context

This work package addresses findings from the codebase review `docs/plans/2026-12-09-codebase-review.md` (task #99804, aglae). Check each finding against the live tree before you change it: `main` moves. Behaviour changes start in `docs/specs/*.allium`, then tests, then code; a module change is mirrored in `src/sync/memory_caller/` with a conformance case, and `RULES_VERSION`/`BOARD_RULES_VERSION` move together.

## Findings

### 🟠 B13

**B13. Medium — `2a499ada` deleted the only tests of the tick's window check, citing a "batch twin" that does not exist.** `src/runtime/tasks.rs::exec_batch_check_windows`; deleted `src/runtime/tests/task_exec.rs::exec_check_window_sends_window_gone_when_absent` and siblings, `src/tmux/tests/window_lifecycle.rs::has_window_or_assume_present_*`. *Verified* (only the tick's command emission is tested). A change that reads a failed `list-windows` as "no windows" would send `WindowGone` for every running agent on one tmux hiccup, and no test fails. Fix: three runtime tests against `exec_batch_check_windows` with `MockProcessRunner` (absent → one `WindowGone`; present → none; query error → none).

### 🟡 B14

**B14. Low — fix for A23 → `7dfd0c48` moved the snapshot read back before the temp file.** `src/cli/statusline.rs::record_snapshot`; `observability.allium: OlderWindowsNeverReplaceNewer` ("as late as it can"). *Verified by the reviewer.* The race window grew, the spec text no longer matches, and the comment saying why was dropped. Fix: read after the temp file exists again, or hold a `flock` around read and rename and say so in the spec.

### 🟡 B15

**B15. Low (plausible) — `LC_ALL=C` for git also overrides the character-type and sort locale of everything git starts.** `src/process.rs::locale_env`. *Verified by the reviewer.* Hooks, editors and ssh lose a UTF-8 `LC_CTYPE`. Fix: set only `LC_MESSAGES=C` (and unset `LANGUAGE`), or `LC_ALL=C.UTF-8` where available; a test with a UTF-8 ambient locale.

### 🟡 B16

**B16. Low (plausible) — a board window whose original name cannot be restored stays TUI and unmarked; every later launch aborts.** `src/runtime/mod.rs::teardown_tmux_for_tui`, `::setup_tmux_for_tui`, `src/models/tmux_window.rs::TmuxWindow::from_owned`. *Verified by the reviewer.* Chain: A3 fix (037d54c5). Fix: skip the rename at setup when the original name is unknown, or restore a neutral name; a test.

### 🟡 B17

**B17. Low (plausible) — a launch in the gap before a new board marks its window gets a misleading "old board" abort.** `src/startup/launch.rs::mark_started_board_window` (also silent when `self_pane_id()` is `None`). *Verified by the reviewer.* Fix: mark the window from the launching process right after creating it; log the no-pane case.

### 🟡 B18

**B18. Low — the input thread's hang-up loop has no test.** `src/runtime/mod.rs::spawn_input_thread` (HungUp arm, `crossterm_may_hold_events` drain). *Verified by the reviewer.* `3143253d` refactored exactly this loop; deleting either branch leaves the suite green. Fix: an injected pty; hang up → `TerminalLost` and the thread ends; two keys in one burst both arrive.

### 🟡 B29

**B29. Low — a test-only import in main code, and unlogged input read errors.** `src/runtime/mod.rs` (`#[cfg(test)] use terminal::release_terminal_on_termination;`, used only by tests; production calls the full path), `::spawn_input_thread` (`event::read()` errors fall into `_ => {}`). *Verified by the reviewer.* The import is test-only code in a main module; `startup.allium` says other read failures are logged, but the loop logs only on the next poll's error. Fix: import it in the tests; log the read error once per back-off.

## Changes

| File | Change |
|------|--------|
| `src/runtime/tests/` | B13 three tests of exec_batch_check_windows; B18 input-thread test |
| `src/cli/statusline.rs, docs/specs/observability.allium` | B14 |
| `src/process.rs` | B15 LC_MESSAGES only |
| `src/runtime/mod.rs, src/startup/launch.rs` | B16, B17, B29 |

## Verification

- [ ] A failing test for each behaviour change before the code change
- [ ] `cargo fmt`, then the verify command from `task_search` (`./scripts/verify.sh`) green
