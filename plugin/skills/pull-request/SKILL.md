---
name: pull-request
description: >-
  A guide to preparing, opening and updating a GitHub pull request so a human
  reviewer can take it in quickly: what belongs in it, its title and body, and
  keeping them true as the branch changes. Use before you open a PR, when
  dispatch's PR gate stops your first PR-creation command, on wrap-up's pr
  path, and when you push more commits to a PR that is already open.
---

# Pull request

A PR is read by a person between other work. Aim for one they can understand, and decide on, in about a minute. Everything below serves that aim, and none of it is a form to fill in: where a point does not fit the change in front of you, use your judgement.

If the repo has its own PR template, or the task or the knowledge base gives PR rules for this repo, those come first. This guide covers what they leave open. A task that asks the body to mention a trade-off, an option not taken or how you tested is not such a rule: that goes in only if the reviewer must act on it.

## What goes in

A PR is one change. Before you write anything, read the commit list and the whole diff against the base branch, so you know what actually shipped and what a user will notice. Read them against the base as the remote has it: run `git fetch origin <base>` and use `origin/<base>...HEAD`. In a dispatch worktree the local base branch moves only when someone pulls in the main checkout, so it can lag by many commits, and a diff against it shows other people's merged work as yours. The commit list should hold only commits you wrote; one you do not recognise means the two refs disagree, so find out which one moved before you write. If something unrelated rode along (a drive-by fix, a formatting sweep, a stray file), take it out or give it its own PR. Generated files, snapshots and lock files can stay; when they are most of the diff, one line saying so lets the reviewer skip them.

## Title

Name the change in the imperative, in at most 72 characters, in the repo's commit style. It should still make sense in `git log --oneline` a year from now, so it names the change, not the task.

## Body

There is no template; the body takes the shape of the change. What makes a body quick to take in:

The opening carries the PR. Say the situation and why it matters in a sentence or two of plain words. The dispatch review feed shows only the first 500 characters of a body, so a reader who stops there should still know what this is and why it exists.

The body is what is fixed and why, in one or two sentences per change. Leave out how it works: the diff shows that. Scale the body to the diff: a small diff gets a few lines, and a body near the size of its diff is too long. Testing notes, options not taken and trade-offs stay out unless the reviewer must act on them, even when the task asks for them.

Show the change where it has a shape. Wherever your prose describes a flow, a mapping, a state change or a comparison, a picture says it faster: an input → output table, a before/after table of an interface or a config, a small Mermaid diagram of a flow or a sequence, or a few lines of example. It says in seconds what a paragraph says slowly, so reach for one first and keep the prose for what it cannot show. It comes after the opening, not in place of it. A bug fix may need nothing beyond its two opening sentences. A small config change needs two or three sentences: the problem, the fix and the one caveat a reviewer must not miss, with no before/after table and no extra notes. Then say, once and plainly, what a reviewer must not miss: a breaking change, something left out on purpose that the reviewer must act on, a deploy order, a change another team has to make. A heading earns its place when a part is for a different reader, such as that other team.

Leave out what the reviewer already has. The diff shows the files and functions, CI shows the tests, and the files say what they contain. A body that walks through the deliverable section by section is a table of contents, and one that ends with a summary of itself makes the reader read everything twice. The exception is a PR whose point is an argument, such as an ADR or an RFC: reviewers approve the reasoning, so it may belong in the body; ask before you cut it.

A check that works: for each line, would the reviewer miss it if it were gone? If not, cut it.

The operator's standing preferences: short prose and tables rather than bullet lists, and a Test plan section only for a dangerous or breaking change (a migration, auth, billing). The exception is a PR with several independent changes, which may give one bold-led bullet per change, each saying what is fixed and why.

Do not mention the dispatch task, by id or as "Implements #N": GitHub links `#N` to an unrelated issue or PR in the target repo. Notes meant for a reviewing agent rather than a human go in an HTML comment at the end of the body, out of the rendered preview; the attribution footer your harness requires stays last.

As an illustration, not a template: a PR adding a token-check endpoint that the operator liked opened with two sentences on why a gateway needed it, gave a request → response table, a before/after table for the config another team had to change, and one line each for the deploy order and how to check it on staging. It had no summary and no file list. A 35-line CI follow-up the operator accepted had a one-line opening, one bold-led bullet per change (what it fixes, then why in a sentence) and a one-line request to its reviewer. Its first draft explained each change's mechanism, a trade-off and how it was tested, ran about as long as the diff, and had to be cut.

## Before you publish

You know why each line of your draft is there, so you keep lines a reviewer would not miss, even with the rules above in front of you. So before you publish a body, with `gh pr create` or with `gh pr edit` and a body, start a fresh `dispatch:pr-body-editor` agent (the Agent tool's subagent type). Give it the range `origin/<base>...HEAD` to read, your draft title and body, the Body section above, and the repo's PR template or PR rules when there are any. Give it none of your own reasons for the lines. It returns a shorter body and each cut line with its reason; then publish the body it returns. You may put a cut line back only when the reviewer must act on it.

On Codex, read `references/pr-body-editor.md` and give its instructions and the inputs above to a fresh subagent with no conversation history. Wait for its edited body before publishing.

Each publish needs its own run, even one that `gh` then refuses: a body you change after later pushes goes through the editor again before `gh pr edit`. Dispatch's PR gate blocks a body published without a run.

## Opening it

For a small fix to an upstream repo, already proven, open the PR directly and explain the problem in its body (the problem, its root cause and the fix); it needs no separate issue first unless that repo's own rules ask for one. When the task needs a branch to run a GitHub Actions workflow_dispatch deploy from, use the task's own branch. If the task's branch already has a merged PR (`gh pr list --head <branch> --state merged`) and that change was later reverted, tell the user: a re-run is a new task with a new PR.

Push the branch with `git push -u origin <branch>`. If the push is rejected, stop and show the user the error; never force-push without their say.

Create the PR with `gh pr create`, as a draft unless you were told otherwise. Pass `--base` with the branch the work merges into (the task's base branch, which is not always the repo default), and `--repo <owner>/<repo>` and `--head <owner>:<branch>` (the owner and repo come from `git remote get-url origin`) so `gh` looks for the branch in that repo and not in your own namespace, and pass the body through a quoted heredoc so its Markdown survives the shell. The command prints the PR's URL. If `gh` says a PR already exists for the branch, that PR is the one: use its URL and edit it rather than open another.
Dispatch's PR gate also stops a task's first `gh pr create` once and points here. If you already wrote the PR with this guide, run the command again.

## Keeping it true

When you push more commits (review fixes, a changed scope), reread the title and body against the new diff. Fix what is no longer true and add anything new a reviewer must not miss, run the editor on the new body, and publish it with `gh pr edit`. The body describes the PR as it is now, not a log of review rounds.

To watch an open PR for review comments and answer each one in its thread, use /dispatch:pr-monitoring.
