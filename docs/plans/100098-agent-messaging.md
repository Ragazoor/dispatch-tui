# 100098: agent messaging that does not depend on Claude Code

filip (#100098), 2026-12-14. Decision: ADR 0009. Spec:
`docs/specs/mcp-task-tools.allium` (SendAgentMessageViaMcp and the two
delivery rules).

## Design

### What changes for agents
- One new dispatch tool, `message_send {to, text}`, for every agent and orchestrator.
- `to` is an agent name: a task's agent, an epic orchestrator or the board orchestrator. A task id is refused.
- Prompts and MCP instructions teach only this tool. Native ListAgents/SendMessage still work but are not named.
- A Codex agent under an orchestrator now asks the orchestrator, not the operator in chat.

### How a message travels
- The board serves MCP on this machine, so it pushes the message straight into the recipient's session.
- Claude Code recipient: the session's inbox socket, the same path the orchestrator wake uses today.
- Codex recipient: `codex queue --thread <id> --message <text>`.
- The Codex thread id is the newest Codex session file whose working folder is the task's worktree.
- The text starts with "[message from <sender>; answer with message_send to <name>]".

### What I tested on Codex 0.177.4 (throwaway session, not elias's)
- Idle session: the queued message starts a turn at once.
- Busy session: it arrives right after the current turn.
- A half-typed draft in the prompt box stays.
- Unknown thread: exit code 1 with a clear message.

### Rules
- Refused: empty text, text over 16,000 characters, an unknown name, a task with no live agent, a message to yourself.
- A failed push is an error the sender sees. No retry, no typing into the tmux window.
- Claude "held" or "no answer" counts as not delivered, as for the wake.
- Nothing is stored. Each send is one line in app.log.
- A task-to-task send lights the same card message flash as a native SendMessage does.

### Where it lives in the code
- New MCP handler; the push runs behind TaskServiceApi, which owns the process runner.
- The Claude inbox sender moves out of src/runtime so the wake and the relay share it.

### Decided with reuven
- codex queue over app-server turn/steer (launch change) and over next-turn hooks (no idle wake).
- No message store and no agent_list tool for now; both are noted as follow-ups.

## Steps

1. Spec and ADR (this commit).
2. Tests first: the tool's resolution and refusals, the message line, the
   Codex thread lookup and queue command, the prompt and instructions text.
3. Code: `message_send` handler; delivery behind `TaskServiceApi`
   (the Claude inbox sender moves out of `src/runtime` so both callers share
   it; `codex queue` runs through `ProcessRunner`).
4. Prompts: one messaging line in the task block for both harnesses; one
   orchestrator section for both; the epic orchestrator prompt names the tool;
   the MCP server instructions name it.

## Not verified live

No real message has gone between two running agents. Mock tests and the
`codex queue` probe cover the relay. The first Codex agent's message to its
orchestrator after the board restarts is the live check.

## Follow-ups (not in this task)

- Unique session ids (UUID v7) that replace the numeric task and epic ids, so
  a message can address a session by id (operator, issue #15). Its own task in
  epic 69760.

- `agent_list`: a tool listing reachable agents (name, task, harness, live).
  Not needed now: task_search shows agent names and the prompt names the
  orchestrator.
- nilda (#100095), Codex hooks: a SessionStart hook can report
  `CODEX_THREAD_ID` (set in a Codex agent's shell), so the board can store the
  thread id instead of reading `<codex home>/sessions` for it.
- A message log in the store, if the operator asks for one (ADR 0009, Rejected).
- Orchestrators on Codex: they still need the board's wake, which uses Claude's
  inbox. `codex queue` could carry the wake too.
