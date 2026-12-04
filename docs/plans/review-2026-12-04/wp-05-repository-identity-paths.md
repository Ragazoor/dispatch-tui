# Repository identity and stored paths

**Goal:** A failed origin read never stamps an empty github_path, stored ~ paths are normalised once, and a stale saved path never stalls a feed.

## Context

This work package addresses findings from the codebase review `docs/plans/2026-12-04-codebase-review.md` (task #99544). Findings with ids E, I, O, X, Z, G come from `docs/plans/2026-11-25-codebase-review.md` and are still open in the tree at `315e86b2`; their status row from the 2026-12-04 report says which sites remain. Check each against the live tree before you change it: `main` moves.

## Findings

### 🟠 Y7

**Y7. Medium — a feed epic stops removing cards when a saved repo path is not a usable repository.** Chain: `35aa7be0` (stored paths no longer expanded at use) + `64b761bb` (failed default-branch read refused) + E4 (`origin_github_repo` `.ok()?`). `src/dispatch/mod.rs::resolve_feed_item_repo_paths`, `::resolve_repo_path_with`; `src/feed/exec.rs::resolve_base_branches`; `src/feed/ingest/mod.rs::FeedItemWithTarget::zip`; `src/feed/cycle.rs::FeedCycle::sync_emission`. *Verified by the reviewer.* A saved path whose clone was deleted, a non-git directory of the same name, or a legacy `~/code/api` row matches by directory name; `symbolic-ref` exits 128; the item is withheld and the whole post switches to additive mode, so merged or closed PR cards are never removed. Fix: drop a candidate that is not a repository (needs E4's `Result<Option<_>>`); exempt only the withheld item's card from removal (`feeds.allium: DegradedNonEmptyEmission`); a feed test with a stale saved path. Package with E4, Z1 and E16.

### 🟠 E4 (from 2026-11-25)

**E4. Medium — a failed `origin` read saves an empty `github_path` to the shared row.** `src/git.rs::origin_github_repo` (`.ok()?`: git failure and "no GitHub origin" both become `None`); `src/store/queries/settings.rs::github_path_of` (`.ok().flatten()`), `::save_repo_path` (`unwrap_or_default()`). *Verified by the reviewer.* A git timeout or lock while saving a repo path stamps `github_path = ""`. The row no longer joins its repository's other rows, and Z1's path-equality fallback can then join it to a different repository at the same path. Fix: `Result<Option<_>>`; fail the save on a git error; keep `None` for "no such remote". Package with Z1.

**Status on 2026-12-04:** | E4 | Failed origin read saves empty `github_path` | **Open** | zenon2 (#99533) landed nothing; also feeds Y7 |

### 🟠 Z1 (from 2026-11-25)

**Z1. Medium — `set_verify_command` and `save_repo_path` cross repositories at one local path.** `spacetime/module/src/config.rs::set_verify_command`, `::rows_of_the_repository_of`, `::is_sibling`, `::repository_verify_command`, `::rows_without_the_repository_command`; twin `src/sync/memory_caller/config.rs`. *Verified by the reviewer.* After cda08f15 the fan-out has no trust line by design. But when either row's `github_path` is empty (E4, or an old save), `is_sibling` falls back to path equality: `~/Code/api` on the laptop (repo A) and the desktop (repo B) share one command, and the groups then widen over each sibling's repository. The doc comment promises the opposite. Fix: a row with an empty `github_path` is its own repository; module and twin tests; `core.allium: SavedRepoPath` says so.

**Status on 2026-12-04:** | Z1 | Verify command crosses repositories | **Open** | zenon2 |

### 🟠 E16 (from 2026-11-25)

**E16. Medium — after the range: a stored `~` repo path is no longer expanded where it is used.** Found by P_rest in five commits that landed on `main` after `c1b2aa84` (`35aa7be0`, `825676f8`, `ff10f108`, `428c0064`, `29be1fb7`: "~ expands only where a path enters"); the next run's range holds them. Sites: `src/models/paths.rs::expand_tilde` (a `None` home leaves `~/x`), `src/main.rs::cli_home`, `src/cli/commands.rs::set_verify`, `src/dispatch/agents.rs::dispatch_with_prompt`, `src/dispatch/worktree.rs::worktree_paths`, `src/dispatch/finish.rs::finish_task_with_abort_runner`, `src/dispatch/trust.rs::project_key`, `src/runtime/tasks.rs` (the scheduled-due loop logs at `debug` and skips). *Verified by the reviewer* (code); which rows hold a `~` path is *Plausible*. A task or verify row saved with `~/code/x` before the change now fails dispatch with "Directory does not exist: ~/code/x", and a scheduled task is silently never launched. Fix: one normalising pass over stored paths (module reducer or startup), an error at the edges for any stored path that starts with `~`, and a board error instead of the debug line.

**Status on 2026-12-04:** | E16 | Stored `~` paths no longer expanded | **Open** | lydia2 (#99542) landed nothing; feeds now hit too (Y7) |

### 🟡 E14 (from 2026-11-25)

**E14. Low — smaller host fallbacks.** *Verified by the reviewer* unless noted. `src/git.rs::detect_default_branch` and `::detect_default_branch_async` fall back to `"main"` on any failure, used by `src/dispatch/agents.rs` when no base is given (**D4**); `src/tmux.rs::session_exists` (error is "no"); `src/runtime/split.rs::enter_split_outcome` (`Err(_) => EnterFailed::NoTmux`); `src/runtime/orchestrator_inbox.rs::newest_named` (`filter_map(ok)` ×3, a schema change reads "no session named X"); `src/runtime/budget.rs::exec_refresh_budget` (a corrupt snapshot reads as no budget); `src/git.rs::abort_after_conflict` (a failed `git status` reports "conflicted: none"); `src/spacetime/snapshot.rs::max_of`, `::canonical_rows` (*Plausible*); `src/spacetime/managed_store.rs::FileModuleHashRecord::recorded_module_hash` (unreadable reads as unrecorded and republishes); `src/models/paths.rs::expand_tilde_with_home` (no usable home leaves `~/x`); `self.home.to_str()` in `src/runtime/tasks.rs::exec_cleanup_queues` and `src/mcp/handlers/learnings.rs::handle_record_learning` (a non-UTF-8 home disables expansion); `src/service/tasks/crud.rs::normalize_repo_and_plan` (`canonicalize(..).unwrap_or_else` stores a missing plan path). Fix: return the error in each; the designed ones (`tmux.rs::has_window_or_assume_present`, `agent-health.allium: OnlyADefiniteAbsenceIsGone`) stay.

**Status on 2026-12-04:** | E14 | Smaller host fallbacks | **Partly fixed** | 64b761bb, 2ca95055, f9d41144 fixed default branch, module hash record, inbox. Left: `tmux::session_exists`; `runtime/split.rs::enter_split_outcome`, `::enter_split_with_task_outcome`; `models/budget.rs::BudgetSnapshot::load`; `git::abort_after_conflict`; `spacetime/snapshot.rs::max_of`; `models/paths.rs::expand_tilde`; `self.home.to_str()` in `runtime/tasks.rs` (7 sites) and `mcp/handlers/learnings.rs`; `service/tasks/crud.rs::normalize_repo_and_plan` |

### Notes

E14 here covers only the home sites: `models/paths.rs::expand_tilde` and `self.home.to_str()` in `runtime/tasks.rs` (7 sites) and `mcp/handlers/learnings.rs`. The other E14 sites are in the launch-residues package.

## Decisions

### Y7 — degraded feed posts

**Options:** Exempt only the withheld item's existing card from removal instead of switching the whole post to additive. This changes `feeds.allium: DegradedNonEmptyEmission`; confirm with the operator before changing the spec.

Ask the user with `AskUserQuestion` before implementing this finding. Do not pick an option yourself. If the user does not answer, leave the finding unimplemented and say so at wrap-up.

## Changes

| File | Change |
|------|--------|
| `src/git.rs` | `origin_github_repo` returns `Result<Option<_>>` |
| `src/store/queries/settings.rs` | `save_repo_path` fails on a git error |
| `spacetime/module/src/config.rs + twin` | a row with empty `github_path` is its own repository (`is_sibling`); conformance |
| `src/dispatch/mod.rs` | `resolve_repo_path_with` drops a candidate that is not a repository |
| `src/feed/cycle.rs` | Y7 per decision |
| `src/models/paths.rs, src/runtime/tasks.rs, src/mcp/handlers/learnings.rs, startup or module` | one normalising pass over stored `~` paths; an error for any stored path starting with `~`; scheduled launch error on the board |
| `docs/specs/core.allium, feeds.allium` | SavedRepoPath and the feed rule |

Behaviour changes start in the spec (`docs/specs/*.allium`), then tests, then code. A module change is mirrored in `src/sync/memory_caller/` and covered in `tests/memory_caller_conformance/`.

## Verification

- [ ] Run `cargo fmt` at the repo root
- [ ] Run the task's verify command (from `task_search`) green
- [ ] `cargo test --no-fail-fast > /tmp/t.txt 2>&1; echo $?` exits 0
- [ ] A feed test with a stale saved path removes merged cards
- [ ] A test: a git failure on save leaves github_path unwritten and returns an error
