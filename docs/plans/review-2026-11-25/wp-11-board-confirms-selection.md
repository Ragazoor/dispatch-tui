# Board confirms and selection

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Confirm prompts act on the item they named, Esc clears the whole selection, and the board never turns a bad picker value or a missing draft into an action.

## Context

This work package addresses findings from the codebase review `docs/plans/2026-11-25-codebase-review.md` (task rhea2, #99236; range `21c3c66d..c1b2aa84`). Each finding below is copied from the report: it carries its severity, its sites as `path::symbol`, a failure scenario and a suggested fix. Re-read the code at HEAD before you change it: `main` moves.

The operator's rule for this round: an unexpected case returns an error; it does not fall back silently. A fallback a spec rule names is fine. This repo works spec first: change the relevant `docs/specs/*.allium` file, then tests (confirm they fail), then code. Mirror every module rule change in `src/sync/memory_caller/` and cover it in `tests/memory_caller_conformance/`.

## Findings

### 🟡 I1

**I1. Medium — two confirm prompts resolve their target when `y` is pressed.** `src/tui/input/confirm.rs::handle_key_confirm_delete_epic` (calls `selected_epic_id()` at confirm), `src/tui/update/epics.rs::handle_confirm_delete_epic` (`InputMode::ConfirmDeleteEpic` carries no id); `src/tui/input/board_filter.rs::handle_key_confirm_delete_repo_path`, `src/tui/update/board_filter.rs::handle_start_delete_repo_path` (index at confirm, no path in the prompt). *Verified* (epic); repo path *verified by the reviewer*. A push moves or deletes done epic A while "Delete epic A?" is open; the cursor clamps onto done epic B; `y` deletes B with its tasks and worktrees. `ConfirmDeleteTask(id)` captures its id for this reason. Fix: `ConfirmDeleteEpic(EpicId)` and re-check `epic_subtree_all_done` at confirm; capture the path and name it in the prompt.

### 🟡 I2

**I2. Medium — Esc leaves parked cards selected, and a lens switch brings them back.** `src/tui/types/state.rs::SelectionState::clear` (clears `tasks` and `epics` only), `src/tui/dispatcher.rs::dispatch` (`Message::ClearSelection`), `src/tui/update/selection.rs::park_hidden_selection` (drains `parked_*` back); the two `select.tasks.clear()` calls after a batch move and after confirm-Done. *Verified.* Chain: fix for "hidden selected cards are acted on" (a3167557, 4fde3ff7, c1b2aa84) → the cleared selection returns. In flat_active, select A and B; A's session ends and A is parked; Esc; cycle to Flat; A is selected again and the next batch key acts on it. Fix: `clear` empties the parked sets; one `clear_all` for every site; a test per site.

### 🟡 I3

**I3. Medium — a picker with no readable selection becomes "root epic" or "detach".** `src/tui/update/epic_input.rs::reparent_confirm`, `src/tui/update/move_task.rs::handle_move_to_epic_confirm` (`_ => None`, the same value as `REPARENT_NO_PARENT_SENTINEL`); the label fallbacks `unwrap_or_else(|| "the epic")` and `unwrap_or_default()` titles. *Verified by the reviewer* (three reviewers). An empty or malformed picker selection asks "Make X a root epic?" and `y` detaches it. Fix: only the sentinel means none; anything else is an error status and no confirm mode.

### 🟢 I7

**I7. Low — key override file and an unchecked index.** `src/keybindings/overrides/set.rs::set_key_overrides` is a read-modify-write without a lock, called by `src/mcp/handlers/keybindings.rs::handle_keybinding_set` and the key editor; two writers lose one update silently (*verified by the reviewer*). `src/tui/update/navigation.rs::handle_reorder_item` indexes `items[row]` without a bounds check (*Plausible* panic after a shrink). Fix: an `flock` like `host_file::with_write_lock`; `items.get(row)`.

### 🟢 E15

**E15. Low — TUI silent drops.** *Verified by the reviewer* unless noted. `src/tui/update/system.rs::finish_task_creation` and the epic arm of `::handle_input_submit` (`task_draft.take().unwrap_or_default()` inserts a blank task or epic, *Plausible*); `src/tui/input/normal.rs::run_normal` (a row with no handler logs and does nothing); `src/tui/update/orchestrators.rs::handle_open_orchestrator` and `src/tui/columns.rs::compute_orchestrator_cards` (`local_host_id.unwrap_or_default()`); `src/tui/input/key_editor.rs::run_key_editor` (save does nothing with no override file) and `::handle_key_editor_saved` (a failure is dropped when the editor closed); `src/tui/update/system.rs::handle_error` (one popup slot, a second error replaces the first); `src/tui/update/board_filter.rs::handle_close_board_filter`, `::sorted_ids_json` (`unwrap_or_else(|_| "[]")` would wipe the saved filter); `src/agent_tree/state.rs::adopt_commit_list` (a commit that left the branch falls back to unstaged work silently), `::adopt_agent_list` (a resume wait ends silently when the row goes). Fix: an error status or notice in each.

## Decisions

None waiting on the operator. Where a finding offers "X, or Y", pick one, say which in a line, and keep the spec in step.

## Changes

| File | Change |
|------|--------|
| `src/tui/input/confirm.rs, src/tui/update/epics.rs, src/tui/types` | `ConfirmDeleteEpic(EpicId)`, re-check at confirm |
| `src/tui/input/board_filter.rs, src/tui/update/board_filter.rs` | capture the repo path |
| `src/tui/types/state.rs, src/tui/dispatcher.rs, src/tui/update/selection.rs` | `clear_all` incl. parked sets |
| `src/tui/update/epic_input.rs, move_task.rs` | only the sentinel means none |
| `src/keybindings/overrides/set.rs` | flock around read-modify-write |
| `src/tui/update/navigation.rs` | `items.get(row)` |
| `E15 sites` | error status instead of silent drop |
| `docs/specs/board-layout.allium, epics.allium` | spec lines where behaviour changes |

## Verification

- [ ] Each finding has a test that fails before the fix and passes after (or, for scripts, a self-test case).
- [ ] `cargo fmt` at the repo root.
- [ ] The task's verify command (`./scripts/verify.sh`) is green.
