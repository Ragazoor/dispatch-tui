# Testing

Everything about running, writing, and placing tests in this repo. `AGENTS.md`
keeps only the facts that change what you type at the prompt or how you wait
for it (the suite needs `tmux`; never pipe `cargo test` into `tail`; run it in
the foreground, with an explicit timeout on a fresh worktree's first run);
the rest lives here.

## Running tests

Build at the repo root with `cargo build`. For the full suite, run
`cargo test --no-fail-fast > /tmp/t.txt 2>&1; echo $?` in the foreground.
Check the exit status before inspecting the log. Put both `tmux` and
`spacetime` on `PATH` first. Their respective targets can skip and pass
without them. Live-store tests already retry a transient
`Connection reset by peer` once. Investigate a failure that survives.

```bash
cargo test                                # full suite
cargo test store::tests                   # the Store router and its ports
cargo test service::                      # domain service layer
cargo test tui::tests                     # TUI input/message handling
cargo test mcp::handlers::tests           # MCP JSON-RPC handlers
cargo test --test lifecycle               # integration: full task lifecycle
cargo test --test epic_lifecycle          # integration: full epic lifecycle
cargo test --test cli                     # CLI subcommand smoke tests
cargo test tui::tests::scenarios          # key-sequence integration tests
cargo test tui::tests::snapshots          # ratatui buffer rendering tests
cargo test --test tmux_lifecycle          # real tmux: window/pane topology and cwd
cargo test --test tmux_split_hook         # real tmux: split-pane cwd, and that nothing is typed at a pane
cargo test --test tmux_window_targets     # real tmux: window-name resolution
cargo test --test tmux_diff_pane          # real tmux: agent-tree diff pane geometry, toggle target
```

That is a **selection**, not the full inventory — `tests/` also holds
`active_health.rs`, `caller_identity.rs`, `ci_gates.rs`,
`dispatch_status_lifecycle.rs`, `feed_sync.rs`, `githooks.rs`,
`managed_feeds.rs`, `trajectory.rs`, and `verify_command.rs`.
`ls tests/` is the authority; this list is a shortcut for the targets you reach
for most.

The package is named `dispatch-tui` (the binary is `dispatch`), so `cargo test -p dispatch` fails with "package ID specification did not match any packages". Use `-p dispatch-tui`, or leave `-p` out at the repo root.

**A name filter proves a test goes red; it does not prove the test is worth keeping.** The mutation check below ("run any new assertion against the unfixed code first") is only sound when the mutated run is *unfiltered*. Break the code, run `cargo test <one_module>`, and a redundant test still goes red — you have learned that your test works, not that anything needed it. A sibling module asserting the same thing stays invisible, because you filtered it out. Run the mutation unfiltered, and read which tests fail: if yours is not the only one, you are writing a duplicate. #4737 added a "total coverage" test on this reasoning and had to delete it — `every_valid_sub_status_names_one_section` in a neighbouring module of the same file had made the claim all along.

**The full suite needs `tmux` on `PATH`.** The `--test tmux_*` targets drive a real tmux server (private `-L` socket, `-f /dev/null`, drop-guard teardown — see `tests/tmux_harness/mod.rs`). Without tmux they print `skipping: tmux not available on PATH` and pass, so a green local run isn't proof they ran; CI hard-fails instead of skipping (tmux is installed in both the `test` and `coverage` jobs). A test that adds a second session must name the harness's windows with their session (`t:task-1`) in oracle calls such as `status_entry`: tmux stops resolving a bare window name to the first session once another exists.

**In Claude Code, a sandboxed `cargo test` fails these targets for a reason that isn't your code.** The harness's tmux socket lives under `/tmp/tmux-$UID/`, outside the sandbox's write allowlist, so every `tmux_*` test panics with `error connecting to /tmp/tmux-1000/dispatch-test-… (Operation not permitted)` while the rest of the suite passes. That is the sandbox, not a regression — re-run just those targets with the sandbox disabled (or `/sandbox` to adjust the allowlist) before you go looking for what you broke. Note the skip above only covers a *missing* binary; this is the installed-but-unreachable case.

The sandbox has a second, less legible failure mode: a plain `grep`/`cargo` invocation dying with `apply-seccomp: unshare(CLONE_NEWUSER): Invalid argument` and **no** output. That string names neither the sandbox nor a path, but it is the same diagnosis — re-run the command with the sandbox disabled. It fires intermittently on commands that are otherwise perfectly sandbox-safe, so don't go hunting for which path you touched.

**Don't pipe `cargo test` into `tail`/`head`/`grep`.** The last command's exit status can hide a failing suite. After the redirected run above, inspect the log with `grep -E "^(test result|failures:)" /tmp/t.txt`.

Pick that redirect target with care under Claude Code's sandbox: bare `/tmp` is **not** writable, and neither `$TMPDIR` nor the session scratchpad path is reliably expanded in a sandboxed shell (both fail as `Permission denied` / `No such file or directory` *before* the suite runs, which looks nothing like a sandbox problem). `mkdir -p /tmp/claude-1000/<something>` first and redirect there, or disable the sandbox for the run.

**Warm, `cargo test --no-fail-fast` takes ~60s — run it in the foreground.** The
lib target is ~5s (5,926 tests) and `tests/spacetime_module.rs` ~20s (2026-12-04). In a fresh
worktree the first run, compile included, took ~6 minutes. In Claude Code,
raise the Bash timeout above the default 120s. In Codex, if the shell returns
a session ID, wait for that session to finish and check its exit status. (Measured 2026-10-15: 22 cores, other agents
building, warm `sccache`, `spacetime` on `PATH`; without `spacetime` the
live-store tests skip.) A warm run used to take 5 minutes, which is why so much of the
advice you may have seen elsewhere is about managing a backgrounded run. Don't
background it: the Bash tool's
<!-- allow-phantom-symbol: names the harness's Bash tool parameter, not a code symbol -->
`run_in_background` option buys nothing at this length and costs you the
failure modes below.

Every database-touching test runs over the in-memory store, which builds no
schema. Incremental compilation after a one-file edit (~13 s) is now the larger
half of an edit→test cycle, so if a run feels slow, it is the compile.

The dev profile uses `debug = "line-tables-only"` (`DevBuildsKeepLineTablesNotFullDebugInfo` in `docs/specs/dispatch.allium`). That cut a one-file rebuild from ~50s to ~29s. A *fresh* worktree still pays a cold build (~2.5 min for the build alone; the ~6 minutes above includes the first run) and its first `tests/spacetime_module.rs` run builds the wasm module (~40s); later runs reuse the cache.

If you do background a `cargo` command anyway, two things, both learned the hard
way. **Don't run any other `cargo` command while one is backgrounded** —
`cargo fmt`/`cargo clippy` contend for the same `target/` lock, and a run killed
mid-suite for "no reason" is usually another process holding it (`ps aux | grep
cargo`). And **judge a background run only by its completion notification**: its
redirected output file lags behind (a finished run can still look mid-suite),
and `pgrep` races the teardown, so neither "the tail stopped moving" nor "no
process found" is evidence it died.

Suite is green; if a runtime test fails locally, suspect timing — `spawn_blocking`-based tests are timing-sensitive.

## The in-memory store

`Store::open_in_memory()` — the constructor behind essentially every
DB-touching test — is the production `Store` over a fresh, private in-process store: one
`SharedRows` and one `MemoryReducerCaller` that runs the module's own reducer
logic over it. Two handles never share rows, and a handle's host file lives in
a temporary directory removed with it. Nothing builds a schema, so a handle
costs microseconds.

There is no SQLite, and no handle without a store: every part of a `Store` is
required. A test whose subject is the host file itself uses
`Store::in_memory_with_host_file(dir)`; a fault it needs to inject (an
unreadable host file) is injected with a replaced `host.json`. Reads answer
from in-memory rows; the only read error is a by-key miss on rows that are not complete
(`RowsIncomplete`), staged with `Store::lose_the_connection` or `Store::notice_the_drop`, so no
other read-error arm exists; a write fault is injected with a refusing
`ReducerCaller` (see `RecordingCaller` in `src/store/tests/over_sync/writes.rs`).

`open_in_memory` marks its rows seeded. A test that builds a `Store` with `Store::new` over its own `SharedRows` must call `rows.mark_seeded()` itself before an MCP call: every store tool refuses while the rows are not complete (`mcp-task-tools.allium: ToolsWaitForCompleteRows`). It must also before it serves a dispatch or session request: a by-key miss on unseeded rows (an unset setting, a missing epic) makes the host wait for the rows until the row's deadline, and a test clock that never moves waits forever.

## Snapshot tests

Snapshot review needs the `cargo insta` subcommand, which is **not** a workspace
dependency — install it once with `cargo install cargo-insta`, or use the
`INSTA_UPDATE=always` form below, which needs nothing extra.

Snapshots live in `src/tui/tests/snapshots/` and render to a 120×40 `TestBackend`. **Do not change the backend size** — it breaks all existing diffs.

Agent prompt snapshots live in `src/dispatch/snapshots/` and lock the rendered output of every `build_*_prompt` variant. `src/dispatch/prompts/` holds the two review addenda as markdown (`pr-review.md`, `dependabot.md`, inlined via `include_str!`), plus `dependabot/`, whose fragments the dependabot addendum is assembled from — the snapshot pins one assembly, so the per-route exclusivity is asserted separately in `a_dependabot_prompt_carries_only_the_branch_its_bump_takes`. The dispatch, quick-dispatch, and research bodies are string-built in `src/dispatch/prompts.rs`.

To accept intentional UI changes:

```bash
cargo insta review                                  # interactive
INSTA_UPDATE=always cargo test tui::tests::snapshots # auto-accept
INSTA_UPDATE=always cargo test dispatch::prompts_snapshots # auto-accept prompt snapshots
rm src/tui/tests/snapshots/*.snap.new                # always clean up
rm src/dispatch/snapshots/*.snap.new                 # always clean up
```

**Don't skip the `rm *.snap.new` cleanup.** A stray `.snap.new` left in the tree is picked up by the next `cargo insta review` and silently mixed into an unrelated review pass, making it easy to accept the wrong diff. Always remove them once you've accepted (or rejected) a change.

## Where new tests go

| What you're testing | Where |
|---|---|
| TUI key handling / message flow | `src/tui/tests/` |
| The `Store` router, its ports, CRUD over the in-memory store | `src/store/tests/` |
| A `Store` driven over the sync transport (its reducer calls, identity, subscriptions) | `src/store/tests/over_sync/` — `sync` itself may not name `store`, its tests included (`tests/module_layering.rs`) |
| The sync session, connection state machine, decoders and encoders | `src/sync/tests/` |
| A SpacetimeDB module change (table, column, reducer) | `spacetime/module/` tests, `spacetime/module-tests/tests/` (a new file needs a `mod` line in its `main.rs`) and `tests/spacetime_module.rs`; mirror it in `src/sync/memory_caller/` |
| Service-layer business rules | inline in `src/service/<domain>/`, or a sibling `tests` file once past ~200 lines (`src/service/learnings/learning_tests.rs`) |
| MCP JSON-RPC handler behaviour | `src/mcp/handlers/tests/` |
| Full task/epic lifecycle | `tests/` (integration tests) |
| A `Task` fixture | `TaskBuilder` (`src/models/task_builder.rs`, gated like `test_tmux_window`) — don't hand-roll another `Task { .. }` literal |
| An `Epic` fixture | `EpicBuilder` (`src/models/epic_builder.rs`, gated the same way) — don't hand-roll another `Epic { .. }` literal |
| A `CreateTaskRequest`, `CreateTaskParams` or `CreateEpicParams` | `::fixture(..)` (`src/store/fixtures.rs`, `src/service/fixtures.rs`), with only the differing fields spelled out: `CreateTaskRequest { plan: Some("p.md"), ..CreateTaskRequest::fixture("T", "/repo") }` |
| Domain-type invariants | inline in the owning module, or a sibling `tests` file once past ~200 lines (`src/models/epics/tests.rs`) |
| Agent prompt rendering (all variants) | `src/dispatch/prompts_snapshots.rs` |
| Agent-facing skill copy (`plugin/skills/*/SKILL.md`) | `src/setup/plugins/tests.rs` (via `skill_body`) |
| tmux semantics — which pane, which cwd, how many panes, which window a name resolves to | `tests/tmux_lifecycle.rs` (topology/cwd) / `tests/tmux_split_hook.rs` (split-pane cwd and keystroke absence) / `tests/tmux_window_targets.rs` (exact window-name resolution under prefix collisions) / `tests/tmux_diff_pane.rs` (agent-tree diff pane geometry, and which panes the toggle kills), shared rig in `tests/tmux_harness/mod.rs` |
| tmux argv shape — that we sent the right command string | `MockProcessRunner` tests inline in `src/tmux.rs` |
| Anything that drives a dispatch/resume/provision/finish through a mock | wherever the behaviour lives, but script the runner with `DispatchScript` (`src/dispatch/mock_sequence.rs`) — never a hand-written `vec![ok(), ok(), …]`. `DispatchScript::finish()` covers the `finish_task` rebase path, including anything that reaches it through `session_wrap-up` |
| A `pub(in crate::tui::ui)`-or-narrower helper (unreachable from `src/tui/tests/`) | inline in the owning module, e.g. `staleness_color`/`feed_role_label` in `src/tui/ui/shared.rs`, `budget_spans` in `src/tui/ui/budget.rs` |

A test that builds a **real git repo** on disk must run git with a sanitised
environment — `GIT_CONFIG_GLOBAL=/dev/null`, `GIT_CONFIG_SYSTEM=/dev/null`, and
the four `GIT_AUTHOR_*`/`GIT_COMMITTER_*` identity vars. Without them the
fixture is whatever the developer's global config makes it (`commit.gpgsign`,
`core.hooksPath`, `init.templateDir` all change what gets built), and on a
machine with no configured `user.email` — a fresh CI container — the seed commit
fails outright. Use `git` / `try_git` from `src/test_git.rs`, the one copy:
`crate::test_git` inside the crate, `dispatch_tui::test_git` from a `tests/`
target (through the `test-support` feature). Don't write another.

A test that stages an **unwritable directory** (to make a delete or a stat fail)
owes two things beyond the `chmod`: restore the permissions from a `Drop` guard,
not a line at the end — a panicking assertion in between leaves a directory
`TempDir` cannot clean — and assert `CI` is unset before skipping, because root
ignores directory permissions and `eprintln!` is swallowed by the default
harness, so the skip would report green while covering nothing. See
`deny_access_or_skip` in `src/dispatch/tests/agent_launch.rs`, and `tmux_available_or_skip`
in `tests/tmux_harness/mod.rs` for the same CI rule in its original form.

A test that makes a **setup write fail** cannot do it with `chmod 0444` on the target file. Setup writes through `src/atomic_write.rs` (a temporary file, then a rename), and a rename ignores the target's mode. Make the target a symlink into a read-only directory instead: the temporary file is created beside the resolved target, so that write fails. `src/setup/plugins/tests/feed_scripts.rs` does this.

An integration test that runs the **`dispatch tui` binary** sets `TMUX_TMPDIR` to a temporary directory before its first run. Until the code under test stops early, the launch reaches tmux, and without that variable it reaches the operator's real server (`a_board_launch_without_a_home_directory_stops_before_writing` in `tests/cli.rs`).

The two tmux rows are a real split, not two spellings of the same thing: a mock proves *which command we sent*, a real tmux server proves *what tmux did with it*. Read the "`MockProcessRunner` vs a real tmux server" section of `docs/conventions.md` before picking one — guessing wrong is how #3781 and #3782 stayed green while broken.

Property tests live alongside unit tests in a nested `mod property_tests` block.

Skill copy is asserted with targeted `contains` checks (not snapshots) so that deleting a specific instruction reads as a regression rather than an edit. Scope each assertion to the instruction's heading section — sibling sections repeat phrases, so a whole-document `contains` can still pass after the instruction is gone.

A text assertion on a **shell or jq script** has a similar hole: the literal it looks for may also sit in a comment, often the header that explains the same decision, and then the test stays green after the code line is deleted. Strip whole-line comments (first non-space character `#`) before asserting, then delete the line under test and watch the test go red. If the script holds a heredoc or multi-line string whose lines start with `#`, stripping would cut real content; ask before relying on it.

The same hazard has a rendering form: the buffer-search helpers in `src/tui/tests/helpers.rs` scan **every row of the whole terminal buffer**, not the overlay's rect. An overlay whose bottom rows are clipped off still satisfies an assertion for a bare `"close"` or `"cancel"`, because the board's own footer hint bar is drawn outside the popup and uses the same words. Assert the overlay's exact wording including its bracketed hints (`"[q/Esc] close"`), and run any new overlay assertion against the unfixed code first to confirm it really goes red.

An inline `#[cfg(test)] mod` that grows past ~200 lines moves out of the file. For `foo.rs` the body goes to `foo/tests.rs` behind `#[cfg(test)] mod tests;`, which keeps the module path, so `use super::*`, private access and insta snapshot names are unchanged (`src/dispatch/bump/tests.rs`). A module with many test files uses a `tests/` directory instead, as `src/store/tests/` and `src/mcp/handlers/tests/` do. A test file past ~2,000 lines splits into child modules by family, with helpers two or more children use kept in the parent. An integration target keeps its `tests/<name>.rs` entry and points each child at `tests/<name>/<child>.rs` with `#[path]` (`tests/spacetime_module.rs`), so its `--test <name>` stays valid.

When you split a test file, children reach the parent's helpers and imports through `use super::*`, private `use` lines included. A helper that a child already used before the split belongs in the parent, not in a sibling child. Specs cite tests by file and symbol, so run `./scripts/check-doc-symbols.sh` after the split and point each citation at the new child path. If `main` changes the original file while you split it, replay its changes onto the children function by function rather than resolving hunks.

Test code has three shapes here: test directories (`src/store/tests/`), sibling test files (`src/dispatch/bump/tests.rs`), and inline `#[cfg(test)]` modules inside production files. A `#[cfg(test)]` can also gate one helper near the top of a file whose test module sits far below. So a script that splits test from production code by filename, or cuts a file at its first `#[cfg(test)]`, reports wrong numbers with no error. Counting braces to find a module's end breaks on braces inside string literals. To learn whether something is compiled into the binary, change its gating and build without test targets.

`clippy.toml` sets `allow-unwrap-in-tests` and `allow-expect-in-tests`, so a `#[test]` function and anything inside a `#[cfg(test)]` module may call `unwrap()`/`expect()` without an attribute. The exemption stops there. A helper gated by `cfg(any(test, feature = "test-support"))` (`Store::give_agent` in `src/store/mod.rs`) and a helper outside a test module carry their own `#[expect(clippy::expect_used, reason = "...")]`, and each `tests/` integration crate lists what it trips in one `#![expect(...)]` at its root. The whole scheme is "Lint exemptions" in `docs/conventions.md`. An `#[expect]` that is no longer needed fails `cargo clippy --all-targets -- -D warnings`, but a clean incremental run can miss that; see "A clean incremental `cargo clippy` is not evidence a lint stopped firing" in `docs/conventions.md`.

**`test-support` is a default feature.** Every plain `cargo build`, `cargo check`, `cargo test` and `cargo clippy` compiles `TaskBuilder`, `Store::give_agent` and the module crate dependency. Only `--no-default-features` leaves them out: the release builds, `cargo install` in the README, and the gates' first clippy run, which is how a helper that only `test-support` code calls still fails as dead code. To check the release side by hand, run `cargo clippy --no-default-features --lib --bins -- -D warnings`.

**A tool's refusal is a result, not `resp.error`.** `tools/call` returns most tool errors as a result with `isError: true`, so `resp.error` is `None` and the error code is not visible. Read them with `error_message` or `assert_error` (`src/mcp/handlers/tests/mod.rs`).

## Removing code

Removal has its own test-first order. To remove a key, mode or variant: write a test that asserts it is gone and watch it fail against the current code; delete the production code and watch the test pass; then delete the old positive tests, which no longer compile.

When a dead method's own tests are its last callers, port the tests that still matter onto the surviving API and run the full suite **before** deleting anything. Both paths exist at that moment, so a green run shows the ported test still checks the same behaviour. A green run after the deletion only shows that it compiles. Then delete, and let the compiler and `cargo clippy --all-targets -- -D warnings` show that nothing else called it.

Before deleting a test outright instead of porting it, find its twin on the surviving path and read it; do not assume one exists. Most such tests are duplicates, but the ones that are not are exactly the rules that go silently untested. List the rules the dead path enforced (a sub_status reset, a transition side effect, a watcher notification, an epic recalculation) and find a live test for each.

## Tests that pass for the wrong reason

Each of these went green against broken code. Before trusting a new test of this kind, break the code on purpose and watch it go red.

- **A concurrency test's writer must outlive the reader.** A writer that runs a fixed number of iterations can finish before the reader under test starts, so the race never happens. Loop the writer until the reader signals it is done (an `AtomicBool` the reader sets). If only a sleep or a timing measurement would force the overlap, stop and ask: both are banned in tests (below).
- **A mock panic inside `spawn_blocking` is swallowed.** `MockProcessRunner` panics on a call with no queued response, which normally fails the test. Behind `spawn_blocking` that panic becomes a `JoinError`, the caller falls back to its default, and a test asserting the default passes. When you add a subprocess behind `spawn_blocking` to a path existing tests cover, give at least one of them a runner that answers the new call, and assert the answer reaches the result.
- **A host's store wait runs on real time.** The service's waits for the rows (`TaskService::wait_for_seeded_rows` in `src/service/tasks/dispatch.rs`) time out at the row's deadline in real tokio time, even under a `FixedClock`. A test that never moves the rows hangs for minutes instead of failing, as a red-phase run on old code does. Serve on a spawned task and stop feeding faults once it has finished: `serve_through_report_faults` in `src/service/tasks/tests/dispatch_requests.rs`.
- **A fake server must not wait forever.** A test whose server thread blocks in `accept` hangs when the code under test never connects, as a red-phase stub does, and the hang looks like a slow build. Connect once from the test before joining the thread: `OneReply::request` in `src/startup/store_pin_tests.rs`.
- **A noticed drop leaves the rows in place.** `SharedRows::mark_unseeded` (`Store::notice_the_drop` in tests) makes the rows incomplete but keeps them, so a read still answers and a test of "an empty read must not mean absent" can pass against broken code. Clear them too (`Store::lose_the_connection`) when the wrong answer needs an absent row. A drop between the MCP entry check and a handler's reads cannot be staged through `tools/call`: call the handler directly with the rows already incomplete, as `src/mcp/handlers/tests/tasks/dispatch_requests.rs::dispatch_task_on_rows_dropped_past_the_gate_says_not_connected` does.
- **There is no paused tokio clock.** The crate does not enable tokio's `test-util`, so `#[tokio::test(start_paused = true)]` does not compile. End a wait through the rows instead (a reseed, or the host's reports, as `dispatch_task_warns_of_hidden_work_read_at_entry_through_a_reconnect` does), or call the helper the wait uses directly (`the_answers_task_ref_is_the_entry_one_when_the_rows_cannot_show_it`).
- **Test a poller itself, with its interval as a parameter.** A rule that counts reads or ticks breaks if the poller sends only changed results, and a test that calls the adopt function directly cannot see it. `spawn_agent_list_poller` (`src/agent_tree/run.rs`) takes its interval as an argument and is tested with a short one in `src/agent_tree/tests/agents.rs`.
- **A flipped default leaves old tests passing on it.** When a default that shared fixtures inherit changes, tests written for the old value can pass under the new one without testing what they claim. Pin the old value in the shared fixture and test the new default in its own test: `KeyRig::with_agents` (`src/agent_tree/tests/mod.rs`) pins the `all` filter, `with_agents_fresh` keeps the fresh pane's default.
- **`handle_refresh_tasks` returns early on an unchanged task list.** A board test that expects the epic fold-move pass (`move_skipped_epic_folds`) must drive it with `handle_refresh_epics` or a real task change; a task refresh with the same tasks never reaches it.
- **Tree-picker keys before the first draw select nothing.** The tree widget moves over the rows it last drew, so select-first or `j`/`k` sent before the picker is rendered leaves its selection empty instead of moving the cursor. Picker tests that picked the no-parent row this way passed only because an empty selection used to mean "no parent"; it is now an error. The pickers already open on a row: assert that row, as `src/tui/tests/move_task.rs::start_move_to_epic_without_current_epic_starts_on_no_parent` does, or render the board before sending tree navigation keys.
- **A dead tmux pane always reads its cursor as hidden.** With `remain-on-exit`, a pane whose process exited answers `#{cursor_flag}` with `0` whatever the process left behind, so it cannot show that a process gave the cursor back. `#{pane_dead_status}` and `#{alternate_on}` do reflect the process: `tests/tmux_agent_tree_signal.rs` reads those two.
- **Extra calls on a scripted path break many tests at once.** See "Driving a dispatch: `DispatchScript`, never a hand-written queue" in `docs/conventions.md`.

## Fixture rules the store enforces

- **A task's sub_status must fit its status.** The store refuses a created task whose sub_status does not fit its status. A fixture that creates a task carries its status's default sub_status (`active` for Running, `awaiting_review` for Review, `none` for the rest), never an empty string or a blanket `none`. Seed reducers reset an unfit pair instead of refusing it (`spacetime/module/src/tasks_epics.rs::with_fit_sub_status`).
- **An epic's own patch never re-derives that epic's status.** `patch_epic` and `update_epic` recalculate only the parent chain, so a status set by hand stands (`epics.allium`: `RecalculateEpicStatus`). `patch_task` recalculates only when the task's status really changes. A test that seeds an epic's status by patch and expects re-derivation triggers it through a child write, such as creating the epic's last child after seeding.
- **Give a task an agent before its window or hook stamps.** The live-session facts live on the task's current agent, and setting one on a task with no agent is refused. Over the in-memory store call `Store::give_agent`; against the real module, run `backfill_agents` after seeding a worktree. A fresh agent already carries an activity stamp from its claim, so assert that a write did not move the stamp, not that the stamp is absent.

## Board visuals coverage

Which tests enforce the colour and frame rules in `docs/specs/board-visuals.allium`, and which of its claims no test covers. Naming a test here couples this list to it: renaming or deleting one must update this list, and `./scripts/check-doc-symbols.sh` fails the pre-push hook when a name stops resolving.

Most of it renders a board to a buffer and reads colours back off it, the right instrument for a claim about what reaches the screen. The two border tests in `src/tui/ui/kanban/cards/tests.rs` instead call `state_border_color`, a helper too narrow to re-export, so they are tested in the module that owns it.

| Test | What it pins |
|---|---|
| **`src/tui/tests/rendering/palette_and_frames.rs`** | |
| `board_ground_is_uniform_across_columns` | uniform neutral ground |
| `neutral_ramp_is_strictly_ascending` | the three-step ramp |
| `board_ground_is_recessed_below_terminal_background` | the unfocused ground sits below the terminal background |
| `selection_does_not_lift_the_fill` | a selected card's fill equals a resting one's |
| `resting_card_border_is_neutral` | every column, through the identity lookup, none special-cased |
| `every_card_frame_is_lit_by_the_card_surface` | all four corner glyphs |
| `cards_are_inset_by_one_cell_of_column_ground` | margin width, its ground colour, and the lit rail inside it |
| `card_frame_carries_state_and_the_cursor_outranks_it` | the whole border rule on one board (see below) |
| `only_the_selected_card_has_the_cursor_white_frame` | at most one white, healthy frames neutral, no identity hue on any frame |
| `no_column_leaks_an_identity_hue_onto_a_card_frame` | the cross-column companion: all tasks healthy, so the board is one white and neutrals |
| `epic_cards_carry_purple_identity_and_a_bold_title_at_rest` | a resting epic's stripe is PURPLE, not its column's hue, and its title is bold |
| `selected_epic_frames_in_the_cursor_white_not_purple` | the selected epic frames white, and every frame is white or neutral |
| `an_epic_frame_never_takes_a_state_colour` | an epic beside a crashed task frames neutral, with the cursor in a third column so the cursor rule cannot mask the answer (`EpicFramesAreOnlyWhiteOrNeutral`) |
| `flat_view_epic_breadcrumb_is_purple` | the flattened epic-header row's title is epic purple |
| `a_card_spends_four_cells_of_its_column_on_chrome` | rendered content width against column width: exactly four apart |
| `unfocused_column_header_keeps_its_identity_colour` | an unfocused header label keeps its hue |
| `header_bar_stops_at_the_column_separators` | no header fill covers a separator cell, at five terminal widths |
| `select_all_checkbox_fill_is_neutral_in_every_column` | the checkbox fill in every column equals a resting card's border |
| `header_fill_is_uniform_across_columns` | same fill in every column at a focus state, no hue |
| `header_label_is_hued_in_every_column_at_both_focus_states` | no label collapses into its fill, and no two columns share a label colour |
| `focused_header_label_is_brighter_than_unfocused` | focus moves the label's brightness |
| `each_header_label_keeps_its_column_hue_signature` | each label keeps its source hue's channel ranking at both focus states |
| `column_top_rule_is_hued_only_while_focused` | focused rule in the identity hue, unfocused in the neutral grey, no third colour |
| `epic_view_tints_the_enclosing_panel_but_not_the_column_grounds` | an epic view's enclosing panel is the faint purple mode tint, and the column grounds inside it stay neutral |
| `scroll_indicators_follow_the_column_top_rule` | the focused column's overflow arrow is hued, an unfocused one's grey |
| **`src/tui/tests/rendering.rs`** | |
| `focused_column_ground_is_distinct_from_unfocused` | the focus step on the ground is visible |
| `ci_status_badge_is_coloured_by_state` | the three CI badges read back green / red / yellow; an ordinary label and an unknown `ci:` value read back muted |
| `render_v2_task_card_shows_stripe` | the quarter block ▎ is present and the half block ▌ absent |
| **`src/tui/tests/rendering/selection_reorder_and_flash.rs`** | |
| `render_card_message_flash_shows_envelope` | the flash's glyph |
| `message_flash_envelope_outlives_the_old_three_second_window` | the glyph is still drawn well past a short window |
| `message_flash_expires_once_past_its_ttl` | past the threshold: swept, and no longer drawn |
| `message_flash_render_and_sweep_share_one_threshold` | the sweep and the renderer read one duration |
| `message_flash_never_colours_the_card_frame` | a live flash leaves the frame alone |
| **`src/tui/tests/rendering/new_task_signal.rs`** | |
| `unseen_task_card_shows_signal_glyph` | ◆ in SIGNAL on an unseen task's title line |
| `unseen_task_card_stripe_keeps_column_hue` | the task stripe is untouched |
| `epic_on_the_path_to_an_unseen_task_is_marked` | every epic whose subtree holds one, however deep |
| `marked_epic_stripe_is_signal_not_purple` | the epic stripe takes SIGNAL |
| `epic_mark_clears_when_the_last_unseen_task_below_it_is_seen` | derived, not stored |
| `signal_never_colours_the_card_frame` | the frame stays neutral or cursor white |
| `cursor_landing_on_an_unseen_task_clears_only_it` | entering an epic clears only the card the cursor lands on |
| `cursor_on_a_marked_epic_clears_nothing` | the epic mark is derived |
| `moving_the_cursor_onto_an_unseen_task_clears_it` | a key that moves the cursor |
| `a_refresh_that_slides_an_unseen_task_under_the_cursor_keeps_it` | a cursor that did not move sees nothing |
| `a_key_with_the_cursor_on_an_unseen_task_clears_it` | the next key after such a refresh sees it |
| `a_key_in_an_overlay_sees_nothing` | a key outside the plain board clears no mark |
| **`src/tui/tests/rendering/bookmark.rs`** | |
| `bookmarked_task_card_shows_bookmark_glyph` | ◆ in BOOKMARK on a bookmarked task's title line |
| `epic_on_the_path_to_a_bookmarked_task_is_marked` | every epic whose subtree holds one, however deep |
| `bookmarked_epic_stripe_stays_purple` | the epic stripe keeps PURPLE |
| `unseen_wins_the_glyph_slot_over_bookmark` | one ◆, in SIGNAL, on task and epic cards |
| `cursor_on_a_bookmarked_task_clears_nothing` | the bookmark outlives the cursor landing on it |
| **`src/tui/ui/kanban/cards/tests.rs`**, against `state_border_color` | |
| `every_indicator_claims_the_border_its_severity_earns` | every `CardIndicator` variant paired with the border it claims |
| `exactly_five_indicators_are_hard_failures` | the counts: five red, two amber, every variant in {red, amber, none} |

The two `cards/tests.rs` tests are a pair. The first walks a hand-written list of variants, for the same reason `state_border_color` matches exhaustively: a new variant forces a deliberate entry. But it would still pass if someone moved a variant into the red set and updated its expectation in the same edit, which is how a state gets promoted to a hard failure without anyone deciding to. The counts make that edit visible: it has to change a number that says six. Dispatching's entry is an explicit "no border", with its reason: it renders an amber *indicator* but claims no border, the rule's one judgement-rather-than-category exclusion, and an asserted absence is the only kind that survives someone "fixing" it.

`card_frame_carries_state_and_the_cursor_outranks_it` carries the rule, and its shape is the reason. It puts a crashed, a blocked and a healthy card on one board with the cursor *on the crashed one*, asserts amber on the blocked card, white on the cursor, neutral on the healthy one and no red anywhere, then moves the cursor off and asserts the suppressed red appears. That last step makes it a test of precedence; without it a renderer that forgot red would pass.

### Confine the measurement to the claim

Four tests here were first written wrong in the same way: **the measurement was not confined to the thing the test claims to check**, so each passed on broken code while reading as coverage.

- **By metric.** `each_header_label_keeps_its_column_hue_signature` cannot use colour distance: measured by distance, Review's correctly dimmed label lands nearer BLUE than PURPLE. Channel ranking survives linear mixing toward any neutral (BLUE is b > g > r dimmed or brightened, PURPLE is b > r > g), so it is the right fingerprint.
- **By source.** The epic tests take PURPLE as a literal, not from the Review column's identity lookup, though the two share the token. Sourcing it from the column encodes the conflation the test disproves.
- **By region.** `flat_view_epic_breadcrumb_is_purple` at first counted purple cells across the whole buffer, and the epic *card* is purple too, so it passed with the header drawn in grey. It now finds the row by the epic's title followed by its rule and reads only that row.
- **By source of truth.** `select_all_checkbox_fill_is_neutral_in_every_column` first compared the rendered fill with the accessor the renderer itself calls, so a wrong-*neutral* change moved both sides together. It now asserts what the spec claims, the same neutral as a resting card's border. A spec claim "X is the same value as Y" is asserted against Y, not against whatever X reads. A test that needs new access to production internals is often reaching for the wrong side of the claim.

Before trusting one of these, check that its measurement can tell its subject from everything that looks similar: the right metric, sourced independently of the claim, read from the right region, compared against the specified value. All four survive mutation testing of the *code*, because the fault is in the test.

Two fixture hazards:

- A card is *healthy* only if the fixture makes it so. A test that drives a tick has an inactive Running task reclassified as stale, which claims an amber border, so a neutral control silently turns amber. Seed recent activity on any card meant to rest.
- `header_bar_stops_at_the_column_separators` checks five widths on purpose: whether a misaligned header row shows depends on how the division rounds at that width, and one width can line up by chance and hide it.

The lit frame and the one-cell inset are both produced by `src/tui/ui/kanban/cards.rs::frame_card`, which paints the margin cells in the column ground. Its chrome total (`CARD_CHROME_WIDTH`) is what the title budget is reduced by, so a change to the margin moves truncation on every card.

### Claims no render test covers

- Package view's enclosing panel tint: faintly teal. `package_view_frame_is_teal_not_epic_purple` (`src/tui/tests/work_packages.rs`) asserts the CYAN frame and that no cell takes the epic purple tint, not the teal ground itself.
- That a cursor or multi-selected *task* card's title is bold. The epic case is asserted; the task case is not.
- That the new-task signal and the bookmark are per viewer. The board only receives the viewer's own rows (the store's `own_unseen_tasks` and `own_bookmarks` views), so the render path has no other person's row to draw.

Style claims are the usual gap: text is caught by the snapshots, colour and weight only by a test that reads them back. A new colour or weight claim in the spec arrives with its test, or with a line in this list.

## Keybinding tests

The drift gate, `src/tui/tests/keybindings.rs::pressing_each_key_of_each_board_row_records_the_rows_action`, builds a fresh board for each row (`apps_in`), presses each of the row's keys and requires the press to record the row's action (`KeybindingDriftGate` in `docs/specs/keybindings.allium`). A row that acts only in a sub-state, such as a board-filter key that works only on the Epics tab, needs that sub-state set up in `apps_in`'s arm for its namespace. Without it the press records nothing and the gate fails. Outside `board.normal`, a row context `apps_in` cannot set up panics instead.

Recording the right action id does not prove a remapped key works. The table lookup alone makes a remapped key record its row's id, so a handler that still reads the pressed key to pick a direction passes `under_the_remapped_table_each_key_records_the_row_that_lists_it_now`. The effect test, `under_the_remapped_table_each_key_goes_the_way_its_row_says_on_the_board`, presses the row's default key under the default table and the remapped key under the remapped table, and compares what the two presses did (`RemappedTableDrivesDispatch`). When you write such a comparison (`effect_of` does all three):

- Mask timestamps. Two boards built a moment apart differ in their fixture tasks' times.
- Render before pressing. The tree-widget pickers move only over the rows the last render drew.
- Compare cursor state, not only the drawn text. A one-row cursor move changes a style, not a symbol.

Before you bind a key, grep the tests for it as a quoted string (`"V"`), not only the keybinding table. The key-override, key-editor and help-overlay tests borrow unbound capital letters as fixture keys (`src/tui/tests/key_editor.rs`), and some tests assert that a retired key does nothing; binding the letter breaks both. A new confirm dialog also changes the counts that `src/keybindings/tests.rs::family_names_select_every_namespace_of_the_family` and `confirm_dialogs_with_a_yes_row_catch_every_other_key_as_no` assert.

More traps in key tests:

- **Assert that an override load refused nothing.** A clashing key in an override file is refused without a failure, its row keeps the default key, and the test passes on the default table. `src/keybindings.rs::loaded_table` asserts this; build test tables through it. The key an override gives a row can clash with another row's default (`E` is `create_epic` in `board.normal`).
- **Do not check a key's absence by substring.** A single-letter key such as `x` matches inside any word of the help overlay, so compare the exact key line above the row's description, not `region.contains` as `src/tui/tests/help_overlay.rs::row_problem` does for presence.
- **A hint check under the remapped table alone passes a literal key.** That table moves only paired and value-family rows, so a hand-written hint can still match it. `src/tui/tests/keybindings.rs::each_hint_names_its_row_when_that_row_alone_is_rebound` rebinds each drawn row on its own and requires every drawn key to come from a row the hint builders asked for (`HintsNameOnlyTableKeys`).
- **A mode that takes every press as data is outside two drift tests.** A catch-all row never answers a Ctrl or Alt press, so such a mode handles the unlisted press in the board's no-row fallback, and its namespace is exempted from `a_key_with_no_row_runs_nothing_and_records_nothing` and `a_modified_bare_key_with_no_row_does_nothing`, as `BoardKeyCapture` is (`CaptureTakesThePress`).
- **An MCP keybinding test needs its own live data directory.** `keybinding_search` reads the override file again on every call to show pending keys. A directory a test helper has already deleted makes every rebound row look pending, and a shared temporary path lets parallel tests see each other's file. Start the board in a per-test `tempdir` (`board_started_in` in `src/mcp/handlers/tests/keybindings.rs`).

The Rust suite checks the onboarding guide (`docs/guide/index.html`) for key parity: `src/keybindings/tests.rs::guide_declares_only_real_bindings` compares its `dispatch-keys` block with the keybinding table, so changing a key or its description fails until the guide's block matches word for word. No doc checker reads HTML. Renaming a sub-status, tag, skill or concept leaves the guide's prose and example data wrong, with every gate green; update them in the same change. `docs/specs/onboarding-guide.allium` says what the page must contain.

For guide changes, also run the standalone browser tests. They exercise the local HTML file offline, including touch controls and the walkthrough with JavaScript disabled. With Node and npm available, install Playwright outside the checkout and run from the repo root.

```bash
guide_tools=$(mktemp -d)
npm install --prefix "$guide_tools" playwright
"$guide_tools/node_modules/.bin/playwright" install chromium
NODE_PATH="$guide_tools/node_modules" node scripts/test-guide.cjs
```


## The embedding stub

Every test, unit and integration alike, gets an embedding service that returns fixed vectors (`src/embeddings.rs::EmbeddingService::serving`: `new_test` in unit tests, `fixed_embeddings` in `tests/common/mod.rs`). So a green `cargo test` proves nothing about loading and downloading the real model: a change to the `fastembed` version, its features or its TLS backend can break startup with the suite green. The same holds for any dependency whose only real use is at process startup.

To exercise the real path, add a temporary test under `tests/`. Integration tests compile the library without `cfg(test)`, so `EmbeddingService::new` is reachable there. Change into a fresh temporary directory before you construct it: the model cache (`.fastembed_cache/`) is relative to the working directory, and a warm cache skips the download. Assert that the vector has 384 values. Delete the test afterwards; it needs the network and takes about ten seconds. If it fails in a way that looks like the environment (a proxy, a corporate CA, no network) rather than your change, ask before you revert anything.

## Executables a test runs

A test that writes a script and then runs it (a stub binary, a `PATH` shim) writes it with `src/test_exec.rs::write_executable`, not `std::fs::write` plus a chmod. Linux refuses to exec a file that any process holds open for writing (`ETXTBSY`, "Text file busy"), and in the multithreaded test binary another thread can fork while the write fd is open, so the child keeps a copy until its own exec. The helper has a child process write the file, so the test process never holds that fd. A script run as `bash <script>` is only read, so it does not need the helper. `tests/` targets reach it as `dispatch_tui::test_exec::write_executable`.

## No wall-clock sleeps in tests

Tests must never sleep on the wall clock — not to "wait for" `spawn_blocking` or detached `tokio::spawn` work, and not to cross a duration threshold — and must never measure it either. Instead await a deterministic completion signal (oneshot / `Notify` / an `BoardEvent`), inject a clock, or inject the threshold. `./scripts/check-no-test-sleep.sh` (in the pre-push hook, with its own self-test) enforces this: no `tokio::time::sleep`, `std::thread::sleep` or `.elapsed()` in test code — test files *and* top-level inline `#[cfg(test)] mod` blocks. Production use of all three is unaffected (the frame-wait deadline in `next_loop_event` is a production `tokio::time::sleep`). A deadline-bounded poll may carry an `// allow-test-sleep: <why>` marker on a `std::thread::sleep` or `.elapsed()`; the marker never exempts `tokio::time::sleep`. When a test's subject *is* a deadline, bound it structurally (`tokio::time::timeout`, `Receiver::recv_timeout`) rather than asserting on measured elapsed time. See the "No `tokio::time::sleep` in tests" section of `docs/conventions.md` for the exact scoping rule, its remaining blind spot, and the canonical patterns.

## Agent-behaviour evals

`plugin/evals/` holds `claude plugin eval` cases that check what an agent does when it follows a plugin skill (today: `wrap-up`). They are **local only**: not in CI and not in the pre-push hook. Each run is a real model call on your own credentials, so the result is noisy and costs money.

```bash
./scripts/run-evals.sh                                  # all cases, 3 runs each, $3 cap
./scripts/run-evals.sh --case 'wrap-up-*' --runs 5 --max-cost-usd 5
```

`scripts/run-evals.sh` always sets `--max-cost-usd` (default 3, or `EVAL_MAX_COST_USD`) and `--runs` (default 3, or `EVAL_RUNS`), and passes other flags through. It also unsets `GRADLE_USER_HOME`, turns off the with-without baseline and keeps the HTML report local. A full run takes a few minutes, so start it in the background from a Claude Code session. The dispatch MCP server is mocked from `plugin/evals/mocks/`; a case never touches the live store.

Things that trip up a new case: an `llm` grader needs `focus: trace` or it reads only the last message; a run refuses to start ("registers more linked worktrees than can be screened") when the plugin's git directory has many worktrees, as this repo's main checkout usually does, so from a dispatch worktree copy `plugin/` into a scratch folder outside any git checkout and run `claude plugin eval <copy> --trust-plugin` with the same flags `scripts/run-evals.sh` passes, after unsetting the `DISPATCH_*` variables; Bash and git do not work inside a run, so state facts such as the branch in the prompt; the layout is in `plugin/evals/README.md`.

`plugin/` is embedded with `include_dir!`, so `plugin/evals/` is compiled into the binary too, but the installer skips it (`src/setup/plugins.rs::is_dev_only`) and removes a copy left by an older install. `plugin/evals/results/` is gitignored.

## Live Codex check

Run this check after a Codex upgrade or a change to the launch flags, session script, plugin installer or server client. It needs `codex`, `tmux` and Python 3 with `pexpect`. The regular suite skips it.

Run it from a shell that can start a private Codex app server. The Codex sandbox hides the server socket directory even from a nested test with a temporary home. If the check times out waiting for the first turn, the nested server may have refused that directory before the client started (`CodexSessionServer` in `docs/specs/dispatch.allium`).

```bash
cargo build
PATH="$PWD/target/debug:$PATH" cargo test --lib dispatch::tests::codex_launch::live_codex_session -- --ignored --exact --nocapture
```

The test installs both plugins under a temporary home. `tests/codex_queue.py` starts the real CLI against a local test endpoint. It checks that a manual session lacks the Dispatch skill, that the private server lists it, and that invoking `$dispatch:grill` on resume sends the skill body. It also checks queue delivery, interruption and hooks. On a fresh launch and on a resume, it has the agent run a command that must not reach a private tmux server or the session's own Codex server, and must still reach the network. A live model never acts on the test requests.

## Plugin mod tests

`plugin/hooks/session-state.ts` is a Claude Code mod, not a shell hook. Its tests are `plugin/tests/*.test.ts`, run by `claude plugin test plugin`; `tests/plugin_mod_tests.rs` runs that command under `cargo test` and prints `skipping` where no `claude` on `PATH` has it (CI has none). `plugin/tests/` is never installed (`DEV_ONLY_DIRS` in `src/setup/plugins.rs`). The test kit runs the mod with no real process, so a test answers `process.run`, `process.hookEnv` and `session.cwd` itself with `on(...)`.

`plugin/tsconfig.json` extends `.claude-plugin/types/tsconfig.json`, which Claude Code writes into the installed copy (`~/.claude/plugins/local/dispatch/`), not into the repo. Point an editor at the installed copy's types to type-check the mod.

What the test kit cannot show is the environment the mod's `task-status-hook` gets. A live check on Claude Code 2.1.341 (2026-12-09), with a throwaway plugin whose mod wrote `env` and `pwd` from a `session.state` hook under `claude -p`: a `$.process.run` child inherits Claude Code's own environment, so `DISPATCH_TASK_ID` and `DISPATCH_ORCHESTRATOR` arrive with or without `hookEnv()`, whose variables (`CLAUDE_PLUGIN_ROOT` and the like) are set over it; the child's working directory is the session's. Repeat the check if a Claude Code release changes `ProcessRunInit.env` ("Variables set over the host process's own environment").

## Coverage

CI's `coverage` job runs `cargo tarpaulin --engine llvm --out xml --out stdout --exclude-files 'spacetime/bindings/*' --exclude-files 'spacetime/module/*' --timeout 600 --fail-under 86` (`--out Html` locally). It is **gated**: coverage below the floor fails the job. Each tarpaulin invocation re-runs the whole suite, so both output formats come from one run — don't add a second invocation to render another format.

**The engine is part of the measurement.** On the same tree, `--engine llvm` scored 90.28% (14846/16445 lines) and the default `Auto` engine 88.54% — a ~1.8-point instrumentation difference with no code change behind it. The floor is calibrated against llvm, which is why CI pins it; quote the engine whenever you quote a number, and don't compare a local default-engine run against the CI floor.

Two paths are excluded. Generated SpacetimeDB bindings (`spacetime/bindings/`, a path dependency like the module crate) are ~7% covered and would drag the figure down for code nobody writes. The module crate (`spacetime/module/`) is a `test-support` path dependency, so tarpaulin instruments it, but its reducers run as wasm inside the live store where tarpaulin cannot see them: it scored 25.93%, with seven files at 0%, and pulled the total under the floor (85.74%, 2026-10-14). `check-spacetime-module.sh` and the live-store tests cover it instead. `--timeout 600` is per test: tarpaulin's 60s default killed the live-store tests (run 37892931546). The floor is 86; the last measurement is 92.17% (21117/22910 lines, llvm engine, both exclusions, `spacetime` on `PATH`, 2026-10-15). It is a regression tripwire, not a target: raise it by hand when a step-change in coverage makes the headroom pointless, never automatically to whatever the last run scored. Don't chase 100% on render-heavy code or `src/setup/`'s OS-interaction branches (hooks, filesystem writes) — a single file below the average is not by itself a problem.

An uncovered match arm may be unreachable rather than untested. When an upstream filter already excludes the arm's variants, the arm exists only for exhaustiveness, and no test setup reaches it through that path. Trace the value back to where it is built before writing a test for such a line; treat tarpaulin's list as a hypothesis. `docs/conventions.md` allows a guarded `unreachable!()` in that arm.

**The coverage job runs the live store.** CI installs `spacetime`, so `tests/spacetime_module.rs` and `tests/memory_caller_conformance.rs` publish real modules under tarpaulin's instrumentation. They are the slowest part of the job and what timed it out on 2026-10-09; budget for them before adding live-store cases.

Coverage is not in the pre-push hook; every *other* CI gate is, and `tests/ci_gates.rs` asserts the hook's script list and the workflow's stay in sync.

## First-time setup

Use rustup. In a fresh clone, enable the tracked hooks and install the
target and CLI that the gates require, even for a docs-only push.

```bash
git config core.hooksPath .githooks
rustup target add wasm32-unknown-unknown
cargo install allium-cli --locked --version 3.6.1
```

Until you set `core.hooksPath`, the local gate is inactive. CI still runs.
Keep hooks in `.githooks/`. The untracked `.git/hooks/` is shared across worktrees.

Install `sccache` with `sudo dnf install sccache`. Dispatch sets
`RUSTC_WRAPPER=sccache` in agent windows when it finds the binary on `PATH`
(`DispatchedAgentsShareASccacheNotATargetDir` in `docs/specs/dispatch.allium`).
Keep a separate `CARGO_TARGET_DIR` per worktree. Set
`SCCACHE_CACHE_SIZE=100G` because the cache fills and evicts at 50G.
Run `sccache --stop-server` after changing the cap so the next start picks it up.

## Verification levels

Use the command in the task's `task_search` result. In this repo,
`scripts/verify.sh` prints the level chosen by `scripts/verify-level.sh`
against local `main`, including uncommitted changes and untracked files.

| Branch changes | Checks |
| --- | --- |
| None | None |
| Only files under `docs/` outside `docs/specs/`, `docs/guide/` and `*.allium` | `scripts/gates.sh --check` |
| Anything else, including `AGENTS.md`, or no merge base | Gates followed by `cargo test --no-fail-fast` |

A rebase wrap-up lands without a push, so the hook never sees it. The
agent runs verification once before a rebase or PR wrap-up. Allow up to
30 minutes for a slot in addition to the checks themselves. The next
section covers the toolchain pin, conditional module and bindings checks,
and how to identify slot holders.

## Toolchain and pre-push hook

`rust-toolchain.toml` pins the toolchain CI uses, and only rustup reads it. A distro cargo (Fedora's, no rustup) builds with its own rustc, and clippy then reports lints CI does not have. The hook's first step, `scripts/check-toolchain.sh`, stops the push when the host rustc differs from the pin; a distro toolchain works only while its version equals the pin. On a distro toolchain, install the wasm target with `sudo dnf install rust-std-static-wasm32-unknown-unknown`. The hook's last step builds the SpacetimeDB module and hard-fails without it, with no earlier warning on a docs-only push.

On a distro toolchain whose rustc differs from the pin, `gates.sh` and `verify.sh` stop at the toolchain check, by design. Until you switch to rustup you can still run the other gates one by one (`cargo clippy --all-targets -- -D warnings`, `./scripts/check-doc-symbols.sh` and the rest of the list below), but that is not the gates' verdict: clippy may report lints CI does not.

The pre-push hook (`.githooks/pre-push`) calls `scripts/gates.sh --fix`, and the verify command `scripts/verify.sh` calls `scripts/gates.sh --check` then `cargo test --no-fail-fast` (or less, when `scripts/verify-level.sh` finds the branch changed nothing or only docs no test reads; its self-test is `test-verify-level.sh`), so a rebase wrap-up (which never pushes) meets the same gates. They differ in two ways. The hook runs `cargo fmt`, verify `cargo fmt --check`. And verify passes its base to `gates.sh` as `--module-base <base>`, which skips the spacetime module check when `scripts/spacetime-module-changed.sh` finds that the branch changed none of the check's inputs (`spacetime/module/`, `spacetime/module-tests/` with their lock files, `rust-toolchain.toml`, a root `.cargo/`, the check script itself), by the diff rule `verify-level.sh` uses too (`scripts/changed-paths.sh`); the skip prints a line naming the base. The same flag skips `check-spacetime-bindings.sh` (clippy on the generated bindings crate, which the root clippy runs do not reach) when `scripts/spacetime-bindings-changed.sh` finds none of its inputs changed (`spacetime/bindings/`, the root `Cargo.lock`, `rust-toolchain.toml`, `clippy.toml`, a root `.cargo/`, the check script). The hook never passes it, and CI runs `check-spacetime-module.sh` and `check-spacetime-bindings.sh` directly, so every push still builds the module and lints the bindings. `gates.sh` runs `check-toolchain.sh` (with its self-test), `cargo fmt`, `cargo clippy --no-default-features --lib --bins -- -D warnings` (the release feature set, where a helper only `test-support` code calls is dead code that the all-targets run cannot see), `cargo clippy --all-targets -- -D warnings`, `check-rustdoc-links.sh` (rustdoc links in `src/`; its own CI job), the three doc checkers (`check-doc-paths.sh`, `check-doc-symbols.sh`, `check-doc-headings.sh`, each with a self-test), `check-no-test-sleep.sh`, `check-conformance-ids.sh` (with its self-test; the real store's ids jump, so a conformance test aligns the twin before it replays a create: within one fn, a task, epic or learning create that makes an id must be followed by `align_next_*_id` before the next create of its kind, whatever the receivers are named; create through `create_task_both` / `create_epic_both` where you can; a create that expects a refusal is not counted, and a twin that keeps its own ids carries `allow-unaligned-create: <why>`), `check-single-write-service.sh` (a `src/service/` function, method or free, with more than one write on a `db.` receiver, including rustfmt-wrapped calls, fails unless `scripts/single-write-service.allow` names it with its exact write count and a reason; a write inside a `for`/`while`/`loop` body counts twice, a `self.<helper>()` call adds the helper's writes one level deep, and a `let store = &self.db;` rebinding is followed; the script header lists what it still misses; its own self-test; CI runs both), `check-task-window-kills.sh` (with its self-test; a plain tmux window or pane kill in non-test `src/` (any mention of a `kill_window*` or `kill_pane` outside its definition: a call, a function pointer or an import; a raw tmux command anywhere on the line, a longer string or a `format!` included: `kill-<anything>`, `killw`, `killp`, or a `respawn-*` or `unlink-window` command, which kills with `-k`, where a quote, a flag or the line's end follows it) must sit in a function `scripts/task-window-kills.allow` lists, so a task window is killed only through `dispatch::kill_task_window`; two same-named functions in one file that both kill fail, since one entry would cover both), `check-retired-ids.sh` (with its self-test; docs never cite the retired store-split step ids M2-M7, allow-retired-id: names them here), `check-home-lookups.sh` (with its self-test; a `$HOME` lookup in non-test `src/` (any `"HOME"` or `"XDG_*HOME"` literal, `env::vars()`, a `dirs::` call, a `home_dir(` call or a resolver built on them) must sit in a function `scripts/home-lookups.allow` lists, see `docs/conventions.md`), `check-shell-fallbacks.sh` (with its self-test; a `|| true`, `|| :`, `|| exit 0`, `|| return 0`, `|| continue`, `|| break`, `|| echo`, `2>/dev/null`, `2>>/dev/null`, `&>/dev/null`, `>&/dev/null`, `>/dev/null 2>&1` or `set +e` in `scripts/**/*.sh` or another file under `scripts/` with a shell shebang, other than the self-tests (a bare `[ … ]` test before `|| exit 0`, `|| return 0`, `|| continue` or `|| break` is not counted, unless it holds `$(`, a backtick, `&&` or `;`), `plugin/hooks/scripts/*` or `.githooks/*` must be listed with its reason in `scripts/shell-fallbacks.allow`, one entry per line, keyed on the trimmed line text), `check-warn-heads.sh` (with its self-test; a `warn!`/`error!` in non-test `src/`, with any bracket and a plain, raw or `concat!` message, must not interpolate a value before its message's first colon, and a `src/` with no non-test file fails, since `scripts/fetch-log-warnings.sh` files one card per head; an `allow-warn-head: <why>` comment on or directly above the macro exempts a value the feed folds anyway, such as a number), `check-statement-expects.sh` (with its self-test; an `#[expect]` for `clippy::disallowed_methods` or `clippy::let_underscore_must_use` in non-test `src/` must sit on the statement, tail expression, match arm or field it covers, not on a `fn`, `impl`, `mod` or `trait`, and not as an inner `#![expect]`; see "Dropped errors" in `docs/conventions.md`), `test-fetch-reviews.sh`, `test-fetch-cve.sh`, `check-allium.sh` and `check-spec-style.sh` (each with its self-test; below) and the spacetime module check. The checks that need no cargo, every one but the toolchain check and its self-test, `check-rustdoc-links.sh` (it runs `cargo doc`, which waits on clippy's build lock) and the module steps, start in the background after `cargo fmt` and run beside clippy. Each one's output is printed whole, in a fixed order, once clippy and the rustdoc check are done; the run fails, before the module steps, when any of them failed, and its last line names them. `test-gates.sh` pins that, through a copy of `gates.sh` with every script and `cargo` stubbed. In a script under `pipefail`, give `grep -q` a here-string (`grep -q x <<<"$s"`), not `printf '%s' "$s" | grep -q x`: `grep -q` can exit before the writer is done, and the writer's SIGPIPE then reads as no match. That is the likely cause of a one-off `check-allium.sh` failure under load, seen when these checks first ran side by side.

**Concurrent verify runs share a few slots per host.** At the gates and full levels `verify.sh` runs itself through `scripts/verify-slot.sh` (self-test `test-verify-slot.sh`), which holds one of a fixed number of slots for the whole run. The count is one for the whole host, whoever calls: the whole number in `~/.config/dispatch/verify-slots` (under `$XDG_CONFIG_HOME` when set) when that file exists, otherwise the cores divided by the 8 jobs an agent build runs (2 on a 22-core machine). The caller's `CARGO_BUILD_JOBS` does not change it, so the operator's shell and an agent count the same slots. The slots are `flock`s on files in `$XDG_RUNTIME_DIR/dispatch-verify-slots/`, shared by every worktree; each file names its holder's worktree, process and start time. A run that finds every slot busy prints `verify: waiting for a slot` with the holders, repeats it every minute, and says how long it waited once it starts. After `VERIFY_SLOT_MAX_WAIT` seconds (30 minutes when unset) it gives up with exit 3 and names the holders, so a hung holder cannot stall every verify on the host. The wait counts against the shell call's timeout, so run verify with room for it, and do not start a second run while the first waits. Inside the slot, `verify.sh` takes its level from `VERIFY_SLOT_LEVEL` only when `VERIFY_SLOT_HOLDER`, which the slot script sets to its own pid, is its parent; a level left in the environment by another run is ignored. The limit exists because several runs at 8 jobs each drove the load from 36 to 174 on 22 cores and filled swap (`docs/plans/2026-12-02-verify-speed-research.md`). The hook and CI take no slot.

**`check-allium.sh` gates the Allium specs.** It runs `allium check docs/specs/*.allium` in one invocation and fails on any `error` and on any `warning` not listed in `scripts/allium-check.baseline`; `info` diagnostics only print a count. The baseline holds the checker's known gaps, one tab-separated `file`, `code`, `message` line each, with no line number, so an edit elsewhere in a spec does not break an entry. List a warning there only when the spec is right and the checker misreads it, and put a comment beside the declaration saying why; a failing run prints the line to add. An entry the checker no longer reports fails the gate (a stale entry would absorb the warning if it came back); remove it. The gate needs `allium` exactly 3.6.1 (a pin, not a floor) on `PATH` and hard-fails without it: `cargo install allium-cli --locked --version 3.6.1`. The CI Gate scripts job installs that version.

**`check-spec-style.sh` gates the specs' tense.** The specs say what the system does, in the present tense (`docs/specs/core.allium`, "How these specs are written"). The script fails on a task or PR number (`#` and digits not glued to a word, so `owner/repo#42` passes) and on the phrases "used to", "formerly" and "was/were/has been renamed", in any line of `docs/specs/*.allium`. "No longer" is not checked: in the specs it nearly always describes runtime state, so that rule is left to review. It reads one line at a time, so a phrase split across a wrapped comment line passes; review catches that. A hit that is not history (an example of a search syntax, a quoted message) goes in `scripts/spec-style.baseline` as a tab-separated `file`, `rule`, trimmed line text; each entry covers one line, so a pasted copy needs its own; a failing run prints the line to add, and an entry no spec holds fails.

**`check-silent-revert.sh` catches a commit that undoes recent commits without saying so. It runs in CI only**, in the Gate scripts job: neither verify nor the pre-push hook runs it. For each non-merge commit in `<base>..HEAD` and each file it modifies, it looks at the file's last ten versions before the commit. The commit fails when its copy of the file equals one of those versions but not its parent's, unless its message names, by its first seven hex digits, every commit that changed the file after that version. A deliberate revert names each commit it undoes; on a failure that is not meant, the commit was built on a stale tree (558d96f2 restored four commits' code and their tests together after a hand-rebuilt rebase conflict, and every other gate stayed green), so rebuild it on its base. It does not catch a stale commit that also edits the file it reverts, a bad merge resolution (merge commits are skipped), or a file the commit adds or deletes, and it does not follow a rename, so a version a file had under its old name is not compared. A branch that changes a file and changes it back in a later commit fails too; name the first commit in the later one's message, or squash the two onto the merge-base. CI picks the base in `scripts/ci-silent-revert.sh`, which prints it: a pull request is checked from `origin/` and its target branch, a push to any other branch from `origin/main`, and a push to `main` from the commit before the push (`github.event.before`). So a commit that lands on `main` without a pull request, such as one a wrap-up rebase lands or one made by hand after a rebase conflict as 558d96f2 was, is checked after it lands, when `main` is pushed; the failure then shows on `main`'s CI run, not before the commit lands. When the push names no previous commit, sends all zeros (a new branch), or names one the clone lacks (a force push), the script checks the last 20 first-parent commits instead and says so. The wrap-up skill still forbids the hand rebuild. The job checks out the full history, and both self-tests replay real commits, so they fail on a shallow clone: `test-check-silent-revert.sh` replays `254b59c6..558d96f2` (must fail) and rebuilds the deliberate reverts `7996baf8`, `c63bba8f` and `29d20646` with messages naming what they undo (must pass); `test-ci-silent-revert.sh` checks the base each event gets and replays 558d96f2 as a push to `main` (must fail).

**Writing specs against allium-cli 3.6.1.** What the checker does not tell you:

- **After rewriting a guarantee, run `allium weed` on the changed area.** Compressing prose into an ordered list silently deletes the cases you left out, and no gate catches it.
- **A rule's trigger from another spec is reachable only when the consumer qualifies it**: `use "./other.allium" as other` and `when: other/Trigger(...)`. Qualifying the emission (`split/X(...)` in `ensures`) does not clear `rule.unreachableTrigger`. A `use` cycle is accepted.
- **A trigger raised from two specs has one owner.** The owning spec emits it unqualified, the other emits it qualified (`split/TaskClosed(...)`), and the consumer qualifies it on the owner (`when: store_split/TaskClosed(task)`). Qualify on the owner even before that spec lists the trigger under `provides`, with a one-line comment on the expected `rule.unreachableTrigger`; do not qualify on whichever emitter happens to clear the diagnostic.
- **Timers, start and exit have one source each.** Timers come from `core.allium`'s board clock surface (`BoardClockTicks`); the board's start and exit come from `startup.allium`'s lifecycle (`startup/BoardDrawn`, and one exit event with a cause: `startup/BoardExited(cause)`). Consumers listen on those, qualified, and never declare their own tick, start or exit trigger.
- **A green check does not prove the form valid.** 3.6.1 says nothing about a write to an entity field that is not declared (`epic.no_such_field = 3`), a trigger emitted with more arguments than its rule takes, a module-qualified enum literal, or `x not in SomeEnum`. Allium has no qualified literal form: write an imported enum's value bare, as the specs do. It has no membership test over an enum either, only `in` over a set literal or a collection; name a black box whose comment names the enum instead (`names_a_task_status` in `spacetime-seed.allium`).
- **`this` is not valid in a rule's `where` filter**, only in entity declarations and an actor's `identified_by`. Use a black box over the collection. An optional trigger parameter (`when: T(epic, visited?)`) does work with one-argument emissions.
- **A filter reads a bare name as the element's own field.** A derived-value parameter with the same name as a field of the element is shadowed without a diagnostic; rename the parameter. A relationship predicate cannot name the candidate row itself, only its fields, so a recursive collection (an epic's subtree) is a relationship through the parent link plus a black-box ancestry test. Removing a field's only reader in its file makes the field report `definition.unused`; say so at wrap-up rather than invent a reader.
- **A multi-statement `if` branch in `ensures` is a block**, one statement per line, as the language reference's "Conditional outcomes" example shows. Never join the statements with `and`.
- **A rule on a request trigger reads pre-patch state in its `let`s**, and an `if` in its `ensures` reads the final state, after sibling rules on the same trigger have written. To say "after the patch, before the other rules", bind a black box: `let after = patched(task, patch)` in `store-split.allium`'s `UpdateTaskDoneWritesACloseRow`.
- **A derived value cannot carry a type.** `x: T = expr` is config-only syntax; on a derived value it silences the checker but is undocumented, so do not use it. A value type named only through a black-box derived value (as when a render event is replaced by a derived value) reports `definition.unused`; it needs a comment beside it and a baseline entry. Ask before adding the entry, since a task usually requires no new warning.
- **An enum used only as literals reports `definition.unused`.** It is cleared by a contract operation that takes the enum as a parameter, called from a rule. Where two enums share literals, partition the rules on the event with `requires` so exactly one fires, each calling its own operation (`startup.allium`: `ReportTheStartupAbort`, `ReportASessionFailureAbort`). The operation must mirror a real code function; ask before adding one, never add it only to silence the checker.
- **A field an invariant constrains needs a rule writing every value the invariant names**, plus a creating rule. Writing only some of them leaves the invariant vacuous for the rest (`cli.allium`: `CliInvocation.exit` is written with all four `ProcessExit` values).
- **Moving a rule's headed `@guidance` into a contract**: give each block an `@invariant` whose first body line keeps the `-- == heading ==` text, then grep for citations of the form `Rule, "heading"` and point them at the contract. An invariant-only contract with comment-only bodies passes the check (`dispatch.allium`: `DispatchRequestServing`, `WorktreeProvisioner`). Prove the move verbatim by diffing the sorted, de-indented lines of the old and new file.
- **Reordering a spec's sections flips its "above" and "below" references.** Moving a block (Invariants above Surfaces, prose into a contract, which goes before Config) turns every "X above" or "X below" between the moved blocks the wrong way, and no gate reads them. Grep both blocks for `above|below` after the move.
- **Trust the CLI over the editor while you edit.** Mid-edit, the editor's live diagnostics can report "rule must define a when: trigger" or "should include an ensures: clause" on rules you did not touch. `./scripts/check-allium.sh` over the whole spec set is the verdict.

## SpacetimeDB module and CI details

**`spacetime/module/` is outside the workspace.** `cargo test` and `cargo clippy --all-targets` stop at the root package. The module is its own crate for wasm32. `./scripts/check-spacetime-module.sh` checks it for wasm, runs its unit tests, then runs the in-memory reducer tests (below). The pre-push hook and CI both run that script on every push; the verify command runs it only when the branch changed one of its inputs (above). It needs `sudo dnf install rust-std-static-wasm32-unknown-unknown gcc-c++ openssl-devel`.

**The board binary does not link the module crate.** `Cargo.toml` pulls it in only under `test-support`, so main board code that names a module constant fails the gates' `--no-default-features` clippy run. A constant both sides need is written twice and pinned by a test: `RULES_VERSION` (`spacetime/module/src/rules.rs`) and `BOARD_RULES_VERSION` (`src/sync/rules_gate.rs`) are compared against a live store by `a_board_connecting_to_an_upgraded_store_passes_the_version_gate` in `tests/spacetime_module/data_rules.rs`.

**Reducer tests run against SpacetimeDB's in-memory store.** `spacetime/module-tests/` is a separate crate that compiles the module's own `src/lib.rs` as a plain rlib with `spacetimedb`'s `test-utils` feature. Its `tests/` call the real reducers as a named client inside one transaction (the harness in `spacetime/module-tests/tests/common/mod.rs`), read the tables back, and move `TestClock` by hand. A reducer's decision stays a pure-function test in `spacetime/module/src/tests/`; a test belongs in `module-tests` when it needs the table writes, the transaction, the caller's identity or a timer.

- **Why a separate crate.** `test-utils` links V8, which cannot link into the module's `cdylib`, and cargo builds every crate type even for a path dependency. The crate has its own `Cargo.lock`. A build from an empty `target` with third-party crates in sccache takes about a minute and leaves about 5 GB in `spacetime/module-tests/target`; the run takes 8 seconds (measured 2026-12-04, load 70 to 170 on 22 cores). Before the merge below, a fresh `target` took 3m 11s to 3m 56s in five runs on 2026-12-04, and one run on 2026-12-02 took 12m 48s; the research doc's "Open questions" has what explains the outlier and what is still unproven.
- **One test binary.** Each test binary links V8, about 630 MB apiece, so the crate has one: `tests/main.rs` declares every file in `tests/` as a module (`autotests = false`). A new test file needs its `mod` line there, or it never compiles; `spacetime/module-tests/tests/main.rs::every_test_file_is_a_module` fails until it has one. A test module reaches the harness with `use crate::common::*;`. The module's own unit tests are not built here (`test = false`): `spacetime/module/` runs them. A filtered `cargo test <name>` still builds and runs them, a second V8 link; run one test with `cargo test --test reducers <name>`.- **Build environment.** A C++ compiler and the system OpenSSL headers, with `OPENSSL_NO_VENDOR=1` (the script sets it). A bare `cargo test` in the crate lacks that variable, so `openssl-sys` builds OpenSSL from source, which also needs Perl (`perl-core`). The two ICU crates are capped at `~2.1` in its `Cargo.toml` because V8's date library fails against 2.3; drop the cap when upstream moves.
- **Procedures are wasm-only.** A `#[spacetimedb::procedure]` calls host imports (the `procedure_*_mut_tx` family) that `test-utils` does not provide, so one compiled natively fails the link of this crate's test binary. Gate each procedure with `#[cfg(target_arch = "wasm32")]` (as `spacetime/module/src/config.rs::own_usage_summary` is) and test its body as a plain function.
- **A module file must not share a table's accessor name.** `mod bookmarks;` beside `#[spacetimedb::table(accessor = bookmarks)]` shadows the generated accessor trait in the glob re-export, and `ctx.db.bookmarks()` stops resolving. Name the file in the singular (`bookmark.rs`).
- **Scheduled reducers.** The in-memory host does not fire timers. A backstop test advances the clock, then calls `expire_dispatch_request` or `expire_session_request` with the timer row as the module's own scheduler, as the live host would. Called as a client, they refuse. Neither is on `ReducerCaller`, so `tests/memory_caller_conformance.rs` cannot reach them through `SdkReducerCaller`; the twin's stand-ins (`src/sync/memory_caller/dispatch_requests.rs::expire_dispatch_request`, `src/sync/memory_caller/session_requests.rs::expire_session_request`) are pinned in `src/sync/memory_caller/tests/` instead.
- **Restore reducers have no twin.** The `seed_*` reducers (`spacetime/module/src/seed.rs`) are sent only by the spacetime CLI restore (`src/spacetime/cli_store.rs`), never through `ReducerCaller`, so a `MemoryReducerCaller` twin would have no caller in main code. Their checks are tested in `spacetime/module-tests/` and against a live store in `tests/spacetime_module/`.
- **The test clock is frozen.** `TestClock` moves only when a test calls `spacetime/module-tests/tests/common/mod.rs::advance_secs`. A dispatch that finishes at or after an exit token voids it, so a token issued in the same instant as a dispatched report is void, and the exit with it is refused as invalid. Advance the clock one second after the dispatch, before the wrap-up.
- **Seed reducers refuse named clients.** They require restore authority (`require_restore_authority`), so a test calls them with `spacetime/module-tests/tests/common/mod.rs::call_as_scheduler`, as the store itself, never as a named client.
- **A rewound connect runs every later one-time migration.** A test that sets `rules_version` back and calls `stamp_rules_version_on_connect` also runs each migration added after the one it means, so a new migration can change an old test's outcome (a feed-claims upgrade test, since removed with its migration, met `spacetime/module/src/leftovers.rs::remove_second_machines_leftovers`). Test a new migration through its own `pub` function or a fresh store's first connect, and give an old fixture rows the newer migrations leave alone.
- **Whole-row deletes on a table with no primary key panic.** `Table::delete(row)` on such a table (`task_subagents`) is a host call the in-memory store does not serve, and the test fails with "Failed to get table with name". Deleting through an index (`task_subagents().task_id().delete(..)`) works, so write new module code that way. A case that reaches an existing whole-row delete in `spacetime/module/src/agent_state.rs` stays live, under `tests/spacetime_module/`.
- **Never run `cargo fmt` inside this crate.** It reaches the module by path, so its formatter also rewrites files under `spacetime/module/src/` that `main` keeps as they are, plus other test files, and that changes the `module.wasm` source stamp. Format only the files you edited, then check `git status` and revert anything else. Several test files there are not rustfmt-clean on `main` either, so `rustfmt` on one of them rewraps the whole file: when `git diff` shows lines you did not write, revert the file and format your own lines by hand.
- **Only `pub` items are reachable** from `tests/`. Go through the reducers.
- **Not covered.** Publish and automigration stay in `tests/spacetime_module.rs`; the in-memory store does not exercise either. Store-side changes still need the live-store tests whenever a rule moves into a reducer.
- **What stays live, and why (audit, task #98318).** Every remaining live-instance user needs something the in-memory store cannot give: a published module, the SDK connection, or a real process. None can move.
  - `tests/spacetime_module/publish.rs`: publish and automigration, the store's own judgement.
  - `tests/spacetime_module/subscription.rs` and `mutations.rs`: the SDK's row callbacks and subscription delivery (`src/sync/sdk_connector/`). The reducer a test calls is already covered in `spacetime/module-tests/`; what the live test adds is that the row reaches `SharedRows`.
  - `tests/spacetime_module/data_rules.rs`: a board connecting to a store upgraded by a plain publish. Needs publish plus the SDK handshake.
  - `src/spacetime/tests/managed_store_real.rs`: starts, adopts and stops a real `spacetime` process.
  - `tests/memory_caller_conformance.rs` **stays live.** It diffs the hand-written `MemoryReducerCaller` (`src/sync/memory_caller/`) against the real module through `SdkReducerCaller`. `module-tests` is a separate crate that cannot depend on the board crate, so it cannot host the memory caller. Moving the real-module side in-memory would drop the SDK path, and the SDK path is half of what the diff checks. `module-tests` proves the reducers; the conformance suite proves the board's stand-in matches them. Both are needed.
- **No restamp.** The crate lives outside `spacetime/module/src`, so adding or editing its tests does not change the `module.wasm` source stamp, unless a formatter run touched the module (above).

Two root-level tests watch the module from outside:

- `src/spacetime/tests/module_schema.rs` reads the module's tables from its source; the snapshot fixtures take their column lists from it.
- `tests/spacetime_module.rs` publishes the module into a throwaway server when `spacetime` is on `PATH`.

**The live-store tests of one binary share one server, with a database and a CLI identity per test** (`tests/common/spacetime_instance.rs`). `Instance::published` builds the working-tree module once per binary and uploads it over HTTP. The `spacetime publish` CLI costs about 10 CPU-seconds per call even for a built wasm, and a server's first compile of a wasm costs about 7 more, so a publish per test on a server per test made these binaries CPU-bound (2026-12-04: about 900 CPU-seconds, 80s wall under load). Tests about publishing or migration call `Instance::publish`, the real CLI path. The shared server lives as long as the test process, so `--test-threads=1` does not restart it per test. It runs under a small `sh` reaper that kills it and removes its directory when the test process's end of the reaper's stdin closes, which a drop does and which exiting does for a server never dropped. The cold-start measurement starts a server of its own (`Instance::published_on`), so it never measures a warm one.

**The board embeds a committed prebuilt `src/spacetime/module.wasm`.** After any module change, run `./scripts/build-managed-module.sh`. The hook, CI and `cargo test` check a source-hash stamp beside the wasm, not the wasm bytes, which differ per machine. The stamp hashes every file under `spacetime/module/src`, test files included, so a test-only change there needs a restamp too.

**That check fails spuriously mid-merge.** It publishes the committed module and automigrates the working tree's over it. With a merge resolved but not committed, it reports every difference the merge brought in. Commit the merge, then re-run. See `spacetime/module/README.md`.

**Its baseline is `HEAD`'s module, not `main`'s.** Once your module change is committed, it automigrates the module into itself and passes whatever the change did. To check the upgrade from `main`, commit everything, then run `git checkout --detach main && git checkout <branch> -- .`, run `cargo test --test spacetime_module -- automigrates`, and return with `git checkout -f <branch>`.

**Changing the module means regenerating the client bindings.** Run `./scripts/regenerate-spacetime-bindings.sh` and commit the result. CI never runs it, because it needs the `spacetime` CLI. `src/spacetime/tests/bindings_parity.rs` fails when a table or reducer exists on one side only. Absence in the module is a sentinel (`""`, `0`), not a null, because SpacetimeDB SQL cannot filter on an optional column. `SharedTable::sentinel_columns` holds the list and the reasoning.

**Name a module file apart from every table accessor.** The table macro generates a trait named after the accessor, so a module named like one (`learnings.rs` beside `accessor = learnings`) breaks every `ctx.db.learnings()` call. Split by domain with a different name (`learning.rs`). A test that reads the module's source as text must read every file in `spacetime/module/src/`, not one. Ask before a split that moves the table macros.

**A new module table must be classified.** `src/spacetime/tests/module_schema.rs::the_module_declares_every_shared_table_and_nothing_else` fails until the table is a snapshotted `SharedTable` or is in that test's exclusion list; per-person and in-flight state goes in the list. The bindings-parity test leaves private tables out by itself. When an existing reducer needs more input, prefer a new reducer to widening its arguments: widening breaks every caller and the generated bindings.

**Known gap: the memory twin does not apply the views to the board's rows.** `MemoryReducerCaller` pushes every row it writes into `SharedRows` unconditionally, so a test over it cannot fail on a board-side delivery bug, such as a bookmark of another identity reaching the board. The view bodies themselves are shared with the module (`src/sync/memory_caller/views.rs`) and tested in `spacetime/module/src/tests/views.rs`; recomputing the board's rows from them after each apply is not done (task 98853, finding Y5).

**A live-store test sees only the rows its board's views deliver.** The views serve every row but the unseen marks and bookmarks, which reach the board only for its own identity. Every wait on subscription rows needs a timeout (`tokio::time::timeout`, as `src/runtime/tests/startup_smoke.rs` waits on `ROW_DEADLINE`); without one a row that never arrives hangs the whole run.

**A new refusal in a reducer is mirrored as the live caller reports it.** Some `SdkReducerCaller` wrappers read a refusal as a no-op value rather than an error, and some never call the reducer for an input they ignore. Read the live caller's mapping for that reducer before writing the twin, and add a conformance scenario that makes the refused call on both sides; nothing else catches the drift (`tests/memory_caller_conformance/bookmarks.rs` refuses a stranger's bookmark on both sides).

**A twin of a reducer with several parts checks every part before it writes.** The module rolls a refused reducer back; the twin cannot, because each write also pushes rows into `SharedRows`, which has no snapshot to restore. So the twin runs each part's check first (`patch_epic_row` with `check_only`, the module's `check_*` functions) and writes only once all pass, as `src/sync/memory_caller/grouping.rs::apply_edit_epic` does. Name in its doc comment any case where an earlier write could change a later check's answer.

**Names each side picks differ between the store and the twin.** An orchestrator's name is chosen on each side, so a call that names it is made per side with that side's name, and a refusal quoting it is compared by substring, not equality (`tests/memory_caller_conformance/orchestrators.rs`).

**A new task-move path goes in the move-path table.** `tests/memory_caller_conformance/move_paths.rs` runs every path that moves a task between epics (`set_task_epic`, `update_task`, the repo reroute, `regroup_epic`, `flatten_epic`) against one set of rules on the module and on the twin. `every_task_move_site_in_the_module_is_in_the_table` fails when a module function writes a task's `epic_id` (a `Task { epic_id, .. }` literal or `.epic_id =`) and no row covers it, so a path that forgets the unseen mark is caught too; inserts are listed in `NOT_A_MOVE` with a reason.

**A live-store test subscribes before it writes.** `SdkReducerCaller` refuses every write until the connection's initial subscription has applied (`sync.allium: AWriteWithNoConnectionIsRefused`), so a test that calls `connect` and then writes fails with "not connected". Call `subscribe` first, as every second-user connection in `tests/memory_caller_conformance/` does.

**Forging identity in a conformance test.** `SdkReducerCaller` finds a created row by reading it back by `owner` and `created_by` (`src/sync/sdk_connector/outcome.rs::matches_create`), so a create with a forged owner is not found and fails as "outside this board's subscriptions". Forge only on calls with no read-back (`set_task_epic`), and cover forgery on create in `spacetime/module-tests/tests/identity_stamping.rs`. The same read-back breaks when a reducer starts rewriting a column the client sent: the row no longer matches what was sent, and the create fails with the same error. Drop that column from the matcher, as `matches_create` drops `epic_id` for the per-repo routing, and cover the change with a live-store test, because the memory twin has no read-back to fail. The store stamps a create with its caller, so a row owned by another user needs a second user: the move-path world (`tests/memory_caller_conformance/move_paths.rs`) connects a second user and gives the twin a second caller, `MemoryReducerCaller::as_user`, that shares its tables.

**The live-store tests skip without `spacetime`, except under CI.** `tests/spacetime_module.rs`, `tests/memory_caller_conformance.rs` and `src/spacetime/tests/managed_store_real.rs` skip when `spacetime` is not on `PATH`, and fail instead when `CI` is set (`spacetime_available_or_skip` in `tests/common/spacetime_instance.rs`, the same rule as `tmux_available_or_skip`). The Test and Coverage jobs both install the pinned CLI, so they run for real in both.

**Startup smoke tests.** `src/runtime/tests/startup_smoke.rs` runs the real composition root, `TuiRuntime::bootstrap`, against a throwaway `spacetime start` (`src/runtime/tests/live_store.rs`, same skip rule as above). Every other bootstrap test uses the in-memory stand-in, so these are the only tests that catch a change which makes the operator's next launch abort. Design: `docs/superpowers/specs/2026-10-26-startup-smoke-test-design.md`.

- `a_fresh_install_starts_against_a_real_store`: no `host.json`; startup publishes, connects, mints the identity, and sees a task it wrote again after a restart.
- `an_upgrade_from_the_previous_store_keeps_every_task_and_epic`: starts a copy of the saved store for the module local `main` had where this branch left it (`git merge-base main HEAD`; `main`'s current module once the branch merged it), and checks the same user sees exactly the ids in its `expected.json`. It always publishes, as the store's owner. On a branch that changes the module that is a migration; on one that does not, it only republishes, so green there proves nothing about automigration. The test prints which ran.
- **The previous store is saved by test runs, never committed.** Only a build of a module can write rows into a store running it, so each test run builds a store from its own module once (`own_module_store`) and saves it in `.test-stores/<module hash>/`, beside the checkout's shared git directory (every worktree shares it; `.gitignore` keeps it out of git). The cache keeps the five most recently used entries (`src/runtime/tests/store_cache.rs`). A branch's own store is saved by its verify run, so it is there when the branch lands. With no saved store for that module, or no local `main`, the upgrade test prints `skipping` (shown only under `--nocapture`) and passes. Abandoned builds (`.building-*`) are removed after an hour. In CI each saved store is its own `actions/cache` entry, keyed by its module hash: the Test and Coverage jobs fetch full history and a local `main` for the merge base and restore that module's store, and only the Test job on `main` saves the store it built.
- **Never pick a port by bind-and-drop.** A port free when picked can be another test's by the time the store binds, and the managed path's readiness probe then adopts that store. Start a standalone store on port 0 and read the port from its stdout (`LiveStore::start`). Where the managed path must be told an address up front, the test proves the listener is its own store (`listener_runs_with_arg`, over `--data-dir=`) and starts over when it is not. A test whose fake spawner never binds uses `UNUSED_ADDRESS`; where the code under test picks the port itself (`src/cli/store_import.rs::dump_from_own_copy`), that fake answers `listener_is_ours` with `Ok(false)`, since any listener there is another test's.
- **A retry test forces one failure, not all but one.** Forcing N-1 of N attempts to fail leaves one real attempt, and a real port race under the loaded full suite then fails the test. Force a single failure so the remaining attempts absorb real races (`src/cli/store_import/tests.rs::a_port_lost_at_the_start_is_retried_on_a_fresh_port`).
- **Generated binary test data goes in a gitignored cache shared by the worktrees**, as `.test-stores/` does, rather than committed and rotated by hand. When weighing a commit of one anyway, quote its git growth as the compressed size (`git cat-file --batch-check='%(objectsize:disk)'`), not the working-tree size: an 8.6 MB fixture cost about 1.8 MB of history per rotation.
- **Never the operator's store or key.** Each store gets a free port, its own data directory, CLI config and JWT key pair. Without explicit key paths `spacetime start` signs with `~/.config/spacetime/id_ecdsa`; `tests/common/spacetime_instance.rs` passes them too.

**They run under tarpaulin too.** Tarpaulin builds the tests with `RUSTFLAGS=-Cinstrument-coverage`, and `spacetime publish -p` builds the module with cargo. Inherited, that flag fails the wasm build with "can't find crate for profiler_builtins" (task #4909). `spacetime_command` drops `RUSTFLAGS`, `CARGO_ENCODED_RUSTFLAGS` and `LLVM_PROFILE_FILE` from every `spacetime` call, so route new calls through it. A local `cargo tarpaulin` with `spacetime` on `PATH` therefore runs them, and is slower.

**Live-only wiring.** The SDK's row callbacks (`src/sync/sdk_connector/wiring.rs`) and the bodies of the reducer calls (`src/sync/sdk_connector/callers.rs`) run only on the SDK's event context, which a live store produces. Only the live-store tests reach them, which is why the Coverage job installs `spacetime`. The row-retire rules they call live on `SharedRows` and are unit-tested there; the "no connection" refusal of every caller is tested in `src/sync/sdk_connector/tests.rs`. The signal handler, health watcher and input thread in `src/runtime/mod.rs` need a real process or terminal and are left to the live tests.

**CI jobs.** `.github/workflows/ci.yml` runs Test, Clippy, Rustdoc links, Format, Coverage, Gate scripts and a release Build per shipped target (the same `cargo build --release --locked --no-default-features` that `release-please.yml` runs, so a link failure shows on the PR). `scripts/check-rustdoc-links.sh` has its own job because it needs the compiler; it runs `cargo doc --no-deps --document-private-items` and fails on an unresolved intra-doc link outside the generated bindings. Gate scripts mirrors every `scripts/*.sh` check in `scripts/gates.sh`, in the same order, and also runs the silent-revert check, which the gates leave out; `tests/ci_gates.rs` fails if the hook gains a script CI does not run, or if the silent-revert check moves back into the gates. The Test and Coverage jobs install a pinned `spacetime` CLI and hard-fail if it lands at another version, so the live-store tests run for real.
