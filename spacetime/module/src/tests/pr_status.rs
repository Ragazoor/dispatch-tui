use super::*;

const LATER: &str = "2026-10-10 12:00:20.000";

fn pr_task(tag: &str) -> Task {
    Task {
        id: 1,
        status: "review".into(),
        sub_status: "awaiting_review".into(),
        url: "https://github.com/acme/repo/pull/7".into(),
        url_type: "pr".into(),
        tag: tag.into(),
        epic_id: 5,
        ..blank_task()
    }
}

/// The sub_status an open PR with this review decision and activity gives an
/// own (untagged) PR task.
fn open(decision: &str, activity: &str) -> String {
    open_on(pr_task(""), decision, activity)
}

fn open_on(task: Task, decision: &str, activity: &str) -> String {
    let before = task.sub_status.clone();
    apply_pr_status(task, "OPEN", decision, activity, LATER)
        .unwrap()
        .map_or(before, |t| t.sub_status)
}

const AUTHOR: &str = "author me\n";

#[test]
fn a_reviewer_comment_marks_commented() {
    let review = format!("{AUTHOR}review sam MEMBER COMMENTED");
    assert_eq!(open("REVIEW_REQUIRED", &review), "commented");
    let comment = format!("{AUTHOR}comment sam MEMBER");
    assert_eq!(open("", &comment), "commented");
}

#[test]
fn comments_from_the_author_or_an_app_do_not_count() {
    let activity = format!(
        "{AUTHOR}comment me OWNER\ncomment github-actions NONE\n\
         review github-advanced-security NONE COMMENTED"
    );
    assert_eq!(open("REVIEW_REQUIRED", &activity), "awaiting_review");
}

#[test]
fn re_requesting_a_reviewer_who_asked_for_changes_marks_review_rerequested() {
    let activity = format!("{AUTHOR}review sam MEMBER CHANGES_REQUESTED\nrequested sam");
    assert_eq!(open("CHANGES_REQUESTED", &activity), "review_rerequested");
}

#[test]
fn re_requesting_a_commenter_clears_commented() {
    let mut task = pr_task("");
    task.sub_status = "commented".into();
    let activity = format!("{AUTHOR}review sam MEMBER COMMENTED\nrequested sam");
    assert_eq!(open_on(task, "REVIEW_REQUIRED", &activity), "review_rerequested");
}

#[test]
fn a_change_request_nobody_re_requested_wins_over_a_re_request() {
    let activity = format!(
        "{AUTHOR}review ann MEMBER CHANGES_REQUESTED\n\
         review bob MEMBER CHANGES_REQUESTED\nrequested ann"
    );
    assert_eq!(open("CHANGES_REQUESTED", &activity), "changes_requested");
}

#[test]
fn a_later_comment_does_not_withdraw_a_change_request() {
    let activity = format!(
        "{AUTHOR}review sam MEMBER CHANGES_REQUESTED\nreview sam MEMBER COMMENTED"
    );
    assert_eq!(open("", &activity), "changes_requested");
}

#[test]
fn a_dismissal_withdraws_the_review_before_it() {
    let activity = format!(
        "{AUTHOR}review sam MEMBER CHANGES_REQUESTED\nreview sam MEMBER DISMISSED"
    );
    assert_eq!(open("", &activity), "awaiting_review");
}

#[test]
fn an_approval_counts_without_branch_protection() {
    let activity = format!("{AUTHOR}review sam MEMBER APPROVED");
    assert_eq!(open("", &activity), "approved");
}

#[test]
fn an_approval_that_needs_company_stays_awaiting_review() {
    let activity = format!("{AUTHOR}review sam MEMBER APPROVED");
    assert_eq!(open("REVIEW_REQUIRED", &activity), "awaiting_review");
}

#[test]
fn an_approval_wins_over_a_comment() {
    let activity = format!("{AUTHOR}review ann MEMBER APPROVED\ncomment bob MEMBER");
    assert_eq!(open("APPROVED", &activity), "approved");
}

#[test]
fn a_re_request_wins_over_an_approval() {
    let activity = format!(
        "{AUTHOR}review ann MEMBER APPROVED\nreview bob MEMBER COMMENTED\nrequested bob"
    );
    assert_eq!(open("APPROVED", &activity), "review_rerequested");
}

#[test]
fn the_review_decision_alone_still_decides_with_no_activity() {
    for (decision, expected) in [
        ("APPROVED", "approved"),
        ("CHANGES_REQUESTED", "changes_requested"),
        ("REVIEW_REQUIRED", "awaiting_review"),
        ("", "awaiting_review"),
    ] {
        assert_eq!(open(decision, ""), expected, "{decision:?}");
    }
}

#[test]
fn a_review_tagged_task_is_never_commented_but_can_be_re_requested() {
    let commented = "author ann\nreview me MEMBER COMMENTED";
    assert_eq!(
        open_on(pr_task("pr-review"), "REVIEW_REQUIRED", commented),
        "awaiting_review"
    );
    let rerequested = "author ann\nreview me MEMBER CHANGES_REQUESTED\nrequested me";
    assert_eq!(
        open_on(pr_task("pr-review"), "CHANGES_REQUESTED", rerequested),
        "review_rerequested"
    );
}

#[test]
fn malformed_activity_is_refused() {
    for activity in [
        "bogus sam",
        "author",
        "review sam MEMBER",
        "comment sam",
        "requested",
    ] {
        assert!(
            validate_pr_status_report("OPEN", "", activity).is_err(),
            "{activity:?}"
        );
        assert!(
            apply_pr_status(pr_task(""), "OPEN", "", activity, LATER).is_err(),
            "{activity:?}"
        );
    }
    assert!(validate_pr_status_report("OPEN", "", "").is_ok());
    assert!(validate_pr_status_report("OPEN", "", "author me\n").is_ok());
}

#[test]
fn the_new_sub_statuses_fit_review_only() {
    for sub_status in ["commented", "review_rerequested"] {
        assert!(validate_sub_status("review", sub_status).is_ok(), "{sub_status}");
        assert!(validate_sub_status("running", sub_status).is_err(), "{sub_status}");
    }
}

#[test]
fn a_first_request_after_a_conversation_comment_is_not_a_re_request() {
    let activity = format!("{AUTHOR}comment sam MEMBER\nrequested sam");
    assert_eq!(open("REVIEW_REQUIRED", &activity), "awaiting_review");
}

#[test]
fn a_reviewers_approval_retires_their_earlier_comments() {
    let review = format!("{AUTHOR}review sam MEMBER COMMENTED\nreview sam MEMBER APPROVED");
    assert_eq!(open("REVIEW_REQUIRED", &review), "awaiting_review");
    let comment = format!("{AUTHOR}review sam MEMBER APPROVED\ncomment sam MEMBER");
    assert_eq!(open("REVIEW_REQUIRED", &comment), "awaiting_review");
}

#[test]
fn a_deleted_account_reads_as_ghost() {
    let activity = format!("{AUTHOR}review ghost NONE COMMENTED\ncomment ghost NONE");
    assert_eq!(open("REVIEW_REQUIRED", &activity), "awaiting_review");
}

#[test]
fn an_unsubmitted_review_counts_as_nothing() {
    let activity = "author ann\nreview me MEMBER PENDING\nrequested me";
    assert_eq!(
        open_on(pr_task("pr-review"), "REVIEW_REQUIRED", activity),
        "awaiting_review"
    );
}
