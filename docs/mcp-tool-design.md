# MCP Tool Design

How dispatch writes tools for agents. The references are Anthropic's "Define tools" page (platform.claude.com, under
agents-and-tools) and its "Writing tools for agents" engineering post
(anthropic.com/engineering).
The mechanical steps for adding a tool are in [how-to.md](how-to.md); the rules
a test can hold are in `docs/specs/mcp-task-tools.allium` ("Tool descriptions"
and "Tool definitions follow the authoring standard"). This page is the *why*
and the checklist.

## Checklist for a new tool

1. **Design by capability, not by endpoint.** One tool per thing an agent wants
   to get done. If the operation is an update over existing state, extend the
   update tool; do not add a delete or reset twin. Avoid overlapping tools —
   they cost the agent a choice and no benefit. Watch for pairs that are one
   capability: a single and a batch form, an on and an off, a get by id and a
   filtered list. Keep apart what needs different annotations: a read and a
   write of the same config are two tools, and so are an update and a delete
   (ADR 0002). Keep create and update apart: their required fields differ.
   Before you add a delete or reset, ask whether the thing has a create and
   delete lifecycle of its own. A discrete entity with its own identity (a
   work package) does. A sparse value, or a set of fields that update
   independently, does not: clearing one is an ordinary write. When an
   operation is already possible but agents cannot tell, the defect is
   discoverability: fix the description and pin the behaviour with a test
   instead of adding a tool.
2. **Agents are first-class users.** A capability the TUI offers needs an MCP
   tool too.
3. **Describe it like a briefing for a new colleague.** At least three
   sentences: what it does, when to use it (and when to reach for a neighbour
   instead), what it returns or does not return. The floor is enforced by
   `every_tool_description_meets_the_detail_floor`; the spec lists what *not* to
   put there (next steps, refusal reasons, code names).
4. **Describe every argument.** Say what it means and how it changes the call.
   Use unambiguous names (`epic_id`, not `epic`). A shared argument uses the one
   shared wording. Enforced by `every_argument_carries_a_description`.
   A new value word (a state, a section) must not already name something else
   the operator sees: grep `docs/specs/core.allium`'s enums and the board's
   labels, not prose. `parked` was nearly an MCP agent state while it already
   named a board review section.
5. **Let the schema carry constraints.** Use `enum` for closed sets, `required`
   for mandatory fields, and prefer required arguments over silent fallbacks.
   An argument the server could infer from the caller (`task_create`'s
   `epic_id`, once inherited from the calling agent's own task) is still
   required: a wrong inferred value is silent and spreads, as an epic-less task
   creates epic-less children. Keep an explicit `null` so "none" stays
   sayable. The point is to force a decision, not a value, and a catch-all
   bucket to park loose work in is a value nobody chose. The tool and its refusal should
   explain how to choose. For `task_create`, point to `epic_search` and the
   goal of the new work. The caller's epic identifies siblings. It gives
   no default for new work. If the choice is unclear, ask the covering
   orchestrator or else the operator before filing. If some legitimate caller would have
   no honest answer to give, the design is wrong: raise it rather than add a
   placeholder value.
6. **Name it `<noun>_<verb>`.** The noun is singular and comes first; noun
   and verb are one word each, with `-` inside a word if needed. `search`
   reads a collection, `read` reads one fixed thing. Build the noun from words
   the agent already meets, such as Claude Code's own messages, not from an
   internal code name: the Claude subscription windows are `usage-limit_read`
   ("usage limit" is what Claude Code says), not `budget_read` after the <!-- allow-phantom-symbol: a name deliberately not used -->
   `BudgetSnapshot` type, which reads as a spend budget. Drop a qualifier
   every caller already implies: the operator chose `message_send` over
   `agent-message_send`, since every message goes to an agent. The rule and the
   rename table are in [ADR 0002](adr/0002-mcp-tool-names-are-noun-verb.md).
7. **Declare an access class.** `read_only`, `write`, `idempotent` or
   `destructive` goes next to the name in `mcp_tools!`. It becomes the MCP
   `annotations` hints (`readOnlyHint`, `destructiveHint`, `idempotentHint`,
   `openWorldHint`, `title`). Pick `destructive` only when no other call undoes
   it.
8. **Return high-signal text.** Names and titles beside ids. No internal
   handles. Put the *next step* in the response, where it arrives just in time,
   not in the description.
9. **Bound the response.** Give list tools filters and a `limit` with a default.
   When truncating, say how to narrow the request.
10. **Write errors that fix the call.** Say what was wrong and what a valid call
   looks like. Use the named codes in `src/mcp/handlers/types.rs`. No raw
   internals.
11. **Test with real agent behaviour.** The per-task trajectory log records every
    call with arguments and result. Read it to find confusion, repeated errors
    and redundant calls, then edit the description and measure again. Small
    wording changes move behaviour. The files are
    `<data_dir>/trajectories/<task_id>.jsonl`, one JSON object per call with
    `method`, `args`, `result` and `timestamp`. Aggregate them by method:
    calls, reply length (`result.content[0].text`), bare empty replies and the
    arguments used. That showed a list tool with no default limit (258 KB
    replies) and empty replies from a silently narrowed scope, which no
    description reveals. Filter by `timestamp`, since older files use retired
    tool names. Errors are not reliably flagged with `isError`, so match the
    reply text.

**Before you trim a description, read why it is long.** Most long tool or
prompt text was added on purpose after a documented failure: the three-sentence
floor and the field lists of the update tools each have a test or spec comment
behind them. Read that test or comment first. An audit that skipped this step
proposed reversing both tests, and half its claims were wrong. Claude Code
already defers loading MCP tools by itself, so the server neither can nor needs
to control that.

## Audit of the current tools (task 45068)

Checked every tool in `mcp_tools!` against the guidance above.

| Practice | State | Action |
|---|---|---|
| Detailed descriptions (3+ sentences) | Met. Enforced by test. `learning_record` is one sentence on purpose (spec). | None |
| Every argument described | Met for all 25 tools at the audit; the four work-package tools added since meet it too. | Added a test so it stays met |
| Closed sets as `enum` | Met (`status`, `tag`, `wrap_up_mode`, `model`, `orchestrator_model`, `default_task_model`, `url_type`). | None |
| Consolidation | **Met.** Three pairs overlapped, and all are merged. (The first, a watch subscribe/unsubscribe pair merged as `watch_task`, was later removed along with `override_poll_owner` in task 53250.) `get_managed_feed_config`/`set_managed_feed_config` became `managed_feed_config` (task 45073): no arguments reads, any argument writes, and it is annotated as a write because annotations cannot say both. `update_task`/`task_update` became `task_update` (task 45071): a call with one id is the single update. `task_create` and `task_update` stay apart: their required fields differ, and an upsert turns a wrong id into a new task.  Two more merged later (task 53252): `get_epic` became the `epic_id` form of `epic_search` (then `list_epics`), as `work-package_search` (then `list_work_packages`) already took `work_package_id`; `delete_work_package` became `delete: true` on `update_work_package`, which was then declared destructive. Neither merge uses a generic `action` argument: a per-action schema cannot say which fields each action needs, and annotations describe a whole tool. ADR 0002 reverses the two merges that mix a read or a delete into a write tool (`managed_feed_config`, `delete: true`): each tool gets one honest access class. The delete is `work-package_delete` again (task 99264), so `work-package_update` is idempotent. The same split gave `review-command_read` and `review-command_set`, and `feed-config_read` and `feed-config_set` (task 99266). | Tasks 45072, 53252, 99256 |
| Search over list-everything | Met. `task_search` and `epic_search` take a text `query`. One search tool across tasks and epics was rejected: they return different shapes. | None |
| Namespacing | **Changing.** Agents see `mcp__dispatch__<tool>`. Names inside it move from verb plus noun to `<noun>_<verb>` ([ADR 0002](adr/0002-mcp-tool-names-are-noun-verb.md)). | Task 99256's follow-up epic |
| Next step in the response, not the description | Met (`session_wrap-up` → `session_exit`). | None |
| Tool annotations | **Missing on every tool.** | Added. `mcp_tools!` now takes an access class per tool |
| Authoring guidance in the repo | **Missing.** `how-to.md` had the mechanics but no design guidance. | This page; linked from `how-to.md` and `AGENTS.md` |
| `input_examples` <!-- allow-phantom-symbol: Anthropic API field, not ours --> | Not used. The MCP protocol has no field for it; a worked example in a description is banned by the spec. | None |
| `response_format` <!-- allow-phantom-symbol: Anthropic guidance, not ours --> (concise/detailed) | Not offered. List tools already return one compact row per item and `get_*` return the full view. | Revisit if trajectories show agents over-fetching |
| Evaluation against real tasks | Not automated. The trajectory log is the source. | Follow-up if wanted |
