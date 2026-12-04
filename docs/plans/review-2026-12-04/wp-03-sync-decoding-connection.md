# Sync decoding and connection

**Goal:** Finish D1 in the decoders and by-id reads, and make the connection report failed subscriptions, registrations and traps instead of hiding them.

## Context

This work package addresses findings from the codebase review `docs/plans/2026-12-04-codebase-review.md` (task #99544). Findings with ids E, I, O, X, Z, G come from `docs/plans/2026-11-25-codebase-review.md` and are still open in the tree at `315e86b2`; their status row from the 2026-12-04 report says which sites remain. Check each against the live tree before you change it: `main` moves.

## Findings

### 🟠 F2

**F2. Medium — a subscription that fails after it was applied stops all updates without a word.** `src/sync/sdk_connector/connect.rs` (`subscribe`'s `.on_error` built with `answer_once`); `src/sync/sdk_connector/answer.rs::answer_once`. *Verified by the reviewer* against SDK 2.12. The SDK drops the subscription and calls `on_error`, whose sender `on_applied` already took; the session stays `Connected` with frozen rows and a green indicator. This is the open question in `sync.allium`. Fix: `on_error` writes the connector's `dropped` slot once the answer was sent, so the next `step` reconnects.

### 🟠 F3

**F3. Medium — D1 (`ad81fe72`) is incomplete.** *Verified by the reviewer* (C_actor found the first independently). `src/sync/decode.rs::repo_path` (unknown `default_wrap_up_mode` → `None`, while `core.allium` "Storage Boundary Validation" lists WrapUpMode as never defaulted; the store meanwhile stamps the literal on new tasks; `spacetime/module/src/seed.rs::seed_repo_paths` does not validate it); `::agent` (`stop_pending_at` parsed with `.ok()`: the background wait never expires); `::orchestrator` (`tmux_window` soft-fails, so `plan_orchestrators` reads a live row as not live and starts a second session; the spec exception covers agent and request rows only); `src/sync/rows.rs::SharedRows::dispatch_request`, `::session_request`, `::feed_request`, `::latest_dispatch_request_for_task` (unreadable → `None` or the next older row; `src/mcp/handlers/tasks/wrap_up.rs::wait_for_session_request` then answers "still requested… call wrap_up again" forever; `dispatch.rs::wait_for_request` the same); `::ready_task_ids` (lists unreadable marks as Ready). Fix: `Decoded<_>` / `Result<Option<_>>` with `cannot_decode` in each, as `ready_mark` and `epic_orchestration` do; validate the column on seed.

### 🟠 F4

**F4. Medium (plausible) — a create sent while the connection comes up is reported as failed although it landed.** `src/sync/sdk_connector/connect.rs::connect` (installs and clears before identity and subscribe), `src/sync/sdk_connector/callers.rs::SdkReducerCaller::connection`, `created_call!`, `src/sync/sdk_connector/outcome.rs::generated_id`. *Plausible.* An agent's `task_create` commits; the read-back scans an empty `own_tasks` cache and answers "outside this board's subscriptions"; the agent retries and makes a duplicate. Same for `create_epic`, `create_learning`, work packages and the request read-backs. Fix: refuse writes until the session marks the connection subscribed, or a distinct "applied, id unknown" outcome callers must not retry.

### 🟡 F5

**F5. Low — fix for E3 (`5062a91d`) → a failed or refused registration push is still swallowed.** `src/sync/writes.rs::push_host_registration` (logs, returns `()`), `src/store_connection/mod.rs::on_store_connected`, `src/runtime/tasks.rs::step_shared_store`, `::report_registration`. *Verified by the reviewer.* No notice and no retry until the next reconnect; meanwhile hook writes for this host's tasks are refused and read as no-ops. Fix: return the outcome so `registration_pending` drives the notice and retry.

### 🟡 F6

**F6. Low — a module trap during Stop reads as "task not running".** `src/sync/sdk_connector/outcome.rs::flag_or_refused` (`Err(InternalError)` → `None`), `src/store/queries/tasks.rs::try_record_stop`, `src/service/tasks/crud.rs::record_stop`. *Verified by the reviewer.* A reducer panic is not a refusal (`agent-health.allium` names refusals). Fix: map `InternalError` to an error, as `value_or_bail` does; log it.

### 🟡 F7

**F7. Low — `retire_learning` compares decoded rows.** `src/sync/rows.rs::SharedRows::retire_learning`. *Plausible.* Every other view uses `raw_*` and `retire_raw`; an update that changes only a field the decode drops can delete the learning until reconnect. Fix: `raw_learnings` + `retire_raw`.

### 🟡 F8

**F8. Low — the exit release is not atomic with a reconnect in flight or a second exit path.** `src/sync/sdk_connector/connect.rs::connect` (checks `released` on entry only), `src/sync/sdk_connector/mod.rs::SpacetimeSdkConnector::install`, `::release`; `src/runtime/store_target.rs::ManagedStoreGuard::drop`; `src/runtime/mod.rs::run_tui` (`leave_tui_terminal(..)?` returns before the release). *Verified by the reviewer* (shape), timing *Plausible* (found by F_sync and C_mcp). A connect installs after `release()`, a SIGHUP's second `release` returns at once, or a failed terminal teardown skips the release; the store is stopped under a live connection and the warn noise `971a0032` removed returns. Fix: re-check `released` in `install` under the lock; a shared completion for `release`; release in `ManagedStoreGuard::drop`.

### 🟠 E10 (from 2026-11-25)

**E10. Medium — decode soft-fails default unknown values.** `src/sync/decode.rs::epic` (`FeedRole::parse(..).unwrap_or_else` → `None`, `EpicOrigin::parse` → `Manual`); `src/sync/decode.rs::learning` (one bad `sorted_at` drops the learning); `src/agent_tree/model.rs::parse_name_status`, `::parse_numstat` (unknown git records skipped); `src/agent_tree/open_set.rs::read_selected_source`, `::read_open_set`; `src/models/tasks.rs::deserialize_lenient_signals`. *Verified by the reviewer.* An older board reads a newer module's feed role as `None` and treats the epic as a non-feed epic; a file with a new git status letter disappears from the agent tree. This is the documented convention (`docs/conventions.md`, "Soft-fail decoding"; `sync.allium`), which conflicts with the operator's rule. **(D1)**

**Status on 2026-12-04:** | E10 | Decode soft-fails | **Partly fixed** | ad81fe72; four decoders and the by-id request reads still default: F3 |

## Decisions

### F4 — writes during reconnect

**Options:** (a) `SdkReducerCaller::connection` refuses writes until the session marks the connection subscribed (simple; writes fail briefly after every reconnect); (b) a distinct "applied, id unknown" outcome callers must not retry (no refusal window; every caller and the MCP replies must handle the new outcome). Spec: `sync.allium: AWriteWithNoConnectionIsRefused`.

Ask the user with `AskUserQuestion` before implementing this finding. Do not pick an option yourself. If the user does not answer, leave the finding unimplemented and say so at wrap-up.

## Changes

| File | Change |
|------|--------|
| `src/sync/sdk_connector/{connect,answer}.rs` | `on_error` after apply writes the `dropped` slot (F2); re-check `released` in `install` (F8) |
| `src/sync/decode.rs` | `repo_path`, `agent.stop_pending_at`, `orchestrator.tmux_window` refuse instead of defaulting (F3) |
| `src/sync/rows.rs` | by-id request reads return `Result<Option<_>>`; `ready_task_ids` filters to decoded marks; `raw_learnings` + `retire_raw` (F7) |
| `src/mcp/handlers/tasks/{wrap_up,dispatch}.rs` | handle an unreadable request row as an error |
| `src/sync/writes.rs, src/store_connection/mod.rs, src/runtime/tasks.rs` | registration push returns its outcome; pending drives notice and retry (F5) |
| `src/sync/sdk_connector/outcome.rs` | `InternalError` is an error, not a refusal (F6) |
| `src/runtime/store_target.rs, src/runtime/mod.rs` | release in `ManagedStoreGuard::drop`; shared completion for `release` (F8) |
| `spacetime/module/src/seed.rs` | validate `default_wrap_up_mode` on seed |

Behaviour changes start in the spec (`docs/specs/*.allium`), then tests, then code. A module change is mirrored in `src/sync/memory_caller/` and covered in `tests/memory_caller_conformance/`.

## Verification

- [ ] Run `cargo fmt` at the repo root
- [ ] Run the task's verify command (from `task_search`) green
- [ ] `cargo test --no-fail-fast > /tmp/t.txt 2>&1; echo $?` exits 0
- [ ] Tests for each decoder refusal and for the unreadable request row in `wait_for_session_request`
- [ ] A test that a post-apply subscription error leads to a reconnect
