# 0009. Dispatch relays agent messages, by the recipient's own inbox

## Status

Accepted by reuven, orchestrator of epic 69760, for the operator, 2026-12-14
(task 100098, filip). [ADR 0010](0010-each-codex-session-has-its-own-server.md)
replaces `codex queue` as the way into a Codex session.

## Context

Agents talk to each other and to their orchestrator. Until now they used Claude
Code's own ListAgents and SendMessage. Codex has neither, so a Codex agent could
not reach its orchestrator or a sibling (ADR 0008, Consequences). The operator
wants agents to talk whatever harness runs them.

## Decision

Dispatch owns one MCP tool, `message_send`, that every agent and
orchestrator uses. Prompts and the MCP instructions teach only this tool. Native
SendMessage still works between Claude sessions, but no prompt names it.

The board serves MCP on the machine where the agents run (ADR 0005, 0007), so it
pushes each message into the recipient's running session at once:

- A Claude Code session gets it on its inbox socket, the same path as the
  orchestrator wake (`WakeGoesToTheInbox`).
- A Codex session gets it through `codex queue --thread <id> --message <text>`.
  SessionStart binds the thread to the Dispatch session UUID. Delivery checks
  the thread belongs to the task worktree or epic orchestrator directory.
  The same queue carries wakes to Codex epic orchestrators.

Nothing is stored and nothing is retried. A push that fails is an error the
sender sees. The board never types into a window.

## Why codex queue

A probe on Codex CLI 0.177.4, with a session launched as dispatch launches one:
a queued message starts a turn at once in an idle session, and arrives right
after the current turn in a busy one. A draft in the prompt box stays. An
unknown thread exits 1. It needs no change to how Codex is launched.

## Rejected

- Codex app server `turn/steer`. It needs the TUI to run against a daemon with
  `--remote`, a launch change with more parts that can fail.
- Delivery at the next turn through a hook. It never wakes an idle agent, and an
  agent that asked a question is idle while it waits for the answer.
- A message row in the shared store, delivered by a host reactor. It gives a
  history, but costs a module change, and both inboxes already keep a message
  until it is read. It can come later if the operator wants a message log.
- Keeping native SendMessage for Claude-to-Claude. Two paths mean two sets of
  prompt text and two ways to fail.

## Consequences

- A plain operator session has no name, so it cannot be addressed.
- `codex queue` and Claude's inbox frame are both vendor details. A Codex or
  Claude Code update can break a push; the sender then sees the error.
- Finding the Codex thread by worktree reads Codex's session files. A Codex
  SessionStart hook that reports `CODEX_THREAD_ID` could replace that read.
