#!/usr/bin/env bash
# test-check-warn-heads.sh — behavioural test for scripts/check-warn-heads.sh.
#
# Hermetic: every assertion runs against a temp fixture repo. Checking this
# repo's own sources is check-warn-heads.sh's own job, run as its own gate step.
#
# Run from the repo root:  bash scripts/test-check-warn-heads.sh
# Exits 0 on success, non-zero with a diagnostic on each failed assertion.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
CHECKER="$SCRIPT_DIR/check-warn-heads.sh"

WORKDIR="$(mktemp -d)"
trap 'rm -rf "$WORKDIR"' EXIT

failures=0

# $1 expected exit status, $2 path relative to the repo root, $3 file body,
# $4 assertion label.
expect() {
    local want="$1" relpath="$2" body="$3" label="$4"

    rm -rf "${WORKDIR:?}/src"
    mkdir -p "$WORKDIR/src" "$WORKDIR/$(dirname "$relpath")"
    printf 'fn base() {}\n' >"$WORKDIR/src/base.rs"
    printf '%s\n' "$body" >"$WORKDIR/$relpath"

    local got=0
    local out
    out="$(cd "$WORKDIR" && bash "$CHECKER" 2>&1)" || got=$?

    if [[ "$got" != "$want" ]]; then
        echo "FAIL: $label" >&2
        echo "  expected exit $want, got $got" >&2
        echo "  output: $out" >&2
        failures=$((failures + 1))
    fi
}

expect 0 src/a.rs 'fn f() {
    tracing::warn!("could not check a window: {name}: {e}");
}' 'a value after the first colon passes'

expect 1 src/a.rs 'fn f() {
    tracing::warn!("could not check {name}: {e}");
}' 'a value before the first colon fails'

expect 1 src/a.rs 'fn f() {
    tracing::error!("xdg-open exited with {status} for {url}");
}' 'a value in a message with no colon fails'

expect 1 src/a.rs 'fn f() {
    warn!("could not check {name}: {e}");
}' 'a bare warn! is checked too'

expect 1 src/a.rs 'fn f() {
    tracing::warn!(
        "not closing the window in {session}: {e:#}"
    );
}' 'a format string on the line after the macro is checked'

expect 1 src/a.rs 'fn f() {
    tracing::warn!("{} had mode {mode:o}", path.display());
}' 'a positional placeholder before the colon fails'

expect 0 src/a.rs 'fn f() {
    tracing::warn!("cannot check the mode: {} {mode:o}", path.display());
}' 'a format spec inside a placeholder after the colon passes'

expect 0 src/a.rs 'fn f() {
    tracing::warn!(window = %w, error = %e, "failed to restore @dispatch_dir");
}' 'structured fields before a static message pass'

expect 1 src/a.rs 'fn f() {
    tracing::warn!(window = %w, "failed to restore {dir}");
}' 'structured fields before a varying message fail'

expect 1 src/a.rs 'fn f() {
    tracing::warn!(error = %format!("{e:#}"), path = %p.display(), "failed on {name}");
}' 'fields holding calls before a varying message fail'

expect 1 src/a.rs 'fn f() {
    tracing::warn!(
        ?args,
        target: "usage",
        "dropped {kind}"
    );
}' 'a target and a debug sigil before a varying message fail'

expect 0 src/a.rs 'fn f() {
    tracing::warn!(target: "usage", ?args, "dropped a usage event");
}' 'a target string is not taken for the message'

expect 0 src/a.rs 'fn f() {
    tracing::warn!("literal {{braces}} are not values");
}' 'escaped braces are not values'

expect 0 src/a.rs 'fn f() {
    tracing::info!("chose {name}");
    tracing::debug!("chose {name}");
}' 'info! and debug! are not checked'

expect 0 src/a.rs 'fn f() {
    // allow-warn-head: the pid collapses to N in the feed head
    tracing::warn!("kill of group {pid} timed out");
}' 'an allow marker on the line above passes'

expect 0 src/a.rs 'fn f() {
    tracing::warn!("kill of group {pid} timed out"); // allow-warn-head: pid is N
}' 'an allow marker on the macro line passes'

expect 0 src/a.rs '#[cfg(test)]
mod tests {
    fn t() {
        tracing::warn!("in a test {x}");
    }
}' 'an inline test module is not checked'

expect 0 src/thing/tests.rs 'fn t() {
    tracing::warn!("in a test {x}");
}' 'a test file is not checked'

expect 1 src/a.rs 'fn f() {
    tracing::warn!(r#"could not check {name}: {e}"#);
}' 'a raw string message is checked'

expect 1 src/a.rs 'fn f() {
    tracing::warn!(r"could not check {name}: {e}");
}' 'a raw string without hashes is checked'

expect 0 src/a.rs 'fn f() {
    tracing::warn!(r#"could not read a "quoted" file: {path}"#);
}' 'a raw string holding quotes, with a static head, passes'

expect 1 src/a.rs 'fn f() {
    tracing::warn!{"could not check {name}: {e}"};
}' 'a warn! with braces is checked'

expect 1 src/a.rs 'fn f() {
    tracing::error![
        "could not check {name}: {e}"
    ];
}' 'an error! with brackets is checked'

expect 1 src/a.rs 'fn f() {
    tracing::warn!(concat!("could not check ", "{name}: {e}"));
}' 'a concat! message is checked'

expect 0 src/a.rs 'fn f() {
    tracing::warn!(concat!("could not check a window", ": {name}"));
}' 'a concat! message with a static head passes'

# A src/ that holds only test files scans nothing, and fails.
rm -rf "${WORKDIR:?}/src"
mkdir -p "$WORKDIR/src/thing"
printf 'fn t() {}\n' >"$WORKDIR/src/thing/tests.rs"
if (cd "$WORKDIR" && bash "$CHECKER" >/dev/null 2>&1); then
    echo "FAIL: a src/ of test files only passed" >&2
    failures=$((failures + 1))
fi

# A scan that cannot read its directory fails rather than passing.
rm -rf "${WORKDIR:?}/src"
if (cd "$WORKDIR" && bash "$CHECKER" >/dev/null 2>&1); then
    echo "FAIL: a tree without src/ passed" >&2
    failures=$((failures + 1))
fi

# A src/ with no .rs file to scan fails too: nothing was checked.
mkdir -p "$WORKDIR/src"
printf 'not rust\n' >"$WORKDIR/src/notes.txt"
if (cd "$WORKDIR" && bash "$CHECKER" >/dev/null 2>&1); then
    echo "FAIL: a src/ with no .rs file passed" >&2
    failures=$((failures + 1))
fi

if ((failures > 0)); then
    echo "test-check-warn-heads: $failures assertion(s) failed" >&2
    exit 1
fi

echo "test-check-warn-heads: all assertions passed"
