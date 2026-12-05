#!/usr/bin/env bash
# Self-test for ci-silent-revert.sh: which base each CI event gets, on a
# fixture repository, then the push-to-main replay of 558d96f2 (needs the full
# history; CI's Gate scripts job fetches it).
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
ci="$here/ci-silent-revert.sh"
repo="$(cd "$here/.." && git rev-parse --show-toplevel)"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
fail() { echo "FAIL: $1" >&2; exit 1; }
# run <dir> <expected exit> <expected output fragment> <what> [VAR=value...]
run() {
    local dir="$1" want="$2" says="$3" what="$4" got=0
    shift 4
    (cd "$dir" && env -u GITHUB_EVENT_NAME -u GITHUB_REF -u GITHUB_BASE_REF -u BEFORE \
        "$@" "$ci" >"$tmp/out" 2>&1) || got=$?
    [ "$got" -eq "$want" ] || fail "$what: exit $got, want $want: $(cat "$tmp/out")"
    grep -qF "$says" "$tmp/out" || fail "$what: output lacks '$says': $(cat "$tmp/out")"
}

f="$tmp/f"
git init -q -b main "$f"
cd "$f"
git config user.email t@example.com
git config user.name t
git config commit.gpgsign false
commit() { printf '%s\n' "$1" >a.txt; git add a.txt; git commit -q -m "$2"; git rev-parse HEAD; }
commit one "feat: one" >/dev/null
commit two "feat: two" >/dev/null
before="$(git rev-parse HEAD)"
git update-ref refs/remotes/origin/main HEAD
git update-ref refs/remotes/origin/release HEAD
commit one "fix: something else" >/dev/null
cd "$tmp"

main=(GITHUB_EVENT_NAME=push GITHUB_REF=refs/heads/main)
run "$f" 1 "commit before the push" "a push to main whose new commit reverts" "${main[@]}" BEFORE="$before"
run "$f" 0 "checking from $(git -C "$f" rev-parse --short=8 HEAD)" "a push to main with nothing new" \
    "${main[@]}" BEFORE="$(git -C "$f" rev-parse HEAD)"
run "$f" 1 "all zeros" "a push to main from a new branch" "${main[@]}" \
    BEFORE=0000000000000000000000000000000000000000
run "$f" 1 "names no previous commit" "a push to main with no before" "${main[@]}"
run "$f" 1 "not in this clone" "a push to main whose before is gone" "${main[@]}" \
    BEFORE=1234567890123456789012345678901234567890
run "$f" 1 "falling back to the last 20 commits" "the fallback says its range" "${main[@]}"
run "$f" 1 "checking from origin/main" "a branch push" GITHUB_EVENT_NAME=push \
    GITHUB_REF=refs/heads/topic BEFORE="$before"
run "$f" 1 "checking from origin/release" "a pull request ignores its before" \
    GITHUB_EVENT_NAME=pull_request GITHUB_REF=refs/pull/1/merge GITHUB_BASE_REF=release \
    BEFORE="$(git -C "$f" rev-parse HEAD)"

c="$tmp/clone"
git clone -q --shared --no-checkout "$repo" "$c"
git -C "$c" rev-parse -q --verify 558d96f2^{commit} >/dev/null ||
    fail "558d96f2 is not in this clone's history (a shallow checkout?)"
git -C "$c" checkout -q --detach 558d96f2
run "$c" 1 "does not name f0e8703" "558d96f2 pushed straight to main" "${main[@]}" \
    BEFORE="$(git -C "$c" rev-parse 254b59c6)"
echo "test-ci-silent-revert: ok"
