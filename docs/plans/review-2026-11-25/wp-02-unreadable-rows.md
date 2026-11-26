# Unreadable rows are shown, never defaulted

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** A row the board cannot decode is reported (board count, MCP error) instead of dropped or defaulted, and a dropped row never drives a kill or a delete.

## Context

This work package addresses findings from the codebase review `docs/plans/2026-11-25-codebase-review.md` (task rhea2, #99236; range `21c3c66d..c1b2aa84`). Each finding below is copied from the report: it carries its severity, its sites as `path::symbol`, a failure scenario and a suggested fix. Re-read the code at HEAD before you change it: `main` moves.

The operator's rule for this round: an unexpected case returns an error; it does not fall back silently. A fallback a spec rule names is fine. This repo works spec first: change the relevant `docs/specs/*.allium` file, then tests (confirm they fail), then code. Mirror every module rule change in `src/sync/memory_caller/` and cover it in `tests/memory_caller_conformance/`.

## Findings

### 🟡 E1

**E1. Medium — an undecodable orchestrator row is dropped, and the orchestrator host then kills the live window.** `src/store/queries/orchestrators.rs::list_orchestrators`, `::orchestrator_named`, `::list_epic_notes`, `::list_waiting_items`; `src/store/queries/epics.rs::epic_orchestration`, `::list_epic_orchestrations`; `src/store/queries/tasks.rs::ready_mark` (all `.map_err(|e| warn!).ok()`); consumer `src/runtime/orchestrator_host.rs::plan_orchestrators` (the `seen_here` loop pushes `OrchestratorAction::CloseGone`). *Verified.* One tick decodes the row, so its epic is in `seen_here`. The next tick cannot decode it (a malformed `started_at`, or a newer module's value). `still_here` is false, so the host closes the window of a running orchestrator. The same drop makes `orchestrator_named` answer "no orchestrator named X", which refuses every write of that orchestrator, and makes an orchestrated epic read as switched off. Tasks have an `undecodable_task_ids` channel; these tables do not. Fix: return `Result` (or a decoded-plus-undecodable pair) from these reads; skip the plan for a tick with an undecodable row and show the error on the board. **(D1)** for the read shape; the destructive `CloseGone` on a dropped row is a defect either way.

### 🟡 E10

**E10. Medium — decode soft-fails default unknown values.** `src/sync/decode.rs::epic` (`FeedRole::parse(..).unwrap_or_else` → `None`, `EpicOrigin::parse` → `Manual`); `src/sync/decode.rs::learning` (one bad `sorted_at` drops the learning); `src/agent_tree/model.rs::parse_name_status`, `::parse_numstat` (unknown git records skipped); `src/agent_tree/open_set.rs::read_selected_source`, `::read_open_set`; `src/models/tasks.rs::deserialize_lenient_signals`. *Verified by the reviewer.* An older board reads a newer module's feed role as `None` and treats the epic as a non-feed epic; a file with a new git status letter disappears from the agent tree. This is the documented convention (`docs/conventions.md`, "Soft-fail decoding"; `sync.allium`), which conflicts with the operator's rule. **(D1)**

## Decisions

These were decided by the operator on 2026-11-26 (report §5). Follow them; do not ask again. Any other fork the findings leave open (for example "X, or Y") is an implementation choice: pick one and state it in a line.

- **D1. Soft-fail decoding.** `docs/conventions.md` and `sync.allium` make unknown values default and bad rows drop with a warn. Recommend: an unknown enum value makes the row undecodable instead of defaulting; every read that drops rows also reports them (a board banner with the count, an MCP error), as tasks do; a dropped row never drives a destructive action. Affects E1, E10.

**Decided 2026-11-26** (the operator chose the recommendation in all four questions asked): **D1** show unreadable rows — an unknown value makes the row unreadable instead of defaulted, every read reports its unreadable rows (a board count, an MCP error), and a dropped row never drives a kill or a delete; this replaces the "Soft-fail decoding" convention. **D2** the task and epic editors refuse a save with any parse error and keep the text. **D6** the store refuses an orchestrator close of a task with a live agent or an open PR, and of a task on another machine; the orchestrator raises a waiting item instead. **D8** merge runbooks compare the author login with the configured bot list, always re-check the author, and mark PR text as untrusted. For **D3, D4, D5 and D7** the specs are silent, so the operator's no-fallback rule applies and the recommendation below is taken: refuse a missing row (hooks keep their designed no-op); refuse a launch whose settings or default-branch read fails; abort on an unreadable pin; send a Stop marked "counts unknown", and record in the spec that every local process is trusted.

## Changes

| File | Change |
|------|--------|
| `docs/specs/sync.allium, docs/specs/core.allium` | replace the soft-fail decoding rules with D1 (spec first) |
| `docs/conventions.md` | rewrite "Soft-fail decoding" |
| `src/sync/decode.rs` | unknown enum values make the row undecodable; no defaults |
| `src/store/queries/{orchestrators,epics,tasks,mod}.rs` | reads return decoded rows plus undecodable ids (or `Result`) |
| `src/runtime/orchestrator_host.rs` | no `CloseGone`/`End` planning in a tick with an undecodable row |
| `src/agent_tree/model.rs, open_set.rs` | unknown git records and corrupt files are errors shown in the pane |
| `src/models/tasks.rs` | `deserialize_lenient_signals` per D1 |
| `TUI / MCP` | show the unreadable count on the board; MCP reads name them |

## Verification

- [ ] Each finding has a test that fails before the fix and passes after (or, for scripts, a self-test case).
- [ ] `cargo fmt` at the repo root.
- [ ] The task's verify command (`./scripts/verify.sh`) is green.
