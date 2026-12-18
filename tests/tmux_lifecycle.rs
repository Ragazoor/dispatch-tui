#![expect(
    clippy::disallowed_methods,
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a hung child or a failed step fails the run, not a board"
)]
//! Real-tmux integration tests for the **topology** dispatch builds: which
//! windows and panes exist after an operation, on which side of a split, and
//! with which resolved cwd.
//!
//! These drive the production entry points (`dispatch_agent`, `resume_agent`,
//! `join_task_window_into_pane`, …) against a real tmux server and then ask the
//! server what it actually built. Windows created by production run the default
//! shell — `tmux::new_window` takes no command — so their panes launch stub
//! `claude` / `dispatch` binaries (named to production by the harness runner)
//! that report their own cwd, pane and argv.
//!
//! Its sibling `tests/tmux_split_hook.rs` covers the complementary question,
//! *routing*: which pane a keystroke reached, observed with capture panes it
//! creates itself.
//!
//! The board window is ours in both files, so the invariant that **no keystroke
//! ever reaches the board** is assertable throughout. It matters because the
//! board is a TUI: a stray `cd <path>` is read as keybindings (`c` opens Copy
//! Task), which is precisely what #3781 did to users.
//!
//! Why a real server is needed at all, plus the stub and isolation mechanisms:
//! tests/tmux_harness/mod.rs.

mod tmux_harness;

use std::path::{Path, PathBuf};

use dispatch_tui::dispatch;
use dispatch_tui::models::{test_pane_id, PaneId, Task, TaskId, TmuxWindow};
use dispatch_tui::process::ProcessRunner;
use dispatch_tui::test_git::git;
use dispatch_tui::tmux;

use tmux_harness::{
    await_stub_line, canonical, capture_cmd, poll_until, read_now, stub_lines,
    tmux_available_or_skip, StubLine, TmuxServer,
};

/// The board TUI window. Created first so it is the session's active window —
/// the state during any dispatch or resume triggered from the board, and the
/// pane that must never receive keystrokes.
const BOARD_WINDOW: &str = "board";
const TASK_ID: u128 = 42;

// ---------------------------------------------------------------------------
// Fixture
// ---------------------------------------------------------------------------

struct Fixture {
    // Declared before `dir`: fields drop in declaration order, so the server
    // (and the pane processes holding cwds inside `dir`) dies before the temp
    // dir is unlinked.
    server: TmuxServer,
    #[expect(
        dead_code,
        reason = "read by nothing: a drop guard, so the temp dir holding repo and board_log lives as long as the fixture"
    )]
    dir: tempfile::TempDir,
    /// The repo `task.repo_path` points at. Worktrees land in `<repo>/.worktrees`.
    repo: PathBuf,
    board_log: PathBuf,
}

fn setup_or_skip() -> Option<Fixture> {
    if !tmux_available_or_skip() {
        return None;
    }
    Some(setup())
}

fn setup() -> Fixture {
    setup_with(seed_repo)
}

/// The no-`origin`-remote variant of `setup_or_skip`, for the fallback path
/// that has no working local `origin` to fetch from at all.
fn setup_no_origin_or_skip() -> Option<Fixture> {
    if !tmux_available_or_skip() {
        return None;
    }
    Some(setup_with(seed_repo_no_origin))
}

fn setup_with(seed: fn(&Path) -> PathBuf) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let repo = seed(dir.path());
    let board_log = dir.path().join("board.log");

    let server = TmuxServer::start();
    server.tmux_ok(&[
        "new-session",
        "-d",
        "-s",
        "t",
        "-n",
        BOARD_WINDOW,
        "--",
        "sh",
        "-c",
        &capture_cmd(&board_log),
    ]);

    Fixture {
        server,
        dir,
        repo,
        board_log,
    }
}

/// A git repo with a working local `origin`, which is what `provision_worktree`
/// expects: on a successful fetch `select_start_point` compares local `<base>`
/// against `origin/<base>` and only prefers local when it holds commits origin
/// lacks; otherwise `git worktree add` is given `origin/<base>` as its start
/// point.
///
/// The origin is not cosmetic. Without it, `classify_fetch_failure`'s
/// `has_origin_remote` check short-circuits `fetch_origin` to a missing-ref
/// outcome on the first attempt — one call, no retries, no sleep — and every
/// dispatch would exercise the stale-fallback path instead of the normal one.
/// (`seed_repo_no_origin`, below, is the fixture that deliberately does that.)
fn seed_repo(root: &Path) -> PathBuf {
    let origin = root.join("origin.git");
    let repo = root.join("repo");
    git(root, &["init", "-q", "--bare", origin.to_str().unwrap()]);
    git(root, &["init", "-q", "-b", "main", repo.to_str().unwrap()]);
    std::fs::write(repo.join("README.md"), "hello\n").unwrap();
    git(&repo, &["add", "README.md"]);
    git(&repo, &["commit", "-qm", "seed"]);
    git(
        &repo,
        &["remote", "add", "origin", origin.to_str().unwrap()],
    );
    git(&repo, &["push", "-q", "origin", "main"]);
    repo
}

/// A git repo with a commit on `main` and **no `origin` remote at all** — the
/// state `classify_fetch_failure`'s `has_origin_remote` check falls back on.
/// Kept separate from `seed_repo` rather than parameterising it, since other
/// tests depend on `seed_repo`'s existing shape (a working local `origin`).
fn seed_repo_no_origin(root: &Path) -> PathBuf {
    let repo = root.join("repo");
    git(root, &["init", "-q", "-b", "main", repo.to_str().unwrap()]);
    std::fs::write(repo.join("README.md"), "hello\n").unwrap();
    git(&repo, &["add", "README.md"]);
    git(&repo, &["commit", "-qm", "seed"]);
    repo
}

/// Trimmed stdout of a git query such as `rev-parse`.
fn git_stdout(cwd: &Path, args: &[&str]) -> String {
    git(cwd, args).trim().to_string()
}

/// The agent each fixture task runs: one name per task, as the store gives.
fn agent_name(id: u128) -> String {
    format!("agent{id}")
}

fn key(id: u128) -> TaskId {
    TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f200000 | id)
}

fn task(id: u128, repo: &Path) -> Task {
    Task {
        id: key(id),
        dispatch_session_id: Some(dispatch_tui::models::DispatchSessionId(
            0x0194ed5b_f38a_71a7_93fe_7d246f201baf,
        )),
        title: "Some task".to_string(),
        description: "Do the thing".to_string(),
        repo_path: repo.to_string_lossy().into_owned(),
        ..Default::default()
    }
}

impl Fixture {
    /// The window of task `id`'s agent, named after it
    /// (`dispatch.allium: AgentWindowIsNamedAfterItsAgent`).
    fn window(&self, id: u128) -> TmuxWindow {
        TmuxWindow::parse(&agent_name(id)).unwrap()
    }

    /// Dispatch a task through the production entry point.
    fn dispatch(&self, id: u128) -> dispatch_tui::models::DispatchResult {
        dispatch::dispatch_agent(
            &task(id, &self.repo),
            &agent_name(id),
            &self.server.runner(),
            &self.server.runner(),
            None,
        )
        .expect("dispatch_agent")
    }

    /// Resume a task whose worktree exists but whose window does not.
    fn resume(&self, id: u128, worktree: &Path) -> dispatch_tui::models::ResumeResult {
        let home = tempfile::tempdir().unwrap();
        let config = home.path().join(".claude.json");
        let entry = dispatch_tui::setup::merge_mcp_config(None, dispatch_tui::DEFAULT_PORT);
        std::fs::write(&config, entry.value.to_string()).unwrap();
        let session = task(id, &self.repo).dispatch_session_id.unwrap();
        let bindings = home.path().join(".local/state/dispatch/bindings");
        std::fs::create_dir_all(&bindings).unwrap();
        std::fs::write(bindings.join(session.to_string()), "original\n").unwrap();
        let key_name: String = worktree
            .to_str()
            .unwrap()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let project = home.path().join(".claude/projects").join(key_name);
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(project.join("original.jsonl"), "{}\n").unwrap();
        let mut runner = self.server.runner();
        runner.claude_json = Some(config);
        dispatch::resume_agent(
            (key(id), session),
            None,
            &agent_name(id),
            dispatch_tui::models::AgentChoices {
                model: dispatch_tui::models::TaskModel::DEFAULT,
                code_mode_off: false,
            },
            worktree.to_str().unwrap(),
            &runner,
        )
        .expect("resume_agent")
    }

    /// Pin `window`'s agent pane into the board window. Returns the pinned pane.
    fn pin(&self, window: &TmuxWindow) -> PaneId {
        dispatch::join_task_window_into_pane(window, &self.board_pane(), &self.server.runner())
            .expect("join_task_window_into_pane")
    }

    /// Swap `into_window`'s task into the already-pinned `pane`, renaming the
    /// displaced window back to `old_task`'s window name and rewriting its
    /// `@dispatch_dir` to `old_task`'s worktree — `(window_name,
    /// worktree_path)` of the outgoing task, when it has one.
    fn swap(
        &self,
        into_window: &TmuxWindow,
        pane: &PaneId,
        old_task: Option<(&TmuxWindow, &str)>,
    ) -> PaneId {
        dispatch::swap_task_window_into_pane(into_window, pane, old_task, &self.server.runner())
            .expect("swap_task_window_into_pane")
    }

    /// An agent window with no companion pane — the state after the user toggles
    /// the tree pane off. Its pane holds open on `cat` so it cannot vanish
    /// mid-assertion.
    fn bare_agent_window(&self, id: u128) -> TmuxWindow {
        let window = self.window(id);
        self.server.tmux_ok(&[
            "new-window",
            "-d",
            "-n",
            window.as_str(),
            "--",
            "sh",
            "-c",
            "cat",
        ]);
        window
    }

    /// Block until the companion pane for `id` has started and logged itself.
    ///
    /// Doubles as the happens-before anchor for negative assertions: the
    /// companion split is what fires the `after-split-window` hook, so once this
    /// returns, anything the hook misrouted has already been written too.
    fn await_companion(&self, id: u128) -> StubLine {
        let want = format!("agent-tree {}", key(id));
        await_stub_line(&self.server, |l| l.args == want).unwrap_or_else(|| {
            panic!(
                "companion pane for task {id} never ran `{want}`; log: {:?}",
                stub_lines(&self.server)
            )
        })
    }

    /// Provision a worktree without dispatching — the state a detached task is
    /// in (worktree on disk, no live window), which is what `resume_agent`
    /// expects. Done with git directly rather than by dispatching and killing
    /// the window, so resume is observed in isolation.
    fn add_worktree(&self, id: u128) -> PathBuf {
        let branch = format!("{}-some-task", key(id));
        let path = self.repo.join(".worktrees").join(&branch);
        git(
            &self.repo,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                &branch,
                path.to_str().unwrap(),
                "origin/main",
            ],
        );
        path
    }

    /// The board window's own pane — the target a pin joins into.
    fn board_pane(&self) -> PaneId {
        test_pane_id(
            &self
                .server
                .active_pane_id(BOARD_WINDOW)
                .expect("board pane"),
        )
    }

    /// Drop everything recorded so far, so a later assertion cannot be satisfied
    /// by a stub invocation from an earlier step (e.g. the `agent-tree <id>` the
    /// original dispatch logged, when the point is that a *resync* relaunched it).
    fn clear_stub_log(&self) {
        #[expect(
            clippy::let_underscore_must_use,
            reason = "no log yet means nothing to clear"
        )]
        let _ = std::fs::remove_file(self.server.stub_log());
    }

    /// The board must never receive keystrokes. Safe to call only after the
    /// operation under test has been observed to complete, so it is not a race
    /// that happens to look clean.
    fn assert_board_untouched(&self) {
        let board = read_now(&self.board_log);
        assert!(
            board.trim().is_empty(),
            "the board TUI must never receive keystrokes — it reads them as \
             keybindings (`c` opens Copy Task). got: {board:?}"
        );
    }
}

/// Wait for the invocation of `binary` (`claude` / `dispatch`).
fn stub_for(fx: &Fixture, binary: &str) -> StubLine {
    await_stub_line(&fx.server, |l| l.name == binary).unwrap_or_else(|| {
        panic!(
            "no `{binary}` stub invocation recorded; log was: {:?}",
            stub_lines(&fx.server)
        )
    })
}

// ---------------------------------------------------------------------------
// Harness self-test
// ---------------------------------------------------------------------------

// startup.allium: ASignalledBoardRunsItsExit — a window whose old name cannot
// be put back is handed to tmux's automatic rename, which takes TUI off it.
#[test]
fn a_window_handed_back_to_tmux_stops_being_named_tui() {
    if !tmux_available_or_skip() {
        return;
    }
    let server = TmuxServer::start();
    server.tmux_ok(&["new-session", "-d", "-s", "t", "-n", "TUI"]);
    let pane = test_pane_id(&server.pane_ids("TUI")[0]);

    tmux::hand_window_name_back_to_tmux(&pane, &server.runner()).unwrap();

    assert!(
        poll_until(|| !server.has_window("TUI")),
        "still named TUI: {:?}",
        server.window_names()
    );
}

/// The `-f /dev/null` isolation is invisible when it works, so assert it. A
/// developer's `~/.tmux.conf` setting `pane-base-index`, `default-command` or a
/// hook would otherwise silently change what every test below observes, and CI
/// (which has no config) would be exercising a different tmux.
#[test]
fn harness_ignores_the_developers_tmux_config() {
    if !tmux_available_or_skip() {
        return;
    }
    let server = TmuxServer::start();
    server.tmux_ok(&["new-session", "-d", "-s", "t", "-n", "w"]);

    assert_eq!(
        server.tmux_stdout(&["show-options", "-gv", "prefix"]),
        "C-b",
        "test servers must run with tmux defaults, not the developer's config"
    );
    assert_eq!(
        server.tmux_stdout(&["show-options", "-gv", "pane-base-index"]),
        "0",
        "pane-base-index must be the default — tests that care set it explicitly"
    );
}

/// The stub seam is invisible when it works, and the failure mode is severe: a
/// real `claude` spawns a live agent and can hang on its trust prompt, a real
/// `dispatch` opens the developer's database. This replaces the two `PATH`-era
/// resolution guards with one assertion about the mechanism that now does the
/// work — the runner naming the binaries.
#[test]
fn harness_runner_names_its_own_stub_binaries() {
    if !tmux_available_or_skip() {
        return;
    }
    let server = TmuxServer::start();
    let bins = server.runner().agent_binaries();

    let stub_root = server.stub_log().parent().unwrap().to_path_buf();
    for path in [&bins.claude, &bins.dispatch] {
        let path = Path::new(path);
        assert!(
            path.starts_with(&stub_root),
            "agent binary {path:?} must live in this server's stub dir {stub_root:?}"
        );
        assert!(path.is_file(), "stub {path:?} was not written");
    }
    assert_ne!(
        bins,
        Default::default(),
        "the bare names must be overridden"
    );
}

// ---------------------------------------------------------------------------
// Step 1 — dispatch
// ---------------------------------------------------------------------------

#[test]
fn dispatch_creates_agent_window_named_after_the_agent() {
    let Some(fx) = setup_or_skip() else { return };

    let result = fx.dispatch(TASK_ID);

    assert_eq!(result.tmux_window, fx.window(TASK_ID));
    assert!(
        fx.server.has_window(fx.window(TASK_ID).as_str()),
        "expected an {} window, got: {:?}",
        agent_name(TASK_ID),
        fx.server.window_names()
    );
}

/// The real-server analogue of the argv-level
/// `dispatch_agent_opens_tmux_window_in_worktree_not_parent_repo`: that test
/// proves we passed `-c <worktree>`, this one proves tmux resolved it.
#[test]
fn dispatch_agent_window_starts_in_the_worktree_not_the_parent_repo() {
    let Some(fx) = setup_or_skip() else { return };

    let result = fx.dispatch(TASK_ID);
    let agent_pane = fx
        .server
        .active_pane_id(fx.window(TASK_ID).as_str())
        .expect("agent pane");

    let cwd = fx.server.pane_cwd(&agent_pane);
    assert_eq!(
        canonical(&cwd),
        canonical(&result.worktree_path),
        "agent pane must open in the task worktree, not the parent repo"
    );
}

#[test]
fn dispatch_launches_claude_in_the_worktree() {
    let Some(fx) = setup_or_skip() else { return };

    let result = fx.dispatch(TASK_ID);

    let line = stub_for(&fx, "claude");
    assert_eq!(
        canonical(&line.cwd),
        canonical(&result.worktree_path),
        "claude must run from the worktree; line: {line:?}"
    );
    assert!(
        line.args.contains("--plugin-dir"),
        "claude must be launched with the dispatch plugin dir; line: {line:?}"
    );
}

#[test]
fn dispatch_opens_the_companion_agent_tree_pane() {
    let Some(fx) = setup_or_skip() else { return };

    fx.dispatch(TASK_ID);

    fx.await_companion(TASK_ID);
    let window = fx.window(TASK_ID);
    assert_eq!(
        fx.server.pane_count(window.as_str()),
        2,
        "agent window should hold the agent pane plus its companion"
    );
    // The marker every later lookup depends on, read back off a real server:
    // the companion pane carries the agent-tree role and the agent's own pane
    // carries none (docs/specs/agent-tree.allium: HideAgentTreePane). Located by
    // start command rather than by the marker itself, so this cannot pass by
    // agreeing with production about the wrong pane.
    let companion = fx
        .server
        .pane_ids(window.as_str())
        .into_iter()
        .find(|id| fx.server.pane_start_command(id).contains("agent-tree"))
        .expect("companion pane");
    let agent = fx
        .server
        .active_pane_id(window.as_str())
        .expect("agent pane");
    assert_eq!(
        fx.server
            .pane_option(&companion, dispatch_tui::tmux::PANE_ROLE_OPTION),
        dispatch_tui::tmux::PANE_ROLE_AGENT_TREE,
    );
    assert_eq!(
        fx.server
            .pane_option(&agent, dispatch_tui::tmux::PANE_ROLE_OPTION),
        "",
        "the agent's own pane is not dispatch-created and must carry no role"
    );
}

/// Locks the `-b` in `split_window_horizontal_running`: the companion goes on
/// the left. Asserted via `pane_left` rather than pane index, because a `-b`
/// split renumbers indices — the very reason index-based targeting is unsafe.
#[test]
fn dispatch_companion_pane_is_on_the_left() {
    let Some(fx) = setup_or_skip() else { return };

    fx.dispatch(TASK_ID);
    let window = fx.window(TASK_ID);
    let companion = fx.await_companion(TASK_ID);

    assert_eq!(
        fx.server.leftmost_pane_id(window.as_str()).as_deref(),
        Some(companion.pane.as_str()),
        "companion pane should be leftmost; panes: {:?}",
        fx.server.pane_lefts(window.as_str())
    );
}

#[test]
fn dispatch_sets_dispatch_dir_on_the_agent_window() {
    let Some(fx) = setup_or_skip() else { return };

    let result = fx.dispatch(TASK_ID);

    assert_eq!(
        canonical(
            &fx.server
                .window_option(fx.window(TASK_ID).as_str(), "@dispatch_dir")
        ),
        canonical(&result.worktree_path),
        "@dispatch_dir is the split hook's precondition"
    );
}

/// dispatch.allium: AgentWindowsStayOffTheStatusBar.
#[test]
fn dispatch_hides_the_agent_window_from_the_status_bar() {
    let Some(fx) = setup_or_skip() else { return };

    fx.dispatch(TASK_ID);

    let window = fx.window(TASK_ID);
    assert_eq!(fx.server.status_entry(window.as_str()), "");
    assert_ne!(
        fx.server.tmux_stdout(&[
            "display-message",
            "-p",
            "-t",
            window.as_str(),
            "#{E:window-status-current-format}",
        ]),
        "",
        "the window the operator is on stays listed"
    );
    assert_ne!(fx.server.status_entry(BOARD_WINDOW), "");
}

#[test]
fn dispatch_never_types_into_the_board_window() {
    let Some(fx) = setup_or_skip() else { return };

    fx.dispatch(TASK_ID);
    fx.await_companion(TASK_ID);

    fx.assert_board_untouched();
}

// ---------------------------------------------------------------------------
// Step 2 — resume
// ---------------------------------------------------------------------------

#[test]
fn resume_creates_a_new_window_for_a_worktree_without_one() {
    let Some(fx) = setup_or_skip() else { return };
    let worktree = fx.add_worktree(TASK_ID);
    assert!(!fx.server.has_window(fx.window(TASK_ID).as_str()));

    let result = fx.resume(TASK_ID, &worktree);

    assert_eq!(result.tmux_window, fx.window(TASK_ID));
    assert!(fx.server.has_window(fx.window(TASK_ID).as_str()));
}

/// dispatch.allium: AgentWindowsStayOffTheStatusBar.
#[test]
fn resume_hides_the_new_window_from_the_status_bar() {
    let Some(fx) = setup_or_skip() else { return };
    let worktree = fx.add_worktree(TASK_ID);

    fx.resume(TASK_ID, &worktree);

    assert_eq!(fx.server.status_entry(fx.window(TASK_ID).as_str()), "");
}

/// The stale-field/live-window case this whole change fixes: the worktree's
/// window is already alive under its deterministic name (e.g. a persist that
/// never landed, or a race clearing the DB field) even though resume is being
/// asked to create one. Resume must reattach, not spawn a duplicate.
#[test]
fn resume_reattaches_to_a_live_window_without_creating_a_duplicate() {
    let Some(fx) = setup_or_skip() else { return };
    let worktree = fx.add_worktree(TASK_ID);
    let window = fx.bare_agent_window(TASK_ID);
    dispatch_tui::tmux::mark_agent_window(
        &window,
        None,
        dispatch_tui::models::WindowOwner::Task(key(TASK_ID)),
        &fx.server.runner(),
    )
    .unwrap();
    fx.clear_stub_log();

    let result = fx.resume(TASK_ID, &worktree);

    assert_eq!(result.tmux_window, window);
    assert_eq!(
        fx.server.count_windows_named(window.as_str()),
        1,
        "resume must not create a second window sharing the live one's name"
    );
    assert_eq!(
        fx.server.pane_count(window.as_str()),
        1,
        "resume must not spawn a companion pane into an already-live window"
    );
    assert!(
        stub_lines(&fx.server).is_empty(),
        "resume must not launch a fresh claude process into an already-live window"
    );
}

/// dispatch.allium's `TmuxWindowNamesAreUnique`, at the creating end. Unlike
/// resume, a dispatch has no live window to adopt — its agent has not started
/// yet — so it refuses rather than reattaching, and leaves tmux exactly as it
/// found it. Against a real server because the thing under test is what tmux
/// *would have done*: `new-window -n <taken name>` succeeds there, silently
/// producing the second window, and only the guard stops it.
#[test]
fn dispatch_refuses_to_create_a_second_window_under_a_live_name() {
    let Some(fx) = setup_or_skip() else { return };
    let window = fx.bare_agent_window(TASK_ID);
    fx.clear_stub_log();

    let err = dispatch::dispatch_agent(
        &task(TASK_ID, &fx.repo),
        &agent_name(TASK_ID),
        &fx.server.runner(),
        &fx.server.runner(),
        None,
    )
    .expect_err("dispatch must refuse a name a live window already holds");
    assert!(
        format!("{err:#}").contains("already exists"),
        "the refusal must name the conflict, got: {err:#}"
    );

    assert_eq!(
        fx.server.count_windows_named(window.as_str()),
        1,
        "the refused dispatch must leave exactly the one window that was there"
    );
    assert!(
        stub_lines(&fx.server).is_empty(),
        "a refused dispatch must launch no agent"
    );
}

/// The same invariant at the other end this task closed: exiting split mode
/// with a task pinned breaks its pane back out under the task's own name. When
/// a window already answers to that name, the pane stays where it is — killing
/// it would take a running agent's scrollback with it.
#[test]
fn breaking_a_pinned_pane_out_refuses_a_name_a_live_window_already_holds() {
    let Some(fx) = setup_or_skip() else { return };
    let window = fx.bare_agent_window(TASK_ID);
    let pinned = fx.pin(&window);
    // Pinning moved the agent's pane into the board window, freeing the name —
    // so something else can take it while the task sits in the split pane.
    let _squatter = fx.bare_agent_window(TASK_ID);

    let err = tmux::break_pane_to_window(&pinned, &window, &fx.server.runner())
        .expect_err("break-pane must refuse a name a live window already holds");
    assert!(
        format!("{err:#}").contains("already exists"),
        "the refusal must name the conflict, got: {err:#}"
    );

    assert_eq!(
        fx.server.count_windows_named(window.as_str()),
        1,
        "the refused break-out must not add a second window under the name"
    );
    assert_eq!(
        fx.server.pane_count(BOARD_WINDOW),
        2,
        "the pinned pane must stay in the board window"
    );
}

/// `--resume original` has to reach the agent's own pane, in the worktree. If it landed
/// in the companion pane or resolved the wrong cwd, resume would silently start
/// a fresh conversation instead of continuing the task's.
#[test]
fn resume_reaches_the_agent_pane_with_the_bound_token() {
    let Some(fx) = setup_or_skip() else { return };
    let worktree = fx.add_worktree(TASK_ID);

    fx.resume(TASK_ID, &worktree);

    let line = stub_for(&fx, "claude");
    assert!(
        line.args.contains("--resume original"),
        "resume must launch claude with --resume original; line: {line:?}"
    );
    assert_eq!(
        canonical(&line.cwd),
        canonical(worktree.to_str().unwrap()),
        "claude must continue from inside the worktree; line: {line:?}"
    );
    assert_eq!(
        fx.server
            .active_pane_id(fx.window(TASK_ID).as_str())
            .as_deref(),
        Some(line.pane.as_str()),
        "--resume original must reach the agent's own pane, not the companion"
    );
}

#[test]
fn resume_opens_the_companion_pane() {
    let Some(fx) = setup_or_skip() else { return };
    let worktree = fx.add_worktree(TASK_ID);

    fx.resume(TASK_ID, &worktree);

    fx.await_companion(TASK_ID);
    assert_eq!(fx.server.pane_count(fx.window(TASK_ID).as_str()), 2);
}

#[test]
fn resume_never_types_into_the_board_window() {
    let Some(fx) = setup_or_skip() else { return };
    let worktree = fx.add_worktree(TASK_ID);

    fx.resume(TASK_ID, &worktree);
    fx.await_companion(TASK_ID);

    fx.assert_board_untouched();
}

// ---------------------------------------------------------------------------
// Step 3 — split-pane: pin / swap / unpin
// ---------------------------------------------------------------------------

/// Pinning moves only the agent's own pane. The companion left behind would
/// become its window's sole pane — indistinguishable from "hidden" to the
/// agent-tree toggle — so it must be killed (docs/specs/agent-tree.allium:
/// ToggleVsSplitPaneInteraction).
/// `dispatch.allium: AgentPaneCarriesItsOwner`: the owner tag is set on the
/// agent's pane and stays with it when the split pane moves it out of its
/// window, which a window option would not.
#[test]
fn the_owner_tag_travels_with_the_agent_pane_into_the_board_window() {
    let Some(fx) = setup_or_skip() else { return };
    fx.dispatch(TASK_ID);
    let window = fx.window(TASK_ID);
    let agent_pane = fx
        .server
        .active_pane_id(window.as_str())
        .expect("agent pane");
    let tag = format!("task:{}", key(TASK_ID));
    assert_eq!(fx.server.pane_option(&agent_pane, "@dispatch_owner"), tag);

    let joined = fx.pin(&window);

    assert_eq!(joined, agent_pane.as_str());
    assert_eq!(
        fx.server.pane_option(joined.as_str(), "@dispatch_owner"),
        tag,
        "the tag moved with the pane"
    );
}

/// `dispatch.allium: OneWindowPerTask`: a second launch for a task whose
/// window is open is refused even under a new agent's name, which the
/// duplicate-name guard alone would let through.
#[test]
fn a_second_launch_of_a_task_with_an_open_window_is_refused() {
    let Some(fx) = setup_or_skip() else { return };
    fx.dispatch(TASK_ID);
    let before = fx.server.window_names();

    let err = dispatch::dispatch_agent(
        &task(TASK_ID, &fx.repo),
        "someone-else",
        &fx.server.runner(),
        &fx.server.runner(),
        None,
    )
    .expect_err("the task's window is still open");

    assert!(format!("{err:#}").contains("still open"), "{err:#}");
    assert_eq!(fx.server.window_names(), before, "nothing was opened");
}

#[test]
fn pin_joins_the_agent_pane_and_kills_the_leftover_companion() {
    let Some(fx) = setup_or_skip() else { return };
    fx.dispatch(TASK_ID);
    let window = fx.window(TASK_ID);
    // Wait for the companion, so the pin genuinely has one to clean up.
    fx.await_companion(TASK_ID);
    // Located by the harness, not by production's own lookup: an oracle that
    // called `dispatch::agent_tree_pane_id` would assert that pin killed
    // whatever that function names, and would keep passing if it named the
    // wrong pane — which is the failure mode #3856 was about.
    let companion = fx
        .server
        .pane_ids(window.as_str())
        .into_iter()
        .find(|id| fx.server.pane_start_command(id).contains("agent-tree"))
        .expect("companion pane should exist before pinning");
    let agent_pane = fx
        .server
        .active_pane_id(window.as_str())
        .expect("agent pane");

    let joined = fx.pin(&window);

    assert_eq!(
        joined,
        agent_pane.as_str(),
        "tmux preserves pane ids across a move, so the pinned pane is the agent's"
    );
    assert_eq!(
        fx.server.pane_count(BOARD_WINDOW),
        2,
        "board should hold its own pane plus the pinned agent"
    );
    assert!(
        !fx.server.pane_exists(&companion),
        "the leftover companion pane must be killed, not left as a phantom window"
    );
}

#[test]
fn pin_of_a_task_without_a_companion_pane_joins_cleanly() {
    let Some(fx) = setup_or_skip() else { return };
    let window = fx.bare_agent_window(TASK_ID);
    let agent_pane = fx
        .server
        .active_pane_id(window.as_str())
        .expect("agent pane");

    let joined = fx.pin(&window);

    assert_eq!(joined, agent_pane.as_str());
    assert_eq!(fx.server.pane_count(BOARD_WINDOW), 2);
}

/// After a swap the standalone window is renamed to the outgoing task, but
/// `swap-pane` never touched its companion — which would keep rendering the
/// previous occupant's tree under the new name. `resync_agent_tree_pane` must
/// relaunch it for the task the window now represents.
#[test]
fn swap_replaces_the_pinned_task_and_resyncs_the_companion() {
    let Some(fx) = setup_or_skip() else { return };
    let (a, b) = (TASK_ID, TASK_ID + 1);
    let dispatched_a = fx.dispatch(a);
    fx.dispatch(b);
    fx.await_companion(b);

    // Pin A, then swap B in over it.
    let pinned = fx.pin(&fx.window(a));
    fx.clear_stub_log();

    fx.swap(
        &fx.window(b),
        &pinned,
        Some((&fx.window(a), &dispatched_a.worktree_path)),
    );

    // The window holding the outgoing content is renamed to A, and its companion
    // must be relaunched for A. Polls, because the resync kills and re-splits
    // asynchronously relative to the call returning.
    let companion = fx.await_companion(a);
    // `swap_task_window_into_pane` rewrites the renamed window's @dispatch_dir
    // to A's worktree immediately after the rename and before resyncing — see
    // docs/specs/split-pane.allium's SwapSplitPane — so the resync's start
    // directory reflects the window's new identity rather than racing whatever
    // @dispatch_dir happened to hold from when the window was still task B's.
    assert!(
        canonical(&companion.cwd).ends_with(&format!("{}-some-task", key(a))),
        "expected the companion to start in A's own worktree, got: {:?}",
        companion.cwd
    );
    assert!(
        fx.server.has_window(fx.window(a).as_str()),
        "the outgoing task's window should exist under its own name again; got {:?}",
        fx.server.window_names()
    );
}

/// dispatch.allium's `TmuxWindowNamesAreUnique`, at the one place dispatch
/// assigns a name to a window that already has one.
///
/// The swap renames the displaced window to the outgoing task's name. If a
/// window already answers to that name, completing the rename leaves two that
/// do — and from then on tmux cannot be asked about that task at all: every
/// name-targeted operation is refused as ambiguous until a human closes one of
/// them. This is the state a stale-state double swap reached in the field (two
/// windows named task-4749). The swap must fail instead.
///
/// Real tmux rather than a mock because the whole point is tmux's own
/// willingness to hold two windows under one name — which `rename-window`
/// does silently, and which no argv-shape assertion can observe.
#[test]
fn swap_refuses_to_rename_onto_a_live_window_name() {
    let Some(fx) = setup_or_skip() else { return };
    let (a, b) = (TASK_ID, TASK_ID + 1);
    let dispatched_a = fx.dispatch(a);
    fx.dispatch(b);
    fx.await_companion(b);

    let pinned = fx.pin(&fx.window(a));
    // A's window was consumed by the pin. Something re-creates it — a resume
    // racing the pin, or an earlier swap that already renamed a window to A.
    let usurper = fx.bare_agent_window(a);
    assert!(fx.server.has_window(usurper.as_str()));

    let err = dispatch::swap_task_window_into_pane(
        &fx.window(b),
        &pinned,
        Some((&fx.window(a), &dispatched_a.worktree_path)),
        &fx.server.runner(),
    )
    .expect_err("a swap that would duplicate a window name must fail");
    assert!(
        format!("{err:#}").contains("already exists"),
        "expected the duplicate-name refusal, got: {err:#}"
    );

    let names = fx.server.window_names();
    assert_eq!(
        names.iter().filter(|n| *n == usurper.as_str()).count(),
        1,
        "exactly one window may carry the name; got {names:?}"
    );
}

/// `pane-base-index 1` is a common user setting, and it makes the `<window>.0`
/// target form unresolvable — no pane has index 0. Regression test for the swap
/// source, which must address the pane by id.
///
/// This is learning #324 (never target a pane by hardcoded index) in a spot
/// #3781 did not sweep. A `-b` split also renumbers indices, so index-based
/// targeting is unsafe even at the default base index.
#[test]
fn swap_works_when_pane_base_index_is_1() {
    let Some(fx) = setup_or_skip() else { return };
    fx.server
        .tmux_ok(&["set-option", "-g", "pane-base-index", "1"]);
    let (a, b) = (TASK_ID, TASK_ID + 1);
    let dispatched_a = fx.dispatch(a);
    fx.dispatch(b);
    fx.await_companion(b);

    let pinned = fx.pin(&fx.window(a));

    // Panics with "can't find pane: 0" if the swap source is ever an index again.
    fx.swap(
        &fx.window(b),
        &pinned,
        Some((&fx.window(a), &dispatched_a.worktree_path)),
    );
}

#[test]
fn unpin_breaks_the_pane_back_into_its_own_window() {
    let Some(fx) = setup_or_skip() else { return };
    let window = fx.bare_agent_window(TASK_ID);
    let pinned = fx.pin(&window);
    assert!(
        !fx.server.has_window(window.as_str()),
        "window consumed by the pin"
    );

    tmux::break_pane_to_window(&pinned, &window, &fx.server.runner()).expect("unpin");

    assert!(
        fx.server.has_window(window.as_str()),
        "unpin should restore the task's own window; got {:?}",
        fx.server.window_names()
    );
    assert_eq!(
        fx.server.pane_ids(window.as_str()),
        vec![pinned.to_string()],
        "the same pane should be restored, not a fresh one"
    );
    assert_eq!(
        fx.server.pane_count(BOARD_WINDOW),
        1,
        "board should be back to just its own pane"
    );
}

// -- leftover window: a pane dispatch did not mark keeps the pinned window ---
//
// docs/specs/split-pane.allium: PinTaskInSplitPane's "Leftover window"
// guidance, ExitSplitMode and SwapSplitPane. Reached in the field as task
// #98356: an exit refused on every [s] because the pinned task's own window
// was still there.

impl Fixture {
    /// Split an unmarked shell pane into `window` beside its agent — the user's
    /// own `prefix %`, which dispatch has no claim to and must not kill.
    fn split_unmarked_pane(&self, window: &TmuxWindow) -> String {
        self.server.tmux_stdout(&[
            "split-window",
            "-d",
            "-P",
            "-F",
            "#{pane_id}",
            "-t",
            window.as_str(),
            "--",
            "sh",
            "-c",
            "cat",
        ])
    }

    /// `window` holds exactly `panes`, in any order: what it held before the pin.
    fn assert_panes(&self, window: &TmuxWindow, panes: &[&str]) {
        let got: std::collections::BTreeSet<String> =
            self.server.pane_ids(window.as_str()).into_iter().collect();
        let want = panes.iter().map(|p| p.to_string()).collect();
        assert_eq!(got, want, "{window} must hold what it held before the pin");
    }
}

#[test]
fn pin_tags_a_window_an_unmarked_pane_keeps_alive() {
    let Some(fx) = setup_or_skip() else { return };
    let window = fx.bare_agent_window(TASK_ID);
    let users_pane = fx.split_unmarked_pane(&window);

    let pinned = fx.pin(&window);

    assert!(
        fx.server.pane_exists(&users_pane),
        "a pane dispatch did not mark is not dispatch's to kill"
    );
    assert_eq!(
        fx.server
            .window_option(window.as_str(), tmux::AWAITS_PANE_OPTION),
        pinned.as_str(),
        "the surviving window must name the pane it awaits"
    );
}

#[test]
fn exit_rejoins_the_pinned_pane_into_the_window_awaiting_it() {
    let Some(fx) = setup_or_skip() else { return };
    let window = fx.bare_agent_window(TASK_ID);
    let users_pane = fx.split_unmarked_pane(&window);
    let pinned = fx.pin(&window);

    let tag = dispatch::restore_pinned_pane(&pinned, &window, None, &fx.server.runner())
        .expect("the window the pane came from is not a duplicate");
    assert!(matches!(tag, dispatch::HomeTag::Cleared), "{tag:?}");

    assert_eq!(fx.server.count_windows_named(window.as_str()), 1);
    fx.assert_panes(&window, &[pinned.as_str(), &users_pane]);
    assert_eq!(fx.server.pane_count(BOARD_WINDOW), 1);
    assert_eq!(
        fx.server
            .window_option(window.as_str(), tmux::AWAITS_PANE_OPTION),
        "",
        "the tag is spent once the pane is back"
    );
}

#[test]
fn clearing_the_pinned_task_spares_the_leftover_window_and_clears_its_tag() {
    let Some(fx) = setup_or_skip() else { return };
    let window = fx.bare_agent_window(TASK_ID);
    let users_pane = fx.split_unmarked_pane(&window);
    fx.pin(&window);

    dispatch::kill_task_window(&window, &fx.server.runner()).expect("clear the task's window");

    assert!(
        fx.server.pane_exists(&users_pane),
        "the user's pane is not dispatch's to kill"
    );
    assert_eq!(fx.server.count_windows_named(window.as_str()), 1);
    assert_eq!(
        fx.server
            .window_option(window.as_str(), tmux::AWAITS_PANE_OPTION),
        "",
        "the pane it waited for is gone, so the tag must not linger"
    );
}

#[test]
fn the_if_present_kill_spares_the_leftover_window_and_ignores_an_absent_one() {
    let Some(fx) = setup_or_skip() else { return };
    let window = fx.bare_agent_window(TASK_ID);
    let users_pane = fx.split_unmarked_pane(&window);
    fx.pin(&window);

    dispatch::kill_task_window_if_present(&window, &fx.server.runner()).expect("spare");

    assert!(fx.server.pane_exists(&users_pane));
    assert_eq!(
        fx.server
            .window_option(window.as_str(), tmux::AWAITS_PANE_OPTION),
        ""
    );
    let gone = fx.window(TASK_ID + 1);
    dispatch::kill_task_window_if_present(&gone, &fx.server.runner())
        .expect("an absent window is not an error");
}

#[test]
fn respawning_the_pinned_pane_clears_its_home_tag() {
    let Some(fx) = setup_or_skip() else { return };
    let window = fx.bare_agent_window(TASK_ID);
    let pinned = fx.pin(&window);
    assert_eq!(
        fx.server
            .pane_option(pinned.as_str(), tmux::HOME_WINDOW_OPTION),
        window.as_str(),
        "the pin tags the pane"
    );

    let tag = dispatch::respawn_pinned_pane(&pinned, &fx.server.runner()).expect("respawn");
    assert!(matches!(tag, dispatch::HomeTag::Cleared), "{tag:?}");

    assert_eq!(
        fx.server
            .pane_option(pinned.as_str(), tmux::HOME_WINDOW_OPTION),
        "",
        "the respawned shell must not remember a home"
    );
}

#[test]
fn restoring_the_pinned_pane_clears_its_home_tag() {
    let Some(fx) = setup_or_skip() else { return };
    let window = fx.bare_agent_window(TASK_ID);
    let pinned = fx.pin(&window);

    let tag =
        dispatch::restore_pinned_pane(&pinned, &window, None, &fx.server.runner()).expect("unpin");
    assert!(matches!(tag, dispatch::HomeTag::Cleared), "{tag:?}");

    assert_eq!(
        fx.server
            .pane_option(pinned.as_str(), tmux::HOME_WINDOW_OPTION),
        ""
    );
}

#[test]
fn clearing_a_task_window_with_no_awaiting_tag_still_kills_it() {
    let Some(fx) = setup_or_skip() else { return };
    let window = fx.bare_agent_window(TASK_ID);

    dispatch::kill_task_window(&window, &fx.server.runner()).expect("kill");

    assert_eq!(fx.server.count_windows_named(window.as_str()), 0);
}

#[test]
fn exit_without_a_leftover_window_breaks_the_pane_out() {
    let Some(fx) = setup_or_skip() else { return };
    let window = fx.bare_agent_window(TASK_ID);
    let pinned = fx.pin(&window);

    let tag =
        dispatch::restore_pinned_pane(&pinned, &window, None, &fx.server.runner()).expect("unpin");
    assert!(matches!(tag, dispatch::HomeTag::Cleared), "{tag:?}");

    assert_eq!(
        fx.server.pane_ids(window.as_str()),
        vec![pinned.to_string()]
    );
    assert_eq!(fx.server.pane_count(BOARD_WINDOW), 1);
}

#[test]
fn exit_break_out_carries_the_worktree_dir_to_the_new_window() {
    // break-pane -n makes a new window, and window options stay with the old
    // one, so the restored window has no @dispatch_dir unless the exit writes
    // it (split-pane.allium: AgentWindowSplitStartsInTaskWorktree).
    let Some(fx) = setup_or_skip() else { return };
    let window = fx.bare_agent_window(TASK_ID);
    tmux::set_window_dispatch_dir(&window, "/work/tree", &fx.server.runner())
        .expect("seed @dispatch_dir");
    let pinned = fx.pin(&window);

    let tag =
        dispatch::restore_pinned_pane(&pinned, &window, Some("/work/tree"), &fx.server.runner())
            .expect("unpin");
    assert!(matches!(tag, dispatch::HomeTag::Cleared), "{tag:?}");

    assert_eq!(
        fx.server.window_option(window.as_str(), "@dispatch_dir"),
        "/work/tree",
        "the restored window must keep the split hook's precondition"
    );
}

/// dispatch.allium: AgentWindowsStayOffTheStatusBar. break-pane makes a new
/// window, which starts without the hiding option.
#[test]
fn exit_break_out_hides_the_new_window_from_the_status_bar() {
    let Some(fx) = setup_or_skip() else { return };
    let window = fx.bare_agent_window(TASK_ID);
    let pinned = fx.pin(&window);

    let tag =
        dispatch::restore_pinned_pane(&pinned, &window, None, &fx.server.runner()).expect("unpin");
    assert!(matches!(tag, dispatch::HomeTag::Cleared), "{tag:?}");

    assert_eq!(fx.server.status_entry(window.as_str()), "");
}

#[test]
fn exit_still_refuses_a_window_that_does_not_await_the_pane() {
    let Some(fx) = setup_or_skip() else { return };
    let window = fx.bare_agent_window(TASK_ID);
    let pinned = fx.pin(&window);
    let _squatter = fx.bare_agent_window(TASK_ID);

    let err = dispatch::restore_pinned_pane(&pinned, &window, None, &fx.server.runner())
        .expect_err("a window from anywhere else is a duplicate");
    assert!(
        format!("{err:#}").contains("already exists"),
        "the refusal must name the conflict, got: {err:#}"
    );
    assert_eq!(fx.server.count_windows_named(window.as_str()), 1);
    assert_eq!(fx.server.pane_count(BOARD_WINDOW), 2);
}

#[test]
fn swap_rejoins_the_outgoing_pane_into_its_leftover_window() {
    let Some(fx) = setup_or_skip() else { return };
    let (a, b) = (TASK_ID, TASK_ID + 1);
    let window_a = fx.bare_agent_window(a);
    let users_pane = fx.split_unmarked_pane(&window_a);
    let window_b = fx.bare_agent_window(b);
    let pane_b = fx.server.active_pane_id(window_b.as_str()).expect("pane b");
    let pinned_a = fx.pin(&window_a);

    let now_pinned = fx.swap(&window_b, &pinned_a, Some((&window_a, "/tmp")));

    assert_eq!(now_pinned, pane_b.as_str());
    assert_eq!(fx.server.count_windows_named(window_a.as_str()), 1);
    fx.assert_panes(&window_a, &[pinned_a.as_str(), &users_pane]);
    assert!(
        !fx.server.has_window(window_b.as_str()),
        "B's window held only B's agent, so it is consumed like a pin; got {:?}",
        fx.server.window_names()
    );
    assert!(fx.server.pane_ids(BOARD_WINDOW).contains(&pane_b));
}

#[test]
fn swap_refuses_before_moving_any_pane_when_the_outgoing_name_is_taken() {
    let Some(fx) = setup_or_skip() else { return };
    let (a, b) = (TASK_ID, TASK_ID + 1);
    let window_a = fx.bare_agent_window(a);
    let window_b = fx.bare_agent_window(b);
    let pane_b = fx.server.active_pane_id(window_b.as_str()).expect("pane b");
    let pinned_a = fx.pin(&window_a);
    let _squatter = fx.bare_agent_window(a);

    let err = dispatch::swap_task_window_into_pane(
        &window_b,
        &pinned_a,
        Some((&window_a, "/tmp")),
        &fx.server.runner(),
    )
    .expect_err("the outgoing name is held by a window that does not await it");
    assert!(
        format!("{err:#}").contains("already exists"),
        "got: {err:#}"
    );

    assert!(
        fx.server
            .pane_ids(BOARD_WINDOW)
            .contains(&pinned_a.to_string()),
        "a refused swap must leave the pinned pane where the board thinks it is"
    );
    assert_eq!(fx.server.pane_ids(window_b.as_str()), vec![pane_b]);
}

#[test]
fn split_operations_never_type_into_the_board_window() {
    let Some(fx) = setup_or_skip() else { return };
    let window = fx.window(TASK_ID);
    fx.dispatch(TASK_ID);
    fx.await_companion(TASK_ID);

    let pinned = fx.pin(&window);
    tmux::break_pane_to_window(&pinned, &window, &fx.server.runner()).expect("unpin");

    // The board's pane is the one that would absorb a mistargeted keystroke,
    // and it is still the same `cat > board.log` process throughout.
    fx.assert_board_untouched();
}

// ---------------------------------------------------------------------------
// Step 4 — teardown
// ---------------------------------------------------------------------------

#[test]
fn killing_the_agent_window_removes_all_its_panes() {
    let Some(fx) = setup_or_skip() else { return };
    fx.dispatch(TASK_ID);
    let window = fx.window(TASK_ID);
    fx.await_companion(TASK_ID);
    let panes = fx.server.pane_ids(window.as_str());
    assert_eq!(panes.len(), 2, "expected agent + companion");

    tmux::kill_window_if_present(&window, &fx.server.runner()).expect("kill window");

    assert!(!fx.server.has_window(window.as_str()));
    for pane in panes {
        assert!(
            !fx.server.pane_exists(&pane),
            "pane {pane} outlived its window"
        );
    }
}

/// The ConfirmDone invariant: moving a task Review→Done kills the tmux window
/// but never removes the worktree — unlike Delete, which does full cleanup.
/// The *decision* is unit-covered in src/tui/tests/wrap_up.rs; this asserts
/// the tmux and filesystem effect.
#[test]
fn killing_the_agent_window_leaves_the_worktree_intact() {
    let Some(fx) = setup_or_skip() else { return };
    let result = fx.dispatch(TASK_ID);
    let worktree = PathBuf::from(&result.worktree_path);

    tmux::kill_window_if_present(&fx.window(TASK_ID), &fx.server.runner()).expect("kill window");

    assert!(!fx.server.has_window(fx.window(TASK_ID).as_str()));
    assert!(worktree.is_dir(), "worktree directory must survive");
    assert!(
        worktree.join(".git").exists(),
        "worktree must still be a git worktree, not an orphaned directory"
    );
}

// The #4096 window-only teardown gets no real-server test of its own: what tmux
// does there is `kill_window_if_present`, already proven against this server by
// the two tests above. The only new fact is that `dispatch::teardown_task` does
// not skip step 1 when its worktree argument is `None` — control flow, so it sits
// on the mock side of the split in docs/conventions.md
// (`src/dispatch/tests.rs::teardown_task_kills_window_when_there_is_no_worktree`).

// ---------------------------------------------------------------------------
// Worktree start point — local vs. origin `<base>`
// ---------------------------------------------------------------------------

/// This asks a *git* question, not a tmux one. It lives in this file only
/// because this is the one harness with a real repo, a real `origin` and a real
/// dispatch — a mock cannot answer it, because a mock never runs
/// `git worktree add` for real. Do not "simplify" it onto `MockProcessRunner`.
#[test]
fn fresh_dispatch_prefers_local_base_when_it_is_ahead_of_origin() {
    // `setup_or_skip` wraps `tmux_available_or_skip`, which skips locally when
    // tmux is missing but hard-fails under `CI` — so this cannot quietly stop
    // running. This is the file's established guard pattern.
    let Some(fx) = setup_or_skip() else { return };

    // Land a commit on local main WITHOUT pushing — exactly what the rebase
    // wrap-up path produces, and the drift this task exists to respect.
    std::fs::write(fx.repo.join("landed.txt"), "from a finished task\n").unwrap();
    git(&fx.repo, &["add", "landed.txt"]);
    git(&fx.repo, &["commit", "-qm", "landed but unpushed"]);

    let local_main = git_stdout(&fx.repo, &["rev-parse", "main"]);
    let origin_main = git_stdout(&fx.repo, &["rev-parse", "origin/main"]);
    assert_ne!(local_main, origin_main, "fixture must actually be ahead");

    let result = fx.dispatch(4242);

    let branch = git_stdout(
        &fx.repo,
        &[
            "rev-parse",
            "0194ed5b-f38a-71a7-93fe-7d246f201092-some-task",
        ],
    );
    assert_eq!(
        branch, local_main,
        "worktree must start from local main, which holds the landed work"
    );
    assert_ne!(
        branch, origin_main,
        "must not start from the stale origin ref"
    );
    assert!(std::path::Path::new(&result.worktree_path).exists());
}

/// #3804's premise, preserved: with local and origin level, the branch is the
/// start point, which is what makes a fresh dispatch's rebase a no-op.
#[test]
fn fresh_dispatch_with_level_base_starts_from_origin() {
    let Some(fx) = setup_or_skip() else { return };
    let result = fx.dispatch(4243);

    let branch = git_stdout(
        &fx.repo,
        &[
            "rev-parse",
            "0194ed5b-f38a-71a7-93fe-7d246f201093-some-task",
        ],
    );
    assert_eq!(branch, git_stdout(&fx.repo, &["rev-parse", "origin/main"]));
    assert!(std::path::Path::new(&result.worktree_path).exists());
}

/// The no-`origin`-remote row of the start-point behaviour table: with no
/// `origin` configured at all, `classify_fetch_failure`'s `has_origin_remote`
/// check must short-circuit straight to the local-branch fallback, without
/// burning the fetch retry budget, and the dispatch must still succeed.
///
/// The agent's prompt carries a `Note:` line explaining the local-only base
/// (`fetch_origin`'s `NoOriginRef` warning, surfaced by `dispatch_with_prompt`),
/// but reading `.claude-prompt` back out is racy: the launched shell consumes
/// and deletes it, and there is no deterministic signal to wait on without a
/// wall-clock sleep (banned by `check-no-test-sleep.sh`). So this test asserts
/// only the git-level facts; the prompt text itself is unit-tested elsewhere
/// (`src/dispatch/prompts.rs`'s `Note: origin has no branch` assertions).
#[test]
fn fresh_dispatch_falls_back_to_local_base_with_no_origin_remote() {
    let Some(fx) = setup_no_origin_or_skip() else {
        return;
    };

    let local_main = git_stdout(&fx.repo, &["rev-parse", "main"]);

    let result = fx.dispatch(4244);

    let branch = git_stdout(
        &fx.repo,
        &[
            "rev-parse",
            "0194ed5b-f38a-71a7-93fe-7d246f201094-some-task",
        ],
    );
    assert_eq!(
        branch, local_main,
        "with no origin remote at all, the worktree must fall back to local main"
    );
    assert!(std::path::Path::new(&result.worktree_path).exists());
}

#[test]
fn a_committed_delete_only_respawns_the_original_agents_pane() {
    use dispatch_tui::models::WindowOwner;
    let Some(fx) = setup_or_skip() else { return };
    let window = fx.bare_agent_window(TASK_ID);
    let runner = fx.server.runner();
    let pinned = fx.pin(&window);
    let pid = || tmux::pane_pid(&pinned, &runner).unwrap();
    let original = pid();
    for owner in [None, Some(TASK_ID + 1), Some(TASK_ID)] {
        if let Some(id) = owner {
            tmux::set_pane_option(
                &pinned,
                tmux::AGENT_OWNER_OPTION,
                &WindowOwner::Task(TaskId(id)).tag(),
                &runner,
            )
            .unwrap();
        }
        let landed =
            dispatch::respawn_deleted_task_pane(&pinned, TaskId(TASK_ID), &runner).unwrap();
        assert_eq!(landed, owner == Some(TASK_ID));
        assert_eq!(pid() != original, landed);
    }
    for option in [tmux::AGENT_OWNER_OPTION, tmux::HOME_WINDOW_OPTION] {
        assert_eq!(fx.server.pane_option(pinned.as_str(), option), "");
    }
}
