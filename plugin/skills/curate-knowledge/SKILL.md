---
name: curate-knowledge
description: >-
  Sort knowledge-base entries out of the store: file a task to move each one
  to its home in a repo, keep an outside-system fact, propose an operator
  preference, or delete it. Use when an epic's orchestrator curates its done
  epic, when the weekly knowledge gardener task runs, or when a task asks you
  to drain the store in batches.
---

# Curate knowledge

**Announce at start:** "I'm using the curate-knowledge skill to sort the knowledge base."

The store is an inbox. A finding lives in the repo it is about when that repo
has a place for it. The store keeps only what has no home at all: how an
outside system or tool behaves, and what only a repo the operator does not
own could hold. You sort entries; you write no home. **Edit no
file and commit nothing.** Every change to a repo goes into a task you file;
your own work is store calls.

## Step 1: Your inputs

Your prompt or task description gives them:

- **caller**: your task id, or your orchestrator name.
- **epic**: an orchestrator passes its own epic. The gardener passes none.
- **batch**: how many entries to sort this run. The gardener sorts 20; another
  caller may set its own, up to 50.
- **fold-in epic**: where your fold-in and preferences tasks go. An
  orchestrator files under its epic's parent, or under no epic when its epic
  is a root, never under the done epic itself: a new task reopens it. The
  gardener files under no epic. Another caller names its own.
- **ready**: whether your fold-in tasks are marked ready. The orchestrator and
  the gardener never mark them. Another caller whose own task asked for the
  moves may say to.

## Step 2: Read the batch

```
learning_search(task_id=<caller>, list=true, epic_id=<epic, if any>, limit=<batch>)
```

Each row shows the id, kind, scope, summary, created date, upvotes, whether it
is sorted, and the source task with its repo and its epic's status. "Source:
none" means no task recorded it: judge an epic-scoped entry by its scope_ref.
Without an epic, the list holds no entry an open epic with an orchestrator
still holds: that epic's orchestrator sorts it when the epic is done. The
last line counts them; leave them alone. An open epic without an
orchestrator holds nothing, so its entries are yours to sort.

Read an entry in full with `context_read(uri="dispatch://learnings/<id>")`
when the summary is not enough. Look in its repo before you call it moved
or missing there: read the doc, spec or skill you would name as its home.

## Epic notes (orchestrator only)

At the end of an epic, its notes are inputs too. Sort each note worth keeping
by the same questions. A note has no id and no mark: a `file_task` note goes
into the fold-in task with its text instead of an id, a `propose` note into the
preferences task the same way, and a `keep` note becomes a new entry with
`learning_record` at repo or user scope, never epic scope. A note true only
for this epic is simply not carried on.

## Step 3: Sort each entry

**A repo the operator does not own holds no home for a fold-in.** Their
change there lands through someone else's review: a shared team repo or an
upstream project. A fold-in in a repo the operator owns that ended on the
done path does not count: its entries still have their home.

Ask these questions in order. The first yes decides.

1. **Does a check or test make it needless?** In a repo the operator owns,
   if a failing check for a violation could be written from the source
   alone, the home is that check. Sort it `file_task` to its repo, naming
   the check to write. In a repo they do not own, that check is no home. If the check
   already exists, sort it `delete`.
2. **Does its repo have a home for it?** A doc, spec, skill, `CLAUDE.md` or
   a check. Sort it `file_task` and name the repo and the file. This holds
   for every repo the operator owns, the dispatch repo and your own included.
   If the home already says it, sort it `delete`.
3. **Is it true only for a finished epic or project, stale, or wrong?** Sort
   it `delete`. A stale or wrong entry is deleted even when it names a home.
4. **Is it an operator's preference or decision?** Ask one question: would it
   still hold in another repo? No: it is a decision about a repo; sort it
   `file_task` to that repo's home, or `keep` when the operator does not own
   that repo. Yes: it is the operator's personal preference; sort it
   `propose`. A preference or decision is never kept otherwise.
5. **Else, is it about an outside system, or about a repo the operator does
   not own?** Sort it `keep`. A kept entry sits at repo scope (the repo it
   concerns) or user scope (every repo). Kept and marked sorted, an entry of
   a repo the operator does not own does not come back as the same fold-in
   every run.

If none fits, it is no lasting knowledge: sort it `delete`.

## Step 4: File the tasks

**One fold-in task per repo** that has a `file_task` entry, with
`task_create`:

- `repo_path`: the main repo root of the home's repo, which may not be the
  repo of the task that recorded the entry.
- `epic_id`: the fold-in epic, or none.
- title: "Fold knowledge entries into <repo name>".
- description: for each entry, its id, its summary and the home you name. Tell
  the agent to move each entry into its home in its own change, which passes
  the repo's gates, and to delete each entry with `learning_delete` at its
  wrap-up on the rebase or pr path. On the done path nothing lands, so the
  entries stay.
- Pass `ready` only when your inputs say to. Otherwise nobody asked for this
  task yet, so the operator decides whether it is wanted.

**One preferences task** when any entry is sorted `propose`, in the dispatch
repo, filed where a fold-in task goes, not ready. Title: "Propose operator
preferences from the knowledge base". Its description lists each entry's id
and summary and the exact line proposed for it, and names
`~/.claude/rules/working-preferences.md` as the one path outside the repo the
task may write. Tell its agent to show the operator the lines, write only the
ones the operator approves, and delete every listed entry at its wrap-up on
any path, approved or declined.

## Step 5: Store calls

1. **Delete** each `delete` entry with `learning_delete(learning_id=<id>)`.
2. **Keep**: a `keep` entry at repo or user scope stays as it is. An
   epic-scoped one has no edit: record it again with `learning_record` at repo
   or user scope, then delete the old one. Copy its kind, summary, detail and
   tags, and pass `scope_ref` (the repo's path) for repo scope: without it a
   task records at its own repo, and an orchestrator is refused.
3. **Mark sorted**: one `learning_sort(learning_ids=[...])` with every entry
   that stays in the store for now: the ones you kept (the new id of one you
   recorded again), and the ones a fold-in or preferences task carries. Never
   a deleted id: the call is all or nothing and refuses an unknown id.

The mark is how the next run skips what you sorted. An entry you could not
sort stays unmarked, and the next run sees it again.

## Step 6: Report

Name the entries you moved and the fold-in tasks that carry them, the
preferences task, the entries you kept and the ones you deleted. An
orchestrator puts this in its closing summary; a task puts it in its outcome.
If the list's last line says more unsorted entries remain, say how many.
