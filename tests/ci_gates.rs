//! Parity guard: every gate script the pre-push hook runs must also run in CI.
//!
//! The pre-push hook only fires for a clone that has opted into
//! `core.hooksPath` (see CLAUDE.md's "First-time setup"), so a check that lives
//! *only* there is a check nothing enforces on a fresh clone or on a push that
//! used `--no-verify`. Three of the five gate scripts — the doc-symbol,
//! no-test-sleep and fetch-reviews checkers — sat in exactly that state until
//! #4221. This test makes the drift structural: add a script to the hook and CI
//! is required to run it too, without anyone remembering to say so.
//!
//! It also pins the two coverage-job properties #4221 fixed: tarpaulin runs
//! once (it used to run the whole suite twice, once for XML and once for the
//! stdout summary), and it enforces a floor rather than reporting a number
//! nobody reads. The later tests pin what keeps that floor passable: the
//! bindings and `spacetime/module` exclusions, and a `--timeout` long enough
//! for the live-store tests.
#![allow(clippy::disallowed_methods)] // tests: a hung child fails the run, not a board
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;

fn repo_file(rel: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(rel);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()))
}

/// Every `scripts/<name>.sh` path mentioned in `body`, deduped, in first-seen
/// order. Deliberately textual: it reads the hook the same way a human does, so
/// a script added to the hook in any invocation style is picked up.
fn gate_scripts(body: &str) -> Vec<String> {
    // Comment lines describe the gates; only a line that runs one counts.
    let body: String = body
        .lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n");
    let mut found: Vec<String> = Vec::new();
    for (idx, _) in body.match_indices("scripts/") {
        let token: String = body[idx..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/'))
            .collect();
        if token.ends_with(".sh") && !found.contains(&token) {
            found.push(token);
        }
    }
    found
}

#[test]
fn ci_workflow_mirrors_every_pre_push_gate_script() {
    // The hook delegates to `scripts/gates.sh`; that file holds the sequence.
    let hook = repo_file("scripts/gates.sh");
    let ci = repo_file(".github/workflows/ci.yml");

    // A floor on the extractor itself: if the scan silently matched nothing,
    // the loop below would vacuously pass and the parity guard would be dead.
    // `tests/githooks.rs` is what pins the exact script names.
    let scripts = gate_scripts(&hook);
    assert!(
        scripts.len() >= 11,
        "expected the pre-push hook to run at least the eleven known gate scripts, found {scripts:?}"
    );

    for script in &scripts {
        assert!(
            ci.contains(script.as_str()),
            "`{script}` runs in scripts/gates.sh (the pre-push hook) but not in .github/workflows/ci.yml — \
             a hook-only gate is inert for any clone that has not set core.hooksPath"
        );
    }
}

#[test]
fn the_silent_revert_check_runs_in_ci_only() {
    let gates = repo_file("scripts/gates.sh");
    let ci = repo_file(".github/workflows/ci.yml");
    for script in [
        "scripts/check-silent-revert.sh",
        "scripts/test-check-silent-revert.sh",
        "scripts/ci-silent-revert.sh",
        "scripts/test-ci-silent-revert.sh",
    ] {
        assert!(
            !gates.contains(script),
            "`{script}` runs in scripts/gates.sh; the silent-revert check is CI-only"
        );
    }
    for script in [
        "scripts/test-check-silent-revert.sh",
        "scripts/ci-silent-revert.sh",
        "scripts/test-ci-silent-revert.sh",
    ] {
        assert!(
            ci.contains(script),
            "`{script}` is not run by .github/workflows/ci.yml"
        );
    }
    assert!(
        ci.contains("BEFORE: ${{ github.event.before }}"),
        "CI does not pass the push's previous commit to ci-silent-revert.sh"
    );
}

#[test]
fn ci_coverage_job_runs_tarpaulin_once() {
    let ci = repo_file(".github/workflows/ci.yml");
    // Count `run:` steps only. A whole-file scan would also count the flag
    // named in a YAML comment, so explaining the rule in prose would break it.
    // `cargo install cargo-tarpaulin` has a hyphen, so it does not match.
    let runs = ci
        .lines()
        .filter(|l| {
            let t = l.trim_start();
            (t.starts_with("run:") || t.starts_with("- run:")) && t.contains("cargo tarpaulin")
        })
        .count();
    assert_eq!(
        runs, 1,
        "expected exactly one `cargo tarpaulin` invocation in CI, found {runs} — \
         tarpaulin re-runs the whole suite per invocation, so emit every output \
         format from a single run instead"
    );
}

#[test]
fn ci_coverage_job_enforces_a_coverage_floor() {
    let ci = repo_file(".github/workflows/ci.yml");
    // Scan every occurrence, not just the first: the flag is also named in the
    // surrounding comment, where it is not followed by a number.
    let floor = ci
        .match_indices("--fail-under")
        .find_map(|(idx, m)| {
            let digits: String = ci[idx + m.len()..]
                .trim_start()
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            digits.parse::<u32>().ok()
        })
        .expect(
            "the coverage job must pass `--fail-under <percent>` to tarpaulin; \
             an ungated coverage number cannot catch a regression",
        );
    assert!(
        (50..=100).contains(&floor),
        "coverage floor {floor} is outside the plausible range 50..=100"
    );
}

#[test]
fn ci_coverage_job_excludes_generated_bindings() {
    let ci = repo_file(".github/workflows/ci.yml");
    let run = ci
        .lines()
        .find(|l| l.trim_start().starts_with("run: cargo tarpaulin"))
        .expect("the coverage job must run `cargo tarpaulin`");
    assert!(
        run.contains("--exclude-files 'spacetime/bindings/*'"),
        "generated bindings are ~7% covered and would drag the gated figure down; \
         pass `--exclude-files 'spacetime/bindings/*'` to tarpaulin"
    );
}

#[test]
fn ci_coverage_job_excludes_the_spacetime_module_crate() {
    let ci = repo_file(".github/workflows/ci.yml");
    let run = ci
        .lines()
        .find(|l| l.trim_start().starts_with("run: cargo tarpaulin"))
        .expect("the coverage job must run `cargo tarpaulin`");
    assert!(
        run.contains("--exclude-files 'spacetime/module/*'"),
        "the module's reducers run as wasm inside the live store, so tarpaulin \
         sees ~26% of `spacetime/module/src` and the gated figure drops under \
         the floor; pass `--exclude-files 'spacetime/module/*'` to tarpaulin"
    );
}

#[test]
fn ci_coverage_job_sets_a_test_timeout() {
    let ci = repo_file(".github/workflows/ci.yml");
    let run = ci
        .lines()
        .find(|l| l.trim_start().starts_with("run: cargo tarpaulin"))
        .expect("the coverage job must run `cargo tarpaulin`");
    let secs = run
        .split_once("--timeout")
        .map(|(_, rest)| {
            rest.trim_start()
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect::<String>()
        })
        .and_then(|d| d.parse::<u32>().ok())
        .expect(
            "the coverage job must pass `--timeout <secs>` to tarpaulin; its 60s \
             default kills the live-store tests (run 37892931546)",
        );
    assert!(
        secs >= 300,
        "tarpaulin --timeout {secs} is too short for the live-store tests"
    );
}

/// A release must not ship a commit CI has not passed: the build job has to
/// depend on a gate that waits for ci.yml on the release SHA.
#[test]
fn release_build_waits_for_ci_on_the_release_sha() {
    let wf = repo_file(".github/workflows/release-please.yml");
    assert!(
        wf.contains("gh run list --workflow ci.yml"),
        "release-please.yml needs a job that reads ci.yml's result for the release SHA"
    );
    assert!(
        wf.contains("needs: [release-please, ci-gate]"),
        "the build job must depend on the ci-gate job"
    );
    assert!(
        wf.contains("needs.ci-gate.result == 'success'"),
        "a release build must require the gate to have succeeded"
    );
}

/// Third-party actions are pinned by commit SHA, and the coverage tool by
/// version, so a moved tag or a new release cannot change what CI runs.
#[test]
fn ci_workflow_pins_actions_by_sha_and_tarpaulin_by_version() {
    let ci = repo_file(".github/workflows/ci.yml");
    for line in ci.lines().filter(|l| l.contains("uses:")) {
        let spec = line.split("uses:").nth(1).unwrap().trim();
        let (_, rev) = spec.split_once('@').expect("uses: must name a revision");
        let rev = rev.split_whitespace().next().unwrap();
        assert!(
            rev.len() == 40 && rev.chars().all(|c| c.is_ascii_hexdigit()),
            "ci.yml action not pinned to a commit SHA: {line}"
        );
    }
    assert!(
        ci.contains("cargo install cargo-tarpaulin --locked --version"),
        "cargo-tarpaulin must be installed with --locked --version"
    );
}

/// The in-memory reducer tests (`spacetime/module-tests`) build V8, which needs
/// a C++ compiler and the system OpenSSL headers. The gate script is what runs
/// them in the hook and in CI, so both the script and the CI job must carry the
/// environment, or the step fails on a clean runner and nowhere else.
#[test]
fn ci_builds_the_in_memory_reducer_tests_with_their_toolchain() {
    let ci = repo_file(".github/workflows/ci.yml");
    let script = repo_file("scripts/check-spacetime-module.sh");
    assert!(
        script.contains("spacetime/module-tests") && script.contains("OPENSSL_NO_VENDOR=1"),
        "check-spacetime-module.sh must run spacetime/module-tests with OPENSSL_NO_VENDOR=1"
    );
    assert!(
        ci.contains("g++ libssl-dev"),
        "CI must install a C++ compiler and the OpenSSL headers before the module gate"
    );
    assert!(
        ci.contains("spacetime/module-tests/target"),
        "CI must cache the test crate's own target dir: it is large and minutes to build cold"
    );
}
