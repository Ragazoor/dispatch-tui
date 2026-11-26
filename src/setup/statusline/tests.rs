use super::*;

#[test]
fn quotes_plain_path() {
    assert_eq!(shell_quote("/home/a/b.json"), "'/home/a/b.json'");
}

#[test]
fn quotes_path_with_spaces() {
    assert_eq!(shell_quote("/home/my dir/b.json"), "'/home/my dir/b.json'");
}

#[test]
fn escapes_embedded_single_quote() {
    // A path containing a single quote must not terminate the quoting.
    assert_eq!(shell_quote("/home/o'brien/b"), r#"'/home/o'\''brien/b'"#);
}

/// The writer goes through the shared invocation rather than spelling the
/// program name again, so the statusLine artefact and the MCP entry's
/// helper cannot drift apart.
///
/// docs/specs/startup.allium: `TheHelperIsTheBareCommandName`.
#[test]
fn builds_a_command_naming_the_shared_invocation() {
    let cmd = build_command(Path::new("/d/rate-limits.json"), None);

    assert!(
        cmd.starts_with(&format!("{STATUSLINE_INVOCATION} ")),
        "the statusline command must invoke the shared program name, got {cmd}"
    );
}

#[test]
fn builds_command_with_chain() {
    let cmd = build_command(Path::new("/d/rate-limits.json"), Some("claude-statusline"));
    assert_eq!(
        cmd,
        "dispatch statusline --snapshot '/d/rate-limits.json' --chain 'claude-statusline'"
    );
}

#[test]
fn builds_command_without_chain() {
    let cmd = build_command(Path::new("/d/rate-limits.json"), None);
    assert_eq!(cmd, "dispatch statusline --snapshot '/d/rate-limits.json'");
}

#[test]
fn discovers_existing_status_line_command() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(
        tmp.path().join("settings.json"),
        r#"{"statusLine":{"type":"command","command":"claude-statusline"}}"#,
    )
    .unwrap();
    assert_eq!(
        discover_chain(tmp.path()).as_deref(),
        Some("claude-statusline")
    );
}

#[test]
fn discovers_none_when_no_settings_file() {
    let tmp = tempfile::tempdir().unwrap();
    assert_eq!(discover_chain(tmp.path()), None);
}

#[test]
fn discovers_none_when_no_status_line_key() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join("settings.json"), r#"{"permissions":{}}"#).unwrap();
    assert_eq!(discover_chain(tmp.path()), None);
}

#[test]
fn discovers_none_when_settings_malformed() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join("settings.json"), "{ not json").unwrap();
    assert_eq!(discover_chain(tmp.path()), None);
}

#[test]
fn recursion_guard_refuses_to_chain_to_itself() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(
        tmp.path().join("settings.json"),
        r#"{"statusLine":{"type":"command","command":"dispatch statusline --snapshot /d/x.json"}}"#,
    )
    .unwrap();
    assert_eq!(
        discover_chain(tmp.path()),
        None,
        "must not chain to a dispatch statusline invocation"
    );
}

/// Writes settings to a fresh tempdir and parses them back, returning
/// whether the write reported a change alongside the parsed value.
fn write_and_parse(chain: Option<&str>) -> (bool, serde_json::Value) {
    write_and_parse_on_port(chain, crate::DEFAULT_PORT)
}

fn write_and_parse_on_port(chain: Option<&str>, port: u16) -> (bool, serde_json::Value) {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("dispatch-statusline.json");
    let changed = write_settings_file(&path, Path::new("/d/rl.json"), chain, port, None).unwrap();
    let v = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    (changed, v)
}

/// Every dispatch-spawned session is told which board it belongs to, so
/// the Claude Code hooks running inside it can reach one that is not on
/// the default port. Without this a board started with `--port` is up and
/// serving while every one of its agents' hooks fails — see
/// `HookDelivery` in `docs/specs/agent-health.allium`.
#[test]
fn tells_the_session_which_board_it_belongs_to() {
    let (_, v) = write_and_parse_on_port(None, 8899);
    assert_eq!(
        v["env"]["DISPATCH_PORT"], "8899",
        "the session must carry its board's port, not the default"
    );
}

/// The port is part of what the file says, so a board on a different port
/// finds the file out of date rather than inheriting the last board's.
/// `OneDefinitionOfOutOfDate` again: the drift check reads the same bytes
/// the writer would produce.
#[test]
fn a_different_board_port_is_drift() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("dispatch-statusline.json");
    let snapshot = Path::new("/d/rl.json");
    write_settings_file(&path, snapshot, None, 3142, None).unwrap();
    assert!(settings_up_to_date(&path, snapshot, None, 3142, None));
    assert!(
        !settings_up_to_date(&path, snapshot, None, 8899, None),
        "a board on another port must see the file as out of date"
    );
}

#[test]
fn writes_valid_settings_json() {
    let (changed, v) = write_and_parse(Some("cs"));
    assert!(changed);
    assert_eq!(v["statusLine"]["type"], "command");
    assert_eq!(
        v["statusLine"]["command"],
        "dispatch statusline --snapshot '/d/rl.json' --chain 'cs'"
    );
}

#[test]
fn writes_sandbox_disabled_with_no_other_keys() {
    let (_, v) = write_and_parse(None);
    assert_eq!(
        v["sandbox"],
        json!({"enabled": false}),
        "the sandbox is fully disabled for dispatch-spawned sessions — \
         see SandboxDisabledForDockerAndUnixSockets in dispatch.allium; \
         no other sandbox sub-key should be written since they're inert \
         once disabled"
    );
}

#[test]
fn write_is_idempotent() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("dispatch-statusline.json");
    assert!(write_settings_file(
        &path,
        Path::new("/d/rl.json"),
        Some("cs"),
        crate::DEFAULT_PORT,
        None,
    )
    .unwrap());
    assert!(
        !write_settings_file(
            &path,
            Path::new("/d/rl.json"),
            Some("cs"),
            crate::DEFAULT_PORT,
            None,
        )
        .unwrap(),
        "second identical write must report no change"
    );
}

/// The one thing this file owns about writing: that it goes through the shared
/// helper at all rather than a bare `fs::write`. The write-if-changed contract
/// itself — exact-bytes comparison included — is asserted where it lives, in
/// `src/setup/mod.rs`.
#[test]
fn write_creates_missing_parent_directories() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("claude").join("dispatch-statusline.json");
    assert!(write_settings_file(
        &path,
        Path::new("/d/rl.json"),
        None,
        crate::DEFAULT_PORT,
        None
    )
    .unwrap());
    assert!(path.exists());
}

#[test]
fn write_reports_change_when_chain_changes() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("dispatch-statusline.json");
    write_settings_file(
        &path,
        Path::new("/d/rl.json"),
        Some("old"),
        crate::DEFAULT_PORT,
        None,
    )
    .unwrap();
    assert!(write_settings_file(
        &path,
        Path::new("/d/rl.json"),
        Some("new"),
        crate::DEFAULT_PORT,
        None,
    )
    .unwrap());
}

// --- ReviewTaskAutoModeRules (docs/specs/dispatch.allium) ---

const REVIEW_TAGS: [crate::models::TaskTag; 3] = [
    crate::models::TaskTag::Dependabot,
    crate::models::TaskTag::ReleasePlease,
    crate::models::TaskTag::PrReview,
];

fn content(tag: Option<crate::models::TaskTag>) -> serde_json::Value {
    serde_json::from_str(&settings_content(Path::new("/d/rl.json"), Some("cs"), 3142, tag).unwrap())
        .unwrap()
}

#[test]
fn the_shared_file_carries_no_auto_mode_rules() {
    let v = content(None);
    assert!(v.get("autoMode").is_none(), "got: {v}");
    assert!(v.get("permissions").is_none(), "got: {v}");
}

/// `AReviewTaskLaunchesWithItsTagsSettingsFile`: `claude` keeps only the last
/// `--settings` file, so a tag file is the shared file whole plus its rules.
#[test]
fn a_review_tag_file_is_the_shared_file_plus_an_auto_mode_section() {
    let shared = content(None);
    for tag in REVIEW_TAGS {
        let mut v = content(Some(tag));
        let auto_mode = v.as_object_mut().unwrap().remove("autoMode");
        assert!(auto_mode.is_some(), "{tag:?}: no autoMode section");
        assert_eq!(
            v, shared,
            "{tag:?}: everything but autoMode must match the shared file"
        );
    }
}

/// `TheTagFileAllowsApprovingAndMergingItsOwnBotPr`: one list, the defaults
/// kept, then the tag's merge rule and the relayed decision rule.
#[test]
fn a_review_tag_file_allows_only_its_merge_rule_and_the_relay_rule() {
    for tag in REVIEW_TAGS {
        let v = content(Some(tag));
        let auto_mode = v["autoMode"].as_object().unwrap();
        assert_eq!(
            auto_mode.keys().collect::<Vec<_>>(),
            ["allow"],
            "{tag:?}: allow is the only list"
        );
        let allow: Vec<&str> = auto_mode["allow"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e.as_str().unwrap())
            .collect();
        assert_eq!(allow.len(), 3, "{tag:?}: got {allow:?}");
        assert_eq!(
            allow[0], "$defaults",
            "{tag:?}: the built-in allow entries stay"
        );
        for rule in &allow[1..] {
            for needle in ["gh pr review", "--approve", "gh pr merge", "--admin"] {
                assert!(
                    rule.contains(needle),
                    "{tag:?}: {needle:?} missing from {rule}"
                );
            }
        }
        assert!(
            allow[1].contains("major"),
            "{tag:?}: majors stay with a person: {}",
            allow[1]
        );
        assert!(allow[2].contains("orchestrator"), "{tag:?}: {}", allow[2]);
    }
}

/// The classifier sees the task prompt, so both rules hold the author to the
/// bot logins it names (dispatch.allium:
/// `TheTagFileAllowsApprovingAndMergingItsOwnBotPr`), not to a bot's kind.
#[test]
fn both_rules_hold_the_author_to_the_bots_the_prompt_names() {
    for tag in REVIEW_TAGS {
        let v = content(Some(tag));
        for rule in [&v["autoMode"]["allow"][1], &v["autoMode"]["allow"][2]] {
            let rule = rule.as_str().unwrap();
            assert!(
                rule.contains("one of the bot logins the task prompt names"),
                "{tag:?}: {rule}"
            );
            assert!(!rule.contains("Renovate or Dependabot"), "{tag:?}: {rule}");
            assert!(
                !rule.contains("such as the kognic-github-app"),
                "{tag:?}: {rule}"
            );
        }
        let merge = v["autoMode"]["allow"][1].as_str().unwrap();
        assert!(
            merge.contains("says no bot is configured"),
            "{tag:?}: an empty list never allows the merge: {merge}"
        );
    }
}

#[test]
fn each_review_tag_has_its_own_merge_rule() {
    let rules: Vec<String> = REVIEW_TAGS
        .iter()
        .map(|t| {
            content(Some(*t))["autoMode"]["allow"][1]
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect();
    assert_ne!(rules[0], rules[1]);
    assert_ne!(rules[0], rules[2]);
    assert_ne!(rules[1], rules[2]);
}

#[test]
fn the_settings_files_are_the_shared_one_and_one_per_review_tag() {
    let dir = Path::new("/c");
    let files = settings_files(dir);
    let names: Vec<(String, Option<crate::models::TaskTag>)> = files
        .iter()
        .map(|(p, t)| (p.strip_prefix(dir).unwrap().display().to_string(), *t))
        .collect();
    assert_eq!(
        names,
        [
            ("dispatch-statusline.json".to_string(), None),
            (
                "dispatch-pr-review.json".to_string(),
                Some(crate::models::TaskTag::PrReview)
            ),
            (
                "dispatch-dependabot.json".to_string(),
                Some(crate::models::TaskTag::Dependabot)
            ),
            (
                "dispatch-release-please.json".to_string(),
                Some(crate::models::TaskTag::ReleasePlease)
            ),
        ]
    );
}

#[test]
fn each_merge_rule_renders_every_template_field() {
    for tag in REVIEW_TAGS {
        let rule = content(Some(tag))["autoMode"]["allow"][1]
            .as_str()
            .unwrap()
            .to_string();
        assert!(!rule.contains('{'), "{tag:?}: unfilled field in {rule}");
    }
}
