# Feeds and the usage limit

**Goal:** Log-warning cards stay true about what a done outcome does, the usage snapshot keeps its windows, and paused agrees with is_detached.

## Context

This work package addresses findings from the codebase review `docs/plans/2026-12-04-codebase-review.md` (task #99544). Findings with ids E, I, O, X, Z, G come from `docs/plans/2026-11-25-codebase-review.md` and are still open in the tree at `315e86b2`; their status row from the 2026-12-04 report says which sites remain. Check each against the live tree before you change it: `main` moves.

## Findings

### 🟠 U6

**U6. Medium — "wrap up as done" does not keep a log-warning head live.** `scripts/fetch-log-warnings.sh` (card text from `b5b26d7f`, `f0880c24`, `fdf3bb04`); `docs/specs/feed-scripts.allium: FetchLogWarnings`; `docs/specs/feeds.allium: UpsertFeedTasks` (Match arm leaves status alone). *Verified by the reviewer.* The card tells the agent to wrap up as done so a later failure still makes a card, but nothing revives a done card: a real outage under the same head only bumps a count on a Done card. Fix: the feed reopens a done append-only card when `last` moves past `completed_at` (spec, code, tests), or the card text says both outcomes silence the head.

### 🟠 U7

**U7. Medium — a model-only status-line write erases the usage windows.** `src/models/budget.rs::BudgetSnapshot::from_status_payload` (writes when only `model` is present), `src/cli/statusline.rs::record_snapshot`, `src/mcp/handlers/usage_limit.rs::render_usage_limit`. *Verified* (code); trigger *Plausible*. A session without `rate_limits` (API key, cloud provider, before its first reply) overwrites the 85% reading; `usage-limit_read` then says "no reading yet" and an orchestrator goes ahead with an eval batch. Fix: carry the previous windows forward when the payload has none, or two files; a test.

### 🟡 U10

**U10. Low — a corrupt snapshot reads as "no reading yet".** `src/models/budget.rs::BudgetSnapshot::load`, `src/mcp/handlers/usage_limit.rs::handle_usage_limit_read`. *Verified by the reviewer.* The success reply is designed (`ReadUsageLimitViaMcp`); the wording sends the agent to the wrong cause. Fix: a distinct reply naming the path and error for anything but "not found". Package with E14's `BudgetSnapshot::load` site.

### 🟡 U8

**U8. Low — "paused" does not require a worktree, while the spec equates it with `Task::is_detached`.** `src/mcp/handlers/tasks/mod.rs::ShownAgentState::of`, `src/models/tasks.rs::Task::is_detached`, `docs/specs/mcp-task-tools.allium: ListTasksViaMcp`. *Plausible* (reachability). Fix: require `worktree.is_some()` or reword the spec; a test.

## Decisions

### U6 — a done log-warning card

**Options:** (a) the feed reopens a done append-only card when `last` moves past `completed_at` (feeds.allium rule, code, tests); (b) the card text and spec say both outcomes silence the head (text only).

Ask the user with `AskUserQuestion` before implementing this finding. Do not pick an option yourself. If the user does not answer, leave the finding unimplemented and say so at wrap-up.

### U8 — paused without a worktree

**Options:** (a) Paused requires `worktree.is_some()`, the no-worktree case gets its own state (tool schema change); (b) reword the spec so it no longer equates paused with `is_detached`.

Ask the user with `AskUserQuestion` before implementing this finding. Do not pick an option yourself. If the user does not answer, leave the finding unimplemented and say so at wrap-up.

## Changes

| File | Change |
|------|--------|
| `scripts/fetch-log-warnings.sh, docs/specs/{feed-scripts,feeds}.allium, src/feed` | U6 per decision |
| `src/models/budget.rs, src/cli/statusline.rs` | carry windows forward when a payload has none (U7); distinct reply for an unreadable snapshot (U10) |
| `src/mcp/handlers/usage_limit.rs` | U10 reply |
| `src/mcp/handlers/tasks/mod.rs, docs/specs/mcp-task-tools.allium` | U8 per decision |

Behaviour changes start in the spec (`docs/specs/*.allium`), then tests, then code. A module change is mirrored in `src/sync/memory_caller/` and covered in `tests/memory_caller_conformance/`.

## Verification

- [ ] Run `cargo fmt` at the repo root
- [ ] Run the task's verify command (from `task_search`) green
- [ ] `cargo test --no-fail-fast > /tmp/t.txt 2>&1; echo $?` exits 0
- [ ] A test: a model-only write after a windowed one keeps the windows
- [ ] A test for the chosen U6 and U8 behaviour
