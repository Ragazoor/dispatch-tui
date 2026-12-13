//! The feed-request rules (`feed_request.rs`) as pure functions over rows.
//! The table writes are pinned by `spacetime/module-tests/tests/feed_requests.rs`.

use super::*;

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

