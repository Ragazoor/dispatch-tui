# Gates, hooks and lints fail closed

**Goal:** Gate scripts and hooks fail when their own step fails, the graduated gates catch their nearest variants, lints keep new silent fallbacks out, and the live-store harness retries a call's transport error.

## Context

This work package addresses findings from the codebase review `docs/plans/2026-12-04-codebase-review.md` (task #99544). Findings with ids E, I, O, X, Z, G come from `docs/plans/2026-11-25-codebase-review.md` and are still open in the tree at `315e86b2`; their status row from the 2026-12-04 report says which sites remain. Check each against the live tree before you change it: `main` moves.

## Findings

### 🟠 Y13

**Y13. Medium — `check-conformance-ids.sh` cannot see a rustfmt-wrapped real create.** `scripts/check-conformance-ids.sh` (regex `\breal\.create_\w+\(`). *Verified* by mutation: deleting `mem.align_next_task_id(task.0);` in `tests/memory_caller_conformance/data_rules.rs` after `real\n    .create_task(` passes the gate. Most task creates are written that way, so the S1 class (third appearance in 11-25) is largely unguarded: 28 task creates across the conformance files are written `real\n.create_task(`, 5 of them in `data_rules.rs`. Fix: G12's structural fix (alignment inside the shared create helpers, direct `mem.create_*` forbidden in conformance files); meanwhile `\breal\s*\.\s*create_\w+\s*\(`.

### 🟡 Q1

**Q1. Low — `Instance::call` does not retry a transport error; this run's only test failure.** `tests/common/spacetime_instance.rs::Instance::call`, used by `tests/spacetime_module.rs::call_ok`. *Verified.* `Instance::sql` and `Instance::publish` retry once on `is_transport_error`; `call` does not, so a reset on the schema fetch fails the suite (observed: `seed_tasks: status Some(1)`, `Connection reset by peer`). CLAUDE.md says live-store flakes are retried once. Fix: retry once on a transport error that happened before the call was sent (the `/schema` fetch); a reset after the send must not double-apply, so leave that one failing.

### 🟠 E11 (from 2026-11-25)

**E11. Medium — gate and feed scripts pass when their scan fails.** `scripts/check-rustdoc-links.sh` (`cargo doc .. || true`; a failed doc build has no "unresolved link" line, so the gate prints success); `find src .. 2>/dev/null` in `scripts/check-home-lookups.sh`, `check-no-test-sleep.sh`, `check-single-write-service.sh` (and its allow-list `sed .. 2>/dev/null`), `check-doc-headings.sh`, `check-retired-ids.sh`, `check-conformance-ids.sh`; `scripts/fetch-dependabot.sh` (`jq length 2>/dev/null || echo 0`). *Verified* (`check-rustdoc-links.sh`); the rest *verified by the reviewer*. A compile error or a missing `cargo` makes the rustdoc gate green in `gates.sh`, which guards verify and push. A `jq` failure in the dependabot feed suppresses the "past the limit" warning, so the cycle removes cards for PRs that exist. Fix: capture `cargo doc`'s exit status and fail when it is non-zero with no findings; assert the scanned directory exists and N > 0 files were read; let `jq` fail.

**Status on 2026-12-04:** | E11 | Gate scripts pass when their scan fails | **Open** | enzo3 (#99541) landed nothing |

### 🟠 E12 (from 2026-11-25)

**E12. Low-Medium — hook scripts hide failures.** `plugin/hooks/scripts/task-status-hook` (`Stop)` arm: `COUNTS=$(jq ..) 2>/dev/null) || COUNTS=""`, then `${COUNTS:-0 0 0 0}`); `[ -z "$ID" ] && exit 0` in `task-status-hook` and `pr-gate-hook`. *Verified by the reviewer.* A payload shape jq cannot read sends a plain Stop with zero background work, which flips a task that still waits on shells to review. An agent on a branch without a leading id stops reporting with no trace. Fix: on a jq failure send a Stop marked "counts unknown" (or exit non-zero and log); one stderr line when no id resolves. **(D7)**

**Status on 2026-12-04:** | E12 | Hook scripts hide failures | **Open** | enzo3; `task-status-hook` `Stop)` arm unchanged (D7) |

### 🟠 G12 (from 2026-11-25)

**G12. Medium — fix for S1 → the class recurred, and `check-conformance-ids.sh` still misses common shapes.** `scripts/check-conformance-ids.sh`, `scripts/test-check-conformance-ids.sh`; `tests/memory_caller_conformance/orchestrators.rs` (added 2026-11-23 with six unaligned creates, which the gate passed), fixed by fb19c7e9 on 2026-11-25. Still missed (probe-run): ids bound to variables and compared (`let m = mem.create_task(..); assert_eq!(r, m)`), `assert!(a == b)`, a receiver named other than `real`, two creates with one align, a kind-blind align, a `;` inside the assertion. Fix: put the alignment in the shared create helpers and forbid direct `mem.create_*` in conformance files outside them. This is the class's third appearance.

**Status on 2026-12-04:** | G12 | `check-conformance-ids.sh` misses shapes | **Open, worse** | enzo3; also misses wrapped real creates: Y13 |

### 🟠 G13 (from 2026-11-25)

**G13. Medium — `check-task-window-kills.sh` misses `kill_window_at`, raw `kill-window` and `kill_pane`.** `scripts/check-task-window-kills.sh` (regex `kill_window(_if_present)?\(`; whole-file allow-list of `src/tmux.rs`, `src/dispatch/split_panes.rs`, `src/dispatch/orchestrator.rs`, `src/runtime/editor.rs`), `src/tmux.rs::kill_window_at`. *Verified by the reviewer* (probe-run). Its comment says an orchestrator window is never split; 0233e073 adds a side pane (dispatch's own, so plain kill is still right). `docs/testing.md` does not list the gate. Fix: match `kill_window\w*\(` and `"kill-window"`; allow by function; self-test cases; fix the comment and the doc.

**Status on 2026-12-04:** | G13 | Kill gate misses variants | **Partly fixed** | 139ae76c; still misses an aliased import, a kill inside an allowed function name, and `kill-session` (mutation-confirmed, §3.6) |

### 🟠 G14 (from 2026-11-25)

**G14. Medium — `check-home-lookups.sh` has three false negatives.** `scripts/check-home-lookups.sh`, `scripts/test-check-home-lookups.sh`. Probe-run: a rustfmt-wrapped `std::env::var(\n "HOME")`; `env!("HOME")`, `var(HOME_VAR)`, `vars()`; `dirs::data_dir()`/`config_dir()`/`cache_dir()`. `$XDG_DATA_HOME` in `src/lib.rs::default_data_dir` is not charged. *Verified by the reviewer.* Fix: collapse whitespace first; add the patterns; self-test cases.

**Status on 2026-12-04:** | G14 | Home-lookup gate false negatives | **Open** | wrapped `var(\n"HOME")` and `env!("HOME")` pass (mutation-confirmed) |

### 🟡 G15 (from 2026-11-25)

**G15. Low — name-based guards.** `tests/memory_caller_conformance/move_paths.rs::is_task_binding` (accepts only `task`, `row`, `t`, `*_task`; misses `*existing = other`, `Task { .., ..other }`, a moved write that keeps the count) — G10 residue; `spacetime/module/src/tests/task_authority.rs::inserts_a_client_built_task` (recognises only a `: Task` parameter and checks the strings appear, not their order) — V1 residue. *Verified by the reviewer.* Fix: match by type; require the checks before the first write.

**Status on 2026-12-04:** | G15 | Name-based guards | **Open** | enzo3 |

### 🟡 G16 (from 2026-11-25)

**G16. Low — scope and noise.** `scripts/check-retired-ids.sh` skips `docs/adr/` and `docs/guide/`, and `|| true` swallows grep's exit 2; `scripts/check-spec-style.sh` keys its baseline on text, so a pasted copy of a baselined line passes; unused variable `req` in `spacetime/module-tests/tests/dispatch_requests.rs`. *Verified by the reviewer* (the warning *Verified*).

**Status on 2026-12-04:** | G16 | Scope and noise | **Partly fixed** | 558d96f2 fixed the unused `req`; `check-retired-ids.sh` depth and `\|\| true`, `check-spec-style.sh` text baseline remain |

### Notes

Lint rollout (2026-11-25 §3.1 "Graduate to a check"): add `clippy::map_err_ignore` and `clippy::unused_result_ok` as warn; `clippy::let_underscore_must_use` after a `notify(tx, msg)` helper absorbs the `tx.send` sites, each remaining site with `#[allow(.., reason)]`; `clippy.toml` `disallowed-methods` for `Result::ok`/`unwrap_or*` with reasoned allows; `scripts/check-shell-fallbacks.sh` rejecting `|| true` and `2>/dev/null` outside an allow-list. G13 remaining misses (mutation-confirmed 2026-12-04): an aliased `use crate::tmux::kill_window as ..`, a kill inside an already-allowed function name (a second `fn drop`), raw `kill-session`. D7 for E12: send a Stop marked "counts unknown" on a jq failure.

## Changes

| File | Change |
|------|--------|
| `scripts/check-*.sh and their test-check-*.sh` | fail on scan failure (E11); add a self-test case per miss closed (G12–G16, Y13) |
| `tests/memory_caller_conformance/ shared helpers` | alignment inside the create helpers; forbid direct `mem.create_*` (G12, Y13) |
| `plugin/hooks/scripts/{task-status-hook,pr-gate-hook}` | E12 per D7 |
| `Cargo.toml, clippy.toml, scripts/check-shell-fallbacks.sh, scripts/gates.sh` | lint rollout |
| `tests/common/spacetime_instance.rs` | `Instance::call` retries once on a transport error before the send (Q1) |
| `scripts/fetch-dependabot.sh` | let jq fail |

Behaviour changes start in the spec (`docs/specs/*.allium`), then tests, then code. A module change is mirrored in `src/sync/memory_caller/` and covered in `tests/memory_caller_conformance/`.

## Verification

- [ ] Run `cargo fmt` at the repo root
- [ ] Run the task's verify command (from `task_search`) green
- [ ] `cargo test --no-fail-fast > /tmp/t.txt 2>&1; echo $?` exits 0
- [ ] `scripts/gates.sh --check` green
- [ ] Each mutation in the 2026-12-04 report §3.6 that was "not caught" is now caught
