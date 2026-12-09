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
# The macro may take (), [] or {}, and its message may be a plain or raw
# string literal or a concat! of literals.
#
# Test code is skipped: files under a tests/ directory, tests.rs, *_tests.rs,
# and inline "#[cfg(test)] mod <name> {" blocks up to their column-0 "}". A
# src/ with no other .rs file fails, since nothing was scanned.
#
# Behaviour is pinned by scripts/test-check-warn-heads.sh.
#
# Run from the repo root. Exits non-zero if any message head carries a value.
set -euo pipefail

[ -d src ] || { echo "check-warn-heads: no src/ directory; run from the repo root" >&2; exit 1; }
files=()
while IFS= read -r f; do
    case "$f" in */tests/* | */tests.rs | *_tests.rs) continue ;; esac
    files+=("$f")
done < <(find src -name '*.rs' -type f | sort)
if [ "${#files[@]}" -eq 0 ]; then
    echo "check-warn-heads: no non-test .rs file under src/; nothing was scanned" >&2
    exit 1
fi

hits=$(perl -e '
use strict; use warnings;
# A string literal at the start of $_[0]: "…" or r#"…"#, with any number of #.
sub literal { $_[0] =~ /^("(?:[^"\\]|\\.)*"|r(#*)".*?"\2)/s ? $1 : undef }
# The text a literal holds.
sub body { my $l = shift; $l =~ /^r(#*)"(.*)"\1$/s ? $2 : substr($l, 1, -1) }
for my $f (@ARGV) {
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
    while ($src =~ /\b(?:warn|error)!\s*[([{]/g) {
        my $start = $-[0];
        my $i = pos($src);
        # Split the arguments at top-level commas, skipping string literals.
        my ($depth, $arg, @args) = (1, "");
        while ($i < length($src) && $depth > 0) {
            my $c = substr($src, $i, 1);
            if (($c eq "\"" || $c eq "r") && substr($src, $i - 1, 1) !~ /[A-Za-z0-9_]/) {
                if (defined(my $lit = literal(substr($src, $i)))) {
                    $arg .= $lit;
                    $i += length($lit);
                    next;
                }
                last if $c eq "\"";
            }
            if ($c =~ /[([{]/) { $depth++ }
            elsif ($c =~ /[)\]}]/) { $depth--; last if $depth == 0 }
            elsif ($c eq "," && $depth == 1) { push @args, $arg; $arg = ""; $i++; next }
            $arg .= $c;
            $i++;
        }
        push @args, $arg;
        my $msg;
        for my $a (@args) {
            (my $t = $a) =~ s/^\s+|\s+$//g;
            # A concat! of literals reads as the literals joined.
            if ($t =~ /^concat!\s*[([{](.*)[)\]}]$/s) {
                my ($rest, $joined) = ($1, "");
                while (1) {
                    $rest =~ s/^[\s,]+//;
                    my $lit = literal($rest);
                    last unless defined $lit;
                    $joined .= body($lit);
                    $rest = substr($rest, length $lit);
                }
                $t = "\"$joined\"" if $rest eq "";
            }
            my $lit = literal($t);
            if (defined $lit && $lit eq $t) { $msg = body($lit); last }
        }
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
' "${files[@]}")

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
