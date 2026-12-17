use super::*;

// obligation: rule-success.ConsultAdvisor
// obligation: AdvisorSession.ContextStaysInTheHarness
#[test]
fn advisor_prefers_native_context_only_on_the_requested_model() {
    let body = skill_body("advisor");
    let claude = section_after(body, "## Claude Code").unwrap();
    assert!(claude.contains("built-in"));
    assert!(claude.contains("advisorModel"));
    assert!(claude.contains(r#"model: "fable""#));
    let codex = section_after(body, "## Codex").unwrap();
    let (fork, brief) = codex.split_once(r#"fork_turns: "none""#).unwrap();
    assert!(fork.contains("gpt-6.3-astra"));
    assert!(fork.contains(r#"fork_turns: "all""#));
    assert!(!fork.contains("model:"));
    assert!(brief.contains(r#"model: "gpt-6.3-astra""#));
    assert!(brief.contains("fork_context: false"));
    assert!(body.contains("transcript"));
}

// obligation: AdvisorSession.OneConsultationOnRequest
#[test]
fn advisor_is_on_demand_and_reports_failure() {
    let body = skill_body("advisor");
    assert!(body.contains("no arguments"));
    assert!(body.contains("at most once"));
    assert!(body.contains("unavailable"));
    assert!(body.contains("do not retry"));
}

// obligation: AdvisorSession.AdviceOnly
#[test]
fn advisor_delegates_only_a_second_opinion() {
    let instructions = section_after(skill_body("advisor"), "## Brief").unwrap();
    for term in [
        "no tools",
        "do not edit",
        "delegate",
        "recommendation",
        "risk",
        "next check",
    ] {
        assert!(
            instructions.contains(term),
            "missing advisor constraint: {term}"
        );
    }
}
