# Agent tree

**Goal:** The agent tree never kills an editor on a stale mark, shows every change, and keeps its files and panes in step with what it shows.

## Context

This work package addresses findings from the codebase review `docs/plans/2026-12-05-codebase-review.md` (task #99781). Check each finding against the live tree before you change it: `main` moves. Behaviour changes start in `docs/specs/*.allium`, then tests, then code; a module change is mirrored in `src/sync/memory_caller/` with a conformance case, and `RULES_VERSION`/`BOARD_RULES_VERSION` move together.

**Already decided by the operator (do not re-ask):** D14 (2026-12-05): the diff refresh fingerprint adds each open file's size and change time (spec RefreshAgentTreeDiff first).

## Findings

### 🟠 H1

**H1. Medium — a failed content mark can kill the editor and lose unsaved edits.** `src/agent_tree/diff_pane.rs::mark_content`, `::reconcile_diff_pane`, `::show_in_lower_pane`; `src/dispatch/agents.rs::discard_agent_tree_panes`. *Verified by the reviewer.* The pane is respawned as the editor, then `@dispatch_pane_content=editor` fails and is only logged; the stale `diff` mark stays. The next Space reads it as the diff; the one after runs `kill-pane` on the editor; hiding the tree does the same. A fallback that drives a kill. Fix: write the mark before `respawn-pane` and abort if it fails; on a fresh split, kill the new pane and return an error if marking fails.

### 🟠 H2

**H2. Medium — the diff pane goes stale when an edit keeps the line counts.** `src/agent_tree/diff_viewer.rs::open_files_fingerprint`, `::rebuild`; spec `RefreshAgentTreeDiff` ("only re-read the diffs when the answer changes"). *Verified by the reviewer.* `timeout = 5` → `10` → `15` is `+1 -1` each time, so the pane keeps showing `10`. Fix (spec first): add each open tracked file's size and mtime to the fingerprint, as for untracked files.

### 🟠 H3

**H3. Low-Medium — a file replaced by a directory, or the reverse, hides a change.** `src/agent_tree/model.rs::insert_path` (matches a child by name, not kind). *Verified by the reviewer.* `D foo` and untracked `foo/bar`: `foo/bar [Added]` never appears; breaks `AgentTreeIsGitDerived`. Fix: match name and kind with distinct widget ids; a `TreeItem::new` failure should not become an empty tree.

### 🟡 H4

**H4. Low — the diff size cap applies after git's whole output is in memory.** `diff_viewer.rs::file_diff` via `git.rs::run_git`. *Plausible.* A growing untracked log of hundreds of MB is re-read every tick. Fix: check the size first, or cap the output.

### 🟡 H5

**H5. Low — a selected commit falls back to the whole branch when it drops past the 50-commit list.** `src/agent_tree/state.rs::adopt_commit_list`. *Verified by the reviewer.* The spec's fallback is for a commit the branch no longer holds. Fix: check `merge-base --is-ancestor`, or keep the selection with a notice.

### 🟡 H6

**H6. Low — a tree killed by tmux orphans its diff pane.** `src/agent_tree/run.rs::DiffPaneTeardown` (`Drop` only; SIGHUP does not unwind). *Verified by the reviewer.* Fix: handle SIGHUP/SIGTERM in `agent-tree` and run the teardown.

### 🟡 H7

**H7. Low — a dead poller freezes its list silently.** `run.rs::drain_agent_reads`, `::drain_commit_reads`, `ResumeRequests::drain` (`Disconnected` treated as `Empty`). *Plausible.* Fix: set the section's notice on `Disconnected`.

### 🟡 H8

**H8. Low — agents with an unparseable window name vanish from the list.** `run.rs::agent_list_from`, `render/agents.rs::orchestrator_row`, `render/epic.rs::EpicRow::from`. *Verified by the reviewer.* Fix: keep the row with an error marker.

### 🟠 H9

**H9. Low-Medium — fix for T12 → the startup source write and the open-set write have no retry or trace.** `run.rs::run` (startup `Branch{fork_point: None}` write under `let _`), `::republish_stale_source` (allow reason "already shown and remembered" is false on the startup path), `::publish_open_set` (early return leaves `open_diffs` ahead of the file and, on teardown, skips `reconcile_diff_pane`). *Verified by the reviewer.* Breaks `NodeDiffOpenMatchesOpenSet` and `KillAgentTreeDiffPaneWithItsTree`. Fix: route the startup write through `publish_selected_source`; track `published_open` and retry it on the tick; reconcile in teardown even when the write fails.

### 🟡 H10

**H10. Low (docs) — `docs/module-map.md` says open-set reads "soft-fail to nothing is open"; `open_set.rs::read_open_set` now returns an error.** *Verified by the reviewer.*

## Changes

| File | Change |
|------|--------|
| `src/agent_tree/diff_pane.rs` | Mark before respawn; abort or kill the new pane when marking fails. |
| `src/agent_tree/diff_viewer.rs` | Fingerprint size+mtime; size check before diff. |
| `src/agent_tree/model.rs` | Match child by name and kind. |
| `src/agent_tree/state.rs` | Commit selection check against the branch, not the 50-row list. |
| `src/agent_tree/run.rs` | Startup source write through publish_selected_source; published_open retry; signal teardown; Disconnected notices; keep rows with bad window names. |
| `docs/specs/agent-tree*.allium, docs/module-map.md` | Spec lines first; fix the open-set wording. |

## Verification

- [ ] A failing test for each behaviour change before the code change
- [ ] `cargo fmt`, then the verify command from `task_search` (`./scripts/verify.sh`) green
