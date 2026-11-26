# MCP handlers return store errors

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** MCP handlers treat only NotFound and UndecodableTask as absent and return every other store error to the caller.

## Context

This work package addresses findings from the codebase review `docs/plans/2026-11-25-codebase-review.md` (task rhea2, #99236; range `21c3c66d..c1b2aa84`). Each finding below is copied from the report: it carries its severity, its sites as `path::symbol`, a failure scenario and a suggested fix. Re-read the code at HEAD before you change it: `main` moves.

The operator's rule for this round: an unexpected case returns an error; it does not fall back silently. A fallback a spec rule names is fine. This repo works spec first: change the relevant `docs/specs/*.allium` file, then tests (confirm they fail), then code. Mirror every module rule change in `src/sync/memory_caller/` and cover it in `tests/memory_caller_conformance/`.

## Findings

### 🟡 E8

**E8. Medium — MCP handlers turn store errors into "absent" or "empty".** `src/mcp/handlers/hooks.rs::handle_pane_view` (`get_task(..).await.ok()`, from 832494ad), `::handle_pane_resume` (a store error reads "that task is not on the board"), `::undelivered_hint` (`.ok()?`); `src/mcp/handlers/learnings.rs` (`learning_record`'s similar-entry lookup: warn and `vec![]`); `src/mcp/handlers/tasks/archived.rs` (warn and `None`); `src/mcp/handlers/tasks/mod.rs::plan_goal`; `src/mcp/handlers/types.rs::task_ref`, `::epic_ref`; `src/mcp/handlers/work_packages.rs` (`get_task(..).ok()` per item); `src/mcp/handlers/keybindings.rs::next_keys` (`read_override_entries(..).unwrap_or_default()`); `src/mcp/handlers/tasks/wrap_up.rs` (`token_text.trim().parse().unwrap_or(0)`); `src/mcp/middleware.rs::extract_caller_identity` (`v.to_str().ok()`: a garbled identity header reads as absent, so another header wins instead of a conflict error); `src/setup/config.rs::dispatch_entry_with_header` (`read_json_file(..).ok().flatten()?`, which feeds E2). *Verified by the reviewer.* While the store is briefly unreachable, `learning_record` reports "no similar entries" and records a duplicate; the pane shows "task not on the board" for a task that exists. Mapping `NotFound` and `UndecodableTask` to absent is right (`observability.allium: ReadByIdReportsAnUndecodableTask`); other errors are not. Fix: map those two to absent, return everything else as a tool error; `INVALID_PARAMS` for a non-numeric exit token.

## Decisions

None waiting on the operator. Where a finding offers "X, or Y", pick one, say which in a line, and keep the spec in step.

## Changes

| File | Change |
|------|--------|
| `src/mcp/handlers/{hooks,learnings,types,work_packages,keybindings}.rs, tasks/{archived,mod,wrap_up}.rs` | per the finding |
| `src/mcp/middleware.rs` | garbled identity header is an error |
| `src/setup/config.rs` | (if not done in package 1) `dispatch_entry_with_header` |
| `tests` | a handler test per changed path with a failing store |

## Verification

- [ ] Each finding has a test that fails before the fix and passes after (or, for scripts, a self-test case).
- [ ] `cargo fmt` at the repo root.
- [ ] The task's verify command (`./scripts/verify.sh`) is green.
