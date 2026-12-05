# Board exit and window ownership

**Goal:** A signal during startup never leaves a TUI window behind, and the next launch retires only a window the board marked as its own.

## Context

This work package addresses findings from the codebase review `docs/plans/2026-12-05-codebase-review.md` (task #99781). Check each finding against the live tree before you change it: `main` moves. Behaviour changes start in `docs/specs/*.allium`, then tests, then code; a module change is mirrored in `src/sync/memory_caller/` with a conformance case, and `RULES_VERSION`/`BOARD_RULES_VERSION` move together.

**Already decided by the operator (do not re-ask):** D12 (2026-12-05): the board marks its window with a board-owned tmux option; retire checks the marker, not the name alone.

## Findings

### 🟠 A2

**A2. Medium — `94fef1a9` (a refactor) removed the pre-wiring exit check `d0eee6d1` added.** `src/runtime/mod.rs::run_tui`, `src/runtime/store_target.rs::signalled_exit`. *Verified* (diff). A SIGHUP during `TuiRuntime::bootstrap` claims the exit, finds `tmux_wired` empty and exits; meanwhile the main task runs into `wire_tmux_for_tui`, renames the window to TUI and binds keys. If `process::exit` lands mid-wiring, the window stays TUI with keys bound to a dead board; the next launch's `retire_board_window` kills it. This breaks the line `d0eee6d1` added to `startup.allium: OneExitPerBoard`. No test pinned the check, so the suite stayed green. Fix: restore the check; close the check-then-wire gap (a mutex held across wiring and the after-check, taken by `signalled_exit`); a test in `src/runtime/tests/mod.rs` where the claim is set before wiring and no tmux call is made.

### 🟠 A3

**A3. Medium — when the board's panes cannot be listed, its window stays TUI, and the next launch kills it (now on every quit).** `src/runtime/mod.rs::teardown_tmux_for_tui` (the `Err(e) =>` arm, debug log only); `src/startup/retire.rs::retire_board_window`. *Verified by the reviewer.* A transient `list-panes` error at quit keeps the name; `retire_board_window` finds the window by name, finds no pinned agent, and closes the operator's shell window. `startup.allium: ASignalledBoardRunsItsExit` names the branch, and `d0eee6d1` widened it from signalled exits to every quit; a fallback that drives a kill is a defect either way. Fix (spec first): mark the board's window with a board-owned tmux option that the retire checks, instead of the name alone; at least warn on the way out. Decision D12.

### 🟡 A19

**A19. Low (plausible) — two racing launches can still kill a store another board publishes to.** `src/spacetime/managed_store.rs::stop_spawned_on_exit`. Launch A starts a store; B adopts it and takes the publish lock; A gets Ctrl-C or times out and stops its own child. The spec sanctions it ("a store this launch started... is stopped"), so this is a design gap. Fix: a spec decision; package with A2/A3.

## Decisions

### A19 — two racing launches (`src/spacetime/managed_store.rs::stop_spawned_on_exit`)

**Question:** May a launch that started the store, then aborts while another launch has adopted it and holds the publish lock, still stop that store?

**Options:** (a) keep today's rule (a store this launch started is stopped) and say in `startup.allium` that a racing adopter can lose it — no code; (b) the starting launch checks for another holder (the publish lock or a live record) before it stops its child — a spec change and a small code path with a test.

Ask the user with `AskUserQuestion` before implementing this finding. Do not pick an option yourself. If the user does not answer, leave the finding unimplemented and say so at wrap-up.

## Changes

| File | Change |
|------|--------|
| `src/runtime/mod.rs` | Restore the pre-wiring exit check; close the check-then-wire gap; set the board-owned window option; warn when panes cannot be listed. |
| `src/runtime/store_target.rs` | signalled_exit takes the wiring lock before reading tmux_wired. |
| `src/startup/retire.rs` | Retire only a window carrying the board marker. |
| `src/spacetime/managed_store.rs` | A19: per spec decision below; at least a spec line on the racing-launch case. |
| `docs/specs/startup.allium` | OneExitPerBoard test pin; ASignalledBoardRunsItsExit and retire rules per D12. |
| `src/runtime/tests/mod.rs` | Test: claim set before wiring → no tmux call. |

## Verification

- [ ] A failing test for each behaviour change before the code change
- [ ] `cargo fmt`, then the verify command from `task_search` (`./scripts/verify.sh`) green
