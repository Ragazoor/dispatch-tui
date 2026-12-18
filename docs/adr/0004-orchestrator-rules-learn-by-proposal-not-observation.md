# 0004: Orchestrator rules change by proposal, not by repeated observation

## Status

Accepted, 2026-12-11 (hagen #99972, with the board-orchestrator design in yoko #99967).

## Context

Epic orchestrators answer agents' questions for the operator. The operator
corrects them ("rule N covers this", "that should have come to me"), but each
orchestrator kept the lesson only in its own epic. `docs/specs/orchestrator-rules.allium`
gives every orchestrator one personal rules folder outside the repo. It needed a
way to turn a correction into a rule.

## Decision

An orchestrator proposes a rule change as soon as the operator corrects it.
The waiting item shows the exact lines, the text they replace, and the file's
path. The orchestrator writes it with `orchestrator-rule_write` only on
the operator's yes. Before each
answer or pass-on the orchestrator reads the rules again and names the rule that
decided, so a needless question shows at once and is corrected in a word.

Amended 2026-12-18. Standing instructions for a single epic go through the
same approval process with `file` set to `this_epic`. Only that epic's
orchestrator loads `epics/<full epic UUID>.md`. Neither parent nor child
inherits it, since they may work to different instructions even in the same
repository. Epic notes remain the place for current facts and to-dos.

Rejected:

- **Observe, then propose after a repeat** (the operator-voice model). A voice rule
  is guessed from an edit, so a repeat guards against noise. Here the operator
  states the correction outright and approves the wording, so the count only
  delays, and the first lesson is lost: the gap this work closes.
- **A draft or probation stage for new rules.** The operator rejected it for the
  board orchestrator as costing too much of their time.

## Consequences

- No observations file and no repeat count. The operator answers more proposals,
  one per correction.
- An orchestrator writes one place outside its own memory: the rules folder,
  through one MCP tool. It still edits no file with a file tool.
- The yes is checked in code. `orchestrator-rule_propose` raises the item with
  a "Write it" option the board renders from the change; `orchestrator-rule_write`
  is refused unless the operator picked that option and it equals the change
  being written. The write resolves the item, so one answer allows one write.
  A prompt rule alone would let an agent talk the orchestrator into a rule that
  reaches every epic. So epic orchestrators and task agents may not answer
  waiting items, and a proposal is answered on the board, not in a dialog. The
  check is as strong as caller identity, a header the session sends.
- The board orchestrator, when built, shares the folder, the citing and the
  corrections; its spec cites `orchestrator-rules.allium`.
