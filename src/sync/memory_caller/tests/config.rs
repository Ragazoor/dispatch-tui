use super::*;

// -- Repo configuration -----------------------------------------------------

async fn save_path(caller: &MemoryReducerCaller, path: &str, github: &str) {
    caller
        .save_repo_path(path.into(), at(TEST_STAMP), github.into())
        .await
        .unwrap()
        .applied()
        .unwrap();
}

async fn set_verify(caller: &MemoryReducerCaller, path: &str, command: &str) {
    caller
        .set_verify_command(path.into(), command.into())
        .await
        .unwrap()
        .applied()
        .unwrap();
}

fn hosts_of(caller: &MemoryReducerCaller, path: &str) -> Vec<String> {
    caller
        .lock()
        .repo_paths
        .values()
        .filter(|r| r.path == path)
        .map(|r| r.host.clone())
        .collect()
}

fn verify_command_of_github(caller: &MemoryReducerCaller, github_path: &str) -> Vec<String> {
    caller
        .lock()
        .repo_paths
        .values()
        .filter(|r| r.github_path == github_path)
        .map(|r| r.verify_command.clone())
        .collect()
}

#[tokio::test]
async fn save_repo_path_upserts_by_path_not_by_call_count() {
    let (caller, rows) = caller();
    save_path(&caller, "/repo", "").await;
    save_path(&caller, "/repo", "").await;
    assert_eq!(rows.repo_paths(), vec!["/repo".to_string()]);
    assert_eq!(hosts_of(&caller, "/repo"), [""], "a new row names no host");
}

/// `core.allium: SavedRepoPath`: a save touches the path's row whatever host
/// an old row names, and leaves that host on it.
#[tokio::test]
async fn save_repo_path_touches_the_paths_row_whatever_host_it_names() {
    let (caller, rows) = caller();
    caller.seed_repo_path("/legacy", "", "", "");
    caller.seed_repo_path("/bobs", "bobs", "", "");

    save_path(&caller, "/legacy", "").await;
    save_path(&caller, "/bobs", "org/bobs").await;

    assert_eq!(rows.repo_paths().len(), 2);
    assert_eq!(hosts_of(&caller, "/legacy"), [""]);
    assert_eq!(hosts_of(&caller, "/bobs"), ["bobs"]);
    assert_eq!(
        rows.repo_github_paths().get("/bobs").map(String::as_str),
        Some("org/bobs")
    );
}

#[tokio::test]
async fn save_repo_path_refuses_an_empty_path() {
    let (caller, _rows) = caller();
    let outcome = caller
        .save_repo_path("   ".into(), at(TEST_STAMP), String::new())
        .await
        .unwrap();
    assert!(matches!(outcome, ReducerOutcome::Refused(_)));
}

#[tokio::test]
async fn set_verify_command_acts_through_a_row_another_host_saved() {
    let (caller, rows) = caller();
    caller.seed_repo_path("/bobs", "bobs", "org/bobs", "make");
    set_verify(&caller, "/bobs", "cargo test").await;
    assert_eq!(
        rows.verify_command("/bobs").unwrap().as_deref(),
        Some("cargo test")
    );
}

/// `core.allium: VerifyCommandIsPerRepository`: a verify command reaches every
/// row of the repository, whatever host an old row names.
#[tokio::test]
async fn another_hosts_rows_are_in_reach_of_set_and_save() {
    let (caller, rows) = caller();
    caller.seed_repo_path("/bobs/api", "bobs", "org/api", "");
    save_path(&caller, "/home/a/api", "org/api").await;
    set_verify(&caller, "/home/a/api", "make ci").await;
    assert_eq!(
        rows.verify_command("/bobs/api").unwrap().as_deref(),
        Some("make ci")
    );
    // A new row takes the repository's command.
    caller.seed_repo_path("/bobs/other", "bobs", "org/other", "make other");
    save_path(&caller, "/home/a/other", "org/other").await;
    assert_eq!(
        rows.verify_command("/home/a/other").unwrap().as_deref(),
        Some("make other")
    );
}

#[tokio::test]
async fn set_verify_command_refuses_a_multi_line_command() {
    let (caller, _rows) = caller();
    save_path(&caller, "/repo", "").await;
    let outcome = caller
        .set_verify_command("/repo".into(), "a\nb".into())
        .await
        .unwrap();
    assert!(matches!(outcome, ReducerOutcome::Refused(_)));
}

#[tokio::test]
async fn set_verify_command_refuses_an_unsaved_path() {
    let (caller, _rows) = caller();
    let outcome = caller
        .set_verify_command("/nowhere".into(), "cargo test".into())
        .await
        .unwrap();
    assert!(
        matches!(outcome, ReducerOutcome::Refused(ref m) if m == "no repo path /nowhere"),
        "{outcome:?}"
    );
}

/// A store restored from an old dump can hold two rows of one path, even of
/// different repositories: a write acts through the lowest-id one.
#[tokio::test]
async fn set_verify_command_acts_through_the_lowest_id_row_of_the_path() {
    let (caller, rows) = caller();
    caller.seed_repo_path("/code/x", "a", "org/one", "");
    caller.seed_repo_path("/code/x", "b", "org/two", "");
    set_verify(&caller, "/code/x", "make one").await;
    assert_eq!(
        rows.verify_command("/code/x").unwrap().as_deref(),
        Some("make one")
    );
    assert_eq!(verify_command_of_github(&caller, "org/one"), ["make one"]);
    assert_eq!(
        verify_command_of_github(&caller, "org/two"),
        [""],
        "the other repository keeps its own command"
    );
}

#[tokio::test]
async fn delete_repo_path_removes_every_row_for_that_path() {
    let (caller, rows) = caller();
    save_path(&caller, "/repo", "").await;
    caller.seed_repo_path("/repo", "bobs", "", "");
    caller.seed_repo_path("/kept", "bobs", "", "");
    caller
        .delete_repo_path("/repo".into())
        .await
        .unwrap()
        .applied()
        .unwrap();
    assert_eq!(rows.repo_paths(), vec!["/kept".to_string()]);
    assert!(hosts_of(&caller, "/repo").is_empty());
}

#[tokio::test]
async fn delete_repo_path_removes_a_row_another_host_saved_and_an_unowned_one() {
    let (caller, rows) = caller();
    caller.seed_repo_path("/bobs", "bobs", "", "");
    caller.seed_repo_path("/legacy", "", "", "");
    for path in ["/bobs", "/legacy"] {
        caller
            .delete_repo_path(path.into())
            .await
            .unwrap()
            .applied()
            .unwrap();
    }
    assert!(rows.repo_paths().is_empty());
}

#[tokio::test]
async fn two_rows_of_one_path_are_listed_once() {
    let (caller, rows) = caller();
    for host in ["a", "b"] {
        caller.seed_repo_path("/repo", host, "org/repo", "");
    }
    assert_eq!(rows.repo_paths(), vec!["/repo".to_string()]);
}

#[tokio::test]
async fn the_verify_command_and_base_branches_follow_the_github_path() {
    let (caller, rows) = caller();
    save_path(&caller, "/home/a/api", "org/api").await;
    save_path(&caller, "/home/b/api", "org/api").await;
    set_verify(&caller, "/home/a/api", "make ci").await;
    caller
        .record_base_branch("/home/a/api".into(), "dev".into(), at(TEST_STAMP))
        .await
        .unwrap();
    assert_eq!(
        rows.verify_command("/home/b/api").unwrap().as_deref(),
        Some("make ci")
    );
    assert!(
        rows.base_branches()
            .contains(&("/home/b/api".to_string(), "dev".to_string())),
        "the other clone's path sees the branch: {:?}",
        rows.base_branches()
    );
}

#[tokio::test]
async fn record_base_branch_upserts_by_repo_and_branch() {
    let (caller, rows) = caller();
    caller
        .record_base_branch("/repo".into(), "main".into(), at("2026-01-01 00:00:00.000"))
        .await
        .unwrap();
    caller
        .record_base_branch("/repo".into(), "main".into(), at("2026-01-02 00:00:00.000"))
        .await
        .unwrap();
    assert_eq!(
        rows.base_branches(),
        vec![("/repo".to_string(), "main".to_string())]
    );
}

/// dispatch.allium: RecordBaseBranch, BranchHistoryCapped — a write prunes
/// that path's history to the most recently used
/// `MAX_BASE_BRANCHES_PER_REPO`, and leaves other paths alone.
#[tokio::test]
async fn record_base_branch_prunes_the_paths_history_to_the_cap() {
    let (caller, rows) = caller();
    caller
        .record_base_branch(
            "/other".into(),
            "keep".into(),
            at("2026-01-01 00:00:00.000"),
        )
        .await
        .unwrap();
    let cap = dispatch_spacetime_module::MAX_BASE_BRANCHES_PER_REPO;
    for i in 0..cap + 2 {
        caller
            .record_base_branch(
                "/repo".into(),
                format!("b{i:02}"),
                at(&format!("2026-01-02 00:00:{i:02}.000")),
            )
            .await
            .unwrap();
    }
    let mut kept: Vec<String> = rows
        .base_branches()
        .into_iter()
        .filter(|(path, _)| path == "/repo")
        .map(|(_, branch)| branch)
        .collect();
    kept.sort();
    let expected: Vec<String> = (2..cap + 2).map(|i| format!("b{i:02}")).collect();
    assert_eq!(kept, expected, "the two least recently used go");
    assert!(rows
        .base_branches()
        .contains(&("/other".to_string(), "keep".to_string())));
}

// -- Subscriptions ------------------------------------------------------------

#[tokio::test]
async fn subscribe_to_epic_requires_an_identity_and_an_existing_epic() {
    let (caller, _rows) = caller();
    let no_identity = caller
        .subscribe_to_epic(String::new(), EpicId(1))
        .await
        .unwrap();
    assert!(matches!(no_identity, ReducerOutcome::Refused(_)));

    let no_epic = caller
        .subscribe_to_epic("alice".into(), EpicId(999))
        .await
        .unwrap();
    assert!(matches!(no_epic, ReducerOutcome::Refused(_)));
}

#[tokio::test]
async fn subscribe_to_epic_is_idempotent() {
    let (caller, rows) = caller();
    let epic_id = caller.create_epic(blank_epic()).await.unwrap();
    caller
        .subscribe_to_epic("alice".into(), epic_id)
        .await
        .unwrap();
    caller
        .subscribe_to_epic("alice".into(), epic_id)
        .await
        .unwrap();
    assert_eq!(rows.subscribed_epics("alice"), vec![epic_id]);
}

#[tokio::test]
async fn unsubscribe_from_epic_refuses_when_not_subscribed() {
    let (caller, rows) = caller();
    let epic_id = caller.create_epic(blank_epic()).await.unwrap();
    let outcome = caller
        .unsubscribe_from_epic("alice".into(), epic_id)
        .await
        .unwrap();
    assert!(matches!(outcome, ReducerOutcome::Refused(_)));

    caller
        .subscribe_to_epic("alice".into(), epic_id)
        .await
        .unwrap();
    let outcome = caller
        .unsubscribe_from_epic("alice".into(), epic_id)
        .await
        .unwrap();
    assert!(outcome.won());
    assert!(rows.subscribed_epics("alice").is_empty());
}

// -- Usage events -----------------------------------------------------------

fn usage_event() -> bindings::UsageEvent {
    bindings::UsageEvent {
        id: 0,
        recorded_at: TEST_STAMP.into(),
        category: "tool".into(),
        action: "used".into(),
        detail: None,
        actor: "tester".into(),
        // Whatever a client names here, the store stamps the caller.
        recorded_by: "someone-else".into(),
    }
}

async fn usage_counts(caller: &MemoryReducerCaller) -> Vec<i64> {
    caller
        .own_usage_summary(None, None, None, 50)
        .await
        .unwrap()
        .iter()
        .map(|s| s.count)
        .collect()
}

#[tokio::test]
async fn a_usage_event_is_stamped_with_its_recorder_and_served_only_to_them() {
    let (caller, _rows) = caller();
    let alice = caller.with_sender("alice");
    alice.record_usage_event(usage_event()).await.unwrap();
    assert_eq!(usage_counts(&alice).await, [1]);
    assert!(usage_counts(&alice.with_sender("bob")).await.is_empty());
}

// -- Settings -----------------------------------------------------------------

/// Put a `settings` row in the store as an old one stands: id `"{host}/{key}"`,
/// naming its host, which no reducer writes now.
fn seed_old_setting(caller: &MemoryReducerCaller, host: &str, key: &str, value: &str) {
    let row = module::Setting {
        id: format!("{host}/{key}"),
        host: host.into(),
        key: key.into(),
        value: value.into(),
    };
    caller.lock().settings.insert(row.id.clone(), row.clone());
    caller.rows.upsert_setting(&row.mirror());
}

fn setting_rows_of(caller: &MemoryReducerCaller, key: &str) -> Vec<(String, String, String)> {
    caller
        .lock()
        .settings
        .values()
        .filter(|s| s.key == key)
        .map(|s| (s.id.clone(), s.host.clone(), s.value.clone()))
        .collect()
}

#[tokio::test]
async fn save_setting_upserts_by_key() {
    let (caller, rows) = caller();
    caller
        .save_setting("theme".into(), "dark".into())
        .await
        .unwrap();
    assert_eq!(rows.setting("theme").as_deref(), Some("dark"));

    caller
        .save_setting("theme".into(), "light".into())
        .await
        .unwrap();
    assert_eq!(rows.setting("theme").as_deref(), Some("light"));
    assert_eq!(
        setting_rows_of(&caller, "theme"),
        [("/theme".to_string(), String::new(), "light".to_string())]
    );
}

/// `settings.allium: SettingsAreStoredByKey`: a save finds an old row by its
/// key and keeps its id and host.
#[tokio::test]
async fn save_setting_updates_an_old_host_scoped_row_in_place() {
    let (caller, rows) = caller();
    seed_old_setting(&caller, "host-a", "theme", "dark");
    caller
        .save_setting("theme".into(), "light".into())
        .await
        .unwrap()
        .applied()
        .unwrap();
    assert_eq!(
        setting_rows_of(&caller, "theme"),
        [(
            "host-a/theme".to_string(),
            "host-a".to_string(),
            "light".to_string()
        )]
    );
    assert_eq!(rows.setting("theme").as_deref(), Some("light"));
}

/// `core.allium: SettingIsUniquePerKey`: a save keeps the key's lowest-id row
/// and deletes the rest.
#[tokio::test]
async fn save_setting_collapses_two_rows_of_one_key() {
    let (caller, rows) = caller();
    seed_old_setting(&caller, "host-b", "theme", "b");
    seed_old_setting(&caller, "host-a", "theme", "a");
    caller
        .save_setting("theme".into(), "light".into())
        .await
        .unwrap()
        .applied()
        .unwrap();
    assert_eq!(
        setting_rows_of(&caller, "theme"),
        [(
            "host-a/theme".to_string(),
            "host-a".to_string(),
            "light".to_string()
        )]
    );
    assert_eq!(rows.setting("theme").as_deref(), Some("light"));
}

#[tokio::test]
async fn save_setting_refuses_the_identity_keys() {
    let (caller, rows) = caller();
    for key in [
        "host_id",
        "host_label",
        "user_identity",
        "user_identity_token",
    ] {
        let outcome = caller.save_setting(key.into(), "x".into()).await.unwrap();
        assert!(!outcome.won(), "{key} must be refused");
        assert_eq!(rows.setting(key), None);
    }
}

#[tokio::test]
async fn clear_setting_removes_a_saved_key() {
    let (caller, rows) = caller();
    caller
        .save_setting("theme".into(), "dark".into())
        .await
        .unwrap();
    let outcome = caller.clear_setting("theme".into()).await.unwrap();
    assert!(outcome.won());
    assert!(rows.setting("theme").is_none());
}

#[tokio::test]
async fn clear_setting_removes_every_row_of_the_key() {
    let (caller, rows) = caller();
    seed_old_setting(&caller, "host-a", "theme", "a");
    seed_old_setting(&caller, "host-b", "theme", "b");
    seed_old_setting(&caller, "host-a", "other", "kept");
    caller
        .clear_setting("theme".into())
        .await
        .unwrap()
        .applied()
        .unwrap();
    assert!(setting_rows_of(&caller, "theme").is_empty());
    assert!(rows.setting("theme").is_none());
    assert_eq!(rows.setting("other").as_deref(), Some("kept"));
}

#[tokio::test]
async fn clear_setting_on_a_never_set_key_is_a_no_op() {
    let (caller, _rows) = caller();
    let outcome = caller.clear_setting("never-set".into()).await.unwrap();
    assert!(outcome.won());
}

/// `core.allium: VerifyCommandIsPerRepository`: a row that first learns its
/// GitHub path joins that repository's verify command, rather than keeping
/// its own and splitting the repository in two.
#[tokio::test]
async fn a_row_that_learns_its_github_path_takes_the_repositorys_verify_command() {
    let (caller, rows) = caller();
    save_path(&caller, "/home/a/api", "org/api").await;
    set_verify(&caller, "/home/a/api", "make ci").await;
    // The second clone is saved before its origin is known, with a command of its own.
    save_path(&caller, "/home/b/api", "").await;
    set_verify(&caller, "/home/b/api", "cargo test").await;
    save_path(&caller, "/home/b/api", "org/api").await;
    assert_eq!(
        rows.verify_command("/home/b/api").unwrap().as_deref(),
        Some("make ci")
    );
    assert_eq!(
        rows.verify_command("/home/a/api").unwrap().as_deref(),
        Some("make ci")
    );
}

/// The other direction: a row that brings a command into a repository whose
/// rows have none gives it to them, so the rows still agree.
#[tokio::test]
async fn a_row_that_brings_a_command_to_a_repository_without_one_shares_it() {
    let (caller, rows) = caller();
    save_path(&caller, "/home/a/api", "org/api").await;
    save_path(&caller, "/home/b/api", "").await;
    set_verify(&caller, "/home/b/api", "cargo test").await;
    save_path(&caller, "/home/b/api", "org/api").await;
    assert_eq!(
        rows.verify_command("/home/a/api").unwrap().as_deref(),
        Some("cargo test")
    );
    assert_eq!(
        rows.verify_command("/home/b/api").unwrap().as_deref(),
        Some("cargo test")
    );
}

/// A row that already belongs to its repository keeps its command on a plain
/// re-save: only learning a GitHub path joins a repository.
#[tokio::test]
async fn a_plain_resave_keeps_the_rows_own_command() {
    let (caller, rows) = caller();
    save_path(&caller, "/home/a/api", "org/api").await;
    set_verify(&caller, "/home/a/api", "make ci").await;
    save_path(&caller, "/home/a/api", "org/api").await;
    assert_eq!(
        rows.verify_command("/home/a/api").unwrap().as_deref(),
        Some("make ci")
    );
}

/// A new row of a known repository takes that repository's command.
#[tokio::test]
async fn a_new_row_takes_its_github_siblings_command() {
    let (caller, rows) = caller();
    save_path(&caller, "/q", "org/g").await;
    set_verify(&caller, "/q", "y").await;
    save_path(&caller, "/p", "org/g").await;
    assert_eq!(verify_command_of_github(&caller, "org/g"), ["y", "y"]);
    assert_eq!(rows.verify_command("/p").unwrap().as_deref(), Some("y"));
}

/// `core.allium: SavedRepoPath.github_path`: a row with no GitHub path is a
/// repository of its own: a command set through it stays on it.
#[tokio::test]
async fn a_command_set_through_a_row_without_a_github_path_stays_on_it() {
    let (caller, rows) = caller();
    for (path, github) in [("/x", "org/a"), ("/y", "org/a"), ("/z", "")] {
        save_path(&caller, path, github).await;
    }
    set_verify(&caller, "/z", "c").await;
    assert_eq!(rows.verify_command("/z").unwrap().as_deref(), Some("c"));
    assert_eq!(rows.verify_command("/x").unwrap(), None);
    assert_eq!(rows.verify_command("/y").unwrap(), None);
}

/// `core.allium: SavedRepoPath.default_wrap_up_mode` reaches every row of the
/// repository, and `tasks.allium: NewTaskTakesItsRepositoryWrapUpDefault`
/// stamps it on a create that names no mode.
#[tokio::test]
async fn a_default_wrap_up_mode_reaches_the_repository_and_new_tasks() {
    let (caller, rows) = caller();
    caller.seed_repo_path("/bobs/api", "bobs", "org/api", "");
    save_path(&caller, "/repo", "org/api").await;
    caller
        .set_default_wrap_up_mode("/repo".into(), "rebase".into())
        .await
        .unwrap()
        .applied()
        .unwrap();
    assert_eq!(
        rows.repo_wrap_up_defaults().get("/bobs/api").copied(),
        Some(crate::models::WrapUpMode::Rebase)
    );

    let id = caller
        .create_task(
            bindings::Task {
                repo_path: "/repo".into(),
                ..blank_task()
            },
            "operator".into(),
        )
        .await
        .unwrap();
    assert_eq!(
        rows.task(id).and_then(|t| t.wrap_up_mode),
        Some(crate::models::WrapUpMode::Rebase)
    );
}

#[tokio::test]
async fn set_default_wrap_up_mode_refuses_a_mode_outside_the_enum() {
    let (caller, _rows) = caller();
    save_path(&caller, "/repo", "").await;
    let outcome = caller
        .set_default_wrap_up_mode("/repo".into(), "merge".into())
        .await
        .unwrap();
    assert!(matches!(outcome, ReducerOutcome::Refused(_)));
}

#[tokio::test]
async fn set_default_wrap_up_mode_refuses_an_unsaved_path() {
    let (caller, _rows) = caller();
    let outcome = caller
        .set_default_wrap_up_mode("/nowhere".into(), "rebase".into())
        .await
        .unwrap();
    assert!(
        matches!(outcome, ReducerOutcome::Refused(ref m) if m == "no repo path /nowhere"),
        "{outcome:?}"
    );
}
