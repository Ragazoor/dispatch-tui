# Dispatch

Terminal kanban board for dispatching Claude Code and Codex agents into isolated git worktrees via tmux.

**Stack**: Rust (2021 edition), ratatui TUI, SpacetimeDB shared store, Axum HTTP/MCP server, tokio async runtime.

**Live data is in SpacetimeDB.** Dispatch has no SQLite; query tasks through the MCP tools (`task_search`). See "Where the live data is" in [docs/reference.md](docs/reference.md).

Edit this guide in `AGENTS.md`. Codex reads it directly. Claude Code imports it through `CLAUDE.md`.

## Build & Test

**Before a rebase or PR wrap-up**, read the *Verify command* line in
`task_search`. Never take it from this guide. Run it yourself once and require
green. `session_wrap-up` neither runs nor checks
it. Skip it on the done path and never repeat it after rebase. Allow up to
30 minutes extra for a host slot. Wait for the first run, never start a second.
See [verification levels](docs/testing.md#verification-levels) and
[where the command is stored](docs/reference.md#verify-command).

**If an unrelated failure blocks verification**, including a broken `main`,
coordinate before wrapping up. Use `task_search` and available session messaging
to find others fixing it. If nobody is, propose a fix or create and dispatch a
task. Use judgement, but neither stop there nor bypass the failure alone.

**Before wrap-up**, run both `git log --oneline main..HEAD` and
`git log --oneline HEAD..main`. Compare with local `main`, never `origin/main`.
Skim incoming commits' content beyond the file list. If you need the changes
or must resolve a conflict, use `git rebase main` on an unpushed rebase path
(as here). Never `git merge main` on that path. Wrap-up drops merge commits
and their conflict resolutions. Otherwise merge. A moving base alone is no
reason to rerun the suite. See [conventions](docs/conventions.md#main-moves-while-you-work).

**Run the suite in the foreground** with
`cargo test --no-fail-fast > /tmp/t.txt 2>&1; echo $?`. Allow ~6 minutes cold,
~60 seconds warm. Never pipe it into `tail`, `head` or `grep`, which can mask
failure. Without `tmux` and `spacetime` on `PATH`, their tests can skip and
pass. See [running tests](docs/testing.md#running-tests) for retries and targets,
and [testing](docs/testing.md) for placement, snapshots, the no-wall-clock-sleep
rule and coverage (always `--engine llvm` with CI exclusions).

**Root tests miss the separate wasm crate** `spacetime/module/`. After module
changes run `./scripts/build-managed-module.sh` and
`./scripts/regenerate-spacetime-bindings.sh`. See
[module checks and CI](docs/testing.md#spacetimedb-module-and-ci-details)
for the committed wasm and the separate reducer tests in `spacetime/module-tests/`
(requires `gcc-c++` and `openssl-devel`).

### First-time setup

Run `git config core.hooksPath .githooks` on a fresh clone. Never add hooks
directly to the shared, untracked `.git/hooks/`. Follow
[setup](docs/testing.md#first-time-setup) for rustup, the wasm target, Allium
and sccache. Never share a `CARGO_TARGET_DIR` across worktrees.

**Use [Conventional Commits](docs/conventions.md#conventional-commits)** from
the start. `.githooks/commit-msg` rejects other subjects. Run `cargo fmt` before
committing at the repo root only. Running it inside `spacetime/module/` reformats
unrelated files and stales the wasm source hash. The
[pre-push hook](docs/testing.md#toolchain-and-pre-push-hook) formats in place
without `--check`, which can leave unstaged changes. Run the tests yourself
before pushing. The hook omits them.

### CI

CI mirrors the gates and adds tests, release builds per target and gated
[coverage](docs/testing.md#coverage).

## Running & Debugging Locally

`cargo run -- tui` needs `tmux` on `PATH`. Outside tmux it starts its own `dispatch` session; where one exists it restarts the board and the agent windows survive. See `docs/specs/startup.allium`.

**Point dev runs at a throwaway data directory, store and port**: `cargo run -- --data-dir /tmp/scratch --spacetime-server http://127.0.0.1:3099 tui --port 8899` (stand up the store as "Running & Debugging Locally" in `docs/reference.md` describes). **A bare `cargo run -- tui` runs the *managed* store: it adopts whatever answers on `127.0.0.1:3000` (your real store) and stops it on exit.**

**A throwaway `--data-dir` does not sandbox the run.** It redirects the data directory only; the board can still rewrite the operator's Claude Code configuration under `$HOME`, even when you work in Codex. A board on a copy of the real store also writes into the real task worktrees it resumes (`dispatch-mcp.json` in each one's git admin directory), so never resume or dispatch from such a board. Verify configuration behaviour through the tests, which use temp directories, not by running the TUI.

Dispatch launches Claude Code with its sandbox disabled
(`SandboxDisabledForDockerAndUnixSockets` in `docs/specs/dispatch.allium`).
See [sandbox troubleshooting](docs/reference.md#sandbox-historical) for
manual runs, [local debugging](docs/reference.md#running--debugging-locally)
for `app.log` (stderr belongs to the TUI), and [MCP](docs/mcp.md) for manual calls.

**Never run `tmux kill-server`, and never drive tmux by hand without an explicit `-L <unique-socket>`.** You run inside the operator's own tmux server, next to every other agent. A glob loop that matches nothing falls back to the default socket and kills them all. Test real tmux through `tests/tmux_harness/mod.rs`, which gives each test a private socket.

**`tmux display-message -p` without `-t` answers about the session's *active* window, not yours.** Pass `tmux::self_pane_id()` (`$TMUX_PANE`) as the target. Read the env at the entry point and pass it down; mock tests cannot catch this.

## Store Layering

The handles and adapters are summarised at the top of [docs/module-map.md](docs/module-map.md).

**Direction of travel:** rules about shared data belong in the SpacetimeDB module's reducers; the TUI keeps only work that needs the operator's machine (git, tmux, agent CLIs, gh, local files). Don't add new data rules to `src/service/`. A data rule lives in `spacetime/module/src/`; mirror any change to it in `src/sync/memory_caller/` and cover the pair in `tests/memory_caller_conformance.rs`. `RULES_VERSION` (`spacetime/module/src/rules.rs`) and `BOARD_RULES_VERSION` (`src/sync/rules_gate.rs`) move together, by hand; the module constant says what warrants a bump. The split, and the request rows through which the module drives host work, are in `docs/specs/store-split.allium`.

## External Dependencies

Keep `tmux`, `git`, `gh` and the selected harness CLI on `PATH` (`claude` for Claude Code, `codex` for Codex). Missing binaries can surface mid-operation. See "External Dependencies" in [docs/reference.md](docs/reference.md).

## Working With the User

The most important thing is to stay aligned with the user. The Allium specs in `docs/specs/` are the shared source of truth that alignment is expressed in — when the spec and your intent agree, you are aligned; when they don't, one of them is wrong and it must be resolved before code is written.

- **Ambiguity is a stop condition, not a judgement call.** If the spec is silent, contradictory, or open to more than one reading, ask. Do not pick the plausible interpretation and proceed. Ask once: explain the change in plain prose, put the design questions you can foresee in one batch, then decide routine implementation forks yourself, state each decision in a line, and stop again only for a choice that is irreversible or truly the user's.
- **Behaviour changes start in the spec.** Spec first, then tests, then code. This applies to UI and interaction behaviour too — that is a first-class Allium surface, not a prose note.
- **Agreement gets recorded, in one of two places.** A decision about *what the system does* goes into the relevant `docs/specs/*.allium` file. A decision about *how to work in this repo* — a convention, a pitfall, a gotcha that would trip the next agent — goes into the repo too: `docs/conventions.md`, the skill for that work, or an ADR in `docs/adr/` for a choice between alternatives. A personal working preference of the operator's goes to them as a proposed line for their global rules, never into the knowledge base (`docs/specs/preferences.allium`). A decision that lives only in the conversation is lost the moment the session ends.

Each spec filename names its domain (`tasks.allium`, `dispatch.allium`, …); `core.allium` holds the shared domain model. The `allium:tend` and `allium:weed` skills keep spec and code aligned.

## MCP Tools for Agents

The `dispatch` MCP server's tool descriptions say what each tool does; call `tools/list`, or see `docs/specs/mcp-task-tools.allium`. Writing or changing a tool: read [docs/mcp-tool-design.md](docs/mcp-tool-design.md) first. `task_create`/`epic_create` matter mainly to orchestrating agents, not to one executing a single task.

## Agent-Facing Skill Copy

`plugin/skills/*/SKILL.md` is the source of truth for Dispatch skills. Edit the source. Dispatch enables the installed plugin on launch and resume. Use `/dispatch:wrap-up` in Claude Code and `$dispatch:wrap-up` or `/skills` in Codex. Read references relative to the skill. Codex requires a current plugin and stops if discovery fails. A skill must be a directory containing `SKILL.md` (a bare `.md` is never loaded). Install path, test gates and frontmatter contract: [docs/reference.md](docs/reference.md) ("Agent-Facing Skill Copy").

The repo also has three local skills, `allium-weed-loop`, `brainstorm-features` and `repo-health-review`. Edit each skill under `.claude/skills/<name>/`, where Claude Code finds it. Codex discovers the same directories through relative links in `.agents/skills/`. If a skill is missing from the session list, read its `SKILL.md` directly. Resolve references relative to that skill. In Codex, use fresh subagents for Agent steps and ask questions in chat or through the assigned orchestrator.

## Agent Working Directory

Use paths relative to the worktree root. When a tool needs an absolute path, build it from `pwd`. Omitting the `.worktrees/<id>-<slug>/` segment silently targets the parent checkout. Check `git status` in the worktree to confirm your edits landed here.

## Documentation

Read the relevant [invariants](docs/invariants.md) before touching a subsystem.

- **`FieldUpdate`/`TaskPatch`** nullable mutations — also read [docs/conventions.md](docs/conventions.md) before writing an update handler.
- **Mutation boundary** — task/epic writes go through `TaskServiceApi`/`EpicServiceApi`, never `state.db`.
- **Dispatch seam** — every launch path writes a request (`TaskService::request_dispatch`); only the board's reactor provisions (`TaskService::serve_dispatch_request`). Never provision anywhere else.
- **PR state seam** — the host posts raw `gh pr view` strings (`TaskService::report_pr_status`, `report_pr_unreadable`); the module derives merged/closed/review sub-status/unreachable. Never parse them or write a PR-driven `status`/`sub_status` on the board.
- **Session seam** — `session_wrap-up` and `session_exit` write request rows (`TaskService::request_wrap_up`, `request_exit_session`); the module owns the exit token, the Conflict sub_status, the close and the epic chain; only the board's reactor rebases and tears windows down (`TaskService::serve_session_request`). Never do either anywhere else.
- **Layout-cache coherence**, **board read source**, **one store, no routing layer**, **DB connection model** — the TUI and storage seams.
- **Render-panic policy**, **unsafe policy**, **tag system**, **read-side layering**, **module layering**, **`#[cfg(test)]` gating**, **workhorse macros**, **timing constants**.
- The tree has no `unwrap()`/`expect()` outside `cfg(test)` code, and clippy's `unwrap_used`/`expect_used` under `cargo clippy --all-targets -- -D warnings` (the pre-push hook and CI's Clippy job) keeps it so. The lints are `warn` in `Cargo.toml`, so a new one hard-fails only under that command. Test modules may use them freely.

Cite `path::symbol` in docs, e.g. `src/feed/exec.rs::exec_feed_command`.
The checker can verify the symbol, while `file:NN` checks only line existence.
For deliberate exemptions use `allow-phantom-symbol: <why>` or
`allow-phantom-heading: <why>`. See [citation conventions](docs/conventions.md#no-phantom-symbol-references-in-docs).

**Commit plans and audits** under [docs/plans/](docs/plans/). Treat them and
`docs/plans/archive/` as dated snapshots outside the doc checks.

Use the [module map](docs/module-map.md) for source entry points including
feeds, CLI, trajectories and sync. See [architecture](docs/architecture.md)
for the TUI and [how-to](docs/how-to.md) for adding tools, views or entities.
