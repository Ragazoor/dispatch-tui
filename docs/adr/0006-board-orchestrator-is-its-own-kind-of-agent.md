# 0006. The board orchestrator is its own kind of agent

## Status

Accepted, 2026-12-11. Settled with the operator.

Amended by [ADR 0007](0007-one-database-one-user-one-machine.md)
(2026-12-13): dispatch assumes one machine, so there is exactly one board
orchestrator, not one per machine. The last consequence below no longer
holds: with one machine there is no other machine's switch to protect. The
text below is kept as it was until epic 69750 restates
`docs/specs/board-orchestrator.allium`.

## Context

The operator runs one orchestrator per epic and answers waiting items in up
to four sessions. They want one agent per machine that runs the epic
orchestrators, owns a shared inbox of their items, and answers some of those
items itself under rules the operator approved
(`docs/specs/board-orchestrator.allium`).

An epic orchestrator (`core/Orchestrator`) belongs to an epic's switch
(`core/EpicOrchestration`). Its session, its card, its wakes and rule O4
(one orchestrator on any path from a root epic to a leaf) are all keyed by
that epic.

## Decision

The board orchestrator is a new entity, `BoardOrchestrator`, one per
machine, with no epic. It reuses the epic orchestrator's mechanics (named
session, restart budget, side pane, wake line) but not its row. O4 does not
count it. Its own waiting items have no epic. It shows on the board as a
status bar segment and an inbox lens, not as a card in a column.

## Rejected alternatives

- **An epic orchestrator on the root epic.** It would cover every epic's
  subtree, so O4 would forbid every other orchestrator. It would also inherit
  the duty to start tasks and watch task agents, which the operator ruled
  out: it talks only to epic orchestrators.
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
- Switching orchestrators on and off becomes routine work of an agent. It
  relies on the switch being per machine (orchestrators.allium: O20), so the
  board orchestrator of one machine never turns off another machine's.
