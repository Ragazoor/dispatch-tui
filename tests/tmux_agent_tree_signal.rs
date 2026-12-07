#![expect(
    clippy::disallowed_methods,
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a hung child or a failed step fails the run, not a board"
)]
//! `KillAgentTreeDiffPaneWithItsTree` end to end: the real `dispatch
//! agent-tree` binary in a real tmux pane, reading a real board, has its pane
//! killed by tmux (which sends it SIGHUP) and must take its diff pane with it.
//! Without a handler SIGHUP ends the process without unwinding and the diff
//! pane is orphaned.

mod common;
mod tmux_harness;

use std::path::Path;
use std::process::Command;

use common::{seed_task, spawn_board};
use dispatch_tui::models::ChangeActor;
use dispatch_tui::store::{TaskCrud, TaskPatch};
use dispatch_tui::tmux::{PANE_ROLE_DIFF, PANE_ROLE_OPTION};
use tmux_harness::{poll_until, tmux_available_or_skip, TmuxServer};

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .current_dir(dir)
        .output()
        .expect("git");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// A repository with one commit on `main` and a linked worktree beside it.
fn linked_worktree(dir: &Path) -> std::path::PathBuf {
    let repo = dir.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    std::fs::write(repo.join("seed.txt"), "seed\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "seed"]);
    let worktree = dir.join("treewt");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "task",
            worktree.to_str().unwrap(),
        ],
    );
    worktree
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tree_killed_by_tmux_takes_its_diff_pane_with_it() {
    if !tmux_available_or_skip() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let worktree = linked_worktree(dir.path());
    let board = spawn_board().await;
    let id = seed_task(&board.db, "Signalled tree").await;
    board
        .db
        .patch_task(
            id,
            &TaskPatch::new().worktree(Some(worktree.to_str().unwrap())),
            &ChangeActor::Operator,
        )
        .await
        .unwrap();
    let window = format!("task-{}", id.0);
    let port = board.port.to_string();
    let data_dir = dir.path().join("data");
    std::fs::create_dir_all(&data_dir).unwrap();

    tokio::task::spawn_blocking(move || {
        let server = TmuxServer::start();
        let root = worktree.to_str().unwrap();
        server.tmux_ok(&[
            "new-session",
            "-d",
            "-s",
            "t",
            "-n",
            &window,
            "-c",
            root,
            "-x",
            "120",
            "-y",
            "40",
        ]);
        let tree = server.tmux_stdout(&[
            "split-window",
            "-d",
            "-P",
            "-F",
            "#{pane_id}",
            "-t",
            &window,
            "-c",
            root,
            "--",
            env!("CARGO_BIN_EXE_dispatch"),
            "--data-dir",
            data_dir.to_str().unwrap(),
            "agent-tree",
            &id.0.to_string(),
            "--port",
            &port,
        ]);
        let diff = server.tmux_stdout(&[
            "split-window",
            "-d",
            "-P",
            "-F",
            "#{pane_id}",
            "-t",
            &window,
            "--",
            "sleep",
            "600",
        ]);
        server.tmux_ok(&[
            "set-option",
            "-p",
            "-t",
            &diff,
            PANE_ROLE_OPTION,
            PANE_ROLE_DIFF,
        ]);

        // The agents view is what the loop draws first; the startup screen
        // before it has no section titles.
        assert!(
            poll_until(|| server
                .tmux_stdout(&["capture-pane", "-p", "-t", &tree])
                .contains("Agents [")),
            "the tree never drew: {}",
            server.tmux_stdout(&["capture-pane", "-p", "-t", &tree])
        );

        server.tmux_ok(&["kill-pane", "-t", &tree]);

        assert!(
            poll_until(|| !server.pane_exists(&diff)),
            "the diff pane outlived its tree; the tree logged:\n{}",
            std::fs::read_to_string(data_dir.join("app.log")).unwrap_or_default()
        );
    })
    .await
    .unwrap();
}
