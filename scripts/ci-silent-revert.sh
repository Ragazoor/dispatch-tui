#!/usr/bin/env bash
# ci-silent-revert.sh — CI's run of check-silent-revert.sh: picks the base for
# the event GitHub sent, prints it, and runs the check from there to HEAD.
#
# Reads GitHub's GITHUB_EVENT_NAME, GITHUB_REF and GITHUB_BASE_REF, and BEFORE
# (github.event.before, the ref's tip before the push), which the workflow
# passes because GitHub exports no variable for it.
#
#   push to main   BEFORE..HEAD. GitHub sends all zeros for a new branch, and a
#                  force push can leave BEFORE out of the clone; then the last
#                  ${FALLBACK} first-parent commits, saying so.
#   anything else  origin/<GITHUB_BASE_REF or main>..HEAD
#
# Self-test: scripts/test-ci-silent-revert.sh
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
FALLBACK=20

if [ "${GITHUB_EVENT_NAME:-}" = push ] && [ "${GITHUB_REF:-}" = refs/heads/main ]; then
    before="${BEFORE:-}"
    reason=""
    if [ -z "$before" ]; then
        reason="the push names no previous commit"
    elif [ -z "${before//0/}" ]; then
        reason="the push's previous commit is all zeros (a new branch)"
    elif ! git rev-parse -q --verify "$before^{commit}" >/dev/null; then
        reason="the push's previous commit ${before:0:8} is not in this clone (a force push?)"
    fi
    if [ -n "$reason" ]; then
        base="$(git rev-list --first-parent --max-count=$((FALLBACK + 1)) HEAD | tail -n 1)"
        echo "ci-silent-revert: $reason; falling back to the last $FALLBACK commits on main (base ${base:0:8})"
    else
        base="$before"
        echo "ci-silent-revert: push to main, checking from ${base:0:8}, the commit before the push"
    fi
else
    base="origin/${GITHUB_BASE_REF:-main}"
    echo "ci-silent-revert: checking from $base"
fi

exec "$here/check-silent-revert.sh" "$base" HEAD
