#!/usr/bin/env bash
# Fail when a doc cites an id that no longer names anything.
#
# The store-split migration steps M2-M7 were folded into rules, entities and
# decisions (docs/specs/store-split.allium: S1-S3, D1-D12, W1-W13, P1-P5,
# X1-X6), and the module's other data rules live in their domain spec. An
# agent reading "see M4" finds nothing to follow. The old step table survives
# only in docs/superpowers/specs/2026-10-10-tui-store-split-design.md.
#
# Scanned: CLAUDE.md, README.md, docs/*.md, docs/specs/*.allium,
# docs/adr/**/*.md, docs/guide/**/*.md and plugin/skills/**/*.md. Not scanned: docs/plans/, docs/superpowers/ and
# docs/research/ (dated snapshots), and src/ (its "M2" ids are review finding
# ids, a different scheme).
#
# Escape hatch: `allow-retired-id: <why>` on the line.
#
# Behaviour is pinned by scripts/test-check-retired-ids.sh.
# Usage: check-retired-ids.sh [root]   (root defaults to the repo)
set -euo pipefail
root="${1:-$(cd "$(dirname "$0")/.." && pwd)}"
cd "$root"

RETIRED='(^|[^[:alnum:]_])M[2-7]([^[:alnum:]_]|$)'

for dir in docs docs/specs; do
    [ -d "$dir" ] || { echo "check-retired-ids: no $dir/ directory; run from the repo root" >&2; exit 1; }
done
listed=$(
    for f in CLAUDE.md README.md; do [ -f "$f" ] && echo "$f"; done
    find docs -maxdepth 1 -name '*.md' -type f
    find docs/specs -maxdepth 1 -name '*.allium' -type f
    for dir in docs/adr docs/guide plugin/skills; do
        [ -d "$dir" ] && find "$dir" -name '*.md' -type f
    done
    true
)
files=()
[ -n "$listed" ] && mapfile -t files <<<"$listed"
if [ "${#files[@]}" -eq 0 ]; then
    echo "check-retired-ids: nothing to scan; run from the repo root" >&2
    exit 1
fi

# grep exits 1 for no match, which is the pass; 2 is an unreadable file.
status=0
matched=$(grep -nHE -- "$RETIRED" "${files[@]}") || status=$?
if [ "$status" -gt 1 ]; then
    echo "check-retired-ids: grep failed (exit $status); see above" >&2
    exit 1
fi
hits=$(printf '%s\n' "$matched" | grep -v -e 'allow-retired-id:' -e '^$') || true
if [ -n "$hits" ]; then
    echo "check-retired-ids: docs cite the retired store-split step ids M2-M7:" >&2
    echo "$hits" >&2
    echo "Cite a store-split rule, entity or decision id (store-split.allium) or the domain spec that owns the rule." >&2
    echo "Mark a deliberate mention with allow-retired-id: <why>." >&2
    exit 1
fi
echo "check-retired-ids: no retired ids cited"
