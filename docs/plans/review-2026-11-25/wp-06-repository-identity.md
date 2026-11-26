# Repository identity (github_path)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** A failed origin read never saves an empty github_path, and rows without one never share a verify command with another repository.

## Context

This work package addresses findings from the codebase review `docs/plans/2026-11-25-codebase-review.md` (task rhea2, #99236; range `21c3c66d..c1b2aa84`). Each finding below is copied from the report: it carries its severity, its sites as `path::symbol`, a failure scenario and a suggested fix. Re-read the code at HEAD before you change it: `main` moves.

The operator's rule for this round: an unexpected case returns an error; it does not fall back silently. A fallback a spec rule names is fine. This repo works spec first: change the relevant `docs/specs/*.allium` file, then tests (confirm they fail), then code. Mirror every module rule change in `src/sync/memory_caller/` and cover it in `tests/memory_caller_conformance/`.

## Findings

### 🟡 E4

**E4. Medium — a failed `origin` read saves an empty `github_path` to the shared row.** `src/git.rs::origin_github_repo` (`.ok()?`: git failure and "no GitHub origin" both become `None`); `src/store/queries/settings.rs::github_path_of` (`.ok().flatten()`), `::save_repo_path` (`unwrap_or_default()`). *Verified by the reviewer.* A git timeout or lock while saving a repo path stamps `github_path = ""`. The row no longer joins its repository's other rows, and Z1's path-equality fallback can then join it to a different repository at the same path. Fix: `Result<Option<_>>`; fail the save on a git error; keep `None` for "no such remote". Package with Z1.

### 🟡 Z1

**Z1. Medium — `set_verify_command` and `save_repo_path` cross repositories at one local path.** `spacetime/module/src/config.rs::set_verify_command`, `::rows_of_the_repository_of`, `::is_sibling`, `::repository_verify_command`, `::rows_without_the_repository_command`; twin `src/sync/memory_caller/config.rs`. *Verified by the reviewer.* After cda08f15 the fan-out has no trust line by design. But when either row's `github_path` is empty (E4, or an old save), `is_sibling` falls back to path equality: `~/Code/api` on the laptop (repo A) and the desktop (repo B) share one command, and the groups then widen over each sibling's repository. The doc comment promises the opposite. Fix: a row with an empty `github_path` is its own repository; module and twin tests; `core.allium: SavedRepoPath` says so.

## Decisions

None waiting on the operator. Where a finding offers "X, or Y", pick one, say which in a line, and keep the spec in step.

## Changes

| File | Change |
|------|--------|
| `src/git.rs` | `origin_github_repo` returns `Result<Option<_>>` |
| `src/store/queries/settings.rs` | `save_repo_path` fails on a git error |
| `spacetime/module/src/config.rs + twin` | `is_sibling`: an empty github_path is its own repository |
| `docs/specs/core.allium` | SavedRepoPath wording |
| `tests` | module, twin and conformance cases for two machines, one path |

## Verification

- [ ] Each finding has a test that fails before the fix and passes after (or, for scripts, a self-test case).
- [ ] `cargo fmt` at the repo root.
- [ ] The task's verify command (`./scripts/verify.sh`) is green.
