# Codebase review — 2026-12-05

Task #99781 (anselm). Follows `docs/plans/2026-12-04-codebase-review.md` (task #99544).

**Range.** `315e86b2..577af68d` on `main`, 161 commits (no merges; 142 touch `src`, `spacetime/module/src`, `plugin`, `scripts` or `tests`). `315e86b2` is on `main`, so no rebase mapping was needed. **The next run starts at `577af68d`.**

Main themes: the 2026-12-04 work packages (epic #69738: thirteen packages and eight follow-ups, all landed); the orchestrator model per epic (`a68fb69c`); hiding an epic detaches its agents and pauses its orchestrator (`c44c4a6b`); R and b on a multi-selection (`6f67f6c2`); one board exit per signal (`02010ead`..`94fef1a9`); a shared live-store server per test binary (`ab15059c`); verify slots (`a9f39404`); bindings in their own crate (`2bdba9ac`); the error-handling lint rollout (`f89ce230`, `6e124c0a`..`577af68d`); the silent-revert check in CI (`aea94ecf`, `74743309`).

**How.** Eighth run of `.claude/skills/repo-health-review`. Nine read-only reviewers, the 142 code commits split by path with none left over (checked by script): (R1a) orchestrator host, sync decoding and connection (wp-02, wp-03, #99786, #99788); (R1b) module authority, change log, repo paths, editors (wp-04, wp-05, wp-07); (R2a) the Y1 restore, board writes, agent tree and tmux, cleanups (wp-01, wp-06, wp-12, wp-13); (R2b) launch, store and MCP residues, usage limit, feeds (wp-11, wp-09, #99787, #99789); (R3) gates, hooks, skills and the silent-revert check, plus the mutation tests (wp-08, wp-10, #99784, #99785, #99792); (R4a) epic model, hide, batch marks; (R4b) test fixture, board exit, verify slots, build changes; (R5) the lint rollout (#99790); (R6) the fresh area. I re-read the code behind A1, A2, P1 and the reorder path of A6, ran the gates and the revert sweep, and checked the invariants sample.

**Gates (on `577af68d`; rustc 1.99.1 via rustup, equal to the pin; `tmux`, `spacetime` and `sccache` on `PATH`).**
- `cargo test --no-fail-fast`: **green**, 8,049 passed, 0 failed, 1 ignored, no `skipping` lines.
- `cargo clippy --all-targets -- -D warnings`: **green**.
- `scripts/gates.sh --check`: **green** (exit 0).

**Silent-revert sweep** (every commit, every modified file, blob equal to one 2–10 versions back but not the parent's): 15 hits. 14 are the Y1 restore (`6fe65bdc`, `5e8e1874`, `611dc3fb`, `75c118c1` putting back `f0e87030`, `ecda4fd4`, `c9593322`, `254b59c6`), which is the intended fix. The last, `628e755b` on `host_and_settings.rs`, names the commit it undoes. No unexplained whole-file revert. A partial revert inside a refactor is not visible to the sweep: A2.

**Confidence key.** *Verified*: I re-read it in the code. *Verified by the reviewer*: a reviewer re-read it at `577af68d`, I did not. *Plausible*: the path exists, but the outcome depends on environment or timing.

## 1. Executive summary

- **The 2026-12-04 round landed almost in full: 63 of 71 items fixed**, 5 partly, 3 open, 1 dropped (U1). All 21 tasks of epic #69738 are done; the tree-based table in §2 shows every package left commits on `main`, though three carried items (O4, O6, Z5) went untouched.
- **A refused report kills a freshly launched agent (A1, High).** `28ad5def` refuses writes until the subscription applies. The dispatch host reads that local refusal as "no answer", retries once at once, and then tears down the window and worktree it just made.
- **A refactor commit removed a startup guard (A2, Medium).** `94fef1a9` ("refactor ... tmux teardown") deleted the pre-wiring exit check `d0eee6d1` had added the day before. No test pinned it, so the suite stayed green. The whole-file revert check cannot see this shape.
- **Fallbacks that drive a kill remain at the edges.** The board window keeps the name TUI when its panes cannot be listed, so the next launch kills the operator's shell window (A3); a stale pane mark in the agent tree kills an open editor (H1).
- **The lint rollout holds, with one blind spot:** many allow reasons say "the panic is the report", but no panic hook exists and the TUI owns stderr, so a panic in the board leaves no trace (P1).

## 2. Status of the 2026-12-04 findings

| # | Finding | Status | Where |
|---|---|---|---|
| Y1 | `558d96f2` reverted four commits | Fixed | 6fe65bdc, 5e8e1874, 611dc3fb, 75c118c1 (`range-diff` identical bar one signature) |
| Y2 | Orchestrator move to backlog kills an agent | Fixed | 76568dc4, 6269baa3 (`check_orchestrator_move`, twin, conformance) |
| Y3 | Twin refuses after it wrote | **Partly fixed** | 3c6d554a fixed `write_task`; `memory_caller/tasks_epics.rs::apply_delete_epic`, `::apply_batch_delete` still write before `delete_task_side_effects` can refuse (A10) |
| Y4 | Hold check and reads are separate | Fixed | 7dc422e5, fa8db92f, 00b8b021 (`SharedRows::orchestrator_tick`) |
| Y5 | Held wake resent every tick | Fixed | 609ceb36, deabe734 (5-minute resend); sibling: A4 |
| Y6 | Small residues (a, b, c) | Fixed | 1c568fc3, f8117d56, 8c21cc0b |
| Y7 | Feed stops removing cards on a stale path | Fixed | 3fe438fb; post stays additive by decision (39fbd1f1) |
| Y8 | `$TMUX_PANE` siblings | Fixed | 527b19ec, a9dc7165 |
| Y9 | Abort kills an adopted store | Fixed | 54ec61a7, 311030ce, d5c9b84e, edfee96b; race residue: A19 |
| Y10 | No repair for the reflection flag | Fixed | 817eb26d (`dispatch learning-reflection`) |
| Y11 | Mock hides default-branch detection | Fixed | 1ec80bab |
| Y12 | Create without base branch is internal | Fixed | 54ec61a7 (Validation) |
| Y13 | Conformance-ids misses wrapped creates | Fixed | 5936d435 (mutation caught) |
| Y14 | `ConfirmDone` acts on stale status | Fixed | d9394511 |
| Y15 | `show_error` splits on blank lines | Fixed | d9394511 |
| F1 | Store outage kills orchestrators | Fixed (orchestrator host) | 7dc422e5, 9b808112, fa8db92f; gap after a drop: A5 |
| F2 | Post-apply subscription error is silent | Fixed | e2e78a8c, 7cad6d3c |
| F3 | D1 incomplete in decoders | Fixed | 7574b869, c5900618 |
| F4 | Create during connect reported failed | Fixed | 28ad5def, fbad6801 (refuse until seeded); consequence: A1, A21 |
| F5 | Registration push swallowed | Fixed | e3e35b8d, 28ad5def, 53c8e85c |
| F6 | Trapped Stop reads as "not running" | Fixed | a4acdcbc |
| F7 | `retire_learning` on decoded rows | Fixed | 5ad77e45 |
| F8 | Exit release not atomic | Fixed | 63e84396, 28ad5def |
| U1 | Agents set repo-wide wrap-up mode | Moot (D10) | — |
| U2 | `task_changes` unbounded | **Partly fixed** | e49d8e1f trims on write only; old rows stay (A9) |
| U3 | Resume with no entry names the operator | Fixed | c938ac9a |
| U4 | Non-owned repo skips curation question 1 | Fixed | ae4bc20c |
| U5 | Module accepts any client actor | Fixed | 76568dc4 |
| U6 | Log-warning card text | Fixed (text, by decision) | 91622c9e, ea6cb827 |
| U7 | Model-only status-line write erases windows | Fixed | 2f642754, 68a713a8; race: A23 |
| U8 | "paused" without a worktree | Fixed | 91622c9e (new `unprovisioned` state) |
| U9 | Warn heads with values | Fixed | 3aa76f39, 291a034d, 628e755b (`check-warn-heads.sh`) |
| U10 | Corrupt snapshot reads as no reading | Fixed | 2f642754 |
| T1–T6 | pr-monitoring, plan template | Fixed | ae4bc20c, 9dd8ce2b, 34a1ce06, 5b8f2b90 (T3 by decision) |
| T7 | Diff pane reads paths as globs | Fixed | 9a77ce39 |
| T8 | Base branch unvalidated | Fixed | caccaa28, 04d86159 (rules 84, twin, conformance) |
| T9 | Open lost on early return | Fixed | 7dc422e5 |
| T10 | Status-bar hiding by name | Fixed | c8557b27, 9106e8c0 |
| T11 | Epic editor three writes (D11) | Fixed | a055dd7d, 073d20d0, f3ae2e91 (`edit_epic`) |
| T12 | Selected-source write not retried | Fixed | c182c390; startup and open-set siblings: H9 |
| Q1 | `Instance::call` no retry | Fixed | 37cc63fa; siblings: A13 |
| Q2 | Nothing catches a silent revert | Fixed (CI only, by decision) | aea94ecf, 23cf6fab, 74743309, 969addcf; gap: A12 |
| E4 | Failed origin read saves empty path | Fixed | 3fe438fb; exit-128 residue: A20 |
| E8 | MCP handlers read errors as absent | Fixed | 52995bab, 72d83bc6 |
| E10 | Decode soft-fails | Fixed | 7574b869 |
| E11 | Gates pass on a failed scan | Fixed | 26159068, 2b65e590, 5da0543f; `check-warn-heads.sh` missed: A14 |
| E12 | Hook scripts hide failures | Fixed | 72b41e5c, b20f4df6; visibility: A17 |
| E14 | Smaller host fallbacks | Fixed | 72b93307, 527b19ec, 2f642754, 5d885353, e74859da, fb770702; `normalize_repo_and_plan` moot by decision (`APlanPathFromAnotherHostIsKeptAsGiven`) |
| E16 | Stored `~` paths | **Partly fixed** | fb770702, 84263872: refused with a named error; no normalising pass for live rows (standing) |
| O4 | Inbox read timeout counts as delivered | **Open** | `runtime/orchestrator_inbox.rs::send` still returns `Ok` on a read timeout (standing) |
| O5 | Turn and identity trust | Fixed | 76568dc4 (`EveryLocalProcessIsTrusted`) |
| O6 | Ready key removes an agent's mark | **Open** | `tui/update/orchestrators.rs::handle_toggle_ready` unchanged; waits on a decision (standing) |
| I4 | Window releases write stale status | Fixed | d9394511; sibling: A6, A7 |
| I5 | `handle_pr_merged` leaks the window | Fixed | d9394511 |
| I6 | Board list duplicates or blanks cards | Fixed | d9394511; residue: A8 |
| Z1 | Verify command crosses repositories | **Partly fixed** | b7711d59, ed56004d; wrap-up default read by path spans hosts on purpose (`NewTaskTakesItsRepositoryWrapUpDefault`) |
| Z4 | Created-epic reply; `sync_dir` | Fixed | 47f3bd9e, 031881a4 |
| Z5 | Seed normalisers leave no trace | **Open** | `spacetime/module/src/seed.rs::seed_learnings` still returns no count (standing) |
| X5 | Delete-first retry message | Fixed | d9394511 |
| X7 | Small residues | Fixed | dadc28e6 |
| G12–G16 | Graduated gates miss shapes | Fixed (G15 partly: struct-update copy pinned as a known limit) | f5fbccac, 26159068, 5936d435, 8ab7c8dc, 02ff717c, 48b667e7 |
| Lints | Error-handling lint rollout | Fixed (host crate) | f89ce230, 6e124c0a, 47ce6d59, e6afdc0b, 577af68d; module crate not linted; residues P1–P5 |
| D2 | Editors save with parse errors | Fixed | 14f9b37a, 6b4a199b |

Yield: 63 of 71 fixed (the 46 live 2026-12-04 findings and the 25 carried 2026-11-25 rows). Partly: Y3, U2, E16, Z1, G15. Open: O4, O6, Z5 (all now standing items). Dropped: U1.

Regression chains: F4 fix (28ad5def) → A1, A21; `d0eee6d1` → `94fef1a9` refactor → A2; `2e14cd31` + `d0eee6d1` → A3; Y5 fix (609ceb36) → A4; F1 fix (7dc422e5) → A5, A8; I4 fix (d9394511) → A6, A7; Y3 fix (3c6d554a) → A10; Q2 fix → A12; Q1 fix (37cc63fa) → A13; E11 fix (26159068) → A14; U7 fix (2f642754) → A23; T12 fix (c182c390) → H9; lint rollout (47ce6d59) → P1.

## 3. Findings

Every module finding with a twin counterpart must be mirrored in `src/sync/memory_caller/` and covered in `tests/memory_caller_conformance/`.

### 3.1 Regressions in last round's fixes and their siblings

**A1. High — a write refused during a reconnect makes the dispatch host kill the agent it just launched.** `src/service/tasks/dispatch.rs::TaskService::serve_dispatch_request` (the `report_provisioned` retry and the `Err(e)` arm that calls `tear_down`); `src/sync/sdk_connector/callers.rs::SdkReducerCaller::connection`. *Verified.* Provisioning takes seconds. If the store reconnects in that time, `report_dispatch_provisioned` is refused locally ("not connected... nothing was queued"), during the outage or the new subscription-apply window from `28ad5def`. The single retry runs at once and is refused too; the host tears down the new window and worktree, and `report_failure` is refused as well. The code's comment says the retry is for a report that got "no answer", but a local refusal is a certain "not sent". A fallback that drives a kill. Fix: a typed `NotConnected` error from `connection`; on it, wait for the rows to be seeded and resend until the request's deadline; tear down only after a module refusal or the deadline. Check `serve_session_request`'s report paths for the same shape. A test: provision, refuse the report locally once, then accept → the agent is kept.

**A2. Medium — `94fef1a9` (a refactor) removed the pre-wiring exit check `d0eee6d1` added.** `src/runtime/mod.rs::run_tui`, `src/runtime/store_target.rs::signalled_exit`. *Verified* (diff). A SIGHUP during `TuiRuntime::bootstrap` claims the exit, finds `tmux_wired` empty and exits; meanwhile the main task runs into `wire_tmux_for_tui`, renames the window to TUI and binds keys. If `process::exit` lands mid-wiring, the window stays TUI with keys bound to a dead board; the next launch's `retire_board_window` kills it. This breaks the line `d0eee6d1` added to `startup.allium: OneExitPerBoard`. No test pinned the check, so the suite stayed green. Fix: restore the check; close the check-then-wire gap (a mutex held across wiring and the after-check, taken by `signalled_exit`); a test in `src/runtime/tests/mod.rs` where the claim is set before wiring and no tmux call is made.

**A3. Medium — when the board's panes cannot be listed, its window stays TUI, and the next launch kills it (now on every quit).** `src/runtime/mod.rs::teardown_tmux_for_tui` (the `Err(e) =>` arm, debug log only); `src/startup/retire.rs::retire_board_window`. *Verified by the reviewer.* A transient `list-panes` error at quit keeps the name; `retire_board_window` finds the window by name, finds no pinned agent, and closes the operator's shell window. `startup.allium: ASignalledBoardRunsItsExit` names the branch, and `d0eee6d1` widened it from signalled exits to every quit; a fallback that drives a kill is a defect either way. Fix (spec first): mark the board's window with a board-owned tmux option that the retire checks, instead of the name alone; at least warn on the way out. Decision D12.

**A4. Medium — fix for Y5 → a held summary ask still ends the orchestrator.** `src/runtime/orchestrator_host.rs::summary_lets_it_end` (`if !self.send_wake(o, line).await { return true; }`). *Verified by the reviewer.* `Held` is read as "cannot reach it", so a busy orchestrator of a finished epic is killed without its summary, though `agent-health.allium` says a held message may still arrive. Fix: treat `Held` as the wake path does (record `summary_ask`, keep waiting under `orchestrator_summary_wait`); update `BoardWaitsForTheSummary`.

**A5. Medium (plausible) — after a drop, the rows stay "seeded" until the next step.** `src/sync/sdk_connector/connect.rs::SubscriptionWatch::errored`, the `on_disconnect` closure in `open_connection`. *Plausible* (depends on whether SDK 2.12 fires `on_delete` for a dropped subscription). Only `step` clears the flag. If the SDK retires the rows first, an orchestrator tick in the gap reads them as gone and closes the windows: F1 by another route. Writes in the gap go to a dead socket instead of being refused. Fix: mark the rows unseeded inside `errored` and `on_disconnect`.

**A6. Medium — a reorder writes the board's stale status, sub-status and pointers.** `src/tui/update/navigation.rs::handle_reorder_item` (`PersistFields::from_task(.., Operator)`, `StatusWrite::Both`), `src/runtime/tasks.rs::TuiRuntime::exec_persist_task`. *Verified by the reviewer.* A Stop moves task-7 to review, or a merge clears its window; before the board refreshes, the operator reorders the card; the write puts back running and the cleared window. The same staleness I4 fixed for window releases. Fix: a `reordering()` builder that sends only `sort_order`/`completed_at`; a test that a reorder after a store-side review keeps review.

**A7. Low-Medium — a crash is decided on the board and in the store, and the store half is two calls.** `src/tui/update/agent.rs::handle_agent_crashed`, `spacetime/module/src/agent_state.rs::mark_agent_crashed`. *Plausible.* The store declines a crash on a row that left running, but the board still sets its copy, shows "crashed" and sends an urgent notification; `ClearSubagents` is a second reducer call. The reducer has no expected-window guard, so a late `WindowGone` after a resume clears the new window and marks a live agent crashed. Fix: `mark_agent_crashed(id, window_seen)` voids subagents and `stop_pending` in the same call, only while running and holding `window_seen`; the board notifies only when it applied. Twin and conformance.

**A8. Low — the epic refresh ignores the completeness flag, and `read_board` reads the flag apart from the rows.** `src/runtime/epics.rs::exec_refresh_epics_from_db`, `src/runtime/tasks.rs::TuiRuntime::read_board`. *Verified by the reviewer.* A reparent during a disconnect prunes `select.epics` and `parked_epics`. Fix: carry the flag on every refresh; read flag and rows under one lock, as `SharedRows::orchestrator_tick` does.

**A9. Medium — `task_changes` rows written before rules 81 are never trimmed.** `spacetime/module/src/change_record.rs::trim_task_changes` (only from `record_task_changes` and `record_ready_change`); `core.allium: TaskChangesKeepTheNewest`. *Verified by the reviewer.* A done task never changes again, so it keeps every row, and `views.rs::visible_task_changes` keeps serving them; the invariant is false on the live store. Fix: a one-off trim in `stamp_rules_version_on_connect` when the stamp is below the trim version, as the other backfills do; twin.

**A10. Medium — fix for Y3 → the twin's epic delete paths keep a half-write.** `src/sync/memory_caller/tasks_epics.rs::apply_delete_epic`, `::apply_batch_delete`, `::delete_epic_subtree`; `agent_state.rs::delete_task_side_effects` (`fail_open_dispatch_requests_of(..)?`). *Plausible.* Learnings are re-scoped and rows deleted, then a refusal returns; the module rolls back, the twin does not, so a twin test can pass where the module refuses. (This is Y3's open half, listed here because it is the package's work.) Fix: run these bodies under `dry_run()` first, or check before writing; a conformance case.

**A11. Low — undecodable waiting items, task changes and log entries are dropped from the wake snapshot without holding the tick.** `src/store/queries/orchestrators.rs::orchestrator_tick_reads` (`decoded(..)`), `src/models/unreadable.rs::ORCHESTRATOR_TICK_KINDS`. *Verified by the reviewer.* An open waiting item that does not decode lets `wake::due` send a reminder the spec says to skip. Fix: add those kinds to the held set.

**A12. Low — the silent-revert check accepts a message naming one of several undone commits.** `scripts/check-silent-revert.sh` (inner `while read` loop). *Verified* by mutation (R3). A commit that restores a file three versions back passes with "revert: undo 28ad5de" though it also undoes the two later commits. Fix: require every commit between the matched version and the parent to be named, or list them all in the failure.

**A13. Low — fix for Q1 → `call_as` and `sql_as` do not retry, and refusal tests pass on a dropped connection.** `tests/common/spacetime_instance.rs::Instance::call_as`, `::sql_as`; `tests/spacetime_module/read_enforcement.rs`, `publish.rs::claim_store_owner`. *Verified by the reviewer.* These tests assert only `!status.success()`, so a `Connection reset by peer` passes "carol is refused" for the wrong reason. Fix: assert the refusal text; share the pre-send retry.

**A14. Low — fix for E11 missed `check-warn-heads.sh`.** It checks only that `src/` exists; an `src/` with no `.rs` files passes. *Verified* by mutation. Fix: the same "nothing was scanned" guard.

**A15. Low — the shell-fallback gate misses near variants and a directory.** `scripts/check-shell-fallbacks.sh`. *Verified* by mutation. `>/dev/null 2>&1`, `|| exit 0` and `|| echo` pass; `scripts/readme-demo/run.sh` (six fallbacks, among them `tm kill-server 2>/dev/null || true`) is never scanned. Fix: match those forms; scan `scripts/**/*.sh`.

**A16. Low — the kill gate misses a function pointer and tmux abbreviations.** `scripts/check-task-window-kills.sh`. *Verified* by mutation. `let k = crate::tmux::kill_window; k(..)` and `"killw"` / `"kill-ses"` pass. Fix: match `kill_window\w*\b` without `(`, and `"kill(w|p)"`, `"kill-[a-z]+"`.

**A17. Low (plausible) — the hooks' "no task id" line goes to stderr on exit 0.** `plugin/hooks/scripts/*` (`72b41e5c`). Claude Code does not show stderr from a hook that exits 0, so the trace `AHookThatResolvesNoTaskSaysSo` promises may be unseen. Fix: append it to a log the operator reads.

**A18. Low — `git::abort` still drops its result.** `src/git.rs::abort` (`let _ = git_in(.. "--abort")`), called by `::abort_after_conflict`. *Verified by the reviewer.* A failed `rebase --abort` leaves the worktree mid-rebase while the error says "resolve and try again". The sibling `abort_merge_if_in_progress` returns its failure. Fix: return the abort error.

**A19. Low (plausible) — two racing launches can still kill a store another board publishes to.** `src/spacetime/managed_store.rs::stop_spawned_on_exit`. Launch A starts a store; B adopts it and takes the publish lock; A gets Ctrl-C or times out and stops its own child. The spec sanctions it ("a store this launch started... is stopped"), so this is a design gap. Fix: a spec decision; package with A2/A3.

**A20. Low — `git` exit 128 for an unsafe clone is read as "not a repository".** `src/git.rs::origin_github_repo`. *Plausible.* `safe.directory` refusals also exit 128; the feed drops the clone silently and a save stamps `github_path = ""`. Fix: read "not a git repository" from stderr; any other 128 is an error.

**A21. Medium — MCP reads during a reconnect answer from empty rows.** `src/mcp/handlers/tasks/mod.rs::task_detail_text` and the reads behind `task_search`. *Verified by the reviewer.* No MCP read checks `rows_complete`. During the refusal window `get_verify_command` returns `Ok(None)`, so `task_search` shows no verify line and an agent may wrap up unverified; task reads answer "not found", and an agent may create a duplicate. Fix: MCP reads return "store not connected" while the rows are not seeded.

**A22. Low — the stored-`~` schedule error repeats every tick on every board.** `src/runtime/tasks.rs::exec_fire_scheduled`. *Plausible.* Fix: report once per task per board; take the label from the due list.

**A23. Low — status-line read-merge-write races, and a corrupt snapshot is overwritten.** `src/cli/statusline.rs::record_snapshot`, `src/models/budget.rs::BudgetSnapshot::carrying_windows_from`. *Plausible* / *Verified by the reviewer.* A model-only writer can rename older windows over a newer reading; a broken snapshot is silently replaced with one without windows. Fix: keep the newer by `windows_captured_at` (re-read before rename or flock); skip the write on a read error other than NotFound.

### 3.2 Features in range

**W1. Medium — an unknown `orchestrator_model` (or task `model`) value holds every orchestrator on older hosts.** `spacetime/module/src/tasks_epics.rs::create_epic`, `::apply_epic_patch` (no check); `src/sync/decode.rs::epic`; `src/models/unreadable.rs::ORCHESTRATOR_TICK_KINDS` (includes `EPIC` and `TASK`). *Verified by the reviewer.* The module stores any string; a board that does not know an alias marks the epic unreadable, and the tick returns `Held` for every epic on that host, with only "cannot decode epic N" in the log and no rules-version gate. Fix: the module refuses aliases outside a list it holds; a change to that list bumps `RULES_VERSION`/`BOARD_RULES_VERSION`; twin, conformance; the same for task `model`.

**W2. Low-Medium — a malformed `hidden_epics` setting unhides everything and restarts paused orchestrators.** `src/models/board_filter.rs::SavedBoardFilter::parse` (`.ok().unwrap_or_default()`), used by `OrchestratorHost::tick` and `src/mcp/handlers/hidden.rs::HiddenHere::load`. *Verified by the reviewer.* A fallback that starts sessions; the allow reason cites no spec rule. Fix: `parse` returns an error; the tick holds and MCP reads report it; a test.

**W3. Low — "y" on the hide prompt clears an unrelated multi-selection.** `src/tui/update/board_filter.rs::ask_to_detach_newly_hidden_agents` → `src/tui/mod.rs::detach_confirmed`. *Verified by the reviewer.* Fix: a "spends the selection" flag in `ConfirmDetachTmux`; a test.

**W4. Low — switching on the orchestrator of a hidden epic reports "no open work".** `src/runtime/orchestrator_host.rs::report_no_open_work`. *Plausible.* Fix: a hidden-epic message via `report_unopened`.

**W5. Low — verify slots: the count is per caller, the wait unbounded, the level variable trusted.** `scripts/verify-slot.sh` (`slots=$((cores / jobs))` from the caller's `CARGO_BUILD_JOBS` or `VERIFY_SLOTS`; a `flock -n` poll every 2 s with no limit or order; the lock held by the wrapper shell), `scripts/verify.sh` (`VERIFY_SLOT_LEVEL` from the environment). *Verified by the reviewer* / *Plausible.* Agents compute 2 slots, the operator's shell 1; a hung holder blocks every verify on the host. Fix: one host-wide slot count; a maximum wait that names the holders; accept the level only with a marker the slot script sets.

**W6. Low — the shared test server: a poisoned `Once` and a server that stops between tests.** `tests/common/spacetime_instance.rs::Instance::published` (`first_upload.call_once`), `::Server::shared` (`Weak`). *Verified by the reviewer* / *Plausible.* One failed first upload fails every live test with "Once instance has previously been poisoned"; under `--test-threads=1` the server restarts per test and the cold-start test measures a warm server. Fix: `call_once_force` or a `Mutex<bool>`; keep the server for the process; give the cold-start test its own server.

**W7. Low — `check-spacetime-bindings.sh` copies `Cargo.lock` to a shared path and deletes it on exit.** *Plausible.* Two overlapping runs in one worktree can lint against fresh-resolved versions. Fix: `--locked` and a per-run temp copy.

### 3.3 Lint rollout

**P1. Medium — a panic in the board leaves no trace, while the allow reasons assume it does.** `src/unpoisoned.rs::Unpoisoned` ("the panic itself is the report"); dropped `JoinError`s in `src/runtime/session_host.rs::SessionHost`, `src/runtime/commands.rs` (`KillTmuxWindow`), `src/runtime/event_loop.rs`, `src/runtime/store_target.rs`, `src/cli/store_import.rs`, `src/agent_tree/pane.rs`; `src/spacetime/managed_store.rs::ManagedStore::stop_on_exit_after_closing`. *Verified* (no `set_hook` in `src`; stderr belongs to the TUI). A teardown task panics; its handle is dropped; the default hook prints to the alternate screen, which the next frame overdraws; nothing reaches `app.log`, and later `lock_unpoisoned` calls go on silently, including on `SharedRows`. Fix: a panic hook in `main` that writes `tracing::error!` with the location and chains to the default; a `join_logged` helper.

**P2. Low — `kill_process_group` drops every failure.** `src/process.rs::kill_process_group`, `src/feed/exec.rs::kill_process_group`. *Verified by the reviewer.* A failed or EPERM `kill` leaves a runaway group with no record; the comment "libc is not a dependency" is stale. Fix: `libc::killpg`, `ESRCH` is done, warn on other errnos.

**P3. Low — the lint is sidestepped and the allows are not policed.** `src/git.rs::abort_merge_if_in_progress`, `src/agent_tree/run.rs::spawn_commit_list_poller` (hand-written equivalents); `map_or`/`map_or_else` unbanned; 11 non-test allows without `reason =`; 53 allows still on `fn` lines, among them the child-wait allows in `process.rs` that also switch off the `Result::ok` ban for the whole function. *Verified by the reviewer.* Fix (graduate): add `Result::map_or`/`map_or_else` to `disallowed-methods`; enable `clippy::allow_attributes_without_reason` and `clippy::allow_attributes` (so allows become `#[expect]` and a stale one fails).

**P4. Low — three allow reasons claim less than the code drops.** `src/dispatch/mod.rs::pr_head_branch` (spawn failure or timeout returns `None` with no log); `src/feed/cycle.rs` via `src/store/queries/dispatch_requests.rs::own_identity` (`None` logged as "a host of another person"); `src/dispatch/worktree.rs` teardown's `git branch -D` (every failure dropped, the reason covers "may not exist"). *Verified by the reviewer* (the second *Plausible*). Fix: warn on the `Err` arm; treat an unsettled identity as held; ignore only "branch not found".

**P5. Low (docs) — the test exemption is uneven and described only in part.** `docs/conventions.md` names only `src/lib.rs`'s `cfg_attr`; integration tests allow per file; the `src/main.rs` test module has no exemption; `map_err_ignore`/`unused_result_ok` are exempt nowhere. `src/sync/memory_caller/agent_state.rs::apply_batch_patch_sub_status`'s doc says it bypasses `write_task`, but it calls it. Fix: one exemption mechanism, documented; fix the doc.

### 3.4 Fresh area: `src/agent_tree/`

**H1. Medium — a failed content mark can kill the editor and lose unsaved edits.** `src/agent_tree/diff_pane.rs::mark_content`, `::reconcile_diff_pane`, `::show_in_lower_pane`; `src/dispatch/agents.rs::discard_agent_tree_panes`. *Verified by the reviewer.* The pane is respawned as the editor, then `@dispatch_pane_content=editor` fails and is only logged; the stale `diff` mark stays. The next Space reads it as the diff; the one after runs `kill-pane` on the editor; hiding the tree does the same. A fallback that drives a kill. Fix: write the mark before `respawn-pane` and abort if it fails; on a fresh split, kill the new pane and return an error if marking fails.

**H2. Medium — the diff pane goes stale when an edit keeps the line counts.** `src/agent_tree/diff_viewer.rs::open_files_fingerprint`, `::rebuild`; spec `RefreshAgentTreeDiff` ("only re-read the diffs when the answer changes"). *Verified by the reviewer.* `timeout = 5` → `10` → `15` is `+1 -1` each time, so the pane keeps showing `10`. Fix (spec first): add each open tracked file's size and mtime to the fingerprint, as for untracked files.

**H3. Low-Medium — a file replaced by a directory, or the reverse, hides a change.** `src/agent_tree/model.rs::insert_path` (matches a child by name, not kind). *Verified by the reviewer.* `D foo` and untracked `foo/bar`: `foo/bar [Added]` never appears; breaks `AgentTreeIsGitDerived`. Fix: match name and kind with distinct widget ids; a `TreeItem::new` failure should not become an empty tree.

**H4. Low — the diff size cap applies after git's whole output is in memory.** `diff_viewer.rs::file_diff` via `git.rs::run_git`. *Plausible.* A growing untracked log of hundreds of MB is re-read every tick. Fix: check the size first, or cap the output.

**H5. Low — a selected commit falls back to the whole branch when it drops past the 50-commit list.** `src/agent_tree/state.rs::adopt_commit_list`. *Verified by the reviewer.* The spec's fallback is for a commit the branch no longer holds. Fix: check `merge-base --is-ancestor`, or keep the selection with a notice.

**H6. Low — a tree killed by tmux orphans its diff pane.** `src/agent_tree/run.rs::DiffPaneTeardown` (`Drop` only; SIGHUP does not unwind). *Verified by the reviewer.* Fix: handle SIGHUP/SIGTERM in `agent-tree` and run the teardown.

**H7. Low — a dead poller freezes its list silently.** `run.rs::drain_agent_reads`, `::drain_commit_reads`, `ResumeRequests::drain` (`Disconnected` treated as `Empty`). *Plausible.* Fix: set the section's notice on `Disconnected`.

**H8. Low — agents with an unparseable window name vanish from the list.** `run.rs::agent_list_from`, `render/agents.rs::orchestrator_row`, `render/epic.rs::EpicRow::from`. *Verified by the reviewer.* Fix: keep the row with an error marker.

**H9. Low-Medium — fix for T12 → the startup source write and the open-set write have no retry or trace.** `run.rs::run` (startup `Branch{fork_point: None}` write under `let _`), `::republish_stale_source` (allow reason "already shown and remembered" is false on the startup path), `::publish_open_set` (early return leaves `open_diffs` ahead of the file and, on teardown, skips `reconcile_diff_pane`). *Verified by the reviewer.* Breaks `NodeDiffOpenMatchesOpenSet` and `KillAgentTreeDiffPaneWithItsTree`. Fix: route the startup write through `publish_selected_source`; track `published_open` and retry it on the tick; reconcile in teardown even when the write fails.

**H10. Low (docs) — `docs/module-map.md` says open-set reads "soft-fail to nothing is open"; `open_set.rs::read_open_set` now returns an error.** *Verified by the reviewer.*

### 3.5 Graduated checks (audited)

Each mutation applied in a throwaway clone at `577af68d`, the gate run alone, then undone.

| Gate | Mutation | Result |
|---|---|---|
| `check-task-window-kills.sh` | original bug; aliased import (also in a `use {..}` group); a second `Drop` in `editor.rs`; `"kill-session"` one-line and wrapped | caught |
| | function pointer `let k = crate::tmux::kill_window`; `"killw"` | **not caught** (A16) |
| `check-conformance-ids.sh` | original; wrapped `real\n.create_task(`; commented-out align; wrong-kind align | caught |
| `check-home-lookups.sh` | original; wrapped over three lines; `env!("HOME")`; `var_os(r"HOME")` | caught |
| `check-single-write-service.sh` | second `mark_task_seen` write | caught |
| `check-shell-fallbacks.sh` | unlisted `\|\| true`, `2>/dev/null`, pasted copy of an allowed line | caught |
| | `>/dev/null 2>&1`; `\|\| exit 0` | **not caught** (A15) |
| `check-warn-heads.sh` | value in the head, one-line, multi-line, with `target:` | caught |
| | `tracing::event!(Level::WARN, ..)` | not caught (no `event!` in `src` today) |
| Empty-scan (E11) | every gate with its scanned tree emptied | caught, except **`check-warn-heads.sh`** (A14) |
| `check-silent-revert.sh` / `ci-silent-revert.sh` | restore three versions back, unrelated message, branch and push-to-main modes; `558d96f2` itself | caught |
| | same plus a one-line edit | not caught (documented limit) |
| | message names only the oldest undone commit | **not caught** (A12) |

`ci.yml` runs `ci-silent-revert.sh` on every push (with `github.event.before` on `main`) and on pull requests, with both self-tests; `tests/ci_gates.rs::the_silent_revert_check_runs_in_ci_only` pins it.

### 3.6 Process notes (no package)

- Rules versions moved 80 → 85 in range; every bump moved both constants together. Two commits added module changes before the bump (`e49d8e1f` under 81, `a055dd7d`'s `edit_epic` under 82 for two commits), and `module.wasm` lagged its source for six commits (`76568dc4`..`e49d8e1f`, rebuilt in `2ee7746c`). Tip is consistent (hash recomputed). `caccaa28`'s message says "83" for an 83→84 bump.
- `02010ead`: `enter_tui_terminal()?` returns before the exit is claimed; benign today.

## 4. Hotspots and agent context

**Hotspots** (`git log --since=60.days 577af68d -- src spacetime/module/src`; changes, current lines, in-range diff).

| File | Changes | Lines | In range |
|---|---|---|---|
| src/spacetime/module.wasm.source-hash | 201 | 1 | |
| src/spacetime/module.wasm | 186 | binary | |
| src/store/mod.rs | 122 | 1,987 | +118 −7 |
| src/runtime/mod.rs | 100 | 1,548 | +220 −103 |
| spacetime/module/src/rules.rs | 100 | 920 | +34 −1 |
| src/mcp/handlers/dispatch.rs | 88 | 1,453 | +10 −7 |
| src/sync/rules_gate.rs | 86 | 153 | +1 −1 |
| src/sync/rows.rs | 80 | 2,183 | +266 −94 |
| src/tui/mod.rs | 78 | 1,066 | +29 −7 |
| spacetime/module/src/tasks_epics.rs | 77 | 1,510 | +87 −7 |
| src/sync/memory_caller/mod.rs | 73 | 1,242 | +33 −9 |
| src/runtime/tasks.rs | 70 | 2,085 | +559 −144 |
| src/service/tasks/crud.rs | 68 | 1,046 | +36 −14 |
| src/sync/writes.rs | 66 | 907 | +27 −30 |
| src/sync/memory_caller/tasks_epics.rs | 66 | 1,013 | +34 −16 |
| src/mcp/handlers/tasks/mod.rs | 66 | 1,102 | +74 −26 |
| src/mcp/handlers/tests/mod.rs | 63 | 2,013 | +31 −2 |
| src/spacetime/bindings/mod.rs | 62 | moved | to `spacetime/bindings` (2bdba9ac) |
| src/sync/sdk_connector/callers.rs | 59 | 1,715 | +40 −18 |
| src/dispatch/agents.rs | 56 | 1,195 | +5 −3 |

Changed since 2026-12-04: `src/dispatch/agents.rs` entered; `src/dispatch/prompts.rs` left; the bindings moved to their own crate. `src/runtime/tasks.rs` took the largest diff (+559, registration retry, stored-`~` errors, board reads) and is now the second largest busy file (A6's write path, A8, A22). `src/runtime/mod.rs` (+220) holds A2 and A3. Busy-and-large five: `src/sync/rows.rs`, `src/runtime/tasks.rs`, `src/store/mod.rs`, `src/runtime/mod.rs`, `spacetime/module/src/tasks_epics.rs`, all read through their commits this run.

**Allow baseline** (new; replaces the grep inventory): non-test `src` has 181 allows — `disallowed_methods` 122 (about 66 `.ok()`, 37 `unwrap_or*`, 6 both, 13 child-wait), `let_underscore_must_use` 56, `map_err_ignore` 3. `tests`: `disallowed_methods` 32, `let_underscore_must_use` 5. At `315e86b2` `src` had 12 (child-wait only). Largest: `src/runtime` 12/10, `src/spacetime` 4/12, `src/mcp` 0/12 (+3), `src/sync` 10/2.

**Agent context** (`wc -w`; 2026-12-04 → now): `CLAUDE.md` 2,480 → 2,541; `docs/invariants.md` 1,467 → 1,497; `docs/conventions.md` 17,967 → 18,247; `docs/reference.md` 13,147 → 13,202; `docs/testing.md` 11,323 → 12,752 (+13%, the shared server, silent-revert check, verify slots); `docs/module-map.md` 5,244 → 5,311; `docs/architecture.md` 3,417; `docs/how-to.md` 2,750 → 2,756; `docs/mcp.md` 2,798; `docs/mcp-tool-design.md` 1,466 → 1,467. All: 62,059 → 63,988 (+3%).

Claims checked: `serve_dispatch_request` is called only from `src/runtime/dispatch_host.rs` and `serve_session_request` only from `src/runtime/session_host.rs`; `RULES_VERSION` = `BOARD_RULES_VERSION` = 85; `unwrap_used`/`expect_used` are `warn` in `Cargo.toml` and clippy runs with `-D warnings` in the hook and CI; no task or epic write through `state.db` in `src/mcp` or `src/tui` outside tests. All hold. Stale: `docs/conventions.md` on the test lint exemption (P5), `docs/module-map.md` on the open set (H10). Prose rules a check enforces: not re-checked this run; `docs/testing.md` grew 13% and should be sampled next run.

## 5. Standing items and decisions

**Standing items.**
- O4 (inbox read timeout counted as delivered), O6 (the ready key clears an agent's mark), Z5 (`seed_learnings` returns no count): raised on 2026-11-25 and 2026-12-04, no action. E16's residue (live `~` rows need a hand edit, no normalising pass).
- "A sibling path forgets the rule its fix added", eighth run: A4, A6, A10, A13, A14, H9.
- "Graduated checks miss cases", fifth run: A12, A15, A16. Each gate now catches its original bug and the 2026-12-04 variants (§3.5).
- New class, first run: "a refactor commit removes a guard" (A2). The whole-file revert check cannot see it; the defence is a test for every guard a spec line names, which `d0eee6d1` lacked.

**Decided 2026-12-05.**
- **D12 (A3).** The board marks its window with a board-owned tmux option; the next launch retires only a window carrying that marker, not one found by the name TUI alone. Spec change in `startup.allium`.
- **D13 (W1).** The module refuses an epic or task model name outside a list it holds; changing the list bumps `RULES_VERSION`/`BOARD_RULES_VERSION`. Twin and conformance.
- **D14 (H2).** The diff pane's refresh fingerprint adds each open file's size and change time. Spec change in `RefreshAgentTreeDiff`.
- **D15 (standing items).** O4 and Z5 are filed as one package. O6 is settled by a spec line: the operator's ready key may clear any mark, an agent's included; it closes with that line.
- Routine call, mine: A9 gets a one-off trim at the rules stamp rather than a reworded invariant.

**Filed:** epic #69739 (under Dispatch #314), plans in `docs/plans/review-2026-12-05/`: A1, A21, A5, A8, A11 → haneul (#99794); A2, A3, A19 → ajay (#99795); A9, A10, W1, Z5 → akash (#99796); H1–H10 → huseyin (#99797); A4, O4, O6 → isao (#99798); A6, A7 → akosua (#99799); P1–P5 → juliana (#99800); W2–W4 → alana (#99801); A12–A17, W5–W7 → hannu (#99802); A18, A20, A22, A23 → alberto (#99803). Not filed: none.

## 6. Areas read

- Every code commit in `315e86b2..577af68d` (142), split by path among nine reviewers; coverage checked by script. Read in full or through all non-test hunks, except: test-only hunks of several fix commits (named per reviewer), the bindings renames of `2bdba9ac`, the allow-only hunks of `47ce6d59` (reviewed through the inventory), the 13 message-only edits of `3aa76f39`, and `5e8e1874`/`75c118c1` checked by `range-diff` against the commits they restore.
- **Fresh area: `src/agent_tree/`**, all 16 non-test files in full (`changes, diff_pane, diff_viewer, epic_pane, keys, list_cursor, mod, model, open_set, pane, render/{agents,commits,epic,mod}, run, state`, 7,548 lines). Not read: its test files (7,857 lines).
- Mutation-tested: `scripts/check-{task-window-kills,conformance-ids,home-lookups,single-write-service,shell-fallbacks,warn-heads,silent-revert}.sh`, `ci-silent-revert.sh`, and the empty-scan case of every gate.
- Not read in depth: `src/feed/` beyond the commits, `src/tui/` outside the diffs, `spacetime/module/src/` files no commit touched. The next run's fresh-area pick could be `src/feed/` or `src/mcp/handlers/`.
