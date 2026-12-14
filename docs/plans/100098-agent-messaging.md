# 100098: agent messaging that does not depend on Claude Code

filip (#100098), 2026-12-14. Decision: ADR 0009. Spec:
`docs/specs/mcp-task-tools.allium` (SendAgentMessageViaMcp and the two
delivery rules).

## Steps

1. Spec and ADR (this commit).
2. Tests first: the tool's resolution and refusals, the message line, the
   Codex thread lookup and queue command, the prompt and instructions text.
3. Code: `agent-message_send` handler; delivery behind `TaskServiceApi`
   (the Claude inbox sender moves out of `src/runtime` so both callers share
   it; `codex queue` runs through `ProcessRunner`).
4. Prompts: one messaging line in the task block for both harnesses; one
   orchestrator section for both; the epic orchestrator prompt names the tool;
   the MCP server instructions name it.

## Follow-ups (not in this task)

- `agent_list`: a tool listing reachable agents (name, task, harness, live).
  Not needed now: task_search shows agent names and the prompt names the
  orchestrator.
- nilda (#100095), Codex hooks: a SessionStart hook can report
  `CODEX_THREAD_ID` (set in a Codex agent's shell), so the board can store the
  thread id instead of reading `<codex home>/sessions` for it.
- A message log in the store, if the operator asks for one (ADR 0009, Rejected).
- Orchestrators on Codex: they still need the board's wake, which uses Claude's
  inbox. `codex queue` could carry the wake too.
