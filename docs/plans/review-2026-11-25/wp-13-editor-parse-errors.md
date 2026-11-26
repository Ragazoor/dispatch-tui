# Editors refuse a save with parse errors

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** The task and epic editors refuse the whole save when any field fails to parse and keep the text for a re-open.

## Context

This work package addresses findings from the codebase review `docs/plans/2026-11-25-codebase-review.md` (task rhea2, #99236; range `21c3c66d..c1b2aa84`). Each finding below is copied from the report: it carries its severity, its sites as `path::symbol`, a failure scenario and a suggested fix. Re-read the code at HEAD before you change it: `main` moves.

The operator's rule for this round: an unexpected case returns an error; it does not fall back silently. A fallback a spec rule names is fine. This repo works spec first: change the relevant `docs/specs/*.allium` file, then tests (confirm they fail), then code. Mirror every module rule change in `src/sync/memory_caller/` and cover it in `tests/memory_caller_conformance/`.

## Findings



### 🟡 EditTask applies an edit with parse errors (`src/editor.rs::parse_editor_content`, `src/editor.rs::apply_task_editor_fields`, `src/runtime/editor.rs::finalize_task_edit`, `src/runtime/editor.rs::finalize_epic_edit`)

**Issue:** Typing `TAG: bgu`, `MODEL: opuss` or `PHOENIX: ture` saves the edit and clears that field (tag, model, wrap-up mode, recurrence), with a status line "Edit accepted with parse errors". `tasks.allium: EditTask` says so on purpose. Found by reviewer X_front, *Verified by the reviewer*.

**Fix (decided, D2):** if `parse_errors` is non-empty, refuse the whole save, keep the editor text so a re-open shows it, and show the errors. `Option` then means only "section empty". The epic editor (`parse_epic_editor_output`, an unparseable MAX_PARALLEL) follows the same rule; an empty limit still resets to the default (designed).

## Decisions

These were decided by the operator on 2026-11-26 (report §5). Follow them; do not ask again. Any other fork the findings leave open (for example "X, or Y") is an implementation choice: pick one and state it in a line.

- **D2. EditTask applies an edit with parse errors** (`tasks.allium: EditTask`; `src/editor.rs::apply_task_editor_fields`, `src/runtime/editor.rs::finalize_task_edit`). `TAG: bgu`, `MODEL: opuss` or `PHOENIX: ture` saves and clears the field, with an "accepted with parse errors" notice. Recommend: refuse the save and keep the text for a re-open.

**Decided 2026-11-26** (the operator chose the recommendation in all four questions asked): **D1** show unreadable rows — an unknown value makes the row unreadable instead of defaulted, every read reports its unreadable rows (a board count, an MCP error), and a dropped row never drives a kill or a delete; this replaces the "Soft-fail decoding" convention. **D2** the task and epic editors refuse a save with any parse error and keep the text. **D6** the store refuses an orchestrator close of a task with a live agent or an open PR, and of a task on another machine; the orchestrator raises a waiting item instead. **D8** merge runbooks compare the author login with the configured bot list, always re-check the author, and mark PR text as untrusted. For **D3, D4, D5 and D7** the specs are silent, so the operator's no-fallback rule applies and the recommendation below is taken: refuse a missing row (hooks keep their designed no-op); refuse a launch whose settings or default-branch read fails; abort on an unreadable pin; send a Stop marked "counts unknown", and record in the spec that every local process is trusted.

## Changes

| File | Change |
|------|--------|
| `docs/specs/tasks.allium, epics.allium` | EditTask / EditEpic refuse on parse errors (spec first) |
| `src/editor.rs` | parse returns errors that block apply |
| `src/runtime/editor.rs` | keep the text, show errors, no write |
| `tests` | snapshot / unit tests per field |

## Verification

- [ ] Each finding has a test that fails before the fix and passes after (or, for scripts, a self-test case).
- [ ] `cargo fmt` at the repo root.
- [ ] The task's verify command (`./scripts/verify.sh`) is green.
