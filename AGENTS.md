# Dispatch

Terminal kanban board for dispatching Claude Code and Codex agents into isolated git worktrees via tmux.

**Stack**: Rust (2021 edition), ratatui TUI, SpacetimeDB shared store, Axum HTTP/MCP server, tokio async runtime.

**Live data is in SpacetimeDB.** Dispatch has no SQLite; query tasks through the MCP tools (`task_search`). See "Where the live data is" in [docs/reference.md](docs/reference.md).

Edit this guide in `AGENTS.md`. Codex reads it directly. Claude Code imports it through `CLAUDE.md`.

## Build & Test

```bash
cargo build
cargo test
cargo run -- tui
```

**This repo has a verify command every dispatched agent must run green before a rebase or pr wrap-up — read it from `task_search`'s *Verify command* line, never from this file.** You run it, not dispatch: `session_wrap-up` neither runs nor checks it. How it is stored and surfaced: [docs/reference.md](docs/reference.md) ("Verify Command"). **If it fails for a reason your change did not cause, including a broken `main`, do not wrap up past it alone and do not just stop.** Coordinate with the other agents and the board: look for a task already fixing it (use `task_search` and your session’s messaging tools if available), and if there is none, propose a fix or create and dispatch a task for it. Use judgement; there is no fixed procedure.

**Claude Code** runs with its sandbox disabled when launched by Dispatch — see `SandboxDisabledForDockerAndUnixSockets` in `docs/specs/dispatch.allium`. If you've enabled the sandbox yourself outside of dispatch, see "Sandbox (historical)" in [docs/reference.md](docs/reference.md).

**`spacetime/module/` is a separate wasm crate.** Root `cargo test` does not cover it; its checks, the committed `module.wasm` and the client bindings are in [docs/testing.md](docs/testing.md) ("SpacetimeDB module and CI details"). Reducers have in-memory tests in `spacetime/module-tests/` (own crate, needs `gcc-c++` and `openssl-devel`). Rebuild with `./scripts/build-managed-module.sh` after a module change, and regenerate bindings with `./scripts/regenerate-spacetime-bindings.sh`.
**Run the suite as `cargo test --no-fail-fast > /tmp/t.txt 2>&1; echo $?`, in the foreground, allowing enough time for a worktree's first run (~6 minutes; warm ~60s).** Never pipe it into `tail`/`head`/`grep`: the pipeline's exit code is the last command's, so a failing suite reads as a pass. It needs `tmux` and `spacetime` on `PATH`; without them the `tmux_*` and live-store targets print `skipping` and pass, so a green local run is not proof they ran. Live-store flakes (`Connection reset by peer`) are retried once, so a failure that survives is real. Reasons and details: [docs/testing.md](docs/testing.md).

Everything else about tests — the per-target command list, snapshot workflow, where a new test belongs, the no-wall-clock-sleep rule, timings, coverage (always `--engine llvm`, plus CI's exclusions) — is in [docs/testing.md](docs/testing.md).

**`main` moves while you work.** Before wrapping up, run `git log --oneline main..HEAD` **and** `git log --oneline HEAD..main`. If the second is non-empty and you need its changes or must resolve a conflict, bring `main` in: on the rebase path with the branch unpushed (every task in this repo), `git rebase main`, never `git merge main`, because the wrap-up rebase drops merge commits and the work resolved in them; otherwise merge it. Do not re-run the suite only because `main` moved. Compare against local `main`, never `origin/main`, and skim new commits' content, not just their files. Why, and the traps: [docs/conventions.md](docs/conventions.md) ("`main` moves while you work").

### First-time setup

A fresh clone must point git at the tracked hooks once: `git config core.hooksPath .githooks`. **Use rustup**: `rust-toolchain.toml` pins the toolchain CI uses, and a distro cargo silently builds with its own rustc, so clippy reports lints CI does not have. The hook also needs the wasm target (`rustup target add wasm32-unknown-unknown`), or a docs-only push fails. Until this is done the gate is inert locally; CI still enforces it. The gate also runs `allium check` over the specs and fails without the CLI, so install it: `cargo install allium-cli --locked --version 3.6.1`. Why, and the distro-toolchain caveats: [docs/testing.md](docs/testing.md) ("Toolchain and pre-push hook"). Don't add hooks to `.git/hooks/` directly: it is untracked and shared across worktrees.

**Install `sccache`** (`sudo dnf install sccache`): dispatch sets `RUSTC_WRAPPER=sccache` on agent windows when it is on `PATH` (`DispatchedAgentsShareASccacheNotATargetDir` in `docs/specs/dispatch.allium`). Do not share a `CARGO_TARGET_DIR` across worktrees. Raise the cache cap with `SCCACHE_CACHE_SIZE=100G`: at 50G the store fills and evicts. Restart the server (`sccache --stop-server`) after changing it.

The pre-push hook (`.githooks/pre-push`) runs `scripts/gates.sh --fix`: the formatter, clippy and the repo's `check-*.sh` scripts (the list is in [docs/testing.md](docs/testing.md), "Toolchain and pre-push hook"). `cargo test` is not part of it; run it yourself before pushing. To exempt a deliberate doc citation, annotate it with `allow-phantom-symbol: <why>` or `allow-phantom-heading: <why>`.

**Commit subjects must be Conventional Commits** (`feat(tui): ...`, `fix: ...`). The tracked `.githooks/commit-msg` hook rejects anything else at `git commit`, so write the subject in this form from the start. Types, exemptions and why: [docs/conventions.md](docs/conventions.md) ("Conventional commits").

**That `cargo fmt` step has no `--check`.** Pushing reformats your working tree in place, so a push can leave you with unstaged changes you did not make. Run `cargo fmt` yourself before committing and the step becomes a no-op. Run it at the repo root only: inside `spacetime/module/` it reformats module files you did not touch, which `main` keeps as they are, and stales `module.wasm`'s source hash.

**`./scripts/verify.sh` is what the verify command runs** (still read the command itself from `task_search`). It checks only as much as the branch changed against `main` (`scripts/verify-level.sh` decides, counting uncommitted and untracked files): nothing when nothing changed; `scripts/gates.sh --check` (the same sequence the pre-push hook runs, with `cargo fmt --check`) when only docs no test reads changed (`docs/` outside `docs/specs/`, `docs/guide/` and `*.allium` files); otherwise the gates and then `cargo test --no-fail-fast`. Its first line says which. At either level the gates skip `scripts/check-spacetime-module.sh` and print a line saying so when the branch left all of its inputs alone (`scripts/spacetime-module-changed.sh`, same diff rule); the hook and CI always run it. Agents run it on the rebase and pr wrap-up paths only, once, and not again after the rebase. A wrap-up rebase lands commits on `main` without a push, so the hook never sees them; verify is what holds them to the gates. Whenever it runs the gates, it fails when the host `rustc` is not the version `rust-toolchain.toml` pins (`scripts/check-toolchain.sh`), like the hook. With rustup the pin governs the toolchain, so this cannot drift; a distro `rustc` is accepted only while its version equals the pin. At the gates and full levels it first takes one of a few host-wide slots (`scripts/verify-slot.sh`); when all are busy it prints `verify: waiting for a slot` and waits, for at most 30 minutes, then fails naming the holders. The wait counts against your shell call's timeout, so allow for it, and do not start a second run.

Cite `path::symbol` (`src/feed/exec.rs::exec_feed_command`) rather than `file:NN` in docs: a symbol is checked against the real file, a line number only for existence. See "`file:NN` vs `path::symbol` citations" in `docs/conventions.md`.

### CI

CI mirrors the pre-push hook and also runs the tests, a release build per shipped target and a coverage check that is gated. Details: [docs/testing.md](docs/testing.md).

## Running & Debugging Locally

`cargo run -- tui` needs `tmux` on `PATH`. Outside tmux it starts its own `dispatch` session; where one exists it restarts the board and the agent windows survive. See `docs/specs/startup.allium`.

**Point dev runs at a throwaway data directory, store and port**: `cargo run -- --data-dir /tmp/scratch --spacetime-server http://127.0.0.1:3099 tui --port 8899` (stand up the store as "Running & Debugging Locally" in `docs/reference.md` describes). **A bare `cargo run -- tui` runs the *managed* store: it adopts whatever answers on `127.0.0.1:3000` (your real store) and stops it on exit.**

**A throwaway `--data-dir` does not sandbox the run.** It redirects the data directory only; the board can still rewrite the operator's Claude Code configuration under `$HOME`, even when you work in Codex. A board on a copy of the real store also writes into the real task worktrees it resumes (`dispatch-mcp.json` in each one's git admin directory), so never resume or dispatch from such a board. Verify configuration behaviour through the tests, which use temp directories, not by running the TUI.

Logs do not go to stderr — stderr belongs to the TUI. They append to `app.log` in the data directory; `tail -f ~/.local/share/dispatch/app.log`. Data directory, port, environment variables, the full CLI subcommand list, and troubleshooting are in [docs/reference.md](docs/reference.md); driving MCP by hand is in [docs/mcp.md](docs/mcp.md).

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

This file is intentionally slim — it is loaded into every agent's context. Seams where code that compiles and passes tests can still be wrong. Each has a paragraph in [docs/invariants.md](docs/invariants.md) — read the one that matches what you are touching:

- **`FieldUpdate`/`TaskPatch`** nullable mutations — also read [docs/conventions.md](docs/conventions.md) before writing an update handler.
- **Mutation boundary** — task/epic writes go through `TaskServiceApi`/`EpicServiceApi`, never `state.db`.
- **Dispatch seam** — every launch path writes a request (`TaskService::request_dispatch`); only the board's reactor provisions (`TaskService::serve_dispatch_request`). Never provision anywhere else.
- **PR state seam** — the host posts raw `gh pr view` strings (`TaskService::report_pr_status`, `report_pr_unreadable`); the module derives merged/closed/review sub-status/unreachable. Never parse them or write a PR-driven `status`/`sub_status` on the board.
- **Session seam** — `session_wrap-up` and `session_exit` write request rows (`TaskService::request_wrap_up`, `request_exit_session`); the module owns the exit token, the Conflict sub_status, the close and the epic chain; only the board's reactor rebases and tears windows down (`TaskService::serve_session_request`). Never do either anywhere else.
- **Layout-cache coherence**, **board read source**, **one store, no routing layer**, **DB connection model** — the TUI and storage seams.
- **Render-panic policy**, **unsafe policy**, **tag system**, **read-side layering**, **module layering**, **`#[cfg(test)]` gating**, **workhorse macros**, **timing constants**.
- The tree has no `unwrap()`/`expect()` outside `cfg(test)` code, and clippy's `unwrap_used`/`expect_used` under `cargo clippy --all-targets -- -D warnings` (the pre-push hook and CI's Clippy job) keeps it so. The lints are `warn` in `Cargo.toml`, so a new one hard-fails only under that command. Test modules may use them freely.

Read these on demand:

- [docs/invariants.md](docs/invariants.md) — the seams and policies listed above, one paragraph each
- [docs/testing.md](docs/testing.md) — running tests, snapshot workflow, where a new test goes, the no-sleep rule, coverage
- [docs/architecture.md](docs/architecture.md) — Message→Command, ProcessRunner, command queue draining, editor session invariant, layout-cache coherence, render dirty flag, error handling, quick dispatch
- [docs/conventions.md](docs/conventions.md) — the full convention set: `FieldUpdate`/`TaskPatch` double-Option, DB/service trait narrowing, the `run_bounded` primitive, keybinding telemetry, Clippy/visibility rules, tag system, and more
- [docs/module-map.md](docs/module-map.md) — module and subsystem responsibilities
- [docs/mcp-tool-design.md](docs/mcp-tool-design.md) — tool design checklist and the audit of the current tools
- [docs/how-to.md](docs/how-to.md) — adding an MCP tool, TUI view, entity; knowledge base MCP tools
- [docs/mcp.md](docs/mcp.md) — MCP notification flow, error codes, debugging handlers, feed epics, knowledge base flow
- [docs/reference.md](docs/reference.md) — key bindings, CLI subcommands, configuration, environment variables, troubleshooting, learning store
- [docs/specs/](docs/specs/) — Allium specifications for domain logic (one file per domain: `tasks`, `dispatch`, `epics`, `feeds`, `learnings`, `sync`, `storage`, `startup`, `store-split`, …; `core` holds the shared model — `ls docs/specs/`)
- [docs/plans/](docs/plans/) — implementation plans and one-off analysis/review docs. **This repo commits them** (the policy was reversed on 2026-07-26); older entries are filed under `docs/plans/archive/`. Neither doc checker scans them, so treat their contents as dated snapshots.

Subsystem entry points (no dedicated doc page — read the source):

- `src/feed/mod.rs` — feed system: `FeedRunner` poll loop, exec/parse/ingest pipeline that upserts tasks from external commands
- `src/cli/` — CLI subcommand implementations, one module per subcommand (`ls src/cli/`)
- `src/mcp/trajectory.rs` — agent trajectory capture (records the agent's tool-call history for a task)
- `src/sync/` — the shared store: the connection loop, the identity handshake, and **where the board's cards come from**. `board_reads::BoardReads` is that seam, served by the subscription (`SubscriptionBoardReads`), or by the in-memory store a test handle owns. See `docs/specs/sync.allium`
