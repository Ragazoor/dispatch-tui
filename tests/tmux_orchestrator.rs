#![expect(
    clippy::disallowed_methods,
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a hung child or a failed step fails the run, not a board"
)]
//! Real-tmux tests of an epic orchestrator's session (`orchestrators.allium:
//! StartOrchestratorSession`, `EndOrchestratorSession`): the window it runs
//! in, its own directory, its caller identity and its resume. The stub
//! `claude` reports its cwd and argv; see tests/tmux_harness/mod.rs.

mod tmux_harness;

use std::path::{Path, PathBuf};

use dispatch_tui::dispatch;
use dispatch_tui::models::{EpicId, TmuxWindow};

use tmux_harness::{await_stub_line, canonical, stub_lines, tmux_available_or_skip, TmuxServer};

const NAME: &str = "zlata";
/// One line: the stub records its argv on one line.
const PROMPT: &str = "You are zlata, the orchestrator of epic 7.";

struct Fixture {
    server: TmuxServer,
    #[expect(
        dead_code,
        reason = "read by nothing: a drop guard, so the temp dir lives as long as the fixture"
    )]
    tmp: tempfile::TempDir,
    home: PathBuf,
    claude_json: PathBuf,
    dir: PathBuf,
    window: TmuxWindow,
}

fn setup_or_skip() -> Option<Fixture> {
    if !tmux_available_or_skip() {
        return None;
    }
    let server = TmuxServer::start();
    server.tmux_ok(&["new-session", "-d", "-s", "t", "-n", "board"]);
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let claude_json = home.join(".claude.json");
    std::fs::write(
        &claude_json,
        r#"{"mcpServers":{"dispatch":{"type":"http","url":"http://127.0.0.1:9/mcp","headersHelper":"dispatch caller-headers"}}}"#,
    )
    .unwrap();
    let dir = dispatch::orchestrator_dir(
        &tmp.path().join("data"),
        EpicId(0x0194ed5b_f38a_71a7_93fe_7d246f200007),
    );
    Some(Fixture {
        server,
        tmp,
        home,
        claude_json,
        dir,
        window: TmuxWindow::legacy_for_orchestrator(EpicId(0x0194ed5b_f38a_71a7_93fe_7d246f200007)),
    })
}

fn launch(f: &Fixture) {
    launch_with(f, true);
}

fn launch_with(f: &Fixture, may_resume: bool) {
    dispatch::launch_orchestrator(
        &dispatch::OrchestratorLaunch {
            session: dispatch_tui::models::DispatchSessionId(
                0x0194ed5b_f38a_71a7_93fe_7d246f201bae,
            ),
            name: NAME,
            epic: EpicId(0x0194ed5b_f38a_71a7_93fe_7d246f200007),
            window: &f.window,
            dir: &f.dir,
            prompt: PROMPT,
            claude_json: &f.claude_json,
            resume: may_resume && dispatch::holds_a_conversation(&f.claude_json, &f.dir),
            model: None,
        },
        &f.server.runner(),
    )
    .expect("launch");
}

fn dir_str(p: &Path) -> String {
    canonical(&p.to_string_lossy())
}

#[test]
fn the_session_runs_in_its_own_window_and_directory_under_its_name() {
    let Some(f) = setup_or_skip() else { return };

    launch(&f);

    assert!(f
        .server
        .has_window("epic-0194ed5b-f38a-71a7-93fe-7d246f200007"));
    let line = await_stub_line(&f.server, |l| l.name == "claude").expect("claude started");
    assert_eq!(canonical(&line.cwd), dir_str(&f.dir));
    assert!(
        line.args.contains(&format!("--name {NAME}")),
        "{}",
        line.args
    );
    assert!(line.args.contains("--plugin-dir"), "{}", line.args);
    assert!(
        line.args.ends_with(&format!("-- {PROMPT}")),
        "{}",
        line.args
    );
    assert!(!line.args.contains("--continue"), "{}", line.args);
    assert!(
        !f.dir.join(".claude-prompt").exists(),
        "the prompt file is read and removed"
    );
}

/// dispatch.allium: AgentWindowsStayOffTheStatusBar.
#[test]
fn the_session_window_is_hidden_from_the_status_bar() {
    let Some(f) = setup_or_skip() else { return };

    launch(&f);

    assert_eq!(
        f.server
            .status_entry("epic-0194ed5b-f38a-71a7-93fe-7d246f200007"),
        ""
    );
    assert_ne!(f.server.status_entry("board"), "");
}

#[test]
fn the_session_carries_its_own_caller_identity_and_hook_name() {
    let Some(f) = setup_or_skip() else { return };

    launch(&f);

    let config = f.dir.join("dispatch-mcp.json");
    let line = await_stub_line(&f.server, |l| l.name == "claude").expect("claude started");
    assert!(
        line.args
            .contains(&format!("--mcp-config {}", config.display())),
        "{}",
        line.args
    );
    let written: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&config).unwrap()).unwrap();
    let entry = &written["mcpServers"]["dispatch"];
    assert_eq!(
        entry["headers"]["X-Caller-Session-Id"],
        "0194ed5b-f38a-71a7-93fe-7d246f201bae"
    );
    assert!(entry.get("headersHelper").is_none());
    let start = f
        .server
        .pane_ids("epic-0194ed5b-f38a-71a7-93fe-7d246f200007")
        .iter()
        .map(|pane| f.server.pane_start_command(pane))
        .find(|start| start.contains("DISPATCH_ORCHESTRATOR"))
        .expect("the orchestrator's own pane");
    assert!(
        start.contains(&format!("DISPATCH_ORCHESTRATOR={NAME}")),
        "{start}"
    );
    assert!(start.contains("-u DISPATCH_TASK_ID"), "{start}");
}

/// epic-pane.allium: SplitEpicPaneOnOrchestratorLaunch. The window gets the
/// side pane a task window gets, running the epic's pane and marked with the
/// companion role, on the left of the orchestrator's own pane.
#[test]
fn the_window_opens_with_the_epic_pane_beside_the_session() {
    let Some(f) = setup_or_skip() else { return };

    launch(&f);

    let line = await_stub_line(&f.server, |l| l.name == "dispatch").expect("the pane started");
    assert!(
        line.args
            .contains("epic-pane 0194ed5b-f38a-71a7-93fe-7d246f200007"),
        "{}",
        line.args
    );
    let panes = f
        .server
        .pane_ids("epic-0194ed5b-f38a-71a7-93fe-7d246f200007");
    assert_eq!(panes.len(), 2);
    let marked: Vec<&String> = panes
        .iter()
        .filter(|p| f.server.pane_option(p, "@dispatch_pane_role") == "agent_tree")
        .collect();
    assert_eq!(marked.len(), 1, "{panes:?}");
    assert!(!f
        .server
        .pane_start_command(marked[0])
        .contains("DISPATCH_ORCHESTRATOR"));
}

/// orchestrators.allium: BoardRunsItsOrchestrators. A window whose session
/// pane went, leaving only its side pane, holds no session.
#[test]
fn a_window_left_with_only_its_side_pane_holds_no_session() {
    let Some(f) = setup_or_skip() else { return };
    launch(&f);
    assert!(await_stub_line(&f.server, |l| l.name == "dispatch").is_some());
    let runner = f.server.runner();

    let held = dispatch_tui::tmux::windows_holding_a_session(&runner).unwrap();
    assert!(
        held.contains("epic-0194ed5b-f38a-71a7-93fe-7d246f200007"),
        "{held:?}"
    );
    assert!(held.contains("board"), "{held:?}");

    let session_pane = f
        .server
        .pane_ids("epic-0194ed5b-f38a-71a7-93fe-7d246f200007")
        .into_iter()
        .find(|p| f.server.pane_option(p, "@dispatch_pane_role").is_empty())
        .expect("the session's pane");
    f.server.tmux_ok(&["kill-pane", "-t", &session_pane]);

    assert!(
        f.server
            .has_window("epic-0194ed5b-f38a-71a7-93fe-7d246f200007"),
        "the side pane keeps it open"
    );
    let held = dispatch_tui::tmux::windows_holding_a_session(&runner).unwrap();
    assert!(
        !held.contains("epic-0194ed5b-f38a-71a7-93fe-7d246f200007"),
        "{held:?}"
    );
}

#[test]
fn the_board_trusts_the_directory_it_made() {
    let Some(f) = setup_or_skip() else { return };

    launch(&f);

    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&f.claude_json).unwrap()).unwrap();
    let key = f.dir.to_string_lossy().into_owned();
    assert_eq!(
        json["projects"][key.as_str()]["hasTrustDialogAccepted"],
        true
    );
}

#[test]
fn a_kept_conversation_is_continued() {
    let Some(f) = setup_or_skip() else { return };
    let key: String = f
        .dir
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let projects = f.home.join(".claude").join("projects").join(key);
    std::fs::create_dir_all(&projects).unwrap();
    std::fs::write(projects.join("a.jsonl"), "{}\n").unwrap();

    launch(&f);

    let line = await_stub_line(&f.server, |l| l.name == "claude").expect("claude started");
    assert!(line.args.contains(" --continue"), "{}", line.args);
}

#[test]
fn a_start_after_a_death_does_not_continue() {
    let Some(f) = setup_or_skip() else { return };
    let key: String = f
        .dir
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let projects = f.home.join(".claude").join("projects").join(key);
    std::fs::create_dir_all(&projects).unwrap();
    std::fs::write(projects.join("a.jsonl"), "{}\n").unwrap();

    launch_with(&f, false);

    let line = await_stub_line(&f.server, |l| l.name == "claude").expect("claude started");
    assert!(!line.args.contains("--continue"), "{}", line.args);
}

#[test]
fn a_launch_replaces_a_window_left_with_the_same_name() {
    let Some(f) = setup_or_skip() else { return };
    f.server.tmux_ok(&[
        "new-window",
        "-d",
        "-n",
        "epic-0194ed5b-f38a-71a7-93fe-7d246f200007",
    ]);

    launch(&f);

    assert_eq!(
        f.server
            .count_windows_named("epic-0194ed5b-f38a-71a7-93fe-7d246f200007"),
        1
    );
    assert!(await_stub_line(&f.server, |l| l.name == "claude").is_some());
}

#[test]
fn ending_closes_the_window() {
    let Some(f) = setup_or_skip() else { return };
    launch(&f);
    assert!(await_stub_line(&f.server, |l| l.name == "claude").is_some());

    dispatch::end_orchestrator(&f.window, &f.server.runner()).expect("end");

    assert!(!f
        .server
        .has_window("epic-0194ed5b-f38a-71a7-93fe-7d246f200007"));
    assert!(f.server.has_window("board"));
    assert_eq!(
        stub_lines(&f.server)
            .iter()
            .filter(|l| l.name == "claude")
            .count(),
        1
    );
}
