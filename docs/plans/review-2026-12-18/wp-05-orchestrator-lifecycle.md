# Orchestrator lifecycle

**Goal:** Retry abandoned window closes, retain active visits, protect launch context and format board wake addresses.

## Context

Package 05 from the [18 December review](../2026-12-18-codebase-review.md). References are at `7c560c9b`. Check current code and local main for intervening fixes. Start with `docs/specs/orchestrators.allium`, `docs/specs/board-orchestrator.allium`, `docs/specs/identifiers.allium`.

## Findings

### R11 · Medium · The last reference to a switched-off window is lost on failure

*Verified.* `src/runtime/orchestrator_runner.rs:519,1029` `tick_at` replaces `seen_here` before `apply` processes CloseGone. After a single failed tmux lookup or close, the next tick has no window to retry. Keep an ownership-qualified pending close until absence is confirmed. Test failure then success, including a replacement owner between ticks. See `EndOrchestratorSession`.

### R12 · Medium · A restart drops an active visit

*Verified.* `9bd522c1` plus `1719ff48`. `src/runtime/orchestrator_runner.rs:591,997,1108` `keep_visits` retains a manually opened resting session. `start_and_select` replaces its wake state on restart. Without another open request on that tick, the next tick can close the selected window. Preserve only the visit across a successful deliberate restart. Test selected, away and expired visits.

### R14 · Medium · Reconnect can strip a fresh launch of its instructions

*Plausible.* `src/runtime/orchestrator_runner.rs:1195,1258–1298` `prompt` and `memory` reread marks, notes, open items, logs and repository paths after the tick and session write. A reseed then can omit repository rules and existing decisions. `src/runtime/orchestrator_runner/board.rs:414,476` `board_prompt` and `board_candidates` can similarly lose candidates. Gather inputs under one complete seeding before starting, defer if incomplete and inject a disconnect between tick and launch. See `EnoughForAFreshStart`.

### R24 · Medium · Board wake messages contain unusable addresses

*Verified.* `src/runtime/orchestrator_runner/board/wake.rs:128–146` `board_events` prints raw `u128` values for down, summary, ready and working-again events. The test at `:389` expects digits. Pasting the value into the suggested search fails `src/models/ids.rs:22`. Format the typed keys. Round-trip each wake through the UUID parser, leaving waiting-item numbers numeric.

## Decisions

Ask the operator through the assigned orchestrator when present. Batch these questions and wait for answers before implementing the affected findings. The proposed fixes above are recommendations. Leave unanswered items unimplemented and identify them at wrap-up. Record behavior decisions in the relevant Allium specs, then add failing tests before changing code.

### R11 · How long should a failed close remain pending?

Retry until absence or ownership change, retaining state during outages, or bound attempts and surface operator recovery, leaving possible manual cleanup.

### R12 · What survives a deliberate restart during a visit?

Carry only an unexpired visit with its original deadline, or renew it on restart, lengthening the time an unattended window stays open.

### R14 · What launch context is acceptable across a disconnect?

Wait for a complete current read, delaying launch, or reuse a validated complete snapshot, requiring a freshness rule and invalidation tests.

### R24 · How should wake text identify entities?

Include canonical UUIDs alone, making scans harder, or add labels alongside the UUIDs, increasing message length. Keep item numbers numeric.

## Changes

| File | Change |
|---|---|
| `docs/specs/orchestrators.allium`<br>`docs/specs/board-orchestrator.allium`<br>`docs/specs/identifiers.allium` | Record the agreed rules and edge cases in the applicable specs. |
| `src/runtime/orchestrator_runner.rs` | Track pending closes by owner, transfer valid visits, and collect launch inputs together. Leave delivery watches to WP04. |
| `src/runtime/orchestrator_runner/board.rs` | Check candidate and prompt completeness before launch. |
| `src/runtime/orchestrator_runner/board/wake.rs`<br>`src/models/ids.rs` | Format typed keys in all wake variants and round-trip through the existing parser. |

## Verification

- [ ] Simulate a failed close followed by success and by owner replacement. Cover selected, away and expired visits. Disconnect between tick and launch for both roles. Parse all four wake variants and check item numbers stay unchanged.
- [ ] Run `./scripts/check-allium.sh` and check spec agreement. Run the root suite with `cargo test --no-fail-fast > /tmp/t.txt 2>&1; echo $?`. Check the status and any skips. Use the task's Verify command from `task_search` before rebase.
