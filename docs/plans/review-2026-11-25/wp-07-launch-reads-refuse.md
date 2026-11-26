# Launch-time reads refuse

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** An unreadable pin, a failed settings or default-branch read, or a missing pane id stops the launch with an error instead of a fallback.

## Context

This work package addresses findings from the codebase review `docs/plans/2026-11-25-codebase-review.md` (task rhea2, #99236; range `21c3c66d..c1b2aa84`). Each finding below is copied from the report: it carries its severity, its sites as `path::symbol`, a failure scenario and a suggested fix. Re-read the code at HEAD before you change it: `main` moves.

The operator's rule for this round: an unexpected case returns an error; it does not fall back silently. A fallback a spec rule names is fine. This repo works spec first: change the relevant `docs/specs/*.allium` file, then tests (confirm they fail), then code. Mirror every module rule change in `src/sync/memory_caller/` and cover it in `tests/memory_caller_conformance/`.

## Findings

### 🟡 E3

**E3. Medium — startup and store connection: an unreadable pin turns the wrong-store guard off; host registration fails quietly.** `src/startup/store_pin.rs::pinned_store_identity` (`read_to_string(..).ok()?`), `::fetch_database_identity` (`.ok()?` on the request and the body); `src/store_connection/mod.rs::check_store_identity` (both arms), `::pin_store_after_connect`, `::on_store_connected` and `::settle_from_store` (warn and return on an identity read error; `label.unwrap_or_default()`). *Verified by the reviewer.* A pin file that exists but cannot be read (permissions, invalid UTF-8) reads as "nothing pinned". The board connects to whatever store answers, writes into it, and `pin_store_after_connect` re-pins the wrong database. `startup.allium` names "nothing pinned" and "store could not be asked", not an unreadable pin. A transient identity read failure on connect skips `push_host_registration` until the next reconnect. Fix: `Result<Option<_>>` from the pin read (`NotFound` is `None`, anything else a `StartupAbort` naming the file); a visible notice and a retry for the registration. **(D5)**

### 🟡 E5

**E5. Medium — failed settings reads fall back to defaults.** `src/dispatch/agents.rs` (the `DispatchInputs` builder: `get_setting_string(REVIEW_COMMAND_KEY).await.ok().flatten()` into `effective_review_command`); `src/store/queries/settings.rs::get_setting_bool` (any stored value other than `"1"` reads as false); `src/mcp/handlers/tasks/mod.rs::reflection_nudge` (`unwrap_or(None).unwrap_or(true)`). *Verified by the reviewer.* A store error at launch runs the agent with `/dispatch:preference-review` instead of the configured review command, with no log. The unset case is designed (`settings.allium: default_review_command`); the failed read is not. A stored `"true"` silently reads as false. Fix: propagate the read error and refuse the launch; `get_setting_bool` refuses a value other than `"0"`/`"1"`. **(D4)**

### 🟡 E13

**E13. Medium (plausible) — the launch reads the active window when `$TMUX_PANE` is missing.** `src/startup/launch.rs::read_launch_context`, `::launch_context_inside`; `src/tmux.rs::current_window_context`. *Verified by the reviewer*; outcome *Plausible*. Inside tmux with no `self_pane_id()`, the launch falls back to an untargeted `display-message`, which CLAUDE.md forbids, and can take the board's retire path from another window. `src/runtime/mod.rs::setup_tmux_for_tui` refuses in the same case. Fix: refuse, as `setup_tmux_for_tui` does.

### 🟢 E14

> **Scope in this package:** Only the default-branch part (`src/git.rs::detect_default_branch*` used by `src/dispatch/agents.rs`). The other E14 sites are in packages 15 and 16.

**E14. Low — smaller host fallbacks.** *Verified by the reviewer* unless noted. `src/git.rs::detect_default_branch` and `::detect_default_branch_async` fall back to `"main"` on any failure, used by `src/dispatch/agents.rs` when no base is given (**D4**); `src/tmux.rs::session_exists` (error is "no"); `src/runtime/split.rs::enter_split_outcome` (`Err(_) => EnterFailed::NoTmux`); `src/runtime/orchestrator_inbox.rs::newest_named` (`filter_map(ok)` ×3, a schema change reads "no session named X"); `src/runtime/budget.rs::exec_refresh_budget` (a corrupt snapshot reads as no budget); `src/git.rs::abort_after_conflict` (a failed `git status` reports "conflicted: none"); `src/spacetime/snapshot.rs::max_of`, `::canonical_rows` (*Plausible*); `src/spacetime/managed_store.rs::FileModuleHashRecord::recorded_module_hash` (unreadable reads as unrecorded and republishes); `src/models/paths.rs::expand_tilde_with_home` (no usable home leaves `~/x`); `self.home.to_str()` in `src/runtime/tasks.rs::exec_cleanup_queues` and `src/mcp/handlers/learnings.rs::handle_record_learning` (a non-UTF-8 home disables expansion); `src/service/tasks/crud.rs::normalize_repo_and_plan` (`canonicalize(..).unwrap_or_else` stores a missing plan path). Fix: return the error in each; the designed ones (`tmux.rs::has_window_or_assume_present`, `agent-health.allium: OnlyADefiniteAbsenceIsGone`) stay.

## Decisions

These were decided by the operator on 2026-11-26 (report §5). Follow them; do not ask again. Any other fork the findings leave open (for example "X, or Y") is an implementation choice: pick one and state it in a line.

- **D4. Failed reads at launch** (review command, default branch). Recommend: refuse the launch with the error. Affects E5, E14.
- **D5. Unreadable store pin.** Recommend: abort the launch, except `NotFound`. Affects E3.

**Decided 2026-11-26** (the operator chose the recommendation in all four questions asked): **D1** show unreadable rows — an unknown value makes the row unreadable instead of defaulted, every read reports its unreadable rows (a board count, an MCP error), and a dropped row never drives a kill or a delete; this replaces the "Soft-fail decoding" convention. **D2** the task and epic editors refuse a save with any parse error and keep the text. **D6** the store refuses an orchestrator close of a task with a live agent or an open PR, and of a task on another machine; the orchestrator raises a waiting item instead. **D8** merge runbooks compare the author login with the configured bot list, always re-check the author, and mark PR text as untrusted. For **D3, D4, D5 and D7** the specs are silent, so the operator's no-fallback rule applies and the recommendation below is taken: refuse a missing row (hooks keep their designed no-op); refuse a launch whose settings or default-branch read fails; abort on an unreadable pin; send a Stop marked "counts unknown", and record in the spec that every local process is trusted.

## Changes

| File | Change |
|------|--------|
| `docs/specs/startup.allium, settings.allium, dispatch.allium` | spec first (D4, D5) |
| `src/startup/store_pin.rs` | `Result<Option<_>>`; abort except NotFound |
| `src/store_connection/mod.rs` | pin and registration errors visible; retry registration |
| `src/dispatch/agents.rs` | refuse a launch whose review-command or default-branch read fails |
| `src/store/queries/settings.rs` | `get_setting_bool` refuses values other than "0"/"1" |
| `src/mcp/handlers/tasks/mod.rs` | `reflection_nudge` surfaces the error |
| `src/git.rs` | `detect_default_branch*` return `Result` |
| `src/startup/launch.rs` | refuse without `$TMUX_PANE` inside tmux |

## Verification

- [ ] Each finding has a test that fails before the fix and passes after (or, for scripts, a self-test case).
- [ ] `cargo fmt` at the repo root.
- [ ] The task's verify command (`./scripts/verify.sh`) is green.
