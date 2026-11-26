# Orchestrator close and curation authority

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** The store refuses an orchestrator close of a working task or a task on another machine, and curation and waiting items have one owner at a time.

## Context

This work package addresses findings from the codebase review `docs/plans/2026-11-25-codebase-review.md` (task rhea2, #99236; range `21c3c66d..c1b2aa84`). Each finding below is copied from the report: it carries its severity, its sites as `path::symbol`, a failure scenario and a suggested fix. Re-read the code at HEAD before you change it: `main` moves.

The operator's rule for this round: an unexpected case returns an error; it does not fall back silently. A fallback a spec rule names is fine. This repo works spec first: change the relevant `docs/specs/*.allium` file, then tests (confirm they fail), then code. Mirror every module rule change in `src/sync/memory_caller/` and cover it in `tests/memory_caller_conformance/`.

## Findings

### 🟡 O1

**O1. Medium — the orchestrator closes a working task, kills its window and closes its PR.** `spacetime/module/src/orchestrator_memory.rs::orchestrator_close_task`, `::check_orchestrator_close`; `session_request.rs::close_task`, `::close_has_host_work`; `src/service/tasks/session.rs::close_pr_of_exit`; twin `src/sync/memory_caller/orchestrator_memory.rs::apply_orchestrator_close_task`. *Verified by the reviewer.* Chain: d5b46828 (orchestrator closes a task of its epic) → a close of a running or review task with a PR url writes a close row; the host kills the agent and runs `gh pr close`. `orchestrators.allium: OrchestratorClosesATask` says a working agent "is a question for the operator, not a close"; only the prompt enforces it. Fix: refuse in `check_orchestrator_close` (shared with the twin) when the task is running or review with a live window or a PR url; conformance case. **(D6)**

### 🟡 O2

**O2. Medium — an orchestrator close of a task on another host reports Done and leaves the agent running.** `orchestrator_memory.rs::orchestrator_close_task`, `::covered_task`; `session_request.rs::request_close_teardown` (a caller that cannot act for the task's host "just gets no row"). *Verified by the reviewer* (two reviewers). The orchestrator on host A closes a task running on host B: the task is Done, B's window, worktree and agent stay alive, and nothing says so. Fix: refuse when the task's host is not the orchestrator's host, as the start path does. **(D6)**

### 🟡 O8

**O8. Medium (plausible) — curation and waiting items.** `src/models/epics.rs::epic_held` with `src/service/learnings.rs::list_for_curation` (an epic stops holding its entries when it is Done, but the orchestrator curates after Done and before its summary, so the gardener lists the same entries and both fold and delete them; the list is built from four separate reads); `spacetime/module/src/orchestrator_memory.rs::check_resolve_waiting_item` (an already-resolved item returns `Ok`, while `orchestrators.allium: WaitingItemResolved` says `requires: item.is_open`); `src/mcp/handlers/learnings.rs::resolve_caller` (the caller is the `task_id` argument and `_identity` is ignored, so an agent records learnings as another task); `plugin/skills/fix/SKILL.md` Step 5 (marks a task ready after `task_dispatch` failed, so the orchestrator retries the same failure). *Verified by the reviewer* except the race. Fix: hold entries until the summary entry exists; refuse a resolved item or change the spec; check the identity against `task_id`; leave a failed dispatch unmarked.

### 🟢 O6

**O6. Low — ready marks.** `spacetime/module/src/orchestration.rs::check_mark_task_ready` (`marked_by = "agent"` accepts any `agent_name`); `src/tui/update/orchestrators.rs::handle_toggle_ready` (R clears a mark an agent set, *Plausible* against `ReadyShowsOnTheCard`). *Verified by the reviewer.* Fix: require the agent to exist; R toggles only the operator's mark, if the spec agrees.

### 🟢 Z7

**Z7. Low-Medium — conformance has no negative authority cases for the orchestrator reducers, and two twin reducers are not atomic.** `tests/memory_caller_conformance/orchestrators.rs` drives only the accepted host owner; no case sends a wrong sender or host to the 12 host-scoped reducers, and `require_acting_for` sits in each reducer and each twin separately, so dropping it on one side passes. `src/sync/memory_caller/orchestrator_memory.rs::apply_orchestrator_request_dispatch` and `::apply_orchestrator_close_task` drop the lock between the check, the write and the log entry. `record_orchestrator_answer`, `record_orchestrator_summary` and `remove_epic_note` have one accepted call each. The name rule lives in three places (`orchestrator.rs::name_taken`, `agent.rs::name_held` and its twin). *Verified by the reviewer* (P_twin). Fix: one table-driven negative test; `_locked` apply helpers; `name_held` calls `name_taken`.

## Decisions

These were decided by the operator on 2026-11-26 (report §5). Follow them; do not ask again. Any other fork the findings leave open (for example "X, or Y") is an implementation choice: pick one and state it in a line.

- **D6. Orchestrator close of a working task or a task on another host.** Recommend: refuse both and point to a waiting item. Affects O1, O2.

**Decided 2026-11-26** (the operator chose the recommendation in all four questions asked): **D1** show unreadable rows — an unknown value makes the row unreadable instead of defaulted, every read reports its unreadable rows (a board count, an MCP error), and a dropped row never drives a kill or a delete; this replaces the "Soft-fail decoding" convention. **D2** the task and epic editors refuse a save with any parse error and keep the text. **D6** the store refuses an orchestrator close of a task with a live agent or an open PR, and of a task on another machine; the orchestrator raises a waiting item instead. **D8** merge runbooks compare the author login with the configured bot list, always re-check the author, and mark PR text as untrusted. For **D3, D4, D5 and D7** the specs are silent, so the operator's no-fallback rule applies and the recommendation below is taken: refuse a missing row (hooks keep their designed no-op); refuse a launch whose settings or default-branch read fails; abort on an unreadable pin; send a Stop marked "counts unknown", and record in the spec that every local process is trusted.

## Changes

| File | Change |
|------|--------|
| `docs/specs/orchestrators.allium` | OrchestratorClosesATask requires: no live agent, no PR url, same host (D6); WaitingItemResolved idempotence settled |
| `spacetime/module/src/orchestrator_memory.rs` | `check_orchestrator_close` refusals; `check_resolve_waiting_item` |
| `spacetime/module/src/session_request.rs` | no silent "no row" for a close the caller cannot tear down |
| `src/sync/memory_caller/orchestrator_memory.rs` | mirror; `_locked` helpers for atomicity |
| `spacetime/module/src/orchestration.rs + twin` | ready-mark agent must exist |
| `src/models/epics.rs, src/service/learnings.rs` | hold entries until the summary entry exists |
| `src/mcp/handlers/learnings.rs` | `resolve_caller` checks the identity |
| `src/tui/update/orchestrators.rs` | R toggles only the operator mark (if the spec agrees) |
| `plugin/skills/fix/SKILL.md` | leave a failed dispatch unmarked |
| `tests/memory_caller_conformance/orchestrators.rs` | negative sender/host cases; close refusals |
| `RULES_VERSION / BOARD_RULES_VERSION` | bump together if module rules change |

## Verification

- [ ] Each finding has a test that fails before the fix and passes after (or, for scripts, a self-test case).
- [ ] `cargo fmt` at the repo root.
- [ ] The task's verify command (`./scripts/verify.sh`) is green.
