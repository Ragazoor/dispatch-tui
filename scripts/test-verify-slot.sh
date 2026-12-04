#!/usr/bin/env bash
# test-verify-slot.sh — behavioural test for scripts/verify-slot.sh, the
# host-wide limit on concurrent verify runs. These cases pin it:
#   - a free slot runs the command at once, with no waiting line, and passes
#     its exit status through;
#   - with every slot held, a run prints the waiting line naming the holder,
#     and runs once the holder ends;
#   - a process the command leaves running does not keep the slot;
#   - VERIFY_SLOTS overrides the count, and a value that is not a whole number
#     of at least 1 is refused.
#
# Hermetic: XDG_RUNTIME_DIR points at a temp directory, so a real verify run on
# this host neither blocks these cases nor is blocked by them. FIFOs order the
# steps; nothing waits on a fixed delay.
#
# Run from the repo root:  bash scripts/test-verify-slot.sh
set -euo pipefail

SLOT="$(cd "$(dirname "$0")" && pwd)/verify-slot.sh"
WORKDIR="$(mktemp -d)"
cleanup() {
    # A fixture a failed case left blocked on a FIFO gets EOF: opening a FIFO
    # read-write never blocks, and closing it ends the reader's open and read.
    for f in "$WORKDIR"/*.fifo; do
        if [ -p "$f" ]; then
            exec 3<>"$f"
            exec 3>&-
        fi
    done
    rm -rf "$WORKDIR"
}
trap cleanup EXIT
export XDG_RUNTIME_DIR="$WORKDIR/run"
mkdir -p "$XDG_RUNTIME_DIR"
unset CARGO_BUILD_JOBS

fail() {
    echo "FAIL: $*" >&2
    exit 1
}

# 1. A free slot: the command runs, no waiting line, status passes through.
out="$(VERIFY_SLOTS=1 "$SLOT" sh -c 'echo ran')"
[ "$out" = ran ] || fail "free slot: expected only 'ran', got: $out"
set +e
VERIFY_SLOTS=1 "$SLOT" sh -c 'exit 3' >/dev/null
st=$?
set -e
[ "$st" -eq 3 ] || fail "free slot: expected exit 3 passed through, got $st"

# 2. Every slot held: the waiting line names the holder; the run proceeds after.
mkfifo "$WORKDIR/ready.fifo" "$WORKDIR/release.fifo"
VERIFY_SLOTS=1 "$SLOT" sh -c "echo held >'$WORKDIR/ready.fifo'; read x <'$WORKDIR/release.fifo'" &
holder=$!
read -r _ <"$WORKDIR/ready.fifo"
VERIFY_SLOTS=1 "$SLOT" sh -c 'echo ran' >"$WORKDIR/waiter.out" 2>&1 &
waiter=$!
until grep -q "waiting for a slot" "$WORKDIR/waiter.out"; do
    kill -0 "$waiter" 2>/dev/null || fail "busy: the waiter ended without waiting: $(cat "$WORKDIR/waiter.out")"
    sleep 0.1
done
grep -q "pid $holder since" "$WORKDIR/waiter.out" ||
    fail "busy: the waiting line does not name the holder (pid $holder): $(cat "$WORKDIR/waiter.out")"
grep -q "ran" "$WORKDIR/waiter.out" && fail "busy: the waiter ran while the slot was held"
echo go >"$WORKDIR/release.fifo"
wait "$holder" || fail "busy: the holder failed"
wait "$waiter" || fail "busy: the waiter failed: $(cat "$WORKDIR/waiter.out")"
grep -q "^ran$" "$WORKDIR/waiter.out" || fail "busy: the waiter never ran: $(cat "$WORKDIR/waiter.out")"
grep -q "got slot 1 of 1 after waiting" "$WORKDIR/waiter.out" ||
    fail "busy: no line saying how long it waited: $(cat "$WORKDIR/waiter.out")"

# 3. A process the command leaves behind does not keep the slot.
mkfifo "$WORKDIR/orphan.fifo"
out="$(VERIFY_SLOTS=1 "$SLOT" sh -c "(read x <'$WORKDIR/orphan.fifo') >/dev/null 2>&1 & exit 0")"
[ -z "$out" ] || fail "orphan: a run on a free slot printed: $out"
flock -n "$XDG_RUNTIME_DIR/dispatch-verify-slots/slot.0" true ||
    fail "orphan: a process the command left running kept the slot"
echo go >"$WORKDIR/orphan.fifo"

# 4. VERIFY_SLOTS: two slots let a second run in beside a holder; bad values refused.
mkfifo "$WORKDIR/ready2.fifo" "$WORKDIR/release2.fifo"
VERIFY_SLOTS=2 "$SLOT" sh -c "echo held >'$WORKDIR/ready2.fifo'; read x <'$WORKDIR/release2.fifo'" &
holder=$!
read -r _ <"$WORKDIR/ready2.fifo"
out="$(VERIFY_SLOTS=2 "$SLOT" sh -c 'echo ran' 2>&1)"
[ "$out" = ran ] || fail "VERIFY_SLOTS=2: the second run did not get the free slot: $out"
echo go >"$WORKDIR/release2.fifo"
wait "$holder"
for bad in 0 x -1; do
    set +e
    out="$(VERIFY_SLOTS=$bad "$SLOT" sh -c 'echo ran' 2>&1)"
    st=$?
    set -e
    [ "$st" -eq 2 ] || fail "VERIFY_SLOTS=$bad: expected exit 2, got $st"
    case "$out" in *ran*) fail "VERIFY_SLOTS=$bad: the command ran" ;; esac
done

echo "verify-slot self-test: ok"
