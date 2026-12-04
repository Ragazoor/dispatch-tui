# Codebase review — 2026-12-04

Task #99544 (lorenzo2). Follows `docs/plans/2026-11-25-codebase-review.md` (task #99236).

**Range.** `c1b2aa84..315e86b2` on `main`, 150 commits (no merges; 127 touch `src`, `spacetime/module/src`, `plugin`, `scripts` or `tests`). `c1b2aa84` is on `main`, so no rebase mapping was needed. **The next run starts at `315e86b2`.**

Main themes: the 2026-11-25 work packages (epic #69712, since deleted); unreadable rows shown instead of defaulted (D1, `ad81fe72`); module reducers refuse instead of no-op (D3, `558d96f2`); orchestrator close authority (D6, `0295c35a`); merge runbooks check bot logins (D8, `622d8087`); the task change log with its actor (`7a95245a`..`a105e230`); a per-repo default wrap-up mode (`7b7bec82`); agent windows off the tmux status bar (`ba27b5e7`); paused/parked/kept agent states in `task_search` (`949aba48`..`4e9c2b89`); `usage-limit_read` (`6d29624f`); the agent tree's whole-branch view (`43006ceb`); verify skips the module check when its inputs are unchanged (`1d37ff2d`); pr-monitoring and operator-voice skills.

**How.** Seventh run of `.claude/skills/repo-health-review`. Seven read-only reviewers, the 127 code commits split by path with none left over (checked by script): (S_mod) status and regression audit of the module, sync and orchestrator findings; (S_host) the same for startup, settings, tmux, MCP, managed store and home paths; (S_tui) the same for the TUI, editors, gate scripts and lints, plus mutation recipes; (C_actor) change log, wrap-up default, names, learnings; (C_mcp) agent states, usage limit, verify scripts, exit sequence, log-warning feed; (C_tui) agent tree, package cards, hidden windows, prompts, plugin skills, and the six board-search commits the last run read only by pattern scan; (F_sync) the fresh area. I re-read the code behind Y1, F1, U1, U2 and U7, ran the gates, recounted the fallback inventory and mutation-tested four graduated gates (§3.6).

**State of the last round's packages.** Ten of the sixteen packages landed. Six closed on 2026-12-04 at 18:14 UTC with no commit on `main` and no branch left: zenon2 (#99533, E4/Z1), ilse4 (#99539, I4–I6/X5), fred7 (#99540, D2), enzo3 (#99541, E11/E12/G12–G16/lints), lydia2 (#99542, E16), yong2 (#99543, cleanups). Their findings are **Open** in §2; §5 asks whether to file them again.

**Gates (on `315e86b2`; rustc 1.99.1 via rustup, equal to the pin; `tmux`, `spacetime` and `sccache` on `PATH`).**
- `cargo clippy --all-targets -- -D warnings`: **green**.
- `scripts/gates.sh --check`: **green** (exit 0).
- `cargo test --no-fail-fast`: **one failure**, 7,848 passed, 1 failed, 1 ignored, no `skipping` lines. The failure was `tests/spacetime_module.rs::subscription::a_learning_recorded_elsewhere_is_retrievable_and_rag_ranked_from_here`: `Connection reset by peer` on the `spacetime call` schema fetch. A rerun of that target passed (28/28). It is a harness gap, not a code regression: Q1.
- Coverage not re-measured. The 2026-11-25 error-handling lint counts (clippy `let_underscore_must_use` etc.) were not re-measured; §4 recounts the grep inventory.

**Confidence key.** *Verified*: I re-read it in the code. *Verified by the reviewer*: a reviewer re-read it at `315e86b2`, I did not. *Plausible*: the path exists, but the outcome depends on environment or timing.

## 1. Executive summary

- **A fix commit silently reverted four earlier commits (Y1, High).** `558d96f2` (D3, module refusals) put back the pre-change state of `f0e87030`, `ecda4fd4`, `c9593322` and `254b59c6`, specs and tests included. The resume-during-dispatch race is back, and setup refusals log at warn again. The suite stays green because the guarding tests went too.
- **A store outage makes the orchestrator host kill every live orchestrator window on this host (F1, High).** A disconnect clears the row cache; the next tick sees no orchestrator rows but remembers the windows, and closes them. D1's hold only covers unreadable rows, not absent ones.
- **The 2026-11-25 round: 28 of 53 items fixed**, 10 partly, 15 open. Ten packages landed; six closed with nothing landed, and they hold all 15 open items.
- **New features carry authority and growth gaps.** Any MCP caller, an agent included, can set a repository's default wrap-up mode to `rebase` for every later task (U1). `task_changes` grows without bound and every board subscribes to all of it (U2). pr-monitoring acts on any commenter's request (T1).
- **The graduated gates still miss their nearest variants** (fourth run). `check-conformance-ids.sh` cannot see a rustfmt-wrapped `real.create_task`, which is how most task creates are written (Y13, mutation-confirmed).

## 2. Status of the 2026-11-25 findings

| # | Finding | Status | Where |
|---|---|---|---|
| E1 | Undecodable orchestrator row drives a kill | Fixed, residue | ad81fe72 (tick holds on unreadable rows); absent rows: F1; hold and read are separate reads: Y4 |
| E2 | Orchestrator launches without caller identity | Fixed | ae31d3b0, d6bf2c30; the task-agent arm stays best-effort as `CallerIdentityDependsOnTheLaunch` allows |
| E3 | Unreadable pin; quiet host registration | Fixed, residue | 39402e40, 5062a91d; a refused or timed-out push is still swallowed: F5 |
| E4 | Failed origin read saves empty `github_path` | **Open** | zenon2 (#99533) landed nothing; also feeds Y7 |
| E5 | Failed settings reads default | Fixed, residue | 862536f0, 0da7d20b; no repair surface for a bad value: Y10 |
| E6 | Prefix keys and window setup ignore failures | Fixed | d2dc2b95, 491b448c, 678d5c70, de50b82e |
| E7 | Window-kill helpers fail open | Fixed | 4f98e07a, 491b448c |
| E8 | MCP handlers read store errors as absent | **Partly fixed** | 87c85a3b, e44adb25, 0fcdfae4, 24254485. Left: `src/mcp/handlers/tasks/mod.rs::plan_goal` (`.ok()?` ×2), `src/mcp/handlers/keybindings.rs::next_keys` (`read_override_entries(..).unwrap_or_default()`) |
| E9 | Reducers succeed silently | Fixed, regressions | 558d96f2; it also reverted four commits (Y1) and refuses after a twin write (Y3) |
| E10 | Decode soft-fails | **Partly fixed** | ad81fe72; four decoders and the by-id request reads still default: F3 |
| E11 | Gate scripts pass when their scan fails | **Open** | enzo3 (#99541) landed nothing |
| E12 | Hook scripts hide failures | **Open** | enzo3; `task-status-hook` `Stop)` arm unchanged (D7) |
| E13 | Launch reads the active window without `$TMUX_PANE` | Fixed for the launch | c172fd1d; siblings: Y8 |
| E14 | Smaller host fallbacks | **Partly fixed** | 64b761bb, 2ca95055, f9d41144 fixed default branch, module hash record, inbox. Left: `tmux::session_exists`; `runtime/split.rs::enter_split_outcome`, `::enter_split_with_task_outcome`; `models/budget.rs::BudgetSnapshot::load`; `git::abort_after_conflict`; `spacetime/snapshot.rs::max_of`; `models/paths.rs::expand_tilde`; `self.home.to_str()` in `runtime/tasks.rs` (7 sites) and `mcp/handlers/learnings.rs`; `service/tasks/crud.rs::normalize_repo_and_plan` |
| E15 | TUI silent drops | Fixed | d5615c7c, 3b6e4e90, ad957760; three sites kept, each named by a spec rule |
| E16 | Stored `~` paths no longer expanded | **Open** | lydia2 (#99542) landed nothing; feeds now hit too (Y7) |
| O1 | Orchestrator closes a working task | Fixed on close | 0295c35a, db4a13d5; a move to backlog does the same: Y2 |
| O2 | Close of a task on another host | Fixed | 0295c35a |
| O3 | Merge runbooks trust any bot | Fixed | 622d8087, 17119c27, 23798484 |
| O4 | Wakes and starts fail without a trace | **Partly fixed** | f9d41144, 43664a36, d6bf2c30; `orchestrator_inbox.rs::send` still counts a read timeout as delivered; held wakes resent: Y5 |
| O5 | Turn and identity trust | **Partly fixed** | 82b39749 (turn); D7 spec line on local trust not written |
| O6 | Ready marks | **Partly fixed** | 0295c35a (agent must exist); `tui/update/orchestrators.rs::handle_toggle_ready` still removes an agent's mark |
| O7 | Side pane decides when the window closes | Fixed | 9d1db107, 026453f5; residue Y6(a) |
| O8 | Curation and waiting items | Fixed | 0295c35a, db4a13d5, 23433e71 |
| I1 | Confirm prompts resolve the target late | Fixed | 7b65f530, ad957760; sibling `ConfirmDone`: Y14 |
| I2 | Esc leaves parked cards selected | Fixed | 049ebf83, 3b6e4e90 |
| I3 | Picker becomes "root epic" | Fixed | ca6c29eb, 3b6e4e90 |
| I4 | Window releases write stale status | **Open** | ilse4 (#99539) landed nothing |
| I5 | `handle_pr_merged` leaks the window | **Open** | ilse4 |
| I6 | Board list duplicates or blanks cards | **Open** | ilse4 |
| I7 | Override file race; reorder index | Fixed | 4d7e4cb2, ad957760 |
| Z1 | Verify command crosses repositories | **Open** | zenon2 |
| Z2 | `rescope_epic_learnings` | Fixed | 558d96f2 (removed) |
| Z3 | Usage cap clamped | Fixed | 558d96f2 |
| Z4 | Created-epic reply rebuilt; `sync_dir` after rename | **Open** | yong2 (#99543) landed nothing |
| Z5 | Seed normalisers leave no trace | **Partly fixed** | 558d96f2 keeps the original `scope_ref`; `seed_learnings` returns no count |
| Z6 | Hook reducer residues | Fixed | 558d96f2 |
| Z7 | Orchestrator negative conformance; twin atomicity | Fixed | 0295c35a, 23433e71, db4a13d5 |
| Z8 | Orphan epic learnings | Fixed, no conformance case | 558d96f2; only `spacetime/module-tests` covers `check_approval_reaches_an_epic`: Y6(b) |
| X1 | "Cannot tell" counts as ours | Fixed | e1514fbf, 331d049c |
| X2 | Lint misses `ProcessRunner::run` | Fixed | b0700a26, 331d049c |
| X3 | Publish lock optional | Fixed, regression | 2ca95055, cfc87968; an abort now kills an adopted store: Y9 |
| X4 | No SIGKILL at the deadline | Fixed | 6ef0d9dd |
| X5 | Delete-first retry message | **Open** | ilse4; 4f98e07a makes the message more frequent |
| X6 | Kept card moved to backlog is deleted | Fixed | 558d96f2 |
| X7 | Small residues | **Partly fixed** | 4f98e07a, 678d5c70 fixed the home tag. Left: `keep_awake::hold_command` and `embeddings::EmbeddingService::new_noop` (test callers only), "unfollowed" in `store/queries/mod.rs::confirm_removed` |
| G12 | `check-conformance-ids.sh` misses shapes | **Open, worse** | enzo3; also misses wrapped real creates: Y13 |
| G13 | Kill gate misses variants | **Partly fixed** | 139ae76c; still misses an aliased import, a kill inside an allowed function name, and `kill-session` (mutation-confirmed, §3.6) |
| G14 | Home-lookup gate false negatives | **Open** | wrapped `var(\n"HOME")` and `env!("HOME")` pass (mutation-confirmed) |
| G15 | Name-based guards | **Open** | enzo3 |
| G16 | Scope and noise | **Partly fixed** | 558d96f2 fixed the unused `req`; `check-retired-ids.sh` depth and `\|\| true`, `check-spec-style.sh` text baseline remain |
| Lints | Error-handling lint rollout | **Open** | enzo3; `Cargo.toml` has only `unwrap_used`/`expect_used`; no `check-shell-fallbacks.sh` |
| D2 | Editors save with parse errors | **Open** | fred7 (#99540) landed nothing |

Decisions: D1, D3, D4, D5, D8 implemented; D6 implemented on the close path only (Y2); D7 open (no Stop "counts unknown", no local-trust spec line).

Yield: 28 of 53 fixed. 10 partly: E8, E10, E14, O4, O5, O6, Z5, X7, G13, G16. 15 open, all in the six packages that landed nothing. Regression chains: E9 fix (558d96f2) → Y1 and Y3; O1 fix (0295c35a) → Y2; E1 fix (ad81fe72) → F1 and Y4; X3 fix (2ca95055) → Y9; E13 fix (c172fd1d) → Y8; O4 fix (f9d41144) → Y5; 64b761bb + 35aa7be0 + E4 → Y7.

## 3. Findings

Every module finding with a twin counterpart must be mirrored in `src/sync/memory_caller/` and covered in `tests/memory_caller_conformance/`.

### 3.1 Regressions in last round's fixes

**Y1. High — `558d96f2` silently reverted four commits: the resume-during-dispatch guard and info-level setup refusals are gone.** `src/tui/update/agent.rs::handle_resume_task`, `src/tui/input/table.rs::activation_context`, `src/tui/ui/kanban/mod.rs::action_hints`, `src/dispatch/request_host.rs` (`SetupRefusal`, `is_setup_refusal` deleted), `src/service/tasks/dispatch.rs::report_failure`, `src/dispatch/worktree.rs`, `src/dispatch/agents.rs::dispatch_with_prompt`, `docs/specs/dispatch.allium` (`ResumeTask`'s `requires: not dispatching(task)`, `SetupRefusalsLogBelowWarn`), `docs/specs/keybindings.allium`, `docs/specs/split-pane.allium`. *Verified*: `git diff f0e87030~1 558d96f2` over the 16 files that `f0e87030`, `ecda4fd4`, `c9593322` and `254b59c6` touched is empty, and `558d96f2` alone removes 212 lines from them; `git grep SetupRefusal 315e86b2` finds nothing. Its message names none of this. Why it happened is not known: an agent that wrote files from a stale copy, or the wrap-up rebase path itself. Finding out is the package's first step, because it decides where Q2's guard goes. The three TUI tests and the setup-refusal test that pinned the behaviour went in the same commit, so the suite stayed green. Failure: a backlog task that kept its worktree is dispatched; while it provisions, Space shows "resume" and starts `claude --continue` in the old worktree; provisioning then fails on the duplicate window name. Setup refusals log at warn again and feed log-warning cards. Fix: cherry-pick the four commits on top of `main` (do not revert `558d96f2`, its module changes are wanted), resolve against `b0700a26`, `4ce34d1d`, `64b761bb`, `862536f0`, and run the suite. Graduate the class: Q2.

**Y2. Medium — fix for O1/D6 (`0295c35a`) → an orchestrator can still kill a working agent by moving its task to backlog.** `src/mcp/handlers/tasks/crud.rs` (only `status=done` routes to `close_orchestrated_task`); `spacetime/module/src/tasks_epics.rs::update_task`, `::patch_task_row`, `::release_unseen_window`; `dispatch_request.rs::launch_given_up_in`. *Verified by the reviewer* (module path); the handler gap *Plausible*. `task_update(status="backlog")` on a running task with a live window writes a close row and the host kills the window; on another host the task reads backlog while the agent keeps running. No orchestrator log entry. Fix: the module refuses an orchestrator-actor patch that releases a held window or names a task on another host; twin; a row in the D6 conformance table; `orchestrators.allium` rule.

**Y3. Low — fix for E9 (`558d96f2`) → the twin refuses after it wrote; one dangling epic parent blocks a whole subtree.** `src/sync/memory_caller/tasks_epics.rs::apply_delete_epic`, `::apply_batch_delete`, `::delete_epic_subtree`, `::patch_task_row_in`; `src/sync/memory_caller/session_requests.rs` (close path); `src/sync/memory_caller/mod.rs::dry_run`; module `tasks_epics.rs::store_task` (`log_entering_review(..)?`), `orchestration.rs::check_start_limit`. *Plausible.* The twin keeps a half-write the module rolls back, against `dry_run`'s own contract. An epic whose `parent_epic_id` names a missing epic now refuses every Stop→review write and every dispatch under it; rules 80 has no check that no such rows exist. Fix: run those twin bodies under `dry_run` or check first; a one-off store check for dangling parents.

**Y4. Low — fix for E1 (`ad81fe72`) → the hold check and the reads it guards are separate reads.** `src/runtime/orchestrator_host.rs::OrchestratorHost::tick`. *Plausible.* A row turning undecodable between `unreadable_rows()` and `list_orchestrators()` drives `CloseGone`. Fix: one read returning rows plus unreadable keys; package with F1.

**Y5. Low — fix for O4 (`f9d41144`) → a wake Claude Code holds is sent again every tick.** `src/runtime/orchestrator_host.rs::wake_live`, `::commit_seen`; `src/runtime/orchestrator_inbox.rs::send`, `::not_delivered`. *Plausible.* If `state: held` means queued, the orchestrator gets duplicate wake lines. Fix: settle what "held" means; if queued, commit `seen` on held and show a notice.

**Y6. Low — small residues.** *Verified by the reviewer.* (a) `src/agent_tree/epic_pane.rs::alone_in_window` returns `Ok(false)` for a pane with no id, so no notice; (b) no conformance case for `check_approval_reaches_an_epic` (Z8); (c) `src/service/tasks/crud.rs::record_peer_message_sent` reads a store error from `task_exists` as "vanished". Fix: an error, a conformance case in `tests/memory_caller_conformance/learning_scope_refs.rs`, a `Result` existence read.

**Y7. Medium — a feed epic stops removing cards when a saved repo path is not a usable repository.** Chain: `35aa7be0` (stored paths no longer expanded at use) + `64b761bb` (failed default-branch read refused) + E4 (`origin_github_repo` `.ok()?`). `src/dispatch/mod.rs::resolve_feed_item_repo_paths`, `::resolve_repo_path_with`; `src/feed/exec.rs::resolve_base_branches`; `src/feed/ingest/mod.rs::FeedItemWithTarget::zip`; `src/feed/cycle.rs::FeedCycle::sync_emission`. *Verified by the reviewer.* A saved path whose clone was deleted, a non-git directory of the same name, or a legacy `~/code/api` row matches by directory name; `symbolic-ref` exits 128; the item is withheld and the whole post switches to additive mode, so merged or closed PR cards are never removed. Fix: drop a candidate that is not a repository (needs E4's `Result<Option<_>>`); exempt only the withheld item's card from removal (`feeds.allium: DegradedNonEmptyEmission`); a feed test with a stale saved path. Package with E4, Z1 and E16.

**Y8. Low-Medium — the `$TMUX_PANE` fix (`c172fd1d`) repeats its mistake in two siblings.** `src/runtime/split.rs::board_pane` (falls back to an untargeted `tmux::current_pane_id`); `src/runtime/mod.rs::wire_tmux_for_tui` (`current_window_context(..).ok()`: a failed read becomes session `""`, so `publish_store_server`, `publish_board_port` and `publish_board_data_dir` skip with no setup error). *Verified by the reviewer*; outcome *Plausible*. Companion panes and `dispatch` commands then reach the default port and managed store. Fix: `board_pane` errors without `self_pane`; push the read error into `setup_errors`.

**Y9. Low — fix for X3 (`2ca95055`) → a refused publish lock or unreadable hash record now kills an adopted store another board uses.** `src/spacetime/managed_store.rs::ManagedStore::publish_if_due`, `::stop_after_abort`, `SpacetimeManagedStore::stop`. *Plausible.* Board B adopts board A's store, cannot take the lock within 300 s, aborts and kills every listener on :3000. Fix: an abort before this launch wrote anything does not stop a store it adopted (spec line under `StopTheManagedStoreWhenStartupAborts`); show progress while waiting for the lock.

**Y10. Low — an unreadable `learning_reflection_enabled` has no repair surface.** `src/mcp/handlers/tasks/mod.rs::reflection_nudge`, `src/mcp/handlers/tasks/crud.rs::handle_update_task`. *Verified by the reviewer.* No code writes the key; a hand-set `"true"` makes every PR-finalising `task_update` return a tool error after its fields were written. Fix: a setter and a hint naming it.

**Y11. Low — the test mock hides launch-time default-branch detection.** `src/process.rs::MockProcessRunner::record_and_pop` (c17a9dc0 answers any unqueued `symbolic-ref` with exit 1). *Verified by the reviewer.* Fix: opt-in `with_no_default_branch()`.

**Y12. Low — a create without a base branch for a repo absent on this host fails as an internal error.** `src/service/tasks/crud.rs::create_task_inner` (detect error → `ServiceError::Internal`, MCP -32603). *Verified by the reviewer.* Fix: `ServiceError::Validation` with a hint naming `base_branch`; a spec line for tasks whose repo lives on another host.

**Y13. Medium — `check-conformance-ids.sh` cannot see a rustfmt-wrapped real create.** `scripts/check-conformance-ids.sh` (regex `\breal\.create_\w+\(`). *Verified* by mutation: deleting `mem.align_next_task_id(task.0);` in `tests/memory_caller_conformance/data_rules.rs` after `real\n    .create_task(` passes the gate. Most task creates are written that way, so the S1 class (third appearance in 11-25) is largely unguarded: 28 task creates across the conformance files are written `real\n.create_task(`, 5 of them in `data_rules.rs`. Fix: G12's structural fix (alignment inside the shared create helpers, direct `mem.create_*` forbidden in conformance files); meanwhile `\breal\s*\.\s*create_\w+\s*\(`.

**Y14. Low-Medium — `ConfirmDone` acts on the status read when the prompt opened (sibling of I1).** `src/tui/update/lifecycle.rs::prompt_move_to_done`, `::handle_confirm_done`. *Plausible.* "Move X to Done?" opens on a windowless review task; an orchestrator's `task_resume` gives it a live window; `y` kills the fresh session and writes Done. Fix: store `(id, status, window)` at prompt time and skip any task that changed.

**Y15. Low — `StatusState::show_error` splits a message on its own blank line.** `src/tui/types/state.rs::StatusState::show_error`. *Plausible.* Fix: keep errors as a `Vec<String>`.

### 3.2 Fresh area: `src/sync/`

**F1. High — a store outage makes the orchestrator host kill every live orchestrator window on this host.** `src/sync/session.rs::SyncSession::step` → `src/sync/sdk_connector/connect.rs::disconnect` (`self.rows.clear()`); `src/runtime/orchestrator_host.rs::OrchestratorHost::tick` (no connection check; `list_orchestrators()` empty, `seen_here` not empty, so no early return); `::plan_orchestrators` (`seen_here` loop pushes `CloseGone`); `::apply` → `::close_window` → `src/dispatch/orchestrator.rs::end_orchestrator`. *Verified.* The laptop sleeps or the store restarts; the next tick reads no orchestrator or switch rows while it still remembers the windows, kills every running orchestrator session, and replaces `seen_here` with an empty map. I read `plan_orchestrators` in full and the tick loop in `OrchestratorHost::start` (a plain interval, no connection gate); the code path is verified. `app.log` holds 8 "closed the window of an orchestrator that was switched off" lines since 2026-11-25, none that I could tie to a dropped connection, so it has not been seen in the wild. `observability.allium: AnUnreadableRowDrivesNoDestructiveAction` forbids taking a missing row as gone; an outage produces exactly that. The same applies during a mid-seed read after reconnect (*Plausible*). Fix: a "seeded" generation on `SharedRows` set in `on_applied` after `seed_rows`; every host loop that acts on an absent row skips the tick (keeping `seen_here`) unless connected and seeded; a test: tick, `rows.clear()`, tick → no `CloseGone`. Package with Y4.

**F2. Medium — a subscription that fails after it was applied stops all updates without a word.** `src/sync/sdk_connector/connect.rs` (`subscribe`'s `.on_error` built with `answer_once`); `src/sync/sdk_connector/answer.rs::answer_once`. *Verified by the reviewer* against SDK 2.12. The SDK drops the subscription and calls `on_error`, whose sender `on_applied` already took; the session stays `Connected` with frozen rows and a green indicator. This is the open question in `sync.allium`. Fix: `on_error` writes the connector's `dropped` slot once the answer was sent, so the next `step` reconnects.

**F3. Medium — D1 (`ad81fe72`) is incomplete.** *Verified by the reviewer* (C_actor found the first independently). `src/sync/decode.rs::repo_path` (unknown `default_wrap_up_mode` → `None`, while `core.allium` "Storage Boundary Validation" lists WrapUpMode as never defaulted; the store meanwhile stamps the literal on new tasks; `spacetime/module/src/seed.rs::seed_repo_paths` does not validate it); `::agent` (`stop_pending_at` parsed with `.ok()`: the background wait never expires); `::orchestrator` (`tmux_window` soft-fails, so `plan_orchestrators` reads a live row as not live and starts a second session; the spec exception covers agent and request rows only); `src/sync/rows.rs::SharedRows::dispatch_request`, `::session_request`, `::feed_request`, `::latest_dispatch_request_for_task` (unreadable → `None` or the next older row; `src/mcp/handlers/tasks/wrap_up.rs::wait_for_session_request` then answers "still requested… call wrap_up again" forever; `dispatch.rs::wait_for_request` the same); `::ready_task_ids` (lists unreadable marks as Ready). Fix: `Decoded<_>` / `Result<Option<_>>` with `cannot_decode` in each, as `ready_mark` and `epic_orchestration` do; validate the column on seed.

**F4. Medium (plausible) — a create sent while the connection comes up is reported as failed although it landed.** `src/sync/sdk_connector/connect.rs::connect` (installs and clears before identity and subscribe), `src/sync/sdk_connector/callers.rs::SdkReducerCaller::connection`, `created_call!`, `src/sync/sdk_connector/outcome.rs::generated_id`. *Plausible.* An agent's `task_create` commits; the read-back scans an empty `own_tasks` cache and answers "outside this board's subscriptions"; the agent retries and makes a duplicate. Same for `create_epic`, `create_learning`, work packages and the request read-backs. Fix: refuse writes until the session marks the connection subscribed, or a distinct "applied, id unknown" outcome callers must not retry.

**F5. Low — fix for E3 (`5062a91d`) → a failed or refused registration push is still swallowed.** `src/sync/writes.rs::push_host_registration` (logs, returns `()`), `src/store_connection/mod.rs::on_store_connected`, `src/runtime/tasks.rs::step_shared_store`, `::report_registration`. *Verified by the reviewer.* No notice and no retry until the next reconnect; meanwhile hook writes for this host's tasks are refused and read as no-ops. Fix: return the outcome so `registration_pending` drives the notice and retry.

**F6. Low — a module trap during Stop reads as "task not running".** `src/sync/sdk_connector/outcome.rs::flag_or_refused` (`Err(InternalError)` → `None`), `src/store/queries/tasks.rs::try_record_stop`, `src/service/tasks/crud.rs::record_stop`. *Verified by the reviewer.* A reducer panic is not a refusal (`agent-health.allium` names refusals). Fix: map `InternalError` to an error, as `value_or_bail` does; log it.

**F7. Low — `retire_learning` compares decoded rows.** `src/sync/rows.rs::SharedRows::retire_learning`. *Plausible.* Every other view uses `raw_*` and `retire_raw`; an update that changes only a field the decode drops can delete the learning until reconnect. Fix: `raw_learnings` + `retire_raw`.

**F8. Low — the exit release is not atomic with a reconnect in flight or a second exit path.** `src/sync/sdk_connector/connect.rs::connect` (checks `released` on entry only), `src/sync/sdk_connector/mod.rs::SpacetimeSdkConnector::install`, `::release`; `src/runtime/store_target.rs::ManagedStoreGuard::drop`; `src/runtime/mod.rs::run_tui` (`leave_tui_terminal(..)?` returns before the release). *Verified by the reviewer* (shape), timing *Plausible* (found by F_sync and C_mcp). A connect installs after `release()`, a SIGHUP's second `release` returns at once, or a failed terminal teardown skips the release; the store is stopped under a live connection and the warn noise `971a0032` removed returns. Fix: re-check `released` in `install` under the lock; a shared completion for `release`; release in `ManagedStoreGuard::drop`.

### 3.3 New features in range

**U1. Dropped by D10 — any MCP caller can set a repository's default wrap-up mode for every later task.** `src/mcp/handlers/tasks/verify.rs::handle_default_wrap_up_mode_set` (`_identity` unused); `spacetime/module/src/config.rs::set_default_wrap_up_mode` (only `require_acting_for(host)`); `docs/specs/mcp-task-tools.allium: SetDefaultWrapUpModeViaMcp` (no `requires` on `caller_identity`); `plugin/skills/wrap-up/SKILL.md` Step 4. *Verified.* A review agent that reads a hostile PR body calls `default-wrap-up-mode_set {mode: "rebase"}`; from then on every new task in that repo, the operator's own included, skips the wrap-up question and rebases onto `main` without a push hook. The reducer comment says it has "the same authority" as `set_verify_command`, and `src/mcp/handlers/tasks/verify.rs::handle_verify_command_set` also ignores `_identity`; D7 (2026-11-26) trusts every local process. The risk here is not a local process but an agent steered by text it read, so this is a decision (D10), covering both tools. Fix if D10 says so: refuse both unless the caller is `CallerIdentity::Session`; a `requires` in the spec; record who set it.

**U2. Medium — `task_changes` grows without bound, and every board subscribes to all of it.** `spacetime/module/src/change_record.rs::record_task_changes` (append-only), `::delete_task_changes` (the only removal, on task delete); `spacetime/module/src/views.rs::visible_task_changes`; `orchestration.rs::task_changes_of_held`; per-turn writers in `agent_state.rs`; twin `src/sync/memory_caller/change_record.rs`. *Verified* (no prune); cost *Plausible*. Every hook-driven `sub_status` flip inserts a row; done tasks keep theirs; the view flat-maps all changes of all held tasks. No spec rule bounds it (`RequestRowsArePruned` covers other tables). Fix: a spec rule and a module prune (last N per task, or a window after done), twin and conformance; or record only the sub-status flips a wake reads.

**U3. Low — a resume with no pending entry is attributed to the operator.** `src/tui/update/agent.rs::handle_resumed` (`.unwrap_or((false, ChangeActor::Operator))`). *Verified by the reviewer.* Fix: log it and name `system:reactor`, or skip the persist.

**U4. Low — the "non-owned repo is no home" rule skips question 1 of curation.** `plugin/skills/curate-knowledge/SKILL.md` Step 3, `docs/specs/learnings.allium: SortAnEntry`, `ANonOwnedRepoIsNoHome`. *Verified by the reviewer.* An entry about a shared team repo still sorts `file_task` at question 1, every gardener run. Fix: limit question 1 to owned repos; pin it in `src/setup/plugins/tests/curate_knowledge_skill.rs`.

**U5. Low — the module accepts any client-named actor.** `spacetime/module/src/change_record.rs::validate_actor`. *Verified by the reviewer.* Designed (`tasks.allium: ActorOfAClientWrite`), but `orchestrator:<any>` needs no row and agent names are reused after delete, so old rows read as the new agent's. Fix (cheap): refuse an `orchestrator:` name with no row; record the agent row id.

**U6. Medium — "wrap up as done" does not keep a log-warning head live.** `scripts/fetch-log-warnings.sh` (card text from `b5b26d7f`, `f0880c24`, `fdf3bb04`); `docs/specs/feed-scripts.allium: FetchLogWarnings`; `docs/specs/feeds.allium: UpsertFeedTasks` (Match arm leaves status alone). *Verified by the reviewer.* The card tells the agent to wrap up as done so a later failure still makes a card, but nothing revives a done card: a real outage under the same head only bumps a count on a Done card. Fix: the feed reopens a done append-only card when `last` moves past `completed_at` (spec, code, tests), or the card text says both outcomes silence the head.

**U7. Medium — a model-only status-line write erases the usage windows.** `src/models/budget.rs::BudgetSnapshot::from_status_payload` (writes when only `model` is present), `src/cli/statusline.rs::record_snapshot`, `src/mcp/handlers/usage_limit.rs::render_usage_limit`. *Verified* (code); trigger *Plausible*. A session without `rate_limits` (API key, cloud provider, before its first reply) overwrites the 85% reading; `usage-limit_read` then says "no reading yet" and an orchestrator goes ahead with an eval batch. Fix: carry the previous windows forward when the payload has none, or two files; a test.

**U8. Low — "paused" does not require a worktree, while the spec equates it with `Task::is_detached`.** `src/mcp/handlers/tasks/mod.rs::ShownAgentState::of`, `src/models/tasks.rs::Task::is_detached`, `docs/specs/mcp-task-tools.allium: ListTasksViaMcp`. *Plausible* (reachability). Fix: require `worktree.is_some()` or reword the spec; a test.

**U9. Low — the warn-site fix of `d0628493` missed siblings, so each still files one card per value.** `src/tmux.rs` (`could not check '{name}' in session '{session}'`), `src/runtime/prefix_keys.rs::unbind_prefix_keys`, `src/startup/retire.rs::retire_board_window_with` (three sites), `src/runtime/settings.rs` (`xdg-open exited with {status} for {url}`). *Verified by the reviewer.* Fix: static text before the first colon; a check that flags `warn!`/`error!` with `{` before the first `:`.

**U10. Low — a corrupt snapshot reads as "no reading yet".** `src/models/budget.rs::BudgetSnapshot::load`, `src/mcp/handlers/usage_limit.rs::handle_usage_limit_read`. *Verified by the reviewer.* The success reply is designed (`ReadUsageLimitViaMcp`); the wording sends the agent to the wrong cause. Fix: a distinct reply naming the path and error for anything but "not found". Package with E14's `BudgetSnapshot::load` site.

### 3.4 TUI, agent tree, prompts and skills

**T1. Medium — pr-monitoring acts on any commenter's request and pushes as the operator.** `plugin/skills/pr-monitoring/SKILL.md` ("What needs an answer", "Resolving a comment"); `docs/specs/pr-monitoring-skill.allium: PrMonitoringSession` (`CommentsAreClaims`, `AsksBeforeADesignChange`). *Verified by the reviewer* (text); outcome *Plausible*. Nothing looks at who wrote a comment. Fix: act only on the operator, requested reviewers, `OWNER`/`MEMBER`/`COLLABORATOR` or named bots; send the rest to the operator; a guarantee in the spec and a word-pin test in `src/setup/plugins/tests/pr_monitoring_skill.rs`.

**T2. Low — anyone can forge the "already answered" marker.** Same skill; `ReviewComment.followed_by_marked_reply`. *Plausible.* Fix: count a marked reply only when its author is the operator's login.

**T3. Low — pr-monitoring and operator-voice disagree on praise-only comments.** `plugin/skills/operator-voice/SKILL.md` step 2 vs `pr-monitoring-skill.allium: AnswersEverythingNotMarked`. *Verified by the reviewer* (text). The comment is never marked handled and returns at every wake. Fix: a marker-only acknowledgement, or define praise-only as handled in both.

**T4. Low — the pr-monitoring spec contradicts itself on commit SHAs.** `docs/specs/pr-monitoring-skill.allium: ResolveComment` guidance vs `ReplyNamesTheFixOrTheReason` (`73d40c8e`). *Verified by the reviewer.* Fix: "the reply then says what changed".

**T5. Low — the pr-monitoring watch script can die silently and misses edited comments.** `plugin/skills/pr-monitoring/SKILL.md` ("Watching"). *Plausible.* Fix: a line after N failed polls; fold `updated_at` into the change key; drop `bc`.

**T6. Low-Medium — the decompose-review plan template names a skill that may not be installed (sibling of `8cc3ab88`).** `plugin/skills/decompose-review/references/plan-template.md` ("REQUIRED SUB-SKILL: Use superpowers:executing-plans"). *Verified by the reviewer.* Fix: drop the line; a test that no shipped skill or reference names `superpowers:`.

**T7. Low — the diff pane reads open paths as globs.** `src/agent_tree/diff_viewer.rs::file_diff`, `::open_files_fingerprint`, `::untracked_paths`. *Verified by the reviewer* (git reproduced). `app/[id]/page.tsx` pulls in `app/i/page.tsx`; a leading `:` is pathspec magic. Fix: `--literal-pathspecs`.

**T8. Low — a task's base branch is never validated and reaches `git merge-base` bare.** `src/agent_tree/changes.rs::merge_base`, `::fork_point`; `src/service/tasks/crud.rs`, `src/service/tasks/validators.rs`. *Verified by the reviewer* (git reproduced). `--octopus` makes the fork point HEAD and the whole-branch view empty, silently. Fix: refuse a base branch starting with `-` or failing `check-ref-format --branch` in the module (twin, conformance); `--end-of-options`.

**T9. Low — an orchestrator open taken at the start of a tick is lost when the tick returns early.** `src/runtime/orchestrator_host.rs::OrchestratorHost::tick` (second early return), `::OrchestratorOpener::take_for_tick` (from `db8b321c`). *Verified* (I re-read the tick: the first return reports `unopened()`, the second does not); reachability *Plausible*. Fix: report `unopened()` before every return, or merge into `taken`. Package with F1.

**T10. Low — status-bar hiding is not tied to the window name.** `src/tmux.rs::hide_if_agent_window`, `::hide_open_agent_windows` (`list-windows -a`); `src/runtime/mod.rs::setup_tmux_for_tui`. *Plausible.* A board started inside a task window keeps the empty format after the rename to `TUI`; the sweep hides the operator's own `task-3` window in another session. Fix: unset `window-status-format` after the rename; sweep only the board's session.

**T11. Low (D11: one call) — saving the epic editor makes up to three reducer calls.** `src/runtime/editor.rs` (fields, `write_group_by_repo`, `write_orchestration_change`); `docs/specs/epics.allium: EditEpic` (from `cef03179`). *Verified by the reviewer.* The spec allows it; the operator's one-change-one-call rule does not. A refused grouping write leaves the fields and the orchestrator change applied. Fix: an ADR that accepts it, or one reducer variant (twin, conformance).

**T12. Low — a failed write of the selected source is never retried.** `src/agent_tree/run.rs::drain_commit_reads`, `::publish_selected_source`. *Plausible.* The tree and the diff pane compare against different fork points. Fix: keep a published copy and re-publish while it differs.

### 3.5 Tests and gates

**Q1. Low — `Instance::call` does not retry a transport error; this run's only test failure.** `tests/common/spacetime_instance.rs::Instance::call`, used by `tests/spacetime_module.rs::call_ok`. *Verified.* `Instance::sql` and `Instance::publish` retry once on `is_transport_error`; `call` does not, so a reset on the schema fetch fails the suite (observed: `seed_tasks: status Some(1)`, `Connection reset by peer`). CLAUDE.md says live-store flakes are retried once. Fix: retry once on a transport error that happened before the call was sent (the `/schema` fetch); a reset after the send must not double-apply, so leave that one failing.

**Q2. Medium — nothing catches a commit that silently undoes recent commits (graduate Y1's class).** Process: `plugin/skills/wrap-up/SKILL.md`, `scripts/verify.sh`. *Verified* (Y1 passed verify and the suite). A wrap-up rebase lands commits on `main` without a push hook; a commit built on a stale tree restores old code and old tests together, so every gate stays green. Fix: a check in `verify.sh` (or the wrap-up rebase path) that fails when the branch deletes lines added on `main` after the branch's merge-base and the commit message names none of those commits; or at minimum, for each commit, warn on removed `rule`/`requires`/`@invariant` lines in `docs/specs/`. Self-test with `558d96f2`. A sweep of all 150 commits in range (a file whose blob after the commit equals its blob 2–10 commits back but not its parent's) found only `558d96f2` as an unexplained revert; the other hits are deliberate (`7996baf8` moves the hide into the helpers, `c63bba8f` drops the column `7a95245a` added, `29d20646` reverts one test line after `c17a9dc0`).

### 3.6 Graduated checks (audited)

Mutation results (each edit applied, the gate run alone, then `git checkout`; `git status` clean after all):

| Gate | Mutation | Result |
|---|---|---|
| `check-task-window-kills.sh` | `crate::tmux::kill_window` in `src/service/tasks/wrap_up.rs::kill_session_window` (original bug) | **caught** |
| | same through `use crate::tmux::kill_window as close_window` | not caught (G13) |
| | a `Drop` impl calling `tmux::kill_window` in `src/runtime/editor.rs` (charged to the allowed `::drop`) | not caught (G13) |
| | `run_with_timeout("tmux", &["kill-session", ..])` | not caught (G13) |
| `check-conformance-ids.sh` | delete `mem.align_next_epic_id(root);` after a one-line `real.create_epic` (original bug) | **caught** |
| | delete `mem.align_next_task_id(task.0);` after a wrapped `real\n.create_task` | not caught (Y13) |
| `check-home-lookups.sh` | `std::env::var("HOME")` in `src/runtime/settings.rs` (original bug) | **caught** |
| | the same call wrapped over three lines | not caught (G14) |
| | `env!("HOME")` | not caught (G14) |
| `check-single-write-service.sh` | a second `mark_task_seen` write in `src/service/tasks/crud.rs::mark_task_seen` | **caught** |

Each gate still catches the bug it was written for and misses its nearest variants. `check-rustdoc-links.sh` was not mutated: it is unchanged since E11 (`cargo doc .. || true`).

## 4. Hotspots and agent context

**Hotspots** (`git log --since=60.days -- src spacetime/module/src`; change count, current lines, in-range diff).

| File | Changes | Lines | Lines changed in range |
|---|---|---|---|
| src/spacetime/module.wasm.source-hash | 191 | 1 | |
| src/spacetime/module.wasm | 176 | binary | 2.60 → 2.69 MB |
| src/store/mod.rs | 109 | 1,876 | 179 |
| spacetime/module/src/rules.rs | 92 | 887 | 35 |
| src/mcp/handlers/dispatch.rs | 86 | 1,450 | 121 |
| src/runtime/mod.rs | 85 | 1,431 | 125 |
| src/sync/rules_gate.rs | 81 | 153 | 2 |
| src/tui/mod.rs | 74 | 1,044 | 31 |
| spacetime/module/src/tasks_epics.rs | 72 | 1,430 | 145 |
| src/sync/rows.rs | 66 | 2,011 | 449 |
| src/sync/memory_caller/mod.rs | 66 | 1,218 | 128 |
| src/service/tasks/crud.rs | 62 | 1,024 | 117 |
| src/mcp/handlers/tests/mod.rs | 62 | 1,984 | 57 |
| src/sync/writes.rs | 61 | 910 | 50 |
| src/sync/memory_caller/tasks_epics.rs | 61 | 995 | 120 |
| src/spacetime/bindings/mod.rs | 61 | 3,499 (generated) | 91 |
| src/mcp/handlers/tasks/mod.rs | 60 | 1,054 | 242 |
| src/runtime/tasks.rs | 59 | 1,670 | 181 |
| src/sync/sdk_connector/callers.rs | 54 | 1,693 | 86 |
| src/dispatch/prompts.rs | 54 | 1,223 | 237 |

The set of twenty is the same as on 2026-11-25; only the order moved. `src/sync/rows.rs` (+449 lines touched, the D1 unreadable-row channels) is now the largest busy file and was read in full this run (F3, F7). The busy-and-large five: `src/store/mod.rs` (orchestrator, ready and change reads; F1's absent-row read path), `src/sync/rows.rs` (F3, F7), `src/runtime/tasks.rs` (registration, F5; E14 `to_str` sites), `src/mcp/handlers/tasks/mod.rs` (agent states, reflection; U8, Y10, E8 `plan_goal`), `src/dispatch/prompts.rs` (bot logins, brainstorming removal; no finding). `RULES_VERSION` = `BOARD_RULES_VERSION` = 80; they moved together on every bump in range (76–80).

**Fallback inventory** (non-test code; each file cut at its first `#[cfg(test)]`, `tests/` directories and `*tests.rs` excluded; the method differs slightly from 2026-11-25's raw grep, so compare trends, not single cells).

| Area | unwrap_or* | .ok() | let _ = | Err(_) => | warn!/error! |
|---|---|---|---|---|---|
| spacetime/module/src | 37 | 3 | 1 | 0 | 0 |
| src/runtime | 25 | 1 | 49 | 4 | 36 |
| src/dispatch | 7 | 1 | 0 | 0 | 23 |
| src/service | 17 | 1 | 1 | 0 | 15 |
| src/sync | 34 | 2 | 6 | 2 | 6 |
| src/store | 10 | 4 | 0 | 0 | 1 |
| src/spacetime (no bindings) | 23 | 14 | 4 | 1 | 6 |
| src/startup + store_connection | 4 | 9 | 0 | 0 | 15 |
| src/mcp | 49 | 11 | 6 | 7 | 13 |
| src/tui | 67 | 5 | 3 | 2 | 2 |
| src/agent_tree | 12 | 1 | 3 | 1 | 12 |
| tmux.rs, process.rs, git.rs | 20 | 11 | 9 | 2 | 7 |
| shell (scripts/*.sh, hook scripts) | `\|\| true` 34, `2>/dev/null` 29 | | | | |

Down since 2026-11-25: module `let _ =` (5 → 1), `src/mcp` `.ok()` (15 → 11), `src/store` warns (6 → 1), `src/dispatch` `unwrap_or` (11 → 7). The shell counts use `cat | grep -c` over all scripts and hooks, wider than last run's; E11 and E12 sites are unchanged.

**Agent context** (`wc -w`; 2026-11-25 → now): `CLAUDE.md` 2,447 → 2,480; `docs/invariants.md` 1,459 → 1,467; `docs/conventions.md` 17,640 → 17,967; `docs/reference.md` 12,812 → 13,147; `docs/testing.md` 10,957 → 11,323; `docs/module-map.md` 5,196 → 5,244; `docs/architecture.md` 3,417 → 3,417; `docs/how-to.md` 2,750 → 2,750; `docs/mcp.md` 2,798 → 2,798; `docs/mcp-tool-design.md` 1,371 → 1,466. All: 60,847 → 62,059 (+2%). Growth has slowed from +28% to +2%.

Claims checked against code: `serve_dispatch_request` is called only from `src/runtime/dispatch_host.rs` and `serve_session_request` only from `src/runtime/session_host.rs`; `unwrap_used`/`expect_used` are `warn` in `Cargo.toml`; `BOARD_RULES_VERSION` equals `RULES_VERSION` (80); no task or epic write through `state.db` in `src/mcp` or `src/tui` (the direct `state.db` writes in `src/mcp/handlers/orchestrator_memory.rs` are orchestrator memory, outside the mutation-boundary rule); `clippy.toml` bans every unbounded child wait (X2). All hold. CLAUDE.md's "live-store flakes (`Connection reset by peer`) are retried once" is not true for `Instance::call` (Q1). `docs/conventions.md` still describes `tmux_window`'s soft-fail, which the spec names as an exception for agent rows; F3 shows the orchestrator decoder uses the same helper outside that exception.

Prose rules a check already enforces: unchanged from 2026-11-25; nothing to cut.

## 5. Standing items and decisions

**Standing items.**
- "A sibling path forgets the rule its fix added", seventh run: Y2 (O1 fix), Y8 (E13 fix), Y14 (I1 fix), U9 (`d0628493`), T6 (`8cc3ab88`), F5 (E3 fix).
- "Graduated checks miss cases", fourth run: G12–G15, Y13. The package for them (enzo3, #99541) landed nothing.
- New class, first run: "a commit silently undoes recent commits" (Y1). Q2 graduates it at once, because its cost is high and verify cannot see it.

**Decided 2026-12-04** (D1–D8 are 2026-11-25's).
- **D9. Six packages from 2026-11-25 closed with nothing landed** (zenon2 #99533, ilse4 #99539, fred7 #99540, enzo3 #99541, lydia2 #99542, yong2 #99543; no branch or PR left). Decision: file them again in this round's epic, merged with the new findings on the same code (Y7 with E4/Z1/E16; Y13 with G12–G16; Y14 with I4–I6).
- **D10. Repo-wide settings from agents (U1).** Decision: keep both `default-wrap-up-mode_set` and `verify-command_set` open to every local caller, as D7 trusts every local process. U1 is dropped; D7's spec line (every local process is trusted) should name these two tools.
- **D11. The epic editor's three writes (T11).** Decision: one reducer call per save, so a refused part leaves nothing applied; twin and conformance follow.

**Filed:** epic #69738 (under Dispatch #314), plans in `docs/plans/review-2026-12-04/`: Y1, Q2 → avner (#99768); F1, Y4, T9, Y5, O6 → abril (#99769); F2–F8, E10 → ayana (#99770); Y2, U2, Y3, Y6(b,c), U3, U5, O5, D7/D10 spec line → yngve (#99771); E4, Z1, E16, Y7, E14 (home) → felipe (#99772); I4–I6, X5, Y14, Y15 → tina (#99773); D2, T11 → aileen (#99774); E11, E12, G12–G16, Y13, Q1, lints → milda (#99775); U6, U7, U8, U10 → boglar (#99776); T1–T6, U4 → hasse (#99777); Y8–Y12, E8, E14 (rest) → zodwa (#99778); T7, T8, T10, T12 → durga (#99779); U9, Z4, Z5, X7, Y6(a) → asbjorn (#99780). Not filed: U1 (dropped by D10).

## 6. Areas read

- Every code commit in `c1b2aa84..315e86b2` (127), split by path among reviewers; the assignment was checked by script to cover all 127. Each was read in full except `35aa7be0`, `ff10f108` and `428c0064` (the `~` expansion commits behind E16), which S_host filtered for fallback lines and checked by reading the resulting code. Test-only hunks and snapshot files were skimmed, not read; the fix-on-fix pairs were not checked for weakened assertions.
- The six board-search and layout commits the 2026-11-25 run read only by pattern scan: `1111904d`, `c9266afe`, `f9c65336`, `cef03179`, `8fd7407b`, `db8b321c` (T9, T11).
- The plugin skills in range: `pr-monitoring`, `operator-voice`, `pull-request`, `curate-knowledge` (`0b3c5ab7`, `d5823bf2`, `d92672f9`, `0a44951c`, `1a104a4b`, `ce6123c2`, `d3e749a6`, `b18a5ae3`, `01bbbebe`, `73d40c8e`, `4cb1db32`, `43dc9e20`, `419ab0c9`) and their specs.
- **Fresh area: `src/sync/`**, in full: `mod.rs`, `connection.rs`, `connector.rs`, `identity.rs`, `rules_gate.rs`, `session.rs`, `writes.rs`, `rows.rs`, `decode.rs`, `decode_support.rs`, `encode.rs`, and `sdk_connector/{mod,connect,wiring,answer,queries,outcome,callers,tests}.rs`. Oracles: `sync.allium`, `core.allium` (Storage Boundary Validation), `observability.allium`, `agent-health.allium`; SDK 2.12 `db_connection.rs` and `subscription.rs`. Not read: `store-split.allium`.
- Mutation-tested: `scripts/check-{task-window-kills,conformance-ids,home-lookups,single-write-service}.sh`.
- Not read in depth: `src/sync/memory_caller/` beyond the compared rules, `src/agent_tree/` outside the range's diffs, `src/feed/` outside Y7's path, `tests/*` outside conformance. The next run's fresh-area pick could be `src/agent_tree/` (busy, read only through diffs) or `src/feed/`.
