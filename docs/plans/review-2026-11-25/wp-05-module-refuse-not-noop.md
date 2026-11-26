# Module reducers refuse instead of no-op

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Module reducers return an error for a missing row, a refused write or a broken epic chain instead of succeeding silently.

## Context

This work package addresses findings from the codebase review `docs/plans/2026-11-25-codebase-review.md` (task rhea2, #99236; range `21c3c66d..c1b2aa84`). Each finding below is copied from the report: it carries its severity, its sites as `path::symbol`, a failure scenario and a suggested fix. Re-read the code at HEAD before you change it: `main` moves.

The operator's rule for this round: an unexpected case returns an error; it does not fall back silently. A fallback a spec rule names is fine. This repo works spec first: change the relevant `docs/specs/*.allium` file, then tests (confirm they fail), then code. Mirror every module rule change in `src/sync/memory_caller/` and cover it in `tests/memory_caller_conformance/`.

## Findings

### 🟡 E9

**E9. Medium — module reducers succeed silently on a missing row or a refused write.** `spacetime/module/src/tasks_epics.rs::patch_task`, `::patch_task_row` and `learning.rs::patch_learning` (missing row is `Ok`; `delete_learning` and `mark_learnings_sorted` refuse); the dead `Err` arm in `src/service/tasks/crud.rs::record_peer_message_sent`; `feed.rs::keep_left_feed_task` (`patch_task_row(..).is_err() => return`, `let _ = write_task`) and `::upsert_feed_item` (`let _ = write_task`), mirrored in `src/sync/memory_caller/feed.rs`; `src/sync/memory_caller/dispatch_requests.rs::fail_open_dispatch_requests_of`; `orchestration.rs::covering_orchestration` (a missing ancestor or depth overflow is `None`, so `check_start_limit` applies no limit) and `learning.rs::surviving_ancestor` (depth overflow is 0, which archives); `tasks_epics.rs::delete_epic_subtree` (`if depth > MAX_EPIC_DEPTH { return; }` deletes the ancestors, leaves the deep part and reports success; found by P_twin, *Verified by the reviewer*); `orchestration.rs::check_switch_orchestrator_on` (the same `None` allows a nested second orchestrator); `dispatch_request.rs::dispatch_request_deadline` and `session_request.rs::session_request_deadline` (`Err(_) => String::new()`); `request_retention.rs::prunable_requests` (`_ => true` prunes an unknown kind); `feed.rs::managed_role_title` (`_ => "Reviews"`); `pr_status.rs` (an unknown review decision becomes `awaiting_review`). *Verified by the reviewer.* Example: a feed task whose item left is refused the patch into done; the reducer returns `Ok`, `left_feed` stays unset, and every cycle retries invisibly. The hook no-op on a gone task is designed (`agent-health.allium`); `BatchSubStatusPatchSkipsIllegalEntries` is designed. Fix: refuse a missing row in `patch_task` and `patch_learning` (hooks keep their own no-op entry); propagate `write_task`; `Err` on a broken chain and an unparseable stamp; unknown kinds and roles are refusals. **(D3)**

### 🟢 X6

**X6. Low-Medium — fix for J1 → a kept card moved to backlog is deleted next cycle.** `spacetime/module/src/feed.rs::left_feed_is_deleted`, `::delete_stale_feed_tasks_in_epic`, twin `src/sync/memory_caller/feed.rs`. *Verified by the reviewer.* Fix: require `!task.left_feed`; `feeds.allium`; conformance case.

### 🟢 Z2

**Z2. Low — `rescope_epic_learnings` accepts any target and has no production caller.** `spacetime/module/src/learning.rs::rescope_epic_learnings`, `src/store/queries/learnings.rs::rescope_epic_learnings`, twin `apply_rescope_epic_learnings`. *Verified by the reviewer.* cda08f15 removed the `visible_epic(to)` check; the reducer rewrites `scope_ref` to any integer. Epic deletes rescope in-transaction now, so only tests call it. Fix: delete reducer, trait method and twin (`no-test-only-code`).

### 🟢 Z3

**Z3. Low — the usage cap argument is clamped silently.** `spacetime/module/src/config.rs::record_usage_event` (`cap.max(USAGE_EVENT_CAP)`), twin, `src/store/queries/usage.rs::record_usage_event_with_cap`. *Verified by the reviewer.* Fix: drop the argument at the next bindings change, or refuse a cap other than the constant.

### 🟢 Z5

**Z5. Low — seed normalisers leave no trace.** `spacetime/module/src/learning.rs::retired_task_scoped_learning` (`scope_ref = ""`, which "covers every repo" if ever approved), `seed.rs::seed_learnings`, `tasks_epics.rs::with_fit_sub_status`. The normalising is designed (`spacetime-seed.allium: SeedsNormaliseLikeMigrations`). *Verified by the reviewer.* Fix: keep the original `scope_ref` text; return the count changed.

### 🟢 Z6

**Z6. Low — hook reducer residues.** `spacetime/module/src/agent_state.rs::expire_background_wait` keeps a discarded `now` (`let _ = now;`); `::try_record_stop` checks status before the host. *Verified by the reviewer.* Fix: remove `now` at the next bindings change.

### 🟢 Z8

**Z8. Low-Medium (plausible) — non-approved epic learnings keep a dead `scope_ref`.** `spacetime/module/src/learning.rs::rescope_learnings_of_deleted_epics` archives only approved rows on a root-level delete; `::patch_learning` can later approve one with no epic check, and the orphan sweep ran once (rules 72). Fix: archive or reject every orphan at delete, or check the epic when approving.

## Decisions

These were decided by the operator on 2026-11-26 (report §5). Follow them; do not ask again. Any other fork the findings leave open (for example "X, or Y") is an implementation choice: pick one and state it in a line.

- **D3. `patch_task`/`patch_learning` on a missing row.** Recommend: refuse; the hook reducers keep their designed no-op through their own entry point. Affects E9.

**Decided 2026-11-26** (the operator chose the recommendation in all four questions asked): **D1** show unreadable rows — an unknown value makes the row unreadable instead of defaulted, every read reports its unreadable rows (a board count, an MCP error), and a dropped row never drives a kill or a delete; this replaces the "Soft-fail decoding" convention. **D2** the task and epic editors refuse a save with any parse error and keep the text. **D6** the store refuses an orchestrator close of a task with a live agent or an open PR, and of a task on another machine; the orchestrator raises a waiting item instead. **D8** merge runbooks compare the author login with the configured bot list, always re-check the author, and mark PR text as untrusted. For **D3, D4, D5 and D7** the specs are silent, so the operator's no-fallback rule applies and the recommendation below is taken: refuse a missing row (hooks keep their designed no-op); refuse a launch whose settings or default-branch read fails; abort on an unreadable pin; send a Stop marked "counts unknown", and record in the spec that every local process is trusted.

## Changes

| File | Change |
|------|--------|
| `spacetime/module/src/{tasks_epics,learning,feed,orchestration,dispatch_request,session_request,request_retention,pr_status,config,agent_state,seed}.rs` | per the findings |
| `src/sync/memory_caller/*` | mirror every change |
| `src/service/tasks/crud.rs` | remove the dead `Err` arm in `record_peer_message_sent` or make it real |
| `src/store/queries/learnings.rs, usage.rs` | drop `rescope_epic_learnings`; cap argument |
| `docs/specs/*.allium` | spec first for each behaviour change (D3); feeds.allium for X6 |
| `tests/memory_caller_conformance/` | a case per changed rule |
| `RULES_VERSION / BOARD_RULES_VERSION` | bump together |

## Verification

- [ ] Each finding has a test that fails before the fix and passes after (or, for scripts, a self-test case).
- [ ] `cargo fmt` at the repo root.
- [ ] The task's verify command (`./scripts/verify.sh`) is green.
