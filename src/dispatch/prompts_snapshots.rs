use super::bot_logins::BotLogins;
use super::prompts::{
    build_prompt, build_quick_dispatch_prompt, build_research_prompt, EpicContext, PromptContext,
};
use crate::models::{EpicId, TaskId, TaskTag};

/// A configured bots.conf, so the merge runbooks name real lists.
fn configured_bots() -> BotLogins {
    BotLogins::parse(
        "BOT_AUTHORS=(\"app/kognic-renovate\")\nRELEASE_BOT_AUTHORS=(\"app/kognic-gha-release-bot\")\n",
    )
    .unwrap()
}

fn fixture_epic() -> EpicContext {
    EpicContext {
        epic_id: EpicId(7),
        epic_title: "Auth overhaul".to_string(),
        under_cve_feed: false,
        orchestrator: None,
    }
}

#[test]
fn snapshot_dispatch_prompt_no_plan() {
    let prompt = build_prompt(
        TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f201bae),
        "Fix the authentication bug",
        "Users cannot log in after the password hash migration",
        None,
        None,
        &PromptContext::default(),
    );
    insta::assert_snapshot!(prompt);
}

#[test]
fn snapshot_dispatch_prompt_with_plan() {
    let prompt = build_prompt(
        TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f201bae),
        "Fix the authentication bug",
        "Users cannot log in after the password hash migration",
        Some("/home/user/repo/docs/plans/fix-auth.md"),
        None,
        &PromptContext::default(),
    );
    insta::assert_snapshot!(prompt);
}

#[test]
fn snapshot_dispatch_prompt_with_plan_auto_run() {
    let ctx = PromptContext {
        auto_run_plan: true,
        ..PromptContext::default()
    };
    let prompt = build_prompt(
        TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f201bae),
        "Fix the authentication bug",
        "Users cannot log in after the password hash migration",
        Some("/home/user/repo/docs/plans/fix-auth.md"),
        None,
        &ctx,
    );
    insta::assert_snapshot!(prompt);
}

/// The CVE runbook, in its production shape: a `fix`-tagged feed task hanging
/// under the managed CVE root. The tag is on the fixture because both security
/// feeds set it, and the snapshot is what shows it changes nothing here —
/// `under_cve_feed` is the routing key. See `CveRemediationSkipsTheDesignStep`
/// in `docs/specs/dispatch-prompt.allium`. `fix_pr_linked` is the feed's
/// `fix-pr` label, which it sets beside the description's `Fix PR:` line.
fn cve_prompt(fix_pr_linked: bool) -> String {
    let epic = EpicContext {
        epic_id: EpicId(9),
        epic_title: "CVE".to_string(),
        under_cve_feed: true,
        orchestrator: None,
    };
    let ctx = PromptContext {
        tag: Some(TaskTag::Fix),
        fix_pr_linked,
        ..PromptContext::default()
    };
    let description = if fix_pr_linked {
        "idna accepts Punycode labels that do not produce any non-ASCII output\n\n\
         Fix PR: https://github.com/o/r/pull/7 (Bump idna to 3.7), matched by advisory id"
    } else {
        "idna accepts Punycode labels that do not produce any non-ASCII output"
    };
    build_prompt(
        TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f201bae),
        "[HIGH] dispatch: CVE-2026-1234",
        description,
        None,
        Some(&epic),
        &ctx,
    )
}

#[test]
fn snapshot_dispatch_prompt_cve() {
    insta::assert_snapshot!(cve_prompt(false));
}

/// The same task once the feed has linked an open fix PR: the merge steps
/// replace the hand-written-fix steps.
#[test]
fn snapshot_dispatch_prompt_cve_fix_pr() {
    insta::assert_snapshot!(cve_prompt(true));
}

#[test]
fn snapshot_dispatch_prompt_dependabot() {
    // With a pr_url, the production shape: a feed sets `url` at insert time
    // (AReviewTaggedFeedItemNamesItsPr in docs/specs/feeds.allium).
    let bots = configured_bots();
    let ctx = PromptContext {
        tag: Some(TaskTag::Dependabot),
        pr_url: Some("https://github.com/example/repo/pull/42"),
        bot_logins: &bots,
        ..PromptContext::default()
    };
    let prompt = build_prompt(
        TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f201bae),
        "Bump serde from 1.0.195 to 1.0.197",
        "https://github.com/example/repo/pull/42",
        None,
        None,
        &ctx,
    );
    insta::assert_snapshot!(prompt);
}

#[test]
fn snapshot_dispatch_prompt_with_epic() {
    let epic = fixture_epic();
    let prompt = build_prompt(
        TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f201bae),
        "Fix the authentication bug",
        "Users cannot log in after the password hash migration",
        None,
        Some(&epic),
        &PromptContext::default(),
    );
    insta::assert_snapshot!(prompt);
}

#[test]
fn snapshot_dispatch_prompt_with_plan_and_epic() {
    let epic = fixture_epic();
    let prompt = build_prompt(
        TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f201bae),
        "Fix the authentication bug",
        "Users cannot log in after the password hash migration",
        Some("/home/user/repo/docs/plans/fix-auth.md"),
        Some(&epic),
        &PromptContext::default(),
    );
    insta::assert_snapshot!(prompt);
}

#[test]
fn snapshot_quick_dispatch_prompt() {
    let prompt = build_quick_dispatch_prompt(
        TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f201bae),
        "Quick task",
        "",
        None,
        &PromptContext::default(),
    );
    insta::assert_snapshot!(prompt);
}

#[test]
fn snapshot_research_prompt() {
    let prompt = build_research_prompt(
        TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f201bae),
        "Research async runtimes",
        "Compare tokio vs async-std for our use case",
        None,
        &PromptContext::default(),
    );
    insta::assert_snapshot!(prompt);
}

#[test]
fn snapshot_dispatch_prompt_pr_review() {
    let bots = configured_bots();
    let ctx = PromptContext {
        tag: Some(TaskTag::PrReview),
        bot_logins: &bots,
        ..PromptContext::default()
    };
    let prompt = build_prompt(
        TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f201bae),
        "Review PR: Add new login flow",
        "https://github.com/example/repo/pull/99",
        None,
        None,
        &ctx,
    );
    insta::assert_snapshot!(prompt);
}

#[test]
fn snapshot_dispatch_prompt_release_please() {
    // The production shape: only fetch-reviews.sh creates a release-please
    // task, and it sets a pr url on every one (AReviewTaggedFeedItemNamesItsPr).
    // See RenderReleasePrRunbook in docs/specs/dispatch-prompt.allium.
    let bots = configured_bots();
    let ctx = PromptContext {
        tag: Some(TaskTag::ReleasePlease),
        pr_url: Some("https://github.com/example/repo/pull/77"),
        bot_logins: &bots,
        ..PromptContext::default()
    };
    let prompt = build_prompt(
        TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f201bae),
        "chore(master): release 8.21.10",
        "https://github.com/example/repo/pull/77",
        None,
        None,
        &ctx,
    );
    insta::assert_snapshot!(prompt);
}
