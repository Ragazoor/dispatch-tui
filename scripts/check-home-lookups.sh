#!/usr/bin/env bash
# Fail on a $HOME lookup in src/ outside the functions that may make one.
#
# A path resolved from $HOME where it is used has no seam a test can redirect:
# the test reaches the operator's real files, succeeds, and reports nothing.
# Startup once rewrote the operator's own Claude settings on every full test
# run this way. Resolve the home directory once at the entry point and pass
# the result inward (docs/conventions.md, "Test-injectable paths").
#
# A lookup is a read of the HOME variable (env::var("HOME"),
# env::var_os("HOME")), a home_dir( call (setup::home_dir, dirs::home_dir,
# std::env::home_dir), or a call of a resolver built on them
# (default_data_dir, claude_dir, user_global_config_path). Each one is charged
# to the fn it sits in, as path::fn. A function that calls another listed
# function under a different name is not followed.
#
# Test code is out of scope: test files (tests.rs, tests/, *_tests.rs) and the
# item a #[cfg(test)] marks. Comment lines are skipped.
#
# The functions that may look up $HOME are listed in scripts/home-lookups.allow,
# one "path::fn  reason" per line. An unlisted lookup fails, and so does a
# listed function that no longer makes one, so the list cannot rot.
#
# Behaviour is pinned by scripts/test-check-home-lookups.sh.
# Usage: check-home-lookups.sh [root]   (root defaults to the repo)
set -euo pipefail
root="${1:-$(cd "$(dirname "$0")/.." && pwd)}"
cd "$root"
ALLOW=scripts/home-lookups.allow

# The resolvers built on $HOME: calling one is a lookup too.
RESOLVERS='home_dir|default_data_dir|claude_dir|user_global_config_path'

files=()
while IFS= read -r f; do
    case "$f" in */tests.rs | */tests/* | *_tests.rs) continue ;; esac
    files+=("$f")
done < <(find src -name '*.rs' -type f 2>/dev/null | sort)

hits=$(
    [ "${#files[@]}" -eq 0 ] || awk -v resolvers="$RESOLVERS" '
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
        $0 ~ ("var(_os)?\\(\"HOME\"\\)|(^|[^A-Za-z0-9_])(" resolvers ")\\(") {
            if ($0 ~ ("fn[ \t]+(" resolvers ")\\(")) next
            print FILENAME "::" (fn == "" ? "<top>" : fn)
        }
    ' "${files[@]}" | sort -u
)

allowed=$(sed -e 's/#.*//' "$ALLOW" 2>/dev/null | awk 'NF { print $1 }' | sort -u || true)

unlisted=$(comm -23 <(printf '%s\n' "$hits") <(printf '%s\n' "$allowed") | sed '/^$/d')
stale=$(comm -13 <(printf '%s\n' "$hits") <(printf '%s\n' "$allowed") | sed '/^$/d')

if [ -n "$unlisted" ]; then
    echo "check-home-lookups: \$HOME looked up outside the entry points:" >&2
    echo "$unlisted" >&2
    echo "Resolve it at the entry point and pass the path inward, or list the function in $ALLOW as path::fn  reason." >&2
    exit 1
fi
if [ -n "$stale" ]; then
    echo "check-home-lookups: listed functions that no longer look up \$HOME:" >&2
    echo "$stale" >&2
    echo "Remove them from $ALLOW." >&2
    exit 1
fi
echo "check-home-lookups: \$HOME is looked up only where $ALLOW allows"
