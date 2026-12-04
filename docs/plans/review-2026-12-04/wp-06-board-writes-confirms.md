# Board writes, confirms and delete teardown

**Goal:** The board never writes a stale status over the store, never loses a window on merge, and acts only on what a prompt named.

## Context

This work package addresses findings from the codebase review `docs/plans/2026-12-04-codebase-review.md` (task #99544). Findings with ids E, I, O, X, Z, G come from `docs/plans/2026-11-25-codebase-review.md` and are still open in the tree at `315e86b2`; their status row from the 2026-12-04 report says which sites remain. Check each against the live tree before you change it: `main` moves.

## Findings

### 🟠 Y14

**Y14. Low-Medium — `ConfirmDone` acts on the status read when the prompt opened (sibling of I1).** `src/tui/update/lifecycle.rs::prompt_move_to_done`, `::handle_confirm_done`. *Plausible.* "Move X to Done?" opens on a windowless review task; an orchestrator's `task_resume` gives it a live window; `y` kills the fresh session and writes Done. Fix: store `(id, status, window)` at prompt time and skip any task that changed.

### 🟡 Y15

**Y15. Low — `StatusState::show_error` splits a message on its own blank line.** `src/tui/types/state.rs::StatusState::show_error`. *Plausible.* Fix: keep errors as a `Vec<String>`.

### 🟠 I4 (from 2026-11-25)

**I4. Medium — optimistic window releases write the board's stale status over the store's.** `src/tui/update/agent.rs::handle_window_gone`, `::handle_agent_crashed`, `::handle_resumed`; `src/tui/update/epics.rs::release_subtask_windows`; `src/tui/commands/task.rs::PersistFields::from_task` (`StatusWrite::Both`); `src/runtime/tasks.rs::exec_persist_task`. *Verified by the reviewer*; the race window is narrow. The module's HookStop moves a task to review and the window exits; `WindowGone` arrives before the refresh; `handle_agent_crashed` persists `running/crashed` over the store's review. A merged PR's Done can be reverted the same way. `StatusWrite` exists for this and is used only on detach. Fix: window releases write `StatusWrite::Neither`; the crash writes `SubStatusOnly`.

**Status on 2026-12-04:** | I4 | Window releases write stale status | **Open** | ilse4 (#99539) landed nothing |

### 🟠 I5 (from 2026-11-25)

**I5. Low-Medium — `handle_pr_merged` leaks the window when the board's copy is stale.** `src/tui/update/pr.rs::handle_pr_merged`. *Verified by the reviewer.* The module cleared `tmux_window` on merge; if the board's task is missing or not review/done, the handler returns before `KillTmuxWindow`, and nothing else knows the window. Fix: kill whenever a window was passed; gate only the status and notice on the board state.

**Status on 2026-12-04:** | I5 | `handle_pr_merged` leaks the window | **Open** | ilse4 |

### 🟠 I6 (from 2026-11-25)

**I6. Low-Medium (plausible) — the board's list can duplicate, resurrect or blank cards.** `src/tui/update/lifecycle.rs::handle_task_created`, `src/tui/update/epics.rs::handle_epic_created` (append without a duplicate check), `src/tui/update/agent.rs::handle_task_updated` (a late update re-adds a locally deleted card); `::handle_refresh_tasks`, `::tick_dispatching`, `src/tui/update/epics.rs::handle_refresh_epics` with `src/runtime/tasks.rs::read_board` (an empty snapshot right after a reconnect blanks the board and prunes the selection and the dispatching marks). Fix: upsert on Created; ignore ids deleted locally; reads say "not synced" apart from empty.

**Status on 2026-12-04:** | I6 | Board list duplicates or blanks cards | **Open** | ilse4 |

### 🟠 X5 (from 2026-11-25)

**X5. Medium-Low — fix for R3 (e0e4b62a) → delete-first gives a wrong retry message; single delete still tears down first.** `src/runtime/tasks.rs::exec_batch_delete`, `src/runtime/epics.rs::exec_delete_epic`, `::exec_cleanup_queues`, `::cleanup_outcome`, `src/tui/update/lifecycle.rs::handle_cleanup_failed`; `src/runtime/tasks.rs::exec_delete_task`. *Verified by the reviewer.* After a delete succeeds and the teardown fails, the board says "Delete the task again to retry" for a row that is gone; a failed window kill counts as success. Fix: a message naming the leftover path; surface the failed kill; delete-first for single delete too, or a spec line that accepts the race.

**Status on 2026-12-04:** | X5 | Delete-first retry message | **Open** | ilse4; 4f98e07a makes the message more frequent |

## Changes

| File | Change |
|------|--------|
| `src/tui/update/agent.rs, src/tui/update/epics.rs` | window releases write `StatusWrite::Neither`; crash writes `SubStatusOnly` (I4) |
| `src/tui/update/pr.rs` | kill whenever a window was passed (I5) |
| `src/tui/update/lifecycle.rs, epics.rs, src/runtime/tasks.rs` | upsert on Created; ignore locally deleted ids; "not synced" apart from empty (I6) |
| `src/runtime/tasks.rs, src/tui/update/lifecycle.rs` | leftover-path message; surface a failed kill; delete-first for single delete (X5) |
| `src/tui/update/lifecycle.rs` | store `(id, status, window)` at the Done prompt (Y14) |
| `src/tui/types/state.rs` | errors as `Vec<String>` (Y15) |

Behaviour changes start in the spec (`docs/specs/*.allium`), then tests, then code. A module change is mirrored in `src/sync/memory_caller/` and covered in `tests/memory_caller_conformance/`.

## Verification

- [ ] Run `cargo fmt` at the repo root
- [ ] Run the task's verify command (from `task_search`) green
- [ ] `cargo test --no-fail-fast > /tmp/t.txt 2>&1; echo $?` exits 0
- [ ] A test per site: release after a store-side review keeps review; ConfirmDone skips a task that gained a window
