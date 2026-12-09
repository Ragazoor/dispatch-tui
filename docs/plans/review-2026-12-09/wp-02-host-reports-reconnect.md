# Host reports during a reconnect

**Goal:** Every host report survives a reconnect, and a stale disconnect callback never unseeds a new connection.

## Context

This work package addresses findings from the codebase review `docs/plans/2026-12-09-codebase-review.md` (task #99804, aglae). Check each finding against the live tree before you change it: `main` moves. Behaviour changes start in `docs/specs/*.allium`, then tests, then code; a module change is mirrored in `src/sync/memory_caller/` with a conformance case, and `RULES_VERSION`/`BOARD_RULES_VERSION` move together.

**Decided by the operator (D18, 2026-12-09):** `dispatch.allium: AnUnansweredReportIsSentOnceMore` becomes "wait for the store, then resend until the row deadline"; resends are idempotent (`HostRepeatsDispatchedReport`).

Overlap: narve (#99916, store reads on incomplete rows) also edits `src/service/tasks/{dispatch,session}.rs` (B3); coordinate with that agent through ListAgents/SendMessage.

## Findings

### 🟠 B1

**B1. Medium — a failure report refused during a reconnect is logged and dropped; a rebase conflict is lost.** `src/service/tasks/session.rs::report_session_failure`, `src/service/tasks/dispatch.rs::report_failure` (one call, `Err` arm only logs). *Verified.* Chain: A1 fix (227196c9) routed only the dispatched and done reports through `send_report`. A wrap-up rebase hits a conflict and reports `SessionFailure::Conflict` while the store reconnects; the send is refused with `NotConnected`; the module never sets the Conflict sub-status, and the row ends later as a plain "deadline passed". The dispatch failure leaves the claim held until the backstop. Fix (spec first): widen `ALocallyRefusedReportWaitsForTheStore` to every host report; route both failure reports through `send_report` (a repeated failure report is answered `false` by the module). Test: a Conflict report refused once, then accepted, records Conflict.

### 🟠 B2

**B2. Medium (plausible) — the disconnect callback of a replaced connection unseeds the new connection's rows.** `src/sync/sdk_connector/connect.rs::open_connection` (the `on_disconnect` closure calls `connection_dropped` with no generation check); `src/sync/sdk_connector/mod.rs` `disconnect`/`abandon` do not wait on `closed`. *Verified* (closure); timing *Plausible*. Chain: A5 fix (45ef2126) made the callback unseed. If the old connection's callback lands after the new subscription applied, every write is refused as not connected, the board shows incomplete rows, and the next step reconnects again for nothing. `SubscriptionWatch::errored` already checks `is_current`. Fix: capture the generation in the closure and ignore a stale callback, or wait on `closed` in `disconnect`/`abandon` before clearing. Test: fire the old closure after the new seeding; rows stay seeded.

### 🟡 B22

**B22. Low (plausible; spec change) — the single resend of an unanswered report is spent inside the same outage.** `src/service/tasks/dispatch.rs::send_report` (`resent_unanswered`), the `Err` arm of `serve_dispatch_request`. *Verified by the reviewer.* Chain: A1 residue. The dispatched report lands, the socket dies before the reply, the immediate resend also gets a transport error, and the host tears down an agent the module holds as dispatched. The code follows `dispatch.allium: AnUnansweredReportIsSentOnceMore`; the rule is unsafe when the first send landed, and every resend is idempotent (`HostRepeatsDispatchedReport`). Fix: after an unanswered error, wait for the seeding to change, then resend until the row deadline. Decision D18.

## Changes

| File | Change |
|------|--------|
| `docs/specs/dispatch.allium, store-split.allium` | Widen ALocallyRefusedReportWaitsForTheStore to every report; replace the one-resend rule (D18) |
| `src/service/tasks/dispatch.rs, session.rs` | Failure reports through send_report; resend until deadline |
| `src/sync/sdk_connector/connect.rs, mod.rs` | Generation guard on on_disconnect, or wait on closed |

## Verification

- [ ] A failing test for each behaviour change before the code change
- [ ] `cargo fmt`, then the verify command from `task_search` (`./scripts/verify.sh`) green
