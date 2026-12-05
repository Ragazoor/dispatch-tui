#!/usr/bin/env bash
# Reject a conformance test that replays a create on the in-memory twin without
# first aligning the twin to the real store's id, or that asserts the two hand
# out the same generated id.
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
# tests/memory_caller_conformance/*.rs:
# - an `assert_eq!` / `assert_ne!` statement (up to its `;`) whose message says
#   `same ... id`, `generated ... id` or `hand out`, or that holds a create of a
#   kind the twin cannot align (`create_work_package*`), unless it carries
#   `// allow-cross-store-id: <why>`;
# - within one fn, a task (`create_task`, `create_task_signalled`), epic or
#   learning create that follows another of its kind with no
#   `align_next_<kind>_id` between them, whatever the receivers are named and
#   however the call is wrapped. Creates pair up: the first makes the real id,
#   the align, then the twin's create. A create whose statement expects a
#   refusal (`expect_err`, `is_err()`, `unwrap_err`) makes no id and is not
#   counted, and a commented-out align aligns nothing. A twin create that
#   keeps its own id on purpose carries
#   `// allow-unaligned-create: <why>` in or just above its statement.
#
# Limits, accepted: a scan of the text, so an align that sets the wrong id, or
# a refusal checked some other way, is not seen, nor an id a batch write such as
# `ingest_feed` makes, read back from each side's rows (99805: a feed task's
# id, `TaskId(4099)` vs `TaskId(5)`). Review catches those.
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
        sub line_at { 1 + (substr($_, 0, $_[0]) =~ tr/\n//) }
        # By message: an assertion that says it compares generated ids.
        while (/(assert_(?:eq|ne)!\s*\((?:[^;]*?))(;)/sg) {
            my ($stmt, $start) = ($1, $-[1]);
            next if $stmt =~ /allow-cross-store-id:/;
            my $by_message = $stmt =~ /"[^"]*(?:\bsame\b[^"]*\bid\b|\bgenerated\b[^"]*\bid\b|hand out)[^"]*"/i;
            # A kind the twin cannot align (work packages) never compares ids.
            my $unalignable = grep { !/^(?:task|task_signalled|epic|learning)$/ }
                $stmt =~ /\.\s*create_(\w+)\s*\(/g;
            next unless $by_message || $unalignable;
            print line_at($start), "\tcompares a real and a twin generated id\n";
        }
        # The order scan reads code only: a commented-out align aligns nothing.
        # Blanked, not removed, so offsets still match the source.
        (my $code = $_) =~ s{//[^\n]*}{" " x length($&)}ge;
        # By order: per kind, each create that makes an id waits for an
        # align_next_<kind>_id before the next one, which is its twin.
        my %kind = (task => "task", task_signalled => "task", epic => "epic", learning => "learning");
        my %waiting;
        while ($code =~ /(\bfn\s+\w+)|\.\s*create_(task_signalled|task|epic|learning)\s*\(|align_next_(task|epic|learning)_id\s*\(/g) {
            my $at = $-[0];
            if (defined $1) { %waiting = (); next; }
            if (defined $3) { $waiting{$3} = "aligned"; next; }
            my $k = $kind{$2};
            my $rest = substr($code, $at);
            my ($stmt) = $rest =~ /^([^;]*)/;
            next if $stmt =~ /expect_err|is_err\(\)|unwrap_err/;
            my $from = 0;
            for my $c (";", "{", "}") {
                my $i = rindex($_, $c, $at - 1);
                $from = $i + 1 if $i + 1 > $from;
            }
            my $lead = substr($_, $from, $at - $from);
            my ($whole) = substr($_, $at) =~ /^([^;]*)/;
            my $allowed = ($lead . $whole) =~ /allow-unaligned-create:/;
            my $w = $waiting{$k} // "";
            if ($w eq "aligned") {
                delete $waiting{$k};
            } elsif ($w ne "") {
                print line_at($at), "\ta $k create follows the one on line $w with no align_next_${k}_id between\n"
                    unless $allowed;
                delete $waiting{$k};
            } else {
                $waiting{$k} = line_at($at);
            }
        }' "$f")"
    if [[ -n "$hits" ]]; then
        while IFS=$'\t' read -r line why; do
            echo "$f:$line: $why" >&2
        done <<<"$hits"
        found=1
    fi
done

if [[ "$found" == 1 ]]; then
    echo "The real store's ids jump; align the twin to the real id instead (see this script's header)." >&2
    exit 1
fi
