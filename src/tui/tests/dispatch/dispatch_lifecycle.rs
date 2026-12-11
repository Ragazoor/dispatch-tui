use super::*;
use crate::tui::commands::CleanupFollowUp;

#[test]
fn dispatched_sets_fields_and_transitions_to_running() {
    let mut task = make_task(3, TaskStatus::Backlog);
    task.plan_path = Some("plan.md".into());
    let mut app = App::new(vec![task]);
    app.set_local_host_id("this-machine".to_string());
    let cmds = app.update(Message::Task(TaskMessage::Dispatched {
        id: TaskId(3),
        worktree: "/wt".to_string(),
        tmux_window: test_tmux_window("win"),
        switch_focus: false,
    }));
    let task = app.board.tasks.iter().find(|t| t.id == TaskId(3)).unwrap();
    assert_eq!(task.status, TaskStatus::Running);
    assert_eq!(task.worktree.as_deref(), Some("/wt"));
    assert_eq!(task.tmux_window.as_ref().map(|w| w.as_str()), Some("win"));
    // Paired with `worktree` per core/Task's `HostTracksWorktree` invariant
    // (docs/specs/core.allium) — this write records the worktree, so it owes
    // the host (`DispatchTask` in docs/specs/dispatch.allium).
    assert_eq!(task.host.as_deref(), Some("this-machine"));
    // Stamped so ClassifyAgentActivity sees a recent PreToolUse and
    // does not flicker the freshly dispatched task into Stale.
    let stamped = task.last_pre_tool_use_at.expect("last_pre_tool_use_at set");
    assert!(
        chrono::Utc::now()
            .signed_duration_since(stamped)
            .num_seconds()
            < 5
    );
    // No commands at all. No Persist: the module wrote the worktree, window and
    // host when the host's report landed (HostReportsDispatched), so the board
    // only follows. No SeedActivity: the claim already wrote the activity
    // stamp, so re-writing it here would be redundant — and would clobber a
    // real hook stamp if this handling ever ran later than it does.
    assert!(cmds.is_empty(), "got: {cmds:?}");
    assert!(
        !cmds
            .iter()
            .any(|c| matches!(c, Command::Task(TaskCommand::Persist(_)))),
        "the module records the dispatch; the board writes nothing"
    );
    assert!(
        !cmds
            .iter()
            .any(|c| matches!(c, Command::Task(TaskCommand::SeedActivity { .. }))),
        "the claim owns the activity stamp on the dispatch path"
    );
}

/// If bootstrap's mint failed, `App.local_host_id` is left at its empty-string
/// default (see `App::local_host_id`'s doc comment). Stamping that literal
/// value as a task's host would be worse than leaving it null: once a real id
/// is later minted, the task would look permanently foreign-owned on its own
/// machine.
#[test]
fn dispatched_with_no_local_host_id_leaves_host_null() {
    let mut task = make_task(3, TaskStatus::Backlog);
    task.plan_path = Some("plan.md".into());
    let mut app = App::new(vec![task]);
    // Deliberately not calling set_local_host_id — simulating a bootstrap
    // whose mint failed.

    app.update(Message::Task(TaskMessage::Dispatched {
        id: TaskId(3),
        worktree: "/wt".to_string(),
        tmux_window: test_tmux_window("win"),
        switch_focus: false,
    }));

    let task = app.board.tasks.iter().find(|t| t.id == TaskId(3)).unwrap();
    assert_eq!(task.host, None);
}

#[test]
fn dispatched_with_switch_focus_emits_jump() {
    let mut task = make_task(3, TaskStatus::Backlog);
    task.plan_path = Some("plan.md".into());
    let mut app = App::new(vec![task]);
    let cmds = app.update(Message::Task(TaskMessage::Dispatched {
        id: TaskId(3),
        worktree: "/wt".to_string(),
        tmux_window: test_tmux_window("win"),
        switch_focus: true,
    }));
    // Just the JumpToTmux.
    assert_eq!(cmds.len(), 1, "got: {cmds:?}");
    assert!(
        matches!(&cmds[0], Command::Task(TaskCommand::JumpToTmux { window }) if window == "win")
    );
}

#[test]
fn dispatched_unknown_id_is_noop() {
    let mut app = App::new(vec![make_task(1, TaskStatus::Backlog)]);
    let cmds = app.update(Message::Task(TaskMessage::Dispatched {
        id: TaskId(999),
        worktree: "/wt".to_string(),
        tmux_window: test_tmux_window("win"),
        switch_focus: false,
    }));
    assert!(cmds.is_empty());
    assert_eq!(app.board.tasks[0].status, TaskStatus::Backlog);
}

#[test]
fn kill_and_retry_enters_confirm_mode() {
    let mut app = App::new(vec![make_task(4, TaskStatus::Running)]);
    app.board.tasks[0].sub_status = SubStatus::Stale;

    app.update(Message::Task(TaskMessage::KillAndRetry(TaskId(4))));
    assert!(matches!(app.input.mode, InputMode::ConfirmRetry(TaskId(4))));
}

#[test]
fn retry_resume_emits_kill_and_resume() {
    let mut app = App::new(vec![make_task(4, TaskStatus::Running)]);
    app.board.tasks[0].sub_status = SubStatus::Stale;
    // Pretend this stale task's last activity was 5 minutes ago — well past
    // ACTIVE_THRESHOLD. Without the seed in handle_retry_resume, a tick that
    // fires before the Resumed message arrives would flip the task back to
    // Stale on the basis of this old timestamp.
    app.board.tasks[0].last_pre_tool_use_at =
        Some(chrono::Utc::now() - chrono::Duration::minutes(5));
    app.input.mode = InputMode::ConfirmRetry(TaskId(4));

    let cmds = app.update(Message::Task(TaskMessage::RetryResume(TaskId(4))));

    // After retry resume, sub_status is no longer stale/crashed
    assert!(!app.is_stale(TaskId(4)));
    assert!(!app.is_crashed(TaskId(4)));
    // last_pre_tool_use_at must be seeded so the tick classifier sees a
    // fresh activity stamp through the ACTIVE_THRESHOLD window.
    let stamped = app.board.tasks[0]
        .last_pre_tool_use_at
        .expect("last_pre_tool_use_at seeded on retry resume");
    assert!(
        chrono::Utc::now()
            .signed_duration_since(stamped)
            .num_seconds()
            < 5,
        "expected fresh seed, got {stamped}"
    );
    assert_eq!(app.input.mode, InputMode::Normal);
    assert!(cmds
        .iter()
        .any(|c| matches!(c, Command::Task(TaskCommand::KillTmuxWindow { .. }))));
    assert!(cmds
        .iter()
        .any(|c| matches!(c, Command::Task(TaskCommand::Resume { .. }))));
}

#[test]
fn retry_fresh_emits_cleanup_and_dispatch() {
    let mut app = App::new(vec![make_task(4, TaskStatus::Running)]);
    app.board.tasks[0].sub_status = SubStatus::Stale;
    app.input.mode = InputMode::ConfirmRetry(TaskId(4));

    let cmds = app.update(Message::Task(TaskMessage::RetryFresh(TaskId(4))));

    assert!(!app.is_stale(TaskId(4)));
    assert_eq!(app.input.mode, InputMode::Normal);
    assert_eq!(app.board.tasks[0].status, TaskStatus::Backlog);
    // The re-dispatch must not meet the worktree mid-removal, and the drain
    // must not wait for git: it rides on the cleanup's completion message.
    assert!(cmds.iter().any(|c| matches!(
        c,
        Command::Task(TaskCommand::Cleanup {
            follow_up: CleanupFollowUp::ClearPointerAndRedispatch,
            ..
        })
    )));
    assert!(
        !cmds
            .iter()
            .any(|c| matches!(c, Command::Task(TaskCommand::DispatchAgent { .. }))),
        "no re-dispatch beside the teardown: {cmds:?}"
    );
}

/// #4096 on the retry path: a crashed task whose worktree pointer is already
/// clear still owns a window, and re-dispatching over it must reclaim it rather
/// than leave a second window behind
/// (`TeardownIsOwedWheneverThereIsSomethingToRelease`).
#[test]
fn retry_fresh_tears_down_a_window_with_no_worktree() {
    let mut app = App::new(vec![make_task(4, TaskStatus::Running)]);
    app.board.tasks[0].worktree = None;
    app.board.tasks[0].sub_status = SubStatus::Crashed;
    app.input.mode = InputMode::ConfirmRetry(TaskId(4));

    let cmds = app.update(Message::Task(TaskMessage::RetryFresh(TaskId(4))));

    assert!(
        cmds.iter().any(|c| matches!(
            c,
            Command::Task(TaskCommand::Cleanup {
                worktree: None,
                tmux_window: Some(w),
                ..
            }) if w == "task-4"
        )),
        "the stale window must be torn down before the re-dispatch, got: {cmds:?}"
    );
    // The re-dispatch follows the teardown's completion, not this batch.
    assert!(cmds.iter().any(|c| matches!(
        c,
        Command::Task(TaskCommand::Cleanup {
            follow_up: CleanupFollowUp::ClearPointerAndRedispatch,
            ..
        })
    )));
}

// -- host gating (task #4812 distributed-dispatch foundations) --------------
// `RetryResume`/`RetryFresh`'s `requires: task.is_locally_owned`
// (docs/specs/dispatch.allium): a task whose worktree lives on another
// machine must be refused, not acted on.

#[test]
fn retry_resume_refuses_a_foreign_owned_task() {
    let mut app = App::new(vec![make_task(4, TaskStatus::Running)]);
    app.set_local_host_id("this-machine".to_string());
    app.board.tasks[0].worktree = Some("/repo/.worktrees/4-task-4".to_string());
    app.board.tasks[0].host = Some("other-machine".to_string());
    app.board.tasks[0].sub_status = SubStatus::Stale;
    app.input.mode = InputMode::ConfirmRetry(TaskId(4));

    let cmds = app.update(Message::Task(TaskMessage::RetryResume(TaskId(4))));

    assert!(
        cmds.is_empty(),
        "a foreign-owned task must not be resumed, got: {cmds:?}"
    );
    assert_eq!(
        app.board.tasks[0].tmux_window,
        Some(test_tmux_window("task-4")),
        "nothing about the task changes when the gate refuses it"
    );
}

#[test]
fn retry_resume_allows_a_task_owned_by_this_host() {
    let mut app = App::new(vec![make_task(4, TaskStatus::Running)]);
    app.set_local_host_id("this-machine".to_string());
    app.board.tasks[0].worktree = Some("/repo/.worktrees/4-task-4".to_string());
    app.board.tasks[0].host = Some("this-machine".to_string());
    app.board.tasks[0].sub_status = SubStatus::Stale;
    app.input.mode = InputMode::ConfirmRetry(TaskId(4));

    let cmds = app.update(Message::Task(TaskMessage::RetryResume(TaskId(4))));

    assert!(cmds
        .iter()
        .any(|c| matches!(c, Command::Task(TaskCommand::Resume { .. }))));
}

#[test]
fn retry_fresh_refuses_a_foreign_owned_task() {
    let mut app = App::new(vec![make_task(4, TaskStatus::Running)]);
    app.set_local_host_id("this-machine".to_string());
    app.board.tasks[0].worktree = Some("/repo/.worktrees/4-task-4".to_string());
    app.board.tasks[0].host = Some("other-machine".to_string());
    app.board.tasks[0].sub_status = SubStatus::Stale;
    app.input.mode = InputMode::ConfirmRetry(TaskId(4));

    let cmds = app.update(Message::Task(TaskMessage::RetryFresh(TaskId(4))));

    assert!(
        cmds.is_empty(),
        "a foreign-owned task must not be torn down and re-dispatched from here, got: {cmds:?}"
    );
    assert_eq!(
        app.board.tasks[0].status,
        TaskStatus::Running,
        "the refused task is left exactly as it was"
    );
    assert_eq!(app.board.tasks[0].host.as_deref(), Some("other-machine"));
}

/// `ResumeTask`'s `requires: task.is_locally_owned` (docs/specs/dispatch.allium),
/// gated directly in `handle_resume_task` rather than only by its one caller
/// today (`run_activation`'s priority-0 branch) — see the sibling
/// RetryResume/RetryFresh handlers, which both gate themselves too.
#[test]
fn resume_task_refuses_a_foreign_owned_task() {
    let mut app = App::new(vec![make_task(4, TaskStatus::Running)]);
    app.set_local_host_id("this-machine".to_string());
    app.board.tasks[0].tmux_window = None;
    app.board.tasks[0].worktree = Some("/repo/.worktrees/4-task-4".to_string());
    app.board.tasks[0].host = Some("other-machine".to_string());

    let cmds = app.update(Message::Task(TaskMessage::Resume(TaskId(4))));

    assert!(
        cmds.is_empty(),
        "a foreign-owned task must not be resumed, got: {cmds:?}"
    );
}

#[test]
fn resume_task_allows_a_task_owned_by_this_host() {
    let mut app = App::new(vec![make_task(4, TaskStatus::Running)]);
    app.set_local_host_id("this-machine".to_string());
    app.board.tasks[0].tmux_window = None;
    app.board.tasks[0].worktree = Some("/repo/.worktrees/4-task-4".to_string());
    app.board.tasks[0].host = Some("this-machine".to_string());

    let cmds = app.update(Message::Task(TaskMessage::Resume(TaskId(4))));

    assert!(cmds
        .iter()
        .any(|c| matches!(c, Command::Task(TaskCommand::Resume { .. }))));
}

/// `task_resume` (`mcp-task-tools.allium: ResumeTaskViaMcp`) reaches the same
/// launch as Space, carrying the caller's message.
#[test]
fn resume_requested_launches_the_resume_with_the_message() {
    let mut app = App::new(vec![make_task(4, TaskStatus::Running)]);
    app.set_local_host_id("this-machine".to_string());
    app.board.tasks[0].tmux_window = None;
    app.board.tasks[0].worktree = Some("/repo/.worktrees/4-task-4".to_string());
    app.board.tasks[0].host = Some("this-machine".to_string());

    let cmds = app.update(Message::Task(TaskMessage::ResumeRequested {
        id: TaskId(4),
        message: Some("rebase on main".to_string()),
        actor: crate::models::ChangeActor::Operator,
    }));

    match cmds.as_slice() {
        [Command::Task(TaskCommand::Resume { id, message, .. })] => {
            assert_eq!(*id, TaskId(4));
            assert_eq!(message.as_deref(), Some("rebase on main"));
        }
        other => panic!("expected one Resume command, got: {other:?}"),
    }
}

#[test]
fn resume_requested_for_a_foreign_task_says_so_instead_of_staying_silent() {
    let mut app = App::new(vec![make_task(4, TaskStatus::Running)]);
    app.set_local_host_id("this-machine".to_string());
    app.board.tasks[0].tmux_window = None;
    app.board.tasks[0].worktree = Some("/repo/.worktrees/4-task-4".to_string());
    app.board.tasks[0].host = Some("other-machine".to_string());

    let cmds = app.update(Message::Task(TaskMessage::ResumeRequested {
        id: TaskId(4),
        message: None,
        actor: crate::models::ChangeActor::Operator,
    }));

    assert!(cmds.is_empty());
    assert!(app
        .status_message()
        .is_some_and(|m| m.contains("another machine")));
}

#[test]
fn crashed_card_with_no_window_shows_detached_not_crashed() {
    // Detached out-prioritizes Crashed when tmux_window is None
    let mut task = make_task(1, TaskStatus::Running);
    task.sub_status = SubStatus::Crashed;
    task.worktree = Some("/repo/.worktrees/1-fix".to_string());
    task.tmux_window = None;
    let mut app = App::new(vec![task]);
    let buf = render_to_buffer(&mut app, 120, 20);
    assert!(buffer_contains(&buf, "○ detached"), "expected '○ detached'");
    assert!(
        !buffer_contains(&buf, "\u{26a0} crashed"),
        "should not show ⚠ crashed"
    );
}

/// `@guarantee ShownForWindowlessRunning` in docs/specs/dispatch.allium — a
/// Running task with neither worktree nor window is otherwise indistinguishable
/// from a healthy live agent.
#[test]
fn unprovisioned_running_card_shows_no_worktree() {
    let task = make_unprovisioned_task(1, TaskStatus::Running);
    let mut app = App::new(vec![task]);
    let buf = render_to_buffer(&mut app, 120, 20);
    assert!(
        buffer_contains(&buf, "\u{26a0} no worktree"),
        "expected '⚠ no worktree'"
    );
    assert!(
        !buffer_contains(&buf, "\u{25c9} running"),
        "should not render as an ordinary running card"
    );
}

#[test]
fn resumed_seeds_last_pre_tool_use_at() {
    // ResumeTask spec ensures last_pre_tool_use_at = now so the resumed
    // task is classified Active until the agent's first PreToolUse hook,
    // matching DispatchTask behaviour.
    let mut t = make_task(1, TaskStatus::Running);
    t.worktree = Some("/repo/.worktrees/1-t".to_string());
    let mut app = App::new(vec![t]);
    let cmds = app.update(Message::Task(TaskMessage::Resumed {
        id: TaskId(1),
        tmux_window: test_tmux_window("task-1"),
    }));
    let task = app.board.find_task(TaskId(1)).unwrap();
    let stamp = task
        .last_pre_tool_use_at
        .expect("resume should seed last_pre_tool_use_at");
    assert!(
        chrono::Utc::now()
            .signed_duration_since(stamp)
            .num_seconds()
            < 5
    );
    assert!(matches!(&cmds[0], Command::Task(TaskCommand::Persist(_))));
}

// `TaskMessage::FinishFailed` no longer exists — the TUI wrap-up entry
// point (`W`) is gone, so the board never learns about a rebase conflict
// via a TUI message. The MCP `wrap_up` tool sets `sub_status` directly via
// `TaskService`, and the board picks it up on its next DB refresh. These
// tests set the conflict flag directly to model that refresh.

#[test]
fn conflict_flag_clears_on_dispatch() {
    let mut app = App::new(vec![{ make_task(1, TaskStatus::Review) }]);
    app.find_task_mut(TaskId(1)).unwrap().sub_status = SubStatus::Conflict;
    assert!(app
        .board
        .find_task(TaskId(1))
        .is_some_and(|t| t.sub_status == SubStatus::Conflict));

    app.update(Message::Task(TaskMessage::Resumed {
        id: TaskId(1),
        tmux_window: test_tmux_window("task-1"),
    }));
    assert!(!app
        .board
        .find_task(TaskId(1))
        .is_some_and(|t| t.sub_status == SubStatus::Conflict));
}

#[test]
fn conflict_flag_clears_on_move_backward() {
    let mut app = App::new(vec![{ make_task(1, TaskStatus::Review) }]);
    app.find_task_mut(TaskId(1)).unwrap().sub_status = SubStatus::Conflict;

    app.update(Message::Task(TaskMessage::Move {
        id: TaskId(1),
        direction: MoveDirection::Backward,
    }));
    assert!(!app
        .board
        .find_task(TaskId(1))
        .is_some_and(|t| t.sub_status == SubStatus::Conflict));
}

#[test]
fn manual_move_review_to_running_seeds_last_pre_tool_use_at() {
    let mut task = make_task(1, TaskStatus::Review);
    task.last_pre_tool_use_at = None;
    task.last_notification_at = None;
    task.sub_status = SubStatus::AwaitingReview;
    let mut app = App::new(vec![task]);

    let cmds = app.update(Message::Task(TaskMessage::Move {
        id: TaskId(1),
        direction: MoveDirection::Backward,
    }));

    let t = app.board.find_task(TaskId(1)).expect("task");
    assert_eq!(t.status, TaskStatus::Running);
    assert!(t.last_pre_tool_use_at.is_some(), "seed missing");
    assert!(
        cmds.iter().any(|c| matches!(
            c,
            Command::Task(TaskCommand::SeedActivity { id: TaskId(1), .. })
        )),
        "no SeedActivity in {cmds:?}",
    );
}

// agent-health.allium: ClassifyAgentActivity. A task that never ran has no
// current agent to hold the stamp, and the store refuses a write that sets a
// session fact on no agent (agents.allium, A15), so the move does not seed.
#[test]
fn manual_move_of_a_never_launched_task_into_running_does_not_seed() {
    let task = make_task(1, TaskStatus::Backlog);
    assert!(task.worktree.is_none());
    let mut app = App::new(vec![task]);

    let cmds = app.update(Message::Task(TaskMessage::Move {
        id: TaskId(1),
        direction: MoveDirection::Forward,
    }));

    let t = app.board.find_task(TaskId(1)).expect("task");
    assert_eq!(t.status, TaskStatus::Running);
    assert!(t.last_pre_tool_use_at.is_none());
    assert!(
        !cmds
            .iter()
            .any(|c| matches!(c, Command::Task(TaskCommand::SeedActivity { .. }))),
        "unexpected SeedActivity in {cmds:?}",
    );
}

// A backlog task that kept its worktree still has its current agent, so the
// move into running seeds it.
#[test]
fn manual_move_of_a_backlog_task_with_a_worktree_into_running_seeds() {
    let mut task = make_task(1, TaskStatus::Backlog);
    task.worktree = Some("/repo/.worktrees/1-task-1".to_string());
    let mut app = App::new(vec![task]);

    let cmds = app.update(Message::Task(TaskMessage::Move {
        id: TaskId(1),
        direction: MoveDirection::Forward,
    }));

    assert!(
        cmds.iter().any(|c| matches!(
            c,
            Command::Task(TaskCommand::SeedActivity { id: TaskId(1), .. })
        )),
        "no SeedActivity in {cmds:?}",
    );
}

/// A resume the board refuses never vanishes without a status message.
fn detached_running_app() -> App {
    let mut app = App::new(vec![make_task(4, TaskStatus::Running)]);
    app.set_local_host_id("this-machine".to_string());
    app.board.tasks[0].tmux_window = None;
    app.board.tasks[0].worktree = Some("/repo/.worktrees/4-task-4".to_string());
    app.board.tasks[0].host = Some("this-machine".to_string());
    app
}

fn resume_requested(app: &mut App, id: i64) -> Vec<Command> {
    app.update(Message::Task(TaskMessage::ResumeRequested {
        id: TaskId(id),
        message: None,
        actor: crate::models::ChangeActor::Operator,
    }))
}

#[test]
fn resume_requested_for_a_task_left_off_the_board_says_so() {
    let mut app = detached_running_app();

    let cmds = resume_requested(&mut app, 99);

    assert!(cmds.is_empty());
    assert!(app
        .status_message()
        .is_some_and(|m| m.contains("not on the board")));
}

#[test]
fn resume_requested_for_a_task_that_changed_status_says_so() {
    let mut app = detached_running_app();
    app.board.tasks[0].status = TaskStatus::Backlog;

    let cmds = resume_requested(&mut app, 4);

    assert!(cmds.is_empty());
    assert!(app
        .status_message()
        .is_some_and(|m| m.contains("no resumable session")));
}

#[test]
fn resume_requested_for_a_task_that_gained_a_window_says_so() {
    let mut app = detached_running_app();
    app.board.tasks[0].tmux_window = Some(crate::models::TmuxWindow::legacy_for_task(TaskId(4)));

    let cmds = resume_requested(&mut app, 4);

    assert!(cmds.is_empty());
    assert!(app
        .status_message()
        .is_some_and(|m| m.contains("already has an agent")));
}

#[test]
fn resume_requested_for_a_task_without_a_worktree_says_so() {
    let mut app = detached_running_app();
    app.board.tasks[0].worktree = None;

    let cmds = resume_requested(&mut app, 4);

    assert!(cmds.is_empty());
    assert!(app
        .status_message()
        .is_some_and(|m| m.contains("no worktree")));
}

fn resumable_app() -> App {
    let mut app = App::new(vec![make_task(4, TaskStatus::Running)]);
    app.set_local_host_id("this-machine".to_string());
    app.board.tasks[0].tmux_window = None;
    app.board.tasks[0].worktree = Some("/repo/.worktrees/4-task-4".to_string());
    app.board.tasks[0].host = Some("this-machine".to_string());
    app
}

fn is_resume(cmd: &Command) -> bool {
    matches!(cmd, Command::Task(TaskCommand::Resume { .. }))
}

/// One resume per task at a time: the window is only recorded when `Resumed`
/// comes back, so until then a second ask would start a second `claude
/// --continue` in the same worktree.
#[test]
fn a_second_resume_while_one_is_in_flight_is_refused() {
    let mut app = resumable_app();

    let first = app.update(Message::Task(TaskMessage::Resume(TaskId(4))));
    let second = app.update(Message::Task(TaskMessage::Resume(TaskId(4))));
    let via_mcp = app.update(Message::Task(TaskMessage::ResumeRequested {
        id: TaskId(4),
        message: Some("hi".to_string()),
        actor: crate::models::ChangeActor::Operator,
    }));

    assert!(first.iter().any(is_resume));
    assert!(!second.iter().any(is_resume), "got: {second:?}");
    assert!(!via_mcp.iter().any(is_resume), "got: {via_mcp:?}");
    assert!(app
        .status
        .message
        .as_deref()
        .is_some_and(|m| m.contains("already being resumed")));
}

#[test]
fn resumed_ends_the_in_flight_resume() {
    let mut app = resumable_app();
    app.update(Message::Task(TaskMessage::Resume(TaskId(4))));

    app.update(Message::Task(TaskMessage::Resumed {
        id: TaskId(4),
        tmux_window: crate::models::TmuxWindow::legacy_for_task(TaskId(4)),
    }));
    app.board.tasks[0].tmux_window = None;
    let again = app.update(Message::Task(TaskMessage::Resume(TaskId(4))));

    assert!(again.iter().any(is_resume), "got: {again:?}");
}

#[test]
fn a_failed_resume_ends_the_in_flight_resume_and_says_why() {
    let mut app = resumable_app();
    app.update(Message::Task(TaskMessage::Resume(TaskId(4))));

    app.update(Message::Task(TaskMessage::ResumeFailed {
        id: TaskId(4),
        error: "tmux is gone".to_string(),
    }));
    let again = app.update(Message::Task(TaskMessage::Resume(TaskId(4))));

    assert!(again.iter().any(is_resume), "got: {again:?}");
    assert!(app
        .error_popup()
        .as_deref()
        .is_some_and(|m| m.contains("tmux is gone")));
}

#[test]
fn a_second_resume_of_another_task_is_not_blocked() {
    let mut app = resumable_app();
    let mut other = make_task(5, TaskStatus::Running);
    other.tmux_window = None;
    other.worktree = Some("/repo/.worktrees/5-task-5".to_string());
    other.host = Some("this-machine".to_string());
    app.board.tasks.push(other);
    app.update(Message::Task(TaskMessage::Resume(TaskId(4))));

    let cmds = app.update(Message::Task(TaskMessage::Resume(TaskId(5))));

    assert!(cmds.iter().any(is_resume), "got: {cmds:?}");
}

#[test]
fn retry_fresh_redispatches_when_its_teardown_succeeds() {
    let mut app = App::new(vec![make_task(4, TaskStatus::Running)]);
    app.input.mode = InputMode::ConfirmRetry(TaskId(4));
    app.update(Message::Task(TaskMessage::RetryFresh(TaskId(4))));

    let cmds = app.update(Message::Task(TaskMessage::CleanupSucceeded {
        id: TaskId(4),
        follow_up: CleanupFollowUp::ClearPointerAndRedispatch,
    }));

    assert!(matches!(
        cmds.as_slice(),
        [
            Command::Task(TaskCommand::ClearWorktreePointer(TaskId(4))),
            Command::Task(TaskCommand::DispatchAgent {
                id: TaskId(4),
                mode: None
            })
        ]
    ));
}

#[test]
fn retry_fresh_does_not_redispatch_when_its_teardown_fails() {
    let mut app = App::new(vec![make_task(4, TaskStatus::Running)]);
    app.input.mode = InputMode::ConfirmRetry(TaskId(4));
    app.update(Message::Task(TaskMessage::RetryFresh(TaskId(4))));
    assert!(app.is_dispatching(TaskId(4)));

    let cmds = app.update(Message::Task(TaskMessage::CleanupFailed {
        id: TaskId(4),
        worktree: "/repo/.worktrees/4-task".into(),
        error: "locked".into(),
        follow_up: CleanupFollowUp::ClearPointerAndRedispatch,
    }));

    assert!(!cmds
        .iter()
        .any(|c| matches!(c, Command::Task(TaskCommand::DispatchAgent { .. }))));
    assert!(!app.is_dispatching(TaskId(4)), "the spinner must not stay");
}

/// X5: a batch or epic delete removed the row before its teardown failed, so
/// "delete again" cannot retry. The message names the path left on disk.
#[test]
fn a_teardown_failing_after_its_row_was_deleted_names_the_leftover_path() {
    let mut app = App::new(vec![]);

    app.update(Message::Task(TaskMessage::CleanupFailed {
        id: TaskId(4),
        worktree: "/repo/.worktrees/4-task".into(),
        error: "locked".into(),
        follow_up: CleanupFollowUp::Nothing,
    }));

    let shown = app.error_popup().unwrap_or_default();
    assert!(shown.contains("/repo/.worktrees/4-task"), "{shown}");
    assert!(shown.contains("remove it by hand"), "{shown}");
    assert!(!shown.contains("Delete the task again"), "{shown}");
}

/// X5: a window the teardown could not close is reported, not only logged.
#[test]
fn a_window_the_teardown_could_not_close_is_reported() {
    let mut app = App::new(vec![]);

    app.update(Message::Task(TaskMessage::WindowKillFailed {
        id: TaskId(4),
        window: test_tmux_window("task-4"),
        error: "protocol version mismatch".into(),
    }));

    let shown = app.error_popup().unwrap_or_default();
    assert!(shown.contains("task-4"), "{shown}");
    assert!(shown.contains("protocol version mismatch"), "{shown}");
}

#[test]
fn retry_fresh_with_nothing_to_tear_down_dispatches_at_once() {
    let mut task = make_task(4, TaskStatus::Running);
    task.worktree = None;
    task.tmux_window = None;
    let mut app = App::new(vec![task]);
    app.input.mode = InputMode::ConfirmRetry(TaskId(4));

    let cmds = app.update(Message::Task(TaskMessage::RetryFresh(TaskId(4))));

    assert!(cmds
        .iter()
        .any(|c| matches!(c, Command::Task(TaskCommand::DispatchAgent { .. }))));
}

/// `dispatch.allium: ResumeTask`, "Not while a dispatch is in flight": a
/// backlog task keeps its worktree, so for the length of a dispatch the claimed
/// card reads running with a worktree and no window. A resume then would race
/// the provisioning for the task's window.
#[test]
fn resume_is_refused_while_this_board_has_a_dispatch_pending() {
    let mut app = resumable_app();
    app.mark_dispatching(TaskId(4));

    let via_space = app.update(Message::Task(TaskMessage::Resume(TaskId(4))));
    let via_mcp = resume_requested(&mut app, 4);

    assert!(!via_space.iter().any(is_resume), "got: {via_space:?}");
    assert!(!via_mcp.iter().any(is_resume), "got: {via_mcp:?}");
    assert!(app
        .status_message()
        .is_some_and(|m| m.contains("is being dispatched")));
}

#[test]
fn resume_is_refused_while_an_open_request_row_names_the_task() {
    let mut app = resumable_app();
    app.update(requests_refreshed(vec![request_row(
        1,
        4,
        crate::models::DispatchRequestState::Provisioning,
    )]));

    let cmds = app.update(Message::Task(TaskMessage::Resume(TaskId(4))));

    assert!(!cmds.iter().any(is_resume), "got: {cmds:?}");
}

#[test]
fn space_on_a_claimed_task_that_kept_its_worktree_says_dispatch_in_progress() {
    let mut app = resumable_app();
    app.mark_dispatching(TaskId(4));
    app.selection_mut().set_column(2);
    app.selection_mut().set_row(2, 0);

    assert_eq!(
        app.activation_context(),
        Some(crate::keybindings::KeyContext::TaskDispatching)
    );
    let cmds = app.handle_key(make_key(KeyCode::Char(' ')));
    assert!(!cmds.iter().any(is_resume), "got: {cmds:?}");
}
