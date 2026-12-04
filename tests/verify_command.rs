#![allow(clippy::unwrap_used)]
#![allow(clippy::disallowed_methods)] // tests: a hung child fails the run, not a board
//! Integration: verify_command stored under a path string equal to
//! task.repo_path is found by the wrap-up lookup when called with
//! the repo_path from a real task row.

use dispatch_tui::dispatch::fetch_verify_command;
use dispatch_tui::store::{CreateTaskRequest, RepoConfigStore, Store, TaskCrud, TaskRead};

#[tokio::test]
async fn verify_command_lookup_matches_task_repo_path() {
    let db = Store::open_in_memory().unwrap();

    // Register a verify command for the repo path. The store only sets a
    // command on a saved path.
    db.save_repo_path("/home/me/repo").await.unwrap();
    db.set_verify_command("/home/me/repo", Some("cargo test"))
        .await
        .unwrap();

    // Create a real task row with repo_path pointing at that repo.
    let task_id = db
        .create_task(
            CreateTaskRequest {
                description: "desc",
                ..CreateTaskRequest::fixture("Test task", "/home/me/repo")
            },
            &dispatch_tui::models::ChangeActor::Operator,
        )
        .await
        .unwrap();

    // Load the task back from the DB — this is the same call chain as dispatch.
    let task = db.get_task(task_id).await.unwrap();

    // Use task.repo_path as the key, exactly as exec_dispatch_agent does.
    let fetched = fetch_verify_command(&db, &task.repo_path).await.unwrap();
    assert_eq!(fetched.as_deref(), Some("cargo test"));
}

#[tokio::test]
async fn verify_command_lookup_returns_none_for_unregistered_path() {
    let db = Store::open_in_memory().unwrap();

    let fetched = fetch_verify_command(&db, "/not/registered").await.unwrap();
    assert_eq!(fetched, None);
}

#[tokio::test]
async fn verify_command_lookup_requires_exact_path_match() {
    let db = Store::open_in_memory().unwrap();

    // Store under expanded path
    db.save_repo_path("/home/me/repo").await.unwrap();
    db.set_verify_command("/home/me/repo", Some("cargo test"))
        .await
        .unwrap();

    // Exact match works
    let found = fetch_verify_command(&db, "/home/me/repo").await.unwrap();
    assert_eq!(found.as_deref(), Some("cargo test"));

    // Different string (e.g. trailing slash) does NOT match
    let not_found = fetch_verify_command(&db, "/home/me/repo/").await.unwrap();
    assert_eq!(not_found, None, "trailing slash must not match");
}
