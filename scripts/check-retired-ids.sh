#!/usr/bin/env bash
# Fail when a doc cites an id that no longer names anything.
#
# The store-split migration steps M2-M7 were folded into rules, entities and
# decisions (docs/specs/store-split.allium: S1-S3, D1-D12, W1-W13, P1-P5,
# X1-X6), and the module's other data rules live in their domain spec. An
# agent reading "see M4" finds nothing to follow. The old step table survives
# only in docs/superpowers/specs/2026-10-10-tui-store-split-design.md.
#
# Scanned: CLAUDE.md, README.md, docs/*.md, docs/specs/*.allium and
# plugin/skills/**/*.md. Not scanned: docs/plans/, docs/superpowers/ and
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

# pattern<TAB>what to cite instead
RETIRED='(^|[^[:alnum:]_])M[2-7]([^[:alnum:]_]|$)	a store-split rule, entity or decision id (store-split.allium) or the domain spec that owns the rule'

files=()
while IFS= read -r f; do
    files+=("$f")
done < <(
    for f in CLAUDE.md README.md; do [ -f "$f" ] && echo "$f"; done
    find docs -maxdepth 1 -name '*.md' -type f 2>/dev/null
    find docs/specs -maxdepth 1 -name '*.allium' -type f 2>/dev/null
    find plugin/skills -name '*.md' -type f 2>/dev/null
)
if [ "${#files[@]}" -eq 0 ]; then
    echo "check-retired-ids: nothing to scan; run from the repo root" >&2
    exit 1
fi

bad=""
while IFS=$'\t' read -r pattern instead; do
    [ -z "$pattern" ] && continue
    hits=$(grep -nHE -- "$pattern" "${files[@]}" | grep -v 'allow-retired-id:' || true)
    if [ -n "$hits" ]; then
        bad="${bad}${hits}\n  cite instead: ${instead}\n"
    fi
done <<<"$RETIRED"

if [ -n "$bad" ]; then
    echo "check-retired-ids: docs cite ids that no longer exist:" >&2
    printf '%b' "$bad" >&2
    echo "Mark a deliberate mention with allow-retired-id: <why>." >&2
    exit 1
fi
echo "check-retired-ids: no retired ids cited"
