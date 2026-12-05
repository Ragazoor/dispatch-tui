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
fn window_gone_on_running_task_marks_crashed() {
    let mut app = App::new(vec![make_task(4, TaskStatus::Running)]);

    let cmds = app.update(Message::Task(TaskMessage::WindowGone(TaskId(4))));
    assert!(app.is_crashed(TaskId(4)));
    // tmux_window should be cleared — the window is gone by definition
    assert!(app.board.tasks[0].tmux_window.is_none());
    // The store decides the crash on its own row (AWindowReleaseWritesNoStatus);
    // the board writes no status of its own.
    assert!(cmds.iter().any(|c| matches!(
        c,
        Command::Task(TaskCommand::MarkAgentCrashed { id }) if *id == TaskId(4)
    )));
    assert!(
        !cmds
            .iter()
            .any(|c| matches!(c, Command::Task(TaskCommand::Persist(_)))),
        "{cmds:?}"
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
    assert!(fields.worktree.is_none() && fields.host.is_none());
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

    let cmds = app.handle_move_epic_status(
        crate::models::EpicId(1),
        crate::tui::types::MoveDirection::Forward,
    );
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

#[test]
fn window_gone_on_review_task_clears_window() {
    let mut app = App::new(vec![make_task(4, TaskStatus::Review)]);

    let cmds = app.update(Message::Task(TaskMessage::WindowGone(TaskId(4))));
    assert!(!app.is_crashed(TaskId(4)));
    assert!(app.board.tasks[0].tmux_window.is_none());
    match &cmds[0] {
        Command::Task(TaskCommand::Persist(f)) => {
            assert_eq!(f.status_write, crate::tui::commands::StatusWrite::Neither);
            assert!(f.release_tmux_window);
        }
        other => panic!("expected a window release, got {other:?}"),
    }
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

#[test]
fn crashed_detection_sets_substatus_and_persists() {
    let mut app = App::new(vec![make_task(3, TaskStatus::Running)]);
    app.board.tasks[0].tmux_window = Some(test_tmux_window("win-3"));

    let cmds = app.update(Message::Task(TaskMessage::AgentCrashed(TaskId(3))));
    let task = app.board.find_task(TaskId(3)).unwrap();
    assert_eq!(task.sub_status, SubStatus::Crashed);
    assert!(cmds.iter().any(|c| matches!(
        c,
        Command::Task(TaskCommand::MarkAgentCrashed { id }) if *id == TaskId(3)
    )));
}

#[test]
fn crash_emits_a_non_draining_subagent_clear() {
    let mut app = App::new(vec![make_task(1, TaskStatus::Running)]);
    if let Some(t) = app.find_task_mut(TaskId(1)) {
        t.live_subagents = 2;
        t.stop_pending = true;
    }

    let cmds = app.handle_agent_crashed(TaskId(1));

    assert!(
        cmds.iter().any(|c| matches!(
            c,
            Command::Task(TaskCommand::ClearSubagents {
                id,
                mode: crate::models::DrainMode::NoDrain,
            }) if *id == TaskId(1)
        )),
        "a crash must clear subagents without draining to Review"
    );
    assert_eq!(
        app.board.find_task(TaskId(1)).unwrap().live_subagents,
        0,
        "the board repaints immediately, without waiting for the DB round trip"
    );
    assert!(!app.board.find_task(TaskId(1)).unwrap().stop_pending);
}

#[test]
fn crashed_skips_non_running_task() {
    let mut app = App::new(vec![make_task(3, TaskStatus::Review)]);

    let cmds = app.update(Message::Task(TaskMessage::AgentCrashed(TaskId(3))));
    let task = app.board.find_task(TaskId(3)).unwrap();
    assert_eq!(task.sub_status, SubStatus::AwaitingReview); // unchanged
    assert!(cmds.is_empty());
}

#[test]
fn crashed_notification_sent_urgent_when_enabled() {
    let mut app = App::new(vec![make_task(3, TaskStatus::Running)]);
    app.board.tasks[0].tmux_window = Some(test_tmux_window("win-3"));
    app.set_notifications_enabled(true);

    let cmds = app.update(Message::Task(TaskMessage::AgentCrashed(TaskId(3))));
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

    let cmds = app.update(Message::Task(TaskMessage::AgentCrashed(TaskId(3))));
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
    app.update(Message::Task(TaskMessage::WindowGone(TaskId(4))));
    assert!(
        !app.is_crashed(TaskId(4)),
        "split-pinned task should not be marked as crashed"
    );
}
