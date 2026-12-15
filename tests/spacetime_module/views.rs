//! The views against a live store (`docs/architecture.md`: "Read enforcement:
//! views"). The scenario and its expected rows are the ones
//! `src/sync/memory_caller/tests/views.rs` runs over the in-memory store, so
//! the module and its double are held to one answer. Every view serves every
//! row but the unseen marks and bookmarks (`sync.allium:
//! SubscribeOnceIdentityIsSettled`).
//!
//! Run as the publisher identity: views do not exempt the operator.

use super::*;
use crate::common::spacetime_instance::column_values;

fn epic_by(id: i64, parent: i64, creator: &str) -> serde_json::Value {
    let mut e = epic_json(id, &format!("epic {id}"), "backlog", parent);
    e["created_by"] = serde_json::json!(creator);
    e
}

fn ids(instance: &Instance, view: &str) -> Vec<String> {
    column_values(instance, &format!("SELECT id FROM {view}"))
}

/// Epic 1 is mine; epic 2 under it is `bob`'s, epic 3 under that is `bob`'s
/// too, epic 4 is `bob`'s child of 1, and epic 5 is a root of `bob`'s. Task 10 ("visible") is mine in epic 1, task 11
/// ("hidden") `bob`'s in epic 2, task 12 ("elsewhere") `bob`'s in epic 5.
pub(super) fn seed_scenario(instance: &Instance, me: &str, bob: &str) {
    call_ok(
        instance,
        "seed_epics",
        serde_json::json!([
            epic_by(1, 0, me),
            epic_by(2, 1, bob),
            epic_by(3, 2, bob),
            epic_by(4, 1, bob),
            epic_by(5, 0, bob),
        ]),
    );
    let mut visible = task_json(10, "visible", "backlog", 1, "");
    visible["created_by"] = serde_json::json!(me);
    let mut hidden = task_json(11, "hidden", "backlog", 2, "");
    hidden["created_by"] = serde_json::json!(bob);
    let mut elsewhere = task_json(12, "elsewhere", "backlog", 5, "");
    elsewhere["created_by"] = serde_json::json!(bob);
    call_ok(
        instance,
        "seed_tasks",
        serde_json::json!([visible, hidden, elsewhere]),
    );
}

#[test]
fn the_views_serve_every_epic_and_task_whoever_made_it() {
    if !spacetime_available_or_skip() {
        return;
    }
    let instance = published_instance();
    let me = instance.identity();
    // The second identity exists once it has made a call.
    let named = instance.call_as("bob", "set_display_name", &["\"Bob\""]);
    assert!(named.status.success(), "{}", describe(&named));
    let bob = instance.identity_as("bob");
    seed_scenario(&instance, &me, &bob);

    assert_eq!(
        ids(&instance, "own_epics"),
        [1, 2, 3, 4, 5].map(|n| key(n).to_string())
    );
    assert_eq!(
        ids(&instance, "own_tasks"),
        [10, 11, 12].map(|n| key(n).to_string())
    );
}
