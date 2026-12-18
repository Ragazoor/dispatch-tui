# Snapshot restore

**Goal:** Reject retired statuses and missing UUID fields before restore or import mutates a target.

## Context

Package 08 from the [18 December review](../2026-12-18-codebase-review.md). References are at `7c560c9b`. Check current code and local main for intervening fixes. Start with `docs/specs/spacetime-snapshot.allium`, `docs/specs/spacetime-seed.allium`, `docs/specs/identifiers.allium`.

## Findings

### R19 · Medium · Restore overlooks archived statuses

*Verified by probe.* After `33992eb3`, `src/spacetime/restore.rs:192–198` `archived_rows_refusal` still extracts integer IDs. In separate complete 26-table snapshots with a UUIDv7 task or epic whose status was `archived`, `restore` returned success and wrote the row to `MemoryStore::matching`. The live seed validators can refuse later, after sequence advancement or earlier writes. Collect validated string IDs and assert `ArchivedRowsPresent` with no writes or burns for both tables. This concerns retired statuses in live tables, distinct from valid history in `archived_tasks`.

### R20 · Medium · A missing UUID field passes preflight

*Verified by probe.* `src/spacetime/snapshot.rs:742` `Snapshot::completeness_refusal` iterates only present fields. Keep `id` in the declared columns and omit it in a task or epic row. Both matched memory restores succeeded. The real encoder at `src/spacetime/cli_store.rs:182` rejects the row after mutation can begin. Check required UUID column presence per row before restore and import. Test omissions alongside explicit null sentinels, plus an untouched target and unchanged counters. See `NothingIsWrittenBeforeTheChecksPass`.

## Decisions

Ask the operator through the assigned orchestrator when present. Batch these questions and wait for answers before implementing the affected findings. The proposed fixes above are recommendations. Leave unanswered items unimplemented and identify them at wrap-up. Record behavior decisions in the relevant Allium specs, then add failing tests before changing code.

### R19 · How should an archived live-table status be reported?

Restore the dedicated refusal with offending UUIDs, preserving diagnostic detail, or use one generic invalid-status error, reducing diagnostics and changing the error contract. Keep valid archive history.

### R20 · Which UUID fields may be absent?

Require every declared UUID column and retain explicit allowed nulls, rejecting sparse older rows, or enumerate backward-compatible defaults, adding schema-specific migration rules.

## Changes

| File | Change |
|---|---|
| `docs/specs/spacetime-snapshot.allium`<br>`docs/specs/spacetime-seed.allium`<br>`docs/specs/identifiers.allium` | Record the agreed rules and edge cases in the applicable specs. |
| `src/spacetime/restore.rs` | Recognize UUID keys in retired-status checks ahead of any writes or sequence advancement. |
| `src/spacetime/snapshot.rs`<br>`src/spacetime/import.rs`<br>`src/spacetime/cli_store.rs` | Align preflight, import and encoder requirements. Keep required keys distinct from nullable references. |
| `src/spacetime/tests/refusals.rs`<br>`src/spacetime/tests/completeness.rs`<br>`src/spacetime/tests/import.rs`<br>`src/spacetime/tests/sequence_burn.rs` | Construct complete snapshots and inspect all effects after rejection. |

## Verification

- [ ] Use MemoryStore::matching with a complete snapshot. Vary task and epic independently, including archived live rows, legitimate archived_tasks, a missing declared id, null sentinels and valid UUIDs. Check both row state and sequence counters. Never restore into the operator store.
- [ ] Run `./scripts/check-allium.sh` and check spec agreement. Run the root suite with `cargo test --no-fail-fast > /tmp/t.txt 2>&1; echo $?`. Check the status and any skips. Use the task's Verify command from `task_search` before rebase.
