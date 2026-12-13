# 0007. One database, one user, one machine

## Status

Accepted by the operator, 2026-12-13 (drafted in task 99998, akosua; landed
in task 99999). Supersedes 0005. Amends 0006 and the workspace removal's R3
(`docs/plans/2026-11-23-remove-workspaces.md`).

## Context

Dispatch models a store shared by several machines and, through Host.owner,
by several people. Every reducer that takes a host checks that the caller
owns it (store-split D11). Orchestration is per machine (O20, ADR 0005).
Settings and repo paths are kept per machine. The board filters out rows of
other machines, and startup asks for a machine name. The operator runs one
board on one machine. A second machine connected once, held no work, and
left 42 copied notes, a dead feed claim and unseen marks for two identities
nobody uses.

## Decision

Dispatch assumes one database, one user and one machine. Nothing in the
store or on the board compares machines or people. The request rows stay:
they are how the store drives the board's host work, not a machine model.
Columns that SpacetimeDB cannot drop stay as constants that are written and
never compared. New rows write "" in a host column. The board orchestrator
is exactly one, and every epic has at most one switch and one orchestrator.

## Rejected

- Keep the model and only hide other machines' rows. Every rule still carries
  a host argument and a check that never refuses, and each new feature must
  decide what is per machine (the per-machine follow-ups #99994–#99997 were
  closed for that reason).
- Keep stamping each install's host id. A new data directory would orphan
  every setting, and the argument stays on about twenty reducers for a
  column nobody reads.

## Consequences

- A one-time migration removes the second machine's leftovers.
- The host columns, the hosts and epic_orchestrations tables and the
  identity keys stay as dead or constant schema, like the workspace columns.
- Running dispatch from two machines against one store is unsupported. Two
  boards would serve the same request rows.
- Epic 69750 removes the model step by step
  (`docs/plans/2026-12-13-remove-multi-machine-plan.md`, "Build order"). Until
  a step lands, the specs it names still describe the code as it is.
