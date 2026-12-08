#!/usr/bin/env bash
# Fail on a new `|| true` (or `|| :`, `|| exit 0`, `|| echo`) or `2>/dev/null`
# (or `&>/dev/null`, `>/dev/null 2>&1`) in the repo's own shell scripts.
#
# Each one turns a failing step into a silent pass: a gate that cannot read
# its input reports success, a feed that cannot parse its listing reports
# nothing missing. Where one is right (a grep whose exit 1 means "no match", a
# probe whose failure is handled on the next line), it is listed with its
# reason in scripts/shell-fallbacks.allow as
# <path><TAB><the line's text, trimmed><TAB><why>. No line number, so an edit
# elsewhere in the file does not break an entry; each entry covers one line,
# so a pasted copy needs its own. An entry no line matches fails, and so does
# one with no reason.
#
# Scanned: scripts/**/*.sh other than the self-tests (test-*.sh, whose
# `|| true` captures the output of a run they expect to fail),
# plugin/hooks/scripts/* and .githooks/*. Comment lines are skipped.
#
# Behaviour is pinned by scripts/test-check-shell-fallbacks.sh.
# Usage: check-shell-fallbacks.sh [root]   (root defaults to the repo)
set -euo pipefail
root="${1:-$(cd "$(dirname "$0")/.." && pwd)}"
cd "$root"
ALLOW=scripts/shell-fallbacks.allow

[ -d scripts ] || { echo "check-shell-fallbacks: no scripts/ under $root" >&2; exit 1; }
[ -f "$ALLOW" ] || { echo "check-shell-fallbacks: no $ALLOW under $root" >&2; exit 1; }

files=()
while IFS= read -r f; do
    case "$f" in */test-*.sh) continue ;; esac
    files+=("$f")
done < <(find scripts -name '*.sh' -type f | sort)
shopt -s nullglob
for f in plugin/hooks/scripts/* .githooks/*; do
    [ -f "$f" ] && files+=("$f")
done
shopt -u nullglob
if [ "${#files[@]}" -eq 0 ]; then
    echo "check-shell-fallbacks: no script to scan under $root" >&2
    exit 1
fi

# One line per fallback: path<TAB>line<TAB>text.
hits="$(awk '
    /^[ \t]*#/ { next }
    # A test that ends the script early is control flow, not a hidden failure.
    /^[ \t]*\[\[? [^|]*\]\]?[ \t]*\|\|[ \t]*exit[ \t]+0[ \t]*$/ { next }
    /\|\|[ \t]*(true|:|echo)([^A-Za-z0-9_]|$)|\|\|[ \t]*exit[ \t]+0([^0-9]|$)|(2|&)>[ \t]*\/dev\/null|>[ \t]*\/dev\/null[ \t]+2>&1/ {
        text = $0
        gsub(/^[ \t]+|[ \t]+$/, "", text)
        print FILENAME "\t" FNR "\t" text
    }
' "${files[@]}")"

entries="$(awk '!/^#/ && !/^[[:space:]]*$/' "$ALLOW")"

no_reason="$(printf '%s\n' "$entries" | awk -F'\t' 'NF && $3 !~ /[^[:space:]]/')"
if [ -n "$no_reason" ]; then
    echo "check-shell-fallbacks: $ALLOW entries without a reason (path<TAB>line<TAB>why):" >&2
    printf '%s\n' "$no_reason" >&2
    exit 1
fi

results="$(
    {
        printf '%s\n' "$entries" | sed '/^$/d; s/^/A\t/'
        printf '%s\n' "$hits" | sed '/^$/d; s/^/H\t/'
    } | awk -F'\t' '
        $1 == "A" { key = $2 "\t" $3; listed[key]++; next }
        {
            key = $2 "\t" $4
            if (++seen[key] > listed[key]) print "U\t" $2 ":" $3 ": " $4
        }
        END { for (key in listed) if (listed[key] > seen[key]) print "S\t" key }
    '
)"

status=0
unlisted="$(printf '%s\n' "$results" | awk -F'\t' '$1 == "U" { print "  " $2 }')"
if [ -n "$unlisted" ]; then
    echo "check-shell-fallbacks: a step whose failure is hidden:" >&2
    printf '%s\n' "$unlisted" >&2
    echo "Let it fail, or handle its failure (accept only grep's exit 1, report and exit)." >&2
    echo "If hiding it is right, list it in $ALLOW as path<TAB>line<TAB>why." >&2
    status=1
fi
stale="$(printf '%s\n' "$results" | awk -F'\t' '$1 == "S" { print "  " $2 "\t" $3 }')"
if [ -n "$stale" ]; then
    echo "check-shell-fallbacks: $ALLOW lists lines no script holds any more; remove them:" >&2
    printf '%s\n' "$stale" >&2
    status=1
fi
[ "$status" -eq 0 ] || exit "$status"
echo "check-shell-fallbacks: every hidden failure in ${#files[@]} scripts is listed in $ALLOW"
