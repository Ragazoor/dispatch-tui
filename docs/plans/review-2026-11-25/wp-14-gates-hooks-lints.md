# Gates and hooks fail closed, plus error-handling lints

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Gate scripts and hooks fail when their own step fails, the graduated gates catch their nearest variants, and lints keep new silent fallbacks out.

## Context

This work package addresses findings from the codebase review `docs/plans/2026-11-25-codebase-review.md` (task rhea2, #99236; range `21c3c66d..c1b2aa84`). Each finding below is copied from the report: it carries its severity, its sites as `path::symbol`, a failure scenario and a suggested fix. Re-read the code at HEAD before you change it: `main` moves.

The operator's rule for this round: an unexpected case returns an error; it does not fall back silently. A fallback a spec rule names is fine. This repo works spec first: change the relevant `docs/specs/*.allium` file, then tests (confirm they fail), then code. Mirror every module rule change in `src/sync/memory_caller/` and cover it in `tests/memory_caller_conformance/`.

## Findings

### 🟡 E11

**E11. Medium — gate and feed scripts pass when their scan fails.** `scripts/check-rustdoc-links.sh` (`cargo doc .. || true`; a failed doc build has no "unresolved link" line, so the gate prints success); `find src .. 2>/dev/null` in `scripts/check-home-lookups.sh`, `check-no-test-sleep.sh`, `check-single-write-service.sh` (and its allow-list `sed .. 2>/dev/null`), `check-doc-headings.sh`, `check-retired-ids.sh`, `check-conformance-ids.sh`; `scripts/fetch-dependabot.sh` (`jq length 2>/dev/null || echo 0`). *Verified* (`check-rustdoc-links.sh`); the rest *verified by the reviewer*. A compile error or a missing `cargo` makes the rustdoc gate green in `gates.sh`, which guards verify and push. A `jq` failure in the dependabot feed suppresses the "past the limit" warning, so the cycle removes cards for PRs that exist. Fix: capture `cargo doc`'s exit status and fail when it is non-zero with no findings; assert the scanned directory exists and N > 0 files were read; let `jq` fail.

### 🟢 E12

**E12. Low-Medium — hook scripts hide failures.** `plugin/hooks/scripts/task-status-hook` (`Stop)` arm: `COUNTS=$(jq ..) 2>/dev/null) || COUNTS=""`, then `${COUNTS:-0 0 0 0}`); `[ -z "$ID" ] && exit 0` in `task-status-hook` and `pr-gate-hook`. *Verified by the reviewer.* A payload shape jq cannot read sends a plain Stop with zero background work, which flips a task that still waits on shells to review. An agent on a branch without a leading id stops reporting with no trace. Fix: on a jq failure send a Stop marked "counts unknown" (or exit non-zero and log); one stderr line when no id resolves. **(D7)**

### 🟡 G12

**G12. Medium — fix for S1 → the class recurred, and `check-conformance-ids.sh` still misses common shapes.** `scripts/check-conformance-ids.sh`, `scripts/test-check-conformance-ids.sh`; `tests/memory_caller_conformance/orchestrators.rs` (added 2026-11-23 with six unaligned creates, which the gate passed), fixed by fb19c7e9 on 2026-11-25. Still missed (probe-run): ids bound to variables and compared (`let m = mem.create_task(..); assert_eq!(r, m)`), `assert!(a == b)`, a receiver named other than `real`, two creates with one align, a kind-blind align, a `;` inside the assertion. Fix: put the alignment in the shared create helpers and forbid direct `mem.create_*` in conformance files outside them. This is the class's third appearance.

### 🟡 G14

**G14. Medium — `check-home-lookups.sh` has three false negatives.** `scripts/check-home-lookups.sh`, `scripts/test-check-home-lookups.sh`. Probe-run: a rustfmt-wrapped `std::env::var(\n "HOME")`; `env!("HOME")`, `var(HOME_VAR)`, `vars()`; `dirs::data_dir()`/`config_dir()`/`cache_dir()`. `$XDG_DATA_HOME` in `src/lib.rs::default_data_dir` is not charged. *Verified by the reviewer.* Fix: collapse whitespace first; add the patterns; self-test cases.

### 🟢 G15

**G15. Low — name-based guards.** `tests/memory_caller_conformance/move_paths.rs::is_task_binding` (accepts only `task`, `row`, `t`, `*_task`; misses `*existing = other`, `Task { .., ..other }`, a moved write that keeps the count) — G10 residue; `spacetime/module/src/tests/task_authority.rs::inserts_a_client_built_task` (recognises only a `: Task` parameter and checks the strings appear, not their order) — V1 residue. *Verified by the reviewer.* Fix: match by type; require the checks before the first write.

### 🟢 G16

**G16. Low — scope and noise.** `scripts/check-retired-ids.sh` skips `docs/adr/` and `docs/guide/`, and `|| true` swallows grep's exit 2; `scripts/check-spec-style.sh` keys its baseline on text, so a pasted copy of a baselined line passes; unused variable `req` in `spacetime/module-tests/tests/dispatch_requests.rs`. *Verified by the reviewer* (the warning *Verified*).

### Lint rollout (from the report)

**Graduate to a check (this class is new, but it is large).** The three lints are available on 1.99.1. Proposed:
1. `clippy::map_err_ignore` and `clippy::unused_result_ok` as `warn` in `Cargo.toml` (10 hits; cheap).
2. `clippy::let_underscore_must_use` (204 sites in all targets, about 135 non-test), after a `notify(tx, msg)` helper absorbs the `tx.send` sites; each remaining site takes `#[allow(.., reason = "<spec rule>")]`, which doubles as the registry of designed fallbacks.
3. `clippy.toml` `disallowed-methods` for `Result::ok`, `Result::unwrap_or`, `Result::unwrap_or_default`, `Result::unwrap_or_else` outside an allow with a reason (about 70–100 sites by grep).
4. A `scripts/check-shell-fallbacks.sh` that rejects `|| true` and `2>/dev/null` outside an allow-list file, like `home-lookups.allow` (about 40 sites).

## Decisions

These were decided by the operator on 2026-11-26 (report §5). Follow them; do not ask again. Any other fork the findings leave open (for example "X, or Y") is an implementation choice: pick one and state it in a line.

- **D7. Local trust.** Hook payloads jq cannot read, and the self-asserted orchestrator header. Recommend: a Stop marked "counts unknown"; for identity, a spec line that every local process is trusted, unless the operator wants a per-launch secret. Affects E12, O5.

**Decided 2026-11-26** (the operator chose the recommendation in all four questions asked): **D1** show unreadable rows — an unknown value makes the row unreadable instead of defaulted, every read reports its unreadable rows (a board count, an MCP error), and a dropped row never drives a kill or a delete; this replaces the "Soft-fail decoding" convention. **D2** the task and epic editors refuse a save with any parse error and keep the text. **D6** the store refuses an orchestrator close of a task with a live agent or an open PR, and of a task on another machine; the orchestrator raises a waiting item instead. **D8** merge runbooks compare the author login with the configured bot list, always re-check the author, and mark PR text as untrusted. For **D3, D4, D5 and D7** the specs are silent, so the operator's no-fallback rule applies and the recommendation below is taken: refuse a missing row (hooks keep their designed no-op); refuse a launch whose settings or default-branch read fails; abort on an unreadable pin; send a Stop marked "counts unknown", and record in the spec that every local process is trusted.

## Changes

| File | Change |
|------|--------|
| `scripts/check-rustdoc-links.sh` | capture cargo doc exit status |
| `scripts/check-{home-lookups,no-test-sleep,single-write-service,doc-headings,retired-ids,conformance-ids,spec-style}.sh + self-tests` | assert scanned dirs exist; close the G12/G14/G16 misses with self-test cases |
| `scripts/fetch-dependabot.sh` | let jq fail |
| `plugin/hooks/scripts/task-status-hook, pr-gate-hook` | Stop with "counts unknown" (D7); stderr line when no id |
| `tests/memory_caller_conformance helpers` | alignment inside shared create helpers (G12) |
| `tests/memory_caller_conformance/move_paths.rs, spacetime/module/src/tests/task_authority.rs` | type-based guards (G15) |
| `spacetime/module-tests/tests/dispatch_requests.rs` | unused `req` |
| `Cargo.toml, clippy.toml, scripts/check-shell-fallbacks.sh` | the lint rollout; each remaining site gets an allow with a spec reason |

## Verification

- [ ] Each finding has a test that fails before the fix and passes after (or, for scripts, a self-test case).
- [ ] `cargo fmt` at the repo root.
- [ ] The task's verify command (`./scripts/verify.sh`) is green.
