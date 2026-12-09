use super::*;
use crate::agent_tree::test_repo::TestRepo;
use crate::process::RealProcessRunner;

fn diff_of(
    repo: &TestRepo,
    source: &ChangeSource,
    path: &str,
    untracked: &[&str],
) -> Option<FileDiff> {
    file_diff(
        repo.root(),
        source,
        Path::new(path),
        &untracked_set(untracked),
        &RealProcessRunner::default(),
    )
    .expect("file_diff")
}

fn body(diff: Option<FileDiff>) -> String {
    match diff.map(|d| d.content) {
        Some(FileDiffContent::Shown(body)) => body,
        other => panic!("expected a shown diff, got {other:?}"),
    }
}

/// RefreshAgentTreeDiff's "Untracked files": an open untracked path is a
/// diff against nothing — every line an addition. Not a refusal, and no
/// advice to stage it: in this view staging would remove it.
#[test]
fn an_untracked_file_is_shown_whole_as_additions() {
    let repo = TestRepo::new();
    repo.write("new.rs", "one\ntwo\n");

    let body = body(diff_of(
        &repo,
        &ChangeSource::Unstaged,
        "new.rs",
        &["new.rs"],
    ));

    let added: Vec<&str> = body
        .lines()
        .filter(|l| l.starts_with('+') && !l.starts_with("+++"))
        .collect();
    assert_eq!(added, vec!["+one", "+two"], "{body}");
    assert!(!body
        .lines()
        .any(|l| l.starts_with('-') && !l.starts_with("---")));
}

/// Both refusals apply to an untracked file's contents as to any diff.
#[test]
fn an_untracked_binary_file_is_refused_as_binary() {
    let repo = TestRepo::new();
    repo.write_bytes("logo.png", b"\x89PNG\0\x01\x02\x03\0binary");

    let diff =
        diff_of(&repo, &ChangeSource::Unstaged, "logo.png", &["logo.png"]).expect("a refusal");

    assert_eq!(diff.content, FileDiffContent::Refused(DiffRefusal::Binary));
}

#[test]
fn an_untracked_file_too_large_to_show_is_refused() {
    let repo = TestRepo::new();
    repo.write("huge.txt", &"x\n".repeat(DIFF_MAX_BYTES));

    let diff =
        diff_of(&repo, &ChangeSource::Unstaged, "huge.txt", &["huge.txt"]).expect("a refusal");

    assert_eq!(
        diff.content,
        FileDiffContent::Refused(DiffRefusal::TooLarge)
    );
}

/// A file over the cap is refused on its size alone, before git reads it
/// into memory: a growing log would otherwise be read whole every tick.
#[test]
fn an_untracked_file_over_the_cap_is_refused_without_asking_git() {
    let repo = TestRepo::new();
    repo.write("huge.log", &"x\n".repeat(DIFF_MAX_BYTES));
    let runner = crate::process::MockProcessRunner::new(vec![]);

    let diff = file_diff(
        repo.root(),
        &ChangeSource::Unstaged,
        Path::new("huge.log"),
        &untracked_set(&["huge.log"]),
        &runner,
    )
    .expect("file_diff")
    .expect("a refusal");

    assert_eq!(
        diff.content,
        FileDiffContent::Refused(DiffRefusal::TooLarge)
    );
    assert!(runner.recorded_calls().is_empty());
}

/// Records the cap of every capped run and runs it for real.
#[derive(Default)]
struct CapRecorder {
    inner: RealProcessRunner,
    caps: std::sync::Mutex<Vec<usize>>,
}

impl crate::process::ProcessRunner for CapRecorder {
    fn run(&self, program: &str, args: &[&str]) -> anyhow::Result<std::process::Output> {
        self.inner.run(program, args)
    }
    fn run_with_timeout(
        &self,
        program: &str,
        args: &[&str],
        timeout: std::time::Duration,
    ) -> anyhow::Result<std::process::Output> {
        self.inner.run_with_timeout(program, args, timeout)
    }
    fn run_with_timeout_capped(
        &self,
        program: &str,
        args: &[&str],
        timeout: std::time::Duration,
        max_stdout: usize,
    ) -> anyhow::Result<std::process::Output> {
        self.caps.lock().unwrap().push(max_stdout);
        self.inner
            .run_with_timeout_capped(program, args, timeout, max_stdout)
    }
}

/// A tracked file's diff is read only up to one byte past the cap: enough
/// to know it is too large, never the whole of it.
#[test]
fn a_tracked_files_diff_is_read_no_further_than_the_cap() {
    let repo = TestRepo::new();
    repo.write(
        "big.txt", "seed
",
    );
    repo.commit_all("seed");
    repo.write(
        "big.txt",
        &"x
"
        .repeat(DIFF_MAX_BYTES),
    );
    let runner = CapRecorder::default();

    let diff = file_diff(
        repo.root(),
        &ChangeSource::Unstaged,
        Path::new("big.txt"),
        &untracked_set(&[]),
        &runner,
    )
    .expect("file_diff")
    .expect("a refusal");

    assert_eq!(
        diff.content,
        FileDiffContent::Refused(DiffRefusal::TooLarge)
    );
    assert_eq!(*runner.caps.lock().unwrap(), vec![DIFF_MAX_BYTES + 1]);
}

/// An untracked file within the cap is diffed against nothing through the
/// same capped read.
#[test]
fn an_untracked_files_diff_is_read_no_further_than_the_cap() {
    let repo = TestRepo::new();
    repo.write("new.rs", "one\n");
    let runner = CapRecorder::default();

    file_diff(
        repo.root(),
        &ChangeSource::Unstaged,
        Path::new("new.rs"),
        &untracked_set(&["new.rs"]),
        &runner,
    )
    .expect("file_diff");

    assert_eq!(*runner.caps.lock().unwrap(), vec![DIFF_MAX_BYTES + 1]);
}

/// Refusing on size first must not turn a binary file into a too-large one:
/// a NUL among its first bytes is git's own test for binary.
#[test]
fn an_untracked_binary_file_over_the_cap_still_reads_as_binary() {
    let repo = TestRepo::new();
    let mut bytes = vec![0u8; 16];
    bytes.extend(std::iter::repeat_n(b'x', DIFF_MAX_BYTES + 1));
    repo.write_bytes("blob.bin", &bytes);
    let runner = crate::process::MockProcessRunner::new(vec![]);

    let diff = file_diff(
        repo.root(),
        &ChangeSource::Unstaged,
        Path::new("blob.bin"),
        &untracked_set(&["blob.bin"]),
        &runner,
    )
    .expect("file_diff")
    .expect("a refusal");

    assert_eq!(diff.content, FileDiffContent::Refused(DiffRefusal::Binary));
    assert!(runner.recorded_calls().is_empty());
}

/// Unstaged work shows the unstaged hunk only — never staged lines under
/// a row that exists because of an unstaged one.
#[test]
fn only_the_unstaged_hunk_of_a_file_is_shown() {
    let repo = TestRepo::new();
    repo.write("seed.txt", "seed\nstaged line\n");
    repo.git(&["add", "seed.txt"]);
    repo.append("seed.txt", "unstaged line\n");

    let body = body(diff_of(&repo, &ChangeSource::Unstaged, "seed.txt", &[]));

    assert!(body.contains("+unstaged line"), "{body}");
    assert!(!body.contains("+staged line"), "{body}");
}

/// A file whose whole change is staged has nothing to show for unstaged
/// work — the same answer as a reverted one.
#[test]
fn a_fully_staged_file_has_nothing_to_show() {
    let repo = TestRepo::new();
    repo.write("seed.txt", "seed\nstaged line\n");
    repo.git(&["add", "seed.txt"]);

    assert_eq!(
        diff_of(&repo, &ChangeSource::Unstaged, "seed.txt", &[]),
        None
    );
}

/// A selected commit's diff is that commit against its parent, whatever
/// the working tree holds meanwhile.
#[test]
fn a_selected_commits_diff_is_that_commit_against_its_parent() {
    let repo = TestRepo::new();
    repo.write("a.rs", "a1\n");
    repo.commit_all("first");
    repo.write("a.rs", "a1\na2\n");
    let second = repo.commit_all("second");
    repo.write("a.rs", "work in progress\n");

    let body = body(diff_of(&repo, &commit_source(&second), "a.rs", &[]));

    assert!(body.contains("+a2"), "{body}");
    assert!(!body.contains("work in progress"), "{body}");
}

/// A root commit is diffed against the empty tree.
#[test]
fn a_root_commits_file_is_diffed_against_nothing() {
    let repo = TestRepo::new();
    let root_commit = repo.git(&["rev-list", "--max-parents=0", "HEAD"]);

    let body = body(diff_of(
        &repo,
        &commit_source(root_commit.trim()),
        "seed.txt",
        &[],
    ));

    assert!(body.contains("+seed"), "{body}");
}

/// A path the selected commit did not touch contributes nothing
/// (OpenDiffPathsMaySurviveTheirFiles: "the user selected a source that
/// does not touch it").
#[test]
fn a_path_the_selected_commit_did_not_touch_shows_nothing() {
    let repo = TestRepo::new();
    repo.write("a.rs", "a\n");
    let commit = repo.commit_all("add a");

    assert_eq!(
        diff_of(&repo, &commit_source(&commit), "seed.txt", &[]),
        None
    );
}

fn commit_source(id: &str) -> ChangeSource {
    ChangeSource::Commit { id: id.to_string() }
}

/// The whole branch shows a file's committed and uncommitted change since
/// the fork point together, and an untracked file whole.
#[test]
fn the_whole_branchs_diff_spans_commits_and_the_working_tree() {
    let repo = TestRepo::new();
    let fork = repo.head();
    repo.write("a.rs", "committed\n");
    repo.commit_all("add a");
    repo.append("a.rs", "uncommitted\n");
    repo.write("new.rs", "brand new\n");
    let branch = ChangeSource::Branch {
        fork_point: Some(fork),
    };

    let a = body(diff_of(&repo, &branch, "a.rs", &[]));
    assert!(a.contains("+committed"), "{a}");
    assert!(a.contains("+uncommitted"), "{a}");

    let new = body(diff_of(&repo, &branch, "new.rs", &["new.rs"]));
    assert!(new.contains("+brand new"), "{new}");
}

/// An open path is a literal path, never a pathspec: brackets are not a
/// glob and a leading `:` is not magic. Without that, `app/[id]/page.tsx`
/// also matches `app/i/page.tsx`, and `:x.rs` names `x.rs`.
#[test]
fn an_open_path_is_read_literally_not_as_a_pathspec() {
    let repo = TestRepo::new();
    let paths = ["app/[id]/page.tsx", "app/i/page.tsx", "x.rs", ":x.rs"];
    for path in paths {
        repo.write(path, "before\n");
    }
    repo.commit_all("add");
    for path in paths {
        repo.append(path, "after\n");
    }

    let bracketed = body(diff_of(
        &repo,
        &ChangeSource::Unstaged,
        "app/[id]/page.tsx",
        &[],
    ));
    assert!(bracketed.contains("app/[id]/page.tsx"), "{bracketed}");
    assert!(!bracketed.contains("app/i/page.tsx"), "{bracketed}");

    let colon = body(diff_of(&repo, &ChangeSource::Unstaged, ":x.rs", &[]));
    assert!(colon.contains("a/:x.rs"), "{colon}");
    assert!(!colon.contains("a/x.rs"), "{colon}");

    let fingerprint = open_files_fingerprint(
        repo.root(),
        &ChangeSource::Unstaged,
        &[PathBuf::from("app/[id]/page.tsx")],
        &RealProcessRunner::default(),
    )
    .expect("fingerprint");
    assert!(!fingerprint.contains("app/i/page.tsx"), "{fingerprint:?}");
}

/// The untracked listing reads the open paths literally too: an untracked
/// `app/i/page.tsx` is not the open `app/[id]/page.tsx`.
#[test]
fn the_untracked_listing_reads_open_paths_literally() {
    let repo = TestRepo::new();
    repo.write("app/i/page.tsx", "new\n");

    let untracked = untracked_paths(
        repo.root(),
        &[PathBuf::from("app/[id]/page.tsx")],
        &RealProcessRunner::default(),
    )
    .expect("untracked");

    assert!(untracked.is_empty(), "{untracked:?}");
}
