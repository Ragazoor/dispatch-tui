use super::*;

/// The operator-voice skill body with every run of whitespace folded to one
/// space, so a phrase the Markdown wraps across lines still matches.
fn voice_text() -> String {
    folded(skill_body("operator-voice"))
}

fn folded(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// /operator-voice drafts text in the operator's voice and learns from the
/// edits. Each guarantee of `VoiceSession` in
/// `docs/specs/operator-voice-skill.allium` is pinned here by the words in
/// `SKILL.md` that hold it; the skill is followed by an agent, so the text is
/// the behaviour a test can pin.
#[test]
fn operator_voice_skill_text_holds_each_session_guarantee() {
    let content = voice_text();
    for (guarantee, needle) in [
        (
            "VoiceInvocation",
            "I'm using the operator-voice skill to draft this.",
        ),
        (
            "ContextFolderComesFromTheEnvironment",
            "`$DISPATCH_VOICE_CONTEXT`",
        ),
        (
            "ContextFolderComesFromTheEnvironment",
            "`~/.local/share/dispatch/voice-context`",
        ),
        ("ContextFolderComesFromTheEnvironment", "`realpath`"),
        ("RulesBeforeSamples", "Read `rules.md` first"),
        ("RulesBeforeSamples", "then every file in `samples/`"),
        (
            "RulesBeforeSamples",
            "Tell the user which files you loaded, by the resolved path",
        ),
        (
            "FirstRunOffersASeed",
            "offer to build it from the user's own writing",
        ),
        ("FirstRunOffersASeed", "do not fall back to the default"),
        ("SeedIsTheOperatorsOwnWriting", "`gh api user --jq .login`"),
        (
            "SeedIsTheOperatorsOwnWriting",
            "`<!-- pr-monitoring: ignore -->`",
        ),
        (
            "SeedIsTheOperatorsOwnWriting",
            "strike any that are not theirs",
        ),
        ("MissingFolderStillDrafts", "draft without a voice"),
        ("MissingFolderStillDrafts", "skip step 3"),
        ("DraftMatchesItsKind", "samples of the same kind"),
        ("ReplySaysWhatChanged", "says what changed, not how"),
        ("ReplySaysWhatChanged", "credit the reviewer"),
        ("PraiseGetsNoReply", "only praises gets no reply"),
        ("DraftStaysInChat", "Show the draft in the chat only"),
        ("DraftStaysInChat", "Never post, send or schedule it"),
        (
            "AnnouncementIsAnIntroAndTheList",
            "one intro line and the list, with nothing under it",
        ),
        ("LinksAreMarkdown", "a Markdown link, `[text](url)`"),
        ("LinksAreMarkdown", "never Slack's `<url|text>` form"),
        ("SampleIsVerbatim", "the final text verbatim"),
        ("RuleEditsNeedARepeat", "in two or more messages"),
        (
            "RulesNeedARepeat",
            "Write a rule only for a pattern two or more samples show",
        ),
        (
            "RuleEditsNeedARepeat",
            "A single edit goes into `observations.md` only",
        ),
        (
            "ProposalsShowPathAndLines",
            "the absolute path and the exact lines",
        ),
        (
            "ProposalsShowPathAndLines",
            "Write only after the user approves",
        ),
        (
            "NeverTidiesTheOperatorsWords",
            "Do not tidy the user's grammar or capitalisation",
        ),
        ("NeverCommitsInTheFolder", "Do not commit in that folder"),
    ] {
        assert!(
            content.contains(needle),
            "operator-voice skill must hold {guarantee}: missing {needle:?}"
        );
    }
    let at = |needle: &str| {
        content
            .find(needle)
            .unwrap_or_else(|| panic!("operator-voice skill must mention {needle}"))
    };
    // Load, then seed, then draft, then learn (RulesBeforeSamples,
    // FirstRunOffersASeed, DraftStaysInChat, SampleIsVerbatim).
    assert!(
        at("Read `rules.md` first") < at("offer to build it from the user's own writing")
            && at("offer to build it from the user's own writing")
                < at("Show the draft in the chat only")
            && at("Show the draft in the chat only") < at("the final text verbatim"),
        "operator-voice skill must load, then seed, then draft, then learn"
    );
}

/// The skill's name is not bare `voice`, which kognic-slides ships too
/// (VoiceInvocation), and its description reaches every text written in the
/// operator's place, not only Slack.
#[test]
fn operator_voice_skill_is_named_apart_and_triggers_on_any_text() {
    let content = skill_body("operator-voice");
    assert!(
        content.contains("\nname: operator-voice\n"),
        "the skill's frontmatter name must be operator-voice"
    );
    assert!(
        PLUGIN_DIR.get_dir("skills/voice").is_none(),
        "no skill may be named bare voice"
    );
    let front = folded(
        content
            .split("\n---\n")
            .next()
            .expect("the skill has frontmatter"),
    );
    for needle in ["PR comment", "review reply", "Slack", "email"] {
        assert!(
            front.contains(needle),
            "operator-voice description must name {needle:?}"
        );
    }
}

/// Skills that write words the operator posts as their own borrow the voice
/// (BorrowedVoice: OtherSkillsBorrowTheVoice).
#[test]
fn skills_that_write_for_the_operator_name_operator_voice() {
    for (skill, reference) in [
        ("pr-monitoring", "the `operator-voice` skill"),
        ("preference-review", "/dispatch:operator-voice"),
    ] {
        assert!(
            skill_body(skill).contains(reference),
            "{skill} must point to the operator-voice skill where it writes for the operator"
        );
    }
}
