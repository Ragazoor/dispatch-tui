#!/usr/bin/env bash
# check-spec-style.sh — reject what a machine can see of history in the specs.
#
# The specs in docs/specs/ say what the system does, in the present tense
# (core.allium, "How these specs are written"). Two signs of history are
# plain text, so this gate looks for them in every line of every spec:
#
#   task-number   a task or PR number: `#` and digits not glued to a word
#                 (`#123`, `(#123)`), so `owner/repo#42` passes.
#   history       a phrase that tells the past of the spec or the code:
#                 "used to", "formerly", "was/were/has been renamed".
#
# "no longer" is not checked: in these specs it nearly always describes
# runtime state ("a task that no longer exists"), which is fine. That rule is
# written in core.allium and left to review.
#
# A hit that is not history (an example in a search syntax, a quoted error
# message) is listed in scripts/spec-style.baseline as
# <file><TAB><rule><TAB><the line's text, trimmed>. No line number, so an edit
# elsewhere in the spec does not break an entry. Each entry covers one hit, so a
# pasted copy of a listed line needs its own entry. An entry that matches no hit
# fails, so a stale entry cannot absorb a new one.
#
# Behaviour is pinned by scripts/test-check-spec-style.sh.
#
# Run from the repo root:  ./scripts/check-spec-style.sh
set -euo pipefail

SPEC_DIR="docs/specs"
BASELINE="scripts/spec-style.baseline"

shopt -s nullglob
specs=("$SPEC_DIR"/*.allium)
shopt -u nullglob
if [ "${#specs[@]}" -eq 0 ]; then
    echo "check-spec-style: no $SPEC_DIR/*.allium files found; run from the repo root" >&2
    exit 1
fi

TASK_NUMBER='(^|[^[:alnum:]_/&-])#[0-9]+'
HISTORY='\b(used to|formerly|(was|were|has been|have been) renamed)\b'

# grep's matches, prefixed with the rule; its exit 1 (no match) passes, an
# unreadable spec (exit 2) fails the gate.
matches() {
    local rule="$1" pattern="$2" out status=0
    out="$(grep -nHiE -- "$pattern" "${specs[@]}")" || status=$?
    if [ "$status" -gt 1 ]; then
        echo "check-spec-style: grep failed (exit $status) on the specs" >&2
        exit 1
    fi
    [ -n "$out" ] && printf '%s\n' "$out" | sed "s/^/$rule:/"
    return 0
}
task_hits="$(matches task-number "$TASK_NUMBER")"
history_hits="$(matches history "$HISTORY")"

# Every hit as file<TAB>line<TAB>rule<TAB>text, the text trimmed.
hits="$(
    printf '%s\n%s\n' "$task_hits" "$history_hits" | sed '/^$/d' | awk '{
        rule = $0; sub(/:.*/, "", rule); rest = substr($0, length(rule) + 2)
        file = rest; sub(/:.*/, "", file); rest = substr(rest, length(file) + 2)
        line = rest; sub(/:.*/, "", line); text = substr(rest, length(line) + 2)
        gsub(/^[[:space:]]+|[[:space:]]+$/, "", text)
        print file "\t" line "\t" rule "\t" text
    }'
)"

baseline=""
if [ -f "$BASELINE" ]; then
    baseline="$(awk '!/^#/ && !/^[[:space:]]*$/' "$BASELINE")"
fi

# The baseline first (marked B), then the hits (marked H): a hit whose key is
# not in the baseline is unlisted; a baseline key no hit has is stale.
results="$(
    {
        printf '%s\n' "$baseline" | sed '/^$/d; s/^/B\t/'
        printf '%s\n' "$hits" | sed '/^$/d; s/^/H\t/'
    } | awk -F'\t' '
        $1 == "B" { key = $2 "\t" $3 "\t" $4; listed[key]++; next }
        {
            key = $2 "\t" $4 "\t" $5
            if (++seen[key] > listed[key]) print "U\t" $2 ":" $3 "  " $4 "  " $5 "\t" key
        }
        END { for (key in listed) if (listed[key] > seen[key]) print "S\t" key }
    '
)"

status=0
unlisted="$(printf '%s\n' "$results" | awk -F'\t' '$1 == "U" { print "  " $2 }')"
if [ -n "$unlisted" ]; then
    echo "check-spec-style: history in the specs:" >&2
    printf '%s\n' "$unlisted" >&2
    cat >&2 <<MSG
Rewrite the passage in the present tense: say what the system does, not what
it did or which task changed it (core.allium, "How these specs are written").
Only when the hit is not history (an example of a search syntax, a quoted
message), add these lines (tab-separated) to $BASELINE:
MSG
    printf '%s\n' "$results" | awk -F'\t' '$1 == "U" { print $3 "\t" $4 "\t" $5 }' >&2
    status=1
fi

stale="$(printf '%s\n' "$results" | awk -F'\t' '$1 == "S" { print "  " $2 "\t" $3 "\t" $4 }')"
if [ -n "$stale" ]; then
    [ "$status" -ne 0 ] && echo >&2
    echo "check-spec-style: $BASELINE lists lines no spec holds any more; remove them:" >&2
    printf '%s\n' "$stale" >&2
    status=1
fi

if [ "$status" -ne 0 ]; then
    exit "$status"
fi

count="$(printf '%s\n' "$baseline" | awk 'NF { n++ } END { print n + 0 }')"
echo "check-spec-style: ${#specs[@]} specs, $count baselined hits, no history"
