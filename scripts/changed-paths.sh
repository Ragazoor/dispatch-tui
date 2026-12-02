#!/bin/sh
# changed-paths.sh — what the branch changed against the base, the one diff
# rule the verify command's choices share (verify-level.sh,
# spacetime-module-changed.sh; mcp-task-tools.allium: AgentsRunTheVerifyCommand):
# the working tree against the merge-base with the base, a rename as its two
# paths, plus untracked files. Commits that landed on the base since the branch
# forked do not count. Prints one path per line; exits 3 when HEAD and the
# base have no merge-base.
#
# Usage:  ./scripts/changed-paths.sh <base> [pathspec...]
# Self-test: scripts/test-verify-level.sh
set -eu

base="$1"
shift

mb="$(git merge-base HEAD "$base" 2>/dev/null)" || exit 3

git diff --name-only --no-renames "$mb" -- "$@"
git ls-files --others --exclude-standard -- "$@"
