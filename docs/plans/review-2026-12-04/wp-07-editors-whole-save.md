# Editors save whole or nothing

**Goal:** The task and epic editors refuse a save with parse errors, and one epic save is one store call.

## Context

This work package addresses findings from the codebase review `docs/plans/2026-12-04-codebase-review.md` (task #99544). Findings with ids E, I, O, X, Z, G come from `docs/plans/2026-11-25-codebase-review.md` and are still open in the tree at `315e86b2`; their status row from the 2026-12-04 report says which sites remain. Check each against the live tree before you change it: `main` moves.

## Findings

### 🟡 T11

**T11. Low (D11: one call) — saving the epic editor makes up to three reducer calls.** `src/runtime/editor.rs` (fields, `write_group_by_repo`, `write_orchestration_change`); `docs/specs/epics.allium: EditEpic` (from `cef03179`). *Verified by the reviewer.* The spec allows it; the operator's one-change-one-call rule does not. A refused grouping write leaves the fields and the orchestrator change applied. Fix: an ADR that accepts it, or one reducer variant (twin, conformance).

### Notes

D2 (2026-11-26): the task and epic editors refuse a save with any parse error and keep the text for a re-open (`src/editor.rs::apply_task_editor_fields`, `src/runtime/editor.rs::finalize_task_edit`; today "Edit accepted with parse errors" saves and clears the field). D11 (2026-12-04): one epic editor save is one reducer call, so a refused part leaves nothing applied.

## Changes

| File | Change |
|------|--------|
| `src/editor.rs, src/runtime/editor.rs` | refuse on any parse error; keep the text |
| `spacetime/module/src/tasks_epics.rs + twin` | an `update_epic` variant that takes fields, group_by_repo and the orchestration switch in one transaction |
| `tests/memory_caller_conformance/` | cases for the new reducer |
| `docs/specs/tasks.allium: EditTask, epics.allium: EditEpic` | spec first |
| `spacetime/module/src/rules.rs, src/sync/rules_gate.rs` | bump together; rebuild module and bindings |

Behaviour changes start in the spec (`docs/specs/*.allium`), then tests, then code. A module change is mirrored in `src/sync/memory_caller/` and covered in `tests/memory_caller_conformance/`.

## Verification

- [ ] Run `cargo fmt` at the repo root
- [ ] Run the task's verify command (from `task_search`) green
- [ ] `cargo test --no-fail-fast > /tmp/t.txt 2>&1; echo $?` exits 0
- [ ] A test: `TAG: bgu` refuses the save and keeps the text
- [ ] A test: a refused grouping write leaves the epic fields unchanged
