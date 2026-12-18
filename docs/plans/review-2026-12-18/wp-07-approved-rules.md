# Approved rule edits

**Goal:** Publish each approved edit once, preserving exact text and detecting ambiguous replacements.

## Context

Package 07 from the [18 December review](../2026-12-18-codebase-review.md). References are at `7c560c9b`. Check current code and local main for intervening fixes. Start with `docs/specs/orchestrator-rules.allium`, `docs/specs/orchestrators.allium`, `docs/specs/board-orchestrator.allium`.

## Findings

### R15 · Medium · An approved file edit can disappear or run twice

*Verified.* `src/mcp/handlers/orchestrator_memory.rs:1286–1326` `handle_rule_write` checks the approval, writes, then resolves the item. A failed resolve leaves the append replayable. Two approved appends in `src/dispatch/orchestrator_rules.rs:289–307` `write_rule` can also read the same old file and overwrite one another. Serialize the whole update and record enough per-item state to recover a failure between publication and resolution. Test one approval submitted twice, independent concurrent edits and a failed resolution. See `WriteNeedsTheOperatorsAnswer`.

### R16 · Low · Approval and replacement disagree about whitespace

*Verified.* `src/mcp/handlers/orchestrator_memory.rs:1379` `approved` compares trimmed change text. `src/dispatch/orchestrator_rules.rs:225` `changed_text` preserves trailing spaces. Approval to replace `on` with `off` in `online` also permits `off `, yielding `off line`. Represent significant final whitespace unambiguously through approval and write, or reject such inputs consistently. Test both replacement and removal.

### R17 · Low · Overlapping matches pass the uniqueness check

*Verified.* `src/dispatch/orchestrator_rules.rs:263` `changed_text` uses non-overlapping `match_indices`. Searching for `--` in `---` admits either position but reports one. Test a second match starting one character after the first start, including UTF-8 boundaries. See `RuleWriteLandsInTheNamedFile`.

## Decisions

Ask the operator through the assigned orchestrator when present. Batch these questions and wait for answers before implementing the affected findings. The proposed fixes above are recommendations. Leave unanswered items unimplemented and identify them at wrap-up. Record behavior decisions in the relevant Allium specs, then add failing tests before changing code.

### R15 · How should publication recover when resolution fails?

Journal each item with before and after fingerprints and retry safely, adding persistent state, or stop on uncertainty and require operator reconciliation, adding manual work. Serialize concurrent edits either way.

### R16 · How should trailing whitespace be approved?

Encode it explicitly and compare exact text, changing the proposal format, or reject ambiguous whitespace at both ends of the workflow, disallowing some edits.

### R17 · What counts as a unique match?

Count overlaps and refuse ambiguous replacements, rejecting previously accepted changes, or require an explicit position or context, extending the approval format.

## Changes

| File | Change |
|---|---|
| `docs/specs/orchestrator-rules.allium`<br>`docs/specs/orchestrators.allium`<br>`docs/specs/board-orchestrator.allium` | Record the agreed rules and edge cases in the applicable specs. |
| `src/mcp/handlers/orchestrator_memory.rs` | Couple approval identity and exact payload validation to publication and resolution. Coordinate the read failure path with WP06. |
| `src/dispatch/orchestrator_rules.rs` | Serialize the read through publication, make retry safe and check every valid start boundary. |

## Verification

- [ ] Use temporary files. Race two appends, resubmit one approved item, fail after publication, then retry. Check exact bytes including trailing spaces, removal, overlapping ASCII and multibyte matches, and the final resolution state.
- [ ] Run `./scripts/check-allium.sh` and check spec agreement. Run the root suite with `cargo test --no-fail-fast > /tmp/t.txt 2>&1; echo $?`. Check the status and any skips. Use the task's Verify command from `task_search` before rebase.
