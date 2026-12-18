# Store parity and diagnostics

**Goal:** Align bookmark identity, edit ordering, rollback and public UUID errors across both stores.

## Context

Package 10 from the [18 December review](../2026-12-18-codebase-review.md). References are at `7c560c9b`. Check current code and local main for intervening fixes. Start with `docs/specs/tasks.allium`, `docs/specs/epics.allium`, `docs/specs/identifiers.allium`, `docs/specs/spacetime-memory-store.allium`.

## Findings

### R25 · Low · Several reducer refusals also print decimal keys

*Verified.* `spacetime/module/src/board_switch.rs:176,186` `check_board_switch_off`, `orchestrator_memory.rs:286` `check_orchestrator_trouble`, `bookmark.rs:73` `write_bookmark` and `session_request.rs:213–236` `validate_wrap_up_request` and `validate_no_open_session_request` can direct the reader to a task or epic that no MCP call accepts by that spelling. Format the public text with `Uuid::from_u128` and add refusal tests without changing internal keys.

### R29 · Medium · Bookmark identity rules disagree

*Verified, decision needed.* `docs/specs/tasks.allium:1828` `SetBookmark` requires the caller's subscriber identity. `spacetime/module/src/bookmark.rs:55` `write_bookmark` and `src/sync/memory_caller/bookmark.rs:68` accept another nonempty subscriber, and `tests/memory_caller_conformance/bookmarks.rs:148–168` explicitly requires success. Decide whether ADR 0007 permits this. Align direct and task-update writes, tests and spec. Per-subscriber reads still make a wrong-key write invisible to the caller.

### R30 · Medium · A combined memory edit erases a closing run

*Verified.* `src/sync/memory_caller/grouping.rs:295,317` `apply_edit_epic` saves a switch update before applying the fields. Change max parallel and enable ephemeral together on an orchestrated epic with finished children. `src/sync/memory_caller/tasks_epics.rs:177` `recalculate_one` sets `last_closed_at` and `closing_pending`, then the stale switch replaces both. `spacetime/module/src/tasks_epics.rs:1055` `edit_epic` computes the switch after the fields. Stage the complete edit atomically in that order. Compare both stamps and rollback in conformance.

### R31 · Low · Rank overflow leaves a stray group in memory

*Verified.* `src/sync/memory_caller/tasks_epics.rs:300–331` `apply_create_task` routes before the last fallible write. With the largest rank one below `i64::MAX`, `grouping.rs:45` creates a group at MAX, then `creation_rank` at `tasks_epics.rs:944` rejects the unranked task. The live reducer rolls back the group. Stage grouped creation through `whole_or_nothing` and test the complete state after refusal.

## Decisions

Ask the operator through the assigned orchestrator when present. Batch these questions and wait for answers before implementing the affected findings. The proposed fixes above are recommendations. Leave unanswered items unimplemented and identify them at wrap-up. Record behavior decisions in the relevant Allium specs, then add failing tests before changing code.

### R29 · Who may set another subscriber's bookmark under ADR 0007?

Require the caller identity on both write paths, breaking current cross-subscriber writes, or explicitly permit delegated writes, requiring clear authorization and visibility rules.

## Changes

| File | Change |
|---|---|
| `docs/specs/tasks.allium`<br>`docs/specs/epics.allium`<br>`docs/specs/identifiers.allium`<br>`docs/specs/spacetime-memory-store.allium` | Record the agreed rules and edge cases in the applicable specs. |
| `spacetime/module/src/bookmark.rs`<br>`src/sync/memory_caller/bookmark.rs` | Enforce the agreed identity contract on direct and combined writes. |
| `spacetime/module/src/board_switch.rs`<br>`spacetime/module/src/orchestrator_memory.rs`<br>`spacetime/module/src/session_request.rs` | Format public task and epic IDs with the canonical UUID formatter. Include bookmark errors. |
| `spacetime/module/src/tasks_epics.rs`<br>`src/sync/memory_caller/grouping.rs`<br>`src/sync/memory_caller/tasks_epics.rs` | Use the live edit order as reference. Stage grouping and task creation atomically. Coordinate switch edits with WP01. |
| `tests/memory_caller_conformance/bookmarks.rs`<br>`tests/memory_caller_conformance.rs` | Check both stores and caller identities, including failure state. |

## Verification

- [ ] Exercise direct and task-update bookmarks with two subscribers. Combine max parallel and ephemeral changes and compare both closure fields. Force overflow after grouping and compare all rows. Parse refusal UUIDs for every changed reducer.
- [ ] For reducer changes, mirror shared rules in `src/sync/memory_caller/`, update `tests/memory_caller_conformance.rs` and the relevant reducer tests, and check both rules versions. Run `./scripts/build-managed-module.sh`, `./scripts/regenerate-spacetime-bindings.sh`, `./scripts/check-spacetime-module.sh` and `cargo test --test memory_caller_conformance`.
- [ ] Run `./scripts/check-allium.sh` and check spec agreement. Run the root suite with `cargo test --no-fail-fast > /tmp/t.txt 2>&1; echo $?`. Check the status and any skips. Use the task's Verify command from `task_search` before rebase.
