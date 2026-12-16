//! Board filter changes (`board-layout.allium`, DetachNewlyHiddenAgents).

use super::*;
use crate::models::{DispatchSessionId, WorkPackageId, WorkPackageItem};
use crate::models::{EpicOrchestration, OrchestrationBoard, Orchestrator, StartRule, TmuxWindow};
use crate::tui::commands::TaskCommand;
use crate::tui::messages::{BoardFilterMessage, EpicMessage};

const HERE: &str = "here";

fn live_task(id: u128, epic: u128, status: TaskStatus, host: Option<&str>) -> Task {
    Task {
        repo_path: format!("/repo-{epic}"),
        tmux_window: Some(TmuxWindow::parse(&format!("task-{id}")).unwrap()),
        host: host.map(str::to_string),
        ..epic_task(id, epic, status)
    }
}

fn orchestrated(epics: &[(u128, bool)]) -> OrchestrationBoard {
    OrchestrationBoard {
        orchestrations: epics
            .iter()
            .map(|&(e, _)| EpicOrchestration {
                epic_id: EpicId(e),
                host: "here".into(),
                start_rule: StartRule::MarkedOnly,
                max_parallel: None,
                switched_on_at: chrono::Utc::now(),
                closing_requested_at: String::new(),
            })
            .collect(),
        orchestrators: epics
            .iter()
            .map(|&(e, live)| Orchestrator {
                dispatch_session_id: None,
                migrated_directory: String::new(),
                id: i64::try_from(e * 100).unwrap(),
                epic_id: EpicId(e),
                host: HERE.to_string(),
                name: format!("orch{e}"),
                tmux_window: live.then(|| TmuxWindow::legacy_for_orchestrator(EpicId(e))),
                started_at: None,
                restarted_once: false,
                session_died: false,
                last_turn_at: None,
                restart_asked_at: None,
            })
            .collect(),
        ..Default::default()
    }
}

/// Root epic 1 → sub-epic 2, root epic 3. Live agents: 10 (running, under
/// 1), 20 (review, under 2), 21 (running, under 2, its host naming another
/// machine), 30 (running, under 3); 11 under 1 is a backlog task with no
/// window.
fn app() -> App {
    let mut app = App::new(vec![
        live_task(10, 1, TaskStatus::Running, None),
        epic_task(11, 1, TaskStatus::Backlog),
        live_task(20, 2, TaskStatus::Review, Some(HERE)),
        live_task(21, 2, TaskStatus::Running, Some("elsewhere")),
        live_task(30, 3, TaskStatus::Running, None),
    ]);
    app.board.epics = vec![
        make_epic(1),
        Epic {
            parent_epic_id: Some(EpicId(1)),
            ..make_epic(2)
        },
        make_epic(3),
    ];
    app
}

fn filter(app: &mut App, message: BoardFilterMessage) -> Vec<Command> {
    app.update(Message::BoardFilter(message))
}

fn hide_and_close(app: &mut App, epics: &[u128]) -> Vec<Command> {
    filter(app, BoardFilterMessage::Start);
    for &e in epics {
        filter(app, BoardFilterMessage::ToggleEpic(EpicId(e)));
    }
    filter(app, BoardFilterMessage::Close)
}

fn status(app: &App) -> String {
    app.status.message.clone().unwrap_or_default()
}

fn killed_windows(cmds: &[Command]) -> Vec<String> {
    let mut out: Vec<String> = cmds
        .iter()
        .filter_map(|c| match c {
            Command::Task(TaskCommand::KillTmuxWindow { window }) => {
                Some(window.as_str().to_string())
            }
            _ => None,
        })
        .collect();
    out.sort();
    out
}

fn press(app: &mut App, code: crossterm::event::KeyCode) -> Vec<Command> {
    app.handle_key(make_key(code))
}

/// `f`, Tab to the Epics tab, Space on its first row (epic 1), `q`.
fn hide_epic_one_with_keys(app: &mut App) -> Vec<Command> {
    use crossterm::event::KeyCode;
    press(app, KeyCode::Char('f'));
    press(app, KeyCode::Tab);
    press(app, KeyCode::Char(' '));
    press(app, KeyCode::Char('q'))
}

// obligation: surface-provides.BoardFilterOverlay
// obligation: rule-success.DetachNewlyHiddenAgents
#[test]
fn closing_detaches_the_whole_subtree_and_shows_the_count_without_a_prompt() {
    let mut app = app();
    let session = DispatchSessionId(10);
    app.find_task_mut(TaskId(10)).unwrap().dispatch_session_id = Some(session);
    let worktree = app.board.find_task(TaskId(10)).unwrap().worktree.clone();

    let cmds = hide_epic_one_with_keys(&mut app);

    assert_eq!(killed_windows(&cmds), ["task-10", "task-20", "task-21"]);
    assert_eq!(app.input.mode, InputMode::Normal);
    assert!(screen_has(&mut app, "Detached 3 agents"));
    let task = app.board.find_task(TaskId(10)).unwrap();
    assert!(task.is_detached());
    assert_eq!(task.worktree, worktree);
    assert_eq!(task.dispatch_session_id, Some(session));
    assert!(app
        .board
        .find_task(TaskId(30))
        .unwrap()
        .tmux_window
        .is_some());
}

// obligation: entity-fields.BoardView
// obligation: rule-success.RememberHidesAtOpen
// obligation: rule-success.DetachNewlyHiddenAgents
#[test]
fn repo_inclusion_and_exclusion_detach_only_newly_hidden_windows_on_close() {
    let mut app = app();
    app.board.orchestration = orchestrated(&[(1, true), (2, true), (3, true)]);
    app.find_task_mut(TaskId(30)).unwrap().epic_id = None;
    filter(&mut app, BoardFilterMessage::Start);
    let toggle = filter(&mut app, BoardFilterMessage::Toggle("/repo-3".into()));
    assert!(killed_windows(&toggle).is_empty());
    let cmds = filter(&mut app, BoardFilterMessage::Close);
    assert_eq!(killed_windows(&cmds), ["task-10", "task-20", "task-21"]);
    assert_eq!(status(&app), "Detached 3 agents");

    // Switch the very same selection from include to exclude.
    filter(&mut app, BoardFilterMessage::Start);
    filter(&mut app, BoardFilterMessage::ToggleMode);
    let cmds = filter(&mut app, BoardFilterMessage::Back);
    assert_eq!(killed_windows(&cmds), ["task-30"]);
    assert_eq!(status(&app), "Detached 1 agent");
    assert_eq!(app.input.mode, InputMode::Normal);
}

// obligation: rule-success.DetachNewlyHiddenAgents
#[test]
fn switching_why_a_task_is_hidden_does_not_detach_it() {
    let mut app = app();
    app.filter.repos.insert("/repo-3".into());
    app.filter.hidden_epics.insert(EpicId(3));
    // Swap the filters. The first subtree stays hidden by epic instead of
    // repo, and task 30 stays hidden by repo instead of epic.
    filter(&mut app, BoardFilterMessage::Start);
    filter(&mut app, BoardFilterMessage::ToggleMode);
    filter(&mut app, BoardFilterMessage::ToggleEpic(EpicId(3)));
    filter(&mut app, BoardFilterMessage::ToggleEpic(EpicId(1)));
    let cmds = filter(&mut app, BoardFilterMessage::Close);

    assert!(killed_windows(&cmds).is_empty());
    assert_eq!(app.input.mode, InputMode::Normal);
    assert!(status(&app).is_empty());
}

// obligation: rule-success.DetachNewlyHiddenAgents
#[test]
fn overlapping_hides_detach_once_even_behind_a_search() {
    let mut app = app();
    app.search.query = "matches nothing".into();
    filter(&mut app, BoardFilterMessage::Start);
    filter(&mut app, BoardFilterMessage::Toggle("/repo-3".into()));
    filter(&mut app, BoardFilterMessage::ToggleEpic(EpicId(1)));
    let cmds = filter(&mut app, BoardFilterMessage::Close);

    assert_eq!(killed_windows(&cmds), ["task-10", "task-20", "task-21"]);
    assert_eq!(status(&app), "Detached 3 agents");
}

// obligation: rule-success.ToggleHiddenWorkPackage
// obligation: rule-success.DetachNewlyHiddenAgents
#[test]
fn hiding_a_package_keeps_linked_agents_and_orchestrators_running() {
    let mut app = app();
    app.board.orchestration = orchestrated(&[(1, true)]);
    app.board.work_packages = vec![make_package(7, "P7")];
    app.board.work_package_links = vec![
        link(7, WorkPackageItem::Epic(EpicId(1))),
        link(7, WorkPackageItem::Task(TaskId(30))),
    ];
    filter(&mut app, BoardFilterMessage::Start);
    filter(
        &mut app,
        BoardFilterMessage::TogglePackage(WorkPackageId(7)),
    );
    let cmds = filter(&mut app, BoardFilterMessage::Close);

    assert!(app.filter.package_is_hidden(WorkPackageId(7)));
    assert!(killed_windows(&cmds).is_empty());
    assert!(status(&app).is_empty());
    assert_eq!(app.input.mode, InputMode::Normal);
}

// obligation: rule-success.RememberHidesAtOpen
// obligation: rule-success.DetachNewlyHiddenAgents
#[test]
fn windows_started_resumed_or_moved_under_an_existing_hide_keep_running() {
    let mut app = app();
    hide_and_close(&mut app, &[1]);
    filter(&mut app, BoardFilterMessage::Start);
    app.find_task_mut(TaskId(10)).unwrap().tmux_window =
        Some(TmuxWindow::parse("resumed").unwrap());
    *app.find_task_mut(TaskId(11)).unwrap() = live_task(11, 1, TaskStatus::Running, None);
    app.find_task_mut(TaskId(30)).unwrap().epic_id = Some(EpicId(2));
    filter(&mut app, BoardFilterMessage::ToggleEpic(EpicId(3)));
    let cmds = filter(&mut app, BoardFilterMessage::Close);

    assert!(killed_windows(&cmds).is_empty());
    for id in [10, 11, 30] {
        assert!(app
            .board
            .find_task(TaskId(id))
            .unwrap()
            .tmux_window
            .is_some());
    }
}

// obligation: rule-success.DetachNewlyHiddenAgents
#[test]
fn a_temporary_hide_and_a_passing_view_detach_nothing() {
    let mut app = app();
    app.filter.lens = crate::tui::types::Lens::Orchestrators;
    app.search.query = "matches nothing".into();
    let cmds = hide_and_close(&mut app, &[1, 1]);
    assert!(killed_windows(&cmds).is_empty());
    assert!(app
        .board
        .find_task(TaskId(10))
        .unwrap()
        .tmux_window
        .is_some());
    assert!(status(&app).is_empty());
}

// obligation: rule-success.DetachNewlyHiddenAgents
#[test]
fn status_counts_only_the_live_orchestrators_the_epic_hide_pauses() {
    let mut app = app();
    app.update(Message::Epic(EpicMessage::OrchestrationRefreshed(
        Box::new(orchestrated(&[(1, true), (2, false), (3, true)])),
    )));

    hide_and_close(&mut app, &[1]);

    assert_eq!(status(&app), "Detached 3 agents and paused 1 orchestrator");
}

#[test]
fn a_hide_with_no_agent_but_a_live_orchestrator_says_it_paused_it() {
    let mut app = App::new(vec![epic_task(11, 1, TaskStatus::Backlog)]);
    app.board.epics = vec![make_epic(1)];
    app.update(Message::Epic(EpicMessage::OrchestrationRefreshed(
        Box::new(orchestrated(&[(1, true)])),
    )));

    hide_and_close(&mut app, &[1]);

    assert_eq!(app.input.mode, InputMode::Normal);
    assert_eq!(status(&app), "Paused 1 orchestrator");
}

/// DetachNewlyHiddenAgents is split-pane.allium's single-task DetachTmux per
/// agent, which leaves the selection alone.
#[test]
fn filter_detach_keeps_an_unrelated_selection() {
    let mut app = app();
    app.select.tasks.insert(TaskId(11));
    app.select.tasks.insert(TaskId(30));
    let cmds = hide_epic_one_with_keys(&mut app);

    assert_eq!(killed_windows(&cmds), vec!["task-10", "task-20", "task-21"]);
    let mut selected: Vec<_> = app.select.tasks.iter().copied().collect();
    selected.sort();
    assert_eq!(selected, vec![TaskId(11), TaskId(30)]);
}

fn screen_has(app: &mut App, text: &str) -> bool {
    buffer_contains(&render_to_buffer(app, 160, 40), text)
}

fn saved_hide_list(cmds: &[Command]) -> Option<String> {
    persisted_setting(cmds, crate::tui::HIDDEN_EPICS_KEY)
}

fn unreadable_app() -> App {
    let mut app = app();
    app.hide_list_was_unreadable(&crate::models::UnreadableHideList("bad".into()));
    app
}

/// board-layout.allium: "Hiding stops the hidden work". A
/// saved hide-list the board cannot read starts it with no epic hidden, says
/// so on the board and in the overlay, until a close after a hide saves a new
/// list (SaveBoardFilterOnClose).
#[test]
fn an_unreadable_saved_hide_list_is_said_until_a_hide_saves_a_new_one() {
    use crossterm::event::KeyCode;
    let mut app = unreadable_app();

    assert!(screen_has(
        &mut app,
        "this machine's saved epic hide-list cannot be read (bad)"
    ));
    press(&mut app, KeyCode::Esc);
    press(&mut app, KeyCode::Char('f'));
    assert!(screen_has(
        &mut app,
        "Saved hide-list was unreadable; it starts empty."
    ));
    press(&mut app, KeyCode::Tab);
    press(&mut app, KeyCode::Char(' '));

    let cmds = press(&mut app, KeyCode::Char('q'));

    assert_eq!(
        saved_hide_list(&cmds).as_deref(),
        Some(r#"["00000000-0000-0000-0000-000000000001"]"#),
        "{cmds:?}"
    );
    press(&mut app, KeyCode::Esc);
    press(&mut app, KeyCode::Char('f'));
    assert!(!screen_has(&mut app, "Saved hide-list was unreadable"));
}

#[test]
fn an_untouched_close_keeps_an_unreadable_hide_list_and_the_hold() {
    let mut app = unreadable_app();

    let cmds = hide_and_close(&mut app, &[]);

    assert_eq!(saved_hide_list(&cmds), None, "{cmds:?}");
    assert!(app.filter.hide_list_unreadable);
    let keys: Vec<String> = persisted_settings(&cmds)
        .into_iter()
        .map(|(k, _)| k)
        .collect();
    assert_eq!(
        keys,
        vec![
            crate::tui::HIDDEN_PACKAGES_KEY.to_string(),
            crate::models::REPO_FILTER_KEY.to_string(),
            crate::models::REPO_FILTER_MODE_KEY.to_string(),
        ]
    );
}

#[test]
fn a_repo_or_package_change_does_not_save_an_unreadable_hide_list() {
    let mut app = unreadable_app();
    filter(&mut app, BoardFilterMessage::Start);
    filter(&mut app, BoardFilterMessage::Toggle("/repo".into()));
    filter(&mut app, BoardFilterMessage::ToggleMode);
    filter(
        &mut app,
        BoardFilterMessage::TogglePackage(crate::models::WorkPackageId(7)),
    );

    let cmds = filter(&mut app, BoardFilterMessage::Close);

    assert_eq!(saved_hide_list(&cmds), None, "{cmds:?}");
    assert!(app.filter.hide_list_unreadable);
}

#[test]
fn a_hide_toggled_on_and_off_saves_the_empty_list_over_an_unreadable_one() {
    let mut app = unreadable_app();

    let cmds = hide_and_close(&mut app, &[1, 1]);

    assert_eq!(saved_hide_list(&cmds).as_deref(), Some("[]"), "{cmds:?}");
    assert!(!app.filter.hide_list_unreadable);
}

#[test]
fn an_untouched_close_saves_no_hide_list() {
    let mut app = app();
    app.set_board_hides(Default::default(), Default::default());

    let cmds = hide_and_close(&mut app, &[]);

    assert_eq!(saved_hide_list(&cmds), None, "{cmds:?}");
}

#[test]
fn a_toggle_in_a_later_visit_saves_the_whole_list() {
    let mut app = app();
    hide_and_close(&mut app, &[1]);

    let untouched = hide_and_close(&mut app, &[]);
    let toggled = hide_and_close(&mut app, &[3]);

    assert_eq!(saved_hide_list(&untouched), None);
    assert_eq!(
        saved_hide_list(&toggled).as_deref(),
        Some(r#"["00000000-0000-0000-0000-000000000001","00000000-0000-0000-0000-000000000003"]"#)
    );
}
