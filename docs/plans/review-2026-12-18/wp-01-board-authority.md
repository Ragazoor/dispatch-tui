# Board orchestrator authority

**Goal:** Protect live agents, active switches and open decisions when the board orchestrator changes a task or epic.

## Context

Package 01 from the [18 December review](../2026-12-18-codebase-review.md). References are at `7c560c9b`. Check current code and local main for intervening fixes. Start with `docs/specs/tasks.allium`, `docs/specs/board-orchestrator.allium`, `docs/specs/epics.allium`, `docs/specs/orchestrators.allium`.

## Findings

### R1 · High · A board status edit can close a live agent

*Verified.* `src/mcp/handlers/orchestration.rs:158` `change_actor` encodes the board orchestrator as an agent. `spacetime/module/src/orchestrator_memory.rs:182` `check_orchestrator_move` checks only the epic prefix. This reopens Y2 (`76568dc4` → `0c63ad5d`). A board `task_update` to backlog passes and `tasks_epics.rs:1556` requests window teardown. Apply `change_record.rs:58` `is_orchestrator_actor` to the live-window check, retain epic identity validation, and run a conformance matrix for both orchestrators and an ordinary agent. See `OrchestratorMoveKeepsAWorkingAgent`.

### R2 · High · A board move can silently switch off an orchestrator

*Verified.* `src/mcp/handlers/epics.rs:465–507` `handle_epic_update` and `src/store/mod.rs:729` `switches_a_move_turns_off` check a snapshot. A parent-only edit carries no board origin. Enable a switch on the destination after the check. `spacetime/module/src/tasks_epics.rs:1153` `patch_epic_row` now runs `orchestration.rs:446–471`, removing the moved switch and resolving its unanswered items. The reply lists no removals. The check added in `af786784` must run against committed inputs in the reducer. Preserve the board origin, refuse before mutation, mirror in memory and assert parent, switch and items survive. See `BoardOrchestratorToolsOnly`.

### R28 · Medium · A lifetime edit can bypass an explicit close

*Verified, decision needed.* `src/mcp/handlers/epics.rs:524` `board_orchestrator_refusal` checks only explicit Done. On a backlog epic with finished children and an open item, a board edit setting only `ephemeral=true` reaches `spacetime/module/src/tasks_epics.rs:1131,1156` `patch_epic_row`. `support.rs:90` `recalculated_status` can close it without a logged reason. Resolve `BoardOrchestratorClosesEpic` against `UpdateEpicViaMcp`. Either require the guarded close in this case or specify and test the automatic exception.

## Decisions

Ask the operator through the assigned orchestrator when present. Batch these questions and wait for answers before implementing the affected findings. The proposed fixes above are recommendations. Leave unanswered items unimplemented and identify them at wrap-up. Record behavior decisions in the relevant Allium specs, then add failing tests before changing code.

### R1 · Which moves must both orchestrator roles refuse for a live task?

Share the live-window guard across roles, limiting unattended recovery, or define a separate audited override, adding a new authorization path.

### R2 · What should a parent edit do if it would now deactivate a switch?

Reject the edit atomically and require a retry, or require explicit approval of the exact removals and add a confirmation flow. Neither option should silently retire new items.

### R28 · Does changing lifetime count as closing when every child is done?

Apply the guarded close including the reason and open-item checks, which may block a settings edit, or document the automatic exception, allowing an unlogged close.

## Changes

| File | Change |
|---|---|
| `docs/specs/tasks.allium`<br>`docs/specs/board-orchestrator.allium`<br>`docs/specs/epics.allium`<br>`docs/specs/orchestrators.allium` | Record the agreed rules and edge cases in the applicable specs. |
| `src/mcp/handlers/orchestration.rs`<br>`src/mcp/handlers/epics.rs` | Carry the board actor through task, parent and lifetime edits and surface committed refusals. |
| `src/store/mod.rs`<br>`src/sync/writes.rs` | Preserve origin even for parent-only edits. Keep previews advisory. |
| `spacetime/module/src/orchestrator_memory.rs`<br>`spacetime/module/src/change_record.rs` | Share actor classification while preserving epic identity checks. |
| `spacetime/module/src/tasks_epics.rs`<br>`spacetime/module/src/orchestration.rs`<br>`spacetime/module/src/support.rs` | Decide from current rows before resolving items, moving switches or requesting teardown. |
| `src/sync/memory_caller/grouping.rs`<br>`src/sync/memory_caller/tasks_epics.rs` | Mirror the checks and transactional order. Coordinate combined edits with WP10. |

## Verification

- [ ] Compare both orchestrators and an ordinary agent on live and detached tasks. Interleave a destination switch change before commit. Check the original parent, items and window requests on refusal, then exercise lifetime-only closure with and without open items.
- [ ] For reducer changes, mirror shared rules in `src/sync/memory_caller/`, update `tests/memory_caller_conformance.rs` and the relevant reducer tests, and check both rules versions. Run `./scripts/build-managed-module.sh`, `./scripts/regenerate-spacetime-bindings.sh`, `./scripts/check-spacetime-module.sh` and `cargo test --test memory_caller_conformance`.
- [ ] Run `./scripts/check-allium.sh` and check spec agreement. Run the root suite with `cargo test --no-fail-fast > /tmp/t.txt 2>&1; echo $?`. Check the status and any skips. Use the task's Verify command from `task_search` before rebase.
