//! Hiding an epic stops its work on this machine (`board-layout.allium`,
//! "Hiding stops the hidden work on this machine"; AskToDetachNewlyHiddenAgents,
//! DetachNewlyHiddenAgents).

use super::*;
use crate::models::{EpicOrchestration, OrchestrationBoard, Orchestrator, StartRule, TmuxWindow};
use crate::tui::commands::TaskCommand;
use crate::tui::messages::{BoardFilterMessage, EpicMessage};

const HERE: &str = "here";

fn live_task(id: i64, epic: i64, status: TaskStatus, host: Option<&str>) -> Task {
    Task {
        tmux_window: Some(TmuxWindow::parse(&format!("task-{id}")).unwrap()),
        host: host.map(str::to_string),
        ..epic_task(id, epic, status)
    }
}

fn orchestrated(epics: &[(i64, bool)]) -> OrchestrationBoard {
    OrchestrationBoard {
        orchestrations: epics
            .iter()
            .map(|&(e, _)| EpicOrchestration {
                epic_id: EpicId(e),
                start_rule: StartRule::MarkedOnly,
                max_parallel: None,
                switched_on_at: chrono::Utc::now(),
            })
            .collect(),
        orchestrators: epics
            .iter()
            .map(|&(e, live)| Orchestrator {
                id: e * 100,
                epic_id: EpicId(e),
                host: HERE.to_string(),
                name: format!("orch{e}"),
                tmux_window: live.then(|| TmuxWindow::for_orchestrator(EpicId(e))),
                started_at: None,
                restarted_once: false,
                session_died: false,
                last_turn_at: None,
            })
            .collect(),
        ..Default::default()
    }
}

/// Root epic 1 → sub-epic 2, root epic 3. Live agents: 10 (running, under
/// 1), 20 (review, under 2), 21 (running, under 2, another machine's), 30
/// (running, under 3); 11 under 1 is a backlog task with no window.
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
    app.set_local_host_id(HERE.to_string());
    app
}

fn filter(app: &mut App, message: BoardFilterMessage) -> Vec<Command> {
    app.update(Message::BoardFilter(message))
}

fn hide_and_close(app: &mut App, epics: &[i64]) -> Vec<Command> {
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

#[test]
fn through_the_keys_the_status_bar_asks_and_y_detaches() {
    let mut app = app();

    hide_epic_one_with_keys(&mut app);

    let buf = render_to_buffer(&mut app, 160, 40);
    let bottom = (0..160)
        .map(|x| buf[(x, 39)].symbol().to_string())
        .collect::<String>();
    assert!(
        bottom.trim_start().starts_with("Hiding detaches 2 agents."),
        "{bottom}"
    );
    let cmds = press(&mut app, crossterm::event::KeyCode::Char('y'));
    assert_eq!(killed_windows(&cmds), vec!["task-10", "task-20"]);
}

#[test]
fn through_the_keys_esc_answers_no() {
    let mut app = app();
    hide_epic_one_with_keys(&mut app);

    let cmds = press(&mut app, crossterm::event::KeyCode::Esc);

    assert!(killed_windows(&cmds).is_empty(), "{cmds:?}");
    assert_eq!(app.input.mode, InputMode::Normal);
    assert!(app.filter.hidden_epics.contains(&EpicId(1)));
}

#[test]
fn closing_with_a_new_hide_asks_to_detach_this_machines_agents_under_it() {
    let mut app = app();

    hide_and_close(&mut app, &[1]);

    let InputMode::ConfirmDetachTmux { ids, .. } = &app.input.mode else {
        panic!("expected the hide prompt, got {:?}", app.input.mode);
    };
    let mut ids = ids.clone();
    ids.sort();
    assert_eq!(
        ids,
        vec![TaskId(10), TaskId(20)],
        "every status, the sub-epic's too, never another machine's"
    );
    assert!(
        status(&app).starts_with("Hiding detaches 2 agents"),
        "{}",
        status(&app)
    );
}

#[test]
fn the_hide_is_saved_before_the_prompt_answers() {
    let mut app = app();

    let cmds = hide_and_close(&mut app, &[1]);

    assert!(
        cmds.iter()
            .any(|c| format!("{c:?}").contains(crate::tui::HIDDEN_EPICS_KEY)),
        "{cmds:?}"
    );
    assert!(app.filter.hidden_epics.contains(&EpicId(1)));
}

#[test]
fn yes_detaches_the_newly_hidden_agents() {
    let mut app = app();
    hide_and_close(&mut app, &[1]);

    let cmds = app.handle_key_confirm_detach_tmux("y", true);

    assert_eq!(killed_windows(&cmds), vec!["task-10", "task-20"]);
    assert_eq!(app.input.mode, InputMode::Normal);
    assert!(app
        .board
        .find_task(TaskId(30))
        .unwrap()
        .tmux_window
        .is_some());
}

#[test]
fn no_keeps_the_hide_and_the_agents() {
    let mut app = app();
    hide_and_close(&mut app, &[1]);

    let cmds = app.handle_key_confirm_detach_tmux("n", false);

    assert!(killed_windows(&cmds).is_empty(), "{cmds:?}");
    assert!(app.filter.hidden_epics.contains(&EpicId(1)));
    assert!(app
        .board
        .find_task(TaskId(10))
        .unwrap()
        .tmux_window
        .is_some());
}

#[test]
fn an_epic_already_hidden_when_the_overlay_opened_detaches_nothing() {
    let mut app = app();
    app.filter.hidden_epics.insert(EpicId(1));

    hide_and_close(&mut app, &[3]);

    let InputMode::ConfirmDetachTmux { ids, .. } = &app.input.mode else {
        panic!("expected the hide prompt, got {:?}", app.input.mode);
    };
    assert_eq!(ids, &vec![TaskId(30)]);
}

#[test]
fn closing_with_nothing_newly_hidden_asks_nothing() {
    let mut app = app();
    app.filter.hidden_epics.insert(EpicId(1));

    hide_and_close(&mut app, &[]);

    assert_eq!(app.input.mode, InputMode::Normal);
}

#[test]
fn the_prompt_counts_the_live_orchestrators_the_hide_pauses() {
    let mut app = app();
    app.update(Message::Epic(EpicMessage::OrchestrationRefreshed(
        Box::new(orchestrated(&[(1, true), (3, true)])),
    )));

    hide_and_close(&mut app, &[1]);

    assert_eq!(
        status(&app),
        format!(
            "Hiding detaches 2 agents and pauses 1 orchestrator. {}",
            app.yes_no(crate::keybindings::KeyNamespace::BoardConfirmDetachTmux)
        )
    );
}

#[test]
fn a_hide_with_no_agent_but_a_live_orchestrator_says_it_paused_it() {
    let mut app = App::new(vec![epic_task(11, 1, TaskStatus::Backlog)]);
    app.board.epics = vec![make_epic(1)];
    app.set_local_host_id(HERE.to_string());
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
fn yes_on_the_hide_prompt_keeps_an_unrelated_selection() {
    let mut app = app();
    app.select.tasks.insert(TaskId(11));
    app.select.tasks.insert(TaskId(30));
    hide_epic_one_with_keys(&mut app);

    let cmds = press(&mut app, crossterm::event::KeyCode::Char('y'));

    assert_eq!(killed_windows(&cmds), vec!["task-10", "task-20"]);
    let mut selected: Vec<_> = app.select.tasks.iter().copied().collect();
    selected.sort();
    assert_eq!(selected, vec![TaskId(11), TaskId(30)]);
}

#[test]
fn the_confirm_message_on_the_hide_prompt_keeps_an_unrelated_selection() {
    let mut app = app();
    app.select.tasks.insert(TaskId(30));
    hide_and_close(&mut app, &[1]);

    let cmds = app.update(Message::Input(
        crate::tui::messages::InputMessage::ConfirmDetachTmux,
    ));

    assert_eq!(killed_windows(&cmds), vec!["task-10", "task-20"]);
    assert!(app.select.tasks.contains(&TaskId(30)));
}

fn screen_has(app: &mut App, text: &str) -> bool {
    buffer_contains(&render_to_buffer(app, 160, 40), text)
}

/// The settings a close saves, as (key, value).
fn saved(cmds: &[Command]) -> Vec<(String, String)> {
    cmds.iter()
        .filter_map(|c| match c {
            Command::Settings(crate::tui::commands::SettingsCommand::PersistStringSetting {
                key,
                value,
            }) => Some((key.clone(), value.clone())),
            _ => None,
        })
        .collect()
}

fn saved_hide_list(cmds: &[Command]) -> Option<String> {
    saved(cmds)
        .into_iter()
        .find(|(k, _)| k == crate::tui::HIDDEN_EPICS_KEY)
        .map(|(_, v)| v)
}

fn unreadable_app() -> App {
    let mut app = app();
    app.hide_list_was_unreadable(&crate::models::UnreadableHideList("bad".into()));
    app
}

/// board-layout.allium: "Hiding stops the hidden work on this machine". A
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
    press(&mut app, KeyCode::Char('q'));
    press(&mut app, KeyCode::Char('f'));
    assert!(
        screen_has(&mut app, "Saved hide-list was unreadable"),
        "an untouched close keeps the line"
    );
    press(&mut app, KeyCode::Tab);
    press(&mut app, KeyCode::Char(' '));

    let cmds = press(&mut app, KeyCode::Char('q'));

    assert_eq!(saved_hide_list(&cmds).as_deref(), Some("[1]"), "{cmds:?}");
    press(&mut app, KeyCode::Esc);
    press(&mut app, KeyCode::Char('f'));
    assert!(!screen_has(&mut app, "Saved hide-list was unreadable"));
}

/// Decision D17: an untouched close never overwrites an unreadable list, and
/// the hold stays; the other filters still save.
#[test]
fn an_untouched_close_keeps_an_unreadable_hide_list_and_the_hold() {
    let mut app = unreadable_app();

    let cmds = hide_and_close(&mut app, &[]);

    assert_eq!(saved_hide_list(&cmds), None, "{cmds:?}");
    assert!(app.filter.hide_list_unreadable);
    let keys: Vec<String> = saved(&cmds).into_iter().map(|(k, _)| k).collect();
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

/// "Toggled", not "changed": hiding and showing an epic again in one visit
/// still saves, so the operator can write an empty list over a bad one.
#[test]
fn a_hide_toggled_on_and_off_saves_the_empty_list_over_an_unreadable_one() {
    let mut app = unreadable_app();

    let cmds = hide_and_close(&mut app, &[1, 1]);

    assert_eq!(saved_hide_list(&cmds).as_deref(), Some("[]"), "{cmds:?}");
    assert!(!app.filter.hide_list_unreadable);
}

/// A list read as "nothing hidden" without being read for sure (rows not yet
/// complete) is never written back by an untouched close.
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
    app.handle_key_confirm_detach_tmux("n", false);

    let untouched = hide_and_close(&mut app, &[]);
    let toggled = hide_and_close(&mut app, &[3]);

    assert_eq!(saved_hide_list(&untouched), None);
    assert_eq!(saved_hide_list(&toggled).as_deref(), Some("[1,3]"));
}
