---
name: fix
description: >-
  File an issue as a fix task and dispatch it to a new agent in the repo that
  owns it. Use when the user says "/fix", "dispatch a fix for this", "someone
  should fix this", or you hit a bug you should not fix in this session.
---

# Fix

**Announce at start:** "I'm using the fix skill to dispatch a task for this."

Turn the issue in the conversation into a task on the board and start an agent
on it. Do not edit any code yourself: the new agent works in its own worktree.
A task that maps or coordinates work across repos files one task per repo or
team this way, and those tasks do the fixing, committing and pushing, each
with its own worktree, review and CI.

## Step 1: Write the task

The new agent has none of this conversation. From the context, write:

- `title`: one line naming the defect, not the fix.
- `description`: what is wrong, how to see it (command, error text, file and
  symbol, repo and branch you saw it on), what you already ruled out, and the
  fix if you know it. Leave out secrets and tokens: the description is stored
  in the shared board. If the user gave extra words after `/fix`, treat them as
  the issue.

If the context does not say what is wrong, ask the user one question.

## Step 2: Find the repo

Work out which repo owns the defect, which may not be the one you are in. If
two repos are plausible, ask the user. Then run the following in one shell command
(`cd <path>; git ...`, never `git -C`):

```bash
cd <repo>; git rev-parse --path-format=absolute --git-common-dir
```

Strip the trailing `/.git`. That main repo root is `repo_path`, never a
worktree path. If the command fails, or the output does not end in `/.git`,
ask the user for the path instead of guessing. Do not edit the repo or switch
its branch; the task is how work reaches it.

When that repo is not the one you are in, finish the description from the repo
itself. Run `git fetch` there and read its files from the remote default
branch (`git show origin/HEAD:<path>`): a local checkout can be weeks behind
and hold stale untracked files. Spell out the practices the new agent follows
there: contribution docs, hooks, CI commands, changelog and commit style, and
a merged PR to copy.

## Step 3: Check for a duplicate

Call `task_search` with `query` set to the key words of the defect and
`repo_paths` set to `[repo_path]`, so the search covers every epic of the
owning repo. If an open task already covers it, tell the user its id and stop.

## Step 4: Confirm

Unless the destination is specified, use `epic_search` across the board by
owning repo or topic. Read candidate descriptions with `epic_search(epic_id)`.
Choose the epic whose goal fits the fix, even outside your own epic. If there
is no clear match, ask the covering orchestrator or else the operator and
wait for a decision before filing.

Nothing is created until the user confirms. This is also the guard against
fix tasks spawning more fix tasks on their own. Show the title, the repo and the epic.
Ask the operator and wait for confirmation. Offer: dispatch, edit the title or
description, or cancel. Apply an edit, then ask again: the user confirms
the version that gets created.

## Step 5: Create and dispatch

Call the `dispatch` MCP tool `task_create` with `tag`: `"fix"`, the board
label that says a person asked for this fix. Pass the confirmed `epic_id`.
Use `null` only for an explicitly standalone fix.
Do not pass `ready` to `task_create`: a ready mark wakes the epic's
orchestrator, which could start the task before your own dispatch does, and
yours would then fail.

If `task_create` errors, for example on a closed epic, report the error and
stop. Otherwise call `task_dispatch` with the returned id. If that errors,
leave the task in backlog and unmarked: an orchestrator would retry the same
start and hit the same error. Report the task id and the error.

## Step 6: Report

Say the task id, the repo and that it is dispatched. Say the new agent starts
at a design step and waits for the user in its tmux window. Then carry on with
your own work.
