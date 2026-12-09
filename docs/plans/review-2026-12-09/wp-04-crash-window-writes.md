# Crash and window writes

**Goal:** A real refusal of a crash or window release is logged, the launch counter counts launches, and a recurring task survives the model rule.

## Context

This work package addresses findings from the codebase review `docs/plans/2026-12-09-codebase-review.md` (task #99804, aglae). Check each finding against the live tree before you change it: `main` moves. Behaviour changes start in `docs/specs/*.allium`, then tests, then code; a module change is mirrored in `src/sync/memory_caller/` with a conformance case, and `RULES_VERSION`/`BOARD_RULES_VERSION` move together.

## Findings

### 🟠 B8

**B8. Medium — a store refusal of a crash or window release looks like "not applicable" and leaves no trace.** `src/sync/sdk_connector/outcome.rs::flag_or_refused` (`Ok(Err(_)) => Ok(None)`, reason dropped), `callers.rs::mark_agent_crashed`; `src/sync/memory_caller/agent_state.rs::apply_mark_agent_crashed`; `src/store/queries/tasks.rs::release_agent_window`. *Verified.* Chain: A7 fix (5388c93d, 4ab85773). Two refusals are benign ("not running", "no longer holds the window"); actor, task-not-found and host-owner refusals are real faults. On those, the task stays running with a dead window, the tick re-sends `WindowGone` forever, and `app.log` has nothing. Fix: carry the refusal reason up; stay silent on the two benign reasons and warn on the rest; spec line in `agent-health.allium: DetectCrashedAgent`.

### 🟠 B9

**B9. Low-Medium (plausible) — `window_launch` counts window writes, and a generic persist re-writes the held window.** `spacetime/module/src/agent.rs::apply_session_patch` (`+ i64::from(gives_window)`), `src/tui/commands/task.rs::PersistFields::from_task`. *Verified by the reviewer.* Chain: `c063444b`. An edit of a running card resends `tmux_window: Some(same)`, the counter moves, and a `WindowGone` checked a moment earlier is refused; a real crash is missed until the next tick. Fix: bump only when the window changes; a module test; `core.allium` wording for `Agent.window_launch`.

### 🟡 B10

**B10. Low — a phoenix successor refused by the model rule is dropped silently.** `spacetime/module/src/session_request.rs::respawn_phoenix_successor_of` (`write_task(..).is_ok()`). *Verified by the reviewer.* Chain: W1 fix (ceb7c410). A recurring task whose stored model predates the alias list closes; its successor copies the model and is refused; the schedule stops forever with no log. Fix: pass the predecessor's model as `prior` so an unchanged value is not re-judged (the rule's own principle), or log the refusal.

## Changes

| File | Change |
|------|--------|
| `src/sync/sdk_connector/outcome.rs, callers.rs, src/store/queries/tasks.rs` | B8: carry the refusal reason; warn on non-benign ones |
| `src/sync/memory_caller/agent_state.rs` | B8 twin |
| `spacetime/module/src/agent.rs` | B9 bump only on a window change; module test |
| `spacetime/module/src/session_request.rs` | B10 predecessor model as prior |
| `docs/specs/agent-health.allium, core.allium` | Spec lines first |

## Verification

- [ ] A failing test for each behaviour change before the code change
- [ ] `cargo fmt`, then the verify command from `task_search` (`./scripts/verify.sh`) green
