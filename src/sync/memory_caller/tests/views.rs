//! The views over the in-memory store (`docs/architecture.md`: "Read
//! enforcement: views"). Every view serves every row but the unseen marks and
//! bookmarks (`sync.allium: SubscribeOnceIdentityIsSettled`).

use dispatch_spacetime_module as module;

use super::*;

fn epic(id: u128, parent: u128, creator: &str) -> module::Epic {
    module::Epic {
        id,
        parent_epic_id: parent,
        created_by: creator.into(),
        ..module::blank_epic()
    }
}

fn task(id: u128, epic_id: u128, creator: &str) -> module::Task {
    module::Task {
        id,
        epic_id,
        created_by: creator.into(),
        ..module::blank_task()
    }
}

/// Epic 1 is `me`'s; epic 2 under it is `bob`'s, epic 3 under that is
/// `bob`'s too, epic 4 is `bob`'s child of 1, and epic 5 is a root of `bob`'s.
fn scenario() -> MemoryReducerCaller {
    let (caller, _rows) = caller();
    let caller = caller.with_sender("me");
    {
        let mut t = caller.lock();
        for e in [
            epic(1, 0, "me"),
            epic(2, 1, "bob"),
            epic(3, 2, "bob"),
            epic(4, 1, "bob"),
            epic(5, 0, "bob"),
        ] {
            t.epics.insert(e.id, e);
        }
        for task in [task(10, 1, "me"), task(11, 2, "bob"), task(12, 5, "bob")] {
            t.tasks.insert(task.id, task);
        }
    }
    caller
}

fn keys(caller: &MemoryReducerCaller, view: &str) -> Vec<String> {
    caller.view_keys(view).unwrap()
}

#[test]
fn the_views_serve_every_epic_and_task_whoever_made_it() {
    for who in ["me", "bob"] {
        let caller = scenario().with_sender(who);
        assert_eq!(keys(&caller, "own_epics"), ["1", "2", "3", "4", "5"]);
        assert_eq!(keys(&caller, "own_tasks"), ["10", "11", "12"]);
    }
}

#[test]
fn a_name_that_is_not_a_view_has_no_keys() {
    assert!(scenario().view_keys("epics").is_none());
}
