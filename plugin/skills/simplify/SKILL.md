---
name: simplify
description: Use when asked to simplify a change or when Codex wrap-up calls for a review. Check reuse, clarity and efficiency and fix concrete issues in the diff.
---

# Simplify

In Claude Code, run the built-in `/simplify` with the requested scope and return its result. Skip the Codex steps.

## Codex

Review the change yourself in one pass. A direct request can cover a change of any size.

1. **Find the diff.** Honour any paths or range the caller gave you. Otherwise use the task's base branch from wrap-up or `task_search`. Run `git diff --merge-base <base>` to see the branch's committed changes together with staged and unstaged edits. Check `git status --short` for untracked files that belong to the change. If there is no task or known base, review local edits with `git diff HEAD` and say which scope you used.
2. **Read each changed path in context.** For reuse, look for a helper that already implements the same rule. For clarity, trace the normal and error paths and remove redundant branches or state. For efficiency, look for repeated reads, allocations or work inside loops. Prefer the clearer code when a saving is speculative.
3. **Fix issues you can demonstrate.** Preserve behaviour and leave unrelated edits alone. Re-read the diff and run focused checks for any fixes. Do not commit or start wrap-up.
4. **Report briefly.** Say what changed and which checks ran, or say there was nothing to fix. If wrap-up called you, continue straight to Step 4 of wrap-up without waiting.
