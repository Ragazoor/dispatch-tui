# Module rules: change trim, twin deletes, model names, seed count

**Goal:** The store trims old change rows, the twin never keeps a half-write on delete, unknown model names are refused, and seeding reports its counts.

## Context

This work package addresses findings from the codebase review `docs/plans/2026-12-05-codebase-review.md` (task #99781). Check each finding against the live tree before you change it: `main` moves. Behaviour changes start in `docs/specs/*.allium`, then tests, then code; a module change is mirrored in `src/sync/memory_caller/` with a conformance case, and `RULES_VERSION`/`BOARD_RULES_VERSION` move together.

**Already decided by the operator (do not re-ask):** D13 (2026-12-05): the module refuses a model name outside its list; changing the list bumps RULES_VERSION and BOARD_RULES_VERSION. A9: a one-off trim at the rules stamp (reviewer's routine call).

## Findings

### 🟠 A9

**A9. Medium — `task_changes` rows written before rules 81 are never trimmed.** `spacetime/module/src/change_record.rs::trim_task_changes` (only from `record_task_changes` and `record_ready_change`); `core.allium: TaskChangesKeepTheNewest`. *Verified by the reviewer.* A done task never changes again, so it keeps every row, and `views.rs::visible_task_changes` keeps serving them; the invariant is false on the live store. Fix: a one-off trim in `stamp_rules_version_on_connect` when the stamp is below the trim version, as the other backfills do; twin.

### 🟠 A10

**A10. Medium — fix for Y3 → the twin's epic delete paths keep a half-write.** `src/sync/memory_caller/tasks_epics.rs::apply_delete_epic`, `::apply_batch_delete`, `::delete_epic_subtree`; `agent_state.rs::delete_task_side_effects` (`fail_open_dispatch_requests_of(..)?`). *Plausible.* Learnings are re-scoped and rows deleted, then a refusal returns; the module rolls back, the twin does not, so a twin test can pass where the module refuses. (This is Y3's open half, listed here because it is the package's work.) Fix: run these bodies under `dry_run()` first, or check before writing; a conformance case.

### 🟠 W1

**W1. Medium — an unknown `orchestrator_model` (or task `model`) value holds every orchestrator on older hosts.** `spacetime/module/src/tasks_epics.rs::create_epic`, `::apply_epic_patch` (no check); `src/sync/decode.rs::epic`; `src/models/unreadable.rs::ORCHESTRATOR_TICK_KINDS` (includes `EPIC` and `TASK`). *Verified by the reviewer.* The module stores any string; a board that does not know an alias marks the epic unreadable, and the tick returns `Held` for every epic on that host, with only "cannot decode epic N" in the log and no rules-version gate. Fix: the module refuses aliases outside a list it holds; a change to that list bumps `RULES_VERSION`/`BOARD_RULES_VERSION`; twin, conformance; the same for task `model`.

### 🟡 Z5

**Z5. Low — `seed_learnings` reports no count (carried since 2026-11-25).** `spacetime/module/src/seed.rs::seed_learnings` (`.unwrap_or(row)`, no count returned). *Verified by the reviewer.* A restore that normalises or skips learning rows leaves no trace of how many. Fix: return or log the seeded and normalised counts as the other seed reducers do; seeds have no twin by decision (#99788).

## Changes

| File | Change |
|------|--------|
| `spacetime/module/src/change_record.rs, rules.rs` | One-off trim of task_changes in stamp_rules_version_on_connect. |
| `spacetime/module/src/tasks_epics.rs` | Refuse unknown orchestrator_model and task model. |
| `spacetime/module/src/seed.rs` | seed_learnings reports counts. |
| `src/sync/memory_caller/{tasks_epics,agent_state,change_record}.rs` | Mirror; delete paths check before they write (or dry_run). |
| `tests/memory_caller_conformance/` | Cases for each rule. |
| `RULES_VERSION / BOARD_RULES_VERSION, module.wasm, bindings` | One bump; rebuild with scripts/build-managed-module.sh. |

## Verification

- [ ] A failing test for each behaviour change before the code change
- [ ] `cargo fmt`, then the verify command from `task_search` (`./scripts/verify.sh`) green
- [ ] Module checks from docs/testing.md ("SpacetimeDB module and CI details"); module.wasm rebuilt and bindings regenerated
