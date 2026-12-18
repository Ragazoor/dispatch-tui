# Cleanups

**Goal:** Protect pending answers and hook state, version trajectories and correct tool and board-read documentation.

## Context

Package 11 from the [18 December review](../2026-12-18-codebase-review.md). References are at `7c560c9b`. Check current code and local main for intervening fixes. Start with `docs/specs/epic-pane.allium`, `docs/specs/observability.allium`, `docs/specs/mcp-task-tools.allium`, `docs/specs/agent-health.allium`.

## Findings

### R18 · Low · A second answer overwrites the first answer's pending state

*Verified.* `src/decisions.rs:135–163` `DecisionsSection::send` and `replied` share a single pending ID and destination. Send A, move to B, send B, then return to A before the first reply. Enter can resubmit A, and A's reply can use B's target. `src/agent_tree/epic_pane.rs:93` `AnswerRequests` queues both. Preserve per-item pending targets or permit only one outstanding send. Test A, B, A against `SendAnswer` and `AnswerTaken`.

### R26 · Low · Trajectory readers cannot distinguish two schemas

*Verified.* `src/mcp/trajectory.rs:20,103,173` `append_entry` emits a UUID string under the same `1.0.0` as integer IDs. `docs/specs/observability.allium:67,126` still specifies Integer. Decide the version boundary and old-file reader policy. Update the schema and test both retained numeric files and new UUID entries.

### R27 · Low · Tool guidance contradicts supported operations

*Verified.* `src/mcp/handlers/dispatch.rs:703,925,999` `mcp_tools!` misses board rule reads, the keeps-dying resolution exception and Codex resume. `src/mcp/handlers/orchestration.rs:222` `task_lines` ends with an empty “on” after host removal. `src/mcp/handlers/message.rs:134` promises a reply prefix beginning with a UUID, while the actual header starts with a label. Align tools/list and replies with routing, including callers without a reply address. Test the public strings.

### R32 · Low · The board read contract omits four required traits

*Verified.* `docs/invariants.md:19` lists three supertraits. A test double built to that description lacks work packages, both request types and row completeness required by `src/store/board_reads.rs:73` `BoardReads`. Update the description to point at the authoritative trait and distinguish its own methods from inherited reads.

### C2 · Low · A dropped busy change counts as delivered

*Plausible.* `spacetime/module/src/agent_state.rs:581` ignores the report in review. `plugin/hooks/session-state.ts:22` records success and can suppress retries. A busy report before prompt submission or idle after Stop can leave stale state. Align accepted states and acknowledgements in the reducer, memory caller and hook.

### C3 · Low · A delayed tool report can clear an interrupt

*Plausible.* `src/service/tasks/crud.rs:704` stamps receipt time. `src/models/agent_events.rs:346` therefore sees an earlier tool completion that arrived after Interrupt as newer. Preserve the chosen event precedence across independent hook requests and test reversed delivery.

## Decisions

Ask the operator through the assigned orchestrator when present. Batch these questions and wait for answers before implementing the affected findings. The proposed fixes above are recommendations. Leave unanswered items unimplemented and identify them at wrap-up. Record behavior decisions in the relevant Allium specs, then add failing tests before changing code.

### R18 · Can answers be outstanding concurrently?

Keep independent pending destinations, adding state per item, or allow only one pending send, blocking unrelated answers until it finishes.

### R26 · What is the trajectory version boundary?

Start new versioned files and retain legacy readers, increasing file management, or version each entry and support mixed logs, increasing parser complexity.

### C2 · Which busy reports count in review?

Accept both running and review reports with session checks, expanding the writable states, or clear on transition and acknowledge only applied reports, requiring retry coordination.

### C3 · What evidence may clear an interrupt?

Carry event occurrence order from the hook, adding timestamp or sequence handling, or require a later explicit activity signal, potentially keeping an interrupt visible longer.

## Changes

| File | Change |
|---|---|
| `docs/specs/epic-pane.allium`<br>`docs/specs/observability.allium`<br>`docs/specs/mcp-task-tools.allium`<br>`docs/specs/agent-health.allium` | Record the agreed rules and edge cases in the applicable specs. |
| `src/decisions.rs`<br>`src/agent_tree/epic_pane.rs` | Associate replies with the original item and destination. Suppress duplicate pending sends. |
| `src/mcp/trajectory.rs` | Emit the agreed schema version and test old and new records. |
| `src/mcp/handlers/dispatch.rs`<br>`src/mcp/handlers/orchestration.rs`<br>`src/mcp/handlers/message.rs` | Align tool listings, task lines and reply guidance with actual behavior. Coordinate with WP04 and WP06. |
| `docs/invariants.md`<br>`src/store/board_reads.rs` | Check the trait definition and correct the guide, preserving the existing read interface. |
| `spacetime/module/src/agent_state.rs`<br>`src/sync/memory_caller/agent_state.rs`<br>`plugin/hooks/session-state.ts` | Implement matching busy and acknowledgement rules. |
| `plugin/hooks/scripts/task-status-hook`<br>`src/service/tasks/crud.rs`<br>`src/models/agent_events.rs` | Preserve the chosen event ordering through receipt and activity classification. |

## Verification

- [ ] Send A, B, A and return replies out of order. Exercise retained numeric and new UUID trajectories, tool strings with and without reply addresses, and compare the guide to BoardReads. Run both orders of busy versus prompt, idle versus Stop and interrupt versus delayed tool completion. Use deterministic events.
- [ ] For reducer changes, mirror shared rules in `src/sync/memory_caller/`, update `tests/memory_caller_conformance.rs` and the relevant reducer tests, and check both rules versions. Run `./scripts/build-managed-module.sh`, `./scripts/regenerate-spacetime-bindings.sh`, `./scripts/check-spacetime-module.sh` and `cargo test --test memory_caller_conformance`.
- [ ] Run `./scripts/check-allium.sh` and check spec agreement. Run the root suite with `cargo test --no-fail-fast > /tmp/t.txt 2>&1; echo $?`. Check the status and any skips. Use the task's Verify command from `task_search` before rebase.
