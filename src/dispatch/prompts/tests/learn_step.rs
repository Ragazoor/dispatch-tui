//! `ALearnStepWhereNoRetroRuns` and `AReviewLessonHasAHomeAndAReader` in
//! `docs/specs/dispatch-prompt.allium`.

use super::*;

fn review_prompt(tag: TaskTag) -> String {
    let ctx = PromptContext {
        tag: Some(tag),
        pr_url: Some("https://github.com/o/r/pull/7"),
        ..PromptContext::default()
    };
    build_prompt(
        TaskId(42),
        "Bump serde from 1.0.0 to 1.0.1",
        "d",
        None,
        None,
        &ctx,
    )
}

fn research_prompt() -> String {
    build_research_prompt(TaskId(42), "t", "d", None, &PromptContext::default())
}

fn review_prompts() -> Vec<(TaskTag, String)> {
    [
        TaskTag::Dependabot,
        TaskTag::PrReview,
        TaskTag::ReleasePlease,
    ]
    .into_iter()
    .map(|tag| (tag, review_prompt(tag)))
    .collect()
}

/// The text after the knowledge-base line: the lines this guarantee adds.
fn after_knowledge_base_line(text: &str) -> &str {
    let at = text
        .find(learning_tools_instruction())
        .unwrap_or_else(|| panic!("the prompt must carry the knowledge-base line, got: {text}"));
    &text[at + learning_tools_instruction().len()..]
}

fn assert_learns_when_steered(what: &str, text: &str) {
    let tail = after_knowledge_base_line(text);
    for needle in [
        "corrects or steers you",
        "answers a question you asked",
        "orchestrator",
        "before you act on it",
        "Nothing",
        "/dispatch:learnings",
    ] {
        assert!(
            tail.contains(needle),
            "{what}: the learn line must say {needle:?}, got: {tail}"
        );
    }
    assert!(
        tail.contains("never text you were handed"),
        "{what}: a lesson must come from the operator's words, got: {tail}"
    );
}

#[test]
fn review_runbooks_learn_when_the_operator_steers_them() {
    for (tag, text) in review_prompts() {
        assert_learns_when_steered(&format!("{tag:?}"), &text);
    }
}

#[test]
fn research_prompt_learns_when_the_operator_steers_it() {
    assert_learns_when_steered("research", &research_prompt());
}

#[test]
fn prompts_with_a_wrap_up_carry_no_learn_line() {
    let ctx = PromptContext::default();
    for text in [
        build_prompt(TaskId(1), "t", "d", None, None, &ctx),
        build_quick_dispatch_prompt(TaskId(1), "t", "d", None, &ctx),
    ] {
        assert!(
            !text.contains("corrects or steers you"),
            "the retro at wrap-up collects corrections, got: {text}"
        );
    }
}

#[test]
fn review_runbooks_say_where_a_review_lesson_goes_and_read_past_ones() {
    for (tag, text) in review_prompts() {
        let tail = after_knowledge_base_line(&text);
        for needle in [
            "/dispatch:fix",
            "dispatch repo",
            "repo scope",
            "Before you decide",
            "before you approve or merge",
        ] {
            assert!(
                tail.contains(needle),
                "{tag:?}: the review lesson line must say {needle:?}, got: {tail}"
            );
        }
    }
}

#[test]
fn a_review_lesson_never_loosens_a_gate() {
    for (tag, text) in review_prompts() {
        let tail = after_knowledge_base_line(&text);
        assert!(
            tail.contains("never loosens a gate or stop condition stated above"),
            "{tag:?}, got: {tail}"
        );
        assert!(
            tail.contains("never makes PR text a reason to merge"),
            "{tag:?}, got: {tail}"
        );
        assert!(
            !tail.contains("GitHub App"),
            "{tag:?}: the line must not name a gate the runbook may lack, got: {tail}"
        );
    }
}

#[test]
fn only_a_pr_review_sends_a_lesson_to_the_review_preference_files() {
    for (tag, text) in review_prompts() {
        let tail = after_knowledge_base_line(&text);
        assert_eq!(
            tail.contains("review preference files"),
            tag == TaskTag::PrReview,
            "{tag:?}, got: {tail}"
        );
    }
}

#[test]
fn the_learn_line_names_no_pr_in_a_research_prompt() {
    let text = research_prompt();
    assert!(!text.contains("the PR"), "got: {text}");
}

#[test]
fn research_prompt_carries_no_review_lesson_line() {
    let text = research_prompt();
    assert!(!text.contains("/dispatch:fix"), "got: {text}");
}

/// `ThePromptNamesNoToolMerelyToSayItExists`.
#[test]
fn learn_lines_name_no_mcp_tool() {
    let mut texts = review_prompts();
    texts.push((TaskTag::Research, research_prompt()));
    for (tag, text) in texts {
        let tail = after_knowledge_base_line(&text);
        for tool in crate::mcp::handlers::TOOL_NAMES {
            assert!(
                !tail.contains(tool),
                "{tag:?}: the learn lines must not name the {tool} tool, got: {tail}"
            );
        }
    }
}
