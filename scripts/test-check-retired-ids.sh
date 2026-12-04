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

mkdir -p "$tmp/docs/adr" "$tmp/docs/guide/sub"
printf 'Decided in M3.\n' >"$tmp/docs/adr/0001-x.md"
expect_caught "an ADR citing M3" "$tmp/docs/adr/0001-x.md"
printf 'Run step M7.\n' >"$tmp/docs/guide/sub/page.md"
expect_caught "a guide page citing M7" "$tmp/docs/guide/sub/page.md"

printf 'M4 is the old name. allow-retired-id: history table\n' >"$tmp/docs/mcp.md"
printf 'M3 then\n' >"$tmp/docs/plans/old.md"
printf 'M3 then\n' >"$tmp/docs/superpowers/old.md"
check || { echo "FAIL: marker or an unscanned directory rejected" >&2; exit 1; }
chmod 000 "$tmp/docs/mcp.md"
if [ ! -r "$tmp/docs/mcp.md" ]; then
    if check; then echo "FAIL: an unreadable doc not caught" >&2; exit 1; fi
fi
chmod 644 "$tmp/docs/mcp.md"
mv "$tmp/docs" "$tmp/docs.bak"
if check; then echo "FAIL: a tree with no docs/ not caught" >&2; exit 1; fi
mv "$tmp/docs.bak" "$tmp/docs"
echo "ok"
