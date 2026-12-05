# Dispatch survives a reconnect

**Goal:** A local write refusal during a reconnect never kills a launched agent, and no read answers from rows that are not yet seeded.

## Context

This work package addresses findings from the codebase review `docs/plans/2026-12-05-codebase-review.md` (task #99781). Check each finding against the live tree before you change it: `main` moves. Behaviour changes start in `docs/specs/*.allium`, then tests, then code; a module change is mirrored in `src/sync/memory_caller/` with a conformance case, and `RULES_VERSION`/`BOARD_RULES_VERSION` move together.

## Findings

### 🔴 A1

**A1. High — a write refused during a reconnect makes the dispatch host kill the agent it just launched.** `src/service/tasks/dispatch.rs::TaskService::serve_dispatch_request` (the `report_provisioned` retry and the `Err(e)` arm that calls `tear_down`); `src/sync/sdk_connector/callers.rs::SdkReducerCaller::connection`. *Verified.* Provisioning takes seconds. If the store reconnects in that time, `report_dispatch_provisioned` is refused locally ("not connected... nothing was queued"), during the outage or the new subscription-apply window from `28ad5def`. The single retry runs at once and is refused too; the host tears down the new window and worktree, and `report_failure` is refused as well. The code's comment says the retry is for a report that got "no answer", but a local refusal is a certain "not sent". A fallback that drives a kill. Fix: a typed `NotConnected` error from `connection`; on it, wait for the rows to be seeded and resend until the request's deadline; tear down only after a module refusal or the deadline. Check `serve_session_request`'s report paths for the same shape. A test: provision, refuse the report locally once, then accept → the agent is kept.

### 🟠 A21

**A21. Medium — MCP reads during a reconnect answer from empty rows.** `src/mcp/handlers/tasks/mod.rs::task_detail_text` and the reads behind `task_search`. *Verified by the reviewer.* No MCP read checks `rows_complete`. During the refusal window `get_verify_command` returns `Ok(None)`, so `task_search` shows no verify line and an agent may wrap up unverified; task reads answer "not found", and an agent may create a duplicate. Fix: MCP reads return "store not connected" while the rows are not seeded.

### 🟠 A5

**A5. Medium (plausible) — after a drop, the rows stay "seeded" until the next step.** `src/sync/sdk_connector/connect.rs::SubscriptionWatch::errored`, the `on_disconnect` closure in `open_connection`. *Plausible* (depends on whether SDK 2.12 fires `on_delete` for a dropped subscription). Only `step` clears the flag. If the SDK retires the rows first, an orchestrator tick in the gap reads them as gone and closes the windows: F1 by another route. Writes in the gap go to a dead socket instead of being refused. Fix: mark the rows unseeded inside `errored` and `on_disconnect`.

### 🟡 A8

**A8. Low — the epic refresh ignores the completeness flag, and `read_board` reads the flag apart from the rows.** `src/runtime/epics.rs::exec_refresh_epics_from_db`, `src/runtime/tasks.rs::TuiRuntime::read_board`. *Verified by the reviewer.* A reparent during a disconnect prunes `select.epics` and `parked_epics`. Fix: carry the flag on every refresh; read flag and rows under one lock, as `SharedRows::orchestrator_tick` does.

### 🟡 A11

**A11. Low — undecodable waiting items, task changes and log entries are dropped from the wake snapshot without holding the tick.** `src/store/queries/orchestrators.rs::orchestrator_tick_reads` (`decoded(..)`), `src/models/unreadable.rs::ORCHESTRATOR_TICK_KINDS`. *Verified by the reviewer.* An open waiting item that does not decode lets `wake::due` send a reminder the spec says to skip. Fix: add those kinds to the held set.

## Changes

| File | Change |
|------|--------|
| `src/service/tasks/dispatch.rs` | Tell a local NotConnected refusal from no answer; wait for seeded rows and resend until the deadline; tear down only on a module refusal or the deadline. Check serve_session_request report paths. |
| `src/sync/sdk_connector/{callers,connect}.rs` | Typed NotConnected error; clear the seeded flag in errored and on_disconnect. |
| `src/mcp/handlers/tasks/` | Reads refuse with "store not connected" while rows are not seeded. |
| `src/runtime/{epics,tasks}.rs` | Carry the completeness flag on every refresh; read flag and rows under one lock. |
| `src/store/queries/orchestrators.rs, src/models/unreadable.rs` | Hold the tick on undecodable waiting items, task changes and log rows. |
| `docs/specs/*.allium` | Spec lines first for each behaviour change (dispatch, sync, mcp-task-tools). |

## Verification

- [ ] A failing test for each behaviour change before the code change
- [ ] `cargo fmt`, then the verify command from `task_search` (`./scripts/verify.sh`) green
