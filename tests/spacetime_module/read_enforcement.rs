//! Every identity receives every row through the views (`sync.allium:
//! SubscribeOnceIdentityIsSettled`), proved against a live store with a
//! second and a third identity. The tables behind the views stay private, so a
//! caller's own SQL cannot reach them; only the module's owner reads them.
//!
//! The scenario is `views::seed_scenario`: epics and tasks made by me and by
//! bob. `carol` made nothing and still receives all of it.

use super::views::seed_scenario;
use super::*;

/// Strings that appear only in rows about the scenario's tasks.
const TASK_TITLES: [&str; 3] = ["\"visible\"", "\"hidden\"", "\"elsewhere\""];

/// Tables that hold work and are not public: only the module's owner may read
/// them, and a caller's own SQL must not reach them.
const PRIVATE_TABLES: [&str; 9] = [
    "subscriptions",
    "tasks",
    "epics",
    "agents",
    "task_watchers",
    "task_subagents",
    "work_packages",
    "workspaces",
    "memberships",
];

fn text(out: &std::process::Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// The store's answer to SQL on a private table, which it words as a missing
/// one. Matched so a dropped connection cannot pass for a refusal.
fn refused_as_private(out: &std::process::Output, table: &str) -> bool {
    let got = text(out);
    got.contains(&format!("no such table: `{table}`")) && got.contains("marked private")
}

#[test]
fn a_person_who_made_nothing_receives_every_task_but_not_the_tables() {
    if !spacetime_available_or_skip() {
        return;
    }
    let instance = published_instance();
    let me = instance.identity();
    for who in ["bob", "carol"] {
        let named = instance.call_as(who, "set_display_name", &[&format!("\"{who}\"")]);
        assert!(named.status.success(), "{}", describe(&named));
    }
    let bob = instance.identity_as("bob");
    seed_scenario(&instance, &me, &bob);

    let out = instance.sql_as("carol", "SELECT * FROM own_tasks");
    assert!(out.status.success(), "{}", describe(&out));
    for title in TASK_TITLES {
        assert!(
            text(&out).contains(title),
            "carol missed {title}: {}",
            text(&out)
        );
    }

    for table in PRIVATE_TABLES {
        let out = instance.sql_as("carol", &format!("SELECT * FROM {table}"));
        assert!(
            !out.status.success() && refused_as_private(&out, table),
            "carol read the private table {table}: {}",
            text(&out)
        );
        for title in TASK_TITLES {
            assert!(
                !text(&out).contains(title),
                "{table} refusal leaked {title}"
            );
        }
    }
}

/// `own_bookmarks` still answers for the caller (`sync.allium:
/// SubscribeOnceIdentityIsSettled`): bob's bookmark reaches bob, not carol.
#[test]
fn a_bookmark_reaches_only_the_person_who_set_it() {
    if !spacetime_available_or_skip() {
        return;
    }
    let instance = published_instance();
    let me = instance.identity();
    for who in ["bob", "carol"] {
        let named = instance.call_as(who, "set_display_name", &[&format!("\"{who}\"")]);
        assert!(named.status.success(), "{}", describe(&named));
    }
    let bob = instance.identity_as("bob");
    seed_scenario(&instance, &me, &bob);
    let set = instance.call_as(
        "bob",
        "set_bookmark",
        &[&format!("\"{bob}\""), &key(11).to_string(), "true"],
    );
    assert!(set.status.success(), "{}", describe(&set));

    let as_bob = instance.sql_as("bob", "SELECT * FROM own_bookmarks");
    assert!(as_bob.status.success(), "{}", describe(&as_bob));
    assert!(
        text(&as_bob).contains(&bob),
        "bob cannot see their own bookmark: {}",
        text(&as_bob)
    );
    let as_carol = instance.sql_as("carol", "SELECT * FROM own_bookmarks");
    assert!(as_carol.status.success(), "{}", describe(&as_carol));
    assert!(
        !text(&as_carol).contains(&bob),
        "carol read bob's bookmark: {}",
        text(&as_carol)
    );
}
