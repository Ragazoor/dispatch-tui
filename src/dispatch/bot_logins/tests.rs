use super::*;

fn parse(text: &str) -> Result<BotLogins> {
    BotLogins::parse(text)
}

#[test]
fn the_shipped_bots_conf_holds_two_empty_lists_despite_its_commented_examples() {
    let logins = parse(include_str!("../../../scripts/bots.conf")).unwrap();
    assert_eq!(logins, BotLogins::default());
}

#[test]
fn reads_one_line_and_multi_line_lists_with_quotes_and_comments() {
    let logins = parse(
        "#!/usr/bin/env bash\n\
         BOT_AUTHORS=(\"app/kognic-renovate\" 'app/dependabot') # deps\n\
         RELEASE_BOT_AUTHORS=(\n\
           # the release bot\n\
           \"app/kognic-gha-release-bot\"\n\
           app/release-please_2.x\n\
         )\n",
    )
    .unwrap();
    assert_eq!(
        logins.dependency_bots(),
        BotList::Configured(&[
            "app/kognic-renovate".to_string(),
            "app/dependabot".to_string()
        ])
    );
    assert_eq!(
        logins.release_bots(),
        ["app/kognic-gha-release-bot", "app/release-please_2.x"]
    );
}

#[test]
fn an_absent_file_is_two_empty_lists() {
    let dir = tempfile::tempdir().unwrap();
    let logins = BotLogins::read(&dir.path().join("bots.conf")).unwrap();
    assert_eq!(logins, BotLogins::default());
}

#[test]
fn an_unreadable_file_is_an_error_naming_it() {
    let dir = tempfile::tempdir().unwrap();
    let err = BotLogins::read(dir.path()).unwrap_err();
    assert!(
        format!("{err:#}").contains(&dir.path().display().to_string()),
        "{err:#}"
    );
}

#[test]
fn every_entry_not_in_the_app_form_is_named_with_its_list() {
    let err = parse(
        "BOT_AUTHORS=(\"dependabot[bot]\" \"app/good\")\nRELEASE_BOT_AUTHORS=(\"renovate\")\n",
    )
    .unwrap_err()
    .to_string();
    assert!(
        err.contains("BOT_AUTHORS entry \"dependabot[bot]\""),
        "{err}"
    );
    assert!(
        err.contains("RELEASE_BOT_AUTHORS entry \"renovate\""),
        "{err}"
    );
    assert!(!err.contains("app/good"), "{err}");
}

#[test]
fn a_bot_on_both_lists_is_refused_ignoring_case() {
    let err = parse("BOT_AUTHORS=(\"app/shared\")\nRELEASE_BOT_AUTHORS=(\"app/Shared\")\n")
        .unwrap_err()
        .to_string();
    assert!(err.contains("both"), "{err}");
}

#[test]
fn a_line_that_is_not_a_list_or_a_comment_is_refused() {
    for text in [
        "source other.conf\n",
        "OTHER=(\"app/x\")\n",
        "BOT_AUTHORS=(\"$BOT\")\n",
        "BOT_AUTHORS=(\"app/x\"\n",
        "BOT_AUTHORS=(\"app/x\") extra\n",
    ] {
        assert!(parse(text).is_err(), "accepted {text:?}");
    }
}

#[test]
fn an_empty_dependency_list_names_the_default_bot() {
    assert_eq!(
        BotLogins::NONE.dependency_bots(),
        BotList::Default(FALLBACK_DEPENDENCY_BOT)
    );
}

#[test]
fn the_default_never_names_a_release_bot() {
    let logins = parse("RELEASE_BOT_AUTHORS=(\"app/Kognic-Renovate\")\n").unwrap();
    assert_eq!(logins.dependency_bots(), BotList::Configured(&[]));
}
