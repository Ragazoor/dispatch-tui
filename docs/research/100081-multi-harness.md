# 100081: Which second harness for dispatch

Research by cansu (task 100081), 2026-12-14. A dated snapshot: vendor facts
change every few weeks. Tags: [off] vendor docs, repo or source; [3p] third
party; "estimate" is our own arithmetic. Decision: ADR 0008.

## Outcome

- No harness layer exists in dispatch. The only swap point for the `claude`
  binary is a test stub.
- The operator chose OpenAI Codex CLI, on ChatGPT Plus to start. Copilot CLI
  fits dispatch best but bills per token, which is too expensive.
- Codex agents run as peers in tmux windows. The first task builds the
  smallest real support; Codex agents then improve it. No spike.

## What in dispatch is tied to Claude Code

Portable with an adapter:
- Launch flags: plugin dir, settings file, session name, model, MCP config.
- Status hooks: the hook command posts to the board over HTTP and is neutral.
  The PR gate blocks with exit code 2, which Codex also uses.
- Skills (SKILL.md), which Codex reads from `.agents/skills`.
- The MCP server over HTTP. Caller identity rides on a per-agent header.
- Prompts and skill text that name Claude tools (AskUserQuestion, Agent,
  Monitor, ScheduleWakeup, ListAgents, SendMessage).

Claude Code only:
- Agent-to-agent messaging: ListAgents/SendMessage are Claude Code's own tools.
- The orchestrator wake writes into Claude's session messaging socket.
- Busy/idle comes partly from a Claude Code mod.
- The usage badge reads Claude's status-line rate-limit payload.
- Auto-mode allow rules; trust and MCP entries in Claude's own config file.
- Resume with `--continue` and a check for Claude's transcript files.

Size estimate for a full harness layer: 15 to 20 files, one epic of 6 to 10
tasks. Messaging and busy/idle are the risky parts.

## Candidates

| | Copilot CLI | Codex CLI | Antigravity CLI (agy) |
|---|---|---|---|
| Maker, licence | GitHub, closed | OpenAI, Apache-2.0 | Google, closed |
| Releases Sep 14 to Dec 14 | 40 | 38 | 66 |
| Loads dispatch's Claude plugin per launch | Yes, verified in its changelog | Reads the manifest, but no per-launch flag | No, import only |
| Per-launch MCP with a header | Yes | Likely, through `-c` (untested) | Only a per-worktree file |
| Hooks | Claude names and payloads | 14 events, close to Claude's; must be trusted | 6 events, fail open |
| Push a message into a running session | SDK or UI server only | App server `turn/steer` | No |
| Busy/idle | Stop hook | Stop hook, `notify` | Status line has agent state and quota |
| Resume in this directory | `--continue` (may pick another worktree of the repo) | `resume --last` | `-c` |
| Price | Per token in AI credits, 1 credit = 1 cent [off]; estimate 14 to 20 USD per busy agent-day | Plus 20 USD with 5-hour and weekly caps; Pro from 100 USD, no 5-hour cap [off] | Pro about 20 USD, Ultra 100 or 200 USD; no published quotas |

Gemini CLI: Google replaced it with Antigravity CLI for free and AI Pro/Ultra
users on 2026-06-18 [off, geminicli.com quota page]. It now serves only Gemini
Code Assist Standard/Enterprise.

Others looked at: Grok Build (formerly Cursor CLI), Factory Droid (has a
per-launch `--settings`), Kiro, OpenCode, Amp, Qwen Code, Goose, Mistral Vibe,
Crush. None beat the three above on fit and price.

No candidate has messaging between separate sessions. Dispatch has to own a
message relay for any second harness.

Codex parallel load: one closed user issue (openai/codex#42685) reports 429
errors past 2 or 3 streams on Pro. One user hit the Plus weekly cap after six or
seven sessions [3p]. Treat both as anecdotes.

## How others combine harnesses

One main harness calls others headless:
- OpenAI's official Codex plugin for Claude Code (openai/codex-plugin-cc, about
  36k stars): `/codex:review`, `/codex:adversarial-review`, `/codex:rescue`,
  `/codex:transfer`. It uses the local Codex login, including ChatGPT plans,
  and drives the Codex app server.
- A skill that runs `codex exec` (Trail of Bits second-opinion): the diff goes
  to temp files, the run is in the background with a 10-minute timeout, and only
  the final message comes back.
- PAL MCP clink: bridges several CLIs but switches off all approvals.
- `codex mcp-server` was removed around September 2026; the app server
  replaces it.
- Main uses: second-model code review, rescuing a stuck task, splitting plan,
  build and review across models, spending a second plan's quota.

Peers in their own terminal (closest to dispatch):
- Agent of Empires (Rust, tmux plus worktrees, agent-of-empires/agent-of-empires):
  one descriptor row per agent (launch flags, how the first prompt goes in,
  resume, hook file and format, keys for a permission prompt). Codex status from
  hooks: SessionStart idle, UserPromptSubmit and PreToolUse running,
  PermissionRequest waiting, Stop idle. It stores the Codex session id from
  SessionStart for resume, pre-writes Codex's hook-trust records, and waits
  150 ms before Enter because Codex drops a fast Enter after a paste.
- Superset and Emdash merge managed hooks into the user's Codex hooks file.
  Emdash shows an unknown status rather than guessing when a hook is missing.
- Vibe Kanban: a headless executor per agent (spawn, follow-up by session id,
  normalise logs). It drives Codex through `codex app-server`.
- ACP clients (Zed, Emdash chat mode) use `codex-acp` but lose native skills.
- Messaging between harnesses: none built in; mcp_agent_mail is an MCP mailbox.

## Sources

- Copilot CLI changelog: github.com/github/copilot-cli, changelog.md
- Copilot billing: docs.github.com, Copilot "models and pricing"
- Codex docs: learn.chatgpt.com/docs (hooks, plugins, app-server, pricing,
  non-interactive mode, agent approvals)
- Antigravity docs: antigravity.google/docs (hooks, CLI status line, pricing)
- Gemini CLI retirement: geminicli.com/docs/resources/quota-and-pricing/
- github.com/openai/codex-plugin-cc, github.com/trailofbits/skills
  (second-opinion), github.com/BeehiveInnovations/pal-mcp-server
- github.com/agent-of-empires/agent-of-empires, github.com/BloopAI/vibe-kanban,
  github.com/generalaction/emdash, github.com/superset-sh/superset
