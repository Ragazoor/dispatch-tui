# Agent tree and tmux windows

**Goal:** The agent tree passes paths and refs to git literally, republishes its source, and status-bar hiding follows the window name.

## Context

This work package addresses findings from the codebase review `docs/plans/2026-12-04-codebase-review.md` (task #99544). Findings with ids E, I, O, X, Z, G come from `docs/plans/2026-11-25-codebase-review.md` and are still open in the tree at `315e86b2`; their status row from the 2026-12-04 report says which sites remain. Check each against the live tree before you change it: `main` moves.

## Findings

### 🟡 T7

**T7. Low — the diff pane reads open paths as globs.** `src/agent_tree/diff_viewer.rs::file_diff`, `::open_files_fingerprint`, `::untracked_paths`. *Verified by the reviewer* (git reproduced). `app/[id]/page.tsx` pulls in `app/i/page.tsx`; a leading `:` is pathspec magic. Fix: `--literal-pathspecs`.

### 🟡 T8

**T8. Low — a task's base branch is never validated and reaches `git merge-base` bare.** `src/agent_tree/changes.rs::merge_base`, `::fork_point`; `src/service/tasks/crud.rs`, `src/service/tasks/validators.rs`. *Verified by the reviewer* (git reproduced). `--octopus` makes the fork point HEAD and the whole-branch view empty, silently. Fix: refuse a base branch starting with `-` or failing `check-ref-format --branch` in the module (twin, conformance); `--end-of-options`.

### 🟡 T10

**T10. Low — status-bar hiding is not tied to the window name.** `src/tmux.rs::hide_if_agent_window`, `::hide_open_agent_windows` (`list-windows -a`); `src/runtime/mod.rs::setup_tmux_for_tui`. *Plausible.* A board started inside a task window keeps the empty format after the rename to `TUI`; the sweep hides the operator's own `task-3` window in another session. Fix: unset `window-status-format` after the rename; sweep only the board's session.

### 🟡 T12

**T12. Low — a failed write of the selected source is never retried.** `src/agent_tree/run.rs::drain_commit_reads`, `::publish_selected_source`. *Plausible.* The tree and the diff pane compare against different fork points. Fix: keep a published copy and re-publish while it differs.

## Changes

| File | Change |
|------|--------|
| `src/agent_tree/diff_viewer.rs` | `--literal-pathspecs` (T7) |
| `src/agent_tree/changes.rs, spacetime/module (base_branch validation) + twin + conformance` | refuse a base branch starting with `-` or failing `check-ref-format --branch`; `--end-of-options` (T8) |
| `src/tmux.rs, src/runtime/mod.rs` | unset `window-status-format` after the TUI rename; sweep only the board's session (T10) |
| `src/agent_tree/run.rs` | republish the selected source while it differs (T12) |

Behaviour changes start in the spec (`docs/specs/*.allium`), then tests, then code. A module change is mirrored in `src/sync/memory_caller/` and covered in `tests/memory_caller_conformance/`.

## Verification

- [ ] Run `cargo fmt` at the repo root
- [ ] Run the task's verify command (from `task_search`) green
- [ ] `cargo test --no-fail-fast > /tmp/t.txt 2>&1; echo $?` exits 0
- [ ] A test with a bracketed path
- [ ] A test refusing `--octopus` as a base branch
