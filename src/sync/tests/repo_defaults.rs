//! The board's read of a repository's default wrap-up mode agrees with the
//! module's, which is the one the store stamps on a new task
//! (`tasks.allium: NewTaskTakesItsRepositoryWrapUpDefault`).

use dispatch_spacetime_module as module;

use crate::models::WrapUpMode;
use crate::sync::rows::{repository_default_wrap_up_mode, RepoPathRow};

/// `(path, host, github_path, default)` rows covering each way two rows can be
/// one repository: one GitHub path at two local paths, one local path with no
/// GitHub path on either side, and a row with no default saved after the set.
const ROWS: &[(&str, &str, &str, &str)] = &[
    ("/home/a/api", "a", "org/api", "rebase"),
    ("/home/b/api", "b", "org/api", ""),
    ("/plain", "a", "", "pr"),
    ("/plain", "b", "", ""),
    ("/other", "a", "org/other", ""),
    ("/mixed", "a", "org/mixed", ""),
    ("/mixed", "b", "", "done"),
    // Two rows of one repository holding different defaults: the lowest id wins.
    ("/split", "a", "org/split", "pr"),
    ("/split", "b", "org/split", "done"),
];

#[test]
fn the_board_reads_the_default_the_module_stamps() {
    let board: Vec<RepoPathRow> = ROWS
        .iter()
        .enumerate()
        .map(|(i, (path, host, gh, mode))| RepoPathRow {
            id: i as i64 + 1,
            path: (*path).into(),
            last_used: String::new(),
            verify_command: None,
            host: (*host).into(),
            github_path: (*gh).into(),
            default_wrap_up_mode: WrapUpMode::parse(mode),
        })
        .collect();
    let store: Vec<module::RepoPath> = ROWS
        .iter()
        .enumerate()
        .map(|(i, (path, host, gh, mode))| module::RepoPath {
            id: i as i64 + 1,
            path: (*path).into(),
            last_used: String::new(),
            verify_command: String::new(),
            host: (*host).into(),
            github_path: (*gh).into(),
            default_wrap_up_mode: (*mode).into(),
        })
        .collect();
    for path in [
        "/home/a/api",
        "/home/b/api",
        "/plain",
        "/other",
        "/mixed",
        "/split",
        "/unknown",
    ] {
        assert_eq!(
            repository_default_wrap_up_mode(board.iter(), path),
            WrapUpMode::parse(&module::repository_default_wrap_up_mode(&store, path)),
            "{path}"
        );
    }
    assert_eq!(
        repository_default_wrap_up_mode(board.iter(), "/home/b/api"),
        Some(WrapUpMode::Rebase)
    );
    assert_eq!(
        repository_default_wrap_up_mode(board.iter(), "/other"),
        None
    );
}
