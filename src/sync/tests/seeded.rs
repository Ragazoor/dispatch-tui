//! Whether the board's rows are a complete subscription.

use crate::sync::SharedRows;

#[test]
fn rows_are_seeded_only_between_an_applied_subscription_and_the_next_clear() {
    let rows = SharedRows::new();
    assert!(!rows.seeded(), "nothing applied yet");

    rows.mark_seeded();
    assert!(rows.seeded());

    rows.clear();
    assert!(!rows.seeded(), "a lost connection takes the rows with it");
}
