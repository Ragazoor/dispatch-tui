use super::*;
use crate::agent_tree::changes::ChangeSource;
// The one on-disk encoding of a linked worktree, shared with every other
// test of this placement rule — see its own doc comment.
use crate::worktree_admin::tests::make_linked_worktree;

/// A fixed temporary name is shared by two panes saving at once, so one
/// rename can move the other's half-written file into place. The write must
/// not use a name two writers can share, and must leave no temporary behind.
#[test]
fn a_write_uses_no_fixed_temporary_name_and_leaves_none_behind() {
    let dir = tempfile::tempdir().unwrap();
    let (worktree, _) = make_linked_worktree(dir.path(), "42-fix");
    let path = open_set_path(&worktree).unwrap();
    // A file at the old fixed temporary name must survive a write untouched.
    let fixed = path.with_extension("json.tmp");
    std::fs::write(&fixed, b"another writer's half file").unwrap();

    write_open_set(&worktree, &[PathBuf::from("a.rs")]).unwrap();

    assert_eq!(
        read_open_set(&worktree).unwrap(),
        vec![PathBuf::from("a.rs")]
    );
    assert_eq!(
        std::fs::read(&fixed).unwrap(),
        b"another writer's half file"
    );
    let leftovers: Vec<_> = std::fs::read_dir(path.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with(".atomic-write."))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
}

// ---- the selected source (AgentTreeSourceIsOneSelection) ----------

const ID: &str = "0123456789abcdef0123456789abcdef01234567";

/// Every source reads back as it was written: the whole branch with and
/// without its fork point, unstaged work, and one commit.
#[test]
fn every_selected_source_reads_back_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let (worktree, _) = make_linked_worktree(dir.path(), "42-fix");
    for source in [
        ChangeSource::Branch { fork_point: None },
        ChangeSource::Branch {
            fork_point: Some(ID.to_string()),
        },
        ChangeSource::Unstaged,
        ChangeSource::Commit { id: ID.to_string() },
    ] {
        write_selected_source(&worktree, &source).unwrap();
        assert_eq!(read_selected_source(&worktree).unwrap(), source);
    }
}

/// An id is handed to git as an argument, so a recorded commit or fork
/// point that is not a hex object id (an option such as `--output=x`) is not
/// trusted, and not read as some other source either: it is an error the
/// pane shows.
#[test]
fn a_selected_source_whose_id_is_not_hex_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let (worktree, _) = make_linked_worktree(dir.path(), "42-fix");
    for source in [
        ChangeSource::Commit {
            id: "--output=/tmp/x".to_string(),
        },
        ChangeSource::Branch {
            fork_point: Some("--output=/tmp/x".to_string()),
        },
    ] {
        write_selected_source(&worktree, &source).unwrap();
        let err = read_selected_source(&worktree).unwrap_err().to_string();
        assert!(err.contains("--output=/tmp/x"), "{err}");
    }
}

/// The whole branch is the default source: nothing recorded reads as it,
/// before any fork point is known.
#[test]
fn an_unwritten_selection_reads_as_the_whole_branch_with_no_fork_point() {
    let dir = tempfile::tempdir().unwrap();
    let (worktree, _) = make_linked_worktree(dir.path(), "42-fix");
    assert_eq!(
        read_selected_source(&worktree).unwrap(),
        ChangeSource::Branch { fork_point: None }
    );
}

/// The selection and the open set are two things the tree publishes;
/// writing one must not clobber the other.
#[test]
fn the_selection_and_the_open_set_are_independent() {
    let dir = tempfile::tempdir().unwrap();
    let (worktree, _) = make_linked_worktree(dir.path(), "42-fix");
    let commit = ChangeSource::Commit { id: ID.to_string() };

    write_open_set(&worktree, &paths_of(&["a.rs"])).unwrap();
    write_selected_source(&worktree, &commit).unwrap();
    assert_eq!(read_open_set(&worktree).unwrap(), paths_of(&["a.rs"]));

    write_open_set(&worktree, &paths_of(&["b.rs"])).unwrap();
    assert_eq!(read_selected_source(&worktree).unwrap(), commit);
}

/// OpenSetIsNotWorktreeState covers the selection too: nothing the pane
/// records lands inside the working tree, where git would report it.
#[test]
fn the_selection_is_never_written_inside_the_working_tree() {
    let dir = tempfile::tempdir().unwrap();
    let (worktree, _) = make_linked_worktree(dir.path(), "42-fix");

    write_selected_source(&worktree, &ChangeSource::Unstaged).unwrap();

    let stray: Vec<_> = std::fs::read_dir(&worktree)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name != ".git")
        .collect();
    assert!(stray.is_empty(), "written inside the worktree: {stray:?}");
}

/// A pane outside a linked worktree has nowhere to record a selection,
/// and reading reports the default rather than failing.
#[test]
fn a_path_that_is_not_a_linked_worktree_reads_the_default_source() {
    let dir = tempfile::tempdir().unwrap();
    let plain = dir.path().join("main-checkout");
    std::fs::create_dir_all(plain.join(".git")).unwrap();
    let plain = plain.to_string_lossy().into_owned();

    assert_eq!(
        read_selected_source(&plain).unwrap(),
        ChangeSource::Branch { fork_point: None }
    );
    assert!(write_selected_source(&plain, &ChangeSource::Unstaged).is_err());
}

fn paths_of(paths: &[&str]) -> Vec<PathBuf> {
    paths.iter().map(PathBuf::from).collect()
}

#[test]
fn the_open_set_goes_in_the_worktrees_git_admin_directory() {
    let dir = tempfile::tempdir().unwrap();
    let (worktree, admin) = make_linked_worktree(dir.path(), "42-fix");

    assert_eq!(
        open_set_path(&worktree),
        Some(admin.join("dispatch-agent-tree.json"))
    );
}

/// The whole point of the placement: nothing under the admin directory is
/// inside the working tree, so git cannot report it and the agent cannot
/// commit it. See OpenSetIsNotWorktreeState in the spec.
#[test]
fn the_open_set_is_never_written_inside_the_working_tree() {
    let dir = tempfile::tempdir().unwrap();
    let (worktree, _) = make_linked_worktree(dir.path(), "42-fix");

    write_open_set(&worktree, &paths_of(&["a.rs"])).unwrap();

    let path = open_set_path(&worktree).unwrap();
    assert!(
        !path.starts_with(&worktree),
        "{} must not be inside {worktree}",
        path.display()
    );
}

#[test]
fn a_written_set_reads_back_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let (worktree, _) = make_linked_worktree(dir.path(), "42-fix");
    // Deliberately not sorted: the round trip has to preserve the tree's
    // row order, which is what the diff pane renders in.
    let paths = paths_of(&["z.rs", "src/lib.rs", "docs/my notes.md"]);

    write_open_set(&worktree, &paths).unwrap();

    assert_eq!(read_open_set(&worktree).unwrap(), paths);
}

#[test]
fn an_unwritten_set_reads_as_empty() {
    let dir = tempfile::tempdir().unwrap();
    let (worktree, _) = make_linked_worktree(dir.path(), "42-fix");
    assert!(read_open_set(&worktree).unwrap().is_empty());
}

/// A hand-mangled file is an error the diff pane shows, not an empty set
/// (agent-tree.allium: RefreshAgentTreeDiff, "An unreadable open set or
/// selection is an error").
#[test]
fn an_unreadable_set_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let (worktree, _) = make_linked_worktree(dir.path(), "42-fix");
    let path = open_set_path(&worktree).unwrap();
    std::fs::write(&path, b"{ not json at all").unwrap();

    assert!(read_open_set(&worktree).is_err());
}

/// A path that escapes the worktree names nothing the tree ever rendered:
/// it is an error, never handed to a git command.
#[test]
fn a_path_escaping_the_worktree_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let (worktree, _) = make_linked_worktree(dir.path(), "42-fix");
    let path = open_set_path(&worktree).unwrap();
    for body in [&br#"["../outside.rs","ok.rs"]"#[..], br#"["/etc/passwd"]"#] {
        std::fs::write(&path, body).unwrap();
        assert!(read_open_set(&worktree).is_err(), "{body:?}");
    }
}

#[test]
fn writing_replaces_rather_than_merges() {
    let dir = tempfile::tempdir().unwrap();
    let (worktree, _) = make_linked_worktree(dir.path(), "42-fix");

    write_open_set(&worktree, &paths_of(&["a.rs", "b.rs"])).unwrap();
    write_open_set(&worktree, &paths_of(&["c.rs"])).unwrap();

    assert_eq!(read_open_set(&worktree).unwrap(), paths_of(&["c.rs"]));
}

#[test]
fn clearing_leaves_an_empty_set_behind() {
    let dir = tempfile::tempdir().unwrap();
    let (worktree, _) = make_linked_worktree(dir.path(), "42-fix");
    write_open_set(&worktree, &paths_of(&["a.rs"])).unwrap();

    clear_open_set(&worktree).unwrap();

    assert!(read_open_set(&worktree).unwrap().is_empty());
}

/// A main checkout's `.git` is a directory, not a pointer file, so there is
/// nowhere to put the set — and reading reports "nothing open" rather than
/// failing, which is what keeps `dispatch agent-tree` usable outside a
/// dispatched worktree.
#[test]
fn a_path_that_is_not_a_linked_worktree_has_nowhere_to_record() {
    let dir = tempfile::tempdir().unwrap();
    let plain = dir.path().join("main-checkout");
    std::fs::create_dir_all(plain.join(".git")).unwrap();
    let plain = plain.to_string_lossy().into_owned();

    assert_eq!(open_set_path(&plain), None);
    assert!(read_open_set(&plain).unwrap().is_empty());
    assert!(write_open_set(&plain, &paths_of(&["a.rs"])).is_err());
    assert!(clear_open_set(&plain).is_ok());
}
