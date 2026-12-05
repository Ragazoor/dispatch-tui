#!/usr/bin/env bash
# check-silent-revert.sh — fail when a commit on the branch puts a file back to
# one of its recent versions without naming the commits that undoes.
#
# For each non-merge commit C in <base>..<head> and each file F that C modifies:
# take F's last ${DEPTH} versions before C (git log -n DEPTH C^ -- F). C
# fails when its blob of F equals one of those versions' blobs but not C^'s,
# unless C's message names the commit right after that version in F's history
# (its first seven hex digits, any case). A deliberate revert names it.
#
# Why: a commit built by hand on a moved main (558d96f2, after a wrap-up rebase
# conflict) restored old code and the old tests together, so every other gate
# stayed green.
#
# Known limits: a stale commit that also edits the file it reverts is not
# caught, since its blob matches no older version. Merge commits are skipped.
# A file C adds or deletes is not looked at. A commit that lands on main
# without a push (a wrap-up rebase) is checked only by the verify run before it.
#
# Usage:  ./scripts/check-silent-revert.sh [base] [head]   (main, HEAD)
# Self-test: scripts/test-check-silent-revert.sh
set -euo pipefail

base="${1:-main}"
head="${2:-HEAD}"
DEPTH=10

for ref in "$base" "$head"; do
    if ! git rev-parse -q --verify "$ref^{commit}" >/dev/null; then
        echo "check-silent-revert: cannot resolve $ref to a commit" >&2
        exit 2
    fi
done

g() { git -c core.quotePath=false --literal-pathspecs "$@"; }

commits="$(g rev-list --no-merges --reverse "$base..$head")"
failed=0
for c in $commits; do
    msg="$(g log -1 --format=%B "$c")"
    files="$(g diff-tree --no-commit-id -r --diff-filter=M --name-only "$c")"
    [ -n "$files" ] || continue
    while IFS= read -r f; do
        cur="$(g rev-parse "$c:$f")"
        [ "$cur" != "$(g rev-parse "$c^:$f")" ] || continue
        versions="$(g log -n "$DEPTH" --format=%H "$c^" -- "$f")"
        newer=""
        for v in $versions; do
            old="$(g ls-tree "$v" -- "$f")"
            old="${old#* blob }"
            old="${old%%$'\t'*}"
            if [ -n "$newer" ] && [ "$old" = "$cur" ]; then
                short="${newer:0:7}"
                if ! grep -qiF "$short" <<<"$msg"; then
                    echo "${c:0:8} puts $f back to its version before ${newer:0:8}," \
                        "and its message does not name $short"
                    failed=1
                fi
                break
            fi
            newer="$v"
        done
    done <<<"$files"
done

if [ "$failed" -ne 0 ]; then
    echo "check-silent-revert: the commits above undo recent commits without saying so." >&2
    echo "If a revert is meant, name each commit it undoes in the message." \
        "If not, the commit was built on a stale tree: rebuild it on its base." >&2
    exit 1
fi
