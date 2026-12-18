# Epic deletion

**Goal:** Keep pinned agents and surviving worktrees intact across single and batch epic deletion.

## Context

Package 02 from the [18 December review](../2026-12-18-codebase-review.md). References are at `7c560c9b`. Check current code and local main for intervening fixes. Start with `docs/specs/epics.allium`, `docs/specs/split-pane.allium`.

## Findings

### R3 · High · A refused epic delete can kill a pinned agent

*Verified.* `8b427a8a` permits deletion with running agents. `src/tui/update/epics.rs:309,371,496` `handle_delete_epic` and `split_teardowns` defer only Cleanup. `src/tui/update/split_pane.rs:313` `maybe_respawn_split_pane` clears the pin and queues RespawnPane ahead of Delete. `selection.rs:363–385` does the same for batches. `src/runtime/split.rs:209` and `src/dispatch/split_panes.rs:176` replace the pane process even if the store then refuses. `docs/specs/epics.allium:475–495` says both “only once the delete has gone through” and “before the DB call”. Resolve the ordering conflict, preferably deferring unpin and respawn until commit. Test refusal in both paths with a pinned live task.

### R4 · High · Successful deletion can tear down a surviving task

*Verified.* `src/tui/update/epics.rs:338` `teardown_epic_subtree` saves the displayed targets. Move a running task out via MCP before the reducer runs. `spacetime/module/src/tasks_epics.rs:1452` `delete_epic_subtree` deletes only current members. `src/runtime/epics.rs:47` `exec_delete_epic` and `src/runtime/tasks.rs:639` `exec_batch_delete` still submit the old window and worktree for cleanup. The opposite race strands resources. Bind cleanup to the committed targets, either with reducer-owned teardown rows or by refusing a changed target set including windows and worktrees. Exercise moves in both directions for single and batch deletion.

## Decisions

Ask the operator through the assigned orchestrator when present. Batch these questions and wait for answers before implementing the affected findings. The proposed fixes above are recommendations. Leave unanswered items unimplemented and identify them at wrap-up. Record behavior decisions in the relevant Allium specs, then add failing tests before changing code.

### R3 · When should a pinned pane be released?

Defer unpin and respawn until commit, which leaves a short pending interval, or reserve the delete before touching the pane, which needs recovery if the host stops.

### R4 · How should cleanup identify the resources covered by the commit?

Return or persist exact committed targets, adding a reducer contract and consumption logic, or reject changed membership or resource identities, making operators retry stale deletes.

## Changes

| File | Change |
|---|---|
| `docs/specs/epics.allium`<br>`docs/specs/split-pane.allium` | Record the agreed rules and edge cases in the applicable specs. |
| `src/tui/update/epics.rs`<br>`src/tui/update/selection.rs`<br>`src/tui/update/split_pane.rs` | Avoid queuing destructive work from provisional selection. Keep the pin on refusal. |
| `src/runtime/epics.rs`<br>`src/runtime/tasks.rs` | Bind cleanup to accepted targets in both paths and preserve partial batch outcomes. |
| `src/runtime/split.rs`<br>`src/dispatch/split_panes.rs` | Check ownership at execution and exercise the real respawn path on a private test socket. |
| `spacetime/module/src/tasks_epics.rs`<br>`src/sync/memory_caller/tasks_epics.rs` | Implement the chosen membership and resource guarantee in both stores. |

## Verification

- [ ] Pin a live task, refuse deletion and assert no pane, window or worktree mutation. Move tasks in and out between selection and commit, including a changed window and worktree. Repeat for batches. Use tests/tmux_harness for real tmux.
- [ ] For reducer changes, mirror shared rules in `src/sync/memory_caller/`, update `tests/memory_caller_conformance.rs` and the relevant reducer tests, and check both rules versions. Run `./scripts/build-managed-module.sh`, `./scripts/regenerate-spacetime-bindings.sh`, `./scripts/check-spacetime-module.sh` and `cargo test --test memory_caller_conformance`.
- [ ] Run `./scripts/check-allium.sh` and check spec agreement. Run the root suite with `cargo test --no-fail-fast > /tmp/t.txt 2>&1; echo $?`. Check the status and any skips. Use the task's Verify command from `task_search` before rebase.
