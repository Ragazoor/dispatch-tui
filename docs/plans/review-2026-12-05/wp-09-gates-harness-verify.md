# Gates, test harness and verify slots

**Goal:** The graduated gates catch their next variants, live-store tests fail for the right reason, and verify slots are one host-wide limit.

## Context

This work package addresses findings from the codebase review `docs/plans/2026-12-05-codebase-review.md` (task #99781). Check each finding against the live tree before you change it: `main` moves. Behaviour changes start in `docs/specs/*.allium`, then tests, then code; a module change is mirrored in `src/sync/memory_caller/` with a conformance case, and `RULES_VERSION`/`BOARD_RULES_VERSION` move together.

## Findings

### 🟡 A12

**A12. Low — the silent-revert check accepts a message naming one of several undone commits.** `scripts/check-silent-revert.sh` (inner `while read` loop). *Verified* by mutation (R3). A commit that restores a file three versions back passes with "revert: undo 28ad5de" though it also undoes the two later commits. Fix: require every commit between the matched version and the parent to be named, or list them all in the failure.

### 🟡 A13

**A13. Low — fix for Q1 → `call_as` and `sql_as` do not retry, and refusal tests pass on a dropped connection.** `tests/common/spacetime_instance.rs::Instance::call_as`, `::sql_as`; `tests/spacetime_module/read_enforcement.rs`, `publish.rs::claim_store_owner`. *Verified by the reviewer.* These tests assert only `!status.success()`, so a `Connection reset by peer` passes "carol is refused" for the wrong reason. Fix: assert the refusal text; share the pre-send retry.

### 🟡 A14

**A14. Low — fix for E11 missed `check-warn-heads.sh`.** It checks only that `src/` exists; an `src/` with no `.rs` files passes. *Verified* by mutation. Fix: the same "nothing was scanned" guard.

### 🟡 A15

**A15. Low — the shell-fallback gate misses near variants and a directory.** `scripts/check-shell-fallbacks.sh`. *Verified* by mutation. `>/dev/null 2>&1`, `|| exit 0` and `|| echo` pass; `scripts/readme-demo/run.sh` (six fallbacks, among them `tm kill-server 2>/dev/null || true`) is never scanned. Fix: match those forms; scan `scripts/**/*.sh`.

### 🟡 A16

**A16. Low — the kill gate misses a function pointer and tmux abbreviations.** `scripts/check-task-window-kills.sh`. *Verified* by mutation. `let k = crate::tmux::kill_window; k(..)` and `"killw"` / `"kill-ses"` pass. Fix: match `kill_window\w*\b` without `(`, and `"kill(w|p)"`, `"kill-[a-z]+"`.

### 🟡 A17

**A17. Low (plausible) — the hooks' "no task id" line goes to stderr on exit 0.** `plugin/hooks/scripts/*` (`72b41e5c`). Claude Code does not show stderr from a hook that exits 0, so the trace `AHookThatResolvesNoTaskSaysSo` promises may be unseen. Fix: append it to a log the operator reads.

### 🟡 W5

**W5. Low — verify slots: the count is per caller, the wait unbounded, the level variable trusted.** `scripts/verify-slot.sh` (`slots=$((cores / jobs))` from the caller's `CARGO_BUILD_JOBS` or `VERIFY_SLOTS`; a `flock -n` poll every 2 s with no limit or order; the lock held by the wrapper shell), `scripts/verify.sh` (`VERIFY_SLOT_LEVEL` from the environment). *Verified by the reviewer* / *Plausible.* Agents compute 2 slots, the operator's shell 1; a hung holder blocks every verify on the host. Fix: one host-wide slot count; a maximum wait that names the holders; accept the level only with a marker the slot script sets.

### 🟡 W6

**W6. Low — the shared test server: a poisoned `Once` and a server that stops between tests.** `tests/common/spacetime_instance.rs::Instance::published` (`first_upload.call_once`), `::Server::shared` (`Weak`). *Verified by the reviewer* / *Plausible.* One failed first upload fails every live test with "Once instance has previously been poisoned"; under `--test-threads=1` the server restarts per test and the cold-start test measures a warm server. Fix: `call_once_force` or a `Mutex<bool>`; keep the server for the process; give the cold-start test its own server.

### 🟡 W7

**W7. Low — `check-spacetime-bindings.sh` copies `Cargo.lock` to a shared path and deletes it on exit.** *Plausible.* Two overlapping runs in one worktree can lint against fresh-resolved versions. Fix: `--locked` and a per-run temp copy.

## Changes

| File | Change |
|------|--------|
| `scripts/check-silent-revert.sh` | Require every undone commit named. |
| `scripts/check-warn-heads.sh, check-shell-fallbacks.sh, check-task-window-kills.sh` | Empty-scan guard; new forms; scripts/**/*.sh; fn pointer and tmux abbreviations. Self-tests for each. |
| `tests/common/spacetime_instance.rs, tests/spacetime_module/` | Pre-send retry in call_as/sql_as; assert refusal text; call_once_force; process-lifetime server; own server for the cold-start test. |
| `plugin/hooks/scripts/*` | No-task-id line to a log the operator reads. |
| `scripts/verify-slot.sh, verify.sh` | One host-wide slot count; bounded wait naming holders; level only with the slot marker. |
| `scripts/check-spacetime-bindings.sh` | --locked; per-run temp copy. |

## Verification

- [ ] A failing test for each behaviour change before the code change
- [ ] `cargo fmt`, then the verify command from `task_search` (`./scripts/verify.sh`) green
- [ ] Each changed gate has a self-test case for the new variant (scripts/test-check-*.sh)
