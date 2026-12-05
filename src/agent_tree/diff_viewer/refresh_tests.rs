use super::*;
use crate::agent_tree::open_set::{read_open_set, write_open_set, write_selected_source};
use crate::agent_tree::test_repo::TestRepo;
use crate::process::{MockProcessRunner, RealProcessRunner};
use crate::worktree_admin::tests::make_linked_worktree;

/// A diff pane over a real worktree, refreshed with real git.
struct Pane {
    repo: TestRepo,
    last: LastSeen,
    lines: Vec<DiffLine>,
    state: DiffState,
}

impl Pane {
    fn new() -> Self {
        Self {
            repo: TestRepo::new(),
            last: LastSeen::default(),
            lines: Vec::new(),
            state: DiffState::new(crate::keybindings::KEY_BINDINGS),
        }
    }

    /// A pane whose tree has published unstaged work, the source most of
    /// these tests are about.
    fn unstaged() -> Self {
        let pane = Self::new();
        pane.select(ChangeSource::Unstaged);
        pane
    }

    /// Publish the open set, as the tree does.
    fn open(&self, open: &[&str]) {
        let paths: Vec<PathBuf> = open.iter().map(PathBuf::from).collect();
        write_open_set(&self.repo.root_str(), &paths).unwrap();
    }

    /// Publish the selected source, as the tree does.
    fn select(&self, source: ChangeSource) {
        write_selected_source(&self.repo.root_str(), &source).unwrap();
    }

    fn refresh_with(&mut self, runner: &dyn ProcessRunner) {
        refresh(
            self.repo.root(),
            runner,
            &mut self.last,
            &mut self.lines,
            &mut self.state,
        );
    }

    fn refresh(&mut self) {
        self.refresh_with(&RealProcessRunner::default());
    }

    fn text(&self) -> String {
        self.lines
            .iter()
            .map(|l| l.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// Real git, with every argv recorded — for the steady-state cost.
#[derive(Default)]
struct Recording {
    inner: RealProcessRunner,
    calls: std::sync::Mutex<Vec<String>>,
}

impl Recording {
    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.calls.lock().unwrap())
    }
}

impl ProcessRunner for Recording {
    fn run(&self, program: &str, args: &[&str]) -> Result<std::process::Output> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("{program} {}", args.join(" ")));
        self.inner.run(program, args)
    }

    fn run_with_timeout(
        &self,
        program: &str,
        args: &[&str],
        timeout: std::time::Duration,
    ) -> Result<std::process::Output> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("{program} {}", args.join(" ")));
        self.inner.run_with_timeout(program, args, timeout)
    }
}

#[test]
fn an_empty_open_set_blanks_the_pane_without_asking_git() {
    let dir = tempfile::tempdir().unwrap();
    let (root, _) = make_linked_worktree(dir.path(), "task");
    let mut last = LastSeen::default();
    let mut lines = vec![DiffLine {
        kind: DiffLineKind::Context,
        text: "stale".into(),
    }];
    let mut state = DiffState::new(crate::keybindings::KEY_BINDINGS);
    state.notice = Some("old".into());
    let runner = MockProcessRunner::new(vec![]);

    refresh(Path::new(&root), &runner, &mut last, &mut lines, &mut state);

    assert!(lines.is_empty());
    assert_eq!(state.notice, None);
    assert!(runner.recorded_calls().is_empty());
}

/// By default the pane shows unstaged work.
#[test]
fn a_first_refresh_builds_the_document_of_unstaged_work() {
    let mut pane = Pane::unstaged();
    pane.repo.append("seed.txt", "more\n");
    pane.open(&["seed.txt"]);

    pane.refresh();

    assert!(pane
        .lines
        .iter()
        .any(|l| l.kind == DiffLineKind::Heading && l.text == "seed.txt"));
    assert!(pane
        .lines
        .iter()
        .any(|l| l.kind == DiffLineKind::Added && l.text == "+more"));
    assert_eq!(pane.state.notice, None);
}

/// An open untracked file shows its whole contents as additions.
#[test]
fn an_open_untracked_file_shows_its_whole_contents() {
    let mut pane = Pane::unstaged();
    pane.repo.write("new.rs", "one\n");
    pane.open(&["new.rs"]);

    pane.refresh();

    assert!(
        pane.lines.iter().any(|l| l.text == "+one"),
        "{}",
        pane.text()
    );
}

/// The counts cannot see an untracked file change, so its contents are
/// part of the fingerprint: a growing new file must not freeze at its
/// first read.
#[test]
fn a_growing_untracked_file_is_re_read() {
    let mut pane = Pane::unstaged();
    pane.repo.write("new.rs", "one\n");
    pane.open(&["new.rs"]);
    pane.refresh();

    pane.repo.append("new.rs", "two\n");
    pane.refresh();

    assert!(
        pane.lines.iter().any(|l| l.text == "+two"),
        "{}",
        pane.text()
    );
}

/// An edit that keeps the line counts (`5` → `10` → `15` is `+1 -1` each
/// time) still moves the open file's size or modification time, which are
/// part of the fingerprint for a source that reads the working tree.
#[test]
fn an_edit_that_keeps_the_line_counts_is_re_read() {
    let mut pane = Pane::unstaged();
    pane.repo.write("conf.toml", "timeout = 5\n");
    pane.repo.commit_all("conf");
    pane.repo.write("conf.toml", "timeout = 10\n");
    pane.open(&["conf.toml"]);
    pane.refresh();

    pane.repo.write("conf.toml", "timeout = 15\n");
    let file = std::fs::File::options()
        .write(true)
        .open(pane.repo.root().join("conf.toml"))
        .unwrap();
    file.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000))
        .unwrap();
    pane.refresh();

    assert!(
        pane.lines.iter().any(|l| l.text == "+timeout = 15"),
        "{}",
        pane.text()
    );
}

/// Staging a new file and editing nothing further moves it from untracked
/// to absent, with an empty count answer both before and after. It must
/// leave the pane rather than keep its whole-file diff on screen.
#[test]
fn staging_an_open_untracked_file_takes_it_out_of_the_pane() {
    let mut pane = Pane::unstaged();
    pane.repo.write("new.rs", "one\n");
    pane.open(&["new.rs"]);
    pane.refresh();
    assert!(!pane.lines.is_empty());

    pane.repo.git(&["add", "new.rs"]);
    pane.refresh();

    assert!(pane.lines.is_empty(), "{}", pane.text());
}

/// AgentTreeSourceIsOneSelection: the pane reads the selection from where
/// it reads the open set and follows it — to a commit and back again —
/// even though nothing in the worktree moved in between.
#[test]
fn the_pane_follows_the_selected_source() {
    let mut pane = Pane::unstaged();
    let fork = pane.repo.head();
    pane.repo.write("a.rs", "a1\n");
    pane.repo.commit_all("first");
    pane.repo.write("a.rs", "a1\na2\n");
    let second = pane.repo.commit_all("second");
    pane.repo.write("a.rs", "a1\na2\nwork in progress\n");
    pane.open(&["a.rs"]);

    pane.refresh();
    assert!(pane.text().contains("+work in progress"), "{}", pane.text());
    assert!(!pane.text().contains("+a2"), "{}", pane.text());

    pane.select(ChangeSource::Commit { id: second });
    pane.refresh();
    assert!(pane.text().contains("+a2"), "{}", pane.text());
    assert!(!pane.text().contains("work in progress"), "{}", pane.text());

    pane.select(ChangeSource::Branch {
        fork_point: Some(fork),
    });
    pane.refresh();
    assert!(pane.text().contains("+a1"), "{}", pane.text());
    assert!(pane.text().contains("+a2"), "{}", pane.text());
    assert!(pane.text().contains("+work in progress"), "{}", pane.text());

    pane.select(ChangeSource::Unstaged);
    pane.refresh();
    assert!(pane.text().contains("+work in progress"), "{}", pane.text());
    assert!(!pane.text().contains("+a2"), "{}", pane.text());
}

/// Nothing published reads as the whole branch with no fork point yet,
/// which has nothing to compare against: the pane shows nothing.
#[test]
fn an_unpublished_selection_shows_nothing() {
    let mut pane = Pane::new();
    pane.repo.append("seed.txt", "more\n");
    pane.open(&["seed.txt"]);

    pane.refresh();

    assert!(pane.lines.is_empty(), "{}", pane.text());
    assert_eq!(pane.state.notice, None);
}

/// A path the agent committed since it was opened shows nothing — and
/// stays open (OpenDiffPathsMaySurviveTheirFiles).
#[test]
fn a_path_committed_since_it_was_opened_shows_nothing_and_stays_open() {
    let mut pane = Pane::unstaged();
    pane.repo.append("seed.txt", "more\n");
    pane.open(&["seed.txt"]);
    pane.refresh();
    assert!(!pane.lines.is_empty());

    pane.repo.commit_all("commit it");
    pane.refresh();

    assert!(pane.lines.is_empty(), "{}", pane.text());
    assert_eq!(
        read_open_set(&pane.repo.root_str()).unwrap(),
        vec![PathBuf::from("seed.txt")]
    );
}

/// The steady-state cost: a pass where nothing moved re-reads no contents,
/// so it runs fewer git commands than the pass that built the document,
/// and leaves the document as it was.
#[test]
fn a_refresh_where_nothing_moved_skips_the_diff() {
    let mut pane = Pane::unstaged();
    pane.repo.append("seed.txt", "more\n");
    pane.open(&["seed.txt"]);
    let runner = Recording::default();

    pane.refresh_with(&runner);
    let building = runner.take();
    let built = pane.lines.clone();
    pane.refresh_with(&runner);
    let steady = runner.take();

    assert_eq!(pane.lines, built);
    assert!(
        steady.len() < building.len(),
        "steady {steady:?} vs building {building:?}"
    );
}

/// A failed git query leaves the document untouched and says so, the same
/// way the tree keeps its last good tree.
#[test]
fn a_failed_git_query_keeps_the_last_document_and_sets_a_notice() {
    let dir = tempfile::tempdir().unwrap();
    let (root, _) = make_linked_worktree(dir.path(), "task");
    write_open_set(&root, &[PathBuf::from("a.rs")]).unwrap();
    write_selected_source(&root, &ChangeSource::Unstaged).unwrap();
    let mut last = LastSeen::default();
    let kept = vec![DiffLine {
        kind: DiffLineKind::Context,
        text: "the last good document".into(),
    }];
    let mut lines = kept.clone();
    let mut state = DiffState::new(crate::keybindings::KEY_BINDINGS);
    let runner = MockProcessRunner::new(vec![MockProcessRunner::fail(
        "fatal: unable to read index.lock",
    )]);

    refresh(Path::new(&root), &runner, &mut last, &mut lines, &mut state);

    assert_eq!(lines, kept);
    let notice = state.notice.expect("a notice");
    assert!(notice.contains("index.lock"), "{notice}");
}

/// agent-tree.allium: RefreshAgentTreeDiff, "An unreadable open set or
/// selection is an error". The pane keeps its document and names the file.
#[test]
fn an_unreadable_open_set_or_selection_keeps_the_last_document_and_sets_a_notice() {
    let dir = tempfile::tempdir().unwrap();
    let (root, admin) = make_linked_worktree(dir.path(), "task");
    let kept = vec![DiffLine {
        kind: DiffLineKind::Context,
        text: "the last good document".into(),
    }];
    let runner = MockProcessRunner::new(vec![]);

    std::fs::write(admin.join("dispatch-agent-tree.json"), b"{ not json").unwrap();
    let mut lines = kept.clone();
    let mut state = DiffState::new(crate::keybindings::KEY_BINDINGS);
    refresh(
        Path::new(&root),
        &runner,
        &mut LastSeen::default(),
        &mut lines,
        &mut state,
    );
    assert_eq!(lines, kept);
    assert!(state.notice.expect("a notice").contains("open set"));

    write_open_set(&root, &[PathBuf::from("a.rs")]).unwrap();
    std::fs::write(
        admin.join("dispatch-agent-tree-source.json"),
        br#"{"kind":"commit","id":"--output=/tmp/x"}"#,
    )
    .unwrap();
    let mut state = DiffState::new(crate::keybindings::KEY_BINDINGS);
    refresh(
        Path::new(&root),
        &runner,
        &mut LastSeen::default(),
        &mut lines,
        &mut state,
    );
    assert_eq!(lines, kept);
    assert!(state.notice.expect("a notice").contains("selected source"));
}

#[test]
fn the_notice_clears_on_the_next_good_pass() {
    let mut pane = Pane::unstaged();
    pane.repo.append("seed.txt", "more\n");
    pane.open(&["seed.txt"]);
    pane.state.notice = Some("earlier failure".into());

    pane.refresh();

    assert_eq!(pane.state.notice, None);
}

/// OneOpenFileAtATime: opening another file replaces the document, so it
/// starts at the top rather than where the user had scrolled the last one.
#[test]
fn opening_another_file_scrolls_back_to_the_top() {
    let mut pane = Pane::unstaged();
    pane.repo.write("long.rs", &"line\n".repeat(40));
    pane.repo.write("short.rs", "one\n");
    pane.open(&["long.rs"]);
    pane.refresh();
    pane.state.offset = 30;

    pane.open(&["short.rs"]);
    pane.refresh();

    assert_eq!(pane.state.offset(), 0);
}

/// A plain refresh of the same file keeps the user's place.
#[test]
fn a_refresh_of_the_same_file_keeps_the_scroll_position() {
    let mut pane = Pane::unstaged();
    pane.repo.write("long.rs", &"line\n".repeat(40));
    pane.open(&["long.rs"]);
    pane.refresh();
    pane.state.offset = 30;

    pane.repo.append("long.rs", "more\n");
    pane.refresh();

    assert_eq!(pane.state.offset(), 30);
}
