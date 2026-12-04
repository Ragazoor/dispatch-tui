#!/usr/bin/env bash
# Lint the generated SpacetimeDB client bindings in spacetime/bindings/.
#
# The crate sits outside the dispatch workspace (GeneratedBindingsAreACrateOfTheirOwn
# in docs/specs/dispatch.allium), so the root `cargo clippy` does not lint it.
# This holds it to the root crate's bar: a warning fails, and so do the
# unwrap_used/expect_used lints the root sets in [lints.clippy]. The generated
# code allows `unused` and `clippy::all` itself, as it did inside the root.
#
# It builds against the root Cargo.lock: a copy goes next to the crate's
# manifest for the run and is removed on exit.
#
# Run from the repo root.
set -euo pipefail

cd "$(dirname "$0")/.."
lock=spacetime/bindings/Cargo.lock
cp Cargo.lock "$lock"
trap 'rm -f "$lock"' EXIT

cargo clippy --manifest-path spacetime/bindings/Cargo.toml --target-dir target -- \
    -D warnings -W clippy::unwrap_used -W clippy::expect_used
