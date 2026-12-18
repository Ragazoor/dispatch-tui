use super::*;

/// Run one command through the real dispatcher and return its follow-on
/// commands (the vec `execute_commands` extends its queue with).
async fn dispatch_one(rt: &TuiRuntime, app: &mut App, cmd: Command) -> Vec<Command> {
    commands::dispatch(cmd, app, rt).await
}

#[tokio::test]
async fn dispatch_save_repo_path_persists_and_updates_app() {
    let (rt, mut app) = test_runtime().await;

    let extra = dispatch_one(
        &rt,
        &mut app,
        Command::Settings(SettingsCommand::SaveRepoPath("/some/repo".into())),
    )
    .await;

    assert!(
        extra.is_empty(),
        "SaveRepoPath produces no follow-on commands"
    );
    assert!(
        rt.database
            .list_repo_paths()
            .await
            .contains(&"/some/repo".to_string()),
        "repo path should be persisted"
    );
    assert!(
        app.repo_paths().contains(&"/some/repo".to_string()),
        "App should have been refreshed with the new path"
    );
}

#[tokio::test]
async fn dispatch_save_base_branch_persists_and_updates_app() {
    let (rt, mut app) = test_runtime().await;

    dispatch_one(
        &rt,
        &mut app,
        Command::Settings(SettingsCommand::SaveBaseBranch(
            "/some/repo".into(),
            "develop".into(),
        )),
    )
    .await;

    let pairs = rt.database.list_all_base_branches().await;
    assert!(
        pairs
            .iter()
            .any(|(repo, branch)| repo == "/some/repo" && branch == "develop"),
        "base branch should be persisted, got {pairs:?}"
    );
}

#[tokio::test]
async fn dispatch_task_persist_writes_status_to_db() {
    let (rt, mut app) = test_runtime().await;
    let mut task = seed(&rt, "Persist me", models::TaskStatus::Backlog).await;
    // Mirror what every production status move does: the sub-status travels
    // with the status (`SubStatus::default_for`), because the store
    // rejects any (status, sub_status) pair the module's
    // `validate_sub_status` disallows.
    task.status = models::TaskStatus::Running;
    task.sub_status = models::SubStatus::default_for(models::TaskStatus::Running);
    task.worktree = Some("/wt".into());

    dispatch_one(
        &rt,
        &mut app,
        Command::Task(TaskCommand::Persist(PersistFields::from_task(
            &task,
            crate::models::ChangeActor::Operator,
        ))),
    )
    .await;

    let stored = rt.database.get_task(task.id).await.unwrap().unwrap();
    assert_eq!(stored.status, models::TaskStatus::Running);
    assert_eq!(stored.sub_status, models::SubStatus::Active);
    assert_eq!(stored.worktree.as_deref(), Some("/wt"));
    assert!(
        app.dirty_since_refresh,
        "a successful persist must mark the board dirty so the next tick refreshes"
    );
}

#[tokio::test]
async fn dispatch_task_persist_surfaces_service_rejection_and_writes_nothing() {
    let (rt, mut app) = test_runtime().await;
    let mut task = seed(&rt, "Persist me", models::TaskStatus::Backlog).await;
    // Running + SubStatus::None is rejected by the module's `validate_sub_status`, so
    // the whole patch is refused — including the worktree field.
    task.status = models::TaskStatus::Running;
    task.worktree = Some("/wt".into());

    dispatch_one(
        &rt,
        &mut app,
        Command::Task(TaskCommand::Persist(PersistFields::from_task(
            &task,
            crate::models::ChangeActor::Operator,
        ))),
    )
    .await;

    let stored = rt.database.get_task(task.id).await.unwrap().unwrap();
    assert_eq!(stored.status, models::TaskStatus::Backlog);
    assert_eq!(stored.worktree, None);
    let err = app.error_popup().unwrap_or_default();
    assert!(
        err.contains("persisting task"),
        "the rejection must reach the user as an error popup, got {err:?}"
    );
}

#[tokio::test]
async fn dispatch_task_delete_removes_the_row() {
    let (rt, mut app) = test_runtime().await;
    let task = seed(&rt, "Delete me", models::TaskStatus::Done).await;

    dispatch_one(&rt, &mut app, Command::Task(TaskCommand::Delete(task.id))).await;

    assert!(
        rt.database.get_task(task.id).await.unwrap().is_none(),
        "the task row should be gone"
    );
}

/// `ClearWorktreePointer` is the write a *successful* teardown earns: it is the
/// only thing that clears the worktree column on the retry-fresh path.
#[tokio::test]
async fn dispatch_task_clear_worktree_pointer_clears_both_pointers() {
    let (rt, mut app) = test_runtime().await;
    let task = seed(&rt, "Torn down", models::TaskStatus::Running).await;
    rt.db_write().give_agent(task.id);
    rt.db_write()
        .patch_task(
            task.id,
            &store::TaskPatch::new()
                .worktree(Some("/repo/.worktrees/1-torn-down"))
                .tmux_window(Some(&test_tmux_window("task-1"))),
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();

    dispatch_one(
        &rt,
        &mut app,
        Command::Task(TaskCommand::ClearWorktreePointer(task.id)),
    )
    .await;

    let stored = rt.database.get_task(task.id).await.unwrap().unwrap();
    assert_eq!(stored.worktree, None);
    assert_eq!(stored.tmux_window, None);
}

#[tokio::test]
async fn dispatch_task_move_to_epic_reparents_and_cascades_a_refresh() {
    let (rt, mut app) = test_runtime().await;
    let task = seed(&rt, "Adopt me", models::TaskStatus::Backlog).await;
    let epic_id = rt
        .db_write()
        .create_epic("Parent epic", "desc", None)
        .await
        .unwrap()
        .id;

    let extra = dispatch_one(
        &rt,
        &mut app,
        Command::Task(TaskCommand::MoveToEpic {
            id: task.id,
            new_epic: Some(epic_id),
        }),
    )
    .await;

    let stored = rt.database.get_task(task.id).await.unwrap().unwrap();
    assert_eq!(
        stored.epic_id,
        Some(epic_id),
        "the task should now belong to the epic"
    );
    // MoveToEpic chains into exec_refresh_from_db, so App must see the move
    // without any further command being dispatched by the caller.
    assert!(
        app.tasks().iter().any(|t| t.id == task.id),
        "the refreshed board should contain the moved task"
    );
    // Any follow-on commands the refresh produced must be drainable, not
    // silently dropped.
    for cmd in extra {
        drain(&rt, &mut app, cmd).await;
    }
}

#[tokio::test]
async fn dispatch_task_refresh_from_db_syncs_app_from_db() {
    let (rt, mut app) = test_runtime().await;
    assert!(app.tasks().is_empty(), "precondition: empty board");
    let task = seed(
        &rt,
        "Written behind App's back",
        models::TaskStatus::Backlog,
    )
    .await;

    dispatch_one(&rt, &mut app, Command::Task(TaskCommand::RefreshFromDb)).await;

    assert_eq!(app.tasks().len(), 1);
    assert_eq!(app.tasks()[0].id, task.id);
}

#[tokio::test]
async fn dispatch_task_patch_sub_status_writes_to_db() {
    let (rt, mut app) = test_runtime().await;
    let task = seed(&rt, "Patch me", models::TaskStatus::Running).await;

    dispatch_one(
        &rt,
        &mut app,
        Command::Task(TaskCommand::PatchSubStatus {
            id: task.id,
            sub_status: models::SubStatus::NeedsInput,
        }),
    )
    .await;

    let stored = rt.database.get_task(task.id).await.unwrap().unwrap();
    assert_eq!(stored.sub_status, models::SubStatus::NeedsInput);
}

#[tokio::test]
async fn dispatch_epic_insert_then_persist_writes_to_db() {
    let (rt, mut app) = test_runtime().await;

    dispatch_one(
        &rt,
        &mut app,
        Command::Epic(crate::tui::commands::EpicCommand::Insert(tui::EpicDraft {
            title: "Epic via dispatch".into(),
            description: "desc".into(),
            parent_epic_id: None,
        })),
    )
    .await;

    let epics = rt.database.list_epics().await;
    assert_eq!(epics.len(), 1);
    assert_eq!(epics[0].title, "Epic via dispatch");
}

/// `work-packages.allium`: the board's package writes reach the store through
/// the service, and the board re-reads its packages after each one.
#[tokio::test]
async fn dispatch_work_package_commands_write_and_refresh_the_board() {
    use crate::tui::commands::WorkPackageCommand as W;
    let (rt, mut app) = test_runtime().await;
    let task = seed(&rt, "linked", models::TaskStatus::Backlog).await;
    let item = models::WorkPackageItem::Task(task.id);

    dispatch_one(
        &rt,
        &mut app,
        Command::WorkPackage(W::Create {
            title: "Window 1".into(),
            item,
        }),
    )
    .await;
    let packages = rt.database.list_work_packages().await;
    assert_eq!(packages.len(), 1);
    let id = packages[0].id;
    assert_eq!(
        app.work_packages(),
        packages.as_slice(),
        "the board re-read its packages"
    );
    assert_eq!(
        app.work_package_links(),
        [models::WorkPackageLink {
            work_package_id: id,
            item
        }]
    );

    dispatch_one(&rt, &mut app, Command::WorkPackage(W::Unlink { id, item })).await;
    assert!(rt.database.list_work_package_links().await.is_empty());
    dispatch_one(&rt, &mut app, Command::WorkPackage(W::Link { id, item })).await;
    assert_eq!(rt.database.list_work_package_links().await.len(), 1);

    dispatch_one(
        &rt,
        &mut app,
        Command::WorkPackage(W::Rename {
            id,
            title: "Window 2".into(),
        }),
    )
    .await;
    assert_eq!(rt.database.list_work_packages().await[0].title, "Window 2");

    dispatch_one(&rt, &mut app, Command::WorkPackage(W::Delete(id))).await;
    assert!(rt.database.list_work_packages().await.is_empty());
    assert!(app.work_packages().is_empty());
    assert!(
        rt.database.get_task(task.id).await.unwrap().is_some(),
        "deleting a package keeps its tasks"
    );
}

/// `work-packages.allium: CreateTaskInPackageView`: a task drafted in a
/// package view is created with no epic, then linked to the package, and the
/// board re-reads its packages.
#[tokio::test]
async fn an_insert_drafted_in_a_package_view_links_the_new_task() {
    let (rt, mut app) = test_runtime().await;
    let package = rt
        .work_package_svc
        .create_work_package(crate::service::CreateWorkPackageParams {
            title: "Window 1".into(),
            description: String::new(),
            link: vec![],
        })
        .await
        .expect("package created");

    dispatch_one(
        &rt,
        &mut app,
        Command::Task(crate::tui::commands::TaskCommand::Insert {
            draft: tui::TaskDraft {
                title: "in package".into(),
                repo_path: "/repo".into(),
                work_package: Some(package),
                ..Default::default()
            },
            epic_id: None,
        }),
    )
    .await;

    let task = rt
        .database
        .list_all()
        .await
        .into_iter()
        .find(|t| t.title == "in package")
        .expect("task created");
    assert_eq!(task.epic_id, None);
    assert_eq!(
        app.work_package_links(),
        [models::WorkPackageLink {
            work_package_id: package,
            item: models::WorkPackageItem::Task(task.id),
        }]
    );
}

/// A refused link keeps the created task and shows the error.
#[tokio::test]
async fn an_insert_whose_link_is_refused_keeps_the_task_and_surfaces_an_error() {
    let (rt, mut app) = test_runtime().await;
    dispatch_one(
        &rt,
        &mut app,
        Command::Task(crate::tui::commands::TaskCommand::Insert {
            draft: tui::TaskDraft {
                title: "orphan".into(),
                repo_path: "/repo".into(),
                work_package: Some(models::WorkPackageId(404)),
                ..Default::default()
            },
            epic_id: None,
        }),
    )
    .await;
    assert!(rt
        .database
        .list_all()
        .await
        .iter()
        .any(|t| t.title == "orphan"));
    assert!(app.error_popup().is_some());
}

#[tokio::test]
async fn a_refused_work_package_write_surfaces_an_error() {
    use crate::tui::commands::WorkPackageCommand as W;
    let (rt, mut app) = test_runtime().await;
    dispatch_one(
        &rt,
        &mut app,
        Command::WorkPackage(W::Rename {
            id: models::WorkPackageId(404),
            title: "nope".into(),
        }),
    )
    .await;
    assert!(app.error_popup().is_some());
}

#[tokio::test]
async fn dispatch_persist_setting_writes_both_kinds() {
    let (rt, mut app) = test_runtime().await;

    dispatch_one(
        &rt,
        &mut app,
        Command::Settings(SettingsCommand::PersistSetting {
            key: "notifications_enabled".into(),
            value: true,
        }),
    )
    .await;
    dispatch_one(
        &rt,
        &mut app,
        Command::Settings(SettingsCommand::PersistStringSetting {
            key: "test_string_setting".into(),
            value: "/main".into(),
        }),
    )
    .await;

    assert_eq!(
        rt.database
            .get_setting_bool("notifications_enabled")
            .await
            .unwrap(),
        Some(true)
    );
    assert_eq!(
        rt.database
            .get_setting_string("test_string_setting")
            .await
            .unwrap()
            .as_deref(),
        Some("/main")
    );
}

#[tokio::test]
async fn dispatch_editor_pop_out_refuses_when_a_session_is_already_open() {
    let (rt, mut app) = test_runtime().await;
    let task = seed(&rt, "Already editing", models::TaskStatus::Backlog).await;
    *rt.editor_session.lock().unwrap() = Some(super::editor::EditorSession::occupied_for_test(
        &test_tmux_window("edit-1"),
    ));

    dispatch_one(
        &rt,
        &mut app,
        Command::Editor(EditorCommand::PopOut(crate::tui::EditKind::TaskEdit(
            Box::new(task),
        ))),
    )
    .await;

    assert_eq!(
        app.status_message(),
        Some(super::editor::EDITOR_ALREADY_OPEN_MSG),
        "the guard must surface a status message instead of opening a second editor"
    );
}

#[tokio::test]
async fn dispatch_editor_finalize_result_persists_the_edit() {
    let (rt, mut app) = test_runtime().await;
    let task = seed(&rt, "Old title", models::TaskStatus::Backlog).await;
    app.update(Message::Task(crate::tui::messages::TaskMessage::Refresh(
        vec![task.clone()],
    )));

    let edited = "--- TITLE ---\nNew title\n\
            --- DESCRIPTION ---\nNew description\n\
            --- REPO_PATH ---\n\n\
            --- STATUS ---\n\n\
            --- PLAN ---\n\n\
            --- TAG ---\n\n\
            --- BASE_BRANCH ---\n\n";

    drain(
        &rt,
        &mut app,
        Command::Editor(EditorCommand::FinalizeResult {
            kind: crate::tui::EditKind::TaskEdit(Box::new(task.clone())),
            outcome: crate::tui::EditorOutcome::Saved(edited.into()),
        }),
    )
    .await;

    let stored = rt.database.get_task(task.id).await.unwrap().unwrap();
    assert_eq!(stored.title, "New title");
    assert_eq!(stored.description, "New description");
}

#[tokio::test]
async fn dispatch_task_insert_writes_a_new_row() {
    let (rt, mut app) = test_runtime().await;

    dispatch_one(
        &rt,
        &mut app,
        Command::Task(TaskCommand::Insert {
            draft: tui::TaskDraft {
                title: "Inserted via dispatch".into(),
                description: "desc".into(),
                repo_path: "/repo".into(),
                ..Default::default()
            },
            epic_id: None,
        }),
    )
    .await;

    let tasks = rt.database.list_all().await;
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].title, "Inserted via dispatch");
    assert_eq!(app.tasks().len(), 1);
}

#[tokio::test]
async fn dispatch_task_seed_activity_stamps_the_hook_column() {
    let (rt, mut app) = test_runtime().await;
    let task = seed(&rt, "Just dispatched", models::TaskStatus::Running).await;
    let at = chrono::Utc::now();

    dispatch_one(
        &rt,
        &mut app,
        Command::Task(TaskCommand::SeedActivity { id: task.id, at }),
    )
    .await;

    let stored = rt.database.get_task(task.id).await.unwrap().unwrap();
    assert!(
        stored.last_pre_tool_use_at.is_some(),
        "the activity timestamp must be seeded so the task is not immediately Stale"
    );
}

#[tokio::test]
async fn dispatch_task_batch_patch_sub_status_updates_every_task() {
    let (rt, mut app) = test_runtime().await;
    let a = seed(&rt, "A", models::TaskStatus::Running).await;
    let b = seed(&rt, "B", models::TaskStatus::Running).await;

    dispatch_one(
        &rt,
        &mut app,
        Command::Task(TaskCommand::BatchPatchSubStatus {
            updates: vec![
                (a.id, models::SubStatus::Stale),
                (b.id, models::SubStatus::Crashed),
            ],
        }),
    )
    .await;

    assert_eq!(
        rt.database
            .get_task(a.id)
            .await
            .unwrap()
            .unwrap()
            .sub_status,
        models::SubStatus::Stale
    );
    assert_eq!(
        rt.database
            .get_task(b.id)
            .await
            .unwrap()
            .unwrap()
            .sub_status,
        models::SubStatus::Crashed
    );
}

/// The board's copy of a task the store has moved on, still showing `id` as
/// running with `window`.
fn stale_running_copy(app: &mut App, id: models::TaskId, window: models::TmuxWindow) {
    let mut stale = app.tasks().iter().find(|t| t.id == id).unwrap().clone();
    stale.status = models::TaskStatus::Running;
    stale.sub_status = models::SubStatus::Active;
    stale.tmux_window = Some(window);
    app.update(Message::Task(crate::tui::messages::TaskMessage::Updated(
        Box::new(stale),
    )));
}

/// The window the store's row shows for `id`, with its launch: what a check
/// issued now would carry.
async fn seen_in_store(rt: &TuiRuntime, id: models::TaskId) -> models::WindowSeen {
    rt.database
        .get_task(id)
        .await
        .unwrap()
        .unwrap()
        .window_seen()
        .expect("the task holds a window")
}

/// The window the board's next tick checks for `id`, as `BatchCheckWindows`
/// carries it.
fn seen_by_tick(app: &mut App, id: models::TaskId) -> models::WindowSeen {
    app.update(Message::System(crate::tui::messages::SystemMessage::Tick))
        .into_iter()
        .find_map(|cmd| match cmd {
            Command::Task(TaskCommand::BatchCheckWindows { windows }) => windows
                .into_iter()
                .find_map(|(task, seen)| (task == id).then_some(seen)),
            _ => None,
        })
        .expect("the tick checks the task's window")
}

/// The store moves `id` to `status` and `sub_status`, and this board, the
/// task's host, refreshes its copy.
async fn store_moves_to(
    rt: &TuiRuntime,
    app: &mut App,
    id: models::TaskId,
    status: models::TaskStatus,
    sub_status: models::SubStatus,
) {
    rt.db_write()
        .patch_task(
            id,
            &crate::store::TaskPatch::new()
                .status(status)
                .sub_status(sub_status),
            &models::ChangeActor::Operator,
        )
        .await
        .unwrap();
    dispatch_one(rt, app, Command::Task(TaskCommand::RefreshFromDb)).await;
}

async fn run_task_commands(rt: &TuiRuntime, app: &mut App, cmds: Vec<Command>) {
    for cmd in cmds {
        if matches!(cmd, Command::Task(_)) {
            dispatch_one(rt, app, cmd).await;
        }
    }
}

/// `tasks.allium: AWindowReleaseWritesNoStatus`: a HookStop moved the task to
/// review in the store; the board, still reading it as running, sees its window
/// go and asks for a crash. The store refuses and keeps review; once the board
/// has refreshed, the next `WindowGone` releases the window
/// (`ForgetWindowOfStoppedAgent`).
#[tokio::test]
async fn a_crash_seen_on_a_stale_running_copy_keeps_the_stores_review() {
    let (rt, mut app) = test_runtime().await;
    let (id, window) = super::task_with_store_pointers(&rt, &mut app).await;
    let seen = seen_in_store(&rt, id).await;
    rt.db_write()
        .patch_task(
            id,
            &crate::store::TaskPatch::new()
                .status(models::TaskStatus::Review)
                .sub_status(models::SubStatus::AwaitingReview),
            &models::ChangeActor::Operator,
        )
        .await
        .unwrap();
    stale_running_copy(&mut app, id, window.clone());

    let cmds = app.update(Message::Task(
        crate::tui::messages::TaskMessage::WindowGone(id, seen.clone()),
    ));
    run_task_commands(&rt, &mut app, cmds).await;

    let stored = rt.database.get_task(id).await.unwrap().unwrap();
    assert_eq!(stored.status, models::TaskStatus::Review);
    assert_eq!(stored.sub_status, models::SubStatus::AwaitingReview);
    assert_eq!(stored.tmux_window, Some(window.clone()));
    assert!(!app.is_crashed(id));
    assert!(app.error_popup().is_none(), "{:?}", app.error_popup());

    // The refreshed copy carries the store's host: this board's own.
    dispatch_one(&rt, &mut app, Command::Task(TaskCommand::RefreshFromDb)).await;
    let cmds = app.update(Message::Task(
        crate::tui::messages::TaskMessage::WindowGone(id, seen),
    ));
    run_task_commands(&rt, &mut app, cmds).await;

    let stored = rt.database.get_task(id).await.unwrap().unwrap();
    assert_eq!(stored.status, models::TaskStatus::Review);
    assert_eq!(stored.tmux_window, None);
    let copy = app.tasks().iter().find(|t| t.id == id).unwrap();
    assert_eq!(
        copy.tmux_window, None,
        "the board mirrors the applied release"
    );
}

/// The store's applied crash reaches the operator: the follow-on commands
/// hold the urgent notification. A refused crash sends none.
#[tokio::test]
async fn an_applied_crash_notifies_and_a_refused_one_does_not() {
    let (rt, mut app) = test_runtime().await;
    let (id, window) = super::task_with_store_pointers(&rt, &mut app).await;
    rt.db_write()
        .patch_task(
            id,
            &crate::store::TaskPatch::new()
                .status(models::TaskStatus::Running)
                .sub_status(models::SubStatus::Active),
            &models::ChangeActor::Operator,
        )
        .await
        .unwrap();
    let seen = seen_in_store(&rt, id).await;
    stale_running_copy(&mut app, id, window);
    app.set_notifications_enabled(true);
    let crash = || {
        Command::Task(TaskCommand::MarkAgentCrashed {
            id,
            seen: seen.clone(),
        })
    };
    let notifies = |cmds: &[Command]| {
        cmds.iter().any(|c| {
            matches!(
                c,
                Command::System(crate::tui::commands::SystemCommand::SendNotification {
                    urgent: true,
                    ..
                })
            )
        })
    };

    let applied = dispatch_one(&rt, &mut app, crash()).await;
    assert!(notifies(&applied), "{applied:?}");

    let refused = dispatch_one(&rt, &mut app, crash()).await;
    assert!(refused.is_empty(), "{refused:?}");
}

/// A resume gave the agent a new window before the tick's `WindowGone` for
/// the old one landed: the store refuses, and the live agent keeps its window
/// and its status.
#[tokio::test]
async fn a_late_window_gone_after_a_resume_leaves_the_live_agent() {
    let (rt, mut app) = test_runtime().await;
    let (id, _) = super::task_with_store_pointers(&rt, &mut app).await;
    let old = seen_in_store(&rt, id).await;
    let new = models::TmuxWindow::legacy_for_task(models::TaskId(id.0 + 1000));
    rt.db_write()
        .patch_task(
            id,
            &crate::store::TaskPatch::new()
                .status(models::TaskStatus::Running)
                .sub_status(models::SubStatus::Active)
                .tmux_window(Some(&new)),
            &models::ChangeActor::Operator,
        )
        .await
        .unwrap();
    stale_running_copy(&mut app, id, new.clone());

    let cmds = app.update(Message::Task(
        crate::tui::messages::TaskMessage::WindowGone(id, old),
    ));
    run_task_commands(&rt, &mut app, cmds).await;

    let stored = rt.database.get_task(id).await.unwrap().unwrap();
    assert_eq!(stored.sub_status, models::SubStatus::Active);
    assert_eq!(stored.tmux_window, Some(new));
    assert!(!app.is_crashed(id));
    assert!(app.error_popup().is_none(), "{:?}", app.error_popup());
}

/// `agent-health.allium: TheLaunchIsTheChecksOwn`: two ticks checked the
/// window and both found it gone. The first report crashes the agent; the
/// operator resumes it into a window of the same name and the board refreshes;
/// then the second report lands. It carries the launch its tick saw, so the
/// store refuses it and the resumed agent stays live.
#[tokio::test]
async fn a_late_window_gone_from_before_a_crash_and_resume_leaves_the_resumed_agent() {
    let (rt, mut app) = test_runtime().await;
    let (id, window) = super::task_with_store_pointers(&rt, &mut app).await;
    rt.db_write()
        .patch_task(
            id,
            &crate::store::TaskPatch::new()
                .status(models::TaskStatus::Running)
                .sub_status(models::SubStatus::Active),
            &models::ChangeActor::Operator,
        )
        .await
        .unwrap();
    dispatch_one(&rt, &mut app, Command::Task(TaskCommand::RefreshFromDb)).await;
    let first = seen_by_tick(&mut app, id);
    let late = seen_by_tick(&mut app, id);

    let cmds = app.update(Message::Task(
        crate::tui::messages::TaskMessage::WindowGone(id, first),
    ));
    run_task_commands(&rt, &mut app, cmds).await;
    assert_eq!(
        rt.database.get_task(id).await.unwrap().unwrap().sub_status,
        models::SubStatus::Crashed
    );
    rt.db_write()
        .patch_task(
            id,
            &crate::store::TaskPatch::new()
                .sub_status(models::SubStatus::Active)
                .tmux_window(Some(&window)),
            &models::ChangeActor::Operator,
        )
        .await
        .unwrap();
    dispatch_one(&rt, &mut app, Command::Task(TaskCommand::RefreshFromDb)).await;

    let cmds = app.update(Message::Task(
        crate::tui::messages::TaskMessage::WindowGone(id, late),
    ));
    run_task_commands(&rt, &mut app, cmds).await;

    let stored = rt.database.get_task(id).await.unwrap().unwrap();
    assert_eq!(stored.sub_status, models::SubStatus::Active);
    assert_eq!(stored.tmux_window, Some(window));
    assert!(!app.is_crashed(id));
    assert!(app.error_popup().is_none(), "{:?}", app.error_popup());
}

/// `agent-health.allium: ForgetWindowOfStoppedAgent`: the board's copy shows
/// the task stopped, but the store resumed it into a window of the same name
/// before the refresh. The store refuses the release, the live agent keeps its
/// window, and the board shows no error.
#[tokio::test]
async fn a_release_on_a_stale_stopped_copy_leaves_the_resumed_agent() {
    let (rt, mut app) = test_runtime().await;
    let (id, window) = super::task_with_store_pointers(&rt, &mut app).await;
    let seen = seen_in_store(&rt, id).await;
    rt.db_write()
        .patch_task(
            id,
            &crate::store::TaskPatch::new()
                .status(models::TaskStatus::Review)
                .sub_status(models::SubStatus::AwaitingReview),
            &models::ChangeActor::Operator,
        )
        .await
        .unwrap();
    dispatch_one(&rt, &mut app, Command::Task(TaskCommand::RefreshFromDb)).await;
    rt.db_write()
        .patch_task(
            id,
            &crate::store::TaskPatch::new()
                .status(models::TaskStatus::Running)
                .sub_status(models::SubStatus::Active)
                .tmux_window(Some(&window)),
            &models::ChangeActor::Operator,
        )
        .await
        .unwrap();

    let cmds = app.update(Message::Task(
        crate::tui::messages::TaskMessage::WindowGone(id, seen),
    ));
    run_task_commands(&rt, &mut app, cmds).await;

    let stored = rt.database.get_task(id).await.unwrap().unwrap();
    assert_eq!(stored.status, models::TaskStatus::Running);
    assert_eq!(stored.sub_status, models::SubStatus::Active);
    assert_eq!(stored.tmux_window, Some(window));
    assert!(app.error_popup().is_none(), "{:?}", app.error_popup());
}

/// `agent-health.allium: DetectCrashedAgent`: a refusal that is a fault, not
/// a stale copy, leaves a warning naming the task and the store's reason.
#[tokio::test]
async fn a_refused_window_gone_write_for_a_missing_task_is_logged() {
    let (rt, mut app) = test_runtime().await;
    let id = models::TaskId(9999);
    let seen = models::WindowSeen {
        window: models::TmuxWindow::legacy_for_task(id),
        launch: 1,
    };
    let log = crate::test_log::logged_during(|| async {
        dispatch_one(
            &rt,
            &mut app,
            Command::Task(TaskCommand::MarkAgentCrashed {
                id,
                seen: seen.clone(),
            }),
        )
        .await;
        dispatch_one(
            &rt,
            &mut app,
            Command::Task(TaskCommand::ReleaseAgentWindow { id, seen }),
        )
        .await;
    })
    .await;

    let warnings: Vec<&str> = log
        .lines()
        .filter(|l| l.contains("WARN") && l.contains("refused a window-gone write"))
        .collect();
    assert_eq!(warnings.len(), 2, "{log}");
    for line in warnings {
        assert!(
            line.contains("task_id=9999") && line.contains("not found"),
            "{line}"
        );
    }
}

/// A refusal a stale board copy earns leaves no trace.
#[tokio::test]
async fn a_crash_refused_for_a_stale_copy_is_not_logged() {
    let (rt, mut app) = test_runtime().await;
    let (id, window) = super::task_with_store_pointers(&rt, &mut app).await;
    let seen = seen_in_store(&rt, id).await;
    rt.db_write()
        .patch_task(
            id,
            &crate::store::TaskPatch::new()
                .status(models::TaskStatus::Review)
                .sub_status(models::SubStatus::AwaitingReview),
            &models::ChangeActor::Operator,
        )
        .await
        .unwrap();
    stale_running_copy(&mut app, id, window);

    let log = crate::test_log::logged_during(|| async {
        dispatch_one(
            &rt,
            &mut app,
            Command::Task(TaskCommand::MarkAgentCrashed { id, seen }),
        )
        .await;
    })
    .await;

    assert!(!log.contains("refused a window-gone write"), "{log}");
    assert_eq!(
        rt.database.get_task(id).await.unwrap().unwrap().status,
        models::TaskStatus::Review
    );
}

/// `core.allium: Agent.window_launch`: the stopped agent still names its
/// window when a resume writes the same name back. A tick's `WindowGone` from
/// before the resume lands once the board reads the task running; the resume
/// was a new launch, so the resumed agent is not crashed.
#[tokio::test]
async fn a_late_window_gone_after_a_resume_onto_the_held_name_leaves_the_agent() {
    let (rt, mut app) = test_runtime().await;
    let (id, window) = super::task_with_store_pointers(&rt, &mut app).await;
    store_moves_to(
        &rt,
        &mut app,
        id,
        models::TaskStatus::Review,
        models::SubStatus::AwaitingReview,
    )
    .await;
    let late = seen_by_tick(&mut app, id);

    let cmds = app.update(Message::Task(crate::tui::messages::TaskMessage::Resumed {
        id,
        tmux_window: window.clone(),
    }));
    run_task_commands(&rt, &mut app, cmds).await;
    assert_eq!(
        rt.database.get_task(id).await.unwrap().unwrap().status,
        models::TaskStatus::Running
    );

    let cmds = app.update(Message::Task(
        crate::tui::messages::TaskMessage::WindowGone(id, late),
    ));
    run_task_commands(&rt, &mut app, cmds).await;

    let stored = rt.database.get_task(id).await.unwrap().unwrap();
    assert_eq!(stored.sub_status, models::SubStatus::Active);
    assert_eq!(stored.tmux_window, Some(window));
    assert!(!app.is_crashed(id));
}

/// `dispatch.allium: RetryResume`: a stale running agent is resumed into a
/// window of the same name while the store still names the old one. A tick's
/// `WindowGone` from before the retry does not crash the resumed agent.
#[tokio::test]
async fn a_late_window_gone_after_a_retry_resume_leaves_the_agent() {
    let (rt, mut app) = test_runtime().await;
    let (id, window) = super::task_with_store_pointers(&rt, &mut app).await;
    store_moves_to(
        &rt,
        &mut app,
        id,
        models::TaskStatus::Running,
        models::SubStatus::Stale,
    )
    .await;
    let late = seen_by_tick(&mut app, id);

    app.update(Message::Task(
        crate::tui::messages::TaskMessage::RetryResume(id),
    ));
    let cmds = app.update(Message::Task(crate::tui::messages::TaskMessage::Resumed {
        id,
        tmux_window: window.clone(),
    }));
    run_task_commands(&rt, &mut app, cmds).await;

    let cmds = app.update(Message::Task(
        crate::tui::messages::TaskMessage::WindowGone(id, late),
    ));
    run_task_commands(&rt, &mut app, cmds).await;

    let stored = rt.database.get_task(id).await.unwrap().unwrap();
    assert_eq!(stored.sub_status, models::SubStatus::Active);
    assert_eq!(stored.tmux_window, Some(window));
    assert!(!app.is_crashed(id));
}

/// A generic persist of a running card sends no window, so the launch stays
/// and a crash seen before it still lands.
#[tokio::test]
async fn a_crash_seen_before_a_running_cards_persist_still_lands() {
    let (rt, mut app) = test_runtime().await;
    let (id, window) = super::task_with_store_pointers(&rt, &mut app).await;
    store_moves_to(
        &rt,
        &mut app,
        id,
        models::TaskStatus::Running,
        models::SubStatus::Active,
    )
    .await;
    let seen = seen_by_tick(&mut app, id);
    let before = seen_in_store(&rt, id).await;
    let card = app.tasks().iter().find(|t| t.id == id).unwrap().clone();
    assert_eq!(card.tmux_window, Some(window));
    dispatch_one(
        &rt,
        &mut app,
        Command::Task(TaskCommand::Persist(
            crate::tui::commands::PersistFields::from_task(&card, models::ChangeActor::Operator),
        )),
    )
    .await;
    assert_eq!(
        seen_in_store(&rt, id).await,
        before,
        "a generic persist is no launch"
    );

    let cmds = app.update(Message::Task(
        crate::tui::messages::TaskMessage::WindowGone(id, seen),
    ));
    run_task_commands(&rt, &mut app, cmds).await;

    assert_eq!(
        rt.database.get_task(id).await.unwrap().unwrap().sub_status,
        models::SubStatus::Crashed
    );
}

/// The crash itself still lands on a task the store has running.
#[tokio::test]
async fn a_crash_on_a_running_task_marks_it_crashed_in_the_store() {
    let (rt, mut app) = test_runtime().await;
    let (id, window) = super::task_with_store_pointers(&rt, &mut app).await;
    let seen = seen_in_store(&rt, id).await;
    rt.db_write()
        .patch_task(
            id,
            &crate::store::TaskPatch::new()
                .status(models::TaskStatus::Running)
                .sub_status(models::SubStatus::Active),
            &models::ChangeActor::Operator,
        )
        .await
        .unwrap();
    stale_running_copy(&mut app, id, window);

    let cmds = app.update(Message::Task(
        crate::tui::messages::TaskMessage::WindowGone(id, seen),
    ));
    run_task_commands(&rt, &mut app, cmds).await;

    let stored = rt.database.get_task(id).await.unwrap().unwrap();
    assert_eq!(stored.status, models::TaskStatus::Running);
    assert_eq!(stored.sub_status, models::SubStatus::Crashed);
    assert_eq!(stored.tmux_window, None);
    assert!(app.is_crashed(id), "the board acts on the store's answer");
    // `tasks.allium: ActorOfAClientWrite`: the health check's write.
    let changes = rt.database.task_changes_of(&[id]).await;
    let crash = changes
        .iter()
        .find(|c| c.to.as_deref() == Some("crashed"))
        .expect("the crash is recorded");
    assert_eq!(
        crash.actor,
        models::ChangeActor::System(models::SystemComponent::Health)
    );
}

/// `tasks.allium: AReorderWritesOnlyItsOrder`: a Stop moved the task to review
/// and its window went, in the store; the board still reads it as running with
/// its window and reorders the card. The store keeps review and no window.
#[tokio::test]
async fn a_reorder_on_a_stale_running_copy_keeps_the_stores_review() {
    let (rt, mut app) = test_runtime().await;
    let (id, window) = super::task_with_store_pointers(&rt, &mut app).await;
    let other = seed(&rt, "Other", models::TaskStatus::Running).await;
    dispatch_one(&rt, &mut app, Command::Task(TaskCommand::RefreshFromDb)).await;
    rt.db_write()
        .patch_task(
            id,
            &crate::store::TaskPatch::new()
                .status(models::TaskStatus::Review)
                .sub_status(models::SubStatus::AwaitingReview)
                .tmux_window(None),
            &models::ChangeActor::Operator,
        )
        .await
        .unwrap();
    stale_running_copy(&mut app, id, window);
    let col = models::TaskStatus::Running.column_index() + 1;
    while app.selection().column() < col {
        app.update(Message::NavigateColumn(1));
    }
    assert_eq!(app.selection().column(), col);

    let cmds = app.update(Message::Task(
        crate::tui::messages::TaskMessage::ReorderItem(1),
    ));
    assert!(!cmds.is_empty(), "the reorder persists both cards");
    run_task_commands(&rt, &mut app, cmds).await;

    let stored = rt.database.get_task(id).await.unwrap().unwrap();
    assert_eq!(stored.status, models::TaskStatus::Review);
    assert_eq!(stored.sub_status, models::SubStatus::AwaitingReview);
    assert_eq!(stored.tmux_window, None);
    assert_eq!(
        rt.database
            .get_task(other.id)
            .await
            .unwrap()
            .unwrap()
            .status,
        models::TaskStatus::Running
    );
    assert!(app.error_popup().is_none(), "{:?}", app.error_popup());
}

/// A window gone under a task the board reads as review, which a merged PR
/// moved to done in the store: the release writes no status.
#[tokio::test]
async fn a_window_gone_on_a_stale_review_copy_keeps_the_stores_done() {
    let (rt, mut app) = test_runtime().await;
    let (id, window) = super::task_with_store_pointers(&rt, &mut app).await;
    let seen = seen_in_store(&rt, id).await;
    let mut stale = app.tasks()[0].clone();
    stale.status = models::TaskStatus::Review;
    stale.sub_status = models::SubStatus::AwaitingReview;
    stale.tmux_window = Some(window.clone());
    app.update(Message::Task(crate::tui::messages::TaskMessage::Updated(
        Box::new(stale),
    )));
    rt.db_write()
        .patch_task(
            id,
            &crate::store::TaskPatch::new()
                .status(models::TaskStatus::Done)
                .sub_status(models::SubStatus::None),
            &models::ChangeActor::Operator,
        )
        .await
        .unwrap();

    let cmds = app.update(Message::Task(
        crate::tui::messages::TaskMessage::WindowGone(id, seen),
    ));
    run_task_commands(&rt, &mut app, cmds).await;

    let stored = rt.database.get_task(id).await.unwrap().unwrap();
    assert_eq!(stored.status, models::TaskStatus::Done);
    assert_eq!(stored.tmux_window, None);
}

/// `sync.allium: AnIncompleteReadPrunesNothing`: a refresh read while the
/// rows are gone (a dropped connection) draws no cards but keeps the selection.
#[tokio::test]
async fn a_refresh_of_rows_not_all_in_keeps_the_selection() {
    let db = super::test_db().await;
    let (rt, mut app) = super::test_runtime_over(db.clone()).await;
    let a = seed(&rt, "A", models::TaskStatus::Backlog).await;
    dispatch_one(&rt, &mut app, Command::Task(TaskCommand::RefreshFromDb)).await;
    app.update(Message::Task(
        crate::tui::messages::TaskMessage::ToggleSelect(a.id),
    ));
    assert!(app.selected_tasks().contains(&a.id));

    db.lose_the_connection();
    dispatch_one(&rt, &mut app, Command::Task(TaskCommand::RefreshFromDb)).await;

    assert!(app.tasks().is_empty());
    assert!(app.selected_tasks().contains(&a.id));
}

/// `ExpireBackgroundWait` reaches the store and asks it to end the wait. A
/// task that is not waiting is left alone, and a refusal is not an error.
#[tokio::test]
async fn dispatch_expire_background_wait_reaches_the_store_and_leaves_a_running_task() {
    let (rt, mut app) = test_runtime().await;
    let a = seed(&rt, "A", models::TaskStatus::Running).await;

    let extra = dispatch_one(
        &rt,
        &mut app,
        Command::Task(TaskCommand::ExpireBackgroundWait { id: a.id }),
    )
    .await;

    assert!(extra.is_empty());
    assert_eq!(
        rt.database.get_task(a.id).await.unwrap().unwrap().status,
        models::TaskStatus::Running
    );
}

#[tokio::test]
async fn dispatch_epic_persist_delete_and_toggles_reach_the_db() {
    use crate::tui::commands::EpicCommand;
    let (rt, mut app) = test_runtime().await;
    let epic = rt
        .db_write()
        .create_epic("Toggled", "desc", None)
        .await
        .unwrap();

    dispatch_one(
        &rt,
        &mut app,
        Command::Epic(EpicCommand::Persist {
            id: epic.id,
            status: Some(models::TaskStatus::Review),
            sort_order: Some(3),
            completed_at: None,
        }),
    )
    .await;

    let stored = rt.database.get_epic(epic.id).await.unwrap().unwrap();
    assert_eq!(stored.status, models::TaskStatus::Review);
    assert_eq!(stored.sort_order, Some(3));

    // RefreshFromDb must make the App agree with the DB.
    dispatch_one(&rt, &mut app, Command::Epic(EpicCommand::RefreshFromDb)).await;
    assert!(app.epics().iter().any(|e| e.id == epic.id));

    dispatch_one(
        &rt,
        &mut app,
        Command::Epic(EpicCommand::Delete {
            pin: None,
            id: epic.id,
            teardowns: vec![],
        }),
    )
    .await;
    assert!(rt.database.get_epic(epic.id).await.unwrap().is_none());
}

#[tokio::test]
async fn dispatch_epic_reparent_moves_the_child() {
    use crate::tui::commands::EpicCommand;
    let (rt, mut app) = test_runtime().await;
    let parent = rt.db_write().create_epic("Parent", "", None).await.unwrap();
    let child = rt.db_write().create_epic("Child", "", None).await.unwrap();

    dispatch_one(
        &rt,
        &mut app,
        Command::Epic(EpicCommand::Reparent {
            id: child.id,
            new_parent: Some(parent.id),
        }),
    )
    .await;

    let stored = rt.database.get_epic(child.id).await.unwrap().unwrap();
    assert_eq!(stored.parent_epic_id, Some(parent.id));
}

#[tokio::test]
async fn dispatch_repo_filter_delete_repo_path_forgets_the_path() {
    use crate::tui::commands::RepoFilterCommand;
    let (rt, mut app) = test_runtime().await;
    dispatch_one(
        &rt,
        &mut app,
        Command::Settings(SettingsCommand::SaveRepoPath("/doomed".into())),
    )
    .await;

    dispatch_one(
        &rt,
        &mut app,
        Command::RepoFilter(RepoFilterCommand::DeleteRepoPath("/doomed".into())),
    )
    .await;

    assert!(
        !rt.database
            .list_repo_paths()
            .await
            .contains(&"/doomed".to_string()),
        "the path should no longer be known"
    );
}

/// `people.allium: SetOwnNameFromBoard`: the command sets the caller's own
/// name through the people service, and says so on the status line.
#[tokio::test]
async fn setting_a_display_name_saves_it_and_reports_it() {
    let db = test_db().await;
    let (rt, mut app) = test_runtime_over(db.clone()).await;

    dispatch_one(
        &rt,
        &mut app,
        Command::People(crate::tui::commands::PeopleCommand::SetDisplayName(
            "Alice".into(),
        )),
    )
    .await;

    assert_eq!(db.shown_name_of(crate::store::MEMORY_USER_ID), "Alice");
    assert_eq!(app.status_message(), Some("Display name set to Alice"));
}

/// SaveKeyEdits: the editor's staged edits are written as keybinding_set
/// writes them, and the editor's staging is cleared.
#[tokio::test]
async fn dispatch_save_key_overrides_writes_the_file_and_clears_the_staging() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    let press = |app: &mut crate::tui::App, code: KeyCode| {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE))
    };
    let (rt, mut app) = test_runtime().await;
    let dir = tempfile::tempdir().unwrap();
    app.install_key_table(&crate::keybindings::load_key_table(
        dir.path(),
        crate::keybindings::KeyTableReader::Board,
    ));
    app.update(crate::tui::Message::System(
        crate::tui::messages::SystemMessage::ToggleHelp,
    ));
    press(&mut app, KeyCode::Char('e'));
    press(&mut app, KeyCode::Char('/'));
    for c in "navigate_row_last".chars() {
        press(&mut app, KeyCode::Char(c));
    }
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Enter);
    app.handle_key(KeyEvent::new(KeyCode::Char('V'), KeyModifiers::SHIFT));
    let save = press(&mut app, KeyCode::Char('w'))
        .into_iter()
        .find(|c| {
            matches!(
                c,
                Command::Settings(SettingsCommand::SaveKeyOverrides { .. })
            )
        })
        .expect("w saves the staged edit");

    dispatch_one(&rt, &mut app, save).await;

    let file = dir.path().join(crate::keybindings::KEY_OVERRIDE_FILE_NAME);
    let written: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(
        written,
        serde_json::json!([{"namespace": "board.normal", "action": "navigate_row_last", "keys": ["V", "G"]}])
    );
    assert!(
        !press(&mut app, KeyCode::Char('w'))
            .iter()
            .any(|c| matches!(c, Command::Settings(_))),
        "nothing is staged after the save"
    );
}

// obligation: surface-provides.OrchestratorInEpicView
// obligation: rule-success.SwitchOrchestratorOn
// obligation: rule-success.SwitchOrchestratorOff
#[tokio::test]
async fn toggle_orchestrator_confirms_each_direction_before_changing_the_store() {
    use crate::tui::{messages::EpicMessage, Message};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    let (rt, mut app) = test_runtime().await;
    let epic = rt
        .db_write()
        .create_epic("Payments", "", None)
        .await
        .unwrap();
    rt.exec_refresh_epics_from_db(&mut app).await;
    app.update(Message::Epic(EpicMessage::Enter(epic.id)));
    let press = |app: &mut App, c| {
        app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE))
            .into_iter()
            .filter(|cmd| matches!(cmd, Command::Epic(_)))
            .collect::<Vec<_>>()
    };

    for (verb, answer, expected_on) in [
        ("Start", 'n', false),
        ("Start", 'y', true),
        ("Stop", 'n', true),
        ("Stop", 'y', false),
    ] {
        assert!(press(&mut app, 'o').is_empty());
        let prompt = app.status_message().unwrap_or_default();
        assert!(
            prompt.starts_with(verb) && prompt.contains("[y/n]"),
            "{prompt}"
        );
        let cmds = press(&mut app, answer);
        assert_eq!(cmds.len(), usize::from(answer == 'y'));
        for cmd in cmds {
            dispatch_one(&rt, &mut app, cmd).await;
        }
        let board = rt.board_reads.orchestration_board().await;
        assert_eq!(board.orchestration_of(epic.id).is_some(), expected_on);
        app.update(Message::Epic(EpicMessage::OrchestrationRefreshed(
            Box::new(board),
        )));
    }
}

async fn press_inbox(rt: &TuiRuntime, app: &mut App) {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    for cmd in app.handle_key(KeyEvent::new(KeyCode::Char('I'), KeyModifiers::SHIFT)) {
        dispatch_one(rt, app, cmd).await;
    }
}

#[tokio::test]
async fn inbox_key_reports_an_open_refused_before_the_first_tick() {
    let (rt, mut app) = test_runtime().await;
    press_inbox(&rt, &mut app).await;
    assert!(app
        .error_popup()
        .is_some_and(|e| e.contains("no board orchestrator yet")));
}

// obligation: rule-success.JumpToInbox
#[tokio::test]
async fn inbox_key_starts_the_session_and_targets_its_decisions_pane_even_without_items() {
    let tmp = tempfile::tempdir().unwrap();
    let db = test_db().await;
    let runner = Arc::new(MockProcessRunner::new(vec![
        // Launch checks, window, owner, hide, companion split and marker.
        MockProcessRunner::ok_with_stdout(b""),
        MockProcessRunner::ok_with_stdout(b""),
        MockProcessRunner::ok(),
        MockProcessRunner::ok(),
        MockProcessRunner::ok(),
        MockProcessRunner::ok_with_stdout(b"%20\n"),
        MockProcessRunner::ok(),
        // I finds the marked companion, selects its pane and its window.
        MockProcessRunner::ok_with_stdout(b"%1 \t\tboard-orchestrator\n%20 agent_tree\t\t\n"),
        MockProcessRunner::ok(),
        MockProcessRunner::ok(),
    ]));
    let host = orchestrator_runner::OrchestratorRunner::new(
        db.clone(),
        runner.clone(),
        tmp.path().join("data"),
        crate::dispatch::tests::claude_json_with_dispatch_entry(tmp.path()),
        tmp.path().join("sessions"),
        tmp.path().join("rules"),
    );
    let (tx, _rx) = mpsc::unbounded_channel();
    let mut rt = make_runtime(db, tx, runner.clone()).await;
    rt.orchestrator_opener = host.opener();
    let mut app = App::new(vec![]);
    host.tick().await;
    press_inbox(&rt, &mut app).await;
    host.tick().await;
    let row = rt.database.board_orchestrator().await.unwrap().unwrap();
    assert!(row.is_live() && row.operator_opened);
    let focus = &rt.orchestrator_opener.decisions;
    assert!(
        focus.for_pane(None, Some("%20")).is_some(),
        "{:?}",
        runner.flattened_calls()
    );
    assert!(focus.for_pane(None, Some("%1")).is_none());
}
