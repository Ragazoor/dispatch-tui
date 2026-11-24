use super::*;

/// The learnings skill body with every run of whitespace folded to one space,
/// so a phrase the Markdown wraps across lines still matches.
fn learnings_text() -> String {
    skill_body("learnings")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// /learnings is followed by an agent, so the words in `SKILL.md` are the
/// behaviour a test can pin. Each guarantee of `LearningsSkillSession` in
/// `docs/specs/learnings-skill.allium` that has no dedicated test in
/// `skill_workflow.rs` is pinned here by the words that hold it.
#[test]
fn learnings_skill_text_holds_each_session_guarantee() {
    let content = learnings_text();
    for (guarantee, needle) in [
        (
            "AnnouncesItself",
            "I'm using the learnings skill to interact with the knowledge base.",
        ),
        ("QueryDirectlyWhenUnclear", "call `learning_search` directly"),
        (
            "QueryDirectlyWhenUnclear",
            "Do that when anything is unclear — before guessing or asking.",
        ),
        (
            "TagFilterOnlyForAKnownTag",
            "Reach for `tag_filter` only when you already know the tag you want.",
        ),
        (
            "TagFilterOnlyForAKnownTag",
            "It is a soft score boost rather than a hard filter",
        ),
        (
            "RateAtTheMomentOfActing",
            "When you act on an entry `learning_search` returned to you, rate it at that moment",
        ),
        (
            "VerdictsMeanWhatTheySay",
            "Use `helped` when the entry saved you from a pitfall or guided a decision",
        ),
        (
            "VerdictsMeanWhatTheySay",
            "`wrong` when it misled you or is out of date",
        ),
        (
            "NotApplicableForAnEntryThatDidNotFit",
            "use `not_applicable`",
        ),
        (
            "NotApplicableForAnEntryThatDidNotFit",
            "tells the store the entry was read and did not fit",
        ),
        (
            "SkimmedResultsAreNotRated",
            "Don't rate `learning_search` results you skimmed and didn't act on.",
        ),
        (
            "ClearlyWrongIsDeleted",
            "An entry that is clearly wrong should be deleted instead.",
        ),
        (
            "ClearlyWrongIsDeleted",
            "Use `learning_search` first to find the entry's ID",
        ),
        (
            "ReflectBeforeFinishing",
            "Before finishing a task, ask: *Did I discover anything non-obvious that a future agent would benefit from knowing?*",
        ),
        ("RecordingCasesAreListed", "### Record if:"),
        ("RecordingCasesAreListed", "**landscape understanding**"),
        ("RecordingCasesAreListed", "**convention**"),
        ("RecordingCasesAreListed", "**workflow pattern**"),
        ("RecordingCasesAreListed", "**procedural step**"),
        (
            "KindScopeAndSummaryFollowTheRecordingFile",
            "how to write the one-sentence summary",
        ),
        (
            "RecordingDetailIsReadFirst",
            "Read `references/recording.md`",
        ),
        ("RepoHomeFirst", "### Repo home first"),
        (
            "RepoHomeFirst",
            "write it there in this change and record nothing",
        ),
        ("RepoHomeFirst", "The store is an inbox"),
        (
            "ProposeToTheOperator",
            "Would it still hold in another repo?",
        ),
        (
            "ProposeToTheOperator",
            "propose the exact line for the operator's global rules",
        ),
    ] {
        assert!(
            content.contains(needle),
            "{guarantee}: the learnings skill must contain {needle:?}"
        );
    }
}

/// RecordingDetailIsReadFirst: the "Before calling `learning_record`" step
/// must come before the call is described as available, and the file it names
/// must ship with the skill, or the instruction points at nothing.
#[test]
fn learnings_skill_reads_a_recording_file_that_ships() {
    let (name, _) =
        reference_containing("learnings", "### Do NOT record:", "the Do NOT record list");
    assert!(
        skill_body("learnings").contains(&format!("references/{name}")),
        "SKILL.md must cite references/{name}, where the Do NOT record list lives"
    );
}

/// TheKnowledgeBaseIsPulledNotPushed (`docs/specs/dispatch-prompt.allium`):
/// no prompt carries knowledge-base entries, so no skill may send an agent to
/// rate a prompt block. RecordingCasesAreListed: a preference the operator
/// states is not a recording case (`preferences.allium: TheStoreKeepsNoPreference`).
#[test]
fn knowledge_skills_name_no_prompt_block_and_record_no_preference() {
    for skill in ["learnings", "retro", "wrap-up"] {
        let text = skill_body(skill)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        for stale in ["Validated knowledge", "injected into", "injecting"] {
            assert!(
                !text.contains(stale),
                "the {skill} skill must not mention {stale:?}: nothing puts entries in a prompt"
            );
        }
    }
    assert!(
        !learnings_text().contains("**preference**"),
        "a stated preference is sorted, not recorded"
    );
}
