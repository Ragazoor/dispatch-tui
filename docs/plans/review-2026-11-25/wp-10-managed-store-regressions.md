# Managed store regressions

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** The managed store start, publish and stop never accept "cannot tell" as success, and every store command is bounded.

## Context

This work package addresses findings from the codebase review `docs/plans/2026-11-25-codebase-review.md` (task rhea2, #99236; range `21c3c66d..c1b2aa84`). Each finding below is copied from the report: it carries its severity, its sites as `path::symbol`, a failure scenario and a suggested fix. Re-read the code at HEAD before you change it: `main` moves.

The operator's rule for this round: an unexpected case returns an error; it does not fall back silently. A fallback a spec rule names is fine. This repo works spec first: change the relevant `docs/specs/*.allium` file, then tests (confirm they fail), then code. Mirror every module rule change in `src/sync/memory_caller/` and cover it in `tests/memory_caller_conformance/`.

## Findings

### 🟡 X1

**X1. Medium — fix for M1 (b03f5ba0) → "cannot tell" counts as "ours".** `src/spacetime/managed_store.rs::SpacetimeStartSpawner::listener_is_ours` (`listener_has_arg(..) != Some(false)`), `::listener_has_arg`, `SpacetimeManagedStore::start_managed_store`. *Verified.* With `ss` missing, failing or timing out, any answering port is accepted: the M1 case of the old broken store answering returns. Even with `ss`, an old store on the same `--data-dir` passes. Fix: "cannot verify" is a start failure; compare the listener pid with the spawned child's.

### 🟡 X2

**X2. Medium-Low — fix for M2 → the lint does not cover the original path.** `clippy.toml` bans `std::process::Command::output`/`status`; the original sites go through `src/process.rs::ProcessRunner::run`, whose real body is allowed. `src/runtime/settings.rs` still runs `notify-send` and `xdg-open` unbounded; `Child::wait`, `wait_with_output` and the tokio equivalents (`src/feed/exec.rs::kill_process_group`) are not listed. *Verified by the reviewer.* Fix: make `ProcessRunner::run` private to `process.rs` (callers use `run_with_timeout`), or ban it outside the wrappers; list the waits.

### 🟡 X3

**X3. Medium-Low — fix for M3 → the publish lock is optional and taken after the decision.** `SpacetimeManagedStore::lock_publish`, `PublishLock::acquire` (`.ok()?`), the bring-up call (`let _publish_lock = ..`). *Verified by the reviewer.* A held or unopenable lock logs "going on without it" and publishes unserialised; `module_action` and the recorded hash are read before the lock. Fix: `Result`, distinct errors; re-read the record under the lock.

### 🟢 X4

**X4. Low-Medium — fix for M4 → no SIGKILL at the deadline.** `SpacetimeManagedStore::stop`, `stop_spawned_store`. *Verified by the reviewer.* Fix: `kill -KILL -- -pgid` after the deadline, then one more wait.

## Decisions

None waiting on the operator. Where a finding offers "X, or Y", pick one, say which in a line, and keep the spec in step.

## Changes

| File | Change |
|------|--------|
| `src/spacetime/managed_store.rs` | `listener_is_ours`, `PublishLock`, re-read under lock, SIGKILL escalation, unreadable hash record |
| `src/process.rs, clippy.toml` | `ProcessRunner::run` private or banned outside wrappers; list waits |
| `src/runtime/settings.rs` | bound notify-send / xdg-open |
| `src/feed/exec.rs` | tokio wait bounded |
| `docs/specs/startup.allium` | spec any changed behaviour |

## Verification

- [ ] Each finding has a test that fails before the fix and passes after (or, for scripts, a self-test case).
- [ ] `cargo fmt` at the repo root.
- [ ] The task's verify command (`./scripts/verify.sh`) is green.
