#!/usr/bin/env bash
# Self-test for check-shell-fallbacks.sh.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
check() { "$here/check-shell-fallbacks.sh" "$tmp" >/dev/null 2>&1; }
passes() { check || { echo "FAIL: $1 rejected" >&2; exit 1; }; }
fails() { if check; then echo "FAIL: $1 not caught" >&2; exit 1; fi; }
TAB=$'\t'

mkdir -p "$tmp/scripts" "$tmp/plugin/hooks/scripts" "$tmp/.githooks"
allow="$tmp/scripts/shell-fallbacks.allow"
printf '# header\n' >"$allow"
printf 'set -e\nls\n# a comment || true is not a step\n' >"$tmp/scripts/a.sh"
passes "a clean tree"

for line in 'x=$(grep foo f || true)' 'cmd 2>/dev/null' 'cmd 2> /dev/null' 'cmd || :' 'cmd &>/dev/null' \
    'cmd >/dev/null 2>&1' 'cmd > /dev/null 2>&1' 'cmd || exit 0' 'cmd || echo "it failed"'; do
    printf '%s\n' "$line" >"$tmp/scripts/b.sh"
    fails "'$line' in a gate script"
done
rm "$tmp/scripts/b.sh"

for line in 'cmd || return 0' 'cmd || continue' 'cmd || break' 'cmd >&/dev/null' 'cmd >& /dev/null' \
    'cmd 2>>/dev/null' 'cmd &>>/dev/null' 'set +e' 'set +eu' 'x; set +e'; do
    printf '%s\n' "$line" >"$tmp/scripts/b.sh"
    fails "'$line' in a gate script"
done
rm "$tmp/scripts/b.sh"

# A test that ends the script, the loop or the function early is control flow,
# but not when the test runs a command of its own.
printf '[ -n "$f" ] || continue\n[[ -f x ]] || return 0\n[ "$a" = b ] || break\necho x >&2\n' >"$tmp/scripts/e.sh"
passes "a test before || continue, || return 0 or || break, and a write to stderr"
for line in '[ "$(risky)" = a ] || exit 0' '[ "`risky`" = a ] || exit 0' \
    '[ -n "$f" ] && [ "$a" != b ] || continue' '[ -f x ]; risky ] || exit 0'; do
    printf '%s\n' "$line" >"$tmp/scripts/e.sh"
    fails "'$line'"
done
rm "$tmp/scripts/e.sh"

# A script under scripts/ without the .sh suffix is scanned by its shebang.
printf '#!/usr/bin/env bash\nrun || true\n' >"$tmp/scripts/tool"
fails "a shell script without .sh, found by its shebang"
printf '#!/bin/sh\nrun 2>/dev/null\n' >"$tmp/scripts/tool"
fails "an sh script without .sh"
printf '#!/usr/bin/env python3\nprint("|| true")\n' >"$tmp/scripts/tool"
passes "a python script"
printf '#!/usr/bin/env bash\nout=$(run 2>&1) || true\n' >"$tmp/scripts/test-tool"
passes "a self-test without .sh"
rm "$tmp/scripts/tool" "$tmp/scripts/test-tool"

mkdir -p "$tmp/scripts/demo"
printf 'tm kill-server 2>/dev/null || true\n' >"$tmp/scripts/demo/run.sh"
fails "a script in a directory under scripts/"
rm -r "$tmp/scripts/demo"
printf 'cmd >/dev/null\nx || exit 1\necho done || exit 3\n[ "$a" = b ] || exit 0\n' >"$tmp/scripts/e.sh"
passes "stdout alone to /dev/null, an exit with a failing status, and a test that ends the script"
printf '[ -f x ] && run || exit 0\n' >"$tmp/scripts/e.sh"
fails "a command before || exit 0, behind a test"
rm "$tmp/scripts/e.sh"

printf 'x=$(git branch 2>/dev/null)\n' >"$tmp/plugin/hooks/scripts/hook"
fails "a hook script"
rm "$tmp/plugin/hooks/scripts/hook"
printf 'run || true\n' >"$tmp/.githooks/pre-push"
fails "a git hook"
rm "$tmp/.githooks/pre-push"

printf 'out=$(run 2>&1) || true\n' >"$tmp/scripts/test-x.sh"
passes "a self-test capturing a failing run"
rm "$tmp/scripts/test-x.sh"
printf 'echo "|| truely" >x\n' >"$tmp/scripts/c.sh"
passes "a word that starts with true"
rm "$tmp/scripts/c.sh"

printf '  n=$(grep -c x f || true)\n' >"$tmp/scripts/d.sh"
printf 'scripts/d.sh%sn=$(grep -c x f || true)%sgrep -c exits 1 on a count of 0\n' "$TAB" "$TAB" >>"$allow"
passes "a listed line, indented or not"
printf '  n=$(grep -c x f || true)\n' >>"$tmp/scripts/d.sh"
fails "a pasted copy of a listed line"
printf 'scripts/d.sh%sn=$(grep -c x f || true)%sthe copy\n' "$TAB" "$TAB" >>"$allow"
passes "a second entry for the copy"
printf 'n=0\n' >"$tmp/scripts/d.sh"
fails "stale entries"
printf '# header\nscripts/d.sh%sn=$(grep -c x f || true)%s \n' "$TAB" "$TAB" >"$allow"
printf 'n=$(grep -c x f || true)\n' >"$tmp/scripts/d.sh"
fails "an entry without a reason"
printf '# header\n' >"$allow"
rm "$tmp/scripts/d.sh"

rm "$allow"
fails "a missing allow-list"
printf '# header\n' >"$allow"
mv "$tmp/scripts" "$tmp/s.bak"
fails "a tree without scripts/"
mv "$tmp/s.bak" "$tmp/scripts"
echo "ok"
