#!/bin/sh
# spacetime-module-changed.sh — whether the branch can change the result of
# scripts/check-spacetime-module.sh: prints one of
#   changed    a path the module check reads changed against the base, or
#              there is no merge-base with it: run the check;
#   unchanged  none did: the branch gets main's result, so the verify
#              command may skip it.
#
# The change is measured as scripts/verify-level.sh measures it: the working
# tree against the merge-base with the base, renames as two paths, plus
# untracked files (mcp-task-tools.allium: AgentsRunTheVerifyCommand).
#
# Only the verify command asks (gates.sh --module-base). The pre-push hook and
# CI run the module check on every push.
#
# Usage:  ./scripts/spacetime-module-changed.sh [base]   (base defaults to main)
# Self-test: scripts/test-verify-level.sh
set -eu

base="${1:-main}"

if ! mb="$(git merge-base HEAD "$base" 2>/dev/null)"; then
    echo changed
    exit 0
fi

# What the check builds and tests (both crates, with their lock files), the
# toolchain that builds them, cargo configuration a crate build reads from a
# parent directory, and the check itself. Git prints a name holding a quote,
# tab or newline in double quotes; such a name counts as an input.
is_input() {
    case "$1" in
        spacetime/module/* | spacetime/module-tests/* | rust-toolchain.toml | .cargo/* | scripts/check-spacetime-module.sh | \"*) return 0 ;;
        *) return 1 ;;
    esac
}

changed="$(
    git diff --name-only --no-renames "$mb"
    git ls-files --others --exclude-standard
)"

hit="$(echo "$changed" | while IFS= read -r path; do
    if is_input "$path"; then
        echo yes
        break
    fi
done)"

if [ -n "$hit" ]; then
    echo changed
else
    echo unchanged
fi
