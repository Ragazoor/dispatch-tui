# Orchestrator launch and window life

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** An orchestrator never runs without its caller identity, and its wakes, closes and side pane report failure instead of hiding it.

## Context

This work package addresses findings from the codebase review `docs/plans/2026-11-25-codebase-review.md` (task rhea2, #99236; range `21c3c66d..c1b2aa84`). Each finding below is copied from the report: it carries its severity, its sites as `path::symbol`, a failure scenario and a suggested fix. Re-read the code at HEAD before you change it: `main` moves.

The operator's rule for this round: an unexpected case returns an error; it does not fall back silently. A fallback a spec rule names is fine. This repo works spec first: change the relevant `docs/specs/*.allium` file, then tests (confirm they fail), then code. Mirror every module rule change in `src/sync/memory_caller/` and cover it in `tests/memory_caller_conformance/`.

## Findings

### 🔴 E2

**E2. High — an orchestrator launches without its caller identity when the config cannot be written.** `src/dispatch/orchestrator.rs::write_mcp_config` (returns `None` with a warn), `::launch_orchestrator` (goes on with `mcp_config: None`); the same shape in `src/dispatch/caller_identity.rs::write_agent_mcp_config` for task agents. *Verified.* With no `--mcp-config`, Claude Code uses the global helper, which answers `X-Caller-Kind: session` (`src/mcp/identity.rs::CallerIdentity::from_headers`). The orchestrator then acts with a session's reach: no close-with-reason rule, no epic scope on starts, no orchestrator attribution in the log. The doc comment states the fallback; no spec rule does. `mcp-task-tools.allium: CallerIdentityDependsOnTheLaunch` accepts it for task agents and argues it is never silent there, because `task_create` requires an epic. That argument does not cover the orchestrator. High because the session is unattended and the loss is silent: the only trace is a warn in `app.log`, while every guard the orchestrator spec puts on its writes is gone. Fix: `write_mcp_config` returns `Result`, and `launch_orchestrator` fails; `start_session` already records a failed launch as `end_orchestrator_session(died = true)`. Spec first: an orchestrator rule in `orchestrators.allium`.

### 🟢 O4

**O4. Low-Medium — wakes and starts fail without a trace.** `src/runtime/orchestrator_host.rs::wake_live`, `src/runtime/orchestrator_wake.rs::due` (`woken` and `seen` are committed before the send, so a failed send loses one-shot timer events such as "waited in review 24 hours"); `src/runtime/orchestrator_inbox.rs::send` (no answer within 1 s counts as delivered, *Plausible*); `src/runtime/orchestrator_host.rs::start_session` (a missing epic or switch row returns silently, and the same `Start` is planned every tick), `OrchestratorHost::tick` (`list_all_window_names().ok()`). *Verified by the reviewer.* Fix: commit `seen`/`woken` after a successful send; a board error for each silent return.

### 🟡 O7

**O7. Medium — the epic side pane decides when the orchestrator window closes, and reads a tmux error as "not alone".** `src/agent_tree/epic_pane.rs::alone_in_window` (tmux error → `false`), `::run_loop` (checks only after a successful board read); `src/dispatch/agents.rs::spawn_companion_pane` (a failed split is warn and return). *Verified by the reviewer*; trigger *Plausible*. Claude exits; a transient tmux error or an unreachable board keeps the side pane alive; the window name stays, so `plan_orchestrators` never sees the session lost, never restarts it and never raises the give-up item. The epic stalls. Fix: the board treats "only the companion pane is left" as lost (`#{pane_current_command}`), and the pane shows a notice when it cannot tell.

### 🟢 O5

> **Scope in this package:** Only the turn part (`check_orchestrator_turn` clears `restarted_once` on a down row). The identity-trust part is a spec line in the Cleanups package.

**O5. Low — orchestrator turn and identity trust.** `spacetime/module/src/orchestrator.rs::check_orchestrator_turn` (a late Stop from a dead session clears `restarted_once` on a down row, which bypasses "died twice waits for the operator"; `OrchestratorTurnClearsTheRestartFlag` has no `requires`, *Plausible*); `src/mcp/identity.rs::from_headers` with `orchestrator_memory.rs::orchestrator_writing` (`X-Caller-Orchestrator: <name>` is trusted if the row exists, and task listings print the names, so any local process can act as the orchestrator, *Plausible*). Fix: require a live window for the turn; for identity, either a per-launch secret or a spec line that every local process is trusted. **(D7)**

## Decisions

None waiting on the operator. Where a finding offers "X, or Y", pick one, say which in a line, and keep the spec in step.

## Changes

| File | Change |
|------|--------|
| `src/dispatch/orchestrator.rs` | `write_mcp_config` returns `Result`; `launch_orchestrator` fails without a config |
| `src/dispatch/caller_identity.rs` | same for `write_mcp_config_at` / `write_agent_mcp_config` where no spec rule names the fallback |
| `src/setup/config.rs` | `dispatch_entry_with_header` returns the read error |
| `src/runtime/orchestrator_host.rs` | `start_session` silent returns become errors; window listing errors logged; `close_window` honest |
| `src/runtime/orchestrator_wake.rs, src/runtime/orchestrator_inbox.rs` | commit `seen`/`woken` after a successful send; registry parse errors named |
| `src/agent_tree/epic_pane.rs` | "only the companion pane left" counts as lost; notice when tmux cannot answer |
| `spacetime/module/src/orchestrator.rs + twin` | turn needs a live window |
| `docs/specs/orchestrators.allium` | launch-without-identity is a failed launch; turn requires a live session |

## Verification

- [ ] Each finding has a test that fails before the fix and passes after (or, for scripts, a self-test case).
- [ ] `cargo fmt` at the repo root.
- [ ] The task's verify command (`./scripts/verify.sh`) is green.
