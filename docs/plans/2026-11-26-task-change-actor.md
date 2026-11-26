# Task changes name their actor (task #99552)

Operator decisions (2026-11-26):

- A new append-only store table, `task_changes`, one row per change, kept for
  the task's lifetime (removed with the task's row).
- The epic log stays the orchestrator's own. `orchestrator-log_search` also
  lists the subtree's task changes, read from the new table, as a separate
  "Board changes" section.
- `task_search` (one task) shows its recent changes with their actor. No TUI
  surface in this task.
- The wake line adds "(by X)" only when a change row names the actor; it says
  nothing for a change with no row.

## What is recorded

A change row per field that differs between the stored row and the written
row, written by the module in the same write (`store_task`):
`created`, `status`, `sub_status`, `epic`; plus `ready` from
`mark_task_ready` / `clear_ready_mark`. A seed (restore) records nothing.

## The actor

Stored as one string: `operator`, `session`, `agent:<name>`,
`orchestrator:<name>`, `system:<component>`. The module cannot tell the
TUI from the MCP server (one connection), so the host passes it as a reducer
argument on every reducer a client calls to write a task. Reducers the store
or the reactor drive name their own actor:

| Path | Actor |
|---|---|
| TUI key or form | operator |
| MCP, task caller | agent:<the calling task's current agent name> |
| MCP, orchestrator caller | orchestrator:<name> |
| MCP, plain session | session |
| hook reducers (agent_state) | agent:<the task's current agent>, else system:hooks |
| tick sub-status reclassification | system:health |
| PR status reports | system:pr-poller |
| feed ingest | system:feed |
| repo-group routing relink | system:routing |
| dispatch claim | the caller of request_dispatch |
| dispatch provision / failure / timeout | system:reactor |
| exit / close | the caller of the reducer |
| wrap-up serve (claim clears conflict, rebase conflict) | system:reactor |
| schedule firing | system:schedule |
| phoenix respawn | system:schedule |

## Steps (spec, tests, code)

1. Spec: core.allium (TaskChange, ChangeActor), tasks.allium (recording,
   removal), agent-health.allium (wake text), mcp-task-tools.allium
   (log_search section, task_search changes, actor from identity).
2. Module: table, view `visible_task_changes`, `store_task` actor arg,
   reducer args; module-tests. Mirror in memory_caller,
   conformance test. Bump RULES_VERSION / BOARD_RULES_VERSION. Rebuild wasm,
   regenerate bindings.
3. Host: `ChangeActor` model, subscription + rows + decode, store query,
   TaskServiceApi actor threading, MCP identity mapping.
4. Wake text, log_search section, task_search section.
