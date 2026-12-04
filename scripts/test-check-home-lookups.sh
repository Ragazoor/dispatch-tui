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

# A case file must make the check fail; it is removed afterwards.
expect_caught() {
    if check; then echo "FAIL: $1 not caught" >&2; exit 1; fi
    rm "$2"
}
deep="$tmp/src/a/deep.rs"

printf 'fn deep() {\n    let h = std::env::var_os("HOME");\n}\n' >"$deep"
expect_caught 'var_os("HOME") in an unlisted fn' "$deep"

printf 'fn deep() {\n    let h = dirs::home_dir();\n}\n' >"$deep"
expect_caught "dirs::home_dir() in an unlisted fn" "$deep"

printf 'fn deep() {\n    let d = crate::default_data_dir()?;\n}\n' >"$deep"
expect_caught "a resolver called at the point of use" "$deep"

printf 'fn deep() {\n    let d = claude_dir_in(&home);\n}\n' >"$deep"
check || { echo "FAIL: a path built from a passed-in home rejected" >&2; exit 1; }
rm "$deep"

printf 'fn deep() {\n    let h = std::env::var(\n        "HOME",\n    );\n}\n' >"$deep"
expect_caught 'a rustfmt-wrapped var("HOME")' "$deep"

printf 'fn deep() {\n    let h = env!("HOME");\n}\n' >"$deep"
expect_caught 'env!("HOME")' "$deep"

printf 'const HOME_VAR: &str = "HOME";\nfn deep() {\n    let h = std::env::var(HOME_VAR);\n}\n' >"$deep"
expect_caught 'HOME named through a constant' "$deep"

printf 'fn deep() {\n    let h = std::env::vars().find(|(k, _)| k == key);\n}\n' >"$deep"
expect_caught 'env::vars()' "$deep"

for call in 'dirs::data_dir()' 'dirs::config_dir()' 'dirs::cache_dir()'; do
    printf 'fn deep() {\n    let d = %s;\n}\n' "$call" >"$deep"
    expect_caught "$call" "$deep"
done

printf 'fn deep() {\n    let d = std::env::var_os("XDG_DATA_HOME");\n}\n' >"$deep"
expect_caught '$XDG_DATA_HOME' "$deep"

mv "$tmp/scripts/home-lookups.allow" "$tmp/allow.bak"
if check; then echo "FAIL: a missing allow-list not caught" >&2; exit 1; fi
mv "$tmp/allow.bak" "$tmp/scripts/home-lookups.allow"

mv "$tmp/src" "$tmp/src.bak"
if check; then echo "FAIL: a tree with no src/ not caught" >&2; exit 1; fi
mkdir "$tmp/src"
if check; then echo "FAIL: a src/ with no .rs file not caught" >&2; exit 1; fi
rmdir "$tmp/src"
mv "$tmp/src.bak" "$tmp/src"

cp "$tmp/src/a/edge.rs" "$tmp/edge.bak"
printf 'fn deep() {\n    let h = std::env::var("HOME");\n}\n' >>"$tmp/src/a/edge.rs"
if check; then echo "FAIL: a lookup after a #[cfg(test)] module not caught" >&2; exit 1; fi
cp "$tmp/edge.bak" "$tmp/src/a/edge.rs"

printf 'src/a/edge.rs::gone  stale\n' >>"$tmp/scripts/home-lookups.allow"
if check; then echo "FAIL: a stale allow-list entry not caught" >&2; exit 1; fi
echo "ok"
