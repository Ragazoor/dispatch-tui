//! `StoredWorktreeIsReused` (docs/specs/dispatch.allium).

use super::super::worktree::ProvisionResult;
use super::*;

const OLD_SLUG: &str = "0194ed5b-f38a-71a7-93fe-7d246f201bae-the-title-before-the-rename";

type Calls = Vec<(String, Vec<String>)>;

fn task_holding(repo_path: &str, title: &str, worktree: &str) -> Task {
    TaskBuilder::new(0x0194ed5b_f38a_71a7_93fe_7d246f201bae)
        .title(title)
        .repo_path(repo_path)
        .worktree(Some(worktree))
        .build()
}

fn provision(task: &Task, script: &DispatchScript) -> (anyhow::Result<ProvisionResult>, Calls) {
    let mock = script.runner();
    let result = provision_worktree(task, "ada", &mock, &mock, None, SUBPROCESS_TIMEOUT);
    (result, mock.recorded_calls())
}

fn has_worktree_add(calls: &Calls) -> bool {
    calls.iter().any(|(prog, args)| {
        prog == "git" && args.iter().any(|a| a == "worktree") && args.iter().any(|a| a == "add")
    })
}

fn assert_reused_at(slug: &str, title: &str) {
    let (_dir, repo_path, worktree_dir) = make_test_repo_with_worktree(slug);
    let stored = worktree_dir.to_str().unwrap();
    let task = task_holding(&repo_path, title, stored);

    let (result, calls) = provision(&task, &DispatchScript::provision().no_fetch());
    let result = result.unwrap();

    assert_eq!(result.worktree_path, stored);
    assert!(result.reused_worktree, "the success line must say reused");
    assert!(!has_worktree_add(&calls), "no fresh worktree: {calls:?}");
}

fn assert_refused(repo_path: &str, stored: &str) {
    let task = task_holding(repo_path, "Fix bug", stored);

    let (result, calls) = provision(&task, &DispatchScript::provision().no_fetch());

    let err = result.expect_err("a worktree outside the task's scope is refused");
    assert!(
        format!("{err:#}").contains(stored),
        "names the stored path: {err:#}"
    );
    assert!(crate::dispatch::is_setup_refusal(&err), "{err:#}");
    assert!(calls.is_empty(), "nothing is touched: {calls:?}");
}

#[test]
fn a_renamed_task_is_dispatched_into_its_stored_worktree() {
    assert_reused_at(OLD_SLUG, "Fix bug");
}

#[test]
fn a_stored_worktree_longer_than_the_slug_cap_is_reused() {
    assert_reused_at(
        "0194ed5b-f38a-71a7-93fe-7d246f201bae-a-title-that-is-much-longer-than-the-fifty-character-slug-cap-allows",
        "a title that is much longer than the fifty character slug cap allows",
    );
}

#[test]
fn a_stored_worktree_whose_directory_is_gone_is_recreated_at_the_stored_path() {
    let (dir, repo_path) = make_test_repo();
    let stored = dir.path().join(".worktrees").join(OLD_SLUG);
    let stored = stored.to_str().unwrap();
    let task = task_holding(&repo_path, "Fix bug", stored);

    let (result, calls) = provision(
        &task,
        &DispatchScript::provision().no_fetch().fresh_worktree(),
    );
    let result = result.unwrap();

    assert_eq!(result.worktree_path, stored);
    assert!(!result.reused_worktree);
    let add = worktree_add_call(&calls);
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
    assert_refused(&repo_path, old_worktree.to_str().unwrap());
}

#[test]
fn a_stored_worktree_of_another_task_id_is_refused() {
    let (_dir, repo_path, worktree_dir) = make_test_repo_with_worktree("421-fix-bug");
    assert_refused(&repo_path, worktree_dir.to_str().unwrap());
}

#[test]
fn migrated_task_reuses_only_its_verified_pre_switch_path() {
    let (_dir, repo, path) = make_test_repo_with_worktree("42-previous");
    let mut task = task_holding(&repo, "Renamed", path.to_str().unwrap());
    task.migrated_worktree = task.worktree.clone();
    let (result, _) = provision(&task, &DispatchScript::provision().no_fetch());
    assert!(result.unwrap().reused_worktree);
    task.worktree = Some(format!("{repo}/.worktrees/43-other"));
    assert!(provision(&task, &DispatchScript::provision().no_fetch())
        .0
        .is_err());
}
