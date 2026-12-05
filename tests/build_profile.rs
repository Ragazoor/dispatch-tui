//! Pins `DevBuildsKeepLineTablesNotFullDebugInfo` and
//! `TestSupportIsADefaultFeatureReleasesTurnOff` and
//! `GeneratedBindingsAreACrateOfTheirOwn` (docs/specs/dispatch.allium).
//! Nothing else notices if either setting is dropped.
#![expect(
    clippy::disallowed_methods,
    clippy::unwrap_used,
    reason = "test code: a hung child or a failed step fails the run, not a board"
)]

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
        sets(dev, "debug=\"line-tables-only\""),
        "[profile.dev] must set debug = \"line-tables-only\"; got:\n{dev}"
    );
}

fn repo_file(rel: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(rel);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()))
}

fn sets(section: &str, setting: &str) -> bool {
    section
        .lines()
        .any(|l| l.trim().replace(' ', "") == setting)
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
fn the_bindings_crate_builds_without_incremental() {
    let body = repo_file("Cargo.toml");
    let profile = section(&body, "[profile.dev.package.dispatch-spacetime-bindings]");
    assert!(
        sets(profile, "incremental=false"),
        "[profile.dev.package.dispatch-spacetime-bindings] must set incremental = false, \
         or sccache refuses to cache it; got:\n{profile}"
    );
}

#[test]
fn the_bindings_crate_is_outside_the_workspace() {
    let body = repo_file("Cargo.toml");
    let workspace = section(&body, "[workspace]");
    assert!(
        workspace.contains("\"spacetime/bindings\""),
        "[workspace] must exclude spacetime/bindings, so cargo fmt and clippy-driver \
         leave the generated code alone; got:\n{workspace}"
    );
}

#[test]
fn test_support_is_a_default_feature() {
    let body = repo_file("Cargo.toml");
    let features = section(&body, "[features]");
    assert!(
        sets(features, "default=[\"test-support\"]"),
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
