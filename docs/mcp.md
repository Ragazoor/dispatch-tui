# MCP & Feeds

## Addressing tasks and sessions

Use the full canonical UUIDv7 for a task or epic argument. A dispatched caller supplies its own `X-Caller-Session-Id` on each request. The server checks its current role every time. Standalone callers send `X-Caller-Kind: session`. Never send both headers.

For `message_send`, copy the recipient's full session UUID into `to`. A resume keeps that UUID. Replacement creates a new one. Delivery waits for the harness to report its conversation at session start. An unknown binding, stale session, name, number or shortened UUID produces an error. The delivery path never selects a conversation by recency.

## MCP Notification Flow

When an MCP handler mutates the database, the TUI must refresh to show the change. This is the propagation path:

```
MCP handler (e.g. handle_update_task)
  → mutates via state.task_svc / state.epic_svc   # never state.db — that's a compile error
  → calls state.notify()                          # McpState method
    → sends BoardEvent::Refresh via mpsc::UnboundedSender
      → runtime event loop receives it             # tokio::select! in run_event_loop()
        → calls rt.exec_refresh_from_db(app)
          → reads all tasks/epics from DB
          → calls app.update(Message::Task(TaskMessage::Refresh(tasks)))
            → App replaces its in-memory task list, re-renders
```

Key types in the chain:
- `BoardEvent` (`src/board_event.rs::BoardEvent`) — `Refresh` (catch-all full reload), `TaskChanged(TaskId)` / `EpicChanged(EpicId)` (targeted single-row reloads, preferred when the changed entity is known), and `ResumeTask { id, message }` (not a reload: `task_resume` asks the board to run its own resume; see "MCP State Machines")
- `McpState::notify()` — fire-and-forget send on the channel
- `TuiRuntime::exec_refresh_from_db()` (`src/runtime/tasks.rs`) — reloads tasks, epics, and usage from DB
- `TaskMessage::Refresh` (`src/tui/messages/task.rs`) — carries the fresh task list into the App, wrapped as `Message::Task`

Agents send with the `message_send` tool, which pushes the message straight to
the recipient's Claude Code inbox socket or Codex server (`SendAgentMessageViaMcp`
in `docs/specs/mcp-task-tools.allium`, ADR 0009, ADR 0010). Native `SendMessage` between
Claude sessions still works and is still observed through the hook pipeline.
A task-to-task send by either path updates `Task.last_peer_message_sent_at`
and `last_peer_message_received_at`. On the ordinary DB-refresh path,
`detect_task_transition_notifications`
(`src/tui/update/agent.rs`) diffs them against the previous in-memory row on
each refresh and flashes `AgentTracking::message_flash_sent`/`message_flash`
accordingly. See `HookPeerMessageSent` in `docs/specs/agent-health.allium`.

When two Claude processes share a conversation, both can have the same
`DISPATCH_SESSION_ID` and agent name. A board resume preserves both.
For a task message, Dispatch looks up each registry pane in tmux, since a
pane can move after Claude records its window. Only one process in the
task's recorded window may receive the message. An ambiguity error lists
the competing PIDs and locations so the operator can identify the copies.

Claude Code can leave an idle session's inbox open while the conversation
is parked for a background job. If the selected registry entry reports a
`parkedJobId`, Dispatch refuses the send before connecting to either inbox.
Bring the original conversation back to the foreground in its window.
If the window shows Claude's agent view after a switch, press `Esc` there
to undo the switch. Resend the message after restoring the session. The
board retries pending orchestrator wakes automatically.

The flash can appear while a message is still queued. For a busy Codex
recipient, `src/mcp/handlers/message.rs::watch_handoff` watches for the exact
message as user input in the session rollout. If the watch fails,
`BoardEvent::MessageUnconfirmed` opens a board error without a DB refresh.
See [Troubleshooting](reference.md#troubleshooting).

Before a Codex task agent can call `session_wrap-up` or `session_exit` on
its own task, Dispatch checks the bound thread's queue for messages. The
queue survives a board restart even though the rollout watch ends. A
waiting message defers the call until the agent ends its turn and acts on
the message. Ordinary prompts do not block either call. If the queue is
unreadable, retry the call or close from the board.

The board orders sends to that session with the final queue check and
close. A message can still arrive during a rebase. In that case the
rebase lands and only `session_exit` needs to be retried with the same
token. Once the close succeeds a sender sees an inactive session, even
before the host tears down the window.

An orchestrator wake (`src/runtime/orchestrator_wake.rs::wake_line`, `WakeGoesToTheInbox` in
`docs/specs/agent-health.allium`) sends only the `[dispatch] Epic #N: …` line.
The long "Another Claude session sent a message… permission laundering"
paragraph the orchestrator sees around it comes from Claude Code, which adds it
to every inbox message, `SendMessage` ones included. Dispatch cannot remove it,
so do not try from this side. Checked on 2026-11-30 against the `claude`
binary's strings: every peer-header variant (with or without `from=`, and the
"delivered by your host application" one) carries the same paragraph, and no
`~/.claude` setting adds it. The operator has filed Claude Code feedback asking
that a program's inbox message look the same as a session's.

Hooks deliberately do **not** reach that channel. Every Claude Code hook now
posts to `/hook`, served by the same Axum router as `/mcp`
(`src/mcp/handlers/hooks.rs::handle_hook`), but an applied event emits no
`BoardEvent`: a `PreToolUse` arrives on every tool call of every live session, so
a notification each would cost one extra row read and one full repaint per tool
call, in the process that also draws the board. The tick-driven refresh that
picked these writes up when hooks wrote to the database directly still does, at
a rate that does not scale with how busy the agents are. See `HookDelivery` in
`docs/specs/agent-health.allium` for what the endpoint guarantees, and
`src/hooks/` for the client side.

## MCP State Machines

`McpState` holds no multi-call handshake state. The wrap-up handshake that used to live in an in-memory map there is a pair of request rows in the shared store (`store-split.allium: SessionRequest`), so it survives a board restart.

**`session_wrap-up` → `session_exit` handoff** (`src/mcp/handlers/tasks/wrap_up.rs`; `docs/specs/store-split.allium`: `RequestWrapUp`, `RequestExitSession`, W1-W13):

`session_wrap-up(task_id, action)` runs its **host-local checks first** — the task is wrappable (running or review, a worktree, not review-tagged), the worktree is committed, and for `rebase` the worktree names a branch — so a refusal writes no row and issues no token. Then it writes a request through `TaskService::request_wrap_up`: one `session_requests` row of kind `session_wrap-up` naming this host and recording the action (`rebase` | `done` | `pr`). The module re-checks wrappability, review tags, that the worktree is on this host, and that the task holds no other open session request (an `INVALID_PARAMS` refusal in the module's words). The task's `status` is unchanged by `session_wrap-up` in every case — it stays whatever it was (`running`) until the closing call.

**The board does not run the verify command.** The agent runs it in its own worktree on the `rebase` and `pr` paths (the wrap-up skill's Step 6), once, before `session_wrap-up`; `done` runs none. No response names the command or asks for a re-run, even after a `rebase` that moved the worktree's HEAD. See `AgentsRunTheVerifyCommand` in `docs/specs/mcp-task-tools.allium`.

- `done` and `pr` have no host work: the module writes the row already done, and the tool answers at once.
- `rebase` writes a `requested` row and **waits** on it (`McpState::wrap_up_wait_cap`, `WRAP_UP_WAIT_CAP` = the 120s rebase deadline plus the 10s backstop grace), waking on the subscription's change signal. This board's session reactor does the rebase (see below). A done row answers with the success text; a failed row is an `INTERNAL_ERROR` `session_wrap-up failed: <reason>` (a conflict's reason names the files, and the module has set the Conflict sub_status; `timed out`, `deadline passed` and `host restarted` read the same way); a row still open when the wait ends is an error naming the request and saying no token was issued.

**The exit token is the id of the done `wrap_up` row** (`Exit token: <id>` in the response). Only the task's most recent done `wrap_up` row is valid, each is consumed once, a later dispatch of the task voids it, and it survives a board restart.

The `/retro` skill (the mandatory reflection step — there is no in-handler reflection prompt anymore) does **not** run between these two calls. The `/wrap-up` skill invokes it earlier, before its commit step and ahead of `session_wrap-up`, so any agent-context fix retro makes is committed with the session's work rather than stranded after the rebase or the push.

`session_exit(task_id, token, action, pr_url?)` is a **single call**. The tool refuses a missing token or action itself (with today's text); everything else is one `TaskService::request_exit_session` call, which is ONE module transaction:
1. The module checks the token (a done wrap_up row of this task, the most recent, not voided by a later dispatch, not consumed), that `action` matches the row's (mismatch → error naming both actions), that `task.tmux_window` is still set ("no active session" otherwise), and that `pr_url` is present iff `action = "pr"`. An unparseable token names no row and is refused as `invalid exit token`.
2. It applies the terminal mutation: `rebase`/`done` → `status = Done`; `pr` → `status = Review`, `url` set to the pr-typed URL; the window is cleared, the epic status rolled up, a phoenix successor respawned.
3. It writes the `session_exit` row, naming the window for the teardown, and consumes the token. It starts no other task: in an orchestrated epic the orchestrator starts the next one (`orchestrators.allium: OrchestratorStartsATask`).

The close is whole or absent: a refused call changes nothing and **leaves the token valid**, so the agent fixes the cause and calls again. The state the old board-side close had — token spent, terminal write failed, a successful response telling the agent to stop — no longer exists. The response is `Session closed.`. **The tool does not wait for the teardown**: it kills this agent's own window, so a reply that waited would never be read, and a failed teardown does not undo the close. A call that got no answer from the store is settled from the rows — an `session_exit` row that consumed the token means the close took effect and the accepted response is returned; none means it did not, and the error says so and that the token is still valid. Only complete rows can show "none": while they are incomplete the error says the board cannot tell whether the close took effect (`ToolsWaitForCompleteRows`).

**The host's side** (`src/runtime/session_reactor.rs`, `TaskService::serve_session_request` in `src/service/tasks/session.rs`): this board's reactor claims each `requested` row, whatever host it names (the module's claim clears a Conflict sub_status), and under the row's own deadline (`DeadlineRunner`) either runs `finish_task` (a `session_wrap-up` rebase) or kills the window the row names (an `session_exit` teardown), then reports done or failed. A genuine rebase conflict is reported with `conflict = true` and the module sets the sub_status; the host writes no task field. For a close into Done of a task carrying a PR url the host also runs `gh pr close` (`ClosePrOnDone`). A failed teardown never reverts the close. See `docs/invariants.md` ("Dispatch seam", "Session seam").

This closes a race that existed when `session_wrap-up("pr")` used to set `status = review` immediately: that armed PR-merge polling (`PollPrStatus`) before the session was actually closed, so a merge/close could null `tmux_window` while the agent was still working. Now a PR task never becomes poll-visible until the exact same transaction that also ends the session.

A crash before the closing call leaves no stranded state: the task simply hasn't transitioned yet, and the token (a row) stays valid until a newer wrap-up, a dispatch or the close replaces it. A board that restarts mid-rebase fails that row `host restarted` at startup and does not resume it; the agent's waiting `session_wrap-up` died with the board and it calls `session_wrap-up` again. `task_update(status="done")` closes in the module too (`close_task`, `store-split.allium: RequestCloseTask`): no token and no chain, and a `close` row for the host's teardown when the task has a window or a PR.

Do not add new ad-hoc state machines on `McpState` without documenting them here.

**`task_resume`** (`docs/specs/mcp-task-tools.allium` rule `ResumeTaskViaMcp`) wakes a detached agent with its conversation. The handler requires a Running, Review or Done task with a worktree and no attached window. It sends `BoardEvent::ResumeTask { id, message }` and acknowledges the request without waiting for the session.

The board applies the same host check and `TaskCommand::Resume` as Space. `src/dispatch/agents.rs::resume_agent_for` checks window ownership before reattaching. On reattachment the board reports any undelivered message. On launch it passes the message as a prompt through `.claude-prompt`. Claude needs a bound conversation for `claude --resume <id>`. Codex needs a matching saved or bound thread, or a complete search establishing a unique user thread when neither ID exists. For a task with no session to resume, `task_dispatch` after `task_update(status="backlog")` still starts a new agent with none of the old context.

## MCP Error Codes

MCP handlers in `src/mcp/handlers/` return JSON-RPC error objects using two codes (the context resource methods also answer `-32600` for a missing or malformed caller identity):

| Code | Meaning | When to use |
|------|---------|-------------|
| `-32602` | Invalid params | Validation failure, missing required field, unknown tool name — maps to `ServiceError::Validation` |
| `-32603` | Internal error | Unexpected DB error, I/O failure — maps to `ServiceError::Internal` or `anyhow` errors |

Use `JsonRpcResponse::err(id, -32602, msg)` for anything the caller can fix; use `-32603` for anything they can't.

These codes never reach a client through `tools/call`: `handle_tools_call` re-wraps every tool failure, including an agent name that resolves to no task, as an `isError` result carrying the message. Only a missing or malformed caller identity is a JSON-RPC error there (`-32600`). A `tools/call` that omits `arguments` is treated as `{}`.

## Loopback only

The agent port rejects (HTTP 403) any request whose `Host` or `Origin` is not `127.0.0.1`, `localhost` or `[::1]`, on `/mcp`, the hook path, the pane-view path, the pane-resume path an orchestrator's pane's epic-pane view and answer paths, and the board orchestrator's pane's board-pane view path. This stops a DNS-rebinding page from calling tools. See `NonLoopbackRequestsAreRefused` in `docs/specs/mcp-task-tools.allium`.

## Server instructions

`initialize` returns an identity-free `instructions` string (`SERVER_INSTRUCTIONS` in `src/mcp/handlers/dispatch.rs`), which Claude Code loads into every connected session's system prompt. It holds only conventions that span several tools: an agent name works wherever a task id does, direct messaging by name depends on both sessions supporting it, and epic tasks are siblings. Repository policy and per-task rules stay in the dispatch prompt. See `InstructionsCoverOnlyConventionsNoSchemaStates` in `docs/specs/mcp-task-tools.allium`.

## Context resources

The server offers read-only context as MCP resources (`resources/list`, `resources/read`), declared beside `tools` in `initialize` (no `subscribe`, no `listChanged`, no skills extension). Logic lives in `src/mcp/handlers/context.rs`; the behaviour is `McpContextResources` in `docs/specs/mcp-task-tools.allium`.

| URI | Serves |
|-----|--------|
| `skill://<name>/SKILL.md` | the skill file from the copy built into the binary (`src/setup/plugins.rs::built_in_skills_dir`), never the installed copy |
| `skill://<name>/references/<file>.md` | a file from that skill's `references/` directory |
| `dispatch://learnings/<id>` | an approved learning's summary then detail |
| `dispatch://task/self` | the caller's own task, rendered as `task_search` does (`src/mcp/handlers/tasks/mod.rs::task_detail_text`) |

Dispatch launches Codex with its native skills plugin. The skill resources remain available to MCP readers. A failed plugin check stops a Codex launch or resume. See [Agent-Facing Skill Copy](reference.md#agent-facing-skill-copy).

**Tool twin.** Claude Code does not pull resources into an agent's context by itself, so `context_read(uri)` returns the same text. Listing is paged (50 entries, opaque position-based `nextCursor`) in a fixed order: own task, skills by name, learnings by id.

**Error envelopes.** A missing or malformed identity is `-32600` on `resources/list`, `resources/read` and `context_read` (`initialize` and `tools/list` stay identity-free). A URI that does not resolve is `-32602` naming the URI on `resources/read`, and the same message as an `isError` tool result on `context_read`. An invalid cursor is `-32602`; an internal failure is `-32603` (`isError` on `context_read`).

**Never served.** No URI reaches an epic, a trajectory, usage data, `host.json`, the store, or a repository file; unapproved or deleted learnings read as unknown. Reads record no retrieval and write nothing, so `learning_rate` still requires a retrieval.

## Notifications

JSON-RPC 2.0 §4.1 forbids replying to a Notification (a request with no `id`). The MCP streamable-HTTP transport maps this to `HTTP 202 Accepted` with an empty body. `handle_mcp` short-circuits any request where `id.is_none()` to a 202 — including unknown methods. Claude Code sends `notifications/initialized` after every `initialize`; replying to it (even with an error) makes its strict response schema reject `id: null` and aborts the MCP session.

## Debugging MCP handlers

The MCP server listens on port 3142 by default (override with `DISPATCH_PORT`), on the `/mcp` path — posting to the bare origin gives a 404. `tools/call`, `resources/list` and `resources/read` also need a caller-identity header: exactly one of `X-Caller-Session-Id` or `X-Caller-Kind`, never both. When a handler misbehaves you can reproduce it without going through Claude Code:

```bash
# Tail server logs while the TUI runs (logs go to stderr; redirect when launching)
RUST_LOG=dispatch=debug cargo run -- tui 2> /tmp/dispatch.log
tail -f /tmp/dispatch.log

# Send a manual JSON-RPC request to a tool (e.g. task_search)
curl -s -X POST http://127.0.0.1:3142/mcp \
  -H 'Content-Type: application/json' \
  -H 'X-Caller-Kind: session' \
  -d '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"task_search","arguments":{}}}' \
  | jq

# Reproduce a failing update — substitute the offending arguments
curl -s -X POST http://127.0.0.1:3142/mcp \
  -H 'Content-Type: application/json' \
  -H 'X-Caller-Kind: session' \
  -d '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"task_update","arguments":{"task_ids":["0194ed5b-f38a-71a7-93fe-7d246f201bae"],"status":"done"}}}' \
  | jq
```

`tools/list` returns the tool schemas — useful when the argument shape isn't obvious.

## Feed Epics

Feed epics are epics whose tasks are populated externally by a shell command rather than by a human. When an epic has a `feed_command` set, the runtime runs it periodically (`feed_interval_secs`) and calls the `ingest_feed` reducer to sync the results. Each feed task has an `external_id` that is used as the upsert key — tasks are created on first appearance and updated (but not deleted) on subsequent runs.

Feed tasks appear in their own column on the kanban board (`SubStatus::Feed`). The schema is part of the store module. See `docs/specs/feeds.allium` for the full specification.

## Many tasks from one plan

When an epic-decomposition task creates many tasks from one large plan, set `plan_path` on the epic only, and point each task's description at its part of the plan. A task with `plan_path` set and `auto_run_plan` false gets a prompt that tells its agent to read the plan, summarise its approach and wait for confirmation (`src/dispatch/prompts.rs`), so each agent would summarise the whole plan first. A plan written for one task alone, in its own short file, does belong on that task. Ask the user if they asked for per-task plans.

## Knowledge Base Flow

The Knowledge Base is an inbox: dispatched agents record findings that have no home in the repo yet, and later agents find them with `learning_search`. No prompt carries its entries; lasting knowledge lives in the repo (`docs/specs/learnings.allium`).

### End-to-end lifecycle

1. **Agent records** — calls `learning_record(task_id, kind, summary, scope, ...)` during a task or at wrap-up. The entry is immediately active, and `learning_search` finds it for agents working in the matching scope.
2. **Agent searches** — calls `learning_search(task_id, query)` when something is unclear. Each returned entry is recorded as a retrieval for the task, which makes it rateable.
3. **Agent rates** — calls `learning_rate(task_id, ratings)` when it acts on retrieved entries (`ratings` is a list of `{learning_id, verdict}`, applied all or nothing). `helped` increments `upvote_count` (raising the entry's priority in future results); `wrong` decrements `upvote_count` (a downvote; may go negative) and leaves the status unchanged; `not_applicable` (a result the agent read closely that did not fit the task) leaves the entry untouched and records the verdict. Only entries `learning_search` returned to the task can be rated. There is no human-approval step and no human-facing curation surface: entries land approved, and curation happens through MCP (`learning_rate`, `learning_delete`) plus a background job that archives approved entries with a non-positive score that have gone stale (see `docs/specs/learnings.allium`: `ArchiveStaleLearning`).

### Scope model

Each learning has a `scope` that determines which tasks' searches can return it:

| Scope | Included when | `scope_ref` |
|-------|---------------|-------------|
| `user` | Always | `null` |
| `repo` | Task's repo path matches | `repo_path` |
| `epic` | Task belongs to this epic | `str(epic_id)` |

`scope_ref` is auto-derived from the task context when omitted.

### Ordering

`learning_search` ranks entries by embedding similarity to the query plus a scope and upvote boost (`docs/specs/learnings.allium`: "Ranking"). `kind` confers no precedence.

### Status lifecycle

```
approved → archived (terminal)
```

Approved entries are searchable; archived entries are not. `rejected` remains a valid `LearningStatus` because existing rows still carry it, but nothing writes it any more — the reject path was removed with the TUI overlay.

### Implementation references

- `src/mcp/handlers/learnings.rs` — MCP tool handlers
- `src/service/learnings.rs` — `LearningService` (create, query, retrieval/verdicts, stale sweep, delete)
- `src/store/` — `LearningStore` trait, `LearningPatch`, `LearningFilter`
- `src/dispatch/agents.rs` — prompt augmentation in `dispatch_with_prompt()`
- `docs/specs/learnings.allium` — full domain specification
