#![expect(
    clippy::disallowed_methods,
    clippy::unwrap_used,
    reason = "test code: a hung child or a failed step fails the run, not a board"
)]
//! Real-tmux tests of the board orchestrator's session
//! (`board-orchestrator.allium: StartBoardOrchestratorSession`): its window,
//! its own directory, its caller identity and its hook name. The stub
//! `claude` reports its cwd and argv; see tests/tmux_harness/mod.rs.

mod tmux_harness;

use std::path::PathBuf;

use dispatch_tui::dispatch;
use dispatch_tui::models::TmuxWindow;

use tmux_harness::{await_stub_line, canonical, tmux_available_or_skip, TmuxServer};

const NAME: &str = "ines";
const PROMPT: &str = "You are ines, the board orchestrator of this machine.";

struct Fixture {
    server: TmuxServer,
    #[expect(
        dead_code,
        reason = "read by nothing: a drop guard, so the temp dir lives as long as the fixture"
    )]
    tmp: tempfile::TempDir,
    claude_json: PathBuf,
    dir: PathBuf,
    window: TmuxWindow,
}

fn setup_or_skip(with_entry: bool) -> Option<Fixture> {
    if !tmux_available_or_skip() {
        return None;
    }
    let server = TmuxServer::start();
    server.tmux_ok(&["new-session", "-d", "-s", "t", "-n", "board"]);
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let claude_json = home.join(".claude.json");
    let config = if with_entry {
        r#"{"mcpServers":{"dispatch":{"type":"http","url":"http://127.0.0.1:9/mcp","headersHelper":"dispatch caller-headers"}}}"#
    } else {
        r#"{"mcpServers":{}}"#
    };
    std::fs::write(&claude_json, config).unwrap();
    let dir = dispatch::board_orchestrator_dir(&tmp.path().join("data"));
    Some(Fixture {
        server,
        tmp,
        claude_json,
        dir,
        window: TmuxWindow::parse(NAME).unwrap(),
    })
}

fn launch(f: &Fixture) -> anyhow::Result<()> {
    dispatch::launch_board_orchestrator(
        &dispatch::BoardOrchestratorLaunch {
            session: dispatch_tui::models::DispatchSessionId(
                0x0194ed5b_f38a_71a7_93fe_7d246f201bae,
            ),
            name: NAME,
            window: &f.window,
            dir: &f.dir,
            prompt: PROMPT,
            claude_json: &f.claude_json,
            resume: false,
        },
        &f.server.runner(),
    )
}

#[test]
fn the_board_orchestrator_runs_alone_in_its_window_as_itself() {
    let Some(f) = setup_or_skip(true) else { return };

    launch(&f).expect("launch");

    let line = await_stub_line(&f.server, |l| l.name == "claude").expect("claude started");
    assert_eq!(canonical(&line.cwd), canonical(&f.dir.to_string_lossy()));
    assert!(
        line.args.contains(&format!("--name {NAME}")),
        "{}",
        line.args
    );
    let written: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(f.dir.join("dispatch-mcp.json")).unwrap())
            .unwrap();
    let entry = &written["mcpServers"]["dispatch"];
    assert_eq!(
        entry["headers"]["X-Caller-Session-Id"],
        "0194ed5b-f38a-71a7-93fe-7d246f201bae"
    );
    assert!(entry.get("headersHelper").is_none());
    let panes = f.server.pane_ids(NAME);
    let session: Vec<&String> = panes
        .iter()
        .filter(|p| f.server.pane_option(p, "@dispatch_pane_role").is_empty())
        .collect();
    assert_eq!(session.len(), 1, "{panes:?}");
    assert_eq!(
        f.server.pane_option(session[0], "@dispatch_owner"),
        "board-orchestrator"
    );
    let start = f.server.pane_start_command(session[0]);
    assert!(
        start.contains(&format!("DISPATCH_ORCHESTRATOR={NAME}")),
        "{start}"
    );
    assert_eq!(f.server.status_entry(NAME), "");
}

/// epic-pane.allium: SplitBoardPaneOnLaunch. The window gets its side pane,
/// running the board's pane and marked with the companion role.
#[test]
fn the_window_opens_with_the_board_pane_beside_the_session() {
    let Some(f) = setup_or_skip(true) else { return };

    launch(&f).expect("launch");

    let line = await_stub_line(&f.server, |l| l.name == "dispatch").expect("the pane started");
    assert!(line.args.contains("board-pane"), "{}", line.args);
    let panes = f.server.pane_ids(NAME);
    assert_eq!(panes.len(), 2, "{panes:?}");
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

#[test]
fn a_launch_without_its_caller_identity_opens_no_window() {
    let Some(f) = setup_or_skip(false) else {
        return;
    };

    let err = launch(&f).expect_err("no dispatch entry to identify it with");

    assert!(format!("{err:#}").contains("caller identity"), "{err:#}");
    assert!(!f.server.has_window(NAME));
}
