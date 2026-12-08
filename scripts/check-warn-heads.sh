#!/usr/bin/env bash
# Guard the head of every warn!/error! message in non-test src/.
#
# The log feed (scripts/fetch-log-warnings.sh) files one card per message
# head: the text before the first colon (or the first key= field), with digit
# runs collapsed to N. A value interpolated into the head, a window or session
# name, a URL, an exit status, gives each distinct value its own card. So the
# head must be static: no {placeholder} before the message's first literal
# colon, and none at all in a message that has no colon.
#
# Escape hatch: an "allow-warn-head: <why>" comment on the macro's line or the
# line directly above it, for a value the feed folds anyway (a number, which
# becomes N) or a message that is a whole error whose own head is static.
#
# Test code is skipped: files under a tests/ directory, tests.rs, *_tests.rs,
# and inline "#[cfg(test)] mod <name> {" blocks up to their column-0 "}".
#
# Behaviour is pinned by scripts/test-check-warn-heads.sh.
#
# Run from the repo root. Exits non-zero if any message head carries a value.
set -euo pipefail

[ -d src ] || { echo "check-warn-heads: no src/ directory; run from the repo root" >&2; exit 1; }
if [ -z "$(find src -name '*.rs' -type f -print -quit)" ]; then
    echo "check-warn-heads: no .rs file under src/; nothing was scanned" >&2
    exit 1
fi

hits=$(find src -name '*.rs' -type f -exec perl -e '
use strict; use warnings;
for my $f (@ARGV) {
    next if $f =~ m{(^|/)tests/} || $f =~ m{(^|/)([a-z0-9_]+_)?tests\.rs$};
    open my $fh, "<", $f or die "check-warn-heads: cannot read $f\n";
    my @lines = <$fh>;
    close $fh;
    # Blank inline test modules, keeping line numbers.
    my ($pending, $in_mod) = (0, 0);
    for my $l (@lines) {
        if ($in_mod) { $in_mod = 0 if $l =~ /^\}/; $l = "\n"; next }
        if ($l =~ /^#\[cfg\(test\)\]\s*$/) { $pending = 1; next }
        if ($pending) {
            $pending = 0;
            if ($l =~ /^(pub(\([a-z:]+\))?\s+)?mod [A-Za-z0-9_]+ \{\s*$/) { $in_mod = 1; $l = "\n"; next }
        }
    }
    my $src = join "", @lines;
    while ($src =~ /\b(?:warn|error)!\(/g) {
        my $start = $-[0];
        my $i = pos($src);
        # Split the arguments at top-level commas, skipping string literals.
        my ($depth, $arg, @args) = (1, "");
        while ($i < length($src) && $depth > 0) {
            my $c = substr($src, $i, 1);
            if ($c eq "\"") {
                substr($src, $i) =~ /^("(?:[^"\\]|\\.)*")/s or last;
                $arg .= $1;
                $i += length($1);
                next;
            }
            if ($c =~ /[([{]/) { $depth++ }
            elsif ($c =~ /[)\]}]/) { $depth--; last if $depth == 0 }
            elsif ($c eq "," && $depth == 1) { push @args, $arg; $arg = ""; $i++; next }
            $arg .= $c;
            $i++;
        }
        push @args, $arg;
        my ($msg) = map { /^\s*"((?:[^"\\]|\\.)*)"\s*$/s ? $1 : () } @args;
        next unless defined $msg;
        pos($src) = $i;
        my $line = 1 + (substr($src, 0, $start) =~ tr/\n//);
        my $from = $line > 1 ? $line - 2 : 0;
        next if join("", @lines[$from .. $line - 1]) =~ /allow-warn-head:/;
        (my $t = $msg) =~ s/\{\{|\}\}//g;
        my ($level, $head) = (0, $t);
        for my $k (0 .. length($t) - 1) {
            my $c = substr($t, $k, 1);
            if ($c eq "{") { $level++ }
            elsif ($c eq "}") { $level-- }
            elsif ($c eq ":" && $level == 0) { $head = substr($t, 0, $k); last }
        }
        $head =~ s/ [a-z_]+=.*//;
        print "$f:$line: \"$msg\"\n" if $head =~ /\{/;
    }
}
' {} +)

if [ -n "$hits" ]; then
    echo "check-warn-heads: a value in a warn!/error! message head:" >&2
    printf '%s\n' "$hits" >&2
    echo >&2
    echo "The log feed files one card per head (the text before the first colon)," >&2
    echo "so each value there files its own card. Move the values after a static" >&2
    echo "head and a colon, or add an 'allow-warn-head: <why>' comment on or" >&2
    echo "directly above the macro when the feed folds the value anyway." >&2
    exit 1
fi

echo "check-warn-heads: every warn!/error! head is static"
