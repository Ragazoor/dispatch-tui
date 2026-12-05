#!/bin/sh
# gates.sh — the lint and check gates, shared by the pre-push hook and
# verify.sh (this directory) so the two cannot drift.
#
# A rebase-mode wrap-up lands commits on `main` without a push, so the hook
# never sees them. The verify command runs this script, which holds a commit to
# the same gates a push meets. (Clippy failed on committed `main` this way on
# 2026-11-04; two checkers did on 2026-10-14.)
#
# Usage:  ./scripts/gates.sh [--check | --fix] [--module-base <base>]
#   --check (default)  `cargo fmt --check`: fail on unformatted code.
#   --fix              `cargo fmt`: reformat in place. The pre-push hook uses it.
#   --module-base      skip the spacetime module check and the bindings lint
#                      when nothing each reads changed against <base>
#                      (spacetime-module-changed.sh, spacetime-bindings-changed.sh).
#                      It is also check-silent-revert.sh's base (else main).
#                      Only verify.sh passes it; the hook and CI always run both.
#
# The toolchain check is a hard failure, not a skip: a distro cargo without
# rustup ignores rust-toolchain.toml, and its clippy disagrees with CI. See
# docs/testing.md, "Toolchain and pre-push hook".
#
# `check-commit-msg.sh` takes a message file, so it is not run here; the
# commit-msg hook runs it and its self-test runs below.
#
# The checks that need no cargo run in the background beside clippy (see
# bg_check); test-gates.sh pins that a failing one still fails the run.
#
# Run from the repo root.
set -e

# Git exports these to hooks, as absolute paths in a worktree. Inherited, they
# make a self-test's `git init`/`config`/`commit` in its temp dir act on the
# real repository instead: a push from a worktree once set `core.bare = true`
# and a test user.email in the shared .git/config and committed a tree that
# deletes every file onto the branch. The gates run from the repo root, where
# git finds the repository without them.
unset GIT_DIR GIT_INDEX_FILE GIT_WORK_TREE

usage() {
    echo "usage: gates.sh [--check | --fix] [--module-base <base>]" >&2
    exit 2
}

fmt_mode="${1:---check}"
case "$fmt_mode" in
    --check | --fix) ;;
    *) usage ;;
esac

module_base=""
if [ $# -gt 1 ]; then
    [ "$2" = --module-base ] && [ $# -eq 3 ] && [ -n "$3" ] || usage
    module_base="$3"
fi

# First: a host cargo that ignores rust-toolchain.toml makes fmt and clippy
# disagree with CI, so say so before they report errors the change did not cause.
echo "toolchain..."
./scripts/check-toolchain.sh

echo "toolchain self-test..."
bash ./scripts/test-check-toolchain.sh

echo "fmt..."
if [ "$fmt_mode" = "--fix" ]; then
    cargo fmt
else
    cargo fmt --check
fi

# Started after fmt, which rewrites the files these checks read under --fix.
checks_dir="$(mktemp -d)"
bg_n=0

stop_checks() {
    for pid_file in "$checks_dir"/*.pid; do
        [ -f "$pid_file" ] && kill "$(cat "$pid_file")" 2>/dev/null || true
    done
    rm -rf "$checks_dir"
}
trap stop_checks EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

bg_check() {
    bg_n=$((bg_n + 1))
    for script in "$@"; do
        case "$script" in *.sh) break ;; esac
    done
    basename "$script" >"$checks_dir/$bg_n.name"
    "$@" >"$checks_dir/$bg_n.out" 2>&1 </dev/null &
    echo $! >"$checks_dir/$bg_n.pid"
}

echo "shell checks: started in the background, output follows clippy..."
bg_check ./scripts/check-doc-paths.sh
bg_check bash ./scripts/test-check-doc-paths.sh
bg_check ./scripts/check-doc-symbols.sh
bg_check bash ./scripts/test-check-doc-symbols.sh
bg_check ./scripts/check-doc-headings.sh
bg_check bash ./scripts/test-check-doc-headings.sh
bg_check bash ./scripts/test-check-rustdoc-links.sh
bg_check ./scripts/check-no-test-sleep.sh
bg_check bash ./scripts/test-check-no-test-sleep.sh
bg_check ./scripts/check-conformance-ids.sh
bg_check bash ./scripts/test-check-conformance-ids.sh
bg_check ./scripts/check-single-write-service.sh
bg_check bash ./scripts/test-check-single-write-service.sh
bg_check ./scripts/check-task-window-kills.sh
bg_check bash ./scripts/test-check-task-window-kills.sh
bg_check ./scripts/check-retired-ids.sh
bg_check bash ./scripts/test-check-retired-ids.sh
bg_check ./scripts/check-home-lookups.sh
bg_check bash ./scripts/test-check-home-lookups.sh
bg_check ./scripts/check-shell-fallbacks.sh
bg_check bash ./scripts/test-check-shell-fallbacks.sh
bg_check ./scripts/check-warn-heads.sh
bg_check bash ./scripts/test-check-warn-heads.sh
bg_check bash ./scripts/test-check-commit-msg.sh
bg_check bash ./scripts/test-verify-level.sh
bg_check bash ./scripts/test-verify-slot.sh
bg_check bash ./scripts/test-gates.sh
bg_check bash ./scripts/test-fetch-reviews.sh
bg_check bash ./scripts/test-fetch-cve.sh
bg_check bash ./scripts/test-bots-conf.sh
# The Allium specs: errors fail, and so does a warning not in
# scripts/allium-check.baseline. Needs `allium` (cargo install allium-cli).
bg_check ./scripts/check-allium.sh
bg_check bash ./scripts/test-check-allium.sh
bg_check ./scripts/check-spec-style.sh
bg_check bash ./scripts/test-check-spec-style.sh
bg_check ./scripts/check-silent-revert.sh "${module_base:-main}"
bg_check bash ./scripts/test-check-silent-revert.sh

# The build a release ships: `test-support` off. Clippy rather than check, so a
# helper that only feature-gated code calls fails here as dead code; the
# all-targets run below has the default feature on and cannot see it.
echo "build without features..."
cargo clippy --no-default-features --lib --bins -- -D warnings

echo "clippy..."
cargo clippy --all-targets -- -D warnings

# Runs `cargo doc`, which waits on the build-directory lock clippy holds, so it
# stays out of the background set.
echo "rustdoc-links..."
./scripts/check-rustdoc-links.sh

failed=""
i=1
while [ "$i" -le "$bg_n" ]; do
    name="$(cat "$checks_dir/$i.name")"
    status=0
    wait "$(cat "$checks_dir/$i.pid")" || status=$?
    rm -f "$checks_dir/$i.pid"
    echo "$name..."
    cat "$checks_dir/$i.out"
    if [ "$status" -ne 0 ]; then
        echo "$name: failed (exit $status)"
        failed="$failed
  $name"
    fi
    i=$((i + 1))
done
if [ -n "$failed" ]; then
    echo "gates: these shell checks failed:$failed" >&2
    exit 1
fi

# The module the board embeds and publishes must match spacetime/module's
# source. Cheap (hashes files, builds nothing), so it runs before the slow one.
echo "embedded module stamp..."
bash ./scripts/build-managed-module.sh --check

# The generated bindings are outside the workspace, so clippy above does not
# lint them.
if [ -n "$module_base" ] &&
    [ "$(./scripts/spacetime-bindings-changed.sh "$module_base")" = unchanged ]; then
    echo "spacetime bindings: skipped, none of their inputs changed against $module_base" \
        "(scripts/spacetime-bindings-changed.sh lists them)"
else
    echo "spacetime bindings..."
    bash ./scripts/check-spacetime-bindings.sh
fi

# Last: it builds a second crate for a second target, so it is the slowest step
# and the one most worth reaching only after the cheap checks have spoken.
if [ -n "$module_base" ] &&
    [ "$(./scripts/spacetime-module-changed.sh "$module_base")" = unchanged ]; then
    echo "spacetime module: skipped, none of its inputs changed against $module_base" \
        "(scripts/spacetime-module-changed.sh lists them)"
else
    echo "spacetime module..."
    bash ./scripts/check-spacetime-module.sh
fi
