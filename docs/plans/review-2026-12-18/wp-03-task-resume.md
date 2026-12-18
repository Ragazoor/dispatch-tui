# Task resume

**Goal:** Require reliable window ownership and conversation identity before resuming Claude or Codex.

## Context

Package 03 from the [18 December review](../2026-12-18-codebase-review.md). References are at `7c560c9b`. Check current code and local main for intervening fixes. Start with `docs/specs/dispatch.allium`, `docs/specs/identifiers.allium`.

## Findings

### R5 · High · A same-name window can be mistaken for the agent

*Verified.* `20a8387f` → `4bd0311d`. `src/dispatch/agents.rs:1070` `resume_agent_with_message` reports reattachment before checking pane ownership. An unrelated window using the detached agent's name consumes the resume, drops any supplied message and becomes the running task's window at `src/tui/update/agent.rs:725` `handle_resumed`. Later `src/dispatch/split_panes.rs:152` `kill_task_window` can kill that window. `ResumeTask` in `dispatch.allium:1096` uses a name check. Decide the legacy window policy and require unique task ownership for reattachment. Include wrong-owner, missing-owner and duplicate-name tests.

### R6 · Medium · Resume can continue another conversation

*Verified.* `src/dispatch/agents.rs:1087,1156` `resume_agent_with_message` accepts any Claude history for the worktree and launches `--continue`. A newer unrelated conversation or an already-used replacement harness can inherit the previous Dispatch UUID. `plugin/hooks/scripts/hook-common.sh:57` `bind_conversation` rejects the new binding after launch, leaving messages addressed to the old conversation. Prefer explicit resume of the bound token as in `src/dispatch/orchestrator.rs:375`. Check the harness before opening a window. Specify the policy for old unbound sessions under `IdentifyConversation`.

### R7 · Medium · A partial Codex scan can look unique

*Verified.* `src/dispatch/codex.rs:222,298,344` `resume_thread`, `rollouts` and `session_meta` discard discovery and read errors. With no marker, one readable rollout and another inaccessible one in the same worktree, the first is accepted as the only candidate. Propagate uncertainty when uniqueness is required. Test unreadable and malformed files alongside a valid rollout and retain the reviewer/child exclusions in `ResumeNeedsASessionOfTheModelsHarness`.

## Decisions

Ask the operator through the assigned orchestrator when present. Batch these questions and wait for answers before implementing the affected findings. The proposed fixes above are recommendations. Leave unanswered items unimplemented and identify them at wrap-up. Record behavior decisions in the relevant Allium specs, then add failing tests before changing code.

### R5 · How should legacy unmarked windows be treated?

Refuse ambiguous ownership and require repair, or permit adoption after independent proof, adding a migration and verification path.

### R6 · How should unbound Claude sessions resume?

Require an exact token and ask for a fresh start if absent, losing some legacy continuity, or allow a unique verified history and bind it once, adding discovery and conflict handling.

### R7 · Which Codex scan failures prevent fallback?

Reject any incomplete search, including potentially irrelevant errors, or prove that each skipped record is unrelated, accepting a more complex filter.

## Changes

| File | Change |
|---|---|
| `docs/specs/dispatch.allium`<br>`docs/specs/identifiers.allium` | Record the agreed rules and edge cases in the applicable specs. |
| `src/dispatch/agents.rs`<br>`src/dispatch/split_panes.rs` | Verify ownership before reporting a reattachment. Preserve the message and avoid destructive action on mismatch. |
| `src/tui/update/agent.rs` | Persist only a verified resumed window. |
| `src/dispatch/orchestrator.rs`<br>`plugin/hooks/scripts/hook-common.sh` | Use explicit bound resume as the reference and keep binding checks consistent with launch. |
| `src/dispatch/codex.rs` | Return uncertainty from traversal and metadata parsing. Preserve exact markers and child exclusions. |

## Verification

- [ ] Test same-name windows with correct, missing, duplicate and foreign owners, a newer unrelated Claude conversation, harness changes, unreadable and malformed rollouts and explicit tokens. Verify the selected command, delivery and unchanged state on refusal using mocks or the private tmux harness.
- [ ] Run `./scripts/check-allium.sh` and check spec agreement. Run the root suite with `cargo test --no-fail-fast > /tmp/t.txt 2>&1; echo $?`. Check the status and any skips. Use the task's Verify command from `task_search` before rebase.
