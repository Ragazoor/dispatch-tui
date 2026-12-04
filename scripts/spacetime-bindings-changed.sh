#!/bin/sh
# spacetime-bindings-changed.sh — whether the branch can change the result of
# scripts/check-spacetime-bindings.sh: prints one of
#   changed    one of its inputs changed against the base (changed-paths.sh),
#              or there is no merge-base: run the check;
#   unchanged  none did: the branch gets the base's result, so the verify
#              command may skip it.
#
# Only the verify command asks (gates.sh --module-base). The pre-push hook and
# CI run the bindings check on every push.
#
# Usage:  ./scripts/spacetime-bindings-changed.sh [base]   (base defaults to main)
# Self-test: scripts/test-verify-level.sh
set -eu

# The crate, the root lock file it builds against, the toolchain, the clippy
# and cargo configuration a crate build reads from a parent directory, and the
# check.
set -- "${1:-main}" spacetime/bindings Cargo.lock rust-toolchain.toml clippy.toml .cargo scripts/check-spacetime-bindings.sh

if ! changed="$("$(dirname "$0")/changed-paths.sh" "$@")" || [ -n "$changed" ]; then
    echo changed
else
    echo unchanged
fi
