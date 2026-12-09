# Agent health and hooks

**Goal:** Session-state reports reach the right task and are not lost, an interrupt raise survives its racing tool stamp, and hooks.log stays small and in the right place.

## Context

This work package addresses findings from the codebase review `docs/plans/2026-12-09-codebase-review.md` (task #99804, aglae). Check each finding against the live tree before you change it: `main` moves. Behaviour changes start in `docs/specs/*.allium`, then tests, then code; a module change is mirrored in `src/sync/memory_caller/` with a conformance case, and `RULES_VERSION`/`BOARD_RULES_VERSION` move together.

## Findings

### 🟠 C1

**C1. Medium (plausible) — the session-state mod sends no `cwd`, and its test covers a payload the mod never sends.** `plugin/hooks/session-state.ts` (payload `{hook_event_name, status}`), `plugin/hooks/scripts/task-status-hook` (SessionState arm), `src/setup/hooks/tests.rs::hook_forwards_the_session_state`. *Verified* (payload); the outcome depends on whether `$.process.hookEnv()` carries `DISPATCH_TASK_ID` and `DISPATCH_ORCHESTRATOR`. Without them an orchestrator's states fall through to the branch lookup the script says must never happen, and a task agent in a subdirectory resolves nothing, so the feature is silently off. The mod itself has no test, and `plugin/tsconfig.json` extends a types file not in the repo. Fix: put `cwd` (and the `DISPATCH_*` values) in the payload; a script test with no `cwd`; a small test of the mod's dedupe; confirm `hookEnv` against a live Claude Code and record it in `docs/testing.md`.

### 🟡 C2

**C2. Low (plausible) — a busy or idle report the module drops is counted as delivered by the mod.** `spacetime/module/src/agent_state.rs::record_session_state` (`status != RUNNING` → `Ok(())`), twin, `plugin/hooks/session-state.ts` (`exitCode === 0` → `reported`). *Verified by the reviewer.* "busy" arriving before UserPromptSubmit moves a review card to running is dropped and never resent; "idle" after Stop leaves `session_busy` set in review. Fix (spec first, `HookSessionState`): accept the report in running and review, or clear `session_busy` when a status write leaves running; module tests for both orders.

### 🟡 C3

**C3. Low (plausible) — an Interrupt raise can be overwritten by the racing PostToolUse stamp.** `plugin/hooks/scripts/task-status-hook`, `src/service/tasks/crud.rs::record_hook_event` (`now` at handling time), `src/models/agent_events.rs::classify_agent_activity`. *Verified by the reviewer.* Chain: `34eb7758` → `acd4457b` (tie rule reverted on the premise of millisecond stamps). The two hooks are separate HTTP requests; if the Interrupt is handled first, the later PostToolUse stamp is newer and clears the raise. Fix: carry the event time from the hook process, or keep a newer notification over an older tool stamp; a conformance test of that order.

### 🟠 B23

**B23. Low-Medium (plausible) — `hooks.log` grows without bound and may go to the wrong directory.** `plugin/hooks/scripts/task-status-hook::no_task`, `pr-gate-hook::no_task` (two hand-synced copies); `agent-health.allium: AHookThatResolvesNoTaskSaysSo` ("nothing trims it"). *Verified by the reviewer.* Chain: A17 fix (ae832894). Every event of every task-less session with the plugin on appends a line; a board started with `--data-dir` does not export `DISPATCH_DATA_DIR`, so the line lands in the default directory. Fix: log the first miss per session or rotate; export the data directory to agent windows (spec first); one sourced `no_task` helper.

## Decisions

### C2 — dropped busy/idle reports

**Question:** How should a busy/idle report outside running be handled?

**Options:** (a) Accept the report in running and review (module, twin, spec `HookSessionState`). (b) Keep the guard and clear `session_busy` whenever a status write leaves running, and drop the mod's exit-code dedupe. Both need module tests for "busy while in review" and "idle after Stop".

Ask the user with `AskUserQuestion` before implementing this finding. Do not pick an option yourself. If the user does not answer, leave the finding unimplemented and say so at wrap-up.

### C3 — interrupt raise vs PostToolUse

**Question:** How should the order of the two hook events be kept?

**Options:** (a) Carry the event time from the hook process in the request — a wire change to the hook endpoint. (b) The module keeps a newer notification over an older tool stamp — no wire change, a module rule and conformance case.

Ask the user with `AskUserQuestion` before implementing this finding. Do not pick an option yourself. If the user does not answer, leave the finding unimplemented and say so at wrap-up.

## Changes

| File | Change |
|------|--------|
| `plugin/hooks/session-state.ts, plugin/hooks/scripts/task-status-hook` | C1 payload with cwd and DISPATCH_* values; C3 |
| `src/setup/hooks/tests.rs` | C1 test without cwd |
| `spacetime/module/src/agent_state.rs, src/sync/memory_caller/agent_state.rs` | C2, C3 |
| `plugin/hooks/scripts/{task-status-hook,pr-gate-hook}` | B23 one shared no_task helper; log first miss per session or rotate |
| `src/dispatch (agent window env)` | B23 export the data directory (spec first) |
| `docs/specs/agent-health.allium, docs/testing.md` | Spec lines; record the hookEnv check |

## Verification

- [ ] A failing test for each behaviour change before the code change
- [ ] `cargo fmt`, then the verify command from `task_search` (`./scripts/verify.sh`) green
