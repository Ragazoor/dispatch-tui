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
# elsewhere in the spec does not break an entry. An entry that matches no hit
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

# One rule per line: name<TAB>extended regex (matched case-insensitively).
RULES="task-number	(^|[^[:alnum:]_/&-])#[0-9]+
history	\bused to\b
history	\bformerly\b
history	\b(was|were|has been|have been) renamed\b"

# Every hit as file<TAB>rule<TAB>trimmed text, and file:line for the report.
keys=""
report=""
while IFS=$'\t' read -r rule regex; do
    [ -z "$rule" ] && continue
    hits="$(grep -nHiE -- "$regex" "${specs[@]}" || true)"
    while IFS= read -r hit; do
        [ -z "$hit" ] && continue
        file="${hit%%:*}"
        rest="${hit#*:}"
        line="${rest%%:*}"
        text="${rest#*:}"
        text="${text#"${text%%[![:space:]]*}"}"
        text="${text%"${text##*[![:space:]]}"}"
        key="$file"$'\t'"$rule"$'\t'"$text"
        # One line can match two history phrases; count it once.
        if printf '%s' "$keys" | grep -qxF -- "$key"; then
            continue
        fi
        keys="${keys}${key}"$'\n'
        report="${report}${file}:${line}"$'\t'"${key}"$'\n'
    done <<EOF
$hits
EOF
done <<EOF
$RULES
EOF

baseline=""
if [ -f "$BASELINE" ]; then
    baseline="$(grep -v -e '^#' -e '^[[:space:]]*$' "$BASELINE" || true)"
fi

unlisted=""
unlisted_keys=""
while IFS=$'\t' read -r where file rule text; do
    [ -z "$where" ] && continue
    key="$file"$'\t'"$rule"$'\t'"$text"
    if ! printf '%s\n' "$baseline" | grep -qxF -- "$key"; then
        unlisted="${unlisted}  ${where}  ${rule}  ${text}"$'\n'
        unlisted_keys="${unlisted_keys}${key}"$'\n'
    fi
done <<EOF
$report
EOF

status=0
if [ -n "$unlisted" ]; then
    echo "check-spec-style: history in the specs:" >&2
    printf '%s' "$unlisted" >&2
    cat >&2 <<MSG
Rewrite the passage in the present tense: say what the system does, not what
it did or which task changed it (core.allium, "How these specs are written").
Only when the hit is not history (an example of a search syntax, a quoted
message), add these lines (tab-separated) to $BASELINE:
MSG
    printf '%s' "$unlisted_keys" >&2
    status=1
fi

stale=""
while IFS= read -r entry; do
    [ -z "$entry" ] && continue
    if ! printf '%s' "$keys" | grep -qxF -- "$entry"; then
        stale="${stale}  ${entry}"$'\n'
    fi
done <<EOF
$baseline
EOF
if [ -n "$stale" ]; then
    [ "$status" -ne 0 ] && echo >&2
    echo "check-spec-style: $BASELINE lists lines no spec holds any more; remove them:" >&2
    printf '%s' "$stale" >&2
    status=1
fi

if [ "$status" -ne 0 ]; then
    exit "$status"
fi

count="$(printf '%s' "$keys" | grep -c . || true)"
echo "check-spec-style: ${#specs[@]} specs, $count baselined hits, no history"
