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

for call in 'run(r, &["kill-session", "-t", s])' 'run(r, &["kill-server"])'; do
  case_file bad.rs "fn a() {\n    $call;\n}\n"
  fails "$call"
  rm "$tmp/src/service/bad.rs"
done

# A function pointer and tmux's command abbreviations are kills too.
for call in 'let k = crate::tmux::kill_window; k(&w, &r)' 'let k = tmux::kill_pane; k(&p, &r)' \
            'run(r, &["killw", "-t", t])' 'run(r, &["killp", "-t", t])' \
            'run(r, &["kill-ses", "-t", s])'; do
  case_file bad.rs "fn a() {\n    $call;\n}\n"
  fails "$call"
  rm "$tmp/src/service/bad.rs"
done

# A kill inside a longer string, a built command and a respawn or unlink, which
# kills what runs there with -k, are kills too.
for call in 'run_shell(r, "tmux kill-window -t {id}")' 'run(r, &["kill-window -t x"])' \
            'run(r, &[&format!("kill-{}", what), "-t", t])' 'run(r, &["killw -t x"])' \
            'run(r, &["respawn-pane", "-k", "-t", p])' 'run(r, &["respawn-window", "-k", "-t", w])' \
            'run(r, &["respawnp", "-k", "-t", p])' 'run(r, &["unlink-window", "-k", "-t", w])' \
            'run(r, &["unlinkw", "-k", "-t", w])' 'hook("run-shell \\"respawn-pane -k -t x\\"")'; do
  case_file bad.rs "fn a() {\n    $call;\n}\n"
  fails "$call"
  rm "$tmp/src/service/bad.rs"
done
case_file bad.rs 'fn a() {\n    let args = vec![\n        "respawn-pane",\n        "-k",\n        "-t",\n    ];\n}\n'
fails "a respawn whose -k is on the next line"
rm "$tmp/src/service/bad.rs"
case_file ok2.rs 'fn a() {\n    warn!("respawn-pane failed: {e:#}");\n    warn!("tmux kill-window failed: {e:#}");\n    let skill = "killer";\n    let s = "the kill-and-retry dialog";\n}\n'
passes "log messages naming a command, and words that start with kill"
rm "$tmp/src/service/ok2.rs"

# An aliased import hides the verb's name from the call pattern.
case_file alias.rs 'use crate::tmux::kill_window as close_window;\nfn a() {\n    close_window(&w, &r);\n}\n'
fails "an aliased kill_window import"
case_file alias.rs 'use crate::tmux::{\n    kill_pane as close,\n    other,\n};\n'
fails "an aliased kill_pane in a use group"
rm "$tmp/src/service/alias.rs"

# A second function with an allowed name is not covered by the first's entry.
printf 'src/service/two.rs::drop  the first one\n' >> "$allow"
case_file two.rs 'impl Drop for A {\n    fn drop(&mut self) {\n        tmux::kill_window(&w, &r);\n    }\n}\nimpl Drop for B {\n    fn drop(&mut self) {\n        tmux::kill_window(&w, &r);\n    }\n}\n'
fails "a kill in a second function of an allowed name"
case_file two.rs 'impl Drop for A {\n    fn drop(&mut self) {\n        tmux::kill_window(&w, &r);\n    }\n}\nimpl Drop for B {\n    fn drop(&mut self) {}\n}\n'
passes "a second function of an allowed name that does not kill"
rm "$tmp/src/service/two.rs"
sed -i '/two.rs::drop/d' "$allow"

# A scan that reads nothing fails rather than passing.
mv "$allow" "$tmp/allow.bak"
fails "a missing allow-list"
mv "$tmp/allow.bak" "$allow"
mv "$tmp/src" "$tmp/src.bak"
fails "a tree with no src/"
mv "$tmp/src.bak" "$tmp/src"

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
