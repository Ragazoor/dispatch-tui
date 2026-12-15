# 0010. Each Codex session has its own server

## Status

Accepted by the operator, 2026-12-15 (task
01a27a55-1463-7000-8000-00006663902c, bao). Replaces the `codex queue` part of
[ADR 0009](0009-dispatch-relays-agent-messages.md).

## Context

ADR 0009 sent messages to Codex with `codex queue`, on the finding that an idle
session takes one at once. That is false after an interrupt: Codex pauses a
session's queue when its turn is interrupted, until a new turn runs or something
starts the queue. On 2026-12-15 an interrupted agent sat idle with its
orchestrator's messages unread.

Codex starts a paused queue on the app server request `thread/queue/start`. A
session launched with `--no-daemon` runs its server inside the window's process,
where nothing outside can send that request.

## Decision

`codex-session`, a plugin script, starts one `codex app-server` per session on a
unix socket and runs the window against it with `--remote`. The per-task
settings go to that server. The board adds each message with
`thread/queue/add` and then starts the queue.

Checked on Codex CLI 0.177.4: the approval level, hooks, hook trust, MCP server
and caller header all apply when the server gets them, on a fresh launch and a
resume. The window needs the repository's trust too, or its turns run
read-only. `tests/codex_queue.py` checks this against the real CLI.

## Rejected

- Resume the session with the message. It closes the window's Codex, which loses
  the operator's draft and the agent's running commands.
- Type into the window. The operator does not want it.
- The shared Codex daemon. Per-task settings cannot differ between its sessions.
- Fall back to `codex queue` for a session with no server. It would hide the
  fault this decision removes.

## Consequences

- Each Codex agent costs one more process, which ends with its window.
- A Codex agent launched before this change gets no messages until its
  window is closed and it is resumed. The sender sees an error that says so.
- The app server's queue requests are experimental. A Codex update can break
  them; the sender then sees the error.
- The agent's sandboxed commands can reach the socket, and through it run
  commands outside the sandbox. That is not new: the approval level turns
  network access on, which also opens the operator's tmux socket, with the same
  result (checked on 0.177.4). The operator accepted this on 2026-12-15; task
  01a27aa4-3903-7000-8000-00000dea0fe5 (ireneo) is to close both ways out.
- A `sandbox_mode` in the operator's own `~/.codex/config.toml` now beats the
  approval level's sandbox.
- A message starts an agent the operator interrupted, as it would any idle one.
