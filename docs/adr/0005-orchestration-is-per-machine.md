# 0005. Orchestration is per machine

## Status

Superseded by [ADR 0007](0007-one-database-one-user-one-machine.md)
(2026-12-13): dispatch assumes one machine, so an epic has one switch and one
orchestrator again. Accepted 2026-12-11 (task 99973, sefu; decision O20 in
`docs/specs/orchestrators.allium`); the text below is kept as it was.

## Context

An epic's orchestrator switch was one row for every machine
(`core.allium: EpicOrchestration`). Switching it off ended the orchestrator
on every machine and resolved every machine's open waiting items; switching
it on started one on every machine whose board found work. The settings, the
log and the notes were shared too.

The board orchestrator (yoko, #99967) runs one per machine and switches epic
orchestrators on and off as its daily work. A switch it flips must not stop
or start work on another machine.

The operator stated the general rule: the board's overview is shared between
machines (epics, tasks, agents, their status, the ready mark); everything
below that belongs to one machine.

## Decision

The whole switch is per machine: on/off, start rule and limit. The store
keeps one `EpicOrchestration` row per (epic, machine). O4's one orchestrator
on a path holds per machine, so machine A may orchestrate an epic while
machine B orchestrates its parent. Switching off on a machine resolves only
that machine's open items. The notes carry their machine, as the log and the
waiting items already did. A board shows only its own machine's switches.

Deleting an epic switches it off on every machine. A re-parent switches off
only the switches of machines that orchestrate an epic above the new place.

Rejected:

- **The shared switch plus a per-machine off-list**, like the epic
  hide-list. It keeps the settings shared, which the operator's rule puts on
  the machine, and makes "on" a union of two places to read.
- **A shared settings row beside a per-machine on/off row.** Same objection:
  the start rule and limit are machine detail.

## Consequences

The old `epic_orchestrations` table keys on `epic_id`, and SpacetimeDB
cannot change a table's primary key in place. A new table takes the
per-machine rows, and a one-time migration on the first connection after the
upgrade moves each switch to every machine that had an orchestrator of the
epic (every machine when none had), and each note to the same machines
(`orchestrators.allium: SwitchesMoveToTheirMachines`). The old table stays,
empty.

Hostless tasks (a review of another author's PR) are still each covering
machine's; locking such a task to the machine that handles it is follow-up
work.
