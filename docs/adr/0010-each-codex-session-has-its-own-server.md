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
resume. The window needs the repository's trust too, or a session started with
`/new` runs read-only. `tests/codex_queue.py` checks this against the real CLI.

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
- The agent's sandboxed commands cannot reach the socket. This ADR first said
  they could, from a check on a plain socket in the same directory. Codex 0.177.4
  puts the real one in `/tmp/codex-daemon-<uid>`, which its sandbox always hides.
- They could reach the operator's tmux server, and through it run commands
  outside the sandbox. Task 01a27aa4-3903-7000-8000-00000dea0fe5 (ireneo) closed
  that on 2026-12-16 with a Codex permission profile that denies the tmux socket.
  A fresh window on a remote server replaces the profile with its own sandbox, so
  `codex-session` opens the session first and the window joins it.
- Two ways out stay open by the operator's choice of the same day: the desktop
  message bus (`systemd-run --user`), because `gh` reads its login from it, and
  the Docker socket. Codex's network proxy closes every unix socket, but `gh`
  then has no login and every `sccache` build fails.
- A message starts an agent the operator interrupted, as it would any idle one.
