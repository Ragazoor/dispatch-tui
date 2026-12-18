# Codebase review — 18 December 2026

**andras 241dee40** (01a27917-7da7-7590-afb6-b826241dee40). Previous report [9 December](2026-12-09-codebase-review.md). Reviewed local `main` from `0d35df3f..7c560c9b`, 382 commits, no merges. The start is an ancestor. 308 commits touch `src`, `spacetime/module/src`, `plugin`, `scripts` or `tests`. **Start the next review at `7c560c9b`.**

## Executive summary

- A board orchestrator can send a live task to backlog and close its window. Resume can also adopt an unrelated window by name. Both paths need ownership checks before acting.
- The change allowing epic deletion with running agents exposed two ways to kill a surviving agent. A pinned pane can be respawned before a refused delete, and cleanup can still target a task moved out before commit.
- The UUID migration left numeric assumptions in restore, saved folds and board wake messages. In-memory probes reproduced two failures to reject invalid snapshots before writing.
- Reconnect handling improved on the original paths. New callers still turn an incomplete read into a missing orchestrator, a lost notification or an empty launch prompt.
- Of 39 findings from 9 December, 32 are fixed, three are moot under the current rules and four remain open. The three older carryovers are accounted for separately.

## Verification and method

`cargo test --no-fail-fast` on the unmodified checkout exited 0 with 8,604 passed, zero failed and two ignored (live Codex launch and the interactive editor). No `skipping` lines. The SpacetimeDB and tmux targets ran. `cargo clippy --all-targets -- -D warnings` exited 0. Rustc 1.99.1, with tmux, spacetime and sccache available.

Five mutation suites passed. `scripts/test-check-task-window-kills.sh` probes embedded kill commands and respawn, `test-check-warn-heads.sh` covers raw and braced messages and an empty production scan, `test-check-shell-fallbacks.sh` checks disguised success and command substitution, `test-check-statement-expects.sh` reintroduces broad exemptions, and `test-check-silent-revert.sh` restores earlier blobs. A pass here means the gate rejected the bad fixtures and accepted the controls.

An independent first-parent sweep compared each modified blob with the previous ten versions of that path across 4,915 path changes, with renames treated as delete/add. It also found the four known restores at `6fe65bdc` as a control. **37 matches in ten commits**, with no unexplained loss found.

| Commits | Why content returned |
|---|---|
| `3cd31938`, `3847fa34`, `36fae786` | Explicit reversal of the window counter and model changes, stale refusal classification moved to the client, then rules version 91 reused |
| `7d67c72d`, `5023b943`, `7b33d166`, `a2d4bc74`, `f32ed692` | Moved host filtering into reads, then retired host scoping and poll ownership under ADR 0007, including bindings and fixtures |
| `c967b815`, `2e944867` | Codex hooks removed the temporary unknown-activity path. The new confirmation restored an earlier keybinding count and snapshot |

## Status of 9 December

**32 of 39 fixed.** Status follows the current tree. A prior decision that explicitly permits the reported behavior counts as moot. Open items appear only here and in the filing notes.

| ID | Status | Evidence |
|---|---|---|
| B1 | Fixed | `e1105117` handles failure reports through the retry path |
| B2 | Fixed | `fe6b819f`, `fa796629` fence replaced connections and catch closes during install |
| B3 | Fixed | `16488a3b` waits for the claimed task, launch inputs and close reads |
| B4 | Fixed | `16488a3b`, `7deeb97a` type the epic orchestrator miss |
| B5 | Fixed | `16488a3b` forwards the epic Stop even on incomplete reads |
| B6 | Fixed | `16488a3b`, `7deeb97a` gate resource results and retrievals. `a1691115` specifies a drop mid-record |
| B7 | Open | Low. `src/mcp/handlers/hooks.rs:165` and `:318` still return successful empty pane lists during reseed. `observe` at `:510` reports hook failure. Decide whether to retain the last pane view and how often to warn |
| B8 | Fixed | `fc4736df`, `3847fa34` distinguish stale from unexpected refusals |
| B9 | Fixed | `3cd31938` removes the window from generic persist. A real retry still increments the counter |
| B10 | Moot | `3cd31938` intentionally keeps the refusal for an unreadable model, recorded in `tasks.allium` |
| B11 | Fixed | `ea1b00b9`, `e8e3fb45` guard the hide-list save on overlay close |
| B12 | Open | Low. `src/mcp/handlers/hooks.rs:437` `handle_pane_resume` still omits the unreadable-list refusal in `tasks/resume.rs:49`. Decide whether to align the two entry points |
| B13 | Fixed | `fa1cb357` tests absent, present and failed window queries |
| B14 | Fixed | `18e2f0a1`, `8e5ded3c` read the published snapshot after temp creation |
| B15 | Fixed | `0f9391fc` preserves the other locale categories |
| B16 | Fixed | `97debc25`, `2b7a477d` constrain board renaming and restoration |
| B17 | Fixed | `2c165419` marks a new restart window from the launcher |
| B18 | Fixed | `72c01be0`, `48df421c` exercise hang-up and burst draining |
| B19 | Fixed | `80bb8514`, `aef8caa1` scope signal cleanup to the owned pane and restore the cursor |
| B20 | Fixed | `b465c98a` tests both worker notices and retains the current notice |
| B21 | Fixed | `390daa94` preserves the exact file or directory row |
| B22 | Fixed | `e1105117` retries to the deadline |
| B23 | Fixed | `2dc5fc7a`, `5d87eeba` rotate in the board data directory |
| B24 | Fixed | `2f2e92c7` expands tmux detection |
| B25 | Fixed | `df44331b` expands macro and empty-scan coverage |
| B26 | Fixed | `b338b821` narrows the exception and extends the shell scan |
| B27 | Fixed | `fc46d015` documents the rename limit |
| B28 | Fixed | `04899612` isolates the last-holder check in a child process |
| B29 | Fixed | `72c01be0` moves the helper import into tests and surfaces read failures |
| C1 | Fixed | `2dc5fc7a` forwards the session cwd and tests the mod |
| C2 | Open | Low, timing dependent. `spacetime/module/src/agent_state.rs:581` ignores a busy change in review. `plugin/hooks/session-state.ts:22` remembers success and suppresses a retry. Decide between accepting review transitions and changing acknowledgement/reset semantics |
| C3 | Open | Low, timing dependent. `src/service/tasks/crud.rs:704` stamps receipt time. `src/models/agent_events.rs:346` treats a delayed tool report as newer than an interrupt. Decide which event orders should clear the raise |
| C4 | Fixed | `16488a3b` preserves the polling cache on an incomplete tick |
| C5 | Fixed | `dedd09c5` rejects empty and duplicate external IDs |
| C6 | Moot | `d2e3034c` checked the setter. `be838d0f` removed that policy with multi-user ownership |
| C7 | Fixed | `3154c611` stamps the caller |
| C8 | Fixed | `a393faf9` releases a panicked teardown for retry |
| C9 | Moot | `feeds.allium:2236` explicitly reuses a manual sub-epic by title and leaves its origin unchanged (`7e8c2e74`) |
| C10 | Fixed | `3154c611` rejects a missing update in both stores |

### Older carryovers

H4's remaining tracked diff cap landed in `f5b8496e` and `b771ff2b`. P3's broad lint exemptions graduated into `check-statement-expects.sh` in `386207f8`. H5 is moot. `RefreshAgentTreeCommitList` in `docs/specs/agent-tree.allium:2596` explicitly includes a selection pushed past the list limit in the fallback to the branch. This predates the original finding (`ecf87c45`).

## Findings

**32 new findings** span 5 High, 18 Medium and 9 Low. The four open items above are separate.

Line references are for `7c560c9b`. Verified means the control flow was checked in source. Plausible identifies a timing or environment assumption. The two restore probes and converter fixture ran against disposable data. No live board was modified.

### Protect running agents and open decisions

**R1 · High · Verified — A board status edit can close a live agent.** `src/mcp/handlers/orchestration.rs:158` `change_actor` encodes the board orchestrator as an agent. `spacetime/module/src/orchestrator_memory.rs:182` `check_orchestrator_move` checks only the epic prefix. This reopens Y2 (`76568dc4` → `0c63ad5d`). A board `task_update` to backlog passes and `tasks_epics.rs:1556` requests window teardown. Apply `change_record.rs:58` `is_orchestrator_actor` to the live-window check, retain epic identity validation, and run a conformance matrix for both orchestrators and an ordinary agent. See `OrchestratorMoveKeepsAWorkingAgent`.

**R2 · High · Verified — A board move can silently switch off an orchestrator.** `src/mcp/handlers/epics.rs:465–507` `handle_epic_update` and `src/store/mod.rs:729` `switches_a_move_turns_off` check a snapshot. A parent-only edit carries no board origin. Enable a switch on the destination after the check. `spacetime/module/src/tasks_epics.rs:1153` `patch_epic_row` now runs `orchestration.rs:446–471`, removing the moved switch and resolving its unanswered items. The reply lists no removals. The check added in `af786784` must run against committed inputs in the reducer. Preserve the board origin, refuse before mutation, mirror in memory and assert parent, switch and items survive. See `BoardOrchestratorToolsOnly`.

**R3 · High · Verified — A refused epic delete can kill a pinned agent.** `8b427a8a` permits deletion with running agents. `src/tui/update/epics.rs:309,371,496` `handle_delete_epic` and `split_teardowns` defer only Cleanup. `src/tui/update/split_pane.rs:313` `maybe_respawn_split_pane` clears the pin and queues RespawnPane ahead of Delete. `selection.rs:363–385` does the same for batches. `src/runtime/split.rs:209` and `src/dispatch/split_panes.rs:176` replace the pane process even if the store then refuses. `docs/specs/epics.allium:475–495` says both “only once the delete has gone through” and “before the DB call”. Resolve the ordering conflict, preferably deferring unpin and respawn until commit. Test refusal in both paths with a pinned live task.

**R4 · High · Verified — Successful deletion can tear down a surviving task.** `src/tui/update/epics.rs:338` `teardown_epic_subtree` saves the displayed targets. Move a running task out via MCP before the reducer runs. `spacetime/module/src/tasks_epics.rs:1452` `delete_epic_subtree` deletes only current members. `src/runtime/epics.rs:47` `exec_delete_epic` and `src/runtime/tasks.rs:639` `exec_batch_delete` still submit the old window and worktree for cleanup. The opposite race strands resources. Bind cleanup to the committed targets, either with reducer-owned teardown rows or by refusing a changed target set including windows and worktrees. Exercise moves in both directions for single and batch deletion.

**R5 · High · Verified — A same-name window can be mistaken for the agent.** `20a8387f` → `4bd0311d`. `src/dispatch/agents.rs:1070` `resume_agent_with_message` reports reattachment before checking pane ownership. An unrelated window using the detached agent's name consumes the resume, drops any supplied message and becomes the running task's window at `src/tui/update/agent.rs:725` `handle_resumed`. Later `src/dispatch/split_panes.rs:152` `kill_task_window` can kill that window. `ResumeTask` in `dispatch.allium:1096` uses a name check. Decide the legacy window policy and require unique task ownership for reattachment. Include wrong-owner, missing-owner and duplicate-name tests.

### Launch and delivery

**R6 · Medium · Verified — Resume can continue another conversation.** `src/dispatch/agents.rs:1087,1156` `resume_agent_with_message` accepts any Claude history for the worktree and launches `--continue`. A newer unrelated conversation or an already-used replacement harness can inherit the previous Dispatch UUID. `plugin/hooks/scripts/hook-common.sh:57` `bind_conversation` rejects the new binding after launch, leaving messages addressed to the old conversation. Prefer explicit resume of the bound token as in `src/dispatch/orchestrator.rs:375`. Check the harness before opening a window. Specify the policy for old unbound sessions under `IdentifyConversation`.

**R7 · Medium · Verified — A partial Codex scan can look unique.** `src/dispatch/codex.rs:222,298,344` `resume_thread`, `rollouts` and `session_meta` discard discovery and read errors. With no marker, one readable rollout and another inaccessible one in the same worktree, the first is accepted as the only candidate. Propagate uncertainty when uniqueness is required. Test unreadable and malformed files alongside a valid rollout and retain the reviewer/child exclusions in `ResumeNeedsASessionOfTheModelsHarness`.

**R8 · Medium · Verified — Reconnect ends delivery tracking.** `src/mcp/handlers/message.rs:331` `watch_handoff` and `src/runtime/orchestrator_runner.rs:297` `watch_wake` supply a Boolean to `src/service/tasks/message.rs:71,88` `WaitingMessage::arrive` and `orchestrator_is_live`. A cleared subscription looks like exit. The watch reports unconfirmed delivery and stops, so a later interrupt can leave the line queued. Represent incomplete liveness separately, keep tracking the same UUID and test drop, reseed, then interruption for both recipients. Preserve intentional retirement in `7c560c9b`.

**R9 · Medium · Verified — Two equal queued messages share one acknowledgement.** `src/codex_server.rs:197` `outcome` knows the submission ID but returns only Waiting. `src/service/tasks/message.rs:43–81` `WaitingMessage::arrive` matches text. Two identical sends before a turn both match its first occurrence. Interrupt that turn and the second loses its watcher. Removal without a turn is also checked only after an interrupt. Track each submission and consume distinct rollout occurrences. Simulate duplicate sends, non-interrupt removal and the gap between leaving the queue and starting a turn. See `WaitingMessageSurvivesAnInterrupt`.

**R10 · Medium · Plausible — The return address can change while a send waits.** `src/mcp/identity.rs:38` `resolve` reduces the authenticated session to a task or name. `src/mcp/handlers/message.rs:245` `sender` looks up the current session later. A fresh launch between these reads can direct the reply to a successor. A cleared read can omit the address. Preserve the caller's original UUID, revalidate it before delivery and test replacement while a send waits for the recipient lock. See `RequireExactAddress`.

### Orchestrator lifecycle and reads

**R11 · Medium · Verified — The last reference to a switched-off window is lost on failure.** `src/runtime/orchestrator_runner.rs:519,1029` `tick_at` replaces `seen_here` before `apply` processes CloseGone. After a single failed tmux lookup or close, the next tick has no window to retry. Keep an ownership-qualified pending close until absence is confirmed. Test failure then success, including a replacement owner between ticks. See `EndOrchestratorSession`.

**R12 · Medium · Verified — A restart drops an active visit.** `9bd522c1` plus `1719ff48`. `src/runtime/orchestrator_runner.rs:591,997,1108` `keep_visits` retains a manually opened resting session. `start_and_select` replaces its wake state on restart. Without another open request on that tick, the next tick can close the selected window. Preserve only the visit across a successful deliberate restart. Test selected, away and expired visits.

**R13 · Medium · Verified — A board Stop can reach the epic reducer.** B5's fix (`16488a3b`) did not extend to the new board role. `src/store/queries/orchestrators.rs:122–141` `board_orchestrator_named` answers absent from cleared rows. `src/mcp/handlers/hooks.rs:109–131` `observe_orchestrator` routes any miss or decode error to the epic path. The board loses its turn stamp and down-item recovery. `src/mcp/handlers/dispatch.rs:1533` `board_orchestrator_gate` and `orchestrator_memory.rs:734,1286` also risk false misses on board, note or approval reads. Use typed complete reads, route Stop by a known role or resolve inside one reducer, and extend the incomplete-row tests to every role. ADR 0003 requires a mechanical guard on new keyed misses.

**R14 · Medium · Plausible — Reconnect can strip a fresh launch of its instructions.** `src/runtime/orchestrator_runner.rs:1195,1258–1298` `prompt` and `memory` reread marks, notes, open items, logs and repository paths after the tick and session write. A reseed then can omit repository rules and existing decisions. `src/runtime/orchestrator_runner/board.rs:414,476` `board_prompt` and `board_candidates` can similarly lose candidates. Gather inputs under one complete seeding before starting, defer if incomplete and inject a disconnect between tick and launch. See `EnoughForAFreshStart`.

### Rule changes and the Decisions pane

**R15 · Medium · Verified — An approved file edit can disappear or run twice.** `src/mcp/handlers/orchestrator_memory.rs:1286–1326` `handle_rule_write` checks the approval, writes, then resolves the item. A failed resolve leaves the append replayable. Two approved appends in `src/dispatch/orchestrator_rules.rs:289–307` `write_rule` can also read the same old file and overwrite one another. Serialize the whole update and record enough per-item state to recover a failure between publication and resolution. Test one approval submitted twice, independent concurrent edits and a failed resolution. See `WriteNeedsTheOperatorsAnswer`.

**R16 · Low · Verified — Approval and replacement disagree about whitespace.** `src/mcp/handlers/orchestrator_memory.rs:1379` `approved` compares trimmed change text. `src/dispatch/orchestrator_rules.rs:225` `changed_text` preserves trailing spaces. Approval to replace `on` with `off` in `online` also permits `off `, yielding `off line`. Represent significant final whitespace unambiguously through approval and write, or reject such inputs consistently. Test both replacement and removal.

**R17 · Low · Verified — Overlapping matches pass the uniqueness check.** `src/dispatch/orchestrator_rules.rs:263` `changed_text` uses non-overlapping `match_indices`. Searching for `--` in `---` admits either position but reports one. Test a second match starting one character after the first start, including UTF-8 boundaries. See `RuleWriteLandsInTheNamedFile`.

**R18 · Low · Verified — A second answer overwrites the first answer's pending state.** `src/decisions.rs:135–163` `DecisionsSection::send` and `replied` share a single pending ID and destination. Send A, move to B, send B, then return to A before the first reply. Enter can resubmit A, and A's reply can use B's target. `src/agent_tree/epic_pane.rs:93` `AnswerRequests` queues both. Preserve per-item pending targets or permit only one outstanding send. Test A, B, A against `SendAnswer` and `AnswerTaken`.

### UUID conversion, restore and operator output

**R19 · Medium · Verified by probe — Restore overlooks archived statuses.** After `33992eb3`, `src/spacetime/restore.rs:192–198` `archived_rows_refusal` still extracts integer IDs. In separate complete 26-table snapshots with a UUIDv7 task or epic whose status was `archived`, `restore` returned success and wrote the row to `MemoryStore::matching`. The live seed validators can refuse later, after sequence advancement or earlier writes. Collect validated string IDs and assert `ArchivedRowsPresent` with no writes or burns for both tables. This concerns retired statuses in live tables, distinct from valid history in `archived_tasks`.

**R20 · Medium · Verified by probe — A missing UUID field passes preflight.** `src/spacetime/snapshot.rs:742` `Snapshot::completeness_refusal` iterates only present fields. Keep `id` in the declared columns and omit it in a task or epic row. Both matched memory restores succeeded. The real encoder at `src/spacetime/cli_store.rs:182` rejects the row after mutation can begin. Check required UUID column presence per row before restore and import. Test omissions alongside explicit null sentinels, plus an untouched target and unchanged counters. See `NothingIsWrittenBeforeTheChecksPass`.

**R21 · Medium · Verified schema mismatch — The numeric converter has drifted from its loader.** `scripts/uuid_cutover.py:129,213,240,304` `convert` reads the pinned `1a8abf7d` shape but `build_loader` copies the current module. `spacetime/module/src/tables.rs:157,239,242,931,993` now includes Code Mode, model default, lifetime and restart fields absent from that source. Even if insertion supplies defaults, `verify` compares different row shapes. Stamping current rules before loading can also skip ordinary upgrade backfills. Pin a compatible intermediate destination and then apply upgrades, or explicitly migrate fields and backfills. Rehearse on populated fixtures including a repo group and next-step item. This affects future conversions from the numeric version. No live cutover was attempted.

**R22 · Medium · Verified by fixture — Valid historical links block numeric conversion.** `scripts/uuid_cutover.py:125–165` `convert.ref` rejects both a completed feed teardown and a retained waiting item naming removed task 42 in a fixture with epic 2 and no task 42. A feed sweep can remove a task without archiving it, and `DeletedTaskLeavesItsItemsOpen` keeps its questions. Extend the shared history mapping specifically to those historical references. Test that they share a UUID and a broken live link still fails.

**R23 · Low · Verified by fixture — The converter loses saved epic folds.** `scripts/uuid_cutover.py:207` `convert` rewrites hidden epics but leaves `collapsed_epics` unchanged. Both `running/active/7` and the older `running/7` still named 7 after epic 7 acquired its new key. `src/tui/types/fold.rs:163,187` `EpicFoldState` reads the old number as an unrelated ID. Translate both forms, preserve the explicit handling of deleted epics and agree on a canonical persisted representation that still reads existing UUID-bit decimals.

**R24 · Medium · Verified — Board wake messages contain unusable addresses.** `src/runtime/orchestrator_runner/board/wake.rs:128–146` `board_events` prints raw `u128` values for down, summary, ready and working-again events. The test at `:389` expects digits. Pasting the value into the suggested search fails `src/models/ids.rs:22`. Format the typed keys. Round-trip each wake through the UUID parser, leaving waiting-item numbers numeric.

**R25 · Low · Verified — Several reducer refusals also print decimal keys.** `spacetime/module/src/board_switch.rs:176,186` `check_board_switch_off`, `orchestrator_memory.rs:286` `check_orchestrator_trouble`, `bookmark.rs:73` `write_bookmark` and `session_request.rs:213–236` `validate_wrap_up_request` and `validate_no_open_session_request` can direct the reader to a task or epic that no MCP call accepts by that spelling. Format the public text with `Uuid::from_u128` and add refusal tests without changing internal keys.

**R26 · Low · Verified — Trajectory readers cannot distinguish two schemas.** `src/mcp/trajectory.rs:20,103,173` `append_entry` emits a UUID string under the same `1.0.0` as integer IDs. `docs/specs/observability.allium:67,126` still specifies Integer. Decide the version boundary and old-file reader policy. Update the schema and test both retained numeric files and new UUID entries.

**R27 · Low · Verified — Tool guidance contradicts supported operations.** `src/mcp/handlers/dispatch.rs:703,925,999` `mcp_tools!` misses board rule reads, the keeps-dying resolution exception and Codex resume. `src/mcp/handlers/orchestration.rs:222` `task_lines` ends with an empty “on” after host removal. `src/mcp/handlers/message.rs:134` promises a reply prefix beginning with a UUID, while the actual header starts with a label. Align tools/list and replies with routing, including callers without a reply address. Test the public strings.

### Store behavior and test parity

**R28 · Medium · Verified, decision needed — A lifetime edit can bypass an explicit close.** `src/mcp/handlers/epics.rs:524` `board_orchestrator_refusal` checks only explicit Done. On a backlog epic with finished children and an open item, a board edit setting only `ephemeral=true` reaches `spacetime/module/src/tasks_epics.rs:1131,1156` `patch_epic_row`. `support.rs:90` `recalculated_status` can close it without a logged reason. Resolve `BoardOrchestratorClosesEpic` against `UpdateEpicViaMcp`. Either require the guarded close in this case or specify and test the automatic exception.

**R29 · Medium · Verified, decision needed — Bookmark identity rules disagree.** `docs/specs/tasks.allium:1828` `SetBookmark` requires the caller's subscriber identity. `spacetime/module/src/bookmark.rs:55` `write_bookmark` and `src/sync/memory_caller/bookmark.rs:68` accept another nonempty subscriber, and `tests/memory_caller_conformance/bookmarks.rs:148–168` explicitly requires success. Decide whether ADR 0007 permits this. Align direct and task-update writes, tests and spec. Per-subscriber reads still make a wrong-key write invisible to the caller.

**R30 · Medium · Verified — A combined memory edit erases a closing run.** `src/sync/memory_caller/grouping.rs:295,317` `apply_edit_epic` saves a switch update before applying the fields. Change max parallel and enable ephemeral together on an orchestrated epic with finished children. `src/sync/memory_caller/tasks_epics.rs:177` `recalculate_one` sets `last_closed_at` and `closing_pending`, then the stale switch replaces both. `spacetime/module/src/tasks_epics.rs:1055` `edit_epic` computes the switch after the fields. Stage the complete edit atomically in that order. Compare both stamps and rollback in conformance.

**R31 · Low · Verified — Rank overflow leaves a stray group in memory.** `src/sync/memory_caller/tasks_epics.rs:300–331` `apply_create_task` routes before the last fallible write. With the largest rank one below `i64::MAX`, `grouping.rs:45` creates a group at MAX, then `creation_rank` at `tasks_epics.rs:944` rejects the unranked task. The live reducer rolls back the group. Stage grouped creation through `whole_or_nothing` and test the complete state after refusal.

**R32 · Low · Verified — The board read contract omits four required traits.** `docs/invariants.md:19` lists three supertraits. A test double built to that description lacks work packages, both request types and row completeness required by `src/store/board_reads.rs:73` `BoardReads`. Update the description to point at the authoritative trait and distinguish its own methods from inherited reads.

## Hotspots and agent context

60-day changes ending at `7c560c9b` from `git log --since=60.days --format= --name-only 7c560c9b -- src spacetime/module/src`. Counts follow paths, so the former runner name remains in the list. Lines are measured at the reviewed tip.

| Path | Changes | Lines | Added / removed in range |
|---|---:|---:|---:|
| src/spacetime/module.wasm.source-hash |244|1|1 / 1|
| src/spacetime/module.wasm |229|binary|binary|
| src/store/mod.rs |140|2132|305 / 243|
| spacetime/module/src/rules.rs |135|1097|209 / 84|
| src/sync/rules_gate.rs |114|153|1 / 1|
| src/mcp/handlers/dispatch.rs |113|1809|411 / 113|
| src/runtime/mod.rs |104|1586|142 / 187|
| src/sync/rows.rs |95|2151|252 / 311|
| src/sync/memory_caller/mod.rs |85|1277|199 / 216|
| spacetime/module/src/tasks_epics.rs |83|1587|276 / 246|
| src/sync/writes.rs |76|892|132 / 188|
| src/runtime/tasks.rs |76|1794|133 / 455|
| src/runtime/orchestrator_host.rs |74|moved|0 / 2981|
| src/sync/memory_caller/tasks_epics.rs |73|957|129 / 183|
| src/sync/sdk_connector/callers.rs |72|1777|306 / 272|
| src/tui/mod.rs |68|1016|22 / 94|
| src/mcp/handlers/tests/mod.rs |66|2181|147 / 38|
| src/store/tests/over_sync/writes.rs |63|1377|211 / 230|
| src/mcp/handlers/hooks.rs |63|728|177 / 51|
| src/mcp/handlers/tasks/mod.rs |62|1130|38 / 13|

Since 9 December, hooks and transport-write tests entered. `c1f78d31` moved the old host into `src/runtime/orchestrator_runner.rs` (4,405 lines including tests). The MCP registry gained 298 lines. Runtime tasks lost 322. The five large active paths checked through changes and current control flow were store/mod, sync/rows, MCP dispatch, runtime tasks and the renamed runner.

| File | Words on 9 Dec | Words on 18 Dec |
|---|---:|---:|
| AGENTS.md (formerly CLAUDE.md) |2551|2672|
| docs/architecture.md |3417|3404|
| docs/conventions.md |18557|18885|
| docs/how-to.md |2816|2814|
| docs/invariants.md |1497|1500|
| docs/mcp-tool-design.md |1467|1500|
| docs/mcp.md |2929|3326|
| docs/module-map.md |5362|5606|
| docs/reference.md |13301|14647|
| docs/testing.md |13222|14193|
| docs/uuid-cutover.md |—|1554|
| **Total** | **65119** | **70101** |

The 7.7% rise includes the cutover guide. Five checks of `docs/invariants.md` found the MCP read boundary (`src/mcp/mod.rs:109`), sole dispatch and session serve sites (`src/runtime/dispatch_reactor.rs:67` and `session_reactor.rs:91`), and the layering and no-SQLite tests (`tests/module_layering.rs:160` and `tests/no_legacy_database.rs:389`) intact. The extra board-read check found R32. After the review cutoff, `9a371398` removed the stale `SubscriptionBoardReads` pointer from AGENTS.md and moved setup guidance into docs/testing.md. The figures above stay at the reviewed commit. Conventional commit subjects, the pinned toolchain and production unwrap/expect restrictions already have enforcement in the commit hook, toolchain check and Clippy gate respectively. Retain the operational guidance on running them.

## Standing items

- B7 and B12 remain pane decisions. C2 and C3 remain hook-ordering decisions. No open task covered them at filing. H5 and C9 already have explicit rules.
- Sibling paths again missed a guard. Graduate the Y2 regression into a role-by-status conformance matrix (R1), and the incomplete-read family into disconnect tests covering new roles, launches and queue watches (R8, R13, R14).
- The five gate suites caught their original mutations. Keep testing new variants as checks evolve. No new gate finding this round.

## Filed work

Michiko confirmed 11 ready tasks under **Dispatch → Code Review: 2026-12-18** (`01a288e1-0d28-7000-8000-00006338506f`). The plans cover all 32 new findings and the four open ones. H5 and C9 need no work. Each plan lists the decisions to settle before coding. Review shared edits together, especially packages 1 and 10 (store updates), 4 and 5 (runner), and 6, 7 and 11 (MCP handlers).

| Agent and suffix | Plan | Highest severity | Findings | Task UUID |
|---|---|---|---|---|
| gavril `7d79e068` | [Board orchestrator authority](review-2026-12-18/wp-01-board-authority.md) | High | R1, R2, R28 | `01a288e3-3b6b-7000-8000-00007d79e068` |
| andres `62067697` | [Epic deletion](review-2026-12-18/wp-02-epic-deletion.md) | High | R3, R4 | `01a288e3-4e3e-7000-8000-000062067697` |
| shiori `07b14f2a` | [Task resume](review-2026-12-18/wp-03-task-resume.md) | High | R5, R6, R7 | `01a288e3-4f10-7000-8000-000007b14f2a` |
| bettina `56811a5a` | [Message delivery](review-2026-12-18/wp-04-message-delivery.md) | Medium | R8, R9, R10 | `01a288e3-4ff0-7000-8000-000056811a5a` |
| kanako `15347cab` | [Orchestrator lifecycle](review-2026-12-18/wp-05-orchestrator-lifecycle.md) | Medium | R11, R12, R14, R24 | `01a288e3-50bb-7000-8000-000015347cab` |
| bilal `5edde778` | [Store reads and panes](review-2026-12-18/wp-06-store-reads.md) | Medium | R13, B7, B12 | `01a288e3-5183-7000-8000-00005edde778` |
| birgit `7cf23dba` | [Approved rule edits](review-2026-12-18/wp-07-approved-rules.md) | Medium | R15, R16, R17 | `01a288e3-525a-7000-8000-00007cf23dba` |
| birte `5338ff91` | [Snapshot restore](review-2026-12-18/wp-08-snapshot-restore.md) | Medium | R19, R20 | `01a288e3-5335-7000-8000-00005338ff91` |
| bohdan `63fde7cf` | [Numeric cutover](review-2026-12-18/wp-09-numeric-cutover.md) | Medium | R21, R22, R23 | `01a288e3-5404-7000-8000-000063fde7cf` |
| bolat `2ff555dd` | [Store parity and diagnostics](review-2026-12-18/wp-10-store-parity.md) | Medium | R25, R29, R30, R31 | `01a288e3-54bf-7000-8000-00002ff555dd` |
| kolja `60243bd4` | [Cleanups](review-2026-12-18/wp-11-cleanups.md) | Low | R18, R26, R27, R32, C2, C3 | `01a288e3-55ab-7000-8000-000060243bd4` |

## Areas read

The 308 code-path commits were enumerated by path and scanned through per-commit diffs. The overlapping reviews covered 157 runtime, dispatch, process, startup and tmux commits, 120 MCP and service commits and 86 module, memory and conformance commits. I reviewed the remaining paths through filtered changes, including removed refactor guards, and followed the findings through current code. This was a targeted audit. Test-only patches, generated files, large literal changes, retired host plumbing, mechanical UUID substitutions and some intermediate versions received lighter review. No live operator session, destructive scenario or real cutover was exercised.

- Fresh areas read in full were `src/host_file/mod.rs` (machine field removal, credential preservation, lock and first-run paths), `src/spacetime/restore.rs` (R19–R20) and `src/decisions.rs` (R18).
- Additional production reads included `src/dispatch/codex.rs` and `orchestrator_rules.rs`, `src/codex_server.rs`, `src/claude_inbox.rs`, `src/runtime/budget.rs`, `src/mcp/handlers/message.rs` and `src/service/tasks/message.rs`. The module review traced orchestration, bookmark, identity, grouping, task and epic writes through the memory implementation and selected conformance tests.
- Next candidates include `src/editor` and `src/setup`. Neither received a full read this round.
