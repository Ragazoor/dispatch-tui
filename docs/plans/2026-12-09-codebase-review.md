# Codebase review — 2026-12-09

Task #99804 (aglae). Follows `docs/plans/2026-12-05-codebase-review.md` (task #99781).

**Range.** `577af68d..0d35df3f` on `main`, 128 commits (no merges; 111 touch `src`, `spacetime/module/src`, `plugin`, `scripts` or `tests`). `577af68d` is on `main`, so no rebase mapping was needed. **The next run starts at `0d35df3f`.**

Main themes: the ten 2026-12-05 work packages (epic #69739, all done and archived); session-state reporting from a Claude Code mod and the interrupt raise (`34eb7758`, `c25e6beb`); the terminal hang-up exit (`cefd1d44`..`3143253d`); the window-launch counter for crash reports (`c063444b`, `80f696d9`); the git C locale (`68b9493c`); the approved-review hold in feeds (`0391a115`).

**How.** Ninth run of `.claude/skills/repo-health-review`. Nine read-only reviewers. The 111 code commits were split by path with none left over (checked by script): (G1) dispatch and session reports, sync, runtime reads; (G2) MCP and service reads on incomplete rows; (G3) terminal, board exit and window mark; (G4) module, twin and conformance, plus the module path across the whole range; (G5) agent tree; (G6) orchestrator summary and inbox, agent health, hidden epics, feed commits; (G7) panic trace, lints and cleanups; (G8) gates, harness, verify slots and hooks, with mutation tests; (G9) the fresh area `src/feed/`. I re-read the code behind every Medium finding, ran the gates and the revert sweep, and checked the invariants sample.

**Gates (on `0d35df3f`; rustc 1.99.1 via rustup, equal to the pin; `tmux`, `spacetime` and `sccache` on `PATH`).**
- `cargo test --no-fail-fast`: **green**, 8,206 passed, 0 failed, 1 ignored, no `skipping` lines.
- `cargo clippy --all-targets -- -D warnings`: **green**.
- `scripts/gates.sh --check`: **green** (exit 0).

**Silent-revert sweep** (every commit, every modified file, blob equal to one 2–10 versions back but not the parent's): **0 hits**. The script was checked on `6fe65bdc`, where it finds the four known Y1 restores. The deleted lines of every refactor and style commit were read (§6); none removed a guard. One commit removed tests on a false claim (B13).

**Confidence key.** *Verified*: I re-read it in the code. *Verified by the reviewer*: a reviewer re-read it at `0d35df3f`, I did not. *Plausible*: the path exists, but the outcome depends on timing or environment.

## 1. Executive summary

- **The 2026-12-05 round landed almost in full: 41 of 48 fixed**, 5 partly, 1 open (H5, no commit), 1 moot by decision (A19). All ten tasks of epic #69739 are done and each left commits on `main`.
- **"Absent rows read as an answer" survives in sibling paths (B3–B7, C4).** A21's fix gated MCP tool entry and typed the service misses. Orchestrator tools, the orchestrator Stop hook, the serve paths' later reads and the feed runner still read a miss on unseeded rows as "not there". This class has now appeared in two runs, so the deliverable is a structural check, not more one-off fixes (decision D16).
- **A1's fix covers the success reports only (B1, Medium).** A failure report refused during a reconnect is logged and dropped, so a rebase conflict reads as "deadline passed".
- **Feeds, the fresh area, have three Medium gaps:** the runner stops polling after a reconnect (C4), an empty or repeated `external_id` is accepted (C5), and the cycle does not re-check who set the command it runs (C6).
- **Two fixes in range introduced new risk:** closing the filter overlay overwrites an unreadable hide-list and restarts the orchestrators W2 meant to hold (B11), and `2a499ada` deleted the only tests of the tick's window check on a false claim (B13).

## 2. Status of the 2026-12-05 findings

| # | Finding | Status | Where |
|---|---|---|---|
| A1 | Refused report kills a launched agent | **Partly fixed** | 227196c9, b3b26826, badd7384: dispatched and done reports wait through a reconnect; failure reports (B1), the resend budget (B22) and later reads (B3) do not |
| A2 | Refactor removed the pre-wiring exit check | Fixed | 856bc895, ba4869ae, 51b3387f, c6112d2f (`wire_tmux_unless_exiting` holds the slot lock across check and wiring) |
| A3 | Unlistable panes leave a TUI window the next launch kills | Fixed (D12) | 037d54c5, 420bae91, 2f3b22b5, 8eefa4f2 (`retire_board_window_with` needs the board mark); residues B16, B17 |
| A4 | Held summary ask ends the orchestrator | Fixed | 02fb4df9 |
| A5 | Rows stay seeded after a drop | Fixed | 45ef2126; new race: B2 |
| A6 | Reorder writes stale status | Fixed | cd1c89e1, 1cce2a9d (`PersistFields::reordering`) |
| A7 | Crash decided twice, two calls | Fixed | 5388c93d, 46ad5637, c063444b, 4ab85773; residues B8, B9 |
| A8 | Epic refresh ignores completeness | Fixed | 442a974a (`read_whole`) |
| A9 | Old `task_changes` never trimmed | Fixed | ceb7c410, 4b598ff5 (one-off trim at rules 87) |
| A10 | Twin delete half-writes | Fixed | ceb7c410, 4b598ff5 (`whole_or_nothing`) |
| A11 | Undecodable wake rows not held | Fixed | 00261705 |
| A12 | Silent-revert check accepts one of several commits | Fixed | a07b5a55 (mutation caught) |
| A13 | `call_as`/`sql_as` no retry; refusal tests too loose | Fixed | 372caa92 |
| A14 | `check-warn-heads.sh` empty-scan | Fixed | f701d028; residue B25 |
| A15 | Shell-fallback gate misses variants | Fixed | 926b3243, 582027ae; residue B26 |
| A16 | Kill gate misses pointer and abbreviations | Fixed | 578402c1; residue B24 |
| A17 | Hook "no task" line unseen | Fixed | ae832894 (`hooks.log`); residue B23 |
| A18 | `git::abort` drops its result | Fixed | 09bf2c82, 2b63b55a, 7dfd0c48 |
| A19 | Racing launches stop an adopted store | Moot (by decision) | d97d7b81 writes the accepted gap into `startup.allium: StopTheManagedStoreWhenStartupAborts` |
| A20 | Exit 128 read as "not a repository" | Fixed | 07b05acc, 68b9493c; side effect B15 |
| A21 | MCP reads answer from empty rows | **Partly fixed** | 0374299b, b8de49af, 73462565, 67945a83, bfedb694, 3c09fec0, a2cccec8, a52e38b3, 97603e6e; siblings B4–B7 |
| A22 | Stored-`~` schedule error every tick | Fixed | 0cb49bd2 |
| A23 | Status-line race; corrupt snapshot overwritten | **Partly fixed** | 3ed4fd61 (newer kept, corrupt kept); read-then-rename race open and widened (B14) |
| W1 | Unknown model holds orchestrators | Fixed | ceb7c410 (refused on write, twin, conformance); rows stored before it are left on purpose (the board validated models before, so none are expected); phoenix residue B10 |
| W2 | Malformed hide-list unhides everything | Fixed | dfb76583, 177160e7; new risk B11, sibling B12 |
| W3 | Hide prompt clears the selection | Fixed | b28e4279 |
| W4 | Hidden epic says "no open work" | Fixed | dfb76583 (`report_not_started`) |
| W5 | Verify slots per caller, unbounded wait | Fixed | 1858fa00, 235c932b (waiters still unordered) |
| W6 | Poisoned `Once`, server restarts | Fixed | b1db7942; its test is loose (B28) |
| W7 | Bindings lint shares `Cargo.lock` | Fixed | 5242365c, 9ebaf1cd |
| P1 | Panic leaves no trace | Fixed | 64089fe0, 1f6fedde, 4018977b (`app_log::log_panics`, `join_logged`) |
| P2 | `kill_process_group` drops failures | Fixed | 4f1b212f |
| P3 | Lint sidestepped, allows unpoliced | **Partly fixed** | d2723d2c, 8e5e6720: every exemption a reasoned `#[expect]`, `map_or` banned; 48 still on `fn`/`impl` lines |
| P4 | Allow reasons claim less than dropped | Fixed | f7bb23be, 1f6fedde, 4018977b |
| P5 | Test exemption uneven | Fixed | afd0b131, d2723d2c |
| H1 | Failed content mark kills the editor | Fixed | 50b808f1 |
| H2 | Diff pane stale on same line counts | Fixed (D14) | f1215560 |
| H3 | File replaced by directory hides a change | Fixed | 275c0e33, 076e48aa; residue B21 |
| H4 | Diff cap after the whole output | **Partly fixed** | d5efc9f3 (untracked files refused before git reads them; a large tracked diff is still read whole) |
| H5 | Selected commit falls back past 50 | **Open** | no commit; `src/agent_tree/state.rs::adopt_commit_list` unchanged |
| H6 | Tree killed by tmux orphans its diff pane | Fixed | cd4e7bf7, 076e48aa; race B19 |
| H7 | Dead poller freezes silently | Fixed | 8b9c277e; untested paths B20 |
| H8 | Unparseable window name hides agents | Fixed | 5e1fda37 |
| H9 | Startup source and open-set writes not retried | Fixed | 7f44afc3, cd4e7bf7 |
| H10 | module-map open-set claim | Fixed | c17cdabc |
| O4 | Inbox timeout counts as delivered | Fixed | 02fb4df9 (`NoAnswer`) |
| O6 | Ready key clears an agent's mark | Fixed (D15, spec line) | 02fb4df9 (`tasks.allium: ClearReadyMark`) |
| Z5 | Seed normalisers leave no trace | Fixed | ceb7c410 (store log only) |

Yield: **41 of 48 fixed**. Partly: A1, A21, A23, P3, H4. Open: H5. Moot: A19.

Regression chains: A1 fix (227196c9) → B1, B22; A5 fix (45ef2126) → B2; `b3b26826` → B3; A21 fix (a2cccec8) → B4; A21 class → B5, B6, B7, C4; A7 fix (5388c93d, 4ab85773) → B8; `c063444b` → B9; W1 fix (ceb7c410) → B10; W2 fix (dfb76583) → B11, B12; `2a499ada` → B13; A23 fix (3ed4fd61) → `7dfd0c48` → B14; `68b9493c` → B15; A3 fix (037d54c5) → B16, B17; H6 fix (076e48aa) → B19; H7 fix (8b9c277e) → B20; H3 fix (275c0e33) → B21; A17 fix (ae832894) → B23; A14/A15/A16 fixes → B24–B26; W6 fix (b1db7942) → B28; `c25e6beb` → `acd4457b` → C1, C2; `34eb7758` → `acd4457b` → C3.

## 3. Findings

Every module finding with a twin counterpart must be mirrored in `src/sync/memory_caller/` and covered in `tests/memory_caller_conformance/`. Ids use B and C, which none of the last four reports used.

### 3.1 Reads and reports during a reconnect

**B1. Medium — a failure report refused during a reconnect is logged and dropped; a rebase conflict is lost.** `src/service/tasks/session.rs::report_session_failure`, `src/service/tasks/dispatch.rs::report_failure` (one call, `Err` arm only logs). *Verified.* Chain: A1 fix (227196c9) routed only the dispatched and done reports through `send_report`. A wrap-up rebase hits a conflict and reports `SessionFailure::Conflict` while the store reconnects; the send is refused with `NotConnected`; the module never sets the Conflict sub-status, and the row ends later as a plain "deadline passed". The dispatch failure leaves the claim held until the backstop. Fix (spec first): widen `ALocallyRefusedReportWaitsForTheStore` to every host report; route both failure reports through `send_report` (a repeated failure report is answered `false` by the module). Test: a Conflict report refused once, then accepted, records Conflict.

**B2. Medium (plausible) — the disconnect callback of a replaced connection unseeds the new connection's rows.** `src/sync/sdk_connector/connect.rs::open_connection` (the `on_disconnect` closure calls `connection_dropped` with no generation check); `src/sync/sdk_connector/mod.rs` `disconnect`/`abandon` do not wait on `closed`. *Verified* (closure); timing *Plausible*. Chain: A5 fix (45ef2126) made the callback unseed. If the old connection's callback lands after the new subscription applied, every write is refused as not connected, the board shows incomplete rows, and the next step reconnects again for nothing. `SubscriptionWatch::errored` already checks `is_current`. Fix: capture the generation in the closure and ignore a stale callback, or wait on `closed` in `disconnect`/`abandon` before clearing. Test: fire the old closure after the new seeding; rows stay seeded.

**B3. Medium (plausible) — serve paths' reads after the claim still read a miss on incomplete rows as an answer.** `src/service/tasks/session.rs::close_pr_of_exit` (`get_task` → `None` → return), `src/dispatch/agents.rs::prepare_inputs` (missing setting → default review command; missing epic → no epic context), `src/service/tasks/dispatch.rs::launch_given_up`. *Verified* (`close_pr_of_exit`); the other two *Verified by the reviewer*. Chain: `b3b26826` fixed only `read_claimed_task`. A reconnect between teardown and `close_pr_of_exit` skips `gh pr close` silently, leaving a Done task with an open PR; one before `prepare_inputs` launches an agent without its epic context. Fix: read through the same wait, or under `read_whole`, and fail or wait on incomplete rows. Part of D16.

**B4. Medium — orchestrator tools answer "no orchestrator is named X" from unseeded rows.** `src/mcp/handlers/orchestrator_memory.rs::calling_orchestrator` (`orchestrator_named(..).ok_or_else(..)`), `::handle_orchestrator_restart` (`covering`, `list_orchestrators().find`). *Verified.* Chain: `a2cccec8` converted the same miss in `orchestration.rs::ready_marker` and left these. The entry gate passes, the rows drop before the read, and the orchestrator gets INVALID_PARAMS about its own identity; it may abandon a summary or an answer record. `mcp-task-tools.allium: ToolsWaitForCompleteRows` says every tool that reads by key answers not-connected. Fix: read under `read_whole`; on a miss with incomplete rows return `ROWS_INCOMPLETE`; one shared helper for all three; cases in `tests/rows_incomplete.rs`.

**B5. Medium — the orchestrator Stop hook drops a turn on unseeded rows.** `src/mcp/handlers/hooks.rs::observe_orchestrator` (`Ok(None)` → debug log → `Applied`; `orchestrator_turn_completed` never called). *Verified.* During a reconnect the hook answers success, the turn is not recorded and nothing retries. The read is only a guard: the module checks the row itself. Fix: call `orchestrator_turn_completed` on `Ok(None)` when the rows are incomplete (or always, and let the module refuse an unknown name); spec line in `agent-health.allium: OrchestratorHooks`; a test.

**B6. Low — `resources/read` has no exit check, and `learning_search` writes while being refused as "nothing was changed".** `src/mcp/handlers/dispatch.rs::handle_mcp` (resources gated at entry only), `context.rs::resolve_context` (`get_learning` → "unresolved"), `tasks::task_detail_text` (verify line); `dispatch.rs::answer_tool` with `service/learnings.rs::query_learnings` (`record_retrieval`). *Verified by the reviewer.* A drop mid-call drops the verify line or calls a learning unresolved; a late drop replaces `learning_search`'s answer with `ROWS_INCOMPLETE` after retrievals were written. Fix: `read_whole` in `get_learning` and `task_text` plus an exit check; take the seeding before ranking and write retrievals only when still seeded.

**B7. Low — pane endpoints answer empty during a reconnect, and task hooks now fail loudly.** `src/mcp/handlers/hooks.rs::handle_epic_pane_view`, `::agents_view`/`handle_pane_view`, `::observe` (`RowsIncomplete` → `Failed`). *Verified by the reviewer* (panes); *Plausible* (hook noise). The panes show no rows with no hint. Since `3c09fec0`, a PreToolUse hook during an outage exits non-zero and prints an error in the agent's terminal on every tool call, where it used to skip quietly. No spec line covers either. Fix (spec first): panes say "reconnecting"; `observe` maps `RowsIncomplete` to a quiet outcome with one warn per outage.

**B22. Low (plausible; spec change) — the single resend of an unanswered report is spent inside the same outage.** `src/service/tasks/dispatch.rs::send_report` (`resent_unanswered`), the `Err` arm of `serve_dispatch_request`. *Verified by the reviewer.* Chain: A1 residue. The dispatched report lands, the socket dies before the reply, the immediate resend also gets a transport error, and the host tears down an agent the module holds as dispatched. The code follows `dispatch.allium: AnUnansweredReportIsSentOnceMore`; the rule is unsafe when the first send landed, and every resend is idempotent (`HostRepeatsDispatchedReport`). Fix: after an unanswered error, wait for the seeding to change, then resend until the row deadline. Decision D18.

### 3.2 Module, twin and board writes

**B8. Medium — a store refusal of a crash or window release looks like "not applicable" and leaves no trace.** `src/sync/sdk_connector/outcome.rs::flag_or_refused` (`Ok(Err(_)) => Ok(None)`, reason dropped), `callers.rs::mark_agent_crashed`; `src/sync/memory_caller/agent_state.rs::apply_mark_agent_crashed`; `src/store/queries/tasks.rs::release_agent_window`. *Verified.* Chain: A7 fix (5388c93d, 4ab85773). Two refusals are benign ("not running", "no longer holds the window"); actor, task-not-found and host-owner refusals are real faults. On those, the task stays running with a dead window, the tick re-sends `WindowGone` forever, and `app.log` has nothing. Fix: carry the refusal reason up; stay silent on the two benign reasons and warn on the rest; spec line in `agent-health.allium: DetectCrashedAgent`.

**B9. Low-Medium (plausible) — `window_launch` counts window writes, and a generic persist re-writes the held window.** `spacetime/module/src/agent.rs::apply_session_patch` (`+ i64::from(gives_window)`), `src/tui/commands/task.rs::PersistFields::from_task`. *Verified by the reviewer.* Chain: `c063444b`. An edit of a running card resends `tmux_window: Some(same)`, the counter moves, and a `WindowGone` checked a moment earlier is refused; a real crash is missed until the next tick. Fix: bump only when the window changes; a module test; `core.allium` wording for `Agent.window_launch`.

**B10. Low — a phoenix successor refused by the model rule is dropped silently.** `spacetime/module/src/session_request.rs::respawn_phoenix_successor_of` (`write_task(..).is_ok()`). *Verified by the reviewer.* Chain: W1 fix (ceb7c410). A recurring task whose stored model predates the alias list closes; its successor copies the model and is refused; the schedule stops forever with no log. Fix: pass the predecessor's model as `prior` so an unchanged value is not re-judged (the rule's own principle), or log the refusal.

**B11. Medium — closing the filter overlay after an unreadable hide-list saves an empty list and restarts the held orchestrators.** `src/tui/update/board_filter.rs::handle_close_board_filter` (saves `hidden_epics` unconditionally, then clears `hide_list_unreadable`), `src/runtime/mod.rs::load_board_filter`. *Verified.* Chain: W2 fix (dfb76583). The spec says "the next close of the overlay saves", but any close, even one that only changed the repo filter, overwrites the malformed value. The next tick reads a valid empty list, every hidden epic shows again and its orchestrator starts: the restart W2 exists to prevent, and the value a person could have repaired is gone. Fix (spec first, `board-layout.allium`): while the list is unreadable, save the hide-list only after the operator toggled a hide in this overlay; repo and package saves stay. Test: an untouched close keeps the setting and the hold. Decision D17.

**B12. Low — the agent-tree pane's resume ignores an unreadable hide-list.** `src/mcp/handlers/hooks.rs::handle_pane_resume` (no `HiddenHere::start_refusal`). *Verified by the reviewer.* W2 sibling: `task_dispatch`, `task_resume` and `orchestrator_restart` refuse; the pane does not, and `agent-tree.allium: ResumeIsTheBoardsOwnResume` is silent. Fix: refuse with the same text, or write "the pane's resume is not refused" into the spec; a test either way.

**C7. Low-Medium — `ingest_feed` stamps a client-supplied `created_by`.** `spacetime/module/src/feed_ingest.rs::ingest_feed`, twin `src/sync/memory_caller/feed.rs::apply_ingest_feed`. *Verified by the reviewer.* `store-split.allium: IdentitiesAreTheCallers` says a created task is stamped with the caller; `create_task` uses `caller_stamp`, `ingest_feed` writes the argument verbatim. Fix: `caller_stamp(ctx, created_by)`; twin; conformance case with a forged value; update `src/store/queries/mod.rs::ingest_feed_inner`'s "honestly empty" comment and its pinned test.

**C10. Low (latent) — the twin's ingest `update_task` logs and continues on a missing row; the module aborts.** `src/sync/memory_caller/feed.rs` (`TablesIngest::update_task`) vs `spacetime/module/src/feed_ingest.rs` (`ReducerStore::update_task`). *Verified by the reviewer.* No path reaches it today. Fix: return `Result` from `IngestStore::update_task` and refuse in both.

### 3.3 Feeds (fresh area)

**C4. Medium — the feed runner stops polling every feed after a reconnect.** `src/feed/mod.rs::FeedRunner::list_epics_for_tick` (`any_feed_cmds` cache; `last_run.retain`). *Verified.* A tick on cleared rows reads no epics, caches `Some(false)` and forgets every last-run time. Only `epic_changed_tx` resets the cache, and only a local MCP event sends on it; a reseed does not. Every feed is unpolled until an unrelated local event or a restart. The same empty read gives new items `repo_path = ""`, which later polls keep. `sync.allium`: an absent row says nothing while the rows are incomplete. Fix: read under `read_whole(&*self.board_reads, ..)`; on incomplete rows return `None` without touching the cache or `last_run`; a test. Part of D16.

**C5. Medium — an empty or repeated `external_id` is accepted.** `src/feed/parse.rs::parse_feed_items`, `src/models/tasks.rs::FeedItem::validate`; consumers `spacetime/module/src/feed.rs::upsert_feed_item`, `feed_ingest.rs::route_and_move`. *Verified* (parse); module effect *Verified by the reviewer*. `feeds.allium` says ids are unique per feed. An empty id matches the epic's manual tasks (empty `external_id`) and overwrites one of them; a repeated id in a reviews emission is routed to two role sub-epics and creates two permanent copies. Fix (spec first, `FeedItemParse`): refuse the whole emission on an empty or repeated id; tests; optionally refuse an empty id in `ingest_into` too.

**C6. Medium (plausible) — the feed cycle does not re-check who set the command it runs.** `src/feed/cycle.rs::FeedCycle::run` (`get_epic` → `feed_command` → `exec_feed_command`, no setter check); the checks run earlier in `FeedRunner::this_host_polls`, `spawn_refresh_request`, `src/runtime/epics.rs::exec_trigger_epic_feed`. *Verified.* Between the earlier check and `get_epic`, another identity can set a new command (`FeedCommandAuthority`); this host then runs it as `sh -c`, which `FeedCommandRunsOnSettersHost` exists to stop. The window is short; the fix is one call. Fix: call `host_may_run_feed` on the row `run` read and fail when false; a cycle test with a different setter.

**C8. Low (plausible) — a teardown serve that panics stays "served" for the life of the process.** `src/feed/requests.rs::serve_teardowns` (`join_logged` → `None` → `continue`), `::rows_to_serve`. *Verified by the reviewer.* The row stays running, the id stays in `served`, no later tick offers it; worktree and window leak until a restart. Fix: forget the batch's ids on a failed join, or expire `served` entries after the module's reclaim time.

**C9. Low — grouped ingest adopts any sub-epic with a matching title.** `spacetime/module/src/feed_ingest.rs::ingest_grouped` vs `grouping.rs::find_or_create_repo_group` (title and `origin == repo-group`). *Verified by the reviewer.* A manual sub-epic named like a repo receives that repo's feed tasks, and its feed tasks fall under the stale sweep. Fix (spec line in `GroupedFeedUpsert`): match on origin too.

### 3.4 Agent health (feature in range)

**C1. Medium (plausible) — the session-state mod sends no `cwd`, and its test covers a payload the mod never sends.** `plugin/hooks/session-state.ts` (payload `{hook_event_name, status}`), `plugin/hooks/scripts/task-status-hook` (SessionState arm), `src/setup/hooks/tests.rs::hook_forwards_the_session_state`. *Verified* (payload); the outcome depends on whether `$.process.hookEnv()` carries `DISPATCH_TASK_ID` and `DISPATCH_ORCHESTRATOR`. Without them an orchestrator's states fall through to the branch lookup the script says must never happen, and a task agent in a subdirectory resolves nothing, so the feature is silently off. The mod itself has no test, and `plugin/tsconfig.json` extends a types file not in the repo. Fix: put `cwd` (and the `DISPATCH_*` values) in the payload; a script test with no `cwd`; a small test of the mod's dedupe; confirm `hookEnv` against a live Claude Code and record it in `docs/testing.md`.

**C2. Low (plausible) — a busy or idle report the module drops is counted as delivered by the mod.** `spacetime/module/src/agent_state.rs::record_session_state` (`status != RUNNING` → `Ok(())`), twin, `plugin/hooks/session-state.ts` (`exitCode === 0` → `reported`). *Verified by the reviewer.* "busy" arriving before UserPromptSubmit moves a review card to running is dropped and never resent; "idle" after Stop leaves `session_busy` set in review. Fix (spec first, `HookSessionState`): accept the report in running and review, or clear `session_busy` when a status write leaves running; module tests for both orders.

**C3. Low (plausible) — an Interrupt raise can be overwritten by the racing PostToolUse stamp.** `plugin/hooks/scripts/task-status-hook`, `src/service/tasks/crud.rs::record_hook_event` (`now` at handling time), `src/models/agent_events.rs::classify_agent_activity`. *Verified by the reviewer.* Chain: `34eb7758` → `acd4457b` (tie rule reverted on the premise of millisecond stamps). The two hooks are separate HTTP requests; if the Interrupt is handled first, the later PostToolUse stamp is newer and clears the raise. Fix: carry the event time from the hook process, or keep a newer notification over an older tool stamp; a conformance test of that order.

### 3.5 Runtime, terminal and agent tree

**B13. Medium — `2a499ada` deleted the only tests of the tick's window check, citing a "batch twin" that does not exist.** `src/runtime/tasks.rs::exec_batch_check_windows`; deleted `src/runtime/tests/task_exec.rs::exec_check_window_sends_window_gone_when_absent` and siblings, `src/tmux/tests/window_lifecycle.rs::has_window_or_assume_present_*`. *Verified* (only the tick's command emission is tested). A change that reads a failed `list-windows` as "no windows" would send `WindowGone` for every running agent on one tmux hiccup, and no test fails. Fix: three runtime tests against `exec_batch_check_windows` with `MockProcessRunner` (absent → one `WindowGone`; present → none; query error → none).

**B14. Low — fix for A23 → `7dfd0c48` moved the snapshot read back before the temp file.** `src/cli/statusline.rs::record_snapshot`; `observability.allium: OlderWindowsNeverReplaceNewer` ("as late as it can"). *Verified by the reviewer.* The race window grew, the spec text no longer matches, and the comment saying why was dropped. Fix: read after the temp file exists again, or hold a `flock` around read and rename and say so in the spec.

**B15. Low (plausible) — `LC_ALL=C` for git also overrides the character-type and sort locale of everything git starts.** `src/process.rs::locale_env`. *Verified by the reviewer.* Hooks, editors and ssh lose a UTF-8 `LC_CTYPE`. Fix: set only `LC_MESSAGES=C` (and unset `LANGUAGE`), or `LC_ALL=C.UTF-8` where available; a test with a UTF-8 ambient locale.

**B16. Low (plausible) — a board window whose original name cannot be restored stays TUI and unmarked; every later launch aborts.** `src/runtime/mod.rs::teardown_tmux_for_tui`, `::setup_tmux_for_tui`, `src/models/tmux_window.rs::TmuxWindow::from_owned`. *Verified by the reviewer.* Chain: A3 fix (037d54c5). Fix: skip the rename at setup when the original name is unknown, or restore a neutral name; a test.

**B17. Low (plausible) — a launch in the gap before a new board marks its window gets a misleading "old board" abort.** `src/startup/launch.rs::mark_started_board_window` (also silent when `self_pane_id()` is `None`). *Verified by the reviewer.* Fix: mark the window from the launching process right after creating it; log the no-pane case.

**B18. Low — the input thread's hang-up loop has no test.** `src/runtime/mod.rs::spawn_input_thread` (HungUp arm, `crossterm_may_hold_events` drain). *Verified by the reviewer.* `3143253d` refactored exactly this loop; deleting either branch leaves the suite green. Fix: an injected pty; hang up → `TerminalLost` and the thread ends; two keys in one burst both arrive.

**B29. Low — a test-only import in main code, and unlogged input read errors.** `src/runtime/mod.rs` (`#[cfg(test)] use terminal::release_terminal_on_termination;`, used only by tests; production calls the full path), `::spawn_input_thread` (`event::read()` errors fall into `_ => {}`). *Verified by the reviewer.* The import is test-only code in a main module; `startup.allium` says other read failures are logged, but the loop logs only on the next poll's error. Fix: import it in the tests; log the read error once per back-off.

**B19. Low (plausible) — the agent tree's signal teardown can race a quick hide-then-show and skips the terminal restore.** `src/agent_tree/run.rs::tear_down_on_signal`, `::retire_diff_pane`. *Verified by the reviewer.* Chain: H6 fix (076e48aa). The old process, retiring by window name, can empty the new tree's open set and kill its diff pane; `exit(0)` skips the raw-mode restore. Fix (spec first, `KillAgentTreeDiffPaneWithItsTree`): kill only the diff pane id this tree created; restore the terminal; exit `128+signal`.

**B20. Low — the epic pane's and resume worker's stopped-reader notices have no test.** `src/agent_tree/epic_pane.rs::run_loop`, `src/agent_tree/run.rs::ResumeRequests::drain` (overwrites any notice). *Verified by the reviewer.* Fix: one test each; set the notice only when none is shown.

**B21. Low — `row_at_path` forgets a row's kind when re-finding the cursor.** `src/agent_tree/state.rs::keep_cursor_on_a_row`, `src/agent_tree/model.rs::row_at_path`. *Verified by the reviewer.* Chain: H3 fix. With `D foo` and `A foo/bar.rs`, the cursor can land on the directory instead of the file. Fix: try the exact id first.

### 3.6 Gates, hooks and harness

**B23. Low-Medium (plausible) — `hooks.log` grows without bound and may go to the wrong directory.** `plugin/hooks/scripts/task-status-hook::no_task`, `pr-gate-hook::no_task` (two hand-synced copies); `agent-health.allium: AHookThatResolvesNoTaskSaysSo` ("nothing trims it"). *Verified by the reviewer.* Chain: A17 fix (ae832894). Every event of every task-less session with the plugin on appends a line; a board started with `--data-dir` does not export `DISPATCH_DATA_DIR`, so the line lands in the default directory. Fix: log the first miss per session or rotate; export the data directory to agent windows (spec first); one sourced `no_task` helper.

**B24. Low — the kill gate misses a tmux kill inside a longer string and `-k` respawns.** `scripts/check-task-window-kills.sh` (`"kill(w|p|-[a-z]+)"` needs the closing quote). *Verified* by mutation (K6–K14). `"kill-window -t {id}"`, `format!("kill-{}")`, `respawn-window -k` pass; the header and `docs/testing.md` promise `"kill-<anything>"`. Nothing in `src` uses these forms today. Fix: drop the closing-quote requirement; add `(respawn|unlink)-(window|pane)` with `-k`; self-test lines.

**B25. Low — `check-warn-heads.sh` passes on a `src/` of test files only and skips three macro spellings.** *Verified* by mutation (W1, W3, W4, W8). Fix: count scanned files and fail at zero; handle `r#"…"#` and `warn!{`.

**B26. Low — the shell-fallback gate misses more spellings, and its new `[ … ] || exit 0` exemption trusts a command substitution.** `scripts/check-shell-fallbacks.sh`. *Verified* by mutation (S6–S37). `|| return 0`, `|| continue`, `>&/dev/null`, `2>>/dev/null`, `set +e`, `[ "$(risky)" = a ] || exit 0` pass. Fix: add those forms; forbid `$(` and `&&` inside the exemption; scan shebang files under `scripts/`.

**B27. Low — the silent-revert check loses a file's history at a rename and does not say so.** `scripts/check-silent-revert.sh` (no `--follow`). *Verified* by mutation (N8). Fix: add the limit to the header and `docs/testing.md`, or follow renames.

**B28. Low — `the_shared_server_outlives_the_instances_on_it` passes on the old code in a parallel run.** `tests/spacetime_module.rs`. *Plausible.* Other live tests keep the server alive, so the `Weak` version also passes. Fix: assert `Arc::ptr_eq` across a drop in a test with no other holder, or drop the claim that it pins the regression.

### 3.7 Mutation table (graduated gates changed this round)

Each mutation applied in a throwaway copy of `0d35df3f` outside the worktree, the gate run alone.

| Gate | Mutation | Result |
|---|---|---|
| `check-silent-revert.sh` | A12 (names only the oldest, only the newest, 2 of 3, none, short prefixes) | caught |
| | rename then restore | **not caught** (B27) |
| | re-add of a deleted file; merge commit; 10+ versions back | not caught (documented) |
| `check-warn-heads.sh` | A14 empty `src/`; original bug; `tracing::warn!`, multi-line, positional, `target:` | caught |
| | `src/` with only tests; raw string; `warn!{}`; `concat!` | **not caught** (B25) |
| `check-task-window-kills.sh` | original; function pointer; `"killw"`; `"kill-ses"`; aliased `use` | caught |
| | kill inside a longer string; `format!`; `respawn-*/unlink-window -k` | **not caught** (B24) |
| `check-shell-fallbacks.sh` | A15 forms; subdirectories; `.githooks` | caught |
| | `|| return 0`, `|| continue`, `>&/dev/null`, `2>>`, `set +e`, `[ "$(x)" ] || exit 0` | **not caught** (B26) |

## 4. Hotspots and agent context

**Hotspots** (`git log --since=60.days 0d35df3f -- src spacetime/module/src`; changes, current lines, in-range diff).

| File | Changes | Lines | In range |
|---|---|---|---|
| src/spacetime/module.wasm.source-hash | 207 | 1 | +1 −1 |
| src/spacetime/module.wasm | 192 | binary | binary |
| src/store/mod.rs | 117 | 2070 | +109 −26 |
| spacetime/module/src/rules.rs | 106 | 972 | +62 −10 |
| src/runtime/mod.rs | 92 | 1631 | +196 −113 |
| src/sync/rules_gate.rs | 89 | 153 | +1 −1 |
| src/mcp/handlers/dispatch.rs | 79 | 1511 | +77 −19 |
| src/sync/rows.rs | 78 | 2210 | +29 −2 |
| spacetime/module/src/tasks_epics.rs | 75 | 1557 | +47 −0 |
| src/sync/memory_caller/mod.rs | 74 | 1294 | +55 −3 |
| src/tui/mod.rs | 73 | 1088 | +33 −11 |
| src/runtime/tasks.rs | 72 | 2116 | +109 −78 |
| src/sync/memory_caller/tasks_epics.rs | 67 | 1011 | +51 −53 |
| src/service/tasks/crud.rs | 65 | 1059 | +32 −19 |
| src/sync/writes.rs | 63 | 948 | +45 −4 |
| src/mcp/handlers/tasks/mod.rs | 60 | 1105 | +4 −1 |
| src/sync/sdk_connector/callers.rs | 59 | 1743 | +41 −13 |
| src/spacetime/bindings/mod.rs | 58 | moved |  |
| src/runtime/tests/mod.rs | 52 | 1873 | +257 −30 |
| src/dispatch/agents.rs | 51 | 1195 | +1 −1 |
| src/runtime/orchestrator_host.rs | 49 | 2981 | +320 −41 |
| src/mcp/handlers/tests/mod.rs | 49 | 2072 | +59 −0 |

Changed since 2026-12-05: `src/runtime/orchestrator_host.rs` entered (49 changes, **2,981 lines**, +320 in range): it is now the largest busy file. `src/runtime/tests/mod.rs` entered (+257). `src/sync/sdk_connector/callers.rs` and `src/dispatch/agents.rs` stayed; `src/spacetime/bindings/mod.rs` is still counted but moved out in `2bdba9ac`. Busy-and-large five: `src/runtime/orchestrator_host.rs`, `src/sync/rows.rs`, `src/runtime/tasks.rs`, `src/store/mod.rs`, `src/runtime/mod.rs`, all read through their commits this run.

**Lint exemptions** (method: every non-test `src` `.rs` file, inline `#[cfg(test)]` modules dropped, each `#[allow(`/`#[expect(` attribute bracket-matched across lines, counted once per lint it names; the same script gives last run's 181 at `577af68d`): **165** attributes, all `#[expect]` with a reason, 0 `#[allow]`. `disallowed_methods` 122, `let_underscore_must_use` 41, `map_err_ignore` 3 (164 attributes; two name two lints), plus 1 `clippy::allow_attributes`. Still on a `fn`/`impl` line: 48 (P3).

**Agent context** (`wc -w`; 2026-12-05 → now): `CLAUDE.md` 2,541 → 2,551; `docs/invariants.md` 1,497 → 1,497; `docs/conventions.md` 18,247 → 18,557; `docs/reference.md` 13,202 → 13,301; `docs/testing.md` 12,752 → 13,222 (+4%); `docs/module-map.md` 5,311 → 5,362; `docs/architecture.md` 3,417; `docs/how-to.md` 2,756 → 2,816; `docs/mcp.md` 2,798 → 2,929; `docs/mcp-tool-design.md` 1,467. All: 63,988 → 65,119 (+2%).

Claims checked in `docs/invariants.md`: `McpState.db` is `Arc<dyn store::TaskReadStore>`; `serve_dispatch_request` is called only from `src/runtime/dispatch_host.rs` and `serve_session_request` only from `src/runtime/session_host.rs`; `tests/module_layering.rs::lower_layers_do_not_import_higher_ones`, `src/store/tests/over_sync/writes/host_and_settings.rs::every_store_mutation_reaches_the_transport` and `tests/no_legacy_database.rs::dispatch_links_no_sqlite` exist; `tests/build_profile.rs` pins `test-support` as default; `RULES_VERSION` = `BOARD_RULES_VERSION` = 90. All hold. Stale: `observability.allium: OlderWindowsNeverReplaceNewer` (B14); `docs/testing.md` on the kill gate's `"kill-<anything>"` (B24); `feeds.allium: UpsertFeedTasks` on a failing `list_repo_paths_saved_by_this_host`, which cannot fail any more. Prose rules a check enforces: not re-checked this run (deferred twice now).

## 5. Standing items and decisions

**Standing items.**
- E16's residue: dropped (D19).
- H5 (selected commit falls back past 50): filed 2026-12-05, closed with no commit. Refile.
- "A sibling path forgets the rule its fix added", ninth run: B3, B4, B10, B12.
- "Graduated checks miss cases", sixth run: B24–B27. Each gate catches its original bug and every earlier variant; the misses are forms no code uses today.
- "Reads on incomplete rows read as absence" (A21 → B3–B7, C4), second run: graduates to a check (D16).
- "A refactor removes a guard", second run: this time tests, not code (B13). The defence stays a test per guard; B13 adds the missing ones.

**Process notes (no package).**
- Rules versions moved 85 → 90 in range; both constants moved together at every commit, and `module.wasm.source-hash` matches the module source at `0d35df3f` (recomputed by G4).
- `src/runtime/pr.rs` still drops two `JoinError`s with `let Ok(..) = .. else { return }`; the panic hook logs the panic, so only the "task ended" line is missing.
- A11's hold covers the whole host: one undecodable row stalls every orchestrator on it. That is the spec's choice.

**Decided 2026-12-09** (the operator took each recommendation).
- **D16 (B3–B7, C4).** The class graduates: a store read that misses on incomplete rows returns a typed error at the store layer, so no caller can read it as absence. One package; the six sites follow from it.
- **D17 (B11).** While the hide-list is unreadable, closing the overlay saves the hide-list only if the operator toggled a hide in it; repo and package filters still save. Spec change in `board-layout.allium`.
- **D18 (B22).** `dispatch.allium: AnUnansweredReportIsSentOnceMore` becomes "wait for the store, then resend until the row deadline".
- **D19 (E16 residue).** Dropped from the standing items.

**Filed:** epic #69743 (under Dispatch #314), plans in `docs/plans/review-2026-12-09/`: B3–B7, C4 → narve (#99916); B1, B2, B22 → amira (#99917); C5–C10 → anahi (#99918); B8–B10 → judit (#99919); B11, B12 → anais (#99920); C1–C3, B23 → anand (#99921); B13–B18, B29 → fausta (#99922); H5, H4 residue, B19–B21 → andile (#99923); B24–B28, P3 residue → giorgio (#99924). Not filed: none.

## 6. Areas read

- Every code commit in `577af68d..0d35df3f` (111), split by path among eight reviewers; coverage checked by script. Read in full except: test-only hunks and snapshot files (skimmed); `d2723d2c` (132 files) read through its core files and every removed non-attribute line; `cdecfaa1`, `e5633f13`, `4cb7b913`, `a1a5c632`, `af8d34fb`, `ba4869ae`, `6d4a8aff`, `e93a6be0`, `d9614f52`, `d97d7b81`, `142421ee`, `1ea7a65d` skimmed (I read the deleted lines of `e93a6be0`, `6d4a8aff`, `ba4869ae` myself). Deleted lines of every refactor, style and "simplify" commit read.
- **Fresh area: `src/feed/`**, every non-test file in full (`mod`, `cycle`, `exec`, `parse`, `requests` and the rest, about 1,800 lines), with the module's `feed_ingest.rs`, `feed.rs`, `feed_request.rs` and the twin's `feed.rs`, `feed_requests.rs`. Oracle: `feeds.allium`. Script execution (process groups, timeouts, 32 MiB caps, stderr notices, environment) is sound.
- Mutation-tested: `scripts/check-{silent-revert,warn-heads,task-window-kills,shell-fallbacks}.sh` (§3.7).
- Not read in depth: `src/mcp/handlers/` outside the diffs (11,008 lines, the busiest directory), `src/sync/memory_caller/` beyond compared rules, `src/tui/` outside the diffs. The next run's fresh-area pick could be `src/mcp/handlers/` or `src/sync/memory_caller/`.
