# Message delivery

**Goal:** Track each queued Codex message through reconnects and interruptions while retaining the authenticated reply address.

## Context

Package 04 from the [18 December review](../2026-12-18-codebase-review.md). References are at `7c560c9b`. Check current code and local main for intervening fixes. Start with `docs/specs/mcp-task-tools.allium`, `docs/specs/identifiers.allium`, `docs/specs/orchestrators.allium`.

## Findings

### R8 · Medium · Reconnect ends delivery tracking

*Verified.* `src/mcp/handlers/message.rs:331` `watch_handoff` and `src/runtime/orchestrator_runner.rs:297` `watch_wake` supply a Boolean to `src/service/tasks/message.rs:71,88` `WaitingMessage::arrive` and `orchestrator_is_live`. A cleared subscription looks like exit. The watch reports unconfirmed delivery and stops, so a later interrupt can leave the line queued. Represent incomplete liveness separately, keep tracking the same UUID and test drop, reseed, then interruption for both recipients. Preserve intentional retirement in `7c560c9b`.

### R9 · Medium · Two equal queued messages share one acknowledgement

*Verified.* `src/codex_server.rs:197` `outcome` knows the submission ID but returns only Waiting. `src/service/tasks/message.rs:43–81` `WaitingMessage::arrive` matches text. Two identical sends before a turn both match its first occurrence. Interrupt that turn and the second loses its watcher. Removal without a turn is also checked only after an interrupt. Track each submission and consume distinct rollout occurrences. Simulate duplicate sends, non-interrupt removal and the gap between leaving the queue and starting a turn. See `WaitingMessageSurvivesAnInterrupt`.

### R10 · Medium · The return address can change while a send waits

*Plausible.* `src/mcp/identity.rs:38` `resolve` reduces the authenticated session to a task or name. `src/mcp/handlers/message.rs:245` `sender` looks up the current session later. A fresh launch between these reads can direct the reply to a successor. A cleared read can omit the address. Preserve the caller's original UUID, revalidate it before delivery and test replacement while a send waits for the recipient lock. See `RequireExactAddress`.

## Decisions

Ask the operator through the assigned orchestrator when present. Batch these questions and wait for answers before implementing the affected findings. The proposed fixes above are recommendations. Leave unanswered items unimplemented and identify them at wrap-up. Record behavior decisions in the relevant Allium specs, then add failing tests before changing code.

### R8 · When does a reconnect end tracking?

Wait for complete evidence of retirement, which can retain watches during long outages, or set a documented deadline with an explicit unconfirmed result, which may miss late delivery.

### R9 · What constitutes delivery of one queued submission?

Require a correlated turn per submission, which needs stable correlation data, or match ordered, distinct rollout occurrences with an explicit removal policy, which must handle gaps and duplicates.

### R10 · What if the sender session changes while waiting?

Reject a stale send and require a retry, or deliver with the original identity marked unavailable, which changes reply behavior. Never substitute a successor.

## Changes

| File | Change |
|---|---|
| `docs/specs/mcp-task-tools.allium`<br>`docs/specs/identifiers.allium`<br>`docs/specs/orchestrators.allium` | Record the agreed rules and edge cases in the applicable specs. |
| `src/mcp/identity.rs`<br>`src/mcp/handlers/message.rs` | Preserve and revalidate the authenticated UUID at handoff. |
| `src/runtime/orchestrator_runner.rs` | Keep wake watches across incomplete reads. Coordinate shared edits with WP05. |
| `src/service/tasks/message.rs` | Separate uncertainty from exit and account for one arrival per submission. |
| `src/codex_server.rs` | Retain submission identity across Waiting and expose queue transitions for testing. |

## Verification

- [ ] Use controlled events for disconnect, reseed, interrupt, retirement, two identical sends, queue removal without interruption and the interval before turn start. Replace the sender while the recipient lock is held. Assert per-send outcomes and exact reply headers.
- [ ] Run `./scripts/check-allium.sh` and check spec agreement. Run the root suite with `cargo test --no-fail-fast > /tmp/t.txt 2>&1; echo $?`. Check the status and any skips. Use the task's Verify command from `task_search` before rebase.
