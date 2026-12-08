#!/usr/bin/env bash
# Lint the generated SpacetimeDB client bindings in spacetime/bindings/.
#
# The crate sits outside the dispatch workspace (GeneratedBindingsAreACrateOfTheirOwn
# in docs/specs/dispatch.allium), so the root `cargo clippy` does not lint it.
# This holds it to the root crate's bar: a warning fails, and so do the
# unwrap_used/expect_used lints the root sets in [lints.clippy]. The generated
# code allows `unused` and `clippy::all` itself, as it did inside the root.
#
# It builds against the root Cargo.lock, from a copy of the crate and the lock
# in target/bindings-lint/, which a run holds a flock on, so two runs in one
# worktree take turns rather than share a half-written lock. The copy keeps
# the sources' timestamps, so a warm run rebuilds nothing. Cargo first trims
# the copied lock to the crate's own dependencies; a package version the root
# lock does not hold fails the run, and the lint itself runs with --locked.
#
# Run from the repo root.
set -euo pipefail

cd "$(dirname "$0")/.."
copy=target/bindings-lint
mkdir -p "$copy"
exec 9>"$copy.lock"
flock 9
rm -rf "$copy/src"
cp -Rp spacetime/bindings/Cargo.toml spacetime/bindings/src "$copy/"
cp -p Cargo.lock "$copy/Cargo.lock"

packages() { awk '/^name = /{n=$3} /^version = /{print n, $3}' "$1" | sort -u; }
cargo metadata --format-version 1 --manifest-path "$copy/Cargo.toml" >"$copy/metadata.json"
fresh="$(comm -13 <(packages Cargo.lock) <(packages "$copy/Cargo.lock") |
    grep -v '^"dispatch-spacetime-bindings" ' || [ $? -eq 1 ])"
if [ -n "$fresh" ]; then
    echo "check-spacetime-bindings: versions the root Cargo.lock does not hold:" >&2
    printf '%s\n' "$fresh" >&2
    exit 1
fi

cargo clippy --locked --manifest-path "$copy/Cargo.toml" --target-dir target -- \
    -D warnings -W clippy::unwrap_used -W clippy::expect_used
