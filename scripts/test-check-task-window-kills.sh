#!/usr/bin/env bash
# Self-test for check-task-window-kills.sh.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

mkdir -p "$tmp/src/service" "$tmp/scripts"
allow="$tmp/scripts/task-window-kills.allow"
printf '# header\nsrc/tmux.rs::kill_window  the verb itself\n' > "$allow"
printf 'pub fn kill_window(w: &W, r: &R) {\n    run(r, &["kill-window", "-t", w]);\n}\n' > "$tmp/src/tmux.rs"

passes() {
  "$here/check-task-window-kills.sh" "$tmp" >/dev/null 2>&1 || { echo "FAIL: $1 rejected" >&2; exit 1; }
}
fails() {
  if "$here/check-task-window-kills.sh" "$tmp" >/dev/null 2>&1; then
    echo "FAIL: $1 not caught" >&2; exit 1
  fi
}
case_file() { printf '%b' "$2" > "$tmp/src/service/$1"; }

printf 'fn a() { crate::dispatch::kill_task_window(&w, &r); }\n' > "$tmp/src/service/ok.rs"
passes "a clean tree"

for call in 'crate::tmux::kill_window(&w, &r)' 'tmux::kill_window_if_present(&w, &r)' \
            'tmux::kill_window_at(&p, &r)' 'tmux::kill_pane(&p, &r)' \
            'run(r, &["kill-window", "-t", t])' 'run(r, &["kill-pane", "-t", t])'; do
  case_file bad.rs "fn a() {\n    $call;\n}\n"
  fails "$call"
  rm "$tmp/src/service/bad.rs"
done

# Allowed by function, not by file: another function in the same file fails.
printf 'pub fn kill_window(w: &W, r: &R) {\n    run(r, &["kill-window", "-t", w]);\n}\nfn other() {\n    run(r, &["kill-window", "-t", w]);\n}\n' > "$tmp/src/tmux.rs"
fails "a kill in an unlisted function of an allowed file"
printf 'pub fn kill_window(w: &W, r: &R) {\n    run(r, &["kill-window", "-t", w]);\n}\n' > "$tmp/src/tmux.rs"

# Test code is out of scope.
case_file inline.rs 'fn a() {}\n#[cfg(test)]\nmod tests {\n    fn t() { tmux::kill_window(&w, &r); }\n}\n'
passes "a kill inside a #[cfg(test)] module"
rm "$tmp/src/service/inline.rs"
mkdir -p "$tmp/src/service/tests"
case_file tests/x.rs 'fn t() { tmux::kill_window(&w, &r); }\n'
passes "a kill in a test file"
rm -r "$tmp/src/service/tests"

# Comments are skipped.
case_file doc.rs '/// Prefer this over tmux::kill_window(..).\nfn a() {}\n'
passes "a kill named in a comment"
rm "$tmp/src/service/doc.rs"

# A listed function that no longer kills fails, so the list cannot rot.
printf 'src/service/gone.rs::a  stale\n' >> "$allow"
fails "a stale allow entry"
echo "ok"
