# Numeric cutover

**Goal:** Make offline UUID conversion match the loader and preserve supported history and saved folds.

## Context

Package 09 from the [18 December review](../2026-12-18-codebase-review.md). References are at `7c560c9b`. Check current code and local main for intervening fixes. Start with `docs/specs/identifiers.allium`, `docs/specs/storage.allium`, `docs/specs/board-layout.allium`.

## Findings

### R21 · Medium · The numeric converter has drifted from its loader

*Verified schema mismatch.* `scripts/uuid_cutover.py:129,213,240,304` `convert` reads the pinned `1a8abf7d` shape but `build_loader` copies the current module. `spacetime/module/src/tables.rs:157,239,242,931,993` now includes Code Mode, model default, lifetime and restart fields absent from that source. Even if insertion supplies defaults, `verify` compares different row shapes. Stamping current rules before loading can also skip ordinary upgrade backfills. Pin a compatible intermediate destination and then apply upgrades, or explicitly migrate fields and backfills. Rehearse on populated fixtures including a repo group and next-step item. This affects future conversions from the numeric version. No live cutover was attempted.

### R22 · Medium · Valid historical links block numeric conversion

*Verified by fixture.* `scripts/uuid_cutover.py:125–165` `convert.ref` rejects both a completed feed teardown and a retained waiting item naming removed task 42 in a fixture with epic 2 and no task 42. A feed sweep can remove a task without archiving it, and `DeletedTaskLeavesItsItemsOpen` keeps its questions. Extend the shared history mapping specifically to those historical references. Test that they share a UUID and a broken live link still fails.

### R23 · Low · The converter loses saved epic folds

*Verified by fixture.* `scripts/uuid_cutover.py:207` `convert` rewrites hidden epics but leaves `collapsed_epics` unchanged. Both `running/active/7` and the older `running/7` still named 7 after epic 7 acquired its new key. `src/tui/types/fold.rs:163,187` `EpicFoldState` reads the old number as an unrelated ID. Translate both forms, preserve the explicit handling of deleted epics and agree on a canonical persisted representation that still reads existing UUID-bit decimals.

## Decisions

Ask the operator through the assigned orchestrator when present. Batch these questions and wait for answers before implementing the affected findings. The proposed fixes above are recommendations. Leave unanswered items unimplemented and identify them at wrap-up. Record behavior decisions in the relevant Allium specs, then add failing tests before changing code.

### R21 · Which destination should conversion target?

Pin a compatible intermediate loader then upgrade normally, maintaining an extra version, or explicitly derive every current field and backfill, maintaining a migration with schema changes.

### R22 · Which removed task references count as history?

Allow only documented teardown and retained-item cases, requiring explicit classification, or introduce a broader historical identity map with live-link validation, requiring a full reference audit.

### R23 · How should folds be persisted?

Keep UUID-bit decimals with explicit conversion, retaining opaque keys, or emit canonical UUID strings and read both, adding a compatibility parser. Decide how to treat missing epics.

## Changes

| File | Change |
|---|---|
| `docs/specs/identifiers.allium`<br>`docs/specs/storage.allium`<br>`docs/specs/board-layout.allium` | Record the agreed rules and edge cases in the applicable specs. |
| `scripts/uuid_cutover.py` | Align conversion and loader shapes, run required backfills, map historical identities consistently and translate both fold formats. |
| `spacetime/module/src/tables.rs` | Compare field defaults and upgrade requirements against the loader schema. Keep production tables unchanged for a converter-only fix. |
| `src/tui/types/fold.rs` | Preserve existing UUID decimal reads and test the chosen representation. |
| `scripts/test_uuid_cutover.py`<br>`scripts/rehearse_uuid_cutover.py`<br>`docs/uuid-cutover.md` | Cover populated old inputs, document the supported destination and verify a disposable rehearsal. |

## Verification

- [ ] Run `python3 -m unittest discover -s scripts -p test_uuid_cutover.py` with disposable fixtures only. Verify a repo group, next-step item, completed teardown, retained question, dangling live link and both fold forms. Check converted data through the loader and reader. Never perform a production cutover.
- [ ] Run `./scripts/check-allium.sh` and check spec agreement. Run the root suite with `cargo test --no-fail-fast > /tmp/t.txt 2>&1; echo $?`. Check the status and any skips. Use the task's Verify command from `task_search` before rebase.
