#!/usr/bin/env bash
# test-verify-level.sh — behavioural test for scripts/verify-level.sh,
# scripts/spacetime-module-changed.sh, scripts/spacetime-bindings-changed.sh
# and the diff rule they share,
# scripts/changed-paths.sh.
#
# verify.sh runs only as much as the branch changed (mcp-task-tools.allium:
# AgentsRunTheVerifyCommand). verify-level.sh makes that choice. These cases pin it:
#   - nothing changed (no commits ahead of the base, no edits, no untracked
#     files) prints "none";
#   - only paths no test or gate reads as code changed prints "gates";
#   - anything else prints "full", and so does a base with no merge-base;
#   - every docs/ path a test source reads prints "full".
# spacetime-module-changed.sh decides whether the gates may skip the module
# check, by the same diff rule: "changed" when a path the check reads changed,
# or when there is no merge-base; "unchanged" otherwise.
# spacetime-bindings-changed.sh decides the same for the bindings lint.
# Uncommitted and untracked files count, because verify runs before the commit.
#
# Hermetic: every case runs in a temp git repository.
#
# Run from the repo root:  bash scripts/test-verify-level.sh
set -euo pipefail

# Inherited from a git hook, these would point the fixture's git commands at
# the real repository (see gates.sh).
unset GIT_DIR GIT_INDEX_FILE GIT_WORK_TREE

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
LEVEL="$SCRIPT_DIR/verify-level.sh"
MODULE="$SCRIPT_DIR/spacetime-module-changed.sh"
BINDINGS="$SCRIPT_DIR/spacetime-bindings-changed.sh"

WORKDIR="$(mktemp -d)"
trap 'rm -rf "$WORKDIR"' EXIT

fail() {
    echo "FAIL: $*" >&2
    exit 1
}

# The template: a repository on main with one commit, and a branch "work"
# from it. Built once; each case starts from a copy.
template() {
    mkdir -p "$WORKDIR/template/docs/project" "$WORKDIR/template/docs/specs" "$WORKDIR/template/docs/guide" "$WORKDIR/template/docs/plans" "$WORKDIR/template/src" \
        "$WORKDIR/template/spacetime/module/src" "$WORKDIR/template/spacetime/module-tests/tests" "$WORKDIR/template/scripts" \
        "$WORKDIR/template/spacetime/bindings/src"
    cd "$WORKDIR/template"
    git init -q -b main
    git config user.email test@example.com
    git config user.name test
    git config commit.gpgsign false
    echo a >docs/conventions.md
    echo a >docs/specs/core.allium
    echo a >docs/guide/index.html
    echo a >src/lib.rs
    echo a >README.md
    echo a >CLAUDE.md
    echo a >spacetime/module/src/lib.rs
    echo a >spacetime/module/Cargo.lock
    echo a >spacetime/module-tests/Cargo.lock
    echo a >spacetime/module-tests/tests/reducers.rs
    echo a >rust-toolchain.toml
    echo a >scripts/check-spacetime-module.sh
    echo a >spacetime/bindings/src/mod.rs
    echo a >Cargo.lock
    echo a >clippy.toml
    echo a >scripts/check-spacetime-bindings.sh
    git add -A
    git commit -q -m init
    git checkout -q -b work
}
template

fresh() {
    rm -rf "$WORKDIR/repo"
    cp -a "$WORKDIR/template" "$WORKDIR/repo"
    cd "$WORKDIR/repo"
}

expect() {
    local want="$1" label="$2"
    shift 2
    local got
    got="$("$LEVEL" "$@")" || fail "$label: verify-level.sh exited non-zero"
    [ "$got" = "$want" ] || fail "$label: want '$want', got '$got'"
}

commit_all() {
    git add -A
    git commit -q -m change
}

fresh
expect none "no change"

fresh
echo b >docs/plans/plan.md
commit_all
expect gates "committed plan doc"

fresh
echo b >>docs/conventions.md
expect gates "uncommitted edit to a doc"

fresh
echo b >docs/research.md
expect gates "untracked doc"

fresh
echo b >docs/plans/möte.md
expect gates "untracked doc with a non-ASCII name"

fresh
echo b >>README.md
commit_all
expect full "README: tests read its names"

fresh
echo b >>docs/specs/core.allium
commit_all
expect full "spec: tests read docs/specs"

fresh
echo b >docs/project/x.allium
expect full "an .allium file outside docs/specs"

fresh
echo b >>docs/guide/index.html
commit_all
expect full "guide: a test reads docs/guide"

fresh
echo b >>CLAUDE.md
commit_all
expect full "CLAUDE.md: a test reads it"

fresh
echo b >>docs/conventions.md
echo b >>src/lib.rs
commit_all
expect full "doc and code"

fresh
echo b >src/new.rs
expect full "untracked code"

fresh
git rm -q docs/conventions.md
commit_all
expect gates "deleted doc"

fresh
git rm -q src/lib.rs
commit_all
expect full "deleted code"

fresh
git mv -f src/lib.rs docs/moved.md
commit_all
expect full "code moved into docs: both paths count"

fresh
echo b >docs/plans/plan.md
commit_all
git checkout -q main
echo c >>src/lib.rs
commit_all
git checkout -q work
expect gates "main moved: only the branch's own change counts"

fresh
git checkout -q main
expect none "explicit base" main

fresh
git branch -q other
echo b >docs/plans/plan.md
commit_all
expect gates "base passed as an argument" other

fresh
expect full "unknown base: no merge-base" no-such-branch

# Every doc a test reads must count as code. Scan the test sources for repo
# reads of a docs/ path and check that changing it makes verify run the tests.
ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
read_docs="$(
    find "$ROOT/src" "$ROOT/tests" "$ROOT/spacetime/module-tests" -name '*.rs' -print0 2>/dev/null |
        xargs -0 perl -0777 -ne '
            while (/(?:repo_file|repo_path)\(\s*&?"(docs\/[^"]*)"|CARGO_MANIFEST_DIR"\)\)?\s*\.join\(\s*"(docs\/[^"]*)"/g) {
                print(($1 // $2), "\n");
            }' |
        sort -u
)"
case "$read_docs" in
    *docs/guide/index.html*) ;;
    *) fail "the scan for docs that tests read found none of the known ones: $read_docs" ;;
esac
for doc in $read_docs; do
    fresh
    if [ -d "$ROOT/$doc" ]; then
        target="$doc/probe"
    else
        target="$doc"
    fi
    mkdir -p "$(dirname "$target")"
    echo b >>"$target"
    expect full "a test reads $doc"
done

expect_module() {
    local want="$1" label="$2"
    shift 2
    local got
    got="$("$MODULE" "$@")" || fail "module: $label: spacetime-module-changed.sh exited non-zero"
    [ "$got" = "$want" ] || fail "module: $label: want '$want', got '$got'"
}

fresh
expect_module unchanged "no change"

fresh
echo b >>src/lib.rs
echo b >docs/plans/plan.md
commit_all
expect_module unchanged "code and docs outside the module"

fresh
echo b >spacetime/moduleish.md
expect_module unchanged "a sibling path that only shares the prefix"

fresh
echo b >>spacetime/module/src/lib.rs
commit_all
expect_module changed "committed module source"

fresh
echo b >>spacetime/module/src/lib.rs
expect_module changed "uncommitted module source"

fresh
echo b >spacetime/module-tests/tests/new.rs
expect_module changed "untracked reducer test"

fresh
echo b >>spacetime/module/Cargo.lock
expect_module changed "module lock file"

fresh
echo b >>spacetime/module-tests/Cargo.lock
commit_all
expect_module changed "module-tests lock file"

fresh
echo b >>rust-toolchain.toml
commit_all
expect_module changed "toolchain pin"

fresh
echo b >>scripts/check-spacetime-module.sh
commit_all
expect_module changed "the module check's own script"

fresh
mkdir -p .cargo
echo b >.cargo/config.toml
expect_module changed "a root cargo config"

fresh
echo b >'spacetime/module/src/a"b.rs'
expect_module changed "a module file whose name git quotes"

fresh
echo b >docs/plans/möte.md
expect_module unchanged "a non-ASCII name outside the module"

fresh
git rm -q spacetime/module-tests/tests/reducers.rs
commit_all
expect_module changed "deleted reducer test"

fresh
git mv spacetime/module/src/lib.rs src/moved.rs
commit_all
expect_module changed "module file moved out: both paths count"

fresh
echo b >docs/plans/plan.md
commit_all
git checkout -q main
echo c >>spacetime/module/src/lib.rs
commit_all
git checkout -q work
expect_module unchanged "main moved the module: only the branch's own change counts"

fresh
git branch -q other
echo b >>spacetime/module/src/lib.rs
commit_all
expect_module changed "base passed as an argument" other

fresh
expect_module changed "unknown base: no merge-base" no-such-branch

expect_bindings() {
    local want="$1" label="$2"
    shift 2
    local got
    got="$("$BINDINGS" "$@")" || fail "bindings: $label: spacetime-bindings-changed.sh exited non-zero"
    [ "$got" = "$want" ] || fail "bindings: $label: want '$want', got '$got'"
}

fresh
expect_bindings unchanged "no change"

fresh
echo b >>src/lib.rs
echo b >>spacetime/module/src/lib.rs
commit_all
expect_bindings unchanged "code and the module outside the bindings"

fresh
echo b >>spacetime/bindings/src/mod.rs
commit_all
expect_bindings changed "committed bindings source"

fresh
echo b >spacetime/bindings/src/new_table.rs
expect_bindings changed "untracked bindings file"

for input in Cargo.lock rust-toolchain.toml clippy.toml scripts/check-spacetime-bindings.sh; do
    fresh
    echo b >>"$input"
    commit_all
    expect_bindings changed "$input"
done

fresh
mkdir -p .cargo
echo b >.cargo/config.toml
expect_bindings changed "a root cargo config"

fresh
expect_bindings changed "unknown base: no merge-base" no-such-branch

echo "verify-level self-test: ok"
