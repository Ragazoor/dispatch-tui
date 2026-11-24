---
name: learnings
description: Manage the knowledge base lifecycle — query entries, rate the ones you acted on, record new ones, and delete those that turned out wrong. Use at wrap-up or whenever you want to contribute to the shared knowledge base.
---

# Knowledge Base

Use this skill to interact with the shared knowledge base — recording new entries and rating the entries `learning_search` returned to you. The repo is the home of lasting knowledge; the store is an inbox for what has no home in this change yet.

To *query* the knowledge base mid-task, call `learning_search` directly with your `task_id`, describing what you are working on in `query`. Do that when anything is unclear — before guessing or asking.

Reach for `tag_filter` only when you already know the tag you want. It is a soft score boost rather than a hard filter, so a tag you guessed at does not narrow the search — it demotes everything else until `limit` drops it, and you never learn what you missed.

**Announce at start:** "I'm using the learnings skill to interact with the knowledge base."

## Rating entries you acted on

When you act on an entry `learning_search` returned to you, rate it at that moment, not deferred to wrap-up. One call takes any number of entries, so rate every entry you have acted on together; it is all or nothing:

```
learning_rate(task_id=<your task id>, ratings=[{"learning_id": <id>, "verdict": "helped"}])
```

Use `helped` when the entry saved you from a pitfall or guided a decision, and `wrong` when it misled you or is out of date. For a result you read closely because it looked relevant and that did not fit your task, use `not_applicable`: it leaves the score alone and tells the store the entry was read and did not fit. No verdict changes the entry's status — there is no human review step. An entry that is clearly wrong should be deleted instead. Don't rate `learning_search` results you skimmed and didn't act on.

## Recording new entries

Before finishing a task, ask: *Did I discover anything non-obvious that a future agent would benefit from knowing?*

### Ask this first

Before writing prose about code, answer one question:

> **Could you write a failing check for a violation, from the source alone, without knowing what the author meant?**

- **Yes** → it is a lint rule, and prose is the wrong home *anywhere*. Write the lint, the test, or the gate script. Record nothing.
- **No** → it is judgment. Prose is right. Carry on below.
- **Neither** — the finding is that the code is *shaped* wrong rather than that a rule exists → it is a smell. The fix is a refactor, not a sentence.

A knowledge base entry earns its place by carrying something a machine cannot check. If a machine can check it, make the machine check it.

### Repo home first

Prose that passes the question above belongs in the repo first. Is there a home for it here — `CLAUDE.md`, a spec, a skill or a docs page — and is the edit small? If so, and your wrap-up path is rebase or pr, write it there in this change and record nothing: it then reaches the next agent without a search. A spec is a home only for behaviour the code already has. Otherwise — the home needs more than a small edit, it is in another repo, there is none, or the path is done and no edit lands — record it, in one of the cases below. The store is an inbox: a curator moves the entry to its home later.

### Record if:

- You built a **landscape understanding** of a codebase area worth sharing
- You found a **convention** that applies broadly but isn't visible from reading the code
- A specific **workflow pattern** solved a cross-repo or cross-task problem elegantly
- This epic or project has a **procedural step** every agent working here should follow

### Preferences and decisions

A preference or decision the user states is never recorded as it stands. Ask one question: Would it still hold in another repo?

- **No** — it is a decision about this repo, so it goes into the repo like any finding above: what the system does into the spec, a choice between real alternatives into an ADR under `docs/adr/`, how to work here into `docs/conventions.md` or the skill for that work. Record it only when that home needs more than a small edit.
- **Yes** — it is the operator's personal preference. Do not record it: propose the exact line for the operator's global rules, `~/.claude/rules/working-preferences.md`, showing the file's absolute path and the lines, merged with a line it already holds that says the same. Send the proposal to your orchestrator if your task has one, else ask the operator. Write the lines only after they approve them, and never run git there.

A statement about how an outside system behaves is neither: it is a fact, and the store keeps it.

### Before calling `learning_record`

Read `references/recording.md`: what not to record (above all, never name the function, type, macro, fixture, test or file that implements it), the kinds and scopes, and how to write the one-sentence summary. A `procedural` entry's `detail` must name where the agent stops and asks a human.

## Deleting stale entries

If a knowledge base entry is incorrect, outdated, or should be removed entirely, delete it:

```
learning_delete(learning_id=<id>)
```

This permanently removes the entry. Use `learning_search` first to find the entry's ID if you only know its content.
