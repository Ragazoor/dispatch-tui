# Decisions view: answer orchestrator waiting items in the side pane

Task: nima (#99953), epic Orchestrator fixes (#69747). Status: plan; all questions settled with the operator through leena (2026-12-11).

## Decisions so far

- Q1: the orchestrator acts on an answer: it relays it, records it and resolves the item.
- Q2: the board-raised "orchestrator keeps dying" item gets no special buttons: it shows like any other item (no options, a typed answer) and is handled as today.
- Q3/Q4: no dismiss in the pane. Every item needs an answer. An item without options shows its text and takes a typed answer. The board's I key and waiting-item_resolve stay as they are.
- Q5: a board-wide inbox is a later task.

- Q6: an answer is final once sent.
- Q7: an answered item no longer waits for the operator (card count, review column, "!" mark, header, I key, Decisions opening), but it is still unresolved and keeps the session wanted (`needs_session` reads unresolved, so it needs no change).
- Q8: 2-4 options, exactly one recommended, plus free text always.
- Q9: the pane opens on Decisions when an item waits for the operator; s cycles Agents, Epic, Decisions; no jump on its own.
- Routine: options live on the item row; the answer is an option number and/or text with its time.

## Data

WaitingItem gains, appended with defaults (migration is append-only):
- `options: Vec<WaitingItemOption>` (label, leads_to, recommended), default empty: an old item has none.
- `answered_at: String` default "", `answer_option: i64` default 0 (1-based, 0 = none), `answer_text: String` default "".
- `recommendation` stays; a new item writes the recommended option's label and leads_to there, so old readers and the passed_on log text still read.

waits_for_operator = unresolved and not answered. Readers of "unresolved": needs_session, the finish/delete/switch-off resolves, the one-item-per-task guards. Readers of "waits for the operator": the orchestrator card, its column, the epic pane's "!" mark, the epic header, the I key.

## Steps (each: spec, failing test, code)

1. Store: columns, `raise_waiting_item` takes options (2-4, one recommended), new `answer_waiting_item(id, option, text)` reducer with refusals (resolved, already answered, option out of range, empty answer). memory_caller twin + conformance. RULES_VERSION bump. module.wasm, bindings.
2. MCP: waiting-item_create takes options; new waiting-item_answer (any caller); epic_search and the start prompt show an answered item's answer.
3. Orchestrator: wake on an answer (OrchestratorWakeEvents); prompt and GivesTheOperatorTheContextToDecide say to relay, record with orchestrator-answer_record (task items) and resolve.
4. Pane: EpicPaneView carries the epic's unresolved items; a board route to answer; Decisions view, its keys and text entry (keys are text while typing); keybindings context agent_tree.decisions.
