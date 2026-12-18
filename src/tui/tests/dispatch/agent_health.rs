use super::*;
use crate::models::test_pane_id;

#[test]
fn tick_checks_window_for_review_task_with_live_window() {
    let mut app = App::new(vec![make_task(5, TaskStatus::Review)]);

    let cmds = app.update(Message::System(SystemMessage::Tick));

    assert!(cmds.iter().any(|c| {
        if let Command::Task(TaskCommand::BatchCheckWindows { windows }) = c {
            windows.iter().any(|(id, _)| *id == TaskId(5))
        } else {
            false
        }
    }));
}

#[test]
fn stale_agent_detected_when_last_pre_tool_use_old() {
    let mut task = make_task(4, TaskStatus::Running);
    // Pre-tool-use older than ACTIVE_THRESHOLD → classifier returns Stale.
    task.last_pre_tool_use_at = Some(chrono::Utc::now() - chrono::Duration::minutes(10));
    let mut app = App::new(vec![task]);

    let cmds = app.update(Message::System(SystemMessage::Tick));
    assert!(app.is_stale(TaskId(4)));
    assert!(cmds.iter().any(|c| {
        if let Command::Task(TaskCommand::BatchCheckWindows { windows }) = c {
            windows.iter().any(|(id, _)| *id == TaskId(4))
        } else {
            false
        }
    }));
    assert!(cmds.iter().any(|c| {
        if let Command::Task(TaskCommand::BatchPatchSubStatus { updates }) = c {
            updates.iter().any(|(id, _)| *id == TaskId(4))
        } else {
            false
        }
    }));
}

#[test]
fn a_codex_agent_goes_stale_without_activity() {
    let mut task = make_task(4, TaskStatus::Running);
    task.model = Some(crate::models::TaskModel::Gpt63Astra);
    task.last_pre_tool_use_at = Some(chrono::Utc::now() - chrono::Duration::hours(2));
    let mut app = App::new(vec![task]);

    let cmds = app.update(Message::System(SystemMessage::Tick));

    assert!(app.is_stale(TaskId(4)));
    assert!(cmds
        .iter()
        .any(|c| matches!(c, Command::Task(TaskCommand::BatchPatchSubStatus { .. }))));
}

fn gone(id: u128) -> Message {
    Message::Task(TaskMessage::WindowGone(TaskId(id), seen()))
}

/// What the check looked for: a window and launch the board's copy no longer
/// shows by the time the report lands.
fn seen() -> crate::models::WindowSeen {
    crate::models::test_window_seen("seen", 7)
}

/// `DetectCrashedAgent`: the board asks the store, with the window the check
/// looked for, and changes nothing of its own until the store answers.
#[test]
fn window_gone_on_running_task_asks_the_store_with_the_window_seen() {
    let mut app = App::new(vec![make_task(4, TaskStatus::Running)]);
    app.board.tasks[0].tmux_window = Some(test_tmux_window("refreshed"));
    app.set_notifications_enabled(true);

    let cmds = app.update(gone(4));

    assert!(
        matches!(
            cmds.as_slice(),
            [Command::Task(TaskCommand::MarkAgentCrashed { id, seen: s })]
                if *id == TaskId(4) && *s == seen()
        ),
        "{cmds:?}"
    );
    assert!(!app.is_crashed(TaskId(4)));
    assert_eq!(
        app.board.tasks[0].tmux_window,
        Some(test_tmux_window("refreshed"))
    );
}

/// A resume names who asked for it: `task_resume` hands the caller on, and
/// the resumed task's write names it.
#[test]
fn a_resume_names_who_asked_for_it() {
    use crate::models::ChangeActor;
    let mut task = make_task(4, TaskStatus::Review);
    task.worktree = Some("/repo/.worktrees/4-task-4".to_string());
    task.tmux_window = None;
    let mut app = App::new(vec![task]);

    app.update(Message::Task(TaskMessage::ResumeRequested {
        id: TaskId(4),
        message: None,
        actor: ChangeActor::Agent("ismail4".into()),
    }));
    let cmds = app.update(Message::Task(TaskMessage::Resumed {
        id: TaskId(4),
        tmux_window: test_tmux_window("task-4"),
    }));
    assert!(cmds.iter().any(|c| matches!(
        c,
        Command::Task(TaskCommand::Persist(t))
            if t.id == TaskId(4) && t.actor == ChangeActor::Agent("ismail4".into())
    )));
}

/// A resume writes running, active and its window, and none of the board's
/// other fields, which can be older than the store's.
#[test]
fn a_resume_sends_only_what_it_sets() {
    use crate::models::{TaskUrl, UrlType};
    let mut task = make_task(4, TaskStatus::Review);
    task.worktree = Some("/repo/.worktrees/4-task-4".to_string());
    task.tmux_window = None;
    task.url = Some(TaskUrl::new("https://example.com/pr/1", UrlType::Pr));
    task.sort_order = Some(7);
    let mut app = App::new(vec![task]);

    app.update(Message::Task(TaskMessage::ResumeRequested {
        id: TaskId(4),
        message: None,
        actor: crate::models::ChangeActor::Operator,
    }));
    let cmds = app.update(Message::Task(TaskMessage::Resumed {
        id: TaskId(4),
        tmux_window: test_tmux_window("task-4"),
    }));
    let fields = cmds
        .iter()
        .find_map(|c| match c {
            Command::Task(TaskCommand::Persist(f)) => Some(f),
            _ => None,
        })
        .expect("a persist");
    assert_eq!(fields.status, TaskStatus::Running);
    assert_eq!(fields.tmux_window, Some(test_tmux_window("task-4")));
    assert!(fields.worktree.is_none());
    assert!(fields.url.is_none() && fields.sort_order.is_none());
    assert!(fields.completed_at.is_none());
}

/// `AWindowReleaseWritesNoStatus`: an epic moved to done releases its
/// subtasks' windows and writes none of their statuses.
#[test]
fn an_epic_moved_to_done_releases_subtask_windows_without_a_status() {
    use crate::tui::commands::StatusWrite;
    let mut sub = make_task(4, TaskStatus::Review);
    sub.epic_id = Some(crate::models::EpicId(1));
    sub.tmux_window = Some(test_tmux_window("task-4"));
    let mut app = App::new(vec![sub]);
    let mut epic = crate::tui::tests::helpers::make_epic(1);
    epic.status = TaskStatus::Review;
    app.board.epics.push(epic);

    let ask = app.handle_move_epic_status(
        crate::models::EpicId(1),
        crate::tui::types::MoveDirection::Forward,
    );
    assert!(ask.is_empty());
    let cmds = app.handle_key(make_key(KeyCode::Char('y')));
    let fields = cmds
        .iter()
        .find_map(|c| match c {
            Command::Task(TaskCommand::Persist(f)) if f.id == TaskId(4) => Some(f),
            _ => None,
        })
        .expect("the subtask's window release");
    assert_eq!(fields.status_write, StatusWrite::Neither);
    assert!(fields.release_tmux_window);
}

/// `ForgetWindowOfStoppedAgent`: the board asks the store to release the
/// window that went, and keeps its copy until the store answers.
#[test]
fn window_gone_on_review_task_asks_the_store_to_release_it() {
    let mut app = App::new(vec![make_task(4, TaskStatus::Review)]);
    let held = app.board.tasks[0].tmux_window.clone();

    let cmds = app.update(gone(4));

    assert!(!app.is_crashed(TaskId(4)));
    assert_eq!(app.board.tasks[0].tmux_window, held);
    match cmds.as_slice() {
        [Command::Task(TaskCommand::ReleaseAgentWindow { id, seen: s })] => {
            assert_eq!(*id, TaskId(4));
            assert_eq!(*s, seen());
        }
        other => panic!("expected a window release, got {other:?}"),
    }
}

#[test]
fn a_window_release_the_store_applied_clears_the_boards_copy() {
    let mut app = App::new(vec![make_task(4, TaskStatus::Review)]);

    app.update(Message::Task(
        crate::tui::messages::TaskMessage::WindowReleased(TaskId(4)),
    ));

    assert!(app.board.tasks[0].tmux_window.is_none());
}

#[test]
fn tick_reclassifies_running_task_to_stale_when_pre_tool_use_is_old() {
    let mut app = App::new(vec![make_task(3, TaskStatus::Running)]);
    app.board.tasks[0].tmux_window = Some(test_tmux_window("win-3"));
    app.board.tasks[0].sub_status = SubStatus::Active;
    let old = chrono::Utc::now() - ACTIVE_THRESHOLD - chrono::Duration::seconds(5);
    app.board.tasks[0].last_pre_tool_use_at = Some(old);

    let cmds = app.update(Message::System(SystemMessage::Tick));
    let task = app.board.find_task(TaskId(3)).unwrap();
    assert_eq!(task.sub_status, SubStatus::Stale);
    assert!(cmds.iter().any(|c| {
        if let Command::Task(TaskCommand::BatchPatchSubStatus { updates }) = c {
            updates
                .iter()
                .any(|(id, ss)| *id == TaskId(3) && *ss == SubStatus::Stale)
        } else {
            false
        }
    }));
}

#[test]
fn tick_keeps_a_busy_session_active_past_the_active_threshold() {
    let mut app = App::new(vec![make_task(3, TaskStatus::Running)]);
    app.board.tasks[0].tmux_window = Some(test_tmux_window("win-3"));
    app.board.tasks[0].sub_status = SubStatus::Active;
    app.board.tasks[0].session_busy = true;
    let old = chrono::Utc::now() - ACTIVE_THRESHOLD - chrono::Duration::minutes(5);
    app.board.tasks[0].last_pre_tool_use_at = Some(old);

    app.update(Message::System(SystemMessage::Tick));

    let task = app.board.find_task(TaskId(3)).unwrap();
    assert_eq!(task.sub_status, SubStatus::Active);
}

#[test]
fn tick_reclassifies_running_task_to_needs_input_when_notification_newer() {
    let mut app = App::new(vec![make_task(3, TaskStatus::Running)]);
    app.board.tasks[0].tmux_window = Some(test_tmux_window("win-3"));
    app.board.tasks[0].sub_status = SubStatus::Active;
    let now = chrono::Utc::now();
    app.board.tasks[0].last_pre_tool_use_at = Some(now - chrono::Duration::seconds(30));
    app.board.tasks[0].last_notification_at = Some(now - chrono::Duration::seconds(5));

    app.update(Message::System(SystemMessage::Tick));
    let task = app.board.find_task(TaskId(3)).unwrap();
    assert_eq!(task.sub_status, SubStatus::NeedsInput);
}

#[test]
fn tick_does_not_overwrite_crashed() {
    let mut app = App::new(vec![make_task(3, TaskStatus::Running)]);
    app.board.tasks[0].tmux_window = Some(test_tmux_window("win-3"));
    app.board.tasks[0].sub_status = SubStatus::Crashed;
    let old = chrono::Utc::now() - chrono::Duration::minutes(5);
    app.board.tasks[0].last_pre_tool_use_at = Some(old);

    app.update(Message::System(SystemMessage::Tick));
    let task = app.board.find_task(TaskId(3)).unwrap();
    assert_eq!(task.sub_status, SubStatus::Crashed);
}

#[test]
fn tick_does_not_overwrite_conflict() {
    let mut app = App::new(vec![make_task(3, TaskStatus::Running)]);
    app.board.tasks[0].tmux_window = Some(test_tmux_window("win-3"));
    app.board.tasks[0].sub_status = SubStatus::Conflict;
    let old = chrono::Utc::now() - chrono::Duration::minutes(5);
    app.board.tasks[0].last_pre_tool_use_at = Some(old);

    app.update(Message::System(SystemMessage::Tick));
    let task = app.board.find_task(TaskId(3)).unwrap();
    assert_eq!(task.sub_status, SubStatus::Conflict);
}

/// The store applied the crash: the board's copy shows what the store wrote,
/// without waiting for the refresh, and writes nothing back.
#[test]
fn crash_applied_mirrors_the_stores_crash_on_the_copy() {
    let mut app = App::new(vec![make_task(3, TaskStatus::Running)]);
    app.board.tasks[0].tmux_window = Some(test_tmux_window("win-3"));
    app.board.tasks[0].live_subagents = 2;
    app.board.tasks[0].stop_pending = true;

    let cmds = app.update(Message::Task(TaskMessage::CrashApplied(TaskId(3))));

    let task = app.board.find_task(TaskId(3)).unwrap();
    assert_eq!(task.sub_status, SubStatus::Crashed);
    assert!(task.tmux_window.is_none());
    assert_eq!(task.live_subagents, 0);
    assert!(!task.stop_pending);
    assert!(
        !cmds.iter().any(|c| matches!(c, Command::Task(_))),
        "{cmds:?}"
    );
}

#[test]
fn crashed_notification_sent_urgent_when_enabled() {
    let mut app = App::new(vec![make_task(3, TaskStatus::Running)]);
    app.board.tasks[0].tmux_window = Some(test_tmux_window("win-3"));
    app.set_notifications_enabled(true);

    let cmds = app.update(Message::Task(TaskMessage::CrashApplied(TaskId(3))));
    assert!(cmds.iter().any(|c| matches!(
        c,
        Command::System(SystemCommand::SendNotification { urgent: true, .. })
    )));
}

#[test]
fn crashed_notification_not_sent_when_disabled() {
    let mut app = App::new(vec![make_task(3, TaskStatus::Running)]);
    app.board.tasks[0].tmux_window = Some(test_tmux_window("win-3"));
    app.set_notifications_enabled(false);

    let cmds = app.update(Message::Task(TaskMessage::CrashApplied(TaskId(3))));
    assert!(!cmds
        .iter()
        .any(|c| matches!(c, Command::System(SystemCommand::SendNotification { .. }))));
}

#[test]
fn window_gone_ignored_for_split_pinned_task() {
    let mut app = App::new(vec![make_task(4, TaskStatus::Running)]);

    // Pin task 4 in split mode
    app.board.split.active = true;
    app.board.split.right_pane_id = Some(test_pane_id("%42"));
    app.board.split.pinned_task_id = Some(TaskId(4));

    // Even if WindowGone fires for the pinned task, it should NOT crash
    app.update(gone(4));
    assert!(
        !app.is_crashed(TaskId(4)),
        "split-pinned task should not be marked as crashed"
    );
}

// obligation: rule-success.ClassifyAgentActivity
#[test]
fn tick_keeps_a_confirmed_codex_approval_above_busy_and_tool_activity() {
    let mut app = App::new(vec![make_task(3, TaskStatus::Running)]);
    let task = &mut app.board.tasks[0];
    task.tmux_window = Some(test_tmux_window("win-3"));
    task.waiting_on_approval = true;
    task.session_busy = true;
    task.last_pre_tool_use_at = Some(chrono::Utc::now());
    app.update(Message::System(SystemMessage::Tick));
    assert_eq!(app.board.tasks[0].sub_status, SubStatus::NeedsInput);
}
