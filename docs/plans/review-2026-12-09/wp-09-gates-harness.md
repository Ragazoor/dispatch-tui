# Gates and harness

**Goal:** The graduated gates catch the next forms of their bug class, the harness test pins what it claims, and lint exemptions cover only the statement they name.

## Context

This work package addresses findings from the codebase review `docs/plans/2026-12-09-codebase-review.md` (task #99804, aglae). Check each finding against the live tree before you change it: `main` moves. Behaviour changes start in `docs/specs/*.allium`, then tests, then code; a module change is mirrored in `src/sync/memory_caller/` with a conformance case, and `RULES_VERSION`/`BOARD_RULES_VERSION` move together.

## Findings

### 🟡 B24

**B24. Low — the kill gate misses a tmux kill inside a longer string and `-k` respawns.** `scripts/check-task-window-kills.sh` (`"kill(w|p|-[a-z]+)"` needs the closing quote). *Verified* by mutation (K6–K14). `"kill-window -t {id}"`, `format!("kill-{}")`, `respawn-window -k` pass; the header and `docs/testing.md` promise `"kill-<anything>"`. Nothing in `src` uses these forms today. Fix: drop the closing-quote requirement; add `(respawn|unlink)-(window|pane)` with `-k`; self-test lines.

### 🟡 B25

**B25. Low — `check-warn-heads.sh` passes on a `src/` of test files only and skips three macro spellings.** *Verified* by mutation (W1, W3, W4, W8). Fix: count scanned files and fail at zero; handle `r#"…"#` and `warn!{`.

### 🟡 B26

**B26. Low — the shell-fallback gate misses more spellings, and its new `[ … ] || exit 0` exemption trusts a command substitution.** `scripts/check-shell-fallbacks.sh`. *Verified* by mutation (S6–S37). `|| return 0`, `|| continue`, `>&/dev/null`, `2>>/dev/null`, `set +e`, `[ "$(risky)" = a ] || exit 0` pass. Fix: add those forms; forbid `$(` and `&&` inside the exemption; scan shebang files under `scripts/`.

### 🟡 B27

**B27. Low — the silent-revert check loses a file's history at a rename and does not say so.** `scripts/check-silent-revert.sh` (no `--follow`). *Verified* by mutation (N8). Fix: add the limit to the header and `docs/testing.md`, or follow renames.

### 🟡 B28

**B28. Low — `the_shared_server_outlives_the_instances_on_it` passes on the old code in a parallel run.** `tests/spacetime_module.rs`. *Plausible.* Other live tests keep the server alive, so the `Weak` version also passes. Fix: assert `Arc::ptr_eq` across a drop in a test with no other holder, or drop the claim that it pins the regression.

### 🟡 P3 residue

**P3 (residue). Low — 48 lint exemptions still sit on `fn`/`impl` lines, so each switches off every banned method in that function.** For example `src/cli/statusline.rs::run_chain`, `src/store/queries/dispatch_requests.rs::own_identity`, `src/process.rs::run`, `src/hooks/mod.rs::send`. *Verified by the reviewer.* Fix: move each `#[expect]` onto the statement it covers; if `clippy` allows, add a check that fails on a function-level `expect` for `disallowed_methods`/`let_underscore_must_use`.

## Changes

| File | Change |
|------|--------|
| `scripts/check-task-window-kills.sh` | B24 plus self-test lines |
| `scripts/check-warn-heads.sh` | B25 |
| `scripts/check-shell-fallbacks.sh` | B26 |
| `scripts/check-silent-revert.sh, docs/testing.md` | B27 |
| `tests/spacetime_module.rs` | B28 |
| `src (48 function-level expects)` | P3 residue |

## Verification

- [ ] A failing test for each behaviour change before the code change
- [ ] `cargo fmt`, then the verify command from `task_search` (`./scripts/verify.sh`) green
