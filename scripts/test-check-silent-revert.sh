#!/usr/bin/env bash
# Self-test for check-silent-revert.sh: a fixture repository, then a replay of
# real history (needs the full history; CI's Gate scripts job fetches it).
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
check="$here/check-silent-revert.sh"
repo="$(cd "$here/.." && git rev-parse --show-toplevel)"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
fail() { echo "FAIL: $1" >&2; exit 1; }
passes() { (cd "$1" && "$check" "$2" "$3" >"$tmp/out" 2>&1) || fail "$4 rejected: $(cat "$tmp/out")"; }
rejects() { if (cd "$1" && "$check" "$2" "$3" >"$tmp/out" 2>&1); then fail "$4 not caught"; fi; }

f="$tmp/f"
git init -q -b main "$f"
cd "$f"
git config user.email t@example.com
git config user.name t
git config commit.gpgsign false
commit() { printf '%s\n' "$1" >a.txt; git add a.txt; git commit -q -m "$2"; git rev-parse HEAD; }
commit one "feat: one" >/dev/null
two="$(commit two "feat: two")"
git branch base
commit one "fix: something else" >/dev/null
rejects "$f" base HEAD "a commit that puts a file back to an older version"
git reset -q --hard base
commit one "revert: undo ${two:0:7}" >/dev/null
passes "$f" base HEAD "a revert that names the commit it undoes"
git reset -q --hard base
commit three "feat: three" >/dev/null
passes "$f" base HEAD "an edit to a new version"
rejects "$f" no-such-ref HEAD "an unresolvable base"

# Going back two versions undoes two commits; the message must name both.
git reset -q --hard base
three="$(commit three "feat: three")"
git branch base3
commit one "revert: undo ${two:0:7}" >/dev/null
rejects "$f" base3 HEAD "a revert that names one of the two commits it undoes"
grep -qF "does not name ${three:0:7}" "$tmp/out" || fail "the report does not name ${three:0:7}: $(cat "$tmp/out")"
git reset -q --hard base3
commit one "revert: undo ${three:0:7} and ${two:0:7}" >/dev/null
passes "$f" base3 HEAD "a revert that names every commit it undoes"
cd "$tmp"

# Replays on a shared clone, so the rebuilt commits stay out of the repository.
c="$tmp/clone"
git clone -q --shared --no-checkout "$repo" "$c"
git -C "$c" rev-parse -q --verify 558d96f2^{commit} >/dev/null ||
    fail "558d96f2 is not in this clone's history (a shallow checkout?)"

rejects "$c" 254b59c6 558d96f2 "558d96f2, which silently reverted four commits"
for named in f0e8703 ecda4fd; do
    grep -qF "does not name $named" "$tmp/out" || fail "558d96f2's report does not name $named"
done

# The three deliberate reverts on main name nothing; each one rebuilt with a
# message that names what it undoes must pass.
deliberate() {
    local commit="$1" names="$2" rebuilt
    rejects "$c" "$commit^" "$commit" "$commit as committed"
    rebuilt="$(git -C "$c" commit-tree "$commit^{tree}" -p "$commit^" -m "refactor: undo $names")"
    passes "$c" "$commit^" "$rebuilt" "$commit with a message naming $names"
}
deliberate 7996baf8 "ba27b5e 32dc6ad"
deliberate c63bba8f "5f115b8 7a95245 a993cc0"
deliberate 29d20646 "64b761b"
echo "test-check-silent-revert: ok"
