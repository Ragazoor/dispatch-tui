#!/usr/bin/env bash
# Reject a conformance test that asserts the real store and the in-memory twin
# hand out the same generated id.
#
# The real store's auto-inc ids jump (a fresh block of 4096 after a restart or
# reallocation) while the twin's count 1, 2, 3, so such an assertion fails at
# random under load. It failed `main`'s verify on d00aab72 (task ids,
# `left: TaskId(4096)`, `right: TaskId(2)`); e6253a0a had already fixed the same
# class for work-package ids. Create through `create_task_both` /
# `create_epic_both` (tests/memory_caller_conformance.rs), or call the twin's
# `align_next_*_id` with the real id before replaying a create, and never compare
# the two ids.
#
# What it flags, in tests/memory_caller_conformance.rs or
# tests/memory_caller_conformance/*.rs, each an `assert_eq!` / `assert_ne!`
# statement (up to its `;`):
# - one whose message says `same ... id`, `generated ... id` or `hand out`;
# - one that holds a twin create's return (`.create_*(`) with no
#   `align_next_*_id` since the last real create (`real.create_*(`) above it.
# An assertion that needs one anyway carries `// allow-cross-store-id: <why>`
# inside the statement.
#
# Limits, accepted: a grep over the text, so an id comparison worded otherwise,
# or an align that sets the wrong id, is not seen. Review catches those.
#
# Run from the repo root. Exits 1 and lists each offending line.
set -euo pipefail

DIR=tests/memory_caller_conformance
[ -d "$DIR" ] || { echo "check-conformance-ids: no $DIR/; run from the repo root" >&2; exit 1; }
files=()
[[ -f "$DIR.rs" ]] && files+=("$DIR.rs")
found_files=$(find "$DIR" -name '*.rs' | sort)
[ -n "$found_files" ] && mapfile -t -O "${#files[@]}" files <<<"$found_files"
if [ "${#files[@]}" -eq 0 ]; then
    echo "check-conformance-ids: no conformance file under $DIR/; nothing was scanned" >&2
    exit 1
fi

found=0
for f in "${files[@]}"; do
    hits="$(perl -0777 -ne '
        while (/(assert_(?:eq|ne)!\s*\((?:[^;]*?))(;)/sg) {
            my ($stmt, $start) = ($1, $-[1]);
            next if $stmt =~ /allow-cross-store-id:/;
            my $by_message = $stmt =~ /"[^"]*(?:\bsame\b[^"]*\bid\b|\bgenerated\b[^"]*\bid\b|hand out)[^"]*"/i;
            my $unaligned = 0;
            if ($stmt =~ /\.create_\w+\(/) {
                my $before = substr($_, 0, $start);
                my ($real_at, $align_at) = (-1, -1);
                $real_at = $-[0] while $before =~ /\breal\.create_\w+\(/g;
                $align_at = $-[0] while $before =~ /align_next_\w+_id\(/g;
                $unaligned = $real_at >= 0 && $align_at < $real_at;
            }
            next unless $by_message || $unaligned;
            my $line = 1 + (substr($_, 0, $start) =~ tr/\n//);
            print "$line\n";
        }' "$f")"
    if [[ -n "$hits" ]]; then
        while IFS= read -r line; do
            echo "$f:$line: compares a real and a twin generated id without aligning the twin" >&2
        done <<<"$hits"
        found=1
    fi
done

if [[ "$found" == 1 ]]; then
    echo "The real store's ids jump; align the twin to the real id instead (see this script's header)." >&2
    exit 1
fi
