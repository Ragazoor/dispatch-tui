# 0006. The board orchestrator is its own kind of agent

## Status

Accepted, 2026-12-11. Settled with the operator.

Amended by [ADR 0007](0007-one-database-one-user-one-machine.md)
(2026-12-13): dispatch assumes one machine, so there is exactly one board
orchestrator, not one per machine. The Decision and the last consequence
below say so, and `docs/specs/board-orchestrator.allium` (B1) states it.

Amended 2026-12-13 by the operator's decision on board orchestrator item
#199: "You should be allowed to both create epics and tasks as well as
starting and editing them." The board orchestrator may now create and edit
epics and tasks, and start and resume tasks. It still edits no file, closes
no task, changes no epic's status, sets no feed command, switches orchestrators only through
`orchestrator-switch_set`, and messages no task agent. The first rejected
alternative and the last consequence below say so;
`docs/specs/board-orchestrator.allium` (B1, `NoEpicNoTask`) and
`docs/specs/mcp-task-tools.allium` (`BoardOrchestratorToolsOnly`) state
where each tool draws the line.

Amended 2026-12-17. The board orchestrator may set or clear a repository's
default wrap-up mode with `default-wrap-up-mode_set`. It can already choose
the mode on a task, and the default supplies the starting value for new
tasks. Agents run the verify command, so the board orchestrator cannot
call `verify-command_set`.

Amended 2026-12-17 by the operator's decision on item #393. The board
orchestrator can move epics between backlog and running and manage notes
on any epic. Closing an idle epic still requires a logged reason. Feed
commands remain the operator's because they run code.

## Context

The operator runs one orchestrator per epic and answers waiting items in up
to four sessions. They want one agent that runs the epic
orchestrators, owns a shared inbox of their items, and answers some of those
items itself under rules the operator approved
(`docs/specs/board-orchestrator.allium`).

An epic orchestrator (`core/Orchestrator`) belongs to an epic's switch
(`core/EpicOrchestration`). Its session, its card, its wakes and rule O4
(one orchestrator on any path from a root epic to a leaf) are all keyed by
that epic.

## Decision

The board orchestrator is a new entity, `BoardOrchestrator`. There is
exactly one, and it has no epic. It reuses the epic orchestrator's mechanics (named
session, restart budget, side pane, wake line) but not its row. O4 does not
count it. Its own waiting items have no epic. It shows on the board as a
status bar segment and an inbox lens, not as a card in a column.

## Rejected alternatives

- **An epic orchestrator on the root epic.** It would cover every epic's
  subtree, so O4 would forbid every other orchestrator. It would also inherit
  the duty to start tasks and watch task agents, which the operator ruled
  out: it talks only to epic orchestrators. (Since the 2026-12-13 amendment
  it may start a task when it chooses to; watching task agents is still not
  its duty.)
- **A board feature with no agent.** The board could list every item in one
  view, but could not answer any of them, could not learn rules from the
  operator, and could not decide which epics to orchestrate.
- **A card in the orchestrators view.** A card's column there says which of
  an epic's tasks need the operator. The board orchestrator has no tasks, so
  no column means anything for it.

## Consequences

- `core/WaitingItem.epic` becomes optional, and every reader of an item's
  epic must handle an item with none.
- `waiting-item_answer` gets exactly one caller besides the operator's own
  session: the board orchestrator, and only with a rule citation.
- Switching orchestrators on and off becomes routine work of an agent. With
  one machine and one switch per epic (ADR 0007), the board orchestrator
  switches the epic's one switch.
- Since the 2026-12-13 amendment it also creates, edits and starts epics and
  tasks. Its task writes name it as an agent by its name, so no new actor
  spelling reaches the store.
