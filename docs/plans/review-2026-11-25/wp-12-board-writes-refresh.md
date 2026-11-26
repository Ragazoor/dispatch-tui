# Board writes, refresh and delete teardown

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** The board never writes a stale status over the store, never loses a window on merge, and reports leftovers of a delete truthfully.

## Context

This work package addresses findings from the codebase review `docs/plans/2026-11-25-codebase-review.md` (task rhea2, #99236; range `21c3c66d..c1b2aa84`). Each finding below is copied from the report: it carries its severity, its sites as `path::symbol`, a failure scenario and a suggested fix. Re-read the code at HEAD before you change it: `main` moves.

The operator's rule for this round: an unexpected case returns an error; it does not fall back silently. A fallback a spec rule names is fine. This repo works spec first: change the relevant `docs/specs/*.allium` file, then tests (confirm they fail), then code. Mirror every module rule change in `src/sync/memory_caller/` and cover it in `tests/memory_caller_conformance/`.

## Findings

### 🟡 I4

**I4. Medium — optimistic window releases write the board's stale status over the store's.** `src/tui/update/agent.rs::handle_window_gone`, `::handle_agent_crashed`, `::handle_resumed`; `src/tui/update/epics.rs::release_subtask_windows`; `src/tui/commands/task.rs::PersistFields::from_task` (`StatusWrite::Both`); `src/runtime/tasks.rs::exec_persist_task`. *Verified by the reviewer*; the race window is narrow. The module's HookStop moves a task to review and the window exits; `WindowGone` arrives before the refresh; `handle_agent_crashed` persists `running/crashed` over the store's review. A merged PR's Done can be reverted the same way. `StatusWrite` exists for this and is used only on detach. Fix: window releases write `StatusWrite::Neither`; the crash writes `SubStatusOnly`.

### 🟢 I5

**I5. Low-Medium — `handle_pr_merged` leaks the window when the board's copy is stale.** `src/tui/update/pr.rs::handle_pr_merged`. *Verified by the reviewer.* The module cleared `tmux_window` on merge; if the board's task is missing or not review/done, the handler returns before `KillTmuxWindow`, and nothing else knows the window. Fix: kill whenever a window was passed; gate only the status and notice on the board state.

### 🟢 I6

**I6. Low-Medium (plausible) — the board's list can duplicate, resurrect or blank cards.** `src/tui/update/lifecycle.rs::handle_task_created`, `src/tui/update/epics.rs::handle_epic_created` (append without a duplicate check), `src/tui/update/agent.rs::handle_task_updated` (a late update re-adds a locally deleted card); `::handle_refresh_tasks`, `::tick_dispatching`, `src/tui/update/epics.rs::handle_refresh_epics` with `src/runtime/tasks.rs::read_board` (an empty snapshot right after a reconnect blanks the board and prunes the selection and the dispatching marks). Fix: upsert on Created; ignore ids deleted locally; reads say "not synced" apart from empty.

### 🟡 X5

**X5. Medium-Low — fix for R3 (e0e4b62a) → delete-first gives a wrong retry message; single delete still tears down first.** `src/runtime/tasks.rs::exec_batch_delete`, `src/runtime/epics.rs::exec_delete_epic`, `::exec_cleanup_queues`, `::cleanup_outcome`, `src/tui/update/lifecycle.rs::handle_cleanup_failed`; `src/runtime/tasks.rs::exec_delete_task`. *Verified by the reviewer.* After a delete succeeds and the teardown fails, the board says "Delete the task again to retry" for a row that is gone; a failed window kill counts as success. Fix: a message naming the leftover path; surface the failed kill; delete-first for single delete too, or a spec line that accepts the race.

## Decisions

None waiting on the operator. Where a finding offers "X, or Y", pick one, say which in a line, and keep the spec in step.

## Changes

| File | Change |
|------|--------|
| `src/tui/update/agent.rs, epics.rs, src/tui/commands/task.rs` | window releases use `StatusWrite::Neither`/`SubStatusOnly` |
| `src/tui/update/pr.rs` | kill when a window was passed |
| `src/tui/update/lifecycle.rs, agent.rs, src/runtime/tasks.rs` | upsert on Created; ignore locally deleted ids; "not synced" vs empty |
| `src/runtime/tasks.rs, epics.rs, src/tui/update/lifecycle.rs` | delete leftovers message; failed kill surfaced; single delete delete-first or spec |
| `docs/specs/tasks.allium` | spec the delete outcome |

## Verification

- [ ] Each finding has a test that fails before the fix and passes after (or, for scripts, a self-test case).
- [ ] `cargo fmt` at the repo root.
- [ ] The task's verify command (`./scripts/verify.sh`) is green.
