# Orchestrator summary and inbox

**Goal:** A held or unanswered message never ends or silently drops an orchestrator wake, and the ready-key rule is written down.

## Context

This work package addresses findings from the codebase review `docs/plans/2026-12-05-codebase-review.md` (task #99781). Check each finding against the live tree before you change it: `main` moves. Behaviour changes start in `docs/specs/*.allium`, then tests, then code; a module change is mirrored in `src/sync/memory_caller/` with a conformance case, and `RULES_VERSION`/`BOARD_RULES_VERSION` move together.

**Already decided by the operator (do not re-ask):** D15 (2026-12-05): O4 is fixed here; O6 is settled by a spec line (the operator's ready key may clear any mark).

## Findings

### 🟠 A4

**A4. Medium — fix for Y5 → a held summary ask still ends the orchestrator.** `src/runtime/orchestrator_host.rs::summary_lets_it_end` (`if !self.send_wake(o, line).await { return true; }`). *Verified by the reviewer.* `Held` is read as "cannot reach it", so a busy orchestrator of a finished epic is killed without its summary, though `agent-health.allium` says a held message may still arrive. Fix: treat `Held` as the wake path does (record `summary_ask`, keep waiting under `orchestrator_summary_wait`); update `BoardWaitsForTheSummary`.

### 🟡 O4

**O4. Low — an orchestrator inbox read timeout counts as delivered (carried since 2026-11-25).** `src/runtime/orchestrator_inbox.rs::send` returns `Ok(())` when reading the answer hits `WouldBlock`/`TimedOut`. *Verified.* A session that accepts the frame but never answers is reported as delivered, so the wake is committed as seen and never resent. Fix: a distinct "no answer" outcome that the wake path treats like `Held` (resend after the wait); pin it in `agent-health.allium: WakeTheOrchestrator`; a test with a socket that never answers.

### 🟡 O6

**O6. Spec line (D15) — the operator's ready key may clear any mark.** `src/tui/update/orchestrators.rs::handle_toggle_ready` removes a mark an agent or orchestrator set. Decided 2026-12-05: this is intended. Fix: a line in `docs/specs/tasks.allium` (ready marks / `ToggleReady`) saying the operator's key clears any mark, whoever set it; a test that pins it. No code change.

## Changes

| File | Change |
|------|--------|
| `src/runtime/orchestrator_host.rs` | summary_lets_it_end treats Held like the wake path. |
| `src/runtime/orchestrator_inbox.rs` | A read timeout is "no answer", not delivered. |
| `docs/specs/agent-health.allium, orchestrators.allium, tasks.allium` | BoardWaitsForTheSummary, WakeTheOrchestrator, the ready-key line. |
| `tests` | Held summary keeps waiting; silent socket is resent; ready key clears an agent mark. |

## Verification

- [ ] A failing test for each behaviour change before the code change
- [ ] `cargo fmt`, then the verify command from `task_search` (`./scripts/verify.sh`) green
