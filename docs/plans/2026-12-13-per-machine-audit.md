# Per-machine audit: what the store shares between machines

> The operator is dropping multi-machine modelling (2026-12-13, waiting item #190): dispatch assumes one database, one user and one machine. This doc lands as the checklist of host-keyed tables and views for that removal work, which deletes it when done. The per-machine tasks below were closed unstarted.

Task: nisha (#99980), epic 69750 "Per-machine detail". Date: 2026-12-13.
Research only. Nothing here changes behaviour.

## The rule

The operator, 2026-12-11 (orchestrators.allium O20, docs/adr/0005-orchestration-is-per-machine.md):
the board's overview is shared between machines. That is which epics and tasks exist,
their agents, and their status (running, review, done), plus the ready mark (operator's decision).
Every other detail belongs to one machine.

## How the store shares today

- Every view keys on the **person** (`ctx.sender()`), never on the machine
  (`spacetime/module/src/views.rs`). All machines of one person get the same rows.
- Only four asks narrow by machine, and only in the board's SQL, not in the view:
  `own_settings`, `visible_dispatch_requests`, `visible_session_requests`,
  `visible_feed_requests` (`WHERE host = '<this host>'`, `src/sync/sdk_connector/queries.rs`).
- O20's tables (switch, orchestrators, log, notes, waiting items) carry a `host` column,
  but the views deliver every machine's rows. The board filters to its own host
  (`src/store/queries/orchestrators.rs`, `src/models/board_orchestrator.rs`).
  So "per machine" today means **tagged with a machine and shown only there**,
  not **withheld by the store**.

Legend: **O** overview, **D** detail, **?** unclear (needs the operator), **M** a path or name on one
machine's disk, **x** dead (nothing reads or writes it).

## Tables a board subscribes to

### tasks (views `own_tasks`, `covered_tasks`; subscribed)

| Column | Mark | Note |
|---|---|---|
| id, title, status, sub_status, epic_id, completed_at | O | the card itself |
| host | O | which machine handles it; sevda (#99979) locks on it |
| owner, created_by | O | board placement / who made it |
| created_at, updated_at | O | |
| phoenix | ? | task kind (repeats) |
| description, plan_path | ? | what the work is |
| repo_path, worktree | M | paths on the handling machine's disk |
| base_branch, tag, labels, url, url_type, external_id, left_feed | ? | what the work is; feed bookkeeping |
| model, wrap_up_mode, auto_run_plan | ? | how its agent launches and ends |
| schedule, next_due, schedule_error | ? | schedules.allium; module computes next_due |
| sort_order | ? | manual card order |
| pr_learnings_gate_shown_at | D | one session's gate stamp |
| tmux_window, last_pre_tool_use_at, last_notification_at, live_subagents, stop_pending, stop_pending_at | x | moved to the agent row in A4; "never written" (`agent.rs` header) |
| live_shells, oldest_live_shell_started_at, last_peer_message_sent_at, last_peer_message_received_at, alias | x | |

### epics (views `own_epics`, `covered_epics`; subscribed)

| Column | Mark | Note |
|---|---|---|
| id, title, status, parent_epic_id, completed_at, created_by, created_at, updated_at | O | |
| description, plan_path, sort_order | ? | |
| feed_command, feed_interval_secs, feed_role, origin, feed_append_only, group_by_repo, feed_command_set_by | ? | feed setup; a poll owner on one host runs it |
| orchestrator_model | **D** | orchestrator setting. O20 put start rule and limit per machine; this one is still one value per epic |
| auto_dispatch, workspace_id, visibility | x | |

### agents (view `visible_agents`; subscribed)

Served for held tasks **and** for every agent on a machine the person owns.

| Column | Mark | Note |
|---|---|---|
| id, task_id, name, state, host | O | "their agents" |
| tmux_window | ? | per-machine fact, but live vs paused on every card reads it (`Agent.is_live`, `src/models/agents.rs`) |
| session_busy, stop_pending, background_* (4), live_subagents | ? | session facts the handling machine's hooks write; some feed card signals |
| start_mode, started_at, ended_at, end_reason, window_launch, last_pre_tool_use_at, last_notification_at, stop_pending_at | D | session history and hook times |

### task_changes (view `visible_task_changes`; subscribed) — **D**

The change history of every held task: at, field, from_value, to_value, actor. Any machine writes a row
when it edits a task. Readers: task_search's "Changes:" list, the orchestrator wake
(`src/runtime/orchestrator_wake.rs`) and orchestrator queries. Cost of moving it: another machine's
task_search loses the history of tasks it does not handle.

### ready_marks (view `visible_ready_marks`) — **O** by the operator's decision

### O20 tables (all subscribed, every machine's rows, board filters by host)

- host_orchestrations (switch, start_rule, max_parallel): per machine, done.
- orchestrators (name, host, tmux_window, started_at, restarted_once, session_died, last_turn_at):
  name and host are O (an orchestrator is an agent, O21); the session facts are D, delivered everywhere.
- orchestrator_log, epic_notes, waiting_items: per machine, done. Delivered to every machine of the person.

### Per-person rows, shared across one person's machines

| Table / view | Mark | Note |
|---|---|---|
| subscriptions (`own_subscriptions`) — follows | ? | decide what the board holds; queries.rs: "a change made on another of their machines arrives here" on purpose |
| bookmarks (`own_bookmarks`) | D | |
| unseen_tasks (`own_unseen_tasks`) | D | the unseen dot; landing on a card on one machine clears it on all |
| work_packages, work_package_links (`own_packages`, `visible_work_package_links`) | D | one person's grouping |

### Knowledge base

| Table / view | Mark | Note |
|---|---|---|
| learnings (`visible_learnings`) | ? | served to all, unfiltered; scope is repo/user/epic, never host. tables.rs: "Never actually per-machine data" |
| learning_retrievals (`visible_learning_retrievals`) | D | per task; tables.rs: `rate_learning` must see every host's retrievals of a task |
| learning_verdicts | D | view exists, **not subscribed**; read by the module only |

### Machine-scoped already

| Table / view | State |
|---|---|
| settings (`own_settings`) | per host; view serves all owned hosts, ask narrows |
| dispatch_requests, session_requests, feed_requests | per host the same way. worktree, tmux_window, repo_path are M |
| poll_owners (`visible_poll_owners`) | O: says which machine runs a feed. Must stay shared |

### Public tables

| Table | Mark | Note |
|---|---|---|
| hosts | O | the machine registry; a task's host must resolve |
| user_profiles | O | people directory |
| repo_paths | M/? | one row per path per host; verify_command and default_wrap_up_mode are shared between hosts by github_path (on purpose, `core.allium: SavedRepoPath.github_path`) |
| repo_base_branches | ? | base-branch history, no host column |
| schema_version, rules_version | — | store metadata |
| handed_out_agent_names | x | retired, but still public |

## Served on demand (procedures), not subscribed

- `own_usage_summary` over usage_events: per person (recorded_by), no host column. **D**, shared across the person's machines.
- `read_archived_task`, `list_archived_tasks`: every archived task, no host. **?**
- `check_deletable`: reads live rows, no data of its own.

## Never served to a board

task_subagents (no subscription; the board reads the agent's count), retired_feed_items,
store_owner, dispatch_request_timeouts, session_request_timeouts.
Dead: todos, task_watchers (its view is unsubscribed), task_shells, filter_presets, workspaces,
memberships, epic_orchestrations.

## Operator's answers

- 2026-12-13 (item #189): task and epic fields stay overview, and learning retrievals stay shared. No task for either.
- 2026-12-13 (item #188): tagging a row with its host and having the board hide other machines' rows is enough, as O20 does. No task for store-side filtering. Every per-machine move below follows that pattern.
- 2026-12-13 (item #187): only unseen marks move per machine; bookmarks and work packages stay per person. Task: yamini (#99995).
- 2026-12-13 (item #186): the orchestrator model moves onto the per-machine switch, task ahiga (#99997); usage events record their machine, task yosef (#99996).
- 2026-12-13 (item #185): task change history and the agent's session facts (busy, stop, background counts, hook times) stay shared. They count as part of the overview: a task's agent and its status. No task.

## Candidates for a per-machine move

1. task_changes: show a task's history only on the machine that handles the task.
2. Agent session facts (session_busy, stop_pending, background counts, hook times): hold only on the handling machine. Depends on whether "agent status" includes live/paused/busy.
3. epics.orchestrator_model: move onto the per-machine switch, beside start rule and limit.
4. Orchestrator session facts: deliver only the own machine's (today filtered on the board).
5. Bookmarks, unseen marks, work packages: per machine instead of per person.
6. usage_events: add the machine, summarise per machine.
7. learning_retrievals: per machine, if rate_learning can read the handling machine's only.
8. Delivery: make the views withhold other machines' detail, instead of the board filtering.

Recommend keeping shared: learnings, ready marks, follows, poll owners, hosts, user profiles,
repo lists, and the task and epic fields marked "?" until the operator says otherwise.
