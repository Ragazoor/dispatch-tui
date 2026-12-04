#!/bin/sh
# verify-slot.sh — run a command while holding one of a fixed number of
# host-wide slots, so only that many verify runs build at once on this machine.
# verify.sh runs itself through it (mcp-task-tools.allium:
# AgentsRunTheVerifyCommand).
#
#   slots  VERIFY_SLOTS when set, else cores / CARGO_BUILD_JOBS (the cores when
#          unset), at least 1.
#   where  one lock file per slot in $XDG_RUNTIME_DIR/dispatch-verify-slots
#          (/run/user/<uid> when unset, which is the same directory under
#          systemd), so every worktree of the host shares them.
#
# The slot is a flock on the lock file, held by this shell and released when
# it exits, however it exits. The command runs with the lock's descriptor
# closed: a daemon it starts (the sccache server) would otherwise inherit the
# descriptor and hold the slot for as long as it lives.
#
# Usage:  ./scripts/verify-slot.sh <command> [args...]
# Exits with the command's status; 2 on a bad VERIFY_SLOTS or a missing flock.

if [ $# -eq 0 ]; then
    echo "usage: verify-slot.sh <command> [args...]" >&2
    exit 2
fi

if ! command -v flock >/dev/null 2>&1; then
    echo "verify: flock not found (util-linux); cannot limit concurrent runs" >&2
    exit 2
fi

cores="$(nproc)"
if [ -n "${VERIFY_SLOTS:-}" ]; then
    case "$VERIFY_SLOTS" in
        '' | *[!0-9]* | 0)
            echo "verify: VERIFY_SLOTS must be a whole number of at least 1, not '$VERIFY_SLOTS'" >&2
            exit 2
            ;;
    esac
    slots="$VERIFY_SLOTS"
else
    jobs="${CARGO_BUILD_JOBS:-$cores}"
    case "$jobs" in
        '' | *[!0-9]* | 0) jobs="$cores" ;;
    esac
    slots=$((cores / jobs))
    [ "$slots" -ge 1 ] || slots=1
fi

dir="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}/dispatch-verify-slots"
if ! mkdir -p "$dir" 2>/dev/null || [ ! -w "$dir" ]; then
    echo "verify: cannot write the slot directory $dir" >&2
    exit 2
fi

# Opens slot $1's lock file on descriptor 9 and tries to lock it.
take() {
    exec 9>>"$dir/slot.$1"
    if flock -n 9; then
        return 0
    fi
    exec 9>&-
    return 1
}

holders() {
    i=0
    while [ "$i" -lt "$slots" ]; do
        if [ -s "$dir/slot.$i" ]; then
            printf '\n  slot %s: %s' "$i" "$(cat "$dir/slot.$i")"
        fi
        i=$((i + 1))
    done
}

start=$(date +%s)
next_report=$start
slot=""
waited=""
while [ -z "$slot" ]; do
    i=0
    while [ "$i" -lt "$slots" ]; do
        if take "$i"; then
            slot="$i"
            break
        fi
        i=$((i + 1))
    done
    [ -n "$slot" ] && break
    waited=yes
    now=$(date +%s)
    if [ "$now" -ge "$next_report" ]; then
        echo "verify: waiting for a slot, all $slots busy (VERIFY_SLOTS), $((now - start))s so far." \
            "The wait counts against your shell call's timeout; do not start a second run.$(holders)"
        next_report=$((now + 60))
    fi
    sleep 2
done

printf '%s pid %s since %s\n' "$PWD" "$$" "$(date '+%H:%M:%S')" >"$dir/slot.$slot"
if [ -n "$waited" ]; then
    echo "verify: got slot $((slot + 1)) of $slots after waiting $(($(date +%s) - start))s"
fi

"$@" 9>&-
status=$?
: >"$dir/slot.$slot"
exit "$status"
