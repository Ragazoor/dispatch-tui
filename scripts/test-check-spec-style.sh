#!/usr/bin/env bash
# test-check-spec-style.sh — behavioural test for scripts/check-spec-style.sh.
#
# Hermetic: each case runs the checker in a temp fixture repo holding one spec
# and a baseline. Checking this repo's own specs is check-spec-style.sh's own
# job, run as its own gate step.
#
# Run from the repo root:  bash scripts/test-check-spec-style.sh
# Exits 0 on success, non-zero with a diagnostic on the first failed assertion.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
CHECKER="$SCRIPT_DIR/check-spec-style.sh"

WORKDIR="$(mktemp -d)"
trap 'rm -rf "$WORKDIR"' EXIT

failures=0

# $1 expected exit, $2 label, $3 the spec's body, $4 the baseline's body.
# Optional $5: a string the combined output must contain.
expect() {
    local want="$1" label="$2" spec="$3" baseline="$4" needle="${5:-}"
    rm -rf "${WORKDIR:?}/docs" "${WORKDIR:?}/scripts"
    mkdir -p "$WORKDIR/docs/specs" "$WORKDIR/scripts"
    printf '%s\n' "$spec" >"$WORKDIR/docs/specs/a.allium"
    if [ -n "$baseline" ]; then
        printf '%s\n' "$baseline" >"$WORKDIR/scripts/spec-style.baseline"
    fi

    local got=0 out
    out="$(cd "$WORKDIR" && bash "$CHECKER" 2>&1)" || got=$?

    if [ "$got" != "$want" ]; then
        echo "FAIL: $label" >&2
        echo "  expected exit $want, got $got" >&2
        echo "  output: $out" >&2
        failures=$((failures + 1))
    elif [ -n "$needle" ] && ! printf '%s' "$out" | grep -qF -- "$needle"; then
        echo "FAIL: $label" >&2
        echo "  output lacks: $needle" >&2
        echo "  output: $out" >&2
        failures=$((failures + 1))
    fi
}

TAB=$'\t'

# --- Task numbers. -----------------------------------------------------------

expect 1 'a task number in a comment fails' \
    '-- The board keeps the order (task #4021).' ''

expect 1 'a bare number in parentheses fails' \
    '-- Ordered by id (#4021).' ''

expect 1 'a number at the start of a line fails' \
    '#4021 changed this.' ''

expect 1 'a number in a "was X until #N" passage fails' \
    '-- The limit was 10 until #4021.' ''

expect 0 'an issue reference glued to a repo name passes' \
    '-- Not credited (juxt/allium-tools#106).' ''

expect 0 'an id glued to a word passes' \
    '    external_id: String  -- e.g. "pr:acme/app#42"' ''

expect 0 'a bare # with no digit passes' \
    '-- A bare "#" matches nothing.' ''

# --- History phrases. --------------------------------------------------------

expect 1 '"used to" fails' \
    '-- The board used to poll every second.' ''

expect 1 '"Used to" fails whatever its case' \
    '-- Used to poll every second.' ''

expect 1 '"formerly" fails' \
    "-- The window (formerly the board's) closes." ''

expect 1 '"was renamed" fails' \
    '-- The tool was renamed to task_search.' ''

expect 1 '"has been renamed" fails' \
    '-- The field has been renamed.' ''

expect 0 '"refused to" is not "used to"' \
    '-- A call is refused too, and the board refused to start.' ''

expect 0 '"focused to" is not "used to"' \
    '-- Entry and exit both reset focused to true.' ''

expect 0 '"no longer" is not checked' \
    '-- A task that no longer exists matches no row.' ''

expect 0 'present-tense text passes' \
    '-- The board polls every second.' ''

# --- The baseline. -----------------------------------------------------------

expect 0 'a baselined hit passes' \
    '    -- e.g. "get_task was renamed: call task_search"' \
    "docs/specs/a.allium${TAB}history${TAB}-- e.g. \"get_task was renamed: call task_search\""

expect 0 'a baselined hit passes wherever it moves in the file' \
    "-- first line
-- second line
    -- e.g. \"get_task was renamed: call task_search\"" \
    "# a comment

docs/specs/a.allium${TAB}history${TAB}-- e.g. \"get_task was renamed: call task_search\""

expect 1 'a baseline entry for another rule does not cover the hit' \
    '-- e.g. "get_task was renamed: call task_search"' \
    "docs/specs/a.allium${TAB}task-number${TAB}-- e.g. \"get_task was renamed: call task_search\""

expect 1 'an unlisted hit fails and prints the line to add' \
    '-- The board keeps the order (task #4021).' '' \
    "docs/specs/a.allium${TAB}task-number${TAB}-- The board keeps the order (task #4021)."

expect 1 'an unlisted hit fails and names the file and line' \
    "-- fine
-- The board keeps the order (task #4021)." '' \
    'docs/specs/a.allium:2'

expect 1 'a stale baseline entry fails' \
    '-- The board polls every second.' \
    "docs/specs/a.allium${TAB}history${TAB}-- The board used to poll." \
    'remove them'

expect 0 'a line matching two history phrases needs one entry' \
    '-- It used to be formerly here.' \
    "docs/specs/a.allium${TAB}history${TAB}-- It used to be formerly here."

expect 1 'a pasted copy of a baselined line is not covered by its one entry' \
    '    -- e.g. "get_task was renamed: call task_search"
    -- e.g. "get_task was renamed: call task_search"' \
    "docs/specs/a.allium${TAB}history${TAB}-- e.g. \"get_task was renamed: call task_search\"" \
    'docs/specs/a.allium:2'

expect 0 'two copies with two entries pass' \
    '    -- e.g. "get_task was renamed: call task_search"
    -- e.g. "get_task was renamed: call task_search"' \
    "docs/specs/a.allium${TAB}history${TAB}-- e.g. \"get_task was renamed: call task_search\"
docs/specs/a.allium${TAB}history${TAB}-- e.g. \"get_task was renamed: call task_search\""

expect 1 'two entries for one copy leave one stale' \
    '    -- e.g. "get_task was renamed: call task_search"' \
    "docs/specs/a.allium${TAB}history${TAB}-- e.g. \"get_task was renamed: call task_search\"
docs/specs/a.allium${TAB}history${TAB}-- e.g. \"get_task was renamed: call task_search\"" \
    'remove them'

# --- An unreadable spec. ------------------------------------------------------

rm -rf "${WORKDIR:?}/docs" "${WORKDIR:?}/scripts"
mkdir -p "$WORKDIR/docs/specs"
printf -- '-- The board polls.\n' >"$WORKDIR/docs/specs/a.allium"
chmod 000 "$WORKDIR/docs/specs/a.allium"
if [ ! -r "$WORKDIR/docs/specs/a.allium" ]; then
    got=0
    out="$(cd "$WORKDIR" && bash "$CHECKER" 2>&1)" || got=$?
    if [ "$got" = 0 ]; then
        echo "FAIL: an unreadable spec passed: $out" >&2
        failures=$((failures + 1))
    fi
fi
chmod 644 "$WORKDIR/docs/specs/a.allium"

# --- No specs. ---------------------------------------------------------------

rm -rf "${WORKDIR:?}/docs" "${WORKDIR:?}/scripts"
got=0
out="$(cd "$WORKDIR" && bash "$CHECKER" 2>&1)" || got=$?
if [ "$got" != 1 ]; then
    echo "FAIL: no spec files fails (got exit $got): $out" >&2
    failures=$((failures + 1))
fi

if ((failures > 0)); then
    echo "test-check-spec-style: $failures assertion(s) failed" >&2
    exit 1
fi

echo "test-check-spec-style: all assertions passed"
