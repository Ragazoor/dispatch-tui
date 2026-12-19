# Dispatch

Run **Claude Code and Codex** side by side from a terminal kanban board. Each task gets its own Git worktree and tmux window. Keep your checkout open while agents work, and use the board to see who needs an answer and what’s ready to review.

**[Take the interactive tour →](https://ragazoor.github.io/dispatch-tui/guide/)** · [Install](#install) · [Your first task](#your-first-task) · [Key bindings](docs/reference.md#key-bindings)

<!-- The tour preview is the offline guide at 1360 × 820 in light mode. -->
[![Practice moving to the duplicate email bug in the interactive Dispatch tour](docs/images/guide.png)](https://ragazoor.github.io/dispatch-tui/guide/)

One order, two receipts. Follow the bug from Backlog to an agent’s terminal, then trace a release on the graph. Use the default keys or play all five lessons in six clicks. Each action takes you straight to the next prompt. The board runs entirely in your browser with invented data.

## A look around

<!-- TUI captures use an invented project. Regenerate with scripts/readme-demo/run.sh, never from a real board. -->
![Dispatch opening a nested epic and then a work package in the terminal](docs/images/tour.gif)

| On the board | Press | What happens |
| --- | --- | --- |
| Backlog task | `Space` | Start an agent in a fresh worktree |
| Running task | `Space` | Visit its tmux window |
| Agent window | `Prefix+Space` | Return to the board. The default tmux prefix is `Ctrl+b` |
| Epic or work package | `Space` then `q` | Step inside, then back out |
| Any board | `?` | See the keys available to you |

<details>
<summary><strong>Read the board</strong> · Running, Review and the cards that need you</summary>

Running groups agents by activity. Check **needs input** for questions. Review groups pull requests by review state, with approved work first.

![An agent waiting for input near the top of Running](docs/images/board.png)

</details>

<details>
<summary><strong>Organize a project</strong> · Nested epics and release boards</summary>

An **epic** gives work a home. Here, Payment methods sits inside Checkout v2. The breadcrumb shows the path back. Press `Q` to return to the top level.

![Inside Checkout v2 and its Payment methods epic](docs/images/epic-nested.png)

A **work package** gathers cards behind one goal. The Black Friday launch brings two epics and a task together without moving them. Press `w` on a card to link it to a package.

![The Black Friday launch work package](docs/images/package.png)

[Trace the links in the interactive graph →](https://ragazoor.github.io/dispatch-tui/guide/#whole-picture/61)

</details>

## Requirements

Put `git`, `tmux` and your chosen agent tools on `PATH`. Sign in to the CLI you plan to use.

| For | You’ll need |
| --- | --- |
| Claude models | [Claude Code](https://claude.ai/code) (`claude`) |
| GPT-6.3-Astra and GPT-6.2-Astra | `codex` and `codex-code-mode-host`. Install both with `npm i -g @openai/codex`, then run `codex login` |
| A local board | The [SpacetimeDB CLI](https://spacetimedb.com/install) 2.19.0 (`spacetime`), `ps` and either `ss` or `lsof` |
| GitHub pull requests | [GitHub CLI](https://cli.github.com) (`gh`) |
| Building from source | [Rust via rustup](https://rustup.rs) |

See [external dependencies](docs/reference.md#external-dependencies) for platform and CLI details.

## Install

Download a binary from [Releases](https://github.com/Ragazoor/dispatch-tui/releases). Choose Linux on x86_64 or aarch64, or macOS on Apple Silicon. Make sure `~/.local/bin` is on `PATH`.

```bash
target=x86_64-unknown-linux-gnu   # or aarch64-unknown-linux-gnu, aarch64-apple-darwin
curl -fsSL "https://github.com/Ragazoor/dispatch-tui/releases/latest/download/dispatch-$target.tar.gz" | tar -xz
mkdir -p ~/.local/bin && install -m 755 "dispatch-$target/dispatch" ~/.local/bin/dispatch
```

The Linux binary needs glibc 2.35 or newer and OpenSSL 3. Each archive has a `.sha256` file beside it.

<details>
<summary>Build from source</summary>

```bash
git clone https://github.com/Ragazoor/dispatch-tui
cd dispatch-tui
cargo install --path . --locked --no-default-features
```

</details>

### Start the board

By default Dispatch manages SpacetimeDB at `127.0.0.1:3000`. It can adopt an existing store there, publish its module and stop the store on exit. To use an independently managed or shared store, set `DISPATCH_SPACETIME_SERVER` to its URL before starting. The shared store must already have a compatible module.

```bash
dispatch tui
```

Review the proposed configuration changes, including Claude Code integration and tmux settings, even if you plan to use Codex. Confirm the name for this machine when prompted. Outside tmux, Dispatch starts a session named `dispatch`. Running the command again restarts the board and keeps the agent windows alive.

## Your first task

Start with a trusted Git repository and a change you can check quickly. A worktree separates file changes. Agents can still run commands on your machine.

1. Press `n` and enter a title such as **Document the test command**. Pick a tag or press `Enter` to skip it.
2. In your editor, write “Find the command this project uses to run its tests. Add it to the README with a one-line explanation.” Save and close the editor.
3. Choose the repository path, base branch and wrap-up mode. Pick a model to create the card. Press `s` for Sonnet in Claude Code, `g` for GPT-6.3-Astra in Codex, or `2` for GPT-6.2-Astra in Codex.
4. Select the card in Backlog and press `Space`. Find it in Running and press `Space` to visit the agent. To watch from the board instead, toggle split view with `s`.
5. Check the change. In the agent window, press `Prefix+e` to see changed files. Select the README and press `Space` for its diff or `v` to open it in your editor. Ask the agent to use the wrap-up skill when you’re ready. Depending on the mode, it can rebase onto the base branch, open a draft PR or mark the task done.

For a quick dispatch, press `D` on the board to skip the full form. Press `?` for help. [Changing keys](docs/reference.md#changing-keys) explains how to customize the defaults.

## How it works

- **On a shared board**, press `u` to set the display name others see beside your work.
- **Worktrees** live under `<repo>/.worktrees/<id>-<slug>`. Closing the tmux window keeps the worktree. Press `Space` on the detached task to resume.
- **Orchestrators** can start ready tasks in an epic, field questions from agents and bring decisions back to you. Mark a Backlog task ready with `R`.
- **Feeds** pull work onto the board on a schedule, such as open pull requests or CVE alerts.
- **Agents** use [MCP tools](docs/mcp.md) to create and dispatch tasks, send each other messages and record useful findings in a shared knowledge base.

## Why

Dispatch is a hobby project. I built it to learn how I want to work with agents, and it is still changing as I learn.

Agents let me take on more work than before. Dispatch is my way of organising that work so I do not get overwhelmed. These are the questions I have been exploring, in the order they came up.

**How do I keep a lot of work in my head?** I namespace it. Epics work like folders: they hold tasks and other epics, nested as deep as I need. Work packages gather the epics and tasks behind one goal, wherever they sit on the board. Each agent has a task card, which is moved by the TUI as it starts, finishes or gets stuck.

**How do I work on a project where the code is a black box?** In this project agents write the code, and I mostly do not read it. Instead, all work starts from the specs in [`docs/specs/`](docs/specs/), written in [Allium](https://github.com/juxt/allium). They are the source of truth the agents work from: spec first, then tests, then code. So far that has worked well.

**How do I stay close to code I do care about?** At work the code is not a black box, and I do not want to drift away from it because an agent writes it. The agent-tree pane (`Prefix+e` in an agent's window, by default) shows the files the agent changed. From there one key opens a file's diff and another opens the file in your editor.

**How far can agents orchestrate themselves?** I do some of the orchestration myself from the board. Agents now do a lot more of it. Claude Code and Codex both have access to the board through MCP tools. Agents can also send each other messages natively. With only these tools, a lot of patterns are easy to try, for example:

- fan out work to several agents, then fan their results back in
- let one agent create, dispatch and follow other tasks
- let agents talk to each other with messages to coordinate

## Docs

- [Guided tour](https://ragazoor.github.io/dispatch-tui/guide/) — try the board in your browser
- [Reference](docs/reference.md) — key bindings and how to change them, configuration, CLI, feeds, troubleshooting
- [MCP](docs/mcp.md) — the tools agents call
- [Specs](docs/specs/) — what the system is meant to do
- [AGENTS.md](AGENTS.md) — building, testing, and contributing

## License

[MIT](LICENSE)
