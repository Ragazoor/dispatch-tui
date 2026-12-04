# Launch, store and MCP residues

**Goal:** The remaining launch, tmux, store and MCP fallbacks return errors, and refusals name their fix.

## Context

This work package addresses findings from the codebase review `docs/plans/2026-12-04-codebase-review.md` (task #99544). Findings with ids E, I, O, X, Z, G come from `docs/plans/2026-11-25-codebase-review.md` and are still open in the tree at `315e86b2`; their status row from the 2026-12-04 report says which sites remain. Check each against the live tree before you change it: `main` moves.

## Findings

### 🟠 Y8

**Y8. Low-Medium — the `$TMUX_PANE` fix (`c172fd1d`) repeats its mistake in two siblings.** `src/runtime/split.rs::board_pane` (falls back to an untargeted `tmux::current_pane_id`); `src/runtime/mod.rs::wire_tmux_for_tui` (`current_window_context(..).ok()`: a failed read becomes session `""`, so `publish_store_server`, `publish_board_port` and `publish_board_data_dir` skip with no setup error). *Verified by the reviewer*; outcome *Plausible*. Companion panes and `dispatch` commands then reach the default port and managed store. Fix: `board_pane` errors without `self_pane`; push the read error into `setup_errors`.

### 🟡 Y9

**Y9. Low — fix for X3 (`2ca95055`) → a refused publish lock or unreadable hash record now kills an adopted store another board uses.** `src/spacetime/managed_store.rs::ManagedStore::publish_if_due`, `::stop_after_abort`, `SpacetimeManagedStore::stop`. *Plausible.* Board B adopts board A's store, cannot take the lock within 300 s, aborts and kills every listener on :3000. Fix: an abort before this launch wrote anything does not stop a store it adopted (spec line under `StopTheManagedStoreWhenStartupAborts`); show progress while waiting for the lock.

### 🟡 Y10

**Y10. Low — an unreadable `learning_reflection_enabled` has no repair surface.** `src/mcp/handlers/tasks/mod.rs::reflection_nudge`, `src/mcp/handlers/tasks/crud.rs::handle_update_task`. *Verified by the reviewer.* No code writes the key; a hand-set `"true"` makes every PR-finalising `task_update` return a tool error after its fields were written. Fix: a setter and a hint naming it.

### 🟡 Y11

**Y11. Low — the test mock hides launch-time default-branch detection.** `src/process.rs::MockProcessRunner::record_and_pop` (c17a9dc0 answers any unqueued `symbolic-ref` with exit 1). *Verified by the reviewer.* Fix: opt-in `with_no_default_branch()`.

### 🟡 Y12

**Y12. Low — a create without a base branch for a repo absent on this host fails as an internal error.** `src/service/tasks/crud.rs::create_task_inner` (detect error → `ServiceError::Internal`, MCP -32603). *Verified by the reviewer.* Fix: `ServiceError::Validation` with a hint naming `base_branch`; a spec line for tasks whose repo lives on another host.

### 🟠 E8 (from 2026-11-25)

**E8. Medium — MCP handlers turn store errors into "absent" or "empty".** `src/mcp/handlers/hooks.rs::handle_pane_view` (`get_task(..).await.ok()`, from 832494ad), `::handle_pane_resume` (a store error reads "that task is not on the board"), `::undelivered_hint` (`.ok()?`); `src/mcp/handlers/learnings.rs` (`learning_record`'s similar-entry lookup: warn and `vec![]`); `src/mcp/handlers/tasks/archived.rs` (warn and `None`); `src/mcp/handlers/tasks/mod.rs::plan_goal`; `src/mcp/handlers/types.rs::task_ref`, `::epic_ref`; `src/mcp/handlers/work_packages.rs` (`get_task(..).ok()` per item); `src/mcp/handlers/keybindings.rs::next_keys` (`read_override_entries(..).unwrap_or_default()`); `src/mcp/handlers/tasks/wrap_up.rs` (`token_text.trim().parse().unwrap_or(0)`); `src/mcp/middleware.rs::extract_caller_identity` (`v.to_str().ok()`: a garbled identity header reads as absent, so another header wins instead of a conflict error); `src/setup/config.rs::dispatch_entry_with_header` (`read_json_file(..).ok().flatten()?`, which feeds E2). *Verified by the reviewer.* While the store is briefly unreachable, `learning_record` reports "no similar entries" and records a duplicate; the pane shows "task not on the board" for a task that exists. Mapping `NotFound` and `UndecodableTask` to absent is right (`observability.allium: ReadByIdReportsAnUndecodableTask`); other errors are not. Fix: map those two to absent, return everything else as a tool error; `INVALID_PARAMS` for a non-numeric exit token.

**Status on 2026-12-04:** | E8 | MCP handlers read store errors as absent | **Partly fixed** | 87c85a3b, e44adb25, 0fcdfae4, 24254485. Left: `src/mcp/handlers/tasks/mod.rs::plan_goal` (`.ok()?` ×2), `src/mcp/handlers/keybindings.rs::next_keys` (`read_override_entries(..).unwrap_or_default()`) |

### 🟡 E14 (from 2026-11-25)

**E14. Low — smaller host fallbacks.** *Verified by the reviewer* unless noted. `src/git.rs::detect_default_branch` and `::detect_default_branch_async` fall back to `"main"` on any failure, used by `src/dispatch/agents.rs` when no base is given (**D4**); `src/tmux.rs::session_exists` (error is "no"); `src/runtime/split.rs::enter_split_outcome` (`Err(_) => EnterFailed::NoTmux`); `src/runtime/orchestrator_inbox.rs::newest_named` (`filter_map(ok)` ×3, a schema change reads "no session named X"); `src/runtime/budget.rs::exec_refresh_budget` (a corrupt snapshot reads as no budget); `src/git.rs::abort_after_conflict` (a failed `git status` reports "conflicted: none"); `src/spacetime/snapshot.rs::max_of`, `::canonical_rows` (*Plausible*); `src/spacetime/managed_store.rs::FileModuleHashRecord::recorded_module_hash` (unreadable reads as unrecorded and republishes); `src/models/paths.rs::expand_tilde_with_home` (no usable home leaves `~/x`); `self.home.to_str()` in `src/runtime/tasks.rs::exec_cleanup_queues` and `src/mcp/handlers/learnings.rs::handle_record_learning` (a non-UTF-8 home disables expansion); `src/service/tasks/crud.rs::normalize_repo_and_plan` (`canonicalize(..).unwrap_or_else` stores a missing plan path). Fix: return the error in each; the designed ones (`tmux.rs::has_window_or_assume_present`, `agent-health.allium: OnlyADefiniteAbsenceIsGone`) stay.

**Status on 2026-12-04:** | E14 | Smaller host fallbacks | **Partly fixed** | 64b761bb, 2ca95055, f9d41144 fixed default branch, module hash record, inbox. Left: `tmux::session_exists`; `runtime/split.rs::enter_split_outcome`, `::enter_split_with_task_outcome`; `models/budget.rs::BudgetSnapshot::load`; `git::abort_after_conflict`; `spacetime/snapshot.rs::max_of`; `models/paths.rs::expand_tilde`; `self.home.to_str()` in `runtime/tasks.rs` (7 sites) and `mcp/handlers/learnings.rs`; `service/tasks/crud.rs::normalize_repo_and_plan` |

### Notes

E14 here covers the non-home sites: `tmux::session_exists`; `runtime/split.rs::enter_split_outcome`, `::enter_split_with_task_outcome`; `models/budget.rs::BudgetSnapshot::load` (shared with U10, coordinate); `git::abort_after_conflict`; `spacetime/snapshot.rs::max_of`; `service/tasks/crud.rs::normalize_repo_and_plan`. E8 remaining: `src/mcp/handlers/tasks/mod.rs::plan_goal`, `src/mcp/handlers/keybindings.rs::next_keys`.

## Decisions

### Y9 — an abort with an adopted store

**Options:** Spec line under `StopTheManagedStoreWhenStartupAborts`: an abort before this launch wrote anything does not stop a store it adopted. This changes startup behaviour; confirm first.

Ask the user with `AskUserQuestion` before implementing this finding. Do not pick an option yourself. If the user does not answer, leave the finding unimplemented and say so at wrap-up.

### Y12 — tasks whose repo is on another host

**Options:** Add a spec line saying how a create without base_branch for a repo absent on this host behaves (refuse with a validation hint, or accept with a stored default).

Ask the user with `AskUserQuestion` before implementing this finding. Do not pick an option yourself. If the user does not answer, leave the finding unimplemented and say so at wrap-up.

## Changes

| File | Change |
|------|--------|
| `src/runtime/split.rs, src/runtime/mod.rs` | Y8 |
| `src/spacetime/managed_store.rs` | Y9; progress while waiting for the lock |
| `src/cli or src/mcp` | a setter for `learning_reflection_enabled` and a hint in the error (Y10) |
| `src/process.rs` | opt-in `with_no_default_branch()` (Y11) |
| `src/service/tasks/crud.rs` | `ServiceError::Validation` with a base_branch hint (Y12) |
| `the E8 and E14 sites listed` | return the error |

Behaviour changes start in the spec (`docs/specs/*.allium`), then tests, then code. A module change is mirrored in `src/sync/memory_caller/` and covered in `tests/memory_caller_conformance/`.

## Verification

- [ ] Run `cargo fmt` at the repo root
- [ ] Run the task's verify command (from `task_search`) green
- [ ] `cargo test --no-fail-fast > /tmp/t.txt 2>&1; echo $?` exits 0
- [ ] A test per site
