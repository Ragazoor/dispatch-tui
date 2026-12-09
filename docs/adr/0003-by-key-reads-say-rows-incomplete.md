# 0003. A by-key store read says when the rows are incomplete

## Status

Accepted, 2026-12-09 (task 99916, decision D16 of the 2026-12-09 codebase
review).

## Context

A board's rows are complete only while its subscription is applied
(`sync.allium: board_rows_complete()`). Between a dropped connection and the
next applied subscription a read finds fewer rows than the store holds, or
none. Until now the store's by-key reads (`TaskRead::get_task`,
`EpicRead::get_epic`, `OrchestratorStore::orchestrator_named`,
`SettingsStore::get_setting_string`, `LearningStore::get_learning`) answered
such a miss with `None`: the same answer as a row that does not exist.

The service layer already told the two apart for its own reads
(`src/service/mod.rs::read_task` runs the read under
`src/store/board_reads.rs::read_whole` and answers
`ServiceError::RowsIncomplete`), and several fixes added the same check at
one call site each. The review found six more sites that still took the
miss as absence: a PR left open after a close, an agent launched without its
epic's context, an orchestrator told it does not exist, an orchestrator turn
dropped, a feed runner that stopped polling. Fixing them one at a time
leaves the next caller free to make the same mistake.

## Decision

The store's by-key reads answer a miss on incomplete rows with
`RowsIncomplete` (`src/sync/rows.rs::RowsIncomplete`, re-exported as
`crate::store::RowsIncomplete`). The miss and the completeness check are
read under the same lock (`SharedRows::find_task` and its siblings), so the
answer is exact for that read. A row the read finds is returned as it is.

- `get_task` and `get_epic` were infallible. They now return
  `Result<Option<T>, RowsIncomplete>`, so every caller has to say what it
  does with the miss. `?` turns it into `ServiceError::RowsIncomplete` or
  into an `anyhow::Error`.
- `orchestrator_named`, `get_setting_string` and `get_learning` already
  returned `anyhow::Result<Option<T>>`. They carry `RowsIncomplete` inside
  the error, and `From<anyhow::Error> for ServiceError` downcasts it to
  `ServiceError::RowsIncomplete`. Their callers were audited by hand, because
  a caller that drops the error still compiles.
- Lists keep returning `Vec`. A list has no "miss": a caller that judges a
  row absent from a list, or acts on an empty one, reads it under
  `read_whole` and judges absence only when the read was complete. The
  board's own draw reads lists as they are, on purpose: it shows the rows a
  noticed drop leaves in place.

## Consequences

- A test fixture that builds a `Store` over its own `SharedRows` and never
  marks them seeded now sees `RowsIncomplete` for every miss. A host path that
  waits for the rows (`dispatch.allium: AClaimedRowsTaskWaitsForTheStore`)
  waits forever under a fixed test clock, so such fixtures mark their rows
  seeded and unseed them where the test stages a reconnect
  (`docs/testing.md`).
- A new by-key read must answer the same way, through `SharedRows::keyed`.
- Callers that only word a message (a status line, a nudge) may drop the
  miss, under an `#[expect(clippy::disallowed_methods, reason = ..)]` that
  says why.
