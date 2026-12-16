use super::*;
use crate::board_event::BoardEvent;
use crate::process::RealProcessRunner;
use crate::test_git::git;
use std::path::Path;

fn checkout(home: &Path, name: &str) -> String {
    let path = home.join(name);
    std::fs::create_dir_all(&path).unwrap();
    git(&path, &["init", "-q"]);
    path.to_str().unwrap().to_owned()
}

fn history_state(home: &Path) -> (Arc<McpState>, mpsc::UnboundedReceiver<BoardEvent>) {
    let runner = Arc::new(RealProcessRunner::default());
    let db = Arc::new(Store::open_in_memory().unwrap().with_runner(runner.clone()));
    let (tx, rx) = mpsc::unbounded_channel();
    let mut state = state_over(db.clone(), runner.clone(), Some(tx), None, None).0;
    let inner = Arc::get_mut(&mut state).unwrap();
    inner.home = home.to_owned();
    inner.task_svc = Arc::new(crate::service::TaskService::new(
        db,
        runner,
        home.to_str().map(str::to_owned),
    ));
    (state, rx)
}

async fn create(state: &Arc<McpState>, path: &str) {
    let response = call(
        state,
        "tools/call",
        Some(json!({
            "name": "task_create",
            "arguments": {
                "title": "T", "epic_id": null, "repo_path": path, "base_branch": "topic"
            }
        })),
    )
    .await;
    assert!(!is_error(&response), "{response:?}");
}

// obligation: rule-success.CreateTaskViaMcp
// obligation: rule-success.DiscoverRepoPath
// obligation: surface-exposure.RepoPathPicker
// obligation: rule-success.UpsertFeedTasks
#[tokio::test]
async fn create_discovers_a_clone_once_and_keeps_the_operators_feed_choice() {
    let home = tempfile::tempdir().unwrap();
    let (state, mut events) = history_state(home.path());
    let first = checkout(home.path(), "operator/api");
    let second = checkout(home.path(), "agent/api");
    for path in [&first, &second] {
        git(
            Path::new(path),
            &["remote", "add", "origin", "git@github.com:org/api.git"],
        );
    }
    state.db.save_repo_path(&first).await.unwrap();
    create(&state, "~/agent/api").await;
    assert!(std::iter::from_fn(|| events.try_recv().ok()).any(|e| matches!(e, BoardEvent::Refresh)));
    let third = checkout(home.path(), "third");
    create(&state, &third).await;
    create(&state, &second).await;
    let paths = state.db.list_repo_paths().await;
    assert_eq!(paths, [first.clone(), second.clone(), third]);
    assert_eq!(state.db.list_repo_github_paths().await[&second], "org/api");
    assert!(state.db.list_all_base_branches().await.is_empty());
    let item = serde_json::from_value(json!({
        "external_id": "1", "title": "T", "description": "",
        "url": "https://github.com/org/api/pull/1", "status": "backlog", "tag": "bug"
    }))
    .unwrap();
    assert_eq!(
        crate::dispatch::resolve_feed_item_repo_paths(
            &[item],
            &paths,
            &RealProcessRunner::default()
        ),
        [first]
    );
}

// obligation: rule-success.UpdateTaskViaMcp
// obligation: rule-success.DiscoverRepoPath
#[tokio::test]
async fn update_discovers_only_a_changed_checkout_even_without_an_origin() {
    let home = tempfile::tempdir().unwrap();
    let (state, mut events) = history_state(home.path());
    let old = checkout(home.path(), "old");
    let new = checkout(home.path(), "new");
    let task = create_task_fixture_at(&state, &old).await;
    for path in ["~/old", "~/new"] {
        let response = call(
            &state,
            "tools/call",
            Some(json!({
                "name": "task_update", "arguments": {"task_ids": [task], "repo_path": path}
            })),
        )
        .await;
        assert!(!is_error(&response), "{response:?}");
    }
    assert_eq!(state.db.list_repo_paths().await, [new]);
    assert!(std::iter::from_fn(|| events.try_recv().ok()).any(|e| matches!(e, BoardEvent::Refresh)));
    assert!(state.db.list_all_base_branches().await.is_empty());
}

// obligation: rule-failure.DiscoverRepoPath.1
// obligation: rule-failure.DiscoverRepoPath.2
#[tokio::test]
async fn skip_bad_paths_and_worktrees_without_refusing_the_task() {
    let home = tempfile::tempdir().unwrap();
    let (state, _) = history_state(home.path());
    let root = checkout(home.path(), "main");
    git(Path::new(&root), &["commit", "--allow-empty", "-m", "init"]);
    git(
        Path::new(&root),
        &["worktree", "add", "--detach", "../linked"],
    );
    std::fs::create_dir(home.path().join("main/sub")).unwrap();
    let hidden = checkout(home.path(), "main/.worktrees/another");
    std::os::unix::fs::symlink(hidden, home.path().join("alias")).unwrap();
    for path in [
        "~/missing",
        "~",
        "~/main/sub",
        "~/main/.worktrees/another",
        "~/alias",
        "~/linked",
    ] {
        create(&state, path).await;
        assert!(state.db.list_repo_paths().await.is_empty(), "{path}");
    }
    assert_eq!(state.db.list_all().await.len(), 6);
}

// obligation: rule-success.DiscoverRepoPath
#[tokio::test]
async fn failed_save_warns_with_task_and_path_and_leaves_creation_intact() {
    let home = tempfile::tempdir().unwrap();
    let path = checkout(home.path(), "api");
    let db = Store::open_in_memory()
        .unwrap()
        .with_runner(Arc::new(RealProcessRunner::default()));
    db.fail_next_repo_save();
    let state = test_state_over_db(Arc::new(db));
    let log = crate::test_log::logged_during(|| create(&state, &path)).await;
    let task = &state.db.list_all().await[0];
    assert_eq!(task.repo_path, path);
    assert!(state.db.list_repo_paths().await.is_empty());
    assert!(
        log.lines().any(|line| line.contains("WARN")
            && line.contains(&task.id.to_string())
            && line.contains(&path)
            && line.contains("save_repo_path was never sent")),
        "{log}"
    );
}
