#!/bin/sh
# verify-slot.sh — run a command while holding one of a fixed number of
# host-wide slots, so only that many verify runs build at once on this machine.
# verify.sh runs itself through it (mcp-task-tools.allium:
# AgentsRunTheVerifyCommand).
#
#   slots  one count for the whole host, whoever calls: the whole number in
#          $XDG_CONFIG_HOME/dispatch/verify-slots (~/.config when unset) when
#          that file exists, else cores / JOBS_PER_SLOT, at least 1. Nothing
#          in the caller's environment changes it.
#   wait   at most VERIFY_SLOT_MAX_WAIT seconds (1800 when unset); then it
#          gives up with exit 3, naming the holders.
#   where  one lock file per slot in $XDG_RUNTIME_DIR/dispatch-verify-slots
#          (/run/user/<uid> when unset, which is the same directory under
#          systemd), so every worktree of the host shares them.
#
# The slot is a flock on the lock file, held by this shell and released when
# it exits, however it exits. The command runs with the lock's descriptor
# closed: a daemon it starts (the sccache server) would otherwise inherit the
# descriptor and hold the slot for as long as it lives.
#
# The command runs with VERIFY_SLOT_HOLDER set to this shell's pid, so
# verify.sh can tell that this script started it (its parent is that pid).
#
# Usage:  ./scripts/verify-slot.sh <command> [args...]
# Exits with the command's status; 2 on a bad count file, a bad
# VERIFY_SLOT_MAX_WAIT or a missing flock; 3 when the wait runs out.

if [ $# -eq 0 ]; then
    echo "usage: verify-slot.sh <command> [args...]" >&2
    exit 2
fi

if ! command -v flock >/dev/null 2>&1; then
    echo "verify: flock not found (util-linux); cannot limit concurrent runs" >&2
    exit 2
fi

# The jobs an agent's build runs: AGENT_CARGO_BUILD_JOBS in
# src/dispatch/build_jobs.rs, whose tests pin this value.
JOBS_PER_SLOT=8

count_file="${XDG_CONFIG_HOME:-$HOME/.config}/dispatch/verify-slots"
if [ -e "$count_file" ]; then
    slots="$(cat "$count_file")" || exit 2
    case "$slots" in
        '' | *[!0-9]* | 0)
            echo "verify: $count_file must hold a whole number of at least 1, not '$slots'" >&2
            exit 2
            ;;
    esac
else
    slots=$(($(nproc) / JOBS_PER_SLOT))
    [ "$slots" -ge 1 ] || slots=1
fi

max_wait="${VERIFY_SLOT_MAX_WAIT:-1800}"
case "$max_wait" in
    '' | *[!0-9]*)
        echo "verify: VERIFY_SLOT_MAX_WAIT must be a whole number of seconds, not '$max_wait'" >&2
        exit 2
        ;;
esac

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
while :; do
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
    if [ "$((now - start))" -ge "$max_wait" ]; then
        echo "verify: no slot free after $((now - start))s (VERIFY_SLOT_MAX_WAIT is $max_wait)," \
            "all $slots busy; giving up. A holder that is stuck can be stopped by its pid.$(holders)" >&2
        exit 3
    fi
    if [ "$now" -ge "$next_report" ]; then
        echo "verify: waiting for a slot, all $slots busy ($count_file), $((now - start))s so far." \
            "The wait counts against your shell call's timeout; do not start a second run.$(holders)"
        next_report=$((now + 60))
    fi
    sleep 2
done

printf '%s pid %s since %s\n' "$PWD" "$$" "$(date '+%H:%M:%S')" >"$dir/slot.$slot"
if [ -n "$waited" ]; then
    echo "verify: got slot $((slot + 1)) of $slots after waiting $(($(date +%s) - start))s"
fi

VERIFY_SLOT_HOLDER=$$ "$@" 9>&-
status=$?
: >"$dir/slot.$slot"
exit "$status"
