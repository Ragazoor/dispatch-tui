# Module authority and the change log

**Goal:** Close the orchestrator backlog-move hole, bound task_changes, and keep the twin from half-writes.

## Context

This work package addresses findings from the codebase review `docs/plans/2026-12-04-codebase-review.md` (task #99544). Findings with ids E, I, O, X, Z, G come from `docs/plans/2026-11-25-codebase-review.md` and are still open in the tree at `315e86b2`; their status row from the 2026-12-04 report says which sites remain. Check each against the live tree before you change it: `main` moves.

## Findings

### 🟠 Y2

**Y2. Medium — fix for O1/D6 (`0295c35a`) → an orchestrator can still kill a working agent by moving its task to backlog.** `src/mcp/handlers/tasks/crud.rs` (only `status=done` routes to `close_orchestrated_task`); `spacetime/module/src/tasks_epics.rs::update_task`, `::patch_task_row`, `::release_unseen_window`; `dispatch_request.rs::launch_given_up_in`. *Verified by the reviewer* (module path); the handler gap *Plausible*. `task_update(status="backlog")` on a running task with a live window writes a close row and the host kills the window; on another host the task reads backlog while the agent keeps running. No orchestrator log entry. Fix: the module refuses an orchestrator-actor patch that releases a held window or names a task on another host; twin; a row in the D6 conformance table; `orchestrators.allium` rule.

### 🟠 U2

**U2. Medium — `task_changes` grows without bound, and every board subscribes to all of it.** `spacetime/module/src/change_record.rs::record_task_changes` (append-only), `::delete_task_changes` (the only removal, on task delete); `spacetime/module/src/views.rs::visible_task_changes`; `orchestration.rs::task_changes_of_held`; per-turn writers in `agent_state.rs`; twin `src/sync/memory_caller/change_record.rs`. *Verified* (no prune); cost *Plausible*. Every hook-driven `sub_status` flip inserts a row; done tasks keep theirs; the view flat-maps all changes of all held tasks. No spec rule bounds it (`RequestRowsArePruned` covers other tables). Fix: a spec rule and a module prune (last N per task, or a window after done), twin and conformance; or record only the sub-status flips a wake reads.

### 🟡 Y3

**Y3. Low — fix for E9 (`558d96f2`) → the twin refuses after it wrote; one dangling epic parent blocks a whole subtree.** `src/sync/memory_caller/tasks_epics.rs::apply_delete_epic`, `::apply_batch_delete`, `::delete_epic_subtree`, `::patch_task_row_in`; `src/sync/memory_caller/session_requests.rs` (close path); `src/sync/memory_caller/mod.rs::dry_run`; module `tasks_epics.rs::store_task` (`log_entering_review(..)?`), `orchestration.rs::check_start_limit`. *Plausible.* The twin keeps a half-write the module rolls back, against `dry_run`'s own contract. An epic whose `parent_epic_id` names a missing epic now refuses every Stop→review write and every dispatch under it; rules 80 has no check that no such rows exist. Fix: run those twin bodies under `dry_run` or check first; a one-off store check for dangling parents.

### 🟡 Y6

**Y6. Low — small residues.** *Verified by the reviewer.* (a) `src/agent_tree/epic_pane.rs::alone_in_window` returns `Ok(false)` for a pane with no id, so no notice; (b) no conformance case for `check_approval_reaches_an_epic` (Z8); (c) `src/service/tasks/crud.rs::record_peer_message_sent` reads a store error from `task_exists` as "vanished". Fix: an error, a conformance case in `tests/memory_caller_conformance/learning_scope_refs.rs`, a `Result` existence read.

### 🟡 U3

**U3. Low — a resume with no pending entry is attributed to the operator.** `src/tui/update/agent.rs::handle_resumed` (`.unwrap_or((false, ChangeActor::Operator))`). *Verified by the reviewer.* Fix: log it and name `system:reactor`, or skip the persist.

### 🟡 U5

**U5. Low — the module accepts any client-named actor.** `spacetime/module/src/change_record.rs::validate_actor`. *Verified by the reviewer.* Designed (`tasks.allium: ActorOfAClientWrite`), but `orchestrator:<any>` needs no row and agent names are reused after delete, so old rows read as the new agent's. Fix (cheap): refuse an `orchestrator:` name with no row; record the agent row id.

### 🟡 O5 (from 2026-11-25)

**O5. Low — orchestrator turn and identity trust.** `spacetime/module/src/orchestrator.rs::check_orchestrator_turn` (a late Stop from a dead session clears `restarted_once` on a down row, which bypasses "died twice waits for the operator"; `OrchestratorTurnClearsTheRestartFlag` has no `requires`, *Plausible*); `src/mcp/identity.rs::from_headers` with `orchestrator_memory.rs::orchestrator_writing` (`X-Caller-Orchestrator: <name>` is trusted if the row exists, and task listings print the names, so any local process can act as the orchestrator, *Plausible*). Fix: require a live window for the turn; for identity, either a per-launch secret or a spec line that every local process is trusted. **(D7)**

**Status on 2026-12-04:** | O5 | Turn and identity trust | **Partly fixed** | 82b39749 (turn); D7 spec line on local trust not written |

### Notes

D7 (2026-11-26) and D10 (2026-12-04): write the spec line that every local process is trusted, and name `default-wrap-up-mode_set` and `verify-command_set` as open to every caller under it (`mcp-task-tools.allium`). Y6 here covers (b) and (c); Y6(a) is in the Cleanups package.

## Decisions

### U2 — how task_changes is bounded

**Options:** (a) keep the last N rows per task (as `base_branches_beyond_cap`); (b) drop a done task's rows after a window; (c) stop recording hook-driven sub_status flips other than needs_input, stale, crashed, conflict. Each needs a spec rule; (c) loses history the wake does not read.

Ask the user with `AskUserQuestion` before implementing this finding. Do not pick an option yourself. If the user does not answer, leave the finding unimplemented and say so at wrap-up.

### Y3 — dangling epic parents

**Options:** (a) a one-off store check, reported to the operator, before anything else; (b) a migration that clears dangling `parent_epic_id` (writes live data, needs a RULES_VERSION bump); (c) accept the refusal and document it.

Ask the user with `AskUserQuestion` before implementing this finding. Do not pick an option yourself. If the user does not answer, leave the finding unimplemented and say so at wrap-up.

## Changes

| File | Change |
|------|--------|
| `spacetime/module/src/tasks_epics.rs + twin` | refuse an orchestrator-actor patch that releases a held window or names another host's task (Y2) |
| `spacetime/module/src/change_record.rs, views.rs + twin` | U2 prune per decision |
| `src/sync/memory_caller/{tasks_epics,session_requests}.rs` | run refusing bodies under `dry_run` or check first (Y3) |
| `tests/memory_caller_conformance/` | D6 table row for the backlog move; Z8 case for `check_approval_reaches_an_epic`; change-log cases for feed relink, hook actor, PR poller, phoenix, batch |
| `src/service/tasks/crud.rs` | `Result` existence read in `record_peer_message_sent` (Y6c) |
| `src/tui/update/agent.rs` | no operator fallback in `handle_resumed` (U3) |
| `spacetime/module/src/change_record.rs` | refuse `orchestrator:` names with no row (U5) |
| `docs/specs/{orchestrators,tasks,mcp-task-tools}.allium` | rules for the above and the D7/D10 trust line |
| `spacetime/module/src/rules.rs, src/sync/rules_gate.rs` | bump both together if rules change; rebuild module and bindings |

Behaviour changes start in the spec (`docs/specs/*.allium`), then tests, then code. A module change is mirrored in `src/sync/memory_caller/` and covered in `tests/memory_caller_conformance/`.

## Verification

- [ ] Run `cargo fmt` at the repo root
- [ ] Run the task's verify command (from `task_search`) green
- [ ] `cargo test --no-fail-fast > /tmp/t.txt 2>&1; echo $?` exits 0
- [ ] `spacetime/module-tests` pass; module rebuilt with `./scripts/build-managed-module.sh`
- [ ] Conformance suite passes with the new cases
