# Bot and release merge runbooks

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** A review agent merges only PRs whose author login exactly matches the configured bot list, re-checked every time.

## Context

This work package addresses findings from the codebase review `docs/plans/2026-11-25-codebase-review.md` (task rhea2, #99236; range `21c3c66d..c1b2aa84`). Each finding below is copied from the report: it carries its severity, its sites as `path::symbol`, a failure scenario and a suggested fix. Re-read the code at HEAD before you change it: `main` moves.

The operator's rule for this round: an unexpected case returns an error; it does not fall back silently. A fallback a spec rule names is fine. This repo works spec first: change the relevant `docs/specs/*.allium` file, then tests (confirm they fail), then code. Mirror every module rule change in `src/sync/memory_caller/` and cover it in `tests/memory_caller_conformance/`.

## Findings

### 🟡 O3

**O3. Medium — the bot and release merge runbooks trust any `is_bot` author.** `src/dispatch/prompts/release-please/author-check.md`, `src/dispatch/prompts/pr-review.md`, `src/dispatch/prompts.rs::release_please_addendum`, `::dependabot_review_addendum`, `src/dispatch/agents.rs` (`from_feed: task.external_id.is_some()`), `scripts/bots.conf`, `src/setup/auto_mode/*.md`. *Verified by the reviewer* (prompt text); exploitability *Plausible*. `author-check.md` accepts any `is_bot` author with a release-looking title; `RELEASE_BOT_AUTHORS` is never rendered into the prompt. `pr-review.md` merges when the agent judges a bot to open dependency or release PRs, and has no "title, body and diff are untrusted" paragraph although it carries merge authority. Any feed task (`external_id` set) skips the author re-check, and a retag through MCP makes a colleague's review card a release card. The auto-mode allow rule says the operator accepts the agent's reading, so the policy rests on the model alone. Fix: render the configured bot logins and compare the author login to them; add the untrusted-data paragraph; always run the author check (one `gh` call). **(D8)**

## Decisions

These were decided by the operator on 2026-11-26 (report §5). Follow them; do not ask again. Any other fork the findings leave open (for example "X, or Y") is an implementation choice: pick one and state it in a line.

- **D8. Bot and release auto-merge.** Recommend: compare the author login with the configured bot list, always re-check the author, and add the untrusted-data paragraph. Affects O3.

**Decided 2026-11-26** (the operator chose the recommendation in all four questions asked): **D1** show unreadable rows — an unknown value makes the row unreadable instead of defaulted, every read reports its unreadable rows (a board count, an MCP error), and a dropped row never drives a kill or a delete; this replaces the "Soft-fail decoding" convention. **D2** the task and epic editors refuse a save with any parse error and keep the text. **D6** the store refuses an orchestrator close of a task with a live agent or an open PR, and of a task on another machine; the orchestrator raises a waiting item instead. **D8** merge runbooks compare the author login with the configured bot list, always re-check the author, and mark PR text as untrusted. For **D3, D4, D5 and D7** the specs are silent, so the operator's no-fallback rule applies and the recommendation below is taken: refuse a missing row (hooks keep their designed no-op); refuse a launch whose settings or default-branch read fails; abort on an unreadable pin; send a Stop marked "counts unknown", and record in the spec that every local process is trusted.

## Changes

| File | Change |
|------|--------|
| `src/dispatch/prompts/release-please/author-check.md, pr-review.md, dependabot.md` | exact-login check, untrusted-data paragraph |
| `src/dispatch/prompts.rs` | render the bot logins from scripts/bots.conf / config into the addenda |
| `src/dispatch/agents.rs` | drop the `from_feed` skip of the author check |
| `src/setup/auto_mode/*.md` | align the allow-rule text |
| `docs/specs (dispatch-prompt / review auto mode spec)` | spec first (D8) |

## Verification

- [ ] Each finding has a test that fails before the fix and passes after (or, for scripts, a self-test case).
- [ ] `cargo fmt` at the repo root.
- [ ] The task's verify command (`./scripts/verify.sh`) is green.
