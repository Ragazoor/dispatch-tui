# Store reads on incomplete rows

**Goal:** No read on rows that are not yet seeded can be taken as "not there": a miss on incomplete rows is a typed error at the store layer, and the six sites that still read it as absence handle it.

## Context

This work package addresses findings from the codebase review `docs/plans/2026-12-09-codebase-review.md` (task #99804, aglae). Check each finding against the live tree before you change it: `main` moves. Behaviour changes start in `docs/specs/*.allium`, then tests, then code; a module change is mirrored in `src/sync/memory_caller/` with a conformance case, and `RULES_VERSION`/`BOARD_RULES_VERSION` move together.

**Decided by the operator (D16, 2026-12-09):** fix the class at the store layer, not site by site. A store read (`get_task`, `get_epic`, `orchestrator_named`, `list_epics`, `get_setting_string`, learnings, …) that misses while the rows are incomplete returns a typed error (as `ServiceError::RowsIncomplete` already does in `src/service/mod.rs::read_task`), so the compiler makes each caller decide. Then fix the sites below on top of it. Write the rule into `docs/specs/sync.allium` first (next to `AnAbsentRowDrivesNoDestructiveAction`) and record the store-API choice in an ADR under `docs/adr/`.

Overlap: amira (#99917, host reports during a reconnect) also edits `src/service/tasks/{dispatch,session}.rs`; coordinate with that agent through ListAgents/SendMessage.

## Findings

### 🟠 B3

**B3. Medium (plausible) — serve paths' reads after the claim still read a miss on incomplete rows as an answer.** `src/service/tasks/session.rs::close_pr_of_exit` (`get_task` → `None` → return), `src/dispatch/agents.rs::prepare_inputs` (missing setting → default review command; missing epic → no epic context), `src/service/tasks/dispatch.rs::launch_given_up`. *Verified* (shape). Chain: `b3b26826` fixed only `read_claimed_task`. A reconnect between teardown and `close_pr_of_exit` skips `gh pr close` silently, leaving a Done task with an open PR; one before `prepare_inputs` launches an agent without its epic context. Fix: read through the same wait, or under `read_whole`, and fail or wait on incomplete rows. Part of D16.

### 🟠 B4

**B4. Medium — orchestrator tools answer "no orchestrator is named X" from unseeded rows.** `src/mcp/handlers/orchestrator_memory.rs::calling_orchestrator` (`orchestrator_named(..).ok_or_else(..)`), `::handle_orchestrator_restart` (`covering`, `list_orchestrators().find`). *Verified.* Chain: `a2cccec8` converted the same miss in `orchestration.rs::ready_marker` and left these. The entry gate passes, the rows drop before the read, and the orchestrator gets INVALID_PARAMS about its own identity; it may abandon a summary or an answer record. `mcp-task-tools.allium: ToolsWaitForCompleteRows` says every tool that reads by key answers not-connected. Fix: read under `read_whole`; on a miss with incomplete rows return `ROWS_INCOMPLETE`; one shared helper for all three; cases in `tests/rows_incomplete.rs`.

### 🟠 B5

**B5. Medium — the orchestrator Stop hook drops a turn on unseeded rows.** `src/mcp/handlers/hooks.rs::observe_orchestrator` (`Ok(None)` → debug log → `Applied`; `orchestrator_turn_completed` never called). *Verified.* During a reconnect the hook answers success, the turn is not recorded and nothing retries. The read is only a guard: the module checks the row itself. Fix: call `orchestrator_turn_completed` on `Ok(None)` when the rows are incomplete (or always, and let the module refuse an unknown name); spec line in `agent-health.allium: OrchestratorHooks`; a test.

### 🟡 B6

**B6. Low — `resources/read` has no exit check, and `learning_search` writes while being refused as "nothing was changed".** `src/mcp/handlers/dispatch.rs::handle_mcp` (resources gated at entry only), `context.rs::resolve_context` (`get_learning` → "unresolved"), `tasks::task_detail_text` (verify line); `dispatch.rs::answer_tool` with `service/learnings.rs::query_learnings` (`record_retrieval`). *Verified by the reviewer.* A drop mid-call drops the verify line or calls a learning unresolved; a late drop replaces `learning_search`'s answer with `ROWS_INCOMPLETE` after retrievals were written. Fix: `read_whole` in `get_learning` and `task_text` plus an exit check; take the seeding before ranking and write retrievals only when still seeded.

### 🟡 B7

**B7. Low — pane endpoints answer empty during a reconnect, and task hooks now fail loudly.** `src/mcp/handlers/hooks.rs::handle_epic_pane_view`, `::agents_view`/`handle_pane_view`, `::observe` (`RowsIncomplete` → `Failed`). *Verified by the reviewer* (panes); *Plausible* (hook noise). The panes show no rows with no hint. Since `3c09fec0`, a PreToolUse hook during an outage exits non-zero and prints an error in the agent's terminal on every tool call, where it used to skip quietly. No spec line covers either. Fix (spec first): panes say "reconnecting"; `observe` maps `RowsIncomplete` to a quiet outcome with one warn per outage.

### 🟠 C4

**C4. Medium — the feed runner stops polling every feed after a reconnect.** `src/feed/mod.rs::FeedRunner::list_epics_for_tick` (`any_feed_cmds` cache; `last_run.retain`). *Verified.* A tick on cleared rows reads no epics, caches `Some(false)` and forgets every last-run time. Only `epic_changed_tx` resets the cache, and only a local MCP event sends on it; a reseed does not. Every feed is unpolled until an unrelated local event or a restart. The same empty read gives new items `repo_path = ""`, which later polls keep. `sync.allium`: an absent row says nothing while the rows are incomplete. Fix: read under `read_whole(&*self.board_reads, ..)`; on incomplete rows return `None` without touching the cache or `last_run`; a test. Part of D16.

## Decisions

### B7 — panes and task hooks during a reconnect

**Question:** What should the companion panes and the task hooks do while the rows are incomplete?

**Options:** (a) Panes answer "reconnecting" (a new field in the pane view) and `observe` maps `RowsIncomplete` to a quiet outcome with one warn per outage — costs a pane-view field and spec lines in `agent-tree.allium`, `epic-pane.allium`, `agent-health.allium`. (b) Keep the hook failure (loud in the agent terminal on every tool call) and only add the pane field — cheaper, noisier.

Ask the user with `AskUserQuestion` before implementing this finding. Do not pick an option yourself. If the user does not answer, leave the finding unimplemented and say so at wrap-up.

## Changes

| File | Change |
|------|--------|
| `src/store/ (read API), src/service/mod.rs` | Typed incomplete-rows miss for store reads; ADR |
| `src/mcp/handlers/orchestrator_memory.rs` | B4: shared orchestrator lookup under one seeding |
| `src/mcp/handlers/hooks.rs` | B5, B7 |
| `src/mcp/handlers/dispatch.rs, context.rs, src/service/learnings.rs` | B6 exit check and retrieval writes |
| `src/service/tasks/session.rs, src/dispatch/agents.rs, src/service/tasks/dispatch.rs` | B3 |
| `src/feed/mod.rs` | C4: read_whole; leave the cache on incomplete rows |
| `docs/specs/sync.allium, mcp-task-tools.allium, agent-health.allium` | Spec lines first |
| `tests/rows_incomplete.rs` | Cases per tool |

## Verification

- [ ] A failing test for each behaviour change before the code change
- [ ] `cargo fmt`, then the verify command from `task_search` (`./scripts/verify.sh`) green
