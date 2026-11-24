#!/usr/bin/env bash
# Self-test for check-retired-ids.sh.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
check() { "$here/check-retired-ids.sh" "$tmp" >/dev/null 2>&1; }

mkdir -p "$tmp/docs/specs" "$tmp/docs/plans" "$tmp/docs/superpowers" "$tmp/plugin/skills/x"
printf 'See store-split D4 and W2. M1 and M8 and M10 and ROM2 are not retired.\n' >"$tmp/CLAUDE.md"
check || { echo "FAIL: clean tree rejected" >&2; exit 1; }

expect_caught() {
    if check; then echo "FAIL: $1 not caught" >&2; exit 1; fi
    rm "$2"
}
printf -- '-- the request rows arrived in M4\n' >"$tmp/docs/specs/a.allium"
expect_caught "a spec citing M4" "$tmp/docs/specs/a.allium"
printf 'Steps M2-M7 moved the rules.\n' >"$tmp/docs/reference.md"
expect_caught "a topic doc citing M2-M7" "$tmp/docs/reference.md"
printf 'Steps M2–M7 moved the rules.\n' >"$tmp/docs/conventions.md"
expect_caught "an en-dash range" "$tmp/docs/conventions.md"
printf '(M6)\n' >"$tmp/plugin/skills/x/SKILL.md"
expect_caught "a skill citing M6" "$tmp/plugin/skills/x/SKILL.md"
printf 'see M5\n' >"$tmp/README.md"
expect_caught "the README citing M5" "$tmp/README.md"

printf 'M4 is the old name. allow-retired-id: history table\n' >"$tmp/docs/mcp.md"
printf 'M3 then\n' >"$tmp/docs/plans/old.md"
printf 'M3 then\n' >"$tmp/docs/superpowers/old.md"
check || { echo "FAIL: marker or an unscanned directory rejected" >&2; exit 1; }
echo "ok"
