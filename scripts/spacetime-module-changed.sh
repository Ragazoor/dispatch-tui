#!/bin/sh
# spacetime-module-changed.sh — whether the branch can change the result of
# scripts/check-spacetime-module.sh: prints one of
#   changed    one of its inputs changed against the base (changed-paths.sh),
#              or there is no merge-base: run the check;
#   unchanged  none did: the branch gets the base's result, so the verify
#              command may skip it.
#
# Only the verify command asks (gates.sh --module-base). The pre-push hook and
# CI run the module check on every push.
#
# Usage:  ./scripts/spacetime-module-changed.sh [base]   (base defaults to main)
# Self-test: scripts/test-verify-level.sh
set -eu

# Both crates with their lock files, the toolchain that builds them, cargo
# configuration a crate build reads from a parent directory, and the check.
set -- "${1:-main}" spacetime/module spacetime/module-tests rust-toolchain.toml .cargo scripts/check-spacetime-module.sh

if ! changed="$("$(dirname "$0")/changed-paths.sh" "$@")" || [ -n "$changed" ]; then
    echo changed
else
    echo unchanged
fi
