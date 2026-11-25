//! `StoredWorktreeIsReused` (docs/specs/dispatch.allium).

use super::*;

const OLD_SLUG: &str = "42-the-title-before-the-rename";

fn task_holding(repo_path: &str, worktree: &str) -> Task {
    TaskBuilder::new(42)
        .title("Fix bug")
        .repo_path(repo_path)
        .worktree(Some(worktree))
        .build()
}

fn provision(
    task: &Task,
    script: &DispatchScript,
) -> (
    anyhow::Result<super::super::worktree::ProvisionResult>,
    Vec<(String, Vec<String>)>,
) {
    let mock = script.runner();
    let result = provision_worktree(task, &mock, &mock, None, SUBPROCESS_TIMEOUT);
    (result, mock.recorded_calls())
}

fn worktree_add(calls: &[(String, Vec<String>)]) -> Option<&(String, Vec<String>)> {
    calls.iter().find(|(prog, args)| {
        prog == "git" && args.iter().any(|a| a == "worktree") && args.iter().any(|a| a == "add")
    })
}

#[test]
fn a_renamed_task_is_dispatched_into_its_stored_worktree() {
    let (_dir, repo_path, worktree_dir) = make_test_repo_with_worktree(OLD_SLUG);
    let stored = worktree_dir.to_str().unwrap();
    let task = task_holding(&repo_path, stored);

    let (result, calls) = provision(&task, &DispatchScript::provision().no_fetch());
    let result = result.unwrap();

    assert_eq!(result.worktree_path, stored);
    assert!(result.reused_worktree, "the success line must say reused");
    assert!(
        worktree_add(&calls).is_none(),
        "no fresh worktree: {calls:?}"
    );
}

#[test]
fn a_stored_worktree_longer_than_the_slug_cap_is_reused() {
    let long_title = "a title that is much longer than the fifty character slug cap allows";
    let slug = format!("42-{}", slugify_uncapped(long_title));
    let (_dir, repo_path, worktree_dir) = make_test_repo_with_worktree(&slug);
    let stored = worktree_dir.to_str().unwrap();
    let mut task = task_holding(&repo_path, stored);
    task.title = long_title.to_string();

    let (result, calls) = provision(&task, &DispatchScript::provision().no_fetch());
    let result = result.unwrap();

    assert_eq!(result.worktree_path, stored);
    assert!(result.reused_worktree);
    assert!(
        worktree_add(&calls).is_none(),
        "no fresh worktree: {calls:?}"
    );
}

fn slugify_uncapped(title: &str) -> String {
    title.to_lowercase().replace(' ', "-")
}

#[test]
fn a_stored_worktree_whose_directory_is_gone_is_recreated_at_the_stored_path() {
    let (dir, repo_path) = make_test_repo();
    let stored = dir.path().join(".worktrees").join(OLD_SLUG);
    let stored = stored.to_str().unwrap();
    let task = task_holding(&repo_path, stored);

    let (result, calls) = provision(
        &task,
        &DispatchScript::provision().no_fetch().fresh_worktree(),
    );
    let result = result.unwrap();

    assert_eq!(result.worktree_path, stored);
    assert!(!result.reused_worktree);
    let add = worktree_add(&calls).expect("a fresh add");
    assert!(
        add.1.iter().any(|a| a == stored),
        "at the stored path: {add:?}"
    );
    assert!(
        add.1.iter().any(|a| a == OLD_SLUG),
        "on the stored branch: {add:?}"
    );
}

#[test]
fn a_stored_worktree_in_another_repo_is_refused() {
    let (_old_dir, _old_repo, old_worktree) = make_test_repo_with_worktree(OLD_SLUG);
    let (_dir, repo_path) = make_test_repo();
    let stored = old_worktree.to_str().unwrap();
    let task = task_holding(&repo_path, stored);

    let (result, calls) = provision(&task, &DispatchScript::provision().no_fetch());

    let err = result.expect_err("a worktree outside this repo is refused");
    assert!(
        format!("{err:#}").contains(stored),
        "names the stored path: {err:#}"
    );
    assert!(calls.is_empty(), "nothing is touched: {calls:?}");
}

#[test]
fn a_stored_worktree_of_another_task_id_is_refused() {
    let (_dir, repo_path, worktree_dir) = make_test_repo_with_worktree("421-fix-bug");
    let stored = worktree_dir.to_str().unwrap();
    let task = task_holding(&repo_path, stored);

    let (result, calls) = provision(&task, &DispatchScript::provision().no_fetch());

    let err = result.expect_err("42 must not claim 421-...");
    assert!(
        format!("{err:#}").contains(stored),
        "names the stored path: {err:#}"
    );
    assert!(calls.is_empty(), "nothing is touched: {calls:?}");
}
