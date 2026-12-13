//! Settings found by key (`docs/specs/settings.allium`), run against the
//! in-memory store. Twins of `tests/spacetime_module/settings.rs`.

use crate::common::*;
use dispatch_spacetime_module::*;
#[allow(unused_imports)]
use spacetimedb::Table;

fn two_hosts() -> Store {
    let store = Store::new();
    store.register_host_for(HOST_A, "alice");
    store.register_host_for(HOST_B, "alice");
    store
}

fn save(store: &Store, key: &str, value: &str) {
    store
        .call("alice", |ctx| save_setting(ctx, key.into(), value.into()))
        .expect("save_setting");
}

fn clear(store: &Store, key: &str) {
    store
        .call("alice", |ctx| clear_setting(ctx, key.into()))
        .expect("clear_setting");
}

fn rows_of(store: &Store, key: &str) -> Vec<Setting> {
    let mut rows: Vec<Setting> = store.db().settings().iter().filter(|s| s.key == key).collect();
    rows.sort_by(|a, b| a.id.cmp(&b.id));
    rows
}

/// A row saved before rules version 107, with its host in the id.
fn old_row(store: &Store, host: &str, key: &str, value: &str) {
    store.db().settings().insert(Setting {
        id: format!("{host}/{key}"),
        host: host.into(),
        key: key.into(),
        value: value.into(),
    });
}

/// `settings.allium: SettingsAreStoredByKey`: a new key gets id `"/{key}"`
/// and host `""`, and a second save replaces its value.
#[test]
fn a_new_setting_is_one_row_keyed_by_its_key_alone() {
    let store = two_hosts();
    save(&store, "theme", "dark");
    save(&store, "theme", "light");

    let rows = rows_of(&store, "theme");
    assert_eq!(rows.len(), 1);
    assert_eq!((rows[0].id.as_str(), rows[0].host.as_str()), ("/theme", ""));
    assert_eq!(rows[0].value, "light");
}

/// A save finds a row saved under a host id, and keeps its id and host.
#[test]
fn a_save_updates_the_row_of_its_key_whatever_its_id() {
    let store = two_hosts();
    old_row(&store, HOST_A, "theme", "dark");
    save(&store, "theme", "light");

    let rows = rows_of(&store, "theme");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, format!("{HOST_A}/theme"));
    assert_eq!(rows[0].host, HOST_A);
    assert_eq!(rows[0].value, "light");
}

/// `core.allium: SettingIsUniquePerKey`: two rows of one key (an old dump)
/// collapse into the lowest-id one on the next save.
#[test]
fn a_save_keeps_the_lowest_id_row_of_its_key_and_deletes_the_others() {
    let store = two_hosts();
    old_row(&store, HOST_A, "theme", "dark");
    old_row(&store, HOST_B, "theme", "dim");
    save(&store, "theme", "light");

    let rows = rows_of(&store, "theme");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, format!("{HOST_A}/theme"));
    assert_eq!(rows[0].value, "light");
}

#[test]
fn a_clear_removes_every_row_of_its_key() {
    let store = two_hosts();
    old_row(&store, HOST_A, "theme", "dark");
    old_row(&store, HOST_B, "theme", "dim");
    save(&store, "other", "kept");
    clear(&store, "theme");

    assert!(rows_of(&store, "theme").is_empty());
    assert_eq!(rows_of(&store, "other").len(), 1);
}

/// Clearing a key that was never set is a no-op, not a refusal
/// (`settings.allium: ClearSetting`).
#[test]
fn clearing_an_unset_setting_is_a_no_op() {
    let store = two_hosts();
    clear(&store, "never-set");
}

#[test]
fn the_managed_feed_writes_find_their_keys_whatever_their_ids() {
    let store = two_hosts();
    old_row(&store, HOST_A, "reviews_feed_command", "old");
    old_row(&store, HOST_A, "cve_feed_command", "cve");
    let write = |key: &str, value: Option<&str>| SettingWrite {
        key: key.into(),
        value: value.map(Into::into),
    };
    store
        .call("alice", |ctx| {
            set_managed_feed_settings(
                ctx,
                vec![
                    write("reviews_feed_command", Some("new")),
                    write("reviews_feed_interval_secs", Some("60")),
                    write("cve_feed_command", None),
                ],
            )
        })
        .expect("set_managed_feed_settings");

    let reviews = rows_of(&store, "reviews_feed_command");
    assert_eq!(reviews.len(), 1);
    assert_eq!((reviews[0].id.clone(), reviews[0].value.clone()), (format!("{HOST_A}/reviews_feed_command"), "new".into()));
    assert_eq!(rows_of(&store, "reviews_feed_interval_secs")[0].id, "/reviews_feed_interval_secs");
    assert!(rows_of(&store, "cve_feed_command").is_empty());
}

/// dispatch.allium: RecordBaseBranch, BranchHistoryCapped — `record_base_branch`
/// prunes the path's history to the most recently used
/// `MAX_BASE_BRANCHES_PER_REPO` rows, and touches no other path's rows.
#[test]
fn record_base_branch_prunes_the_paths_history_to_the_cap() {
    let store = two_hosts();
    let record = |path: &str, branch: &str, stamp: &str| {
        store
            .call("alice", |ctx| {
                record_base_branch(ctx, path.into(), branch.into(), stamp.into())
            })
            .expect("record_base_branch");
    };
    record("/other", "keep", "2026-01-01 00:00:00.000");
    let cap = MAX_BASE_BRANCHES_PER_REPO;
    for i in 0..cap + 2 {
        record(
            "/repo",
            &format!("b{i:02}"),
            &format!("2026-01-02 00:00:{i:02}.000"),
        );
    }
    // Re-recording an old branch makes it the most recent, so it survives.
    record("/repo", "b02", "2026-01-03 00:00:00.000");
    record(
        "/repo",
        &format!("b{:02}", cap + 2),
        "2026-01-03 00:00:01.000",
    );

    let mut kept: Vec<String> = store
        .db()
        .repo_base_branches()
        .iter()
        .filter(|r| r.repo_path == "/repo")
        .map(|r| r.branch)
        .collect();
    kept.sort();
    let expected: Vec<String> = (2..cap + 3)
        .filter(|i| *i != 3)
        .map(|i| format!("b{i:02}"))
        .collect();
    assert_eq!(kept, expected);
    assert_eq!(
        store
            .db()
            .repo_base_branches()
            .iter()
            .filter(|r| r.repo_path == "/other")
            .count(),
        1
    );
}
