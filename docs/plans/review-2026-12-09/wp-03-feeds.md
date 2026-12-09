# Feeds

**Goal:** Feed items have real identities, the cycle checks the command it runs, and feed ingest follows the identity and grouping rules.

## Context

This work package addresses findings from the codebase review `docs/plans/2026-12-09-codebase-review.md` (task #99804, aglae). Check each finding against the live tree before you change it: `main` moves. Behaviour changes start in `docs/specs/*.allium`, then tests, then code; a module change is mirrored in `src/sync/memory_caller/` with a conformance case, and `RULES_VERSION`/`BOARD_RULES_VERSION` move together.

## Findings

### 🟠 C5

**C5. Medium — an empty or repeated `external_id` is accepted.** `src/feed/parse.rs::parse_feed_items`, `src/models/tasks.rs::FeedItem::validate`; consumers `spacetime/module/src/feed.rs::upsert_feed_item`, `feed_ingest.rs::route_and_move`. *Verified* (parse); module effect *Verified by the reviewer*. `feeds.allium` says ids are unique per feed. An empty id matches the epic's manual tasks (empty `external_id`) and overwrites one of them; a repeated id in a reviews emission is routed to two role sub-epics and creates two permanent copies. Fix (spec first, `FeedItemParse`): refuse the whole emission on an empty or repeated id; tests; optionally refuse an empty id in `ingest_into` too.

### 🟠 C6

**C6. Medium (plausible) — the feed cycle does not re-check who set the command it runs.** `src/feed/cycle.rs::FeedCycle::run` (`get_epic` → `feed_command` → `exec_feed_command`, no setter check); the checks run earlier in `FeedRunner::this_host_polls`, `spawn_refresh_request`, `src/runtime/epics.rs::exec_trigger_epic_feed`. *Verified.* Between the earlier check and `get_epic`, another identity can set a new command (`FeedCommandAuthority`); this host then runs it as `sh -c`, which `FeedCommandRunsOnSettersHost` exists to stop. The window is short; the fix is one call. Fix: call `host_may_run_feed` on the row `run` read and fail when false; a cycle test with a different setter.

### 🟠 C7

**C7. Low-Medium — `ingest_feed` stamps a client-supplied `created_by`.** `spacetime/module/src/feed_ingest.rs::ingest_feed`, twin `src/sync/memory_caller/feed.rs::apply_ingest_feed`. *Verified by the reviewer.* `store-split.allium: IdentitiesAreTheCallers` says a created task is stamped with the caller; `create_task` uses `caller_stamp`, `ingest_feed` writes the argument verbatim. Fix: `caller_stamp(ctx, created_by)`; twin; conformance case with a forged value; update `src/store/queries/mod.rs::ingest_feed_inner`'s "honestly empty" comment and its pinned test.

### 🟡 C8

**C8. Low (plausible) — a teardown serve that panics stays "served" for the life of the process.** `src/feed/requests.rs::serve_teardowns` (`join_logged` → `None` → `continue`), `::rows_to_serve`. *Verified by the reviewer.* The row stays running, the id stays in `served`, no later tick offers it; worktree and window leak until a restart. Fix: forget the batch's ids on a failed join, or expire `served` entries after the module's reclaim time.

### 🟡 C9

**C9. Low — grouped ingest adopts any sub-epic with a matching title.** `spacetime/module/src/feed_ingest.rs::ingest_grouped` vs `grouping.rs::find_or_create_repo_group` (title and `origin == repo-group`). *Verified by the reviewer.* A manual sub-epic named like a repo receives that repo's feed tasks, and its feed tasks fall under the stale sweep. Fix (spec line in `GroupedFeedUpsert`): match on origin too.

### 🟡 C10

**C10. Low (latent) — the twin's ingest `update_task` logs and continues on a missing row; the module aborts.** `src/sync/memory_caller/feed.rs` (`TablesIngest::update_task`) vs `spacetime/module/src/feed_ingest.rs` (`ReducerStore::update_task`). *Verified by the reviewer.* No path reaches it today. Fix: return `Result` from `IngestStore::update_task` and refuse in both.

## Decisions

### C9 — grouped ingest adopts any same-titled sub-epic

**Question:** Should grouped ingest adopt only repo-group sub-epics, as the role-routed path does?

**Options:** (a) Match title and `origin == repo-group`: a manual sub-epic named like a repo stops receiving feed tasks, and a separate repo group is created beside it (behaviour change for existing boards). (b) Keep adopting any same-titled sub-epic and write that into `GroupedFeedUpsert` — no behaviour change, the stale sweep keeps reaching manual sub-epics.

Ask the user with `AskUserQuestion` before implementing this finding. Do not pick an option yourself. If the user does not answer, leave the finding unimplemented and say so at wrap-up.

## Changes

| File | Change |
|------|--------|
| `docs/specs/feeds.allium` | FeedItemParse: empty/duplicate ids refused; GroupedFeedUpsert line |
| `src/feed/parse.rs, src/models/tasks.rs` | C5 |
| `src/feed/cycle.rs` | C6 setter check on the row run reads |
| `spacetime/module/src/feed_ingest.rs, src/sync/memory_caller/feed.rs` | C7 caller_stamp; C9; C10 Result from update_task; conformance |
| `src/feed/requests.rs` | C8 |
| `src/store/queries/mod.rs` | C7 comment and pinned test |

## Verification

- [ ] A failing test for each behaviour change before the code change
- [ ] `cargo fmt`, then the verify command from `task_search` (`./scripts/verify.sh`) green
