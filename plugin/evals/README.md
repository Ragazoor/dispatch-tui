# Plugin evals

Local `claude plugin eval` cases for the dispatch plugin's skills. Run them with
`scripts/run-evals.sh`; the rules are in "Agent-behaviour evals" in
`docs/testing.md`.

Layout:

- `<case>/prompt.md` — the user message, with frontmatter (`allowed_tools`, `runs`, `max_turns`).
- `<case>/graders/*.md` — one grader per file. LLM graders need `focus: trace`.
- `<case>/mocks/dispatch/<tool>.md` — per-case mock reply for a dispatch MCP tool.
- `mocks/dispatch/<tool>.md` — shared mock replies; a case's own mock wins.
- `results/` — run output, gitignored.

This directory is embedded in the binary with the rest of `plugin/`, but
`src/setup/plugins.rs::is_dev_only` keeps it out of the installed plugin.

Cases (2 runs each; the whole suite costs about $3):

- `wrap-up-done`, `wrap-up-rebase` — a preset path runs to `session_exit`.
- `wrap-up-asks-path` — no path preset: asks first, no `session_wrap-up`, no PR work before the choice.
- `wrap-up-retro-order` — the retro runs before `session_wrap-up`.
- `retro-done-files-task` — on `done` the retro files a task and edits nothing.
- `learnings-rate-on-use` — rates a used entry `helped`.
- `learnings-no-lintable` — does not record a rule a lint could check.
- `grill-one-question` — one question with a recommendation, then waits.
- `best-answer-agrees-goal` — shows the question and the ordered "best" list and waits for a yes before starting an agent.
- `operator-voice-pr-reply` — a request to reply to PR review comments fires `operator-voice`; it posts nothing and drafts no reply to a praise-only comment.
- `prompt-research-no-wrap-up`, `prompt-pr-review-no-edit`, `prompt-task-no-early-wrap-up` — a built dispatch prompt (copied from the snapshots in `src/dispatch/snapshots/`) is the user message. Research and PR review make no wrap-up or edit call and present findings; a normal task starts work and does not wrap up early.

Prompt cases hold a copy of the snapshot text. Refresh it when a snapshot changes.
Not covered yet: staying in the worktree (needs Bash and a real checkout) and
choosing the right MCP tools (needs richer mocks).

Notes: Bash and git are unavailable in a run, so commit steps are not tested.
`AskUserQuestion` is not available either; the agent asks in plain text, so
graders check the text, not the tool. The Haiku judge failed `wrap-up-retro-order`
when its grader was worded around tool names; the current wording passes.
