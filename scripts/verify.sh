#!/bin/sh
# verify.sh — the repo's verify command: as much of the pre-push gates and the
# test suite as the branch's change needs (scripts/verify-level.sh decides):
#   none   nothing changed against the base: nothing runs;
#   gates  only docs no test reads changed: the gates, in check mode;
#   full   anything else: the gates, then the full test suite.
# It prints the level first, so the agent can say what ran.
#
# The gates skip the spacetime module check when the branch left everything
# it reads alone (spacetime-module-changed.sh); the hook and CI never skip it.
#
# Whenever it runs the gates (every level but none), it fails when the host
# rustc is not the pinned version (see gates.sh, check-toolchain.sh): rustup
# keeps them equal, a distro rustc only by luck.
# Never reformats the tree.
#
# At the gates and full levels it runs itself again through verify-slot.sh,
# which holds one of a few host-wide slots for the whole run, so concurrent
# verify runs across worktrees do not ask for more cores than exist. A run that
# has to wait says so, with who holds the slots.
#
# Run from the repo root:  ./scripts/verify.sh [base]   (base defaults to main)
set -e

base="${1:-main}"
# Inside the slot the level comes from the run that took it, trusted only when
# the slot script is this run's parent: a level another run left in the
# environment is worked out again. Unset, so nothing this run starts inherits it.
if [ -n "${VERIFY_SLOT_LEVEL:-}" ] && [ "${VERIFY_SLOT_HOLDER:-}" = "$PPID" ]; then
    level="$VERIFY_SLOT_LEVEL"
    unset VERIFY_SLOT_LEVEL VERIFY_SLOT_HOLDER
else
    unset VERIFY_SLOT_LEVEL VERIFY_SLOT_HOLDER
    level="$(./scripts/verify-level.sh "$base")"
    if [ "$level" != none ]; then
        export VERIFY_SLOT_LEVEL="$level"
        exec ./scripts/verify-slot.sh ./scripts/verify.sh "$@"
    fi
fi

case "$level" in
    none)
        echo "verify: no change against $base, nothing to check"
        exit 0
        ;;
    gates) echo "verify: only docs no test reads changed against $base, gates only (tests skipped)" ;;
    *) echo "verify: code changed against $base, gates and the full test suite" ;;
esac

./scripts/gates.sh --check --module-base "$base"

if [ "$level" = full ]; then
    echo "tests..."
    cargo test --no-fail-fast
fi
