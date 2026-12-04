# Orchestrator host survives store outages

**Goal:** The orchestrator host never kills or forgets an orchestrator because rows are absent during an outage, a reseed or a race.

## Context

This work package addresses findings from the codebase review `docs/plans/2026-12-04-codebase-review.md` (task #99544). Findings with ids E, I, O, X, Z, G come from `docs/plans/2026-11-25-codebase-review.md` and are still open in the tree at `315e86b2`; their status row from the 2026-12-04 report says which sites remain. Check each against the live tree before you change it: `main` moves.

## Findings

### 🔴 F1

**F1. High — a store outage makes the orchestrator host kill every live orchestrator window on this host.** `src/sync/session.rs::SyncSession::step` → `src/sync/sdk_connector/connect.rs::disconnect` (`self.rows.clear()`); `src/runtime/orchestrator_host.rs::OrchestratorHost::tick` (no connection check; `list_orchestrators()` empty, `seen_here` not empty, so no early return); `::plan_orchestrators` (`seen_here` loop pushes `CloseGone`); `::apply` → `::close_window` → `src/dispatch/orchestrator.rs::end_orchestrator`. *Verified.* The laptop sleeps or the store restarts; the next tick reads no orchestrator or switch rows while it still remembers the windows, kills every running orchestrator session, and replaces `seen_here` with an empty map. I read `plan_orchestrators` in full and the tick loop in `OrchestratorHost::start` (a plain interval, no connection gate); the code path is verified. `app.log` holds 8 "closed the window of an orchestrator that was switched off" lines since 2026-11-25, none that I could tie to a dropped connection, so it has not been seen in the wild. `observability.allium: AnUnreadableRowDrivesNoDestructiveAction` forbids taking a missing row as gone; an outage produces exactly that. The same applies during a mid-seed read after reconnect (*Plausible*). Fix: a "seeded" generation on `SharedRows` set in `on_applied` after `seed_rows`; every host loop that acts on an absent row skips the tick (keeping `seen_here`) unless connected and seeded; a test: tick, `rows.clear()`, tick → no `CloseGone`. Package with Y4.

### 🟡 Y4

**Y4. Low — fix for E1 (`ad81fe72`) → the hold check and the reads it guards are separate reads.** `src/runtime/orchestrator_host.rs::OrchestratorHost::tick`. *Plausible.* A row turning undecodable between `unreadable_rows()` and `list_orchestrators()` drives `CloseGone`. Fix: one read returning rows plus unreadable keys; package with F1.

### 🟡 T9

**T9. Low — an orchestrator open taken at the start of a tick is lost when the tick returns early.** `src/runtime/orchestrator_host.rs::OrchestratorHost::tick` (second early return), `::OrchestratorOpener::take_for_tick` (from `db8b321c`). *Verified* (I re-read the tick: the first return reports `unopened()`, the second does not); reachability *Plausible*. Fix: report `unopened()` before every return, or merge into `taken`. Package with F1.

### 🟡 Y5

**Y5. Low — fix for O4 (`f9d41144`) → a wake Claude Code holds is sent again every tick.** `src/runtime/orchestrator_host.rs::wake_live`, `::commit_seen`; `src/runtime/orchestrator_inbox.rs::send`, `::not_delivered`. *Plausible.* If `state: held` means queued, the orchestrator gets duplicate wake lines. Fix: settle what "held" means; if queued, commit `seen` on held and show a notice.

### 🟡 O6 (from 2026-11-25)

**O6. Low — ready marks.** `spacetime/module/src/orchestration.rs::check_mark_task_ready` (`marked_by = "agent"` accepts any `agent_name`); `src/tui/update/orchestrators.rs::handle_toggle_ready` (R clears a mark an agent set, *Plausible* against `ReadyShowsOnTheCard`). *Verified by the reviewer.* Fix: require the agent to exist; R toggles only the operator's mark, if the spec agrees.

**Status on 2026-12-04:** | O6 | Ready marks | **Partly fixed** | 0295c35a (agent must exist); `tui/update/orchestrators.rs::handle_toggle_ready` still removes an agent's mark |

## Decisions

### Y5 — what a held wake means

**Options:** Settle against Claude Code whether `peer_message_hold` with `state: held` is delivered later. If queued: commit `seen`/`woken` on held and show a notice (no duplicate wakes). If dropped: keep resending (current) but say so in `agent-health.allium: WakeTheOrchestrator`.

Ask the user with `AskUserQuestion` before implementing this finding. Do not pick an option yourself. If the user does not answer, leave the finding unimplemented and say so at wrap-up.

### O6 rest — R on an agent's ready mark

**Options:** Should the board's R toggle remove a mark an agent set (current), or only the operator's own mark? Check `ReadyShowsOnTheCard` first; a change is a spec change.

Ask the user with `AskUserQuestion` before implementing this finding. Do not pick an option yourself. If the user does not answer, leave the finding unimplemented and say so at wrap-up.

## Changes

| File | Change |
|------|--------|
| `src/sync/rows.rs, src/sync/sdk_connector/{connect,mod}.rs` | a seeded generation on `SharedRows`, set in `on_applied` after `seed_rows`, cleared on `clear()` |
| `src/runtime/orchestrator_host.rs` | skip the tick (keep `seen_here`) unless connected and seeded; one read returning rows plus unreadable keys (Y4); report `unopened()` before every early return (T9) |
| `src/runtime/orchestrator_inbox.rs` | Y5 per the decision |
| `docs/specs/orchestrators.allium / observability.allium` | state that an absent row during an outage or reseed drives no destructive action |

Behaviour changes start in the spec (`docs/specs/*.allium`), then tests, then code. A module change is mirrored in `src/sync/memory_caller/` and covered in `tests/memory_caller_conformance/`.

## Verification

- [ ] Run `cargo fmt` at the repo root
- [ ] Run the task's verify command (from `task_search`) green
- [ ] `cargo test --no-fail-fast > /tmp/t.txt 2>&1; echo $?` exits 0
- [ ] A test: tick, `rows.clear()`, tick → no `CloseGone`
- [ ] A test for T9: an open taken then the second early return reports it
