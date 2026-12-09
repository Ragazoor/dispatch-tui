use super::*;

/// The pull-request skill body with every run of whitespace folded to one
/// space, so a phrase the Markdown wraps across lines still matches.
fn pull_request_text() -> String {
    skill_body("pull-request")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// /pull-request guides an agent through one PR. Each guarantee of
/// `PullRequestSession` in `docs/specs/pull-request-skill.allium` is pinned
/// here by the words in `SKILL.md` that hold it; the skill is followed by an
/// agent, so the text is the behaviour a test can pin.
#[test]
fn pull_request_skill_text_holds_each_session_guarantee() {
    let content = pull_request_text();
    for (guarantee, needle) in [
        ("ForAHumanWithAMinute", "in about a minute"),
        (
            "UpstreamFixGoesStraightToAPr",
            "open the PR directly and explain the problem in its body",
        ),
        ("DeploysFromTheTaskBranch", "use the task's own branch"),
        (
            "ARevertedPrIsReRunAsANewTask",
            "a re-run is a new task with a new PR",
        ),
        ("RepoRulesComeFirst", "PR template"),
        ("OneChangePerPr", "the whole diff"),
        ("TitleIsOneAction", "72 characters"),
        ("OpeningCarriesThePr", "first 500 characters"),
        ("SaysWhatIsFixedAndWhy", "what is fixed and why"),
        ("SaysWhatIsFixedAndWhy", "near the size of its diff"),
        ("SaysWhatIsFixedAndWhy", "Leave out how it works"),
        ("SaysWhatIsFixedAndWhy", "even when the task asks"),
        ("RepoRulesComeFirst", "not such a rule"),
        ("ShowsTheChangeWhereItHasAShape", "before/after"),
        (
            "ShowsTheChangeWhereItHasAShape",
            "A small config change needs two or three sentences",
        ),
        ("LeavesOutWhatTheReviewerHas", "table of contents"),
        ("OperatorPreferences", "bullet lists"),
        ("OperatorPreferences", "one bold-led bullet per change"),
        ("OperatorPreferences", "dangerous or breaking"),
        (
            "NeverReferencesTheDispatchTask",
            "Do not mention the dispatch task",
        ),
        ("AgentNotesInAComment", "HTML comment"),
        ("OpensAgainstTheBaseBranch", "`--base`"),
        ("NeverForcePushes", "never force-push"),
        ("ReusesAnExistingPr", "already exists"),
        ("KeepsItCurrent", "not a log of review rounds"),
        ("DiffsAgainstTheRemoteBase", "git fetch origin <base>"),
        ("DiffsAgainstTheRemoteBase", "origin/<base>...HEAD"),
        ("AFreshAgentCutsTheDraft", "`dispatch:pr-body-editor`"),
        ("AFreshAgentCutsTheDraft", "none of your own reasons"),
        ("AFreshAgentCutsTheDraft", "publish the body it returns"),
        ("CutLinesStayCut", "put a cut line back only"),
        ("TheEditorKeepsWhatIsNotItsToCut", "the repo's PR template"),
        ("ShowsTheChangeWhereItHasAShape", "Mermaid"),
        ("ShowsTheChangeWhereItHasAShape", "input → output table"),
    ] {
        assert!(
            content.contains(needle),
            "pull-request skill must hold {guarantee}: missing {needle:?}"
        );
    }
}

/// The skill is a guide that leaves room for judgement, not a template: it
/// prescribes no fixed headings or category labels, and it does not shout.
/// See the design decisions at the head of `docs/specs/pull-request-skill.allium`.
#[test]
fn pull_request_skill_is_a_guide_not_a_template() {
    let body = skill_body("pull-request");
    for template in [
        "## Summary",
        "**Breaking Changes**",
        "**New Features**",
        "**Bug Fixes**",
    ] {
        assert!(
            !body.contains(template),
            "pull-request skill must not prescribe a template, found: {template}"
        );
    }
    for shout in ["MUST", "NEVER", "ALWAYS", "CRITICAL", "IMPORTANT"] {
        assert!(
            !body
                .split(|c: char| !c.is_alphanumeric())
                .any(|w| w == shout),
            "pull-request skill is a guide; found the all-caps rule word {shout}"
        );
    }
}

fn pr_body_editor_text() -> String {
    PLUGIN_DIR
        .get_file("agents/pr-body-editor.md")
        .expect("agents/pr-body-editor.md must be embedded")
        .contents_utf8()
        .expect("UTF-8")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// The agent the skill starts and the PR gate counts (`AFreshAgentCutsTheDraft`
/// and `TheEditorKeepsWhatIsNotItsToCut` in
/// `docs/specs/pull-request-skill.allium`; `PrBodyEditorFinished` in
/// `docs/specs/pr-workflow.allium` names it `dispatch:pr-body-editor`).
#[test]
fn pr_body_editor_agent_holds_its_checks() {
    let text = pr_body_editor_text();
    assert!(
        text.starts_with("--- name: pr-body-editor "),
        "frontmatter name"
    );
    for (guarantee, needle) in [
        ("AFreshAgentCutsTheDraft", "would the reviewer miss it"),
        ("AFreshAgentCutsTheDraft", "problem comes first"),
        ("AFreshAgentCutsTheDraft", "first 500 characters"),
        ("AFreshAgentCutsTheDraft", "Mermaid"),
        ("AFreshAgentCutsTheDraft", "each cut line with its reason"),
        ("TheEditorKeepsWhatIsNotItsToCut", "attribution footer"),
        ("TheEditorKeepsWhatIsNotItsToCut", "HTML comment"),
        ("TheEditorKeepsWhatIsNotItsToCut", "PR template"),
        ("TheEditorKeepsWhatIsNotItsToCut", "ADR"),
    ] {
        assert!(
            text.contains(needle),
            "pr-body-editor must hold {guarantee}: missing {needle:?}"
        );
    }
}
