# 0008. Codex CLI is the second harness, built small and grown by Codex agents

## Status

Accepted by the operator, 2026-12-14 (task 100081, cansu). Research:
`docs/research/100081-multi-harness.md`.

The messaging limitation below was lifted by [ADR 0009](0009-dispatch-relays-agent-messages.md).
As of 2026-12-15 epic orchestrators also follow the model choice. The board
orchestrator continues to use Claude Code.

## Context

Dispatch runs only Claude Code. Its one swap point for the binary is a test
stub, so there is no harness layer yet. The operator wants more agent capacity
than one Claude account gives, on a personal hobby plan, and a taste of other
models. Pricing counts: a plan billed per token is too expensive for many
parallel agents.

## Decision

OpenAI Codex CLI is the second harness, on a ChatGPT Plus plan to start. It is
open source, releases about every two days, has hooks close to Claude Code's,
reads AGENTS.md and SKILL.md, speaks MCP over HTTP, and is priced per plan, not
per token.

A task picks its harness through its model: the operator chooses a model, and
dispatch launches the harness that runs it. There is no separate harness choice
and no new user interface.

Codex agents run as peers in their own tmux window and worktree, like Claude
agents, not as headless helpers inside a Claude session.

There is no spike. The first task builds the smallest real support: a task can
launch its agent with Codex and that agent can use the dispatch MCP tools. Later
tasks that improve Codex support are given to Codex agents, so the harness is
tested by the work it does.

## Rejected

- GitHub Copilot CLI. It loads dispatch's Claude plugin almost unchanged, but it
  bills per token, which is too expensive at dispatch's scale.
- Google Antigravity CLI. Google replaced Gemini CLI with it for consumer plans
  in June 2026. It is closed source, has six hook events, and takes no hooks, MCP
  servers or plugins per launch.
- Codex as a headless helper called from Claude sessions (OpenAI's Codex plugin
  for Claude Code). It is useful for a second-model review, but every task still
  needs a Claude session, so it adds no agent capacity.
- A spike before the epic. The first real task answers the same questions.

## Consequences

- No other harness has Claude Code's agent-to-agent messaging or the session
  socket the orchestrator wake uses. Until dispatch owns a message relay, Codex
  agents cannot message other agents and orchestrators stay on Claude Code.
- Without hooks, the board cannot tell whether a Codex agent is busy or idle. It
  shows the status as unknown rather than guessing.
- Plus has a five-hour and a weekly cap that interactive and headless use share.
  Moving to Pro is the lever if the caps bite.
