# Cleanups

**Goal:** Small silent fallbacks, test-only helpers, stale text and warn heads are fixed.

## Context

This work package addresses findings from the codebase review `docs/plans/2026-12-04-codebase-review.md` (task #99544). Findings with ids E, I, O, X, Z, G come from `docs/plans/2026-11-25-codebase-review.md` and are still open in the tree at `315e86b2`; their status row from the 2026-12-04 report says which sites remain. Check each against the live tree before you change it: `main` moves.

## Findings

### 🟡 U9

**U9. Low — the warn-site fix of `d0628493` missed siblings, so each still files one card per value.** `src/tmux.rs` (`could not check '{name}' in session '{session}'`), `src/runtime/prefix_keys.rs::unbind_prefix_keys`, `src/startup/retire.rs::retire_board_window_with` (three sites), `src/runtime/settings.rs` (`xdg-open exited with {status} for {url}`). *Verified by the reviewer.* Fix: static text before the first colon; a check that flags `warn!`/`error!` with `{` before the first `:`.

### 🟡 Z4 (from 2026-11-25)

**Z4. Low — the created-epic reply is rebuilt on the board; `sync_dir` fails after the rename landed.** `src/store/queries/epics.rs::create_epic_configured` (re-derives `settle_new_epic`'s `feed_command_set_by`); `src/atomic_write.rs::sync_dir`, `::write_with`, `::create_new_bytes` (returns `Err` after `persist_noclobber` succeeded; a retry then sees `Ok(false)`). *Verified by the reviewer.* Fix: read the row back or return the id only; report "written but not durable".

**Status on 2026-12-04:** | Z4 | Created-epic reply rebuilt; `sync_dir` after rename | **Open** | yong2 (#99543) landed nothing |

### 🟡 Z5 (from 2026-11-25)

**Z5. Low — seed normalisers leave no trace.** `spacetime/module/src/learning.rs::retired_task_scoped_learning` (`scope_ref = ""`, which "covers every repo" if ever approved), `seed.rs::seed_learnings`, `tasks_epics.rs::with_fit_sub_status`. The normalising is designed (`spacetime-seed.allium: SeedsNormaliseLikeMigrations`). *Verified by the reviewer.* Fix: keep the original `scope_ref` text; return the count changed.

**Status on 2026-12-04:** | Z5 | Seed normalisers leave no trace | **Partly fixed** | 558d96f2 keeps the original `scope_ref`; `seed_learnings` returns no count |

### 🟡 X7 (from 2026-11-25)

**X7. Low — small residues.** `src/dispatch/split_panes.rs::respawn_pinned_pane`, `::clear_home_tag` (warn and continue; a later launch can abort as `BoardWindowSurvived`); `src/keep_awake.rs::hold_command` and `src/embeddings.rs::EmbeddingService::new_noop` have only test callers (`no-test-only-code`); `src/store/queries/mod.rs::confirm_removed` still says "unfollowed". *Verified by the reviewer.*

**Status on 2026-12-04:** | X7 | Small residues | **Partly fixed** | 4f98e07a, 678d5c70 fixed the home tag. Left: `keep_awake::hold_command` and `embeddings::EmbeddingService::new_noop` (test callers only), "unfollowed" in `store/queries/mod.rs::confirm_removed` |

### Notes

Also Y6(a): `src/agent_tree/epic_pane.rs::alone_in_window` returns an error for a pane with no id so `session_gone` shows its notice. X7 remaining: `keep_awake::hold_command` and `embeddings::EmbeddingService::new_noop` have only test callers (remove per no-test-only-code); "unfollowed" in `store/queries/mod.rs::confirm_removed`. Z5 remaining: `seed.rs::seed_learnings` returns the count it changed.

## Changes

| File | Change |
|------|--------|
| `src/store/queries/epics.rs, src/atomic_write.rs` | Z4 |
| `spacetime/module/src/seed.rs` | Z5 count |
| `src/keep_awake.rs, src/embeddings.rs, src/store/queries/mod.rs` | X7 |
| `src/tmux.rs, src/runtime/prefix_keys.rs, src/startup/retire.rs, src/runtime/settings.rs` | static text before the first colon (U9) |
| `src/agent_tree/epic_pane.rs` | Y6(a) |

Behaviour changes start in the spec (`docs/specs/*.allium`), then tests, then code. A module change is mirrored in `src/sync/memory_caller/` and covered in `tests/memory_caller_conformance/`.

## Verification

- [ ] Run `cargo fmt` at the repo root
- [ ] Run the task's verify command (from `task_search`) green
- [ ] `cargo test --no-fail-fast > /tmp/t.txt 2>&1; echo $?` exits 0
- [ ] Tests pass
