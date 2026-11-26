# Home paths: stored "~" and unusable $HOME

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** A "~" path is expanded where it enters or refused, stored "~" paths are normalised once, and an unusable home is an error.

## Context

This work package addresses findings from the codebase review `docs/plans/2026-11-25-codebase-review.md` (task rhea2, #99236; range `21c3c66d..c1b2aa84`). Each finding below is copied from the report: it carries its severity, its sites as `path::symbol`, a failure scenario and a suggested fix. Re-read the code at HEAD before you change it: `main` moves.

The operator's rule for this round: an unexpected case returns an error; it does not fall back silently. A fallback a spec rule names is fine. This repo works spec first: change the relevant `docs/specs/*.allium` file, then tests (confirm they fail), then code. Mirror every module rule change in `src/sync/memory_caller/` and cover it in `tests/memory_caller_conformance/`.

## Findings

### 🟡 E16

**E16. Medium — after the range: a stored `~` repo path is no longer expanded where it is used.** Found by P_rest in five commits that landed on `main` after `c1b2aa84` (`35aa7be0`, `825676f8`, `ff10f108`, `428c0064`, `29be1fb7`: "~ expands only where a path enters"); the next run's range holds them. Sites: `src/models/paths.rs::expand_tilde` (a `None` home leaves `~/x`), `src/main.rs::cli_home`, `src/cli/commands.rs::set_verify`, `src/dispatch/agents.rs::dispatch_with_prompt`, `src/dispatch/worktree.rs::worktree_paths`, `src/dispatch/finish.rs::finish_task_with_abort_runner`, `src/dispatch/trust.rs::project_key`, `src/runtime/tasks.rs` (the scheduled-due loop logs at `debug` and skips). *Verified by the reviewer* (code); which rows hold a `~` path is *Plausible*. A task or verify row saved with `~/code/x` before the change now fails dispatch with "Directory does not exist: ~/code/x", and a scheduled task is silently never launched. Fix: one normalising pass over stored paths (module reducer or startup), an error at the edges for any stored path that starts with `~`, and a board error instead of the debug line.

### 🟢 E14

> **Scope in this package:** Only the home/tilde sites: `src/models/paths.rs::expand_tilde_with_home`, `self.home.to_str()` in `src/runtime/tasks.rs::exec_cleanup_queues` and `src/mcp/handlers/learnings.rs::handle_record_learning`, and `src/service/tasks/crud.rs::normalize_repo_and_plan` (missing plan path).

**E14. Low — smaller host fallbacks.** *Verified by the reviewer* unless noted. `src/git.rs::detect_default_branch` and `::detect_default_branch_async` fall back to `"main"` on any failure, used by `src/dispatch/agents.rs` when no base is given (**D4**); `src/tmux.rs::session_exists` (error is "no"); `src/runtime/split.rs::enter_split_outcome` (`Err(_) => EnterFailed::NoTmux`); `src/runtime/orchestrator_inbox.rs::newest_named` (`filter_map(ok)` ×3, a schema change reads "no session named X"); `src/runtime/budget.rs::exec_refresh_budget` (a corrupt snapshot reads as no budget); `src/git.rs::abort_after_conflict` (a failed `git status` reports "conflicted: none"); `src/spacetime/snapshot.rs::max_of`, `::canonical_rows` (*Plausible*); `src/spacetime/managed_store.rs::FileModuleHashRecord::recorded_module_hash` (unreadable reads as unrecorded and republishes); `src/models/paths.rs::expand_tilde_with_home` (no usable home leaves `~/x`); `self.home.to_str()` in `src/runtime/tasks.rs::exec_cleanup_queues` and `src/mcp/handlers/learnings.rs::handle_record_learning` (a non-UTF-8 home disables expansion); `src/service/tasks/crud.rs::normalize_repo_and_plan` (`canonicalize(..).unwrap_or_else` stores a missing plan path). Fix: return the error in each; the designed ones (`tmux.rs::has_window_or_assume_present`, `agent-health.allium: OnlyADefiniteAbsenceIsGone`) stay.

## Decisions

None waiting on the operator. Where a finding offers "X, or Y", pick one, say which in a line, and keep the spec in step.

## Changes

| File | Change |
|------|--------|
| `src/models/paths.rs` | `expand_tilde` returns `Result` |
| `src/main.rs` | `cli_home` errors |
| `src/cli/commands.rs, src/dispatch/*, src/runtime/tasks.rs` | errors at the edges; due loop raises a board error |
| `spacetime/module or startup` | one normalising pass for stored "~" paths (spec first) |
| `src/service/tasks/crud.rs` | refuse a missing plan path |

## Verification

- [ ] Each finding has a test that fails before the fix and passes after (or, for scripts, a self-test case).
- [ ] `cargo fmt` at the repo root.
- [ ] The task's verify command (`./scripts/verify.sh`) is green.
