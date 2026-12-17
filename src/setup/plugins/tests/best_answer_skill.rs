use super::*;

/// The best-answer skill body with quote markers dropped and every run of
/// whitespace folded to one space, so a phrase the Markdown wraps across the
/// lines of its quoted prompt still matches.
fn best_answer_text() -> String {
    skill_body("best-answer")
        .replace("\n>", "\n")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// /dispatch:best-answer hands one hard question to one fresh agent. Each
/// guarantee of `BestAnswerSurface` in `docs/specs/best-answer-skill.allium`
/// is pinned here by the words in `SKILL.md` that hold it.
#[test]
fn best_answer_skill_text_holds_each_session_guarantee() {
    let content = best_answer_text();
    for (guarantee, needle) in [
        (
            "AnnouncesItself",
            "I'm using the best-answer skill to get a considered answer to this.",
        ),
        ("TheGoalIsAgreedFirst", "in order of importance"),
        ("TheGoalIsAgreedFirst", "the asker's own words"),
        ("TheGoalIsAgreedFirst", "the orchestrator you report to"),
        ("TheGoalIsAgreedFirst", "wait for a yes before you start"),
        (
            "TheBriefCarriesNoPreferredAnswer",
            "Leave out your own preferred answer",
        ),
        (
            "OneFreshAgentThinks",
            "one fresh agent with no conversation history",
        ),
        ("OneFreshAgentThinks", "never a fork"),
        ("OneFreshAgentThinks", "Work alone: start no other agents."),
        (
            "GoalAndGuidelinesNotAProcedure",
            "Best means, in this order:",
        ),
        (
            "GoalAndGuidelinesNotAProcedure",
            "Stop when more thinking no longer improves the answer.",
        ),
        (
            "SmallestAnswerWins",
            "the smallest answer that fully meets the first point",
        ),
        (
            "SmallestAnswerWins",
            "try to drop each part. Keep it only if the goal fails without it.",
        ),
        (
            "NothingUnasked",
            "Add no features, advice or actions that the question did not ask for.",
        ),
        (
            "NothingUnasked",
            "name it as an open question. Do not build on it.",
        ),
        ("ReadOnly", "Read only:"),
        ("ReadOnly", "send no messages"),
        ("ReadOnly", "Note `git status`"),
        ("ReadOnly", "check that `git status` is unchanged"),
        ("ShortPlainAnswer", "at most 500 words of plain language"),
        ("ShortPlainAnswer", "\"PROCESS\""),
        ("TheAskerDecides", "the asker decides"),
    ] {
        assert!(
            content.contains(needle),
            "best-answer skill must hold {guarantee}: missing {needle:?}"
        );
    }
}

/// BestAnswerSession.stage: the goal is agreed before the agent starts, and
/// the answer is passed on last.
#[test]
fn best_answer_skill_agrees_the_goal_before_it_starts() {
    let content = skill_body("best-answer");
    let order = [
        "**Announce at start:**",
        "## Agree the goal",
        "## Start one fresh agent",
        "## Pass the answer on",
    ];
    let positions: Vec<usize> = order
        .iter()
        .map(|n| {
            content
                .find(n)
                .unwrap_or_else(|| panic!("best-answer skill must have {n}"))
        })
        .collect();
    assert!(
        positions.windows(2).all(|w| w[0] < w[1]),
        "best-answer must follow the session's stage order: {order:?}"
    );
}
