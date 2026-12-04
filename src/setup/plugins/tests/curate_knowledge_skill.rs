use super::*;

/// The curate-knowledge skill body with every run of whitespace folded to one
/// space, so a phrase the Markdown wraps across lines still matches.
fn curate_text() -> String {
    skill_body("curate-knowledge")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Both curators run this skill. Each guarantee of `CurationSkill` in
/// `docs/specs/learnings.allium` is pinned here by the words in `SKILL.md`
/// that hold it, with the inputs another caller sets (GardenerRun).
#[test]
fn curate_knowledge_skill_text_holds_each_curation_guarantee() {
    let content = curate_text();
    for (guarantee, needle) in [
        (
            "OneSortingRuleForBothCurators",
            "Ask these questions in order. The first yes decides.",
        ),
        (
            "OneSortingRuleForBothCurators",
            "**Does a check or test make it needless?**",
        ),
        (
            "OneSortingRuleForBothCurators",
            "**Does its repo have a home for it?**",
        ),
        (
            "OneSortingRuleForBothCurators",
            "**Is it true only for a finished epic or project, stale, or wrong?**",
        ),
        (
            "SortAnEntry",
            "If the home already says it, sort it `delete`.",
        ),
        (
            "SortAnEntry",
            "If the check already exists, sort it `delete`.",
        ),
        (
            "OrchestratorCuratesItsLearnings",
            "Sort each note worth keeping by the same questions.",
        ),
        (
            "OneSortingRuleForBothCurators",
            "**Else, is it about an outside system, or about a repo the operator does not own?** Sort it `keep`.",
        ),
        (
            "MovedEntriesGoWithTheChange",
            "delete each entry with `learning_delete` at its wrap-up on the rebase or pr path",
        ),
        (
            "MovedEntriesGoWithTheChange",
            "On the done path nothing lands, so the entries stay.",
        ),
        ("CuratorsFileTasks", "**Edit no file and commit nothing.**"),
        ("CuratorsFileTasks", "**One fold-in task per repo**"),
        (
            "CuratorsFileTasks",
            "every repo the operator owns, the dispatch repo and your own included",
        ),
        (
            "PreferencesAndDecisionsMove",
            "would it still hold in another repo?",
        ),
        (
            "PreferencesAndDecisionsMove",
            "A preference or decision is never kept otherwise.",
        ),
        (
            "PreferencesAndDecisionsMove",
            "`~/.claude/rules/working-preferences.md`",
        ),
        (
            "PreferencesAndDecisionsMove",
            "delete every listed entry at its wrap-up on any path, approved or declined",
        ),
        (
            "TheSummaryNamesWhatMoved",
            "Name the entries you moved and the fold-in tasks that carry them, the preferences task, the entries you kept and the ones you deleted.",
        ),
        (
            "ANonOwnedRepoIsNoHome",
            "**A repo the operator does not own holds no home for a fold-in.**",
        ),
        (
            "ANonOwnedRepoIsNoHome",
            "or `keep` when the operator does not own that repo",
        ),
        (
            "ANonOwnedRepoIsNoHome",
            "A fold-in in a repo the operator owns that ended on the done path does not count",
        ),
        (
            "ANonOwnedRepoIsNoHome",
            "In a repo the operator owns, if a failing check",
        ),
        ("GardenerRun", "The gardener sorts 20"),
        (
            "GardenerRun",
            "An open epic without an orchestrator holds nothing",
        ),
        ("GardenerRun", "The gardener files under no epic."),
        ("FileFoldInTasks", "never under the done epic itself"),
        (
            "FileFoldInTasks",
            "The orchestrator and the gardener never mark them.",
        ),
        (
            "MarkSortedViaMcp",
            "Never a deleted id: the call is all or nothing",
        ),
        (
            "SortAnEntry",
            "record it again with `learning_record` at repo or user scope, then delete the old one",
        ),
    ] {
        assert!(
            content.contains(needle),
            "curate-knowledge skill must hold {guarantee}: missing {needle:?}"
        );
    }
    let at = |needle: &str| {
        content
            .find(needle)
            .unwrap_or_else(|| panic!("curate-knowledge skill must mention {needle}"))
    };
    assert!(
        at("## Step 3: Sort each entry") < at("## Step 4: File the tasks")
            && at("## Step 4: File the tasks") < at("## Step 5: Store calls")
            && at("1. **Delete**") < at("3. **Mark sorted**"),
        "curate-knowledge skill must sort, then file, then delete before it marks"
    );
}
