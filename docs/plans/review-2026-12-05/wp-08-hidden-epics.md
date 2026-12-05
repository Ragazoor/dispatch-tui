# Hidden epics

**Goal:** A bad hide-list stops work instead of restarting it, the hide prompt keeps the selection, and a hidden epic says why its orchestrator did not start.

## Context

This work package addresses findings from the codebase review `docs/plans/2026-12-05-codebase-review.md` (task #99781). Check each finding against the live tree before you change it: `main` moves. Behaviour changes start in `docs/specs/*.allium`, then tests, then code; a module change is mirrored in `src/sync/memory_caller/` with a conformance case, and `RULES_VERSION`/`BOARD_RULES_VERSION` move together.

## Findings

### 🟠 W2

**W2. Low-Medium — a malformed `hidden_epics` setting unhides everything and restarts paused orchestrators.** `src/models/board_filter.rs::SavedBoardFilter::parse` (`.ok().unwrap_or_default()`), used by `OrchestratorHost::tick` and `src/mcp/handlers/hidden.rs::HiddenHere::load`. *Verified by the reviewer.* A fallback that starts sessions; the allow reason cites no spec rule. Fix: `parse` returns an error; the tick holds and MCP reads report it; a test.

### 🟡 W3

**W3. Low — "y" on the hide prompt clears an unrelated multi-selection.** `src/tui/update/board_filter.rs::ask_to_detach_newly_hidden_agents` → `src/tui/mod.rs::detach_confirmed`. *Verified by the reviewer.* Fix: a "spends the selection" flag in `ConfirmDetachTmux`; a test.

### 🟡 W4

**W4. Low — switching on the orchestrator of a hidden epic reports "no open work".** `src/runtime/orchestrator_host.rs::report_no_open_work`. *Plausible.* Fix: a hidden-epic message via `report_unopened`.

## Changes

| File | Change |
|------|--------|
| `src/models/board_filter.rs` | parse returns an error for the hide-list. |
| `src/runtime/orchestrator_host.rs, src/mcp/handlers/hidden.rs` | Hold the tick / report the error; hidden-epic message. |
| `src/tui/update/board_filter.rs, src/tui/mod.rs` | ConfirmDetachTmux carries whether it spends the selection. |
| `docs/specs/board-layout.allium` | Spec lines first. |

## Verification

- [ ] A failing test for each behaviour change before the code change
- [ ] `cargo fmt`, then the verify command from `task_search` (`./scripts/verify.sh`) green
