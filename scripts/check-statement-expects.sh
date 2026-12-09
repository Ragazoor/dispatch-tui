#!/usr/bin/env bash
# Fail on an #[expect] for clippy::disallowed_methods or
# clippy::let_underscore_must_use that sits on a fn, impl, mod or trait, or an
# inner #![expect] for one of them, in non-test src/.
#
# One such expect switches the lint off for every call in its scope, so a
# second banned call there (a child wait, another .ok()) goes unseen. Put the
# expect on the statement, the tail expression, the match arm or the struct
# field that makes the call, with its reason, as "Lint exemptions" in
# docs/conventions.md says.
#
# Test code is out of scope: test files (tests.rs, tests/, *_tests.rs) and a
# module a #[cfg(test)] marks. A src/ with no other .rs file fails, since
# nothing was scanned.
#
# Behaviour is pinned by scripts/test-check-statement-expects.sh.
# Run from the repo root.
set -euo pipefail

[ -d src ] || { echo "check-statement-expects: no src/ directory; run from the repo root" >&2; exit 1; }
files=()
while IFS= read -r f; do
    case "$f" in */tests/* | */tests.rs | *_tests.rs) continue ;; esac
    files+=("$f")
done < <(find src -name '*.rs' -type f | sort)
if [ "${#files[@]}" -eq 0 ]; then
    echo "check-statement-expects: no non-test .rs file under src/; nothing was scanned" >&2
    exit 1
fi

hits=$(perl -e '
use strict; use warnings;
# The offset just past the bracket that closes the one at $open.
sub close_of {
    my ($s, $open) = @_;
    my ($i, $depth) = ($open, 0);
    while ($i < length $s) {
        my $c = substr($s, $i, 1);
        if ($c eq "\"") {
            substr($s, $i) =~ /^("(?:[^"\\]|\\.)*")/s or return length $s;
            $i += length $1;
            next;
        }
        $depth++ if $c =~ /[([{]/;
        $depth-- if $c =~ /[)\]}]/;
        $i++;
        return $i if $depth == 0;
    }
    return length $s;
}
my $lints = qr/clippy::(?:disallowed_methods|let_underscore_must_use)\b/;
my $item = qr/(?:pub(?:\([^)]*\))?\s+)?(?:(?:const|async|unsafe|default)\s+)*(?:extern\s+"[^"]*"\s+)?(?:fn|impl|mod|trait)\b/;
for my $f (@ARGV) {
    open my $fh, "<", $f or die "check-statement-expects: cannot read $f\n";
    my $src = do { local $/; <$fh> };
    close $fh;
    # Blank each module a #[cfg(test)] marks, keeping line numbers.
    while ($src =~ /#\[cfg\(test\)\](?:\s*#\[[^\]]*\])*\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+\w+\s*\{/sg) {
        my ($from, $open) = ($-[0], pos($src) - 1);
        my $to = close_of($src, $open);
        (my $blank = substr($src, $from, $to - $from)) =~ s/[^\n]//g;
        substr($src, $from, $to - $from) = $blank;
        pos($src) = $from + length $blank;
    }
    while ($src =~ /#(!?)\[expect\(/g) {
        my ($at, $inner) = ($-[0], $1);
        my $end = close_of($src, $at + length($inner) + 1);
        pos($src) = $end;
        next unless substr($src, $at, $end - $at) =~ $lints;
        my $line = 1 + (substr($src, 0, $at) =~ tr/\n//);
        if ($inner) { print "$f:$line: a module-wide expect\n"; next }
        my $rest = substr($src, $end);
        $rest =~ s/^\]//;
        # Skip the attributes, doc comments and comments stacked with it.
        while ($rest =~ s{^\s*//[^\n]*\n}{}s || $rest =~ /^\s*#\[/) {
            if ($rest =~ /^(\s*)#\[/) {
                my $close = close_of($rest, length($1) + 1);
                $rest = substr($rest, $close);
                $rest =~ s/^\]//;
            }
        }
        if ($rest =~ /^\s*($item[^\n{;]*)/) { print "$f:$line: on $1\n" }
    }
}
' "${files[@]}")

if [ -n "$hits" ]; then
    echo "check-statement-expects: an expect for a banned call covers a whole item:" >&2
    printf '%s\n' "$hits" >&2
    echo "Move it onto the statement, tail expression, match arm or field that makes the call." >&2
    exit 1
fi
echo "check-statement-expects: every disallowed_methods and let_underscore_must_use expect sits on what it covers"
