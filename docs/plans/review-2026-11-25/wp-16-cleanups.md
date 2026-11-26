# Cleanups

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Small silent fallbacks, test-only helpers and stale text are fixed.

## Context

This work package addresses findings from the codebase review `docs/plans/2026-11-25-codebase-review.md` (task rhea2, #99236; range `21c3c66d..c1b2aa84`). Each finding below is copied from the report: it carries its severity, its sites as `path::symbol`, a failure scenario and a suggested fix. Re-read the code at HEAD before you change it: `main` moves.

The operator's rule for this round: an unexpected case returns an error; it does not fall back silently. A fallback a spec rule names is fine. This repo works spec first: change the relevant `docs/specs/*.allium` file, then tests (confirm they fail), then code. Mirror every module rule change in `src/sync/memory_caller/` and cover it in `tests/memory_caller_conformance/`.

## Findings

### 🟢 E14

> **Scope in this package:** The sites not in packages 7 and 15: `session_exists`, `enter_split_outcome`, `newest_named` (if not done in package 1), `exec_refresh_budget`, `abort_after_conflict`, `snapshot.rs::max_of`/`canonical_rows`, `recorded_module_hash` (if not done in package 10).

**E14. Low — smaller host fallbacks.** *Verified by the reviewer* unless noted. `src/git.rs::detect_default_branch` and `::detect_default_branch_async` fall back to `"main"` on any failure, used by `src/dispatch/agents.rs` when no base is given (**D4**); `src/tmux.rs::session_exists` (error is "no"); `src/runtime/split.rs::enter_split_outcome` (`Err(_) => EnterFailed::NoTmux`); `src/runtime/orchestrator_inbox.rs::newest_named` (`filter_map(ok)` ×3, a schema change reads "no session named X"); `src/runtime/budget.rs::exec_refresh_budget` (a corrupt snapshot reads as no budget); `src/git.rs::abort_after_conflict` (a failed `git status` reports "conflicted: none"); `src/spacetime/snapshot.rs::max_of`, `::canonical_rows` (*Plausible*); `src/spacetime/managed_store.rs::FileModuleHashRecord::recorded_module_hash` (unreadable reads as unrecorded and republishes); `src/models/paths.rs::expand_tilde_with_home` (no usable home leaves `~/x`); `self.home.to_str()` in `src/runtime/tasks.rs::exec_cleanup_queues` and `src/mcp/handlers/learnings.rs::handle_record_learning` (a non-UTF-8 home disables expansion); `src/service/tasks/crud.rs::normalize_repo_and_plan` (`canonicalize(..).unwrap_or_else` stores a missing plan path). Fix: return the error in each; the designed ones (`tmux.rs::has_window_or_assume_present`, `agent-health.allium: OnlyADefiniteAbsenceIsGone`) stay.

### 🟢 Z4

**Z4. Low — the created-epic reply is rebuilt on the board; `sync_dir` fails after the rename landed.** `src/store/queries/epics.rs::create_epic_configured` (re-derives `settle_new_epic`'s `feed_command_set_by`); `src/atomic_write.rs::sync_dir`, `::write_with`, `::create_new_bytes` (returns `Err` after `persist_noclobber` succeeded; a retry then sees `Ok(false)`). *Verified by the reviewer.* Fix: read the row back or return the id only; report "written but not durable".

### 🟢 X7

> **Scope in this package:** Only `hold_command` and `new_noop` (test-only) and the stale "unfollowed" comment in `confirm_removed`; the home-tag clear is in package 8.

**X7. Low — small residues.** `src/dispatch/split_panes.rs::respawn_pinned_pane`, `::clear_home_tag` (warn and continue; a later launch can abort as `BoardWindowSurvived`); `src/keep_awake.rs::hold_command` and `src/embeddings.rs::EmbeddingService::new_noop` have only test callers (`no-test-only-code`); `src/store/queries/mod.rs::confirm_removed` still says "unfollowed". *Verified by the reviewer.*

### 🟢 O5

> **Scope in this package:** Only the identity part: add a spec line that every local process is trusted (decided, D7); no per-launch secret.

**O5. Low — orchestrator turn and identity trust.** `spacetime/module/src/orchestrator.rs::check_orchestrator_turn` (a late Stop from a dead session clears `restarted_once` on a down row, which bypasses "died twice waits for the operator"; `OrchestratorTurnClearsTheRestartFlag` has no `requires`, *Plausible*); `src/mcp/identity.rs::from_headers` with `orchestrator_memory.rs::orchestrator_writing` (`X-Caller-Orchestrator: <name>` is trusted if the row exists, and task listings print the names, so any local process can act as the orchestrator, *Plausible*). Fix: require a live window for the turn; for identity, either a per-launch secret or a spec line that every local process is trusted. **(D7)**

## Decisions

These were decided by the operator on 2026-11-26 (report §5). Follow them; do not ask again. Any other fork the findings leave open (for example "X, or Y") is an implementation choice: pick one and state it in a line.

- **D7. Local trust.** Hook payloads jq cannot read, and the self-asserted orchestrator header. Recommend: a Stop marked "counts unknown"; for identity, a spec line that every local process is trusted, unless the operator wants a per-launch secret. Affects E12, O5.

**Decided 2026-11-26** (the operator chose the recommendation in all four questions asked): **D1** show unreadable rows — an unknown value makes the row unreadable instead of defaulted, every read reports its unreadable rows (a board count, an MCP error), and a dropped row never drives a kill or a delete; this replaces the "Soft-fail decoding" convention. **D2** the task and epic editors refuse a save with any parse error and keep the text. **D6** the store refuses an orchestrator close of a task with a live agent or an open PR, and of a task on another machine; the orchestrator raises a waiting item instead. **D8** merge runbooks compare the author login with the configured bot list, always re-check the author, and mark PR text as untrusted. For **D3, D4, D5 and D7** the specs are silent, so the operator's no-fallback rule applies and the recommendation below is taken: refuse a missing row (hooks keep their designed no-op); refuse a launch whose settings or default-branch read fails; abort on an unreadable pin; send a Stop marked "counts unknown", and record in the spec that every local process is trusted.

## Changes

| File | Change |
|------|--------|
| `src/tmux.rs, src/runtime/split.rs, src/runtime/budget.rs, src/git.rs, src/spacetime/snapshot.rs` | return or show the error |
| `src/store/queries/epics.rs, src/atomic_write.rs` | Z4 |
| `src/keep_awake.rs, src/embeddings.rs` | remove test-only helpers; point tests at the real path |
| `src/store/queries/mod.rs` | comment |
| `docs/specs/mcp-task-tools.allium (or orchestrators.allium)` | local processes are trusted |

## Verification

- [ ] Each finding has a test that fails before the fix and passes after (or, for scripts, a self-test case).
- [ ] `cargo fmt` at the repo root.
- [ ] The task's verify command (`./scripts/verify.sh`) is green.
