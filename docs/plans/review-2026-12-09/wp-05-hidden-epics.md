# Hidden epics

**Goal:** An unreadable hide-list is never overwritten by an unrelated overlay close, and the pane resume follows the same rule as the other starts.

## Context

This work package addresses findings from the codebase review `docs/plans/2026-12-09-codebase-review.md` (task #99804, aglae). Check each finding against the live tree before you change it: `main` moves. Behaviour changes start in `docs/specs/*.allium`, then tests, then code; a module change is mirrored in `src/sync/memory_caller/` with a conformance case, and `RULES_VERSION`/`BOARD_RULES_VERSION` move together.

**Decided by the operator (D17, 2026-12-09):** while the hide-list is unreadable, closing the `[f]` overlay saves the hide-list only if the operator toggled a hide in that overlay; the repo and package filters still save.

## Findings

### 🟠 B11

**B11. Medium — closing the filter overlay after an unreadable hide-list saves an empty list and restarts the held orchestrators.** `src/tui/update/board_filter.rs::handle_close_board_filter` (saves `hidden_epics` unconditionally, then clears `hide_list_unreadable`), `src/runtime/mod.rs::load_board_filter`. *Verified.* Chain: W2 fix (dfb76583). The spec says "the next close of the overlay saves", but any close, even one that only changed the repo filter, overwrites the malformed value. The next tick reads a valid empty list, every hidden epic shows again and its orchestrator starts: the restart W2 exists to prevent, and the value a person could have repaired is gone. Fix (spec first, `board-layout.allium`): while the list is unreadable, save the hide-list only after the operator toggled a hide in this overlay; repo and package saves stay. Test: an untouched close keeps the setting and the hold. Decision D17.

### 🟡 B12

**B12. Low — the agent-tree pane's resume ignores an unreadable hide-list.** `src/mcp/handlers/hooks.rs::handle_pane_resume` (no `HiddenHere::start_refusal`). *Verified by the reviewer.* W2 sibling: `task_dispatch`, `task_resume` and `orchestrator_restart` refuse; the pane does not, and `agent-tree.allium: ResumeIsTheBoardsOwnResume` is silent. Fix: refuse with the same text, or write "the pane's resume is not refused" into the spec; a test either way.

## Decisions

### B12 — the pane resume and an unreadable hide-list

**Question:** Should the agent-tree pane's resume be refused while the hide-list is unreadable?

**Options:** (a) Refuse with `HiddenHere::start_refusal`, like `task_resume` — consistent, but the operator's own keypress is refused. (b) Write "the pane's resume is not refused" next to `ResumeIsTheBoardsOwnResume` — no code change, a spec line and a test.

Ask the user with `AskUserQuestion` before implementing this finding. Do not pick an option yourself. If the user does not answer, leave the finding unimplemented and say so at wrap-up.

## Changes

| File | Change |
|------|--------|
| `docs/specs/board-layout.allium, agent-tree.allium` | D17 rule; B12 line |
| `src/tui/update/board_filter.rs` | B11: track a hide toggle; skip the hide-list save otherwise |
| `src/mcp/handlers/hooks.rs` | B12 |

## Verification

- [ ] A failing test for each behaviour change before the code change
- [ ] `cargo fmt`, then the verify command from `task_search` (`./scripts/verify.sh`) green
