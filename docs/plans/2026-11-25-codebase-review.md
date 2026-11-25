# Codebase review — 2026-11-25

Task #99236 (rhea2). Follows `docs/plans/2026-11-15-codebase-review.md` (task #99001).

**Range.** `21c3c66d..c1b2aa84` on `main`, 427 commits (no merges; 273 touch code, tests, scripts or the plugin). The previous report named `d00aab72` as its end, but that commit is not on `main`: it was rebased. Its copy on `main` is `21c3c66d` (same subject, "fix(allium): weed fixes for the hook delivery guarantees"). `git log --cherry-pick --right-only d00aab72...main` gives the same 273 code commits, so no commit was skipped. This differs from the skill's "last 14 days" rule for an anchor that is not on `main`. The twin is the tighter anchor. **The next run starts at `c1b2aa84`.**

Main themes: the 2026-11-15 work packages (epic #69702, tasks #99223–#99235, all done); workspaces, roles, super-admins and sight checks removed (`cda08f15`); the orchestrator of an epic (row, session, memory, wakes over the Claude Code inbox, close with a reason, the board's orchestrator lens; auto dispatch removed in `524965c3`); review agents that approve and merge bot and release PRs (`773b106b`); the key editor and tmux prefix keys from the override file (`cdeba1ed`, `7d3e2cda`); MCP tools renamed to noun_verb (`77ec418e`, `f95f4deb`); learnings curation (`86a7b57c`, `4b368bce`); knowledge-base entries folded into docs, specs and skills; new gate scripts (home lookups, retired ids, spec style, conformance ids, task-window kills).

**Operator focus for this run: error handling.** The operator wants an unexpected case to return an error, not fall back silently. A fallback the design names (for example default agent models) is fine. Section 3.1 holds this sweep.

**How.** Sixth run of `.claude/skills/repo-health-review`. Nine read-only reviewers, with the commits split by path: (A_mod) status and regression audit of the module, store and sync findings; (A_host) the same for runtime, feeds, hooks, managed store, checks and skills; (C_module) defect hunt over the module, sync, store and spacetime commits; (C_orch) orchestrator, dispatch, plugin, setup, feeds and runtime, authority first; (C_mcp_rest) MCP, service, tmux, process, hooks and the check scripts; (C_tui) TUI, keybindings, agent tree, CLI and startup; (F_tui) the fresh area; (X_host, X_front) the error-handling sweep over host code and over module and front-end code. I re-read the code behind E1, E2, E7, R1, T1, T2 and G2's gate, ran the gates, and counted the candidate lints with clippy.

**Gates (on `c1b2aa84`; rustc 1.99.1, rustup, equal to the pin).**
- `scripts/gates.sh --check`: **green**. `check-allium`: 46 specs, no errors, 16 baselined warnings, 125 info (allium 3.6.1).
- `cargo test --no-fail-fast`: **green**, 7,603 passed, 0 failed, 1 ignored. No `skipping` lines.
- One compiler warning outside the gate: unused variable `req` in `spacetime/module-tests/tests/dispatch_requests.rs` (G5).
- Error-handling lints, counted by `cargo clippy --all-targets -- -A clippy::all -W clippy::let_underscore_must_use -W clippy::map_err_ignore -W clippy::unused_result_ok`: 127 hits in the library and 8 in the binary (non-test), 204 `let_underscore_must_use` sites in all targets, 9 `map_err_ignore`, 1 `unused_result_ok`. All three lints exist on 1.99.1.
- Coverage not re-measured.

**Confidence key.** *Verified*: I re-read it in the code. *Verified by the reviewer*: a reviewer re-read it at `c1b2aa84`, I did not. *Plausible*: the path exists, but the outcome depends on environment or timing.

## 1. Executive summary

- **The 2026-11-15 packages landed: 28 of 37 items closed** (22 fixed, 6 moot after `cda08f15`), 9 partly. P5 is closed: the machine now uses rustup.
- **Silent fallbacks are common, and some of them drive destructive actions.** An orchestrator row that fails to decode makes the host kill a live orchestrator window (E1). An orchestrator whose identity file cannot be written launches as a plain session with the operator's reach (E2). A failed tmux query makes `kill_task_window` kill the user's split shell (E7). An unreadable store pin turns the wrong-store guard off and re-pins the wrong store (E3). Several gate scripts pass when their scan fails (E11).
- **The repo's own soft-fail decoding convention conflicts with the operator's rule.** `docs/conventions.md` ("Soft-fail decoding") and `core.allium` make unknown enum values default and undecodable rows drop. Several new silent fallbacks cite it. This needs a decision (D1) before the E-packages pick a side.
- **The orchestrator's close reaches further than its spec intends.** It closes a working task, kills its window and closes its PR, which the spec says is a question for the operator (O1). A close of a task on another host reports Done and leaves the agent running (O2). The bot and release merge runbooks trust any `is_bot` author (O3).
- **The fresh area (`src/tui/update/`, `src/tui/input/`) has two confirm prompts that resolve their target late** (T1) and a regression in this week's hidden-selection fix: Esc leaves parked cards selected, and a lens switch brings them back (T2).

## 2. Status of the 2026-11-15 findings

| # | Finding | Status | Where |
|---|---|---|---|
| S1 | Conformance compares generated ids | **Partly fixed, then recurred** | 2f521fac; `orchestrators.rs` (1b449694, 2026-11-23) added unaligned creates; fb19c7e9 fixed the recurrence on 2026-11-25. The gate still misses shapes (G1) |
| V1 | `respawn_phoenix_successor` unguarded | Fixed | f856816f removed the reducer; a source-scan test guards the create reducers (residue G4) |
| V2 | Verify-command fan-out writes others' rows | Moot (design), residue | 80a0bd1e scoped it to a workspace; cda08f15 removed workspaces, and the plan's R7 makes every row of one `github_path` share one command. Residue: K1 |
| V3 | Any caller prunes usage events | Fixed, residue | f56dcde0; the cap is clamped silently (K3) |
| V4 | Hook reducers trust client clock and host | Fixed | cbbb9614, 7ac47961, fbe2adf9; the discarded `now` argument remains (K6) |
| V5 | Super-admin delete leaks a private task | Moot | cda08f15 |
| L1 | Strand refusal on detach only | Moot | 02267d9d, then cda08f15 removed sight |
| L2 | Loss-of-sight conformance | Moot | cda08f15 |
| K1 | Seed brings task-scoped learnings back | Fixed | 116505f4 (`SeedsNormaliseLikeMigrations`); residue K5 |
| K2 | Old snapshots refused half-way | Fixed (normalised) | 116505f4 |
| K3 | Operator archive listing misses records | Fixed | 116505f4 |
| K4 | Archived records keep their audience | Moot | cda08f15 |
| K5 | Soft-delete conformance covers one path | **Partly fixed** | 116505f4 covers `delete_task`, `batch_delete`, `delete_epic` |
| K6 | Stale citation of a removed rule | Fixed | 116505f4 |
| M5 | Store-layer drift | Fixed in form, residue | f56dcde0; the create reply is rebuilt on the board (K4) |
| G10 | `epic_id` guard checks names only | **Partly fixed** | f856816f counts writes per site; G4 |
| J1 | Kept feed task moved back to done | **Partly fixed** | cbbb9614; a kept card moved to backlog is still deleted (R6) |
| J2 | Stop hook exits before the Stop | Fixed, residue | cbbb9614; a jq failure now reads as zero background work (E12) |
| J3 | Predict-then-verify reads hidden as deleted | Moot | cda08f15; the guard and a stale comment remain in `confirm_removed` |
| J4 | Undecodable task drops the PreToolUse | Fixed | cbbb9614 |
| R1 | Reactor kills the split leftover | Fixed | 830534c3; gate gaps G2 |
| R2 | RetryFresh blocks the drain | Fixed | e0e4b62a |
| R3 | Delete pre-check race | **Partly fixed** | e0e4b62a deletes first for batch and epic; single delete still tears down first (R5) |
| R4 | Pinned pane home tag never cleared | Fixed | 830534c3; the clear is warn-and-continue (R7) |
| R5 | Teardown queues by raw path | Fixed | e0e4b62a; residue with a non-UTF-8 home (E14) |
| R6 | Editor applies the snapshot locally | Fixed | 862fdbed |
| R7 | Keep-awake no fallback | Fixed | 9b2f6088 (`keep-awake.allium: RequestKeepAwake`); `hold_command` is now test-only (R7) |
| R8 | `m` on a selection | Fixed | e0e4b62a |
| M1 | Health restart reports a false success | **Partly fixed, regression** | b03f5ba0; "cannot tell" counts as ours (R1) |
| M2 | Store commands without a timeout | **Partly fixed** | b03f5ba0; the lint does not cover `ProcessRunner::run` (R2) |
| M3 | Module file and hash not atomic | **Partly fixed** | b03f5ba0; the lock is optional (R3) |
| M4 | Stop signals single pids | **Partly fixed** | b03f5ba0 signals the group; no SIGKILL (R4) |
| G9 | Single-write checker one-line attribute | Fixed | 5cb0c634 |
| G11 | Looser checks | Fixed | 5cb0c634 |
| N1 | Preference-review skill vs spec | Fixed | 9b2f6088 |
| N2 | Retro frontmatter not strict YAML | Fixed | 9b2f6088 |
| P5 | Toolchain pin vs distro rustc | Fixed (decision: rustup) | 5b99315b; rustup installed |

Yield: 28 of 37 closed (22 fixed, 6 moot). 9 partly: S1, K5, G10, J1, R3, M1, M2, M3, M4. Regressions or missed siblings: S1 → G1, M1 → R1, R3 → R5, J1 → R6, R1 → G2.

## 3. Findings

Every module finding with a twin counterpart must be mirrored in `src/sync/memory_caller/` and covered in `tests/memory_caller_conformance/`. Findings marked **(D*n*)** wait on the decision items in §5; their packages must not pick a side.

### 3.1 Error handling (operator focus)

Inventory (non-test code, raw grep counts from X_host and X_front; the baseline for the next run):

| Area | unwrap_or* | .ok() | let _ = | Err(_) => | warn!/error! |
|---|---|---|---|---|---|
| spacetime/module/src | 35 | 3 | 5 | 2 | 0 |
| src/runtime | 22 | 7 | 52 (≈45 are `tx.send`) | 4 | 41 |
| src/dispatch | 11 | 2 | 0 | 0 | 24 |
| src/service | 17 | 1 | 1 | 0 | 15 |
| src/sync (incl. twin, decode) | 35 | 2 | 7 | 2 | 8 |
| src/store | 8 | 7 | 0 | 0 | 6 |
| src/spacetime (no bindings) | 24 | 14 | 5 | 2 | 7 |
| src/startup + store_connection | 5 | 10 | 0 | 0 | 16 |
| src/mcp | 49 | 15 | 3 | 9 | 14 |
| src/tui | 67 | 6 | 3 | 2 | 2 |
| src/agent_tree | 8 | 2 | 3 | 2 | 19 |
| tmux.rs, process.rs, git.rs | 20 | 11 | 10 | 2 | 9 |
| shell (scripts, hooks) | `\|\| true` 17, `2>/dev/null` 25 | | | | |

About 25 `unwrap_or_else` hits are mutex-poison recovery and most `let _ = tx.send` hits are a closed channel at shutdown; both are fine.

**E1. Medium — an undecodable orchestrator row is dropped, and the orchestrator host then kills the live window.** `src/store/queries/orchestrators.rs::list_orchestrators`, `::orchestrator_named`, `::list_epic_notes`, `::list_waiting_items`; `src/store/queries/epics.rs::epic_orchestration`, `::list_epic_orchestrations`; `src/store/queries/tasks.rs::ready_mark` (all `.map_err(|e| warn!).ok()`); consumer `src/runtime/orchestrator_host.rs::plan_orchestrators` (the `seen_here` loop pushes `OrchestratorAction::CloseGone`). *Verified.* One tick decodes the row, so its epic is in `seen_here`. The next tick cannot decode it (a malformed `started_at`, or a newer module's value). `still_here` is false, so the host closes the window of a running orchestrator. The same drop makes `orchestrator_named` answer "no orchestrator named X", which refuses every write of that orchestrator, and makes an orchestrated epic read as switched off. Tasks have an `undecodable_task_ids` channel; these tables do not. Fix: return `Result` (or a decoded-plus-undecodable pair) from these reads; skip the plan for a tick with an undecodable row and show the error on the board. **(D1)** for the read shape; the destructive `CloseGone` on a dropped row is a defect either way.

**E2. Medium — an orchestrator launches without its caller identity when the config cannot be written.** `src/dispatch/orchestrator.rs::write_mcp_config` (returns `None` with a warn), `::launch_orchestrator` (goes on with `mcp_config: None`); the same shape in `src/dispatch/caller_identity.rs::write_agent_mcp_config` for task agents. *Verified.* With no `--mcp-config`, Claude Code uses the global helper, which answers `X-Caller-Kind: session` (`src/mcp/identity.rs::CallerIdentity::from_headers`). The orchestrator then acts with a session's reach: no close-with-reason rule, no epic scope on starts, no orchestrator attribution in the log. The doc comment states the fallback; no spec rule does. `mcp-task-tools.allium: CallerIdentityDependsOnTheLaunch` accepts it for task agents and argues it is never silent there, because `task_create` requires an epic. That argument does not cover the orchestrator. Fix: `write_mcp_config` returns `Result`, and `launch_orchestrator` fails; `start_session` already records a failed launch as `end_orchestrator_session(died = true)`. Spec first: an orchestrator rule in `orchestrators.allium`.

**E3. Medium — startup and store connection: an unreadable pin turns the wrong-store guard off; host registration fails quietly.** `src/startup/store_pin.rs::pinned_store_identity` (`read_to_string(..).ok()?`), `::fetch_database_identity` (`.ok()?` on the request and the body); `src/store_connection/mod.rs::check_store_identity` (both arms), `::pin_store_after_connect`, `::on_store_connected` and `::settle_from_store` (warn and return on an identity read error; `label.unwrap_or_default()`). *Verified by the reviewer.* A pin file that exists but cannot be read (permissions, invalid UTF-8) reads as "nothing pinned". The board connects to whatever store answers, writes into it, and `pin_store_after_connect` re-pins the wrong database. `startup.allium` names "nothing pinned" and "store could not be asked", not an unreadable pin. A transient identity read failure on connect skips `push_host_registration` until the next reconnect. Fix: `Result<Option<_>>` from the pin read (`NotFound` is `None`, anything else a `StartupAbort` naming the file); a visible notice and a retry for the registration. **(D5)**

**E4. Medium — a failed `origin` read saves an empty `github_path` to the shared row.** `src/git.rs::origin_github_repo` (`.ok()?`: git failure and "no GitHub origin" both become `None`); `src/store/queries/settings.rs::github_path_of` (`.ok().flatten()`), `::save_repo_path` (`unwrap_or_default()`). *Verified by the reviewer.* A git timeout or lock while saving a repo path stamps `github_path = ""`. The row no longer joins its repository's other rows, and K1's path-equality fallback can then join it to a different repository at the same path. Fix: `Result<Option<_>>`; fail the save on a git error; keep `None` for "no such remote". Package with K1.

**E5. Medium — failed settings reads fall back to defaults.** `src/dispatch/agents.rs` (the `DispatchInputs` builder: `get_setting_string(REVIEW_COMMAND_KEY).await.ok().flatten()` into `effective_review_command`); `src/store/queries/settings.rs::get_setting_bool` (any stored value other than `"1"` reads as false); `src/mcp/handlers/tasks/mod.rs::reflection_nudge` (`unwrap_or(None).unwrap_or(true)`). *Verified by the reviewer.* A store error at launch runs the agent with `/dispatch:preference-review` instead of the configured review command, with no log. The unset case is designed (`settings.allium: default_review_command`); the failed read is not. A stored `"true"` silently reads as false. Fix: propagate the read error and refuse the launch; `get_setting_bool` refuses a value other than `"0"`/`"1"`. **(D4)**

**E6. Medium — tmux prefix keys and board window setup ignore failures.** `src/runtime/prefix_keys.rs::bind_or_default` (`let _ = tmux::bind_key(default, ..)`; returns the default as bound), `::row_key` (a non-tmux key becomes the default with a warn), `::bind_prefix_keys` and `::unbind_prefix_keys` (`let _ = tmux::unbind_key`); `src/runtime/mod.rs::setup_tmux_for_tui`, `::teardown_tmux_for_tui` (`let _ = tmux::rename_window_in_session`). *Verified by the reviewer* (three reviewers). The fallback to the row's default is designed (`keybindings.allium: TmuxPrefixKeys`, from d1ee2bfd); what is not: when the default bind also fails, the board says "the default is bound instead" and no key is bound; when the asked key is the default and tmux refuses it, no error is shown; `unbind_prefix_keys` later unbinds a key the board never bound, which can remove the user's own binding. A failed rename to `TUI` means the next launch cannot retire this board. Fix: `bind_or_default` returns bound / fell back / failed; record only keys actually bound; surface rename failures through the startup notice.

**E7. Medium — the window-kill helpers fail open.** `src/dispatch/split_panes.rs::kill_task_window` (`window_awaits_any_pane(..).unwrap_or(false)`), `::kill_task_window_if_present`, `::awaits_pane`, `::companion_panes_or_none`; `src/tmux.rs::kill_window_if_present` (a failed `has_window` returns `Ok(())` after a warn); callers `src/runtime/orchestrator_host.rs::close_window`, `src/dispatch/worktree.rs::teardown_task`. *Verified by the reviewer.* If the tmux option query fails, `kill_task_window` kills the window with the user's split shell in it, which R1 was fixed to prevent. If `has_window` fails, the orchestrator host records the session ended while it still runs, and teardown removes the worktree under a live window. Fix: return the query error; the destructive path stops on "cannot tell".

**E8. Medium — MCP handlers turn store errors into "absent" or "empty".** `src/mcp/handlers/hooks.rs::handle_pane_view` (`get_task(..).await.ok()`, from 832494ad), `::handle_pane_resume` (a store error reads "that task is not on the board"), `::undelivered_hint` (`.ok()?`); `src/mcp/handlers/learnings.rs` (`learning_record`'s similar-entry lookup: warn and `vec![]`); `src/mcp/handlers/tasks/archived.rs` (warn and `None`); `src/mcp/handlers/tasks/mod.rs::plan_goal`; `src/mcp/handlers/types.rs::task_ref`, `::epic_ref`; `src/mcp/handlers/work_packages.rs` (`get_task(..).ok()` per item); `src/mcp/handlers/keybindings.rs::next_keys` (`read_override_entries(..).unwrap_or_default()`); `src/mcp/handlers/tasks/wrap_up.rs` (`token_text.trim().parse().unwrap_or(0)`). *Verified by the reviewer.* While the store is briefly unreachable, `learning_record` reports "no similar entries" and records a duplicate; the pane shows "task not on the board" for a task that exists. Mapping `NotFound` and `UndecodableTask` to absent is right (`observability.allium: ReadByIdReportsAnUndecodableTask`); other errors are not. Fix: map those two to absent, return everything else as a tool error; `INVALID_PARAMS` for a non-numeric exit token.

**E9. Medium — module reducers succeed silently on a missing row or a refused write.** `spacetime/module/src/tasks_epics.rs::patch_task`, `::patch_task_row` and `learning.rs::patch_learning` (missing row is `Ok`; `delete_learning` and `mark_learnings_sorted` refuse); the dead `Err` arm in `src/service/tasks/crud.rs::record_peer_message_sent`; `feed.rs::keep_left_feed_task` (`patch_task_row(..).is_err() => return`, `let _ = write_task`) and `::upsert_feed_item` (`let _ = write_task`), mirrored in `src/sync/memory_caller/feed.rs`; `src/sync/memory_caller/dispatch_requests.rs::fail_open_dispatch_requests_of`; `orchestration.rs::covering_orchestration` (a missing ancestor or depth overflow is `None`, so `check_start_limit` applies no limit) and `learning.rs::surviving_ancestor` (depth overflow is 0, which archives); `dispatch_request.rs::dispatch_request_deadline` and `session_request.rs::session_request_deadline` (`Err(_) => String::new()`); `request_retention.rs::prunable_requests` (`_ => true` prunes an unknown kind); `feed.rs::managed_role_title` (`_ => "Reviews"`); `pr_status.rs` (an unknown review decision becomes `awaiting_review`). *Verified by the reviewer.* Example: a feed task whose item left is refused the patch into done; the reducer returns `Ok`, `left_feed` stays unset, and every cycle retries invisibly. The hook no-op on a gone task is designed (`agent-health.allium`); `BatchSubStatusPatchSkipsIllegalEntries` is designed. Fix: refuse a missing row in `patch_task` and `patch_learning` (hooks keep their own no-op entry); propagate `write_task`; `Err` on a broken chain and an unparseable stamp; unknown kinds and roles are refusals. **(D3)**

**E10. Medium — decode soft-fails default unknown values.** `src/sync/decode.rs::epic` (`FeedRole::parse(..).unwrap_or_else` → `None`, `EpicOrigin::parse` → `Manual`); `src/sync/decode.rs::learning` (one bad `sorted_at` drops the learning); `src/agent_tree/model.rs::parse_name_status`, `::parse_numstat` (unknown git records skipped); `src/agent_tree/open_set.rs::read_selected_source`, `::read_open_set`; `src/models/tasks.rs::deserialize_lenient_signals`. *Verified by the reviewer.* An older board reads a newer module's feed role as `None` and treats the epic as a non-feed epic; a file with a new git status letter disappears from the agent tree. This is the documented convention (`docs/conventions.md`, "Soft-fail decoding"; `sync.allium`), which conflicts with the operator's rule. **(D1)**

**E11. Medium — gate and feed scripts pass when their scan fails.** `scripts/check-rustdoc-links.sh` (`cargo doc .. || true`; a failed doc build has no "unresolved link" line, so the gate prints success); `find src .. 2>/dev/null` in `scripts/check-home-lookups.sh`, `check-no-test-sleep.sh`, `check-single-write-service.sh` (and its allow-list `sed .. 2>/dev/null`), `check-doc-headings.sh`, `check-retired-ids.sh`, `check-conformance-ids.sh`; `scripts/fetch-dependabot.sh` (`jq length 2>/dev/null || echo 0`). *Verified* (`check-rustdoc-links.sh`); the rest *verified by the reviewer*. A compile error or a missing `cargo` makes the rustdoc gate green in `gates.sh`, which guards verify and push. A `jq` failure in the dependabot feed suppresses the "past the limit" warning, so the cycle removes cards for PRs that exist. Fix: capture `cargo doc`'s exit status and fail when it is non-zero with no findings; assert the scanned directory exists and N > 0 files were read; let `jq` fail.

**E12. Low-Medium — hook scripts hide failures.** `plugin/hooks/scripts/task-status-hook` (`Stop)` arm: `COUNTS=$(jq ..) 2>/dev/null) || COUNTS=""`, then `${COUNTS:-0 0 0 0}`); `[ -z "$ID" ] && exit 0` in `task-status-hook` and `pr-gate-hook`. *Verified by the reviewer.* A payload shape jq cannot read sends a plain Stop with zero background work, which flips a task that still waits on shells to review. An agent on a branch without a leading id stops reporting with no trace. Fix: on a jq failure send a Stop marked "counts unknown" (or exit non-zero and log); one stderr line when no id resolves. **(D7)**

**E13. Medium (plausible) — the launch reads the active window when `$TMUX_PANE` is missing.** `src/startup/launch.rs::read_launch_context`, `::launch_context_inside`; `src/tmux.rs::current_window_context`. *Verified by the reviewer*; outcome *Plausible*. Inside tmux with no `self_pane_id()`, the launch falls back to an untargeted `display-message`, which CLAUDE.md forbids, and can take the board's retire path from another window. `src/runtime/mod.rs::setup_tmux_for_tui` refuses in the same case. Fix: refuse, as `setup_tmux_for_tui` does.

**E14. Low — smaller host fallbacks.** *Verified by the reviewer* unless noted. `src/git.rs::detect_default_branch` and `::detect_default_branch_async` fall back to `"main"` on any failure, used by `src/dispatch/agents.rs` when no base is given (**D4**); `src/tmux.rs::session_exists` (error is "no"); `src/runtime/split.rs::enter_split_outcome` (`Err(_) => EnterFailed::NoTmux`); `src/runtime/orchestrator_inbox.rs::newest_named` (`filter_map(ok)` ×3, a schema change reads "no session named X"); `src/runtime/budget.rs::exec_refresh_budget` (a corrupt snapshot reads as no budget); `src/git.rs::abort_after_conflict` (a failed `git status` reports "conflicted: none"); `src/spacetime/snapshot.rs::max_of`, `::canonical_rows` (*Plausible*); `src/spacetime/managed_store.rs::FileModuleHashRecord::recorded_module_hash` (unreadable reads as unrecorded and republishes); `src/models/paths.rs::expand_tilde_with_home` (no usable home leaves `~/x`); `self.home.to_str()` in `src/runtime/tasks.rs::exec_cleanup_queues` and `src/mcp/handlers/learnings.rs::handle_record_learning` (a non-UTF-8 home disables expansion); `src/service/tasks/crud.rs::normalize_repo_and_plan` (`canonicalize(..).unwrap_or_else` stores a missing plan path). Fix: return the error in each; the designed ones (`tmux.rs::has_window_or_assume_present`, `agent-health.allium: OnlyADefiniteAbsenceIsGone`) stay.

**E15. Low — TUI silent drops.** *Verified by the reviewer* unless noted. `src/tui/update/system.rs::finish_task_creation` and the epic arm of `::handle_input_submit` (`task_draft.take().unwrap_or_default()` inserts a blank task or epic, *Plausible*); `src/tui/input/normal.rs::run_normal` (a row with no handler logs and does nothing); `src/tui/update/orchestrators.rs::handle_open_orchestrator` and `src/tui/columns.rs::compute_orchestrator_cards` (`local_host_id.unwrap_or_default()`); `src/tui/input/key_editor.rs::run_key_editor` (save does nothing with no override file) and `::handle_key_editor_saved` (a failure is dropped when the editor closed); `src/tui/update/system.rs::handle_error` (one popup slot, a second error replaces the first); `src/tui/update/board_filter.rs::handle_close_board_filter`, `::sorted_ids_json` (`unwrap_or_else(|_| "[]")` would wipe the saved filter); `src/agent_tree/state.rs::adopt_commit_list` (a commit that left the branch falls back to unstaged work silently), `::adopt_agent_list` (a resume wait ends silently when the row goes). Fix: an error status or notice in each.

**Graduate to a check (this class is new, but it is large).** The three lints are available on 1.99.1. Proposed:
1. `clippy::map_err_ignore` and `clippy::unused_result_ok` as `warn` in `Cargo.toml` (10 hits; cheap).
2. `clippy::let_underscore_must_use` (204 sites in all targets, about 135 non-test), after a `notify(tx, msg)` helper absorbs the `tx.send` sites; each remaining site takes `#[allow(.., reason = "<spec rule>")]`, which doubles as the registry of designed fallbacks.
3. `clippy.toml` `disallowed-methods` for `Result::ok`, `Result::unwrap_or`, `Result::unwrap_or_default`, `Result::unwrap_or_else` outside an allow with a reason (about 70–100 sites by grep).
4. A `scripts/check-shell-fallbacks.sh` that rejects `|| true` and `2>/dev/null` outside an allow-list file, like `home-lookups.allow` (about 40 sites).

### 3.2 Orchestrator authority and lifecycle

**O1. Medium — the orchestrator closes a working task, kills its window and closes its PR.** `spacetime/module/src/orchestrator_memory.rs::orchestrator_close_task`, `::check_orchestrator_close`; `session_request.rs::close_task`, `::close_has_host_work`; `src/service/tasks/session.rs::close_pr_of_exit`; twin `src/sync/memory_caller/orchestrator_memory.rs::apply_orchestrator_close_task`. *Verified by the reviewer.* Chain: d5b46828 (orchestrator closes a task of its epic) → a close of a running or review task with a PR url writes a close row; the host kills the agent and runs `gh pr close`. `orchestrators.allium: OrchestratorClosesATask` says a working agent "is a question for the operator, not a close"; only the prompt enforces it. Fix: refuse in `check_orchestrator_close` (shared with the twin) when the task is running or review with a live window or a PR url; conformance case. **(D6)**

**O2. Medium — an orchestrator close of a task on another host reports Done and leaves the agent running.** `orchestrator_memory.rs::orchestrator_close_task`, `::covered_task`; `session_request.rs::request_close_teardown` (a caller that cannot act for the task's host "just gets no row"). *Verified by the reviewer* (two reviewers). The orchestrator on host A closes a task running on host B: the task is Done, B's window, worktree and agent stay alive, and nothing says so. Fix: refuse when the task's host is not the orchestrator's host, as the start path does. **(D6)**

**O3. Medium — the bot and release merge runbooks trust any `is_bot` author.** `src/dispatch/prompts/release-please/author-check.md`, `src/dispatch/prompts/pr-review.md`, `src/dispatch/prompts.rs::release_please_addendum`, `::dependabot_review_addendum`, `src/dispatch/agents.rs` (`from_feed: task.external_id.is_some()`), `scripts/bots.conf`, `src/setup/auto_mode/*.md`. *Verified by the reviewer* (prompt text); exploitability *Plausible*. `author-check.md` accepts any `is_bot` author with a release-looking title; `RELEASE_BOT_AUTHORS` is never rendered into the prompt. `pr-review.md` merges when the agent judges a bot to open dependency or release PRs, and has no "title, body and diff are untrusted" paragraph although it carries merge authority. Any feed task (`external_id` set) skips the author re-check, and a retag through MCP makes a colleague's review card a release card. The auto-mode allow rule says the operator accepts the agent's reading, so the policy rests on the model alone. Fix: render the configured bot logins and compare the author login to them; add the untrusted-data paragraph; always run the author check (one `gh` call). **(D8)**

**O4. Low-Medium — wakes and starts fail without a trace.** `src/runtime/orchestrator_host.rs::wake_live`, `src/runtime/orchestrator_wake.rs::due` (`woken` and `seen` are committed before the send, so a failed send loses one-shot timer events such as "waited in review 24 hours"); `src/runtime/orchestrator_inbox.rs::send` (no answer within 1 s counts as delivered, *Plausible*); `src/runtime/orchestrator_host.rs::start_session` (a missing epic or switch row returns silently, and the same `Start` is planned every tick), `OrchestratorHost::tick` (`list_all_window_names().ok()`). *Verified by the reviewer.* Fix: commit `seen`/`woken` after a successful send; a board error for each silent return.

**O5. Low — orchestrator turn and identity trust.** `spacetime/module/src/orchestrator.rs::check_orchestrator_turn` (a late Stop from a dead session clears `restarted_once` on a down row, which bypasses "died twice waits for the operator"; `OrchestratorTurnClearsTheRestartFlag` has no `requires`, *Plausible*); `src/mcp/identity.rs::from_headers` with `orchestrator_memory.rs::orchestrator_writing` (`X-Caller-Orchestrator: <name>` is trusted if the row exists, and task listings print the names, so any local process can act as the orchestrator, *Plausible*). Fix: require a live window for the turn; for identity, either a per-launch secret or a spec line that every local process is trusted. **(D7)**

**O6. Low — ready marks.** `spacetime/module/src/orchestration.rs::check_mark_task_ready` (`marked_by = "agent"` accepts any `agent_name`); `src/tui/update/orchestrators.rs::handle_toggle_ready` (R clears a mark an agent set, *Plausible* against `ReadyShowsOnTheCard`). *Verified by the reviewer.* Fix: require the agent to exist; R toggles only the operator's mark, if the spec agrees.

### 3.3 TUI (fresh area and in-range commits)

**T1. Medium — two confirm prompts resolve their target when `y` is pressed.** `src/tui/input/confirm.rs::handle_key_confirm_delete_epic` (calls `selected_epic_id()` at confirm), `src/tui/update/epics.rs::handle_confirm_delete_epic` (`InputMode::ConfirmDeleteEpic` carries no id); `src/tui/input/board_filter.rs::handle_key_confirm_delete_repo_path`, `src/tui/update/board_filter.rs::handle_start_delete_repo_path` (index at confirm, no path in the prompt). *Verified* (epic); repo path *verified by the reviewer*. A push moves or deletes done epic A while "Delete epic A?" is open; the cursor clamps onto done epic B; `y` deletes B with its tasks and worktrees. `ConfirmDeleteTask(id)` captures its id for this reason. Fix: `ConfirmDeleteEpic(EpicId)` and re-check `epic_subtree_all_done` at confirm; capture the path and name it in the prompt.

**T2. Medium — Esc leaves parked cards selected, and a lens switch brings them back.** `src/tui/types/state.rs::SelectionState::clear` (clears `tasks` and `epics` only), `src/tui/dispatcher.rs::dispatch` (`Message::ClearSelection`), `src/tui/update/selection.rs::park_hidden_selection` (drains `parked_*` back); the two `select.tasks.clear()` calls after a batch move and after confirm-Done. *Verified.* Chain: fix for "hidden selected cards are acted on" (a3167557, 4fde3ff7, c1b2aa84) → the cleared selection returns. In flat_active, select A and B; A's session ends and A is parked; Esc; cycle to Flat; A is selected again and the next batch key acts on it. Fix: `clear` empties the parked sets; one `clear_all` for every site; a test per site.

**T3. Medium — a picker with no readable selection becomes "root epic" or "detach".** `src/tui/update/epic_input.rs::reparent_confirm`, `src/tui/update/move_task.rs::handle_move_to_epic_confirm` (`_ => None`, the same value as `REPARENT_NO_PARENT_SENTINEL`); the label fallbacks `unwrap_or_else(|| "the epic")` and `unwrap_or_default()` titles. *Verified by the reviewer* (three reviewers). An empty or malformed picker selection asks "Make X a root epic?" and `y` detaches it. Fix: only the sentinel means none; anything else is an error status and no confirm mode.

**T4. Medium — optimistic window releases write the board's stale status over the store's.** `src/tui/update/agent.rs::handle_window_gone`, `::handle_agent_crashed`, `::handle_resumed`; `src/tui/update/epics.rs::release_subtask_windows`; `src/tui/commands/task.rs::PersistFields::from_task` (`StatusWrite::Both`); `src/runtime/tasks.rs::exec_persist_task`. *Verified by the reviewer*; the race window is narrow. The module's HookStop moves a task to review and the window exits; `WindowGone` arrives before the refresh; `handle_agent_crashed` persists `running/crashed` over the store's review. A merged PR's Done can be reverted the same way. `StatusWrite` exists for this and is used only on detach. Fix: window releases write `StatusWrite::Neither`; the crash writes `SubStatusOnly`.

**T5. Low-Medium — `handle_pr_merged` leaks the window when the board's copy is stale.** `src/tui/update/pr.rs::handle_pr_merged`. *Verified by the reviewer.* The module cleared `tmux_window` on merge; if the board's task is missing or not review/done, the handler returns before `KillTmuxWindow`, and nothing else knows the window. Fix: kill whenever a window was passed; gate only the status and notice on the board state.

**T6. Low-Medium (plausible) — the board's list can duplicate, resurrect or blank cards.** `src/tui/update/lifecycle.rs::handle_task_created`, `src/tui/update/epics.rs::handle_epic_created` (append without a duplicate check), `src/tui/update/agent.rs::handle_task_updated` (a late update re-adds a locally deleted card); `::handle_refresh_tasks`, `::tick_dispatching`, `src/tui/update/epics.rs::handle_refresh_epics` with `src/runtime/tasks.rs::read_board` (an empty snapshot right after a reconnect blanks the board and prunes the selection and the dispatching marks). Fix: upsert on Created; ignore ids deleted locally; reads say "not synced" apart from empty.

**T7. Low — key override file and an unchecked index.** `src/keybindings/overrides/set.rs::set_key_overrides` is a read-modify-write without a lock, called by `src/mcp/handlers/keybindings.rs::handle_keybinding_set` and the key editor; two writers lose one update silently (*verified by the reviewer*). `src/tui/update/navigation.rs::handle_reorder_item` indexes `items[row]` without a bounds check (*Plausible* panic after a shrink). Fix: an `flock` like `host_file::with_write_lock`; `items.get(row)`.

### 3.4 Module, store and conformance

**K1. Medium — `set_verify_command` and `save_repo_path` cross repositories at one local path.** `spacetime/module/src/config.rs::set_verify_command`, `::rows_of_the_repository_of`, `::is_sibling`, `::repository_verify_command`, `::rows_without_the_repository_command`; twin `src/sync/memory_caller/config.rs`. *Verified by the reviewer.* After cda08f15 the fan-out has no trust line by design. But when either row's `github_path` is empty (E4, or an old save), `is_sibling` falls back to path equality: `~/Code/api` on the laptop (repo A) and the desktop (repo B) share one command, and the groups then widen over each sibling's repository. The doc comment promises the opposite. Fix: a row with an empty `github_path` is its own repository; module and twin tests; `core.allium: SavedRepoPath` says so.

**K2. Low — `rescope_epic_learnings` accepts any target and has no production caller.** `spacetime/module/src/learning.rs::rescope_epic_learnings`, `src/store/queries/learnings.rs::rescope_epic_learnings`, twin `apply_rescope_epic_learnings`. *Verified by the reviewer.* cda08f15 removed the `visible_epic(to)` check; the reducer rewrites `scope_ref` to any integer. Epic deletes rescope in-transaction now, so only tests call it. Fix: delete reducer, trait method and twin (`no-test-only-code`).

**K3. Low — the usage cap argument is clamped silently.** `spacetime/module/src/config.rs::record_usage_event` (`cap.max(USAGE_EVENT_CAP)`), twin, `src/store/queries/usage.rs::record_usage_event_with_cap`. *Verified by the reviewer.* Fix: drop the argument at the next bindings change, or refuse a cap other than the constant.

**K4. Low — the created-epic reply is rebuilt on the board; `sync_dir` fails after the rename landed.** `src/store/queries/epics.rs::create_epic_configured` (re-derives `settle_new_epic`'s `feed_command_set_by`); `src/atomic_write.rs::sync_dir`, `::write_with`, `::create_new_bytes` (returns `Err` after `persist_noclobber` succeeded; a retry then sees `Ok(false)`). *Verified by the reviewer.* Fix: read the row back or return the id only; report "written but not durable".

**K5. Low — seed normalisers leave no trace.** `spacetime/module/src/learning.rs::retired_task_scoped_learning` (`scope_ref = ""`, which "covers every repo" if ever approved), `seed.rs::seed_learnings`, `tasks_epics.rs::with_fit_sub_status`. The normalising is designed (`spacetime-seed.allium: SeedsNormaliseLikeMigrations`). *Verified by the reviewer.* Fix: keep the original `scope_ref` text; return the count changed.

**K6. Low — hook reducer residues.** `spacetime/module/src/agent_state.rs::expire_background_wait` keeps a discarded `now` (`let _ = now;`); `::try_record_stop` checks status before the host. *Verified by the reviewer.* Fix: remove `now` at the next bindings change.

### 3.5 Regressions in last round's fixes

**R1. Medium — fix for M1 (b03f5ba0) → "cannot tell" counts as "ours".** `src/spacetime/managed_store.rs::SpacetimeStartSpawner::listener_is_ours` (`listener_has_arg(..) != Some(false)`), `::listener_has_arg`, `SpacetimeManagedStore::start_managed_store`. *Verified.* With `ss` missing, failing or timing out, any answering port is accepted: the M1 case of the old broken store answering returns. Even with `ss`, an old store on the same `--data-dir` passes. Fix: "cannot verify" is a start failure; compare the listener pid with the spawned child's.

**R2. Medium-Low — fix for M2 → the lint does not cover the original path.** `clippy.toml` bans `std::process::Command::output`/`status`; the original sites go through `src/process.rs::ProcessRunner::run`, whose real body is allowed. `src/runtime/settings.rs` still runs `notify-send` and `xdg-open` unbounded; `Child::wait`, `wait_with_output` and the tokio equivalents (`src/feed/exec.rs::kill_process_group`) are not listed. *Verified by the reviewer.* Fix: make `ProcessRunner::run` private to `process.rs` (callers use `run_with_timeout`), or ban it outside the wrappers; list the waits.

**R3. Medium-Low — fix for M3 → the publish lock is optional and taken after the decision.** `SpacetimeManagedStore::lock_publish`, `PublishLock::acquire` (`.ok()?`), the bring-up call (`let _publish_lock = ..`). *Verified by the reviewer.* A held or unopenable lock logs "going on without it" and publishes unserialised; `module_action` and the recorded hash are read before the lock. Fix: `Result`, distinct errors; re-read the record under the lock.

**R4. Low-Medium — fix for M4 → no SIGKILL at the deadline.** `SpacetimeManagedStore::stop`, `stop_spawned_store`. *Verified by the reviewer.* Fix: `kill -KILL -- -pgid` after the deadline, then one more wait.

**R5. Medium-Low — fix for R3 (e0e4b62a) → delete-first gives a wrong retry message; single delete still tears down first.** `src/runtime/tasks.rs::exec_batch_delete`, `src/runtime/epics.rs::exec_delete_epic`, `::exec_cleanup_queues`, `::cleanup_outcome`, `src/tui/update/lifecycle.rs::handle_cleanup_failed`; `src/runtime/tasks.rs::exec_delete_task`. *Verified by the reviewer.* After a delete succeeds and the teardown fails, the board says "Delete the task again to retry" for a row that is gone; a failed window kill counts as success. Fix: a message naming the leftover path; surface the failed kill; delete-first for single delete too, or a spec line that accepts the race.

**R6. Low-Medium — fix for J1 → a kept card moved to backlog is deleted next cycle.** `spacetime/module/src/feed.rs::left_feed_is_deleted`, `::delete_stale_feed_tasks_in_epic`, twin `src/sync/memory_caller/feed.rs`. *Verified by the reviewer.* Fix: require `!task.left_feed`; `feeds.allium`; conformance case.

**R7. Low — small residues.** `src/dispatch/split_panes.rs::respawn_pinned_pane`, `::clear_home_tag` (warn and continue; a later launch can abort as `BoardWindowSurvived`); `src/keep_awake.rs::hold_command` and `src/embeddings.rs::EmbeddingService::new_noop` have only test callers (`no-test-only-code`); `src/store/queries/mod.rs::confirm_removed` still says "unfollowed". *Verified by the reviewer.*

### 3.6 Graduated checks (audited)

Mutation results come from the reviewers: A_mod reasoned without running; C_mcp_rest ran probes against scratch copies of three scripts.

**G1. Medium — fix for S1 → the class recurred, and `check-conformance-ids.sh` still misses common shapes.** `scripts/check-conformance-ids.sh`, `scripts/test-check-conformance-ids.sh`; `tests/memory_caller_conformance/orchestrators.rs` (added 2026-11-23 with six unaligned creates, which the gate passed), fixed by fb19c7e9 on 2026-11-25. Still missed (probe-run): ids bound to variables and compared (`let m = mem.create_task(..); assert_eq!(r, m)`), `assert!(a == b)`, a receiver named other than `real`, two creates with one align, a kind-blind align, a `;` inside the assertion. Fix: put the alignment in the shared create helpers and forbid direct `mem.create_*` in conformance files outside them. This is the class's third appearance.

**G2. Medium — `check-task-window-kills.sh` misses `kill_window_at`, raw `kill-window` and `kill_pane`.** `scripts/check-task-window-kills.sh` (regex `kill_window(_if_present)?\(`; whole-file allow-list of `src/tmux.rs`, `src/dispatch/split_panes.rs`, `src/dispatch/orchestrator.rs`, `src/runtime/editor.rs`), `src/tmux.rs::kill_window_at`. *Verified by the reviewer* (probe-run). Its comment says an orchestrator window is never split; 0233e073 adds a side pane (dispatch's own, so plain kill is still right). `docs/testing.md` does not list the gate. Fix: match `kill_window\w*\(` and `"kill-window"`; allow by function; self-test cases; fix the comment and the doc.

**G3. Medium — `check-home-lookups.sh` has three false negatives.** `scripts/check-home-lookups.sh`, `scripts/test-check-home-lookups.sh`. Probe-run: a rustfmt-wrapped `std::env::var(\n "HOME")`; `env!("HOME")`, `var(HOME_VAR)`, `vars()`; `dirs::data_dir()`/`config_dir()`/`cache_dir()`. `$XDG_DATA_HOME` in `src/lib.rs::default_data_dir` is not charged. *Verified by the reviewer.* Fix: collapse whitespace first; add the patterns; self-test cases.

**G4. Low — name-based guards.** `tests/memory_caller_conformance/move_paths.rs::is_task_binding` (accepts only `task`, `row`, `t`, `*_task`; misses `*existing = other`, `Task { .., ..other }`, a moved write that keeps the count) — G10 residue; `spacetime/module/src/tests/task_authority.rs::inserts_a_client_built_task` (recognises only a `: Task` parameter and checks the strings appear, not their order) — V1 residue. *Verified by the reviewer.* Fix: match by type; require the checks before the first write.

**G5. Low — scope and noise.** `scripts/check-retired-ids.sh` skips `docs/adr/` and `docs/guide/`, and `|| true` swallows grep's exit 2; `scripts/check-spec-style.sh` keys its baseline on text, so a pasted copy of a baselined line passes; unused variable `req` in `spacetime/module-tests/tests/dispatch_requests.rs`. *Verified by the reviewer* (the warning *Verified*).

## 4. Hotspots and agent context

**Hotspots** (`git log --since=60.days -- src spacetime/module/src`; change count, current lines).

| File | Changes | Lines |
|---|---|---|
| src/spacetime/module.wasm.source-hash | 185 | 1 |
| src/spacetime/module.wasm | 170 | binary |
| src/store/mod.rs | 102 | 1,789 |
| spacetime/module/src/rules.rs | 87 | 854 |
| src/runtime/mod.rs | 78 | 1,374 |
| src/sync/rules_gate.rs | 76 | 153 |
| src/mcp/handlers/dispatch.rs | 74 | 1,345 |
| src/tui/mod.rs | 73 | 1,029 |
| spacetime/module/src/tasks_epics.rs | 70 | 1,391 |
| src/sync/rows.rs | 67 | 1,702 |
| src/sync/writes.rs | 63 | 898 |
| src/sync/memory_caller/mod.rs | 63 | 1,186 |
| src/service/tasks/crud.rs | 63 | 979 |
| src/spacetime/bindings/mod.rs | 62 | 3,448 (generated) |
| src/mcp/handlers/tests/mod.rs | 61 | 1,951 |
| src/sync/memory_caller/tasks_epics.rs | 58 | 935 |
| src/runtime/tasks.rs | 55 | 1,547 |
| src/dispatch/prompts.rs | 53 | 1,224 |
| src/sync/sdk_connector/callers.rs | 51 | 1,675 |
| src/mcp/handlers/tasks/mod.rs | 51 | 890 |

Changes since 2026-11-15: entered — `src/mcp/handlers/dispatch.rs` (+525/−263 in range: the noun_verb renames and the redirect table), `src/dispatch/prompts.rs` (review auto mode, naming rule, orchestrator prompts; O3), `src/sync/sdk_connector/callers.rs`, `src/mcp/handlers/tasks/mod.rs` (E5, E8); left — `spacetime/module/src/lib.rs`, `src/sync/decode.rs`, `src/runtime/tests/misc.rs` (still busy, below the cut). In-range diffs of the busy-and-large five: `src/store/mod.rs` (+276/−156: orchestrator and ready reads; E1), `spacetime/module/src/rules.rs` (+141/−19: gate constants, workspace removal), `src/runtime/mod.rs` (+134/−69: home lookups at startup, tmux setup; E6), `src/mcp/handlers/dispatch.rs` (renames; clean), `src/tui/mod.rs` (+97/−42: orchestrator lens, key editor; clean). `RULES_VERSION` and `BOARD_RULES_VERSION` are both 75 and moved together on every bump in range.

**Agent context** (`wc -w`; 2026-11-15 → now): `CLAUDE.md` 2,307 → 2,447; `docs/invariants.md` 1,477 → 1,459; `docs/conventions.md` 13,159 → 17,640 (+34%); `docs/reference.md` 10,417 → 12,812 (+23%); `docs/testing.md` 6,599 → 10,957 (+66%); `docs/module-map.md` 5,011 → 5,196; `docs/architecture.md` 3,035 → 3,417; `docs/how-to.md` 1,780 → 2,750 (+54%); `docs/mcp.md` 2,857 → 2,798; `docs/mcp-tool-design.md` 875 → 1,371. All `CLAUDE.md` + `docs/*.md`: 47,517 → 60,847 (+28%). Growth comes from folding knowledge-base entries into the docs (8ca48b09, a38cb2a0, 35a73c6a, 822990dc and others), which the knowledge-store redesign intends. `CLAUDE.md` grew 6%; `invariants.md` is flat. The on-demand pages grew most; `testing.md` at ~11k words is now the second-largest page an agent is pointed to.

Claims checked against code: `serve_dispatch_request` is called only from `src/runtime/dispatch_host.rs` and `serve_session_request` only from `src/runtime/session_host.rs`; `unwrap_used`/`expect_used` are `warn` in `Cargo.toml`; no `state.db` write in `src/mcp` or `src/tui` outside tests; `BOARD_RULES_VERSION` equals `RULES_VERSION` (75). All hold. `docs/conventions.md` ("Soft-fail decoding") is a true description of the code, but conflicts with the operator's rule (D1). `docs/testing.md`'s pre-push list misses `check-task-window-kills.sh` (G2).

## 5. Standing items and decisions

**Standing items.** P5 is closed. Two classes carry on:
- "A sibling path forgets the rule its fix added", sixth run: R1 (M1 fix), R2 (M2 lint), R5 (R3 fix), R6 (J1 fix), T2 (hidden-selection fix). The structural checks proposed on 2026-11-15 landed for task insertion and window kills; the new gaps are in those checks (G2, G4).
- "Graduated checks miss cases", third run: G1–G4. Each fix should add a self-test case per miss it closes, and each gate should run probes like the ones C_mcp_rest ran.

**Decision items** (spec first; plans must not pick a side). My recommendation follows each.
- **D1. Soft-fail decoding.** `docs/conventions.md` and `sync.allium` make unknown values default and bad rows drop with a warn. Recommend: an unknown enum value makes the row undecodable instead of defaulting; every read that drops rows also reports them (a board banner with the count, an MCP error), as tasks do; a dropped row never drives a destructive action. Affects E1, E10.
- **D2. EditTask applies an edit with parse errors** (`tasks.allium: EditTask`; `src/editor.rs::apply_task_editor_fields`, `src/runtime/editor.rs::finalize_task_edit`). `TAG: bgu`, `MODEL: opuss` or `PHOENIX: ture` saves and clears the field, with an "accepted with parse errors" notice. Recommend: refuse the save and keep the text for a re-open.
- **D3. `patch_task`/`patch_learning` on a missing row.** Recommend: refuse; the hook reducers keep their designed no-op through their own entry point. Affects E9.
- **D4. Failed reads at launch** (review command, default branch). Recommend: refuse the launch with the error. Affects E5, E14.
- **D5. Unreadable store pin.** Recommend: abort the launch, except `NotFound`. Affects E3.
- **D6. Orchestrator close of a working task or a task on another host.** Recommend: refuse both and point to a waiting item. Affects O1, O2.
- **D7. Local trust.** Hook payloads jq cannot read, and the self-asserted orchestrator header. Recommend: a Stop marked "counts unknown"; for identity, a spec line that every local process is trusted, unless the operator wants a per-launch secret. Affects E12, O5.
- **D8. Bot and release auto-merge.** Recommend: compare the author login with the configured bot list, always re-check the author, and add the untrusted-data paragraph. Affects O3.

## 6. Areas read

- Every code hunk in `21c3c66d..c1b2aa84`, split by path among six reviewers (module and store; orchestrator, dispatch, plugin, setup, feeds, runtime; MCP, service and the rest; TUI and startup). Reviewers named the commits they read only at stat level: af4a2908, b9d823c1, f5d69dea, 965fd5e6, 0233e073 (orchestrator plumbing, read in part), the search-flattening commits 1111904d, c9266afe, f9c65336 (scanned for fallbacks), and the MCP-side 8f0b7651, 77ec418e, f95f4deb (by the module reviewer; C_mcp_rest read the renames).
- In full or near full: `spacetime/module/src/{orchestrator,orchestration,orchestrator_memory}.rs`; `src/runtime/prefix_keys.rs`; `src/startup/{store_pin,retire}.rs`; `src/tui/key_editor.rs`; `src/mcp/{identity.rs,handlers/keybindings.rs,handlers/time_filter.rs,handlers/orchestrator_memory.rs,handlers/orchestration.rs,handlers/hooks.rs}`; `src/host_file/mod.rs`, `src/atomic_write.rs`; `src/dispatch/prompts/{release-please.md,release-please/author-check.md,pr-review.md}`, `src/setup/auto_mode/*.md`; both plugin hook scripts; `scripts/check-{home-lookups,retired-ids,task-window-kills,conformance-ids,spec-style}.sh` and their self-tests, `scripts/gates.sh`.
- Error-handling sweep: every non-test `unwrap_or*`, `.ok()`, `let _ =`, `Err(_) =>` and catch-all site in `spacetime/module/src`, `src/mcp`, `src/cli`, `src/setup`, `src/agent_tree`, `src/keybindings`; the risky sample in `src/runtime`, `src/dispatch`, `src/service`, `src/sync`, `src/store`, `src/spacetime`, `src/startup`, `src/feed`, `src/tui`, `src/models`, `src/tmux.rs`, `src/process.rs`, `src/git.rs`; `scripts/*.sh` and the hook scripts.
- **Fresh area:** `src/tui/update/` (all 20 files) and `src/tui/input/` (all 5 files), plus the seven commits the 2026-11-15 run left unread (f5bc18d0, 3978fb40, 543acde1, 703cc17b, 226353fa, 44a89d7c, 4445365c: no defects). Oracles: `board-layout.allium` (Cursor Selection Preservation), `epics.allium` (MoveEpicForward, ConfirmDeleteEpic, DeleteEpic), `keybindings.allium` (TmuxPrefixKeys).
- Not read in depth: `src/runtime/{dispatch_host,session_host}.rs`, `src/dispatch/request_host.rs`, `src/sync/{rows,encode}.rs` beyond the sites, `src/keep_awake.rs`, `src/claude_paths.rs`, `tests/*` outside conformance. The next run's fresh-area pick could be `src/sync/` (rows, encode, sdk_connector) or `src/agent_tree/`.
