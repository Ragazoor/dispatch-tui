//! Whether the board's rows are a complete subscription.

use crate::sync::SharedRows;

fn seeded(rows: &SharedRows) -> bool {
    rows.orchestrator_tick(&[], "", "").is_some()
}

#[test]
fn rows_are_seeded_only_between_an_applied_subscription_and_the_next_clear() {
    let rows = SharedRows::new();
    assert!(!seeded(&rows), "nothing applied yet");

    rows.mark_seeded();
    assert!(seeded(&rows));

    rows.clear();
    assert!(!seeded(&rows), "a lost connection takes the rows with it");
}

#[test]
fn each_seeding_of_the_rows_has_its_own_number() {
    let rows = SharedRows::new();
    assert_eq!(rows.seeding(), None, "nothing applied yet");

    rows.mark_seeded();
    let first = rows.seeding().expect("seeded");
    rows.mark_seeded();
    assert_eq!(rows.seeding(), Some(first), "the same subscription");

    rows.clear();
    assert_eq!(rows.seeding(), None);
    rows.mark_seeded();
    assert_ne!(rows.seeding(), Some(first), "a reseed is another seeding");
}

#[test]
fn a_noticed_drop_unseeds_the_rows_it_leaves_in_place() {
    let rows = SharedRows::new();
    rows.mark_seeded();
    let before = rows.changed();

    rows.mark_unseeded();

    assert!(!seeded(&rows));
    assert!(before.has_changed().unwrap(), "a waiter on the rows wakes");
}
