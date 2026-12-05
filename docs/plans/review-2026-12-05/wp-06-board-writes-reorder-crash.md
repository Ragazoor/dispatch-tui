# Board writes: reorder and crash

**Goal:** A reorder writes only its order, and a crash is decided once, in one store call, for the window that died.

## Context

This work package addresses findings from the codebase review `docs/plans/2026-12-05-codebase-review.md` (task #99781). Check each finding against the live tree before you change it: `main` moves. Behaviour changes start in `docs/specs/*.allium`, then tests, then code; a module change is mirrored in `src/sync/memory_caller/` with a conformance case, and `RULES_VERSION`/`BOARD_RULES_VERSION` move together.

## Findings

### 🟠 A6

**A6. Medium — a reorder writes the board's stale status, sub-status and pointers.** `src/tui/update/navigation.rs::handle_reorder_item` (`PersistFields::from_task(.., Operator)`, `StatusWrite::Both`), `src/runtime/tasks.rs::TuiRuntime::exec_persist_task`. *Verified by the reviewer.* A Stop moves task-7 to review, or a merge clears its window; before the board refreshes, the operator reorders the card; the write puts back running and the cleared window. The same staleness I4 fixed for window releases. Fix: a `reordering()` builder that sends only `sort_order`/`completed_at`; a test that a reorder after a store-side review keeps review.

### 🟠 A7

**A7. Low-Medium — a crash is decided on the board and in the store, and the store half is two calls.** `src/tui/update/agent.rs::handle_agent_crashed`, `spacetime/module/src/agent_state.rs::mark_agent_crashed`. *Plausible.* The store declines a crash on a row that left running, but the board still sets its copy, shows "crashed" and sends an urgent notification; `ClearSubagents` is a second reducer call. The reducer has no expected-window guard, so a late `WindowGone` after a resume clears the new window and marks a live agent crashed. Fix: `mark_agent_crashed(id, window_seen)` voids subagents and `stop_pending` in the same call, only while running and holding `window_seen`; the board notifies only when it applied. Twin and conformance.

## Changes

| File | Change |
|------|--------|
| `src/tui/update/navigation.rs, src/runtime/tasks.rs` | reordering() builder: sort_order/completed_at only. |
| `spacetime/module/src/agent_state.rs::mark_agent_crashed` | Take window_seen; void subagents and stop_pending in the same call. |
| `src/sync/memory_caller/agent_state.rs, tests/memory_caller_conformance/` | Twin and conformance; rules bump (coordinate with module-rules package). |
| `src/tui/update/agent.rs` | Notify only when the crash applied. |

## Verification

- [ ] A failing test for each behaviour change before the code change
- [ ] `cargo fmt`, then the verify command from `task_search` (`./scripts/verify.sh`) green
- [ ] Module checks from docs/testing.md ("SpacetimeDB module and CI details"); module.wasm rebuilt and bindings regenerated
