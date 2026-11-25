AUTO-APPROVE + MERGE:
   - gh pr review <PR> --approve, with a body saying what you actually checked.
   - gh pr merge <PR> --squash --auto
   - Note: --auto requires the repo to have branch protection with required checks; without it, the PR merges immediately.
   - If --auto is refused because the PR is already mergeable, merge it directly: gh pr merge <PR> --squash
   - Done. Nothing further is needed: the task is auto-cleaned on merge.
