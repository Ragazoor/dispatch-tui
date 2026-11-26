# tmux keys and window kills fail closed

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Window kills stop on "cannot tell", prefix keys report what was actually bound, and the kill gate catches every plain kill.

## Context

This work package addresses findings from the codebase review `docs/plans/2026-11-25-codebase-review.md` (task rhea2, #99236; range `21c3c66d..c1b2aa84`). Each finding below is copied from the report: it carries its severity, its sites as `path::symbol`, a failure scenario and a suggested fix. Re-read the code at HEAD before you change it: `main` moves.

The operator's rule for this round: an unexpected case returns an error; it does not fall back silently. A fallback a spec rule names is fine. This repo works spec first: change the relevant `docs/specs/*.allium` file, then tests (confirm they fail), then code. Mirror every module rule change in `src/sync/memory_caller/` and cover it in `tests/memory_caller_conformance/`.

## Findings

### 🟡 E6

**E6. Medium — tmux prefix keys and board window setup ignore failures.** `src/runtime/prefix_keys.rs::bind_or_default` (`let _ = tmux::bind_key(default, ..)`; returns the default as bound), `::row_key` (a non-tmux key becomes the default with a warn), `::bind_prefix_keys` and `::unbind_prefix_keys` (`let _ = tmux::unbind_key`); `src/runtime/mod.rs::setup_tmux_for_tui`, `::teardown_tmux_for_tui` (`let _ = tmux::rename_window_in_session`). *Verified by the reviewer* (three reviewers). The fallback to the row's default is designed (`keybindings.allium: TmuxPrefixKeys`, from d1ee2bfd); what is not: when the default bind also fails, the board says "the default is bound instead" and no key is bound; when the asked key is the default and tmux refuses it, no error is shown; `unbind_prefix_keys` later unbinds a key the board never bound, which can remove the user's own binding. A failed rename to `TUI` means the next launch cannot retire this board. Fix: `bind_or_default` returns bound / fell back / failed; record only keys actually bound; surface rename failures through the startup notice.

### 🟡 E7

**E7. Medium — the window-kill helpers fail open.** `src/dispatch/split_panes.rs::kill_task_window` (`window_awaits_any_pane(..).unwrap_or(false)`), `::kill_task_window_if_present`, `::awaits_pane`, `::companion_panes_or_none`; `src/tmux.rs::kill_window_if_present` (a failed `has_window` returns `Ok(())` after a warn); callers `src/runtime/orchestrator_host.rs::close_window`, `src/dispatch/worktree.rs::teardown_task`. *Verified by the reviewer.* If the tmux option query fails, `kill_task_window` kills the window with the user's split shell in it, which the 2026-11-15 finding R1 was fixed to prevent. If `has_window` fails, the orchestrator host records the session ended while it still runs, and teardown removes the worktree under a live window. Fix: return the query error; the destructive path stops on "cannot tell".

### 🟡 G13

**G13. Medium — `check-task-window-kills.sh` misses `kill_window_at`, raw `kill-window` and `kill_pane`.** `scripts/check-task-window-kills.sh` (regex `kill_window(_if_present)?\(`; whole-file allow-list of `src/tmux.rs`, `src/dispatch/split_panes.rs`, `src/dispatch/orchestrator.rs`, `src/runtime/editor.rs`), `src/tmux.rs::kill_window_at`. *Verified by the reviewer* (probe-run). Its comment says an orchestrator window is never split; 0233e073 adds a side pane (dispatch's own, so plain kill is still right). `docs/testing.md` does not list the gate. Fix: match `kill_window\w*\(` and `"kill-window"`; allow by function; self-test cases; fix the comment and the doc.

### 🟢 X7

> **Scope in this package:** Only the pane home-tag clear (`respawn_pinned_pane`, `clear_home_tag`). The test-only helpers and the stale comment are in Cleanups.

**X7. Low — small residues.** `src/dispatch/split_panes.rs::respawn_pinned_pane`, `::clear_home_tag` (warn and continue; a later launch can abort as `BoardWindowSurvived`); `src/keep_awake.rs::hold_command` and `src/embeddings.rs::EmbeddingService::new_noop` have only test callers (`no-test-only-code`); `src/store/queries/mod.rs::confirm_removed` still says "unfollowed". *Verified by the reviewer.*

## Decisions

None waiting on the operator. Where a finding offers "X, or Y", pick one, say which in a line, and keep the spec in step.

## Changes

| File | Change |
|------|--------|
| `src/dispatch/split_panes.rs` | `kill_task_window`, `kill_task_window_if_present`, `awaits_pane`, `companion_panes_or_none`, home-tag clear return errors |
| `src/tmux.rs` | `kill_window_if_present` returns the `has_window` error |
| `src/runtime/prefix_keys.rs` | bound / fell back / failed; record only bound keys |
| `src/runtime/mod.rs` | rename failures surface |
| `scripts/check-task-window-kills.sh + self-test` | match `kill_window\w*\(`, `"kill-window"`, `kill_pane`; allow by function |
| `docs/testing.md` | list the gate |

## Verification

- [ ] Each finding has a test that fails before the fix and passes after (or, for scripts, a self-test case).
- [ ] `cargo fmt` at the repo root.
- [ ] The task's verify command (`./scripts/verify.sh`) is green.
