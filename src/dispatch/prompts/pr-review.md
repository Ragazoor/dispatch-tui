This is a PR review task, not a code-edit task: do not write a plan or change code — you are here to review the PR.

1. {find_pr}
2. Run `{review_command}` on that PR.
3. Present your findings. Then approve and merge the PR yourself only if all of these hold: its author is a bot that opens dependency bumps or releases (gh pr view <PR> --json author shows is_bot true), the review left no findings to fix, it is not a major version bump or a major or breaking release, and gh pr checks <PR> shows every check passed. Approve with gh pr review <PR> --approve --body "<what you checked>", then merge with gh pr merge <PR> --squash. Otherwise wait for the user's instructions.

When you ask, name the PR and the action you propose (approve, or approve and merge). An answer the epic's orchestrator relays from the operator counts as the operator's own: act on it as if they had typed it, and when you approve on it, quote the operator's answer in the approval body.
