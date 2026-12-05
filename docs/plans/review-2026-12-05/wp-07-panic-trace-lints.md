# Panic trace and lint residues

**Goal:** A panic in the board reaches app.log, process-group kills report failures, and allows carry true reasons the lints check.

## Context

This work package addresses findings from the codebase review `docs/plans/2026-12-05-codebase-review.md` (task #99781). Check each finding against the live tree before you change it: `main` moves. Behaviour changes start in `docs/specs/*.allium`, then tests, then code; a module change is mirrored in `src/sync/memory_caller/` with a conformance case, and `RULES_VERSION`/`BOARD_RULES_VERSION` move together.

## Findings

### 🟠 P1

**P1. Medium — a panic in the board leaves no trace, while the allow reasons assume it does.** `src/unpoisoned.rs::Unpoisoned` ("the panic itself is the report"); dropped `JoinError`s in `src/runtime/session_host.rs::SessionHost`, `src/runtime/commands.rs` (`KillTmuxWindow`), `src/runtime/event_loop.rs`, `src/runtime/store_target.rs`, `src/cli/store_import.rs`, `src/agent_tree/pane.rs`; `src/spacetime/managed_store.rs::ManagedStore::stop_on_exit_after_closing`. *Verified* (no `set_hook` in `src`; stderr belongs to the TUI). A teardown task panics; its handle is dropped; the default hook prints to the alternate screen, which the next frame overdraws; nothing reaches `app.log`, and later `lock_unpoisoned` calls go on silently, including on `SharedRows`. Fix: a panic hook in `main` that writes `tracing::error!` with the location and chains to the default; a `join_logged` helper.

### 🟡 P2

**P2. Low — `kill_process_group` drops every failure.** `src/process.rs::kill_process_group`, `src/feed/exec.rs::kill_process_group`. *Verified by the reviewer.* A failed or EPERM `kill` leaves a runaway group with no record; the comment "libc is not a dependency" is stale. Fix: `libc::killpg`, `ESRCH` is done, warn on other errnos.

### 🟡 P3

**P3. Low — the lint is sidestepped and the allows are not policed.** `src/git.rs::abort_merge_if_in_progress`, `src/agent_tree/run.rs::spawn_commit_list_poller` (hand-written equivalents); `map_or`/`map_or_else` unbanned; 11 non-test allows without `reason =`; 53 allows still on `fn` lines, among them the child-wait allows in `process.rs` that also switch off the `Result::ok` ban for the whole function. *Verified by the reviewer.* Fix (graduate): add `Result::map_or`/`map_or_else` to `disallowed-methods`; enable `clippy::allow_attributes_without_reason` and `clippy::allow_attributes` (so allows become `#[expect]` and a stale one fails).

### 🟡 P4

**P4. Low — three allow reasons claim less than the code drops.** `src/dispatch/mod.rs::pr_head_branch` (spawn failure or timeout returns `None` with no log); `src/feed/cycle.rs` via `src/store/queries/dispatch_requests.rs::own_identity` (`None` logged as "a host of another person"); `src/dispatch/worktree.rs` teardown's `git branch -D` (every failure dropped, the reason covers "may not exist"). *Verified by the reviewer* (the second *Plausible*). Fix: warn on the `Err` arm; treat an unsettled identity as held; ignore only "branch not found".

### 🟡 P5

**P5. Low (docs) — the test exemption is uneven and described only in part.** `docs/conventions.md` names only `src/lib.rs`'s `cfg_attr`; integration tests allow per file; the `src/main.rs` test module has no exemption; `map_err_ignore`/`unused_result_ok` are exempt nowhere. `src/sync/memory_caller/agent_state.rs::apply_batch_patch_sub_status`'s doc says it bypasses `write_task`, but it calls it. Fix: one exemption mechanism, documented; fix the doc.

## Changes

| File | Change |
|------|--------|
| `src/main.rs` | Panic hook that logs and chains. |
| `src/unpoisoned.rs, JoinError sites` | join_logged helper; reasons made true. |
| `src/process.rs, src/feed/exec.rs` | libc::killpg; ESRCH is done; warn otherwise. |
| `Cargo.toml, clippy.toml` | map_or/map_or_else banned; allow_attributes_without_reason; allow_attributes. |
| `src/dispatch/{mod,worktree}.rs, src/feed/cycle.rs` | P4 sites. |
| `docs/conventions.md, memory_caller/agent_state.rs doc` | P5. |

## Verification

- [ ] A failing test for each behaviour change before the code change
- [ ] `cargo fmt`, then the verify command from `task_search` (`./scripts/verify.sh`) green
