//! Pins `DevBuildsKeepLineTablesNotFullDebugInfo` and
//! `TestSupportIsADefaultFeatureReleasesTurnOff` (docs/specs/dispatch.allium).
//! Nothing else notices if either setting is dropped.
#![allow(clippy::disallowed_methods)] // tests: a hung child fails the run, not a board
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;

#[test]
fn dev_profile_keeps_line_tables_only() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let body = std::fs::read_to_string(&path).unwrap();
    let dev = body
        .split("[profile.dev]")
        .nth(1)
        .expect("Cargo.toml has a [profile.dev] section")
        .split("\n[")
        .next()
        .unwrap();
    assert!(
        dev.lines()
            .any(|l| l.trim().replace(' ', "") == "debug=\"line-tables-only\""),
        "[profile.dev] must set debug = \"line-tables-only\"; got:\n{dev}"
    );
}

fn repo_file(rel: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(rel);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()))
}

fn section<'a>(body: &'a str, header: &str) -> &'a str {
    body.split(header)
        .nth(1)
        .unwrap_or_else(|| panic!("Cargo.toml has a {header} section"))
        .split("\n[")
        .next()
        .unwrap()
}

#[test]
fn test_support_is_a_default_feature() {
    let body = repo_file("Cargo.toml");
    let features = section(&body, "[features]");
    assert!(
        features
            .lines()
            .any(|l| l.trim().replace(' ', "") == "default=[\"test-support\"]"),
        "[features] must set default = [\"test-support\"]; got:\n{features}"
    );
}

#[test]
fn the_crate_has_no_dev_dependency_on_itself() {
    let body = repo_file("Cargo.toml");
    let dev = section(&body, "[dev-dependencies]");
    let own = dev
        .lines()
        .find(|l| !l.trim_start().starts_with('#') && l.trim_start().starts_with("dispatch-tui"));
    assert!(
        own.is_none(),
        "[dev-dependencies] must not name dispatch-tui: {own:?}"
    );
}

#[test]
fn every_shipping_build_turns_default_features_off() {
    let shipping = [
        (".github/workflows/ci.yml", "cargo build --release"),
        (
            ".github/workflows/release-please.yml",
            "cargo build --release",
        ),
        ("README.md", "cargo install --path ."),
    ];
    for (file, command) in shipping {
        let body = repo_file(file);
        let lines: Vec<&str> = body.lines().filter(|l| l.contains(command)).collect();
        assert!(!lines.is_empty(), "{file} has no `{command}` line");
        for line in lines {
            assert!(
                line.contains("--no-default-features"),
                "{file}: `{}` must pass --no-default-features",
                line.trim()
            );
        }
    }
}
