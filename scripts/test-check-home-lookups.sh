#!/usr/bin/env bash
# Self-test for check-home-lookups.sh.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
check() { "$here/check-home-lookups.sh" "$tmp" >/dev/null 2>&1; }
mkdir -p "$tmp/src/a" "$tmp/scripts"

cat >"$tmp/src/a/edge.rs" <<'EOF'
/// Read through \`setup::home_dir()\` only.
pub fn home_dir() -> Result<PathBuf> {
    home_dir_from_value(std::env::var("HOME").ok().as_deref())
}
/// Calls `setup::home_dir()` for you.
pub fn resolve() -> Result<Self> {
    let home = crate::setup::home_dir()?;
}
#[cfg(test)]
mod tests {
    fn t() {
        let home = std::env::var("HOME").unwrap();
    }
}
pub fn after_tests() {}
EOF
cat >"$tmp/src/a/tests.rs" <<'EOF'
fn t() { let h = std::env::var("HOME"); }
EOF
printf 'src/a/edge.rs::home_dir  reader\nsrc/a/edge.rs::resolve  edge\n' >"$tmp/scripts/home-lookups.allow"
check || { echo "FAIL: clean tree rejected" >&2; exit 1; }

expect_caught() {
    if check; then echo "FAIL: $1 not caught" >&2; exit 1; fi
}
printf 'fn deep() {\n    let h = std::env::var_os("HOME");\n}\n' >"$tmp/src/a/deep.rs"
expect_caught "var_os(\"HOME\") in an unlisted fn"
rm "$tmp/src/a/deep.rs"

printf 'fn deep() {\n    let h = dirs::home_dir();\n}\n' >"$tmp/src/a/deep.rs"
expect_caught "dirs::home_dir() in an unlisted fn"
rm "$tmp/src/a/deep.rs"

printf 'fn deep() {\n    let d = crate::default_data_dir()?;\n}\n' >"$tmp/src/a/deep.rs"
expect_caught "a resolver called at the point of use"
rm "$tmp/src/a/deep.rs"

printf 'fn deep() {\n    let d = claude_dir_in(&home);\n}\n' >"$tmp/src/a/deep.rs"
check || { echo "FAIL: a path built from a passed-in home rejected" >&2; exit 1; }
rm "$tmp/src/a/deep.rs"

printf 'pub fn after_tests() {}\nfn deep() {\n    let h = std::env::var("HOME");\n}\n' >>"$tmp/src/a/edge.rs"
expect_caught "a lookup after a #[cfg(test)] module"
cp "$tmp/src/a/edge.rs" "$tmp/edge.bak"
head -n 14 "$tmp/edge.bak" >"$tmp/src/a/edge.rs"

printf 'src/a/edge.rs::gone  stale\n' >>"$tmp/scripts/home-lookups.allow"
expect_caught "a stale allow-list entry"
echo "ok"
