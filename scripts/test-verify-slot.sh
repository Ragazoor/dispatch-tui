#!/usr/bin/env bash
# test-verify-slot.sh — behavioural test for scripts/verify-slot.sh, the
# host-wide limit on concurrent verify runs. These cases pin it:
#   - a free slot runs the command at once, with no waiting line, and passes
#     its exit status through;
#   - with every slot held, a run prints the waiting line naming the holder,
#     and runs once the holder ends;
#   - a process the command leaves running does not keep the slot;
#   - the host file sets the count, nothing in the caller's environment does,
#     and a value that is not a whole number of at least 1 is refused;
#   - a wait past VERIFY_SLOT_MAX_WAIT gives up, naming the holders;
#   - verify.sh trusts the level only from the slot process that started it.
#
# Hermetic: XDG_RUNTIME_DIR and XDG_CONFIG_HOME point at a temp directory, so a
# real verify run on this host neither blocks these cases nor is blocked by
# them. FIFOs order the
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
export XDG_CONFIG_HOME="$WORKDIR/config"
mkdir -p "$XDG_RUNTIME_DIR" "$XDG_CONFIG_HOME/dispatch"
COUNT="$XDG_CONFIG_HOME/dispatch/verify-slots"
unset CARGO_BUILD_JOBS VERIFY_SLOT_MAX_WAIT VERIFY_SLOT_LEVEL VERIFY_SLOT_HOLDER
echo 1 >"$COUNT"

fail() {
    echo "FAIL: $*" >&2
    exit 1
}

# 1. A free slot: the command runs, no waiting line, status passes through.
out="$("$SLOT" sh -c 'echo ran')"
[ "$out" = ran ] || fail "free slot: expected only 'ran', got: $out"
st=0
"$SLOT" sh -c 'exit 3' >/dev/null || st=$?
[ "$st" -eq 3 ] || fail "free slot: expected exit 3 passed through, got $st"

# 2. Every slot held: the waiting line names the holder; the run proceeds after.
mkfifo "$WORKDIR/ready.fifo" "$WORKDIR/release.fifo"
"$SLOT" sh -c "echo held >'$WORKDIR/ready.fifo'; read x <'$WORKDIR/release.fifo'" &
holder=$!
read -r _ <"$WORKDIR/ready.fifo"
"$SLOT" sh -c 'echo ran' >"$WORKDIR/waiter.out" 2>&1 &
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
out="$("$SLOT" sh -c "(read x <'$WORKDIR/orphan.fifo') >/dev/null 2>&1 & exit 0")"
[ -z "$out" ] || fail "orphan: a run on a free slot printed: $out"
flock -n "$XDG_RUNTIME_DIR/dispatch-verify-slots/slot.0" true ||
    fail "orphan: a process the command left running kept the slot"
echo go >"$WORKDIR/orphan.fifo"

# 4. The host file sets the count: two slots let a second run in beside a
# holder. The caller's environment does not change it; bad values are refused.
echo 2 >"$COUNT"
mkfifo "$WORKDIR/ready2.fifo" "$WORKDIR/release2.fifo"
"$SLOT" sh -c "echo held >'$WORKDIR/ready2.fifo'; read x <'$WORKDIR/release2.fifo'" &
holder=$!
read -r _ <"$WORKDIR/ready2.fifo"
out="$("$SLOT" sh -c 'echo ran' 2>&1)"
[ "$out" = ran ] || fail "a count of 2: the second run did not get the free slot: $out"
echo go >"$WORKDIR/release2.fifo"
wait "$holder"
for bad in 0 x -1; do
    echo "$bad" >"$COUNT"
    st=0
    out="$("$SLOT" sh -c 'echo ran' 2>&1)" || st=$?
    [ "$st" -eq 2 ] || fail "a count of $bad: expected exit 2, got $st"
    case "$out" in *ran*) fail "a count of $bad: the command ran" ;; esac
done

# 5. A bounded wait: past VERIFY_SLOT_MAX_WAIT the run gives up with exit 3 and
# names the holder. A caller's CARGO_BUILD_JOBS, or the VERIFY_SLOTS older
# versions read, adds no slot.
echo 1 >"$COUNT"
mkfifo "$WORKDIR/ready3.fifo" "$WORKDIR/release3.fifo"
"$SLOT" sh -c "echo held >'$WORKDIR/ready3.fifo'; read x <'$WORKDIR/release3.fifo'" &
holder=$!
read -r _ <"$WORKDIR/ready3.fifo"
st=0
out="$(CARGO_BUILD_JOBS=1 VERIFY_SLOTS=9 VERIFY_SLOT_MAX_WAIT=0 "$SLOT" sh -c 'echo ran' 2>&1)" || st=$?
[ "$st" -eq 3 ] || fail "max wait: expected exit 3, got $st: $out"
case "$out" in *ran*) fail "max wait: the command ran beside the holder: $out" ;; esac
case "$out" in *"pid $holder since"*) ;; *) fail "max wait: the holder (pid $holder) is not named: $out" ;; esac
st=0
out="$(VERIFY_SLOT_MAX_WAIT=soon "$SLOT" sh -c 'echo ran' 2>&1)" || st=$?
[ "$st" -eq 2 ] || fail "VERIFY_SLOT_MAX_WAIT=soon: expected exit 2, got $st: $out"
echo go >"$WORKDIR/release3.fifo"
wait "$holder"

# 5b. With no host file the count is the cores over JOBS_PER_SLOT, at least 1: with
# that many slots held, a run reports them all busy.
rm "$COUNT"
jobs="$(sed -n 's/^JOBS_PER_SLOT=//p' "$SLOT")"
want=$(($(nproc) / jobs))
[ "$want" -ge 1 ] || want=1
mkdir -p "$XDG_RUNTIME_DIR/dispatch-verify-slots"
held=()
i=0
while [ "$i" -lt "$want" ]; do
    exec {fd}>>"$XDG_RUNTIME_DIR/dispatch-verify-slots/slot.$i"
    flock -n "$fd" || fail "default count: could not hold slot $i"
    held+=("$fd")
    i=$((i + 1))
done
st=0
out="$(VERIFY_SLOT_MAX_WAIT=0 "$SLOT" sh -c 'echo ran' 2>&1)" || st=$?
[ "$st" -eq 3 ] || fail "default count: expected exit 3 with $want slots held, got $st: $out"
case "$out" in *"all $want busy"*) ;; *) fail "default count: expected $want slots: $out" ;; esac
for fd in "${held[@]}"; do exec {fd}>&-; done
echo 1 >"$COUNT"

# 6. verify.sh takes VERIFY_SLOT_LEVEL only from the slot process that started
# it. A copy of verify.sh runs beside the real slot script and stubs that say
# what ran.
fake="$WORKDIR/repo"
mkdir -p "$fake/scripts"
cp "$(dirname "$SLOT")/verify.sh" "$SLOT" "$fake/scripts/"
printf '#!/bin/sh\necho gates\n' >"$fake/scripts/verify-level.sh"
printf '#!/bin/sh\necho "gates ran"\n' >"$fake/scripts/gates.sh"
chmod +x "$fake/scripts/"*.sh
out="$(cd "$fake" && ./scripts/verify.sh 2>&1)" || fail "verify through the slot failed: $out"
[ "$(grep -c "gates ran" <<<"$out")" -eq 1 ] || fail "verify through the slot: the gates did not run once: $out"
out="$(cd "$fake" && VERIFY_SLOT_LEVEL=none ./scripts/verify.sh 2>&1)" ||
    fail "verify with a stray level failed: $out"
case "$out" in *"nothing to check"*) fail "a level from the environment skipped the checks: $out" ;; esac
grep -q "gates ran" <<<"$out" || fail "a level from the environment: the gates did not run: $out"

echo "verify-slot self-test: ok"
