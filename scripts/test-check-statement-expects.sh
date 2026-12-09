#!/usr/bin/env bash
# Self-test for check-statement-expects.sh.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
check() { (cd "$tmp" && "$here/check-statement-expects.sh") >"$tmp/out" 2>&1; }
passes() { check || { echo "FAIL: $1 rejected: $(cat "$tmp/out")" >&2; exit 1; }; }
fails() { if check; then echo "FAIL: $1 not caught" >&2; exit 1; fi; }
case_file() { mkdir -p "$(dirname "$tmp/src/$1")"; printf '%b' "$2" >"$tmp/src/$1"; }

mkdir -p "$tmp/src"
case_file lib.rs 'fn a() -> Option<i64> {\n    #[expect(clippy::disallowed_methods, reason = "a parser")]\n    "1".parse().ok()\n}\n'
passes "an expect on a statement"

for item in 'fn a() {}' 'pub fn a() {}' 'pub(crate) async fn a() {}' 'impl A {}' 'impl<T> Tr for A<T> {}' \
    'mod m {}' 'pub trait T {}'; do
  case_file bad.rs "#[expect(clippy::disallowed_methods, reason = \"why\")]\n$item\n"
  fails "an expect on '$item'"
done
case_file bad.rs '#[expect(\n    clippy::let_underscore_must_use,\n    reason = "why"\n)]\n/// Docs.\n#[inline]\nfn a() {}\n'
fails "a let_underscore_must_use expect over a doc comment and another attribute"
case_file bad.rs '//! A module.\n#![expect(clippy::disallowed_methods, reason = "why")]\nfn a() {}\n'
fails "an inner expect on a whole module"
case_file bad.rs '#[expect(clippy::too_many_lines, reason = "why")]\nfn a() {}\n'
passes "another lint's expect on a fn"
rm "$tmp/src/bad.rs"

# Test code is out of scope.
case_file t.rs 'fn a() {}\n#[cfg(test)]\n#[expect(clippy::disallowed_methods, reason = "test code")]\nmod tests {\n    #[expect(clippy::disallowed_methods, reason = "x")]\n    fn t() {}\n}\n'
passes "an expect on a #[cfg(test)] module and inside it"
rm "$tmp/src/t.rs"
case_file m/tests.rs '#![expect(clippy::disallowed_methods, reason = "test code")]\nfn t() {}\n'
case_file m/tests/x.rs '#[expect(clippy::disallowed_methods, reason = "x")]\nfn t() {}\n'
case_file m/a_tests.rs '#[expect(clippy::disallowed_methods, reason = "x")]\nfn t() {}\n'
passes "test files"
rm -r "$tmp/src/m"

# A scan that reads nothing fails rather than passing.
rm "$tmp/src/lib.rs"
case_file m/tests.rs 'fn t() {}\n'
fails "a src/ of test files only"
rm -r "$tmp/src"
fails "a tree with no src/"
echo "test-check-statement-expects: ok"
