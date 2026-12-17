use super::*;

// obligation: rule-success.SimplifyChange
// obligation: SimplifySession.DirectInvocation
#[test]
fn simplify_is_available_standalone_and_keeps_claudes_builtin() {
    let body = skill_body("simplify");
    let (claude, codex) = body.split_once("## Codex").unwrap();
    assert!(claude.contains("Claude Code"));
    assert!(claude.contains("built-in `/simplify`"));
    assert!(codex.contains("any size"));
    assert!(codex.contains("yourself"));
}

// obligation: SimplifySession.CodexReviewsTheCurrentChange
#[test]
fn simplify_reviews_the_whole_change_and_leaves_fixes_uncommitted() {
    let review = section_after(skill_body("simplify"), "## Codex")
        .unwrap()
        .to_lowercase();
    for term in [
        "merge-base",
        "staged",
        "unstaged",
        "untracked",
        "reuse",
        "clarity",
        "efficiency",
        "fix",
        "behaviour",
        "unrelated",
        "do not commit",
    ] {
        assert!(
            review.contains(term),
            "missing Codex review instruction: {term}"
        );
    }
}

// obligation: SimplifySession.ReturnToCaller
#[test]
fn simplify_reports_results_and_resumes_wrap_up() {
    let body = skill_body("simplify");
    assert!(body.contains("checks"));
    assert!(body.contains("nothing to fix"));
    assert!(body.contains("Step 4"));
    assert!(body.contains("without waiting"));
}
