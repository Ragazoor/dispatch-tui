# Agent tree

**Goal:** The agent tree keeps a commit selection it can still show, never kills another tree's diff pane, and its notices and cursor are tested and exact.

## Context

This work package addresses findings from the codebase review `docs/plans/2026-12-09-codebase-review.md` (task #99804, aglae). Check each finding against the live tree before you change it: `main` moves. Behaviour changes start in `docs/specs/*.allium`, then tests, then code; a module change is mirrored in `src/sync/memory_caller/` with a conformance case, and `RULES_VERSION`/`BOARD_RULES_VERSION` move together.

## Findings

### 🟡 H5

**H5. Low — a selected commit falls back to the whole branch when it drops past the 50-commit list (open since 2026-12-05; its package closed with no commit).** `src/agent_tree/state.rs::adopt_commit_list`. *Verified by the reviewer.* The spec's fallback is for a commit the branch no longer holds; a commit that only scrolled past the list also becomes `Source::Branch`, silently.

### 🟡 H4 residue

**H4 (residue). Low — a large tracked file's diff is still read whole before the size cap applies.** `src/agent_tree/diff_viewer.rs::file_diff` via `src/git.rs::run_git`. *Verified by the reviewer.* `d5efc9f3` refuses an over-size untracked file before git reads it; a tracked file's diff is not checked first. Fix: check the working-tree size of an open tracked file first, or cap git's output while reading.

### 🟡 B19

**B19. Low (plausible) — the agent tree's signal teardown can race a quick hide-then-show and skips the terminal restore.** `src/agent_tree/run.rs::tear_down_on_signal`, `::retire_diff_pane`. *Verified by the reviewer.* Chain: H6 fix (076e48aa). The old process, retiring by window name, can empty the new tree's open set and kill its diff pane; `exit(0)` skips the raw-mode restore. Fix (spec first, `KillAgentTreeDiffPaneWithItsTree`): kill only the diff pane id this tree created; restore the terminal; exit `128+signal`.

### 🟡 B20

**B20. Low — the epic pane's and resume worker's stopped-reader notices have no test.** `src/agent_tree/epic_pane.rs::run_loop`, `src/agent_tree/run.rs::ResumeRequests::drain` (overwrites any notice). *Verified by the reviewer.* Fix: one test each; set the notice only when none is shown.

### 🟡 B21

**B21. Low — `row_at_path` forgets a row's kind when re-finding the cursor.** `src/agent_tree/state.rs::keep_cursor_on_a_row`, `src/agent_tree/model.rs::row_at_path`. *Verified by the reviewer.* Chain: H3 fix. With `D foo` and `A foo/bar.rs`, the cursor can land on the directory instead of the file. Fix: try the exact id first.

## Decisions

### H5 — selected commit past the 50-commit list

**Question:** What should happen when the selected commit scrolls past the list but is still on the branch?

**Options:** (a) Check `git merge-base --is-ancestor` and keep the selection (one git call per refresh while the commit is off the list). (b) Keep the selection with a notice that it is no longer listed (no git call; the operator decides).

Ask the user with `AskUserQuestion` before implementing this finding. Do not pick an option yourself. If the user does not answer, leave the finding unimplemented and say so at wrap-up.

## Changes

| File | Change |
|------|--------|
| `src/agent_tree/state.rs` | H5; B21 exact id first |
| `src/agent_tree/diff_viewer.rs` | H4 residue |
| `src/agent_tree/run.rs, docs/specs/agent-tree.allium` | B19 own diff pane only; terminal restore |
| `src/agent_tree/epic_pane.rs, tests` | B20 |

## Verification

- [ ] A failing test for each behaviour change before the code change
- [ ] `cargo fmt`, then the verify command from `task_search` (`./scripts/verify.sh`) green
