#!/usr/bin/env bash
# Fail on a plain tmux window or pane kill outside the functions that may make
# one. A task window is killed through dispatch::kill_task_window (or
# kill_task_window_if_present), which spare the user's shell in a split
# leftover window. See "Leftover window" in docs/specs/split-pane.allium.
#
# A kill is a call of tmux::kill_window, kill_window_if_present,
# kill_window_at (any kill_window* call) or kill_pane, or a raw "kill-window"
# or "kill-pane" argument. Each one is charged to the fn it sits in, as
# path::fn; a function definition line is not a kill.
#
# Test code is out of scope: test files (tests.rs, tests/, *_tests.rs) and the
# item a #[cfg(test)] marks. Comment lines are skipped.
#
# The functions that may kill are listed in scripts/task-window-kills.allow,
# one "path::fn  reason" per line. An unlisted kill fails, and so does a listed
# function that no longer makes one, so the list cannot rot.
#
# Behaviour is pinned by scripts/test-check-task-window-kills.sh.
# Usage: check-task-window-kills.sh [root]   (root defaults to the repo)
set -euo pipefail
root="${1:-$(cd "$(dirname "$0")/.." && pwd)}"
cd "$root"
ALLOW=scripts/task-window-kills.allow

files=()
while IFS= read -r f; do
    case "$f" in */tests.rs | */tests/* | *_tests.rs) continue ;; esac
    files+=("$f")
done < <(find src -name '*.rs' -type f 2>/dev/null | sort)

hits=$(
    [ "${#files[@]}" -eq 0 ] || awk '
        FNR == 1 { fn = ""; armed = 0; skipping = 0 }
        # The item after #[cfg(test)]: a braced block, or a statement up to ;.
        function skip_line(l,    t, o, c) {
            t = l
            gsub(/"([^"\\]|\\.)*"/, "\"\"", t)
            o = gsub(/[{]/, "{", t)
            c = gsub(/[}]/, "}", t)
            if (o > 0) braced = 1
            depth += o - c
            if (depth <= 0 && (braced || t ~ /;[ \t]*$/)) skipping = 0
        }
        skipping { skip_line($0); next }
        /^[ \t]*#\[cfg\(test\)\]/ { armed = 1; next }
        armed && /^[ \t]*(#\[.*)?$/ { next }
        armed { armed = 0; skipping = 1; depth = 0; braced = 0; skip_line($0); next }
        /^[ \t]*\/\// { next }
        match($0, /(^|[^A-Za-z0-9_])fn[ \t]+[A-Za-z0-9_]+/) {
            s = substr($0, RSTART, RLENGTH)
            sub(/^.*fn[ \t]+/, "", s)
            fn = s
        }
        /(^|[^A-Za-z0-9_])(kill_window[A-Za-z0-9_]*|kill_pane)\(|"kill-(window|pane)"/ {
            if ($0 ~ /fn[ \t]+(kill_window[A-Za-z0-9_]*|kill_pane)\(/) next
            print FILENAME "::" (fn == "" ? "<top>" : fn)
        }
    ' "${files[@]}" | sort -u
)

allowed=$(sed -e 's/#.*//' "$ALLOW" 2>/dev/null | awk 'NF { print $1 }' | sort -u || true)

unlisted=$(comm -23 <(printf '%s\n' "$hits") <(printf '%s\n' "$allowed") | sed '/^$/d')
stale=$(comm -13 <(printf '%s\n' "$hits") <(printf '%s\n' "$allowed") | sed '/^$/d')

if [ -n "$unlisted" ]; then
    echo "check-task-window-kills: plain tmux kill outside the allowed functions:" >&2
    echo "$unlisted" >&2
    echo "Kill a task window with dispatch::kill_task_window / kill_task_window_if_present, or list the function in $ALLOW as path::fn  reason." >&2
    exit 1
fi
if [ -n "$stale" ]; then
    echo "check-task-window-kills: listed functions that no longer kill:" >&2
    echo "$stale" >&2
    echo "Remove them from $ALLOW." >&2
    exit 1
fi
echo "check-task-window-kills: plain kills only where $ALLOW allows"
