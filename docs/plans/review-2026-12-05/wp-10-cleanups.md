# Cleanups

**Goal:** Small host fallbacks report their errors once and in the right words.

## Context

This work package addresses findings from the codebase review `docs/plans/2026-12-05-codebase-review.md` (task #99781). Check each finding against the live tree before you change it: `main` moves. Behaviour changes start in `docs/specs/*.allium`, then tests, then code; a module change is mirrored in `src/sync/memory_caller/` with a conformance case, and `RULES_VERSION`/`BOARD_RULES_VERSION` move together.

## Findings

### 🟡 A18

**A18. Low — `git::abort` still drops its result.** `src/git.rs::abort` (`let _ = git_in(.. "--abort")`), called by `::abort_after_conflict`. *Verified by the reviewer.* A failed `rebase --abort` leaves the worktree mid-rebase while the error says "resolve and try again". The sibling `abort_merge_if_in_progress` returns its failure. Fix: return the abort error.

### 🟡 A20

**A20. Low — `git` exit 128 for an unsafe clone is read as "not a repository".** `src/git.rs::origin_github_repo`. *Plausible.* `safe.directory` refusals also exit 128; the feed drops the clone silently and a save stamps `github_path = ""`. Fix: read "not a git repository" from stderr; any other 128 is an error.

### 🟡 A22

**A22. Low — the stored-`~` schedule error repeats every tick on every board.** `src/runtime/tasks.rs::exec_fire_scheduled`. *Plausible.* Fix: report once per task per board; take the label from the due list.

### 🟡 A23

**A23. Low — status-line read-merge-write races, and a corrupt snapshot is overwritten.** `src/cli/statusline.rs::record_snapshot`, `src/models/budget.rs::BudgetSnapshot::carrying_windows_from`. *Plausible* / *Verified by the reviewer.* A model-only writer can rename older windows over a newer reading; a broken snapshot is silently replaced with one without windows. Fix: keep the newer by `windows_captured_at` (re-read before rename or flock); skip the write on a read error other than NotFound.

## Changes

| File | Change |
|------|--------|
| `src/git.rs` | abort returns its error; exit 128 read from stderr. |
| `src/runtime/tasks.rs::exec_fire_scheduled` | Report once per task per board. |
| `src/cli/statusline.rs, src/models/budget.rs` | Keep the newer windows; skip the write on a read error. |

## Verification

- [ ] A failing test for each behaviour change before the code change
- [ ] `cargo fmt`, then the verify command from `task_search` (`./scripts/verify.sh`) green
