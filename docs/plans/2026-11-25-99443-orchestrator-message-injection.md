# Task #99443 — Waking the orchestrator without typing into its prompt box

Research only. No spec or code change yet. Date: 2026-11-25. Claude Code 2.1.332.

## Recommendation

Send the board's wake lines to the orchestrator over Claude Code's own
**inbox socket**, the one native `SendMessage` delivers through. There is
no fallback to `tmux send-keys`: the operator decided that a send that
cannot reach the inbox is an error on the board.

A message on the socket never touches the prompt box. Claude Code queues it
and reads it between tool calls; an idle session starts a new turn with it.
So the operator's half-typed text is left alone, which is the friction this
task is about.

This revisits #3983 (`docs/plans/2026-08-13-3983-cross-session-messaging-investigation.md`),
which called the socket "blocked" because the message frame was undocumented
and dispatch is not a child of the target session. Both points have moved:

- The Claude Code binary itself prints the message frame as a debug hint
  (below). It is still not in the public docs.
- A sender that is not a child is not refused. It goes through the
  receiver's inbound controls, and a receiver in a prompting mode (auto,
  which the orchestrator runs in) **delivers** it by default.

**Tested live** (2026-11-25, see "Probe" below): a send from a plain
terminal, not a child of the session and with no auth line, was delivered
to an idle session in auto mode. It started a turn, arrived as a message
"from another Claude session", and the operator's half-typed prompt text
stayed in the box. An identical second send a little later was delivered
too.

## Evidence

Each claim is marked **[docs]** (code.claude.com), **[bin]** (strings in the
2.1.332 binary) or **[local]** (read on this machine).

### How the board types today [local]

`src/runtime/orchestrator_host.rs::type_into` calls `src/tmux.rs::send_keys`:
`send-keys -l <line>` then `send-keys Enter`. The keys land wherever the
pane's cursor is, so they append to and submit whatever the operator is
typing. Callers: the wake (`wake_live`, `src/runtime/orchestrator_wake.rs::wake_line`)
and the closing-summary ask.

### The socket and its frames

- Every session binds a Unix socket, `/run/user/<uid>/cc-socks/<claude pid>.sock`,
  exported to its children as `CLAUDE_CODE_MESSAGING_SOCKET` [docs, local].
- Optional first line on Linux/macOS: `{"type":"auth","token":"<CLAUDE_CODE_MESSAGING_TOKEN>"}`.
  Required only on native Windows [docs].
- The message line, from the binary's own debug hint [bin]:
  ```
  { echo '{"type":"auth","token":"'"$CLAUDE_CODE_MESSAGING_TOKEN"'"}';
    echo '{"type":"user","message":{"role":"user","content":"hello"}}'; } | socat - UNIX-CONNECT:<socket>
  ```
  It is the same shape as a `--input-format stream-json` user message.
- Open the connection only when the line is ready: one idle 30 s without a
  full line is closed [docs].
- Limits [docs]: about 1M characters, burst refusal to one session,
  identical repeats in a short window dropped, at most 50 queued.

### Who may post [docs]

- A verified own child (a hook or Bash command of that session) is
  delivered.
- Anyone else goes through `crossSessionInbound` (`accept` / `hold` /
  `refuse`). With none set: a receiver that prompts (default, auto,
  acceptEdits, dontAsk) delivers; a receiver that bypasses holds it for an
  approval dialog.
- The orchestrator launches with no `--permission-mode`, and the user
  default is `auto` [local: `src/dispatch/orchestrator.rs::launch_orchestrator`,
  `~/.claude/settings.json`]. No settings file here sets
  `crossSessionInbound` [local]. So the board's send is delivered (tested live).
- An operator who runs an orchestrator in bypass mode would get a dialog
  per wake. Dispatch can avoid that with `crossSessionInbound: accept` in
  the orchestrator's own settings.

### Finding the socket [local]

`~/.claude/sessions/<pid>.json` holds, per live session:
`name` (the `--name` dispatch passes), `tmux` (`session:@window.%pane`),
`messagingSocketPath`, `status` (busy/idle) and `peerProtocol: 1`.
The board already knows each orchestrator's name and window, so it can find
the socket. This registry is an internal format.

A documented alternative: the orchestrator's SessionStart hook
(`dispatch hook-orchestrator`) sees `CLAUDE_CODE_MESSAGING_SOCKET` and can
report the path to the board. Report the path only, never the token: the
store is shared across machines.

### How it shows to the receiver [docs]

A dim one-line preview in the transcript ("Message from …", ctrl+o
expands). Busy: read between tool calls, listed under "Waiting to be
delivered". Idle: a new turn starts. Slash commands in the text are inert.

### When there is no socket [docs]

`--bare`, Bedrock / Vertex-style providers / Foundry, and
`DISABLE_TELEMETRY`, `DO_NOT_TRACK`, `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC`
or `DISABLE_GROWTHBOOK` turn messaging off. The board then shows an error; it does not fall back.

## Options compared

| Option | Draft in prompt box survives | Wakes an idle session | Runs unattended | Documented |
|---|---|---|---|---|
| tmux `send-keys` (today) | no | yes | yes | yes (tmux) |
| **Inbox socket from the board** | yes | yes [docs] | yes, while the receiver prompts | frame: binary only |
| Channels (`notifications/claude/channel` from an MCP server) | yes | likely | no: research preview, a custom channel needs `--dangerously-load-development-channels`, which shows a blocking dialog at start | yes, preview |
| `Monitor` armed by the orchestrator (a command or `ws` streaming board events) | yes | yes | fragile: the model must arm it and re-arm it; it expires (30 min cap) | yes |
| Hook `additionalContext` (UserPromptSubmit / PostToolUse) | yes | **no**: only fires on activity | yes | yes |
| tmux with a check that the prompt box is empty first | yes, by waiting | yes, late | delays wakes while the operator types; reading the box from the pane is guesswork | partly |
| Ask the orchestrator to call native `SendMessage` | — | — | not applicable: the sender is the board, not an agent | — |

Reverse engineering the `SendMessage` tool itself is not needed: the tool
writes to the same socket, and the frame above is what the binary tells a
script to send.

## What was built

- `src/runtime/orchestrator_inbox.rs::send` finds the session by name in
  `~/.claude/sessions/*.json` (the newest when several match), checks
  `peerProtocol: 1` and the socket, and writes the user-message line.
- `OrchestratorHost::send_wake` replaces typing into the window for the wake
  and the summary ask. Any failure is logged and shown as an error in the
  board's status bar. After its line, `send` listens up to 1 s for a
  `peer_message_hold` answer [bin]; "held" or "dropped" is an error.
- The orchestrator prompt says wake lines arrive as messages from another
  session, are the board's, and get no reply.
- Not tested end to end: the Rust sender has not yet reached a live Claude
  session. A wake in the first seconds after a launch can come before the
  session's registry entry; that wake is an error and the next event wakes
  it again. No retry: the next event wakes it again.
- Spec: `WakeGoesToTheInbox` in `docs/specs/agent-health.allium`.
- Not changed: `src/notify.rs::deliver` (messages into task agents). The
  same transport would fit there; that is a separate task.

## Probe (to run from a terminal outside any Claude session)

Run it from a separate terminal, not with `!` (that would be a child of the
session and test the wrong path). Pick a test session: its `<pid>.json` in
`~/.claude/sessions/` names its socket.

```bash
SOCK=/run/user/$(id -u)/cc-socks/<pid>.sock
printf '%s\n' '{"type":"user","message":{"role":"user","content":"probe 99443: reply OK"}}' \
  | socat - UNIX-CONNECT:$SOCK; echo "exit=$?"
```

Result (fish: use `$status`, not `$?`): delivered, woke the idle session,
arrived as a peer-session message, and the typed draft stayed.
