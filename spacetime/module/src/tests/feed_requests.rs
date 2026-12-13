//! The feed-request rules (`feed_request.rs`) as pure functions over rows.
//! The table writes are pinned by `spacetime/module-tests/tests/feed_requests.rs`.

use super::*;

fn epic(command: &str) -> Epic {
    Epic {
        id: 3,
        feed_command: command.into(),
        ..blank_epic()
    }
}

#[test]
fn a_refresh_request_is_decided_in_the_order_a_caller_is_told() {
    let e = epic("echo");
    assert!(decide_feed_refresh(None, false).is_err());
    assert!(decide_feed_refresh(Some(&epic("")), false).is_err());
    assert_eq!(decide_feed_refresh(Some(&e), false), Ok(RefreshDecision::Write));
    assert_eq!(decide_feed_refresh(Some(&e), true), Ok(RefreshDecision::Coalesced));
}

#[test]
fn claim_and_report_rules() {
    let row = FeedRequest {
        id: 1,
        host: "a".into(),
        state: FEED_REQUESTED.into(),
        ..blank_feed_request()
    };
    let cutoff = "2026-01-01 00:10:00.000";
    assert!(validate_feed_request_claim(&row, cutoff).is_ok());
    let running = claim_feed_request_row(row.clone(), "2026-01-01 00:00:00.000");
    // Claimed before the cutoff: left by a dead board. At or after: still served.
    assert!(validate_feed_request_claim(&running, cutoff).is_ok());
    assert!(validate_feed_request_claim(&running, "2026-01-01 00:00:00.000").is_err());
    assert!(validate_feed_request_report(&row).is_err());
    assert!(validate_feed_request_report(&running).is_ok());
    let done = done_feed_request_row(running, "t2");
    assert_eq!(done.state, FEED_DONE);
    assert!(validate_feed_request_claim(&done, cutoff).is_err());
}

#[test]
fn an_ingest_is_refused_only_for_a_host_other_than_the_claim_holder() {
    assert!(check_ingest_claim(None, "a", 3).is_ok());
    assert!(check_ingest_claim(Some("a"), "a", 3).is_ok());
    assert!(check_ingest_claim(Some("b"), "a", 3).is_err());
}
