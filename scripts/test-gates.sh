#!/usr/bin/env bash
# Self-test for gates.sh: runs a copy of it in a temp repo where every script
# it names, and cargo, is a stub. A stub prints "ran <name>" and fails when its
# name is in GATES_FAIL.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
GATES="$SCRIPT_DIR/gates.sh"
WORKDIR="$(mktemp -d)"
trap 'rm -rf "$WORKDIR"' EXIT

REPO="$WORKDIR/repo"
STUB_BIN="$WORKDIR/bin"
mkdir -p "$REPO/scripts" "$STUB_BIN"
cp "$GATES" "$REPO/scripts/gates.sh"

# Background checks in launch order. The first one cannot finish before the
# last has run (it blocks on a fifo the last one writes), so a pass also shows
# that they run side by side and print in launch order, not finish order.
mapfile -t BG < <(grep -E '^[[:space:]]*bg_check ' "$GATES" | grep -oE 'scripts/[A-Za-z0-9_.-]+\.sh')
((${#BG[@]} >= 2)) || { echo "FAIL: found ${#BG[@]} bg_check lines in gates.sh" >&2; exit 1; }
FIRST="$(basename "${BG[0]}")"
LAST="$(basename "${BG[${#BG[@]} - 1]}")"
mkfifo "$WORKDIR/order.fifo"

for path in $(grep -oE 'scripts/[A-Za-z0-9_.-]+\.sh' "$GATES" | sort -u); do
    name="$(basename "$path")"
    [[ "$name" = gates.sh ]] && continue
    cat >"$REPO/$path" <<EOF
#!/usr/bin/env bash
case "$name" in
    "$FIRST") read -r _ <"$WORKDIR/order.fifo" ;;
    "$LAST") echo go >"$WORKDIR/order.fifo" ;;
esac
echo "ran $name"
case " \${GATES_FAIL:-} " in *" $name "*) exit 3 ;; esac
exit 0
EOF
    chmod +x "$REPO/$path"
done
cat >"$STUB_BIN/cargo" <<'EOF'
#!/usr/bin/env bash
echo "ran cargo $*"
case " ${GATES_FAIL:-} " in *" cargo-$1 "*) exit 3 ;; esac
exit 0
EOF
chmod +x "$STUB_BIN/cargo"

failures=0
fail() {
    echo "FAIL: $1" >&2
    [[ -n "${2:-}" ]] && printf '%s\n' "$2" | sed 's/^/    /' >&2
    failures=$((failures + 1))
}

# run <GATES_FAIL value>: sets OUT and STATUS.
# Also fails when the run leaves anything in its TMPDIR.
run() {
    STATUS=0
    local tmp="$WORKDIR/tmp"
    rm -rf "$tmp" && mkdir "$tmp"
    OUT="$(cd "$REPO" && PATH="$STUB_BIN:$PATH" TMPDIR="$tmp" GATES_FAIL="$1" timeout 60 ./scripts/gates.sh --check 2>&1)" || STATUS=$?
    if [[ -n "$(ls -A "$tmp")" ]]; then
        fail "GATES_FAIL='$1': the run left files in its TMPDIR" "$(ls -A "$tmp")"
    fi
}

# Every background check ran and printed, in launch order.
assert_all_printed() {
    local label="$1" got want
    got="$(grep -oE '^ran [A-Za-z0-9_.-]+\.sh$' <<<"$OUT" | sed 's/^ran //' | grep -Fxf <(printf '%s\n' "${BG[@]##*/}") || true)"
    want="$(printf '%s\n' "${BG[@]##*/}")"
    [[ "$got" = "$want" ]] || fail "$label: background output missing or out of order" "$OUT"
}

run ""
((STATUS == 0)) || fail "all stubs pass, gates exited $STATUS" "$OUT"
assert_all_printed "all pass"
grep -q '^ran check-spacetime-module.sh$' <<<"$OUT" || fail "all pass: the module check did not run" "$OUT"
grep -q '^ran check-spacetime-bindings.sh$' <<<"$OUT" || fail "all pass: the bindings lint did not run" "$OUT"

run "check-spacetime-bindings.sh"
((STATUS != 0)) || fail "the bindings lint fails, gates exited 0" "$OUT"

MIDDLE="$(basename "${BG[${#BG[@]} / 2]}")"
for culprits in "$MIDDLE" "$FIRST $LAST"; do
    run "$culprits"
    ((STATUS != 0)) || fail "$culprits fail, gates exited 0" "$OUT"
    assert_all_printed "$culprits fail"
    summary="$(sed -n '/these shell checks failed/,$p' <<<"$OUT")"
    for culprit in $culprits; do
        grep -qx "  $culprit" <<<"$summary" || fail "$culprits fail: the summary does not name $culprit" "$OUT"
    done
    if grep -q '^ran check-spacetime-module.sh$' <<<"$OUT"; then
        fail "$culprits fail: the module check still ran" "$OUT"
    fi
done

run "cargo-clippy"
((STATUS != 0)) || fail "clippy fails, gates exited 0" "$OUT"

if ((failures > 0)); then
    echo "test-gates: $failures failure(s)" >&2
    exit 1
fi
echo "test-gates: all cases pass"
