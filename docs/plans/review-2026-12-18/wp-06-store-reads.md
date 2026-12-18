# Store reads and panes

**Goal:** Distinguish unavailable store rows from absent results in board hooks, pane views and resume checks.

## Context

Package 06 from the [18 December review](../2026-12-18-codebase-review.md). References are at `7c560c9b`. Check current code and local main for intervening fixes. Start with `docs/specs/sync.allium`, `docs/specs/board-orchestrator.allium`, `docs/specs/agent-tree.allium`, `docs/specs/agent-health.allium`, `docs/specs/epic-pane.allium`.

## Findings

### R13 · Medium · A board Stop can reach the epic reducer

*Verified.* B5's fix (`16488a3b`) did not extend to the new board role. `src/store/queries/orchestrators.rs:122–141` `board_orchestrator_named` answers absent from cleared rows. `src/mcp/handlers/hooks.rs:109–131` `observe_orchestrator` routes any miss or decode error to the epic path. The board loses its turn stamp and down-item recovery. `src/mcp/handlers/dispatch.rs:1533` `board_orchestrator_gate` and `orchestrator_memory.rs:734,1286` also risk false misses on board, note or approval reads. Use typed complete reads, route Stop by a known role or resolve inside one reducer, and extend the incomplete-row tests to every role. ADR 0003 requires a mechanical guard on new keyed misses.

### B7 · Low · Pane views and hook failures during reconnect

*Verified.* `src/mcp/handlers/hooks.rs:165,318` returns successful empty lists while rows are unavailable. `observe` at `:510` reports a hook failure, potentially on every call. Distinguish outage from empty data and test the chosen view and warning frequency through recovery.

### B12 · Low · Pane resume skips the hide-list check

*Verified.* `src/mcp/handlers/hooks.rs:437` bypasses the unreadable-list refusal used by `src/mcp/handlers/tasks/resume.rs:49`. Share the check or specify the pane exception, then cover both entry points.

## Decisions

Ask the operator through the assigned orchestrator when present. Batch these questions and wait for answers before implementing the affected findings. The proposed fixes above are recommendations. Leave unanswered items unimplemented and identify them at wrap-up. Record behavior decisions in the relevant Allium specs, then add failing tests before changing code.

### R13 · Where should Stop resolve the role?

Route by verified session role with typed read failures, extending role checks on the host, or resolve atomically in the module, adding a shared request and parity work.

### B7 · What should panes and hooks show during reseed?

Retain a clearly marked stale view and warn once per outage, requiring state and a reset, or replace it with a reconnecting view and report each failed hook, which can be noisy.

### B12 · Should pane resume refuse an unreadable hide-list?

Share the normal refusal, blocking launches until repair, or specify an explicit pane exception, allowing an action the other entry points refuse.

## Changes

| File | Change |
|---|---|
| `docs/specs/sync.allium`<br>`docs/specs/board-orchestrator.allium`<br>`docs/specs/agent-tree.allium`<br>`docs/specs/agent-health.allium`<br>`docs/specs/epic-pane.allium` | Record the agreed rules and edge cases in the applicable specs. |
| `src/store/queries/orchestrators.rs` | Separate complete absence, decode failure and incomplete reads. Extend the ADR 0003 check for new keyed reads. |
| `src/mcp/handlers/hooks.rs`<br>`src/mcp/handlers/tasks/resume.rs` | Keep role routing correct, signal reconnects and apply the chosen hide-list policy. |
| `src/mcp/handlers/dispatch.rs`<br>`src/mcp/handlers/orchestrator_memory.rs` | Propagate typed failures through the gate, notes and approval lookup. Coordinate with WP07 and WP11. |

## Verification

- [ ] Clear and reseed rows around Stop for both roles, including a decode error. Assert correct turn stamps and recovery. Exercise both pane endpoints, repeated hooks in two outages, failed note and approval reads, and pane versus normal resume with a malformed list.
- [ ] For reducer changes, mirror shared rules in `src/sync/memory_caller/`, update `tests/memory_caller_conformance.rs` and the relevant reducer tests, and check both rules versions. Run `./scripts/build-managed-module.sh`, `./scripts/regenerate-spacetime-bindings.sh`, `./scripts/check-spacetime-module.sh` and `cargo test --test memory_caller_conformance`.
- [ ] Run `./scripts/check-allium.sh` and check spec agreement. Run the root suite with `cargo test --no-fail-fast > /tmp/t.txt 2>&1; echo $?`. Check the status and any skips. Use the task's Verify command from `task_search` before rebase.
