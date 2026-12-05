use super::*;

/// Event-loop: spawn_refresh_from_db sends board data via msg_tx
mod spawn_refresh_from_db_via_msg_tx {
    use super::*;

    #[tokio::test]
    async fn spawn_refresh_from_db_sends_task_refresh_via_msg_tx() {
        let db = test_db().await;
        // Create a task so the refresh has something to send.
        db.create_task(
            crate::store::CreateTaskRequest {
                description: "desc",
                ..crate::store::CreateTaskRequest::fixture("test task", "/repo")
            },
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let runner: Arc<dyn ProcessRunner> = Arc::new(MockProcessRunner::new(vec![]));
        let rt = make_runtime(db.clone(), tx, runner).await;

        rt.spawn_refresh_from_db().await.unwrap();

        // A board read opens by saying whether its rows are all in.
        assert!(matches!(
            tokio::time::timeout(TEST_TIMEOUT, rx.recv())
                .await
                .unwrap()
                .unwrap(),
            Message::System(crate::tui::messages::SystemMessage::BoardRowsComplete(true))
        ));
        // Then the task Refresh.
        let msg = tokio::time::timeout(TEST_TIMEOUT, rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(
            matches!(
                &msg,
                Message::Task(crate::tui::messages::TaskMessage::Refresh(tasks)) if !tasks.is_empty()
            ),
            "Expected Task::Refresh with tasks, got: {msg:?}"
        );
    }
}

mod spawn_refresh_task {
    use super::*;

    #[tokio::test]
    async fn spawn_refresh_task_sends_updated_task_via_msg_tx() {
        let db = test_db().await;
        let (tx, mut rx) = mpsc::unbounded_channel();
        let runner: Arc<dyn ProcessRunner> = Arc::new(MockProcessRunner::new(vec![]));
        let rt = make_runtime(db.clone(), tx, runner).await;
        let tasks = db.list_all().await;
        let mut app = App::new(tasks);
        rt.exec_insert_task(
            &mut app,
            tui::TaskDraft {
                title: "Refresh Me".into(),
                description: "Desc".into(),
                repo_path: "/repo".into(),
                ..Default::default()
            },
            None,
        )
        .await;
        let id = app.tasks()[0].id;
        rt.db_write()
            .patch_task(
                id,
                &store::TaskPatch::new()
                    .status(models::TaskStatus::Running)
                    .sub_status(models::SubStatus::Active),
                &crate::models::ChangeActor::Operator,
            )
            .await
            .unwrap();

        rt.spawn_refresh_task(id).await.unwrap();

        // Drain messages to find the Updated one.
        let msg = tokio::time::timeout(TEST_TIMEOUT, rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(
            matches!(
                &msg,
                Message::Task(crate::tui::messages::TaskMessage::Updated(t)) if t.status == models::TaskStatus::Running
            ),
            "Expected Updated with Running status, got: {msg:?}"
        );
    }

    #[tokio::test]
    async fn spawn_refresh_task_falls_back_when_task_gone() {
        let db = test_db().await;
        let (tx, mut rx) = mpsc::unbounded_channel();
        let runner: Arc<dyn ProcessRunner> = Arc::new(MockProcessRunner::new(vec![]));
        let rt = make_runtime(db.clone(), tx, runner).await;
        let tasks = db.list_all().await;
        let mut app = App::new(tasks);
        rt.exec_insert_task(
            &mut app,
            tui::TaskDraft {
                title: "Gone Task".into(),
                description: "Desc".into(),
                repo_path: "/repo".into(),
                ..Default::default()
            },
            None,
        )
        .await;
        let id = app.tasks()[0].id;
        // The store only deletes a finished task.
        rt.db_write()
            .patch_task(
                id,
                &store::TaskPatch::new().status(models::TaskStatus::Done),
                &crate::models::ChangeActor::Operator,
            )
            .await
            .unwrap();
        rt.db_write().delete_task(id).await.unwrap();

        rt.spawn_refresh_task(id).await.unwrap();

        // A board read opens by saying whether its rows are all in.
        assert!(matches!(
            tokio::time::timeout(TEST_TIMEOUT, rx.recv())
                .await
                .unwrap()
                .unwrap(),
            Message::System(crate::tui::messages::SystemMessage::BoardRowsComplete(true))
        ));
        // The fallback sends a Refresh message with an empty list.
        let msg = tokio::time::timeout(TEST_TIMEOUT, rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(
            matches!(
                &msg,
                Message::Task(crate::tui::messages::TaskMessage::Refresh(tasks)) if tasks.is_empty()
            ),
            "Expected empty Refresh fallback, got: {msg:?}"
        );
    }
}

mod spawn_refresh_epic {
    use super::*;

    #[tokio::test]
    async fn spawn_refresh_epic_sends_updated_epic_via_msg_tx() {
        let db = test_db().await;
        let (tx, mut rx) = mpsc::unbounded_channel();
        let runner: Arc<dyn ProcessRunner> = Arc::new(MockProcessRunner::new(vec![]));
        let rt = make_runtime(db.clone(), tx, runner).await;
        let epic = db.create_epic("Epic", "desc", None).await.unwrap();
        db.patch_epic(
            epic.id,
            &store::EpicPatch::new().status(models::TaskStatus::Running),
        )
        .await
        .unwrap();

        rt.spawn_refresh_epic(epic.id).await.unwrap();

        let msg = tokio::time::timeout(TEST_TIMEOUT, rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(
            matches!(
                &msg,
                Message::Epic(crate::tui::messages::EpicMessage::Updated(e)) if e.status == models::TaskStatus::Running
            ),
            "Expected Updated epic with Running status, got: {msg:?}"
        );
    }

    #[tokio::test]
    async fn spawn_refresh_epic_falls_back_when_epic_gone() {
        let db = test_db().await;
        let (tx, mut rx) = mpsc::unbounded_channel();
        let runner: Arc<dyn ProcessRunner> = Arc::new(MockProcessRunner::new(vec![]));
        let rt = make_runtime(db.clone(), tx, runner).await;
        let epic = db.create_epic("Gone Epic", "desc", None).await.unwrap();
        db.delete_epic(epic.id).await.unwrap();

        rt.spawn_refresh_epic(epic.id).await.unwrap();

        // A board read opens by saying whether its rows are all in.
        assert!(matches!(
            tokio::time::timeout(TEST_TIMEOUT, rx.recv())
                .await
                .unwrap()
                .unwrap(),
            Message::System(crate::tui::messages::SystemMessage::BoardRowsComplete(true))
        ));
        let msg = tokio::time::timeout(TEST_TIMEOUT, rx.recv())
            .await
            .unwrap()
            .unwrap();
        // Fallback sends a full Refresh (tasks list, may be empty).
        assert!(
            matches!(
                msg,
                Message::Task(crate::tui::messages::TaskMessage::Refresh(_))
            ),
            "Expected Task::Refresh fallback, got: {msg:?}"
        );
    }

    #[tokio::test]
    async fn spawn_refresh_epic_also_sends_epic_tasks_via_msg_tx() {
        let db = test_db().await;
        let (tx, mut rx) = mpsc::unbounded_channel();
        let runner: Arc<dyn ProcessRunner> = Arc::new(MockProcessRunner::new(vec![]));
        let rt = make_runtime(db.clone(), tx, runner).await;
        let epic = db.create_epic("Feed Epic", "desc", None).await.unwrap();
        db.create_task(
            crate::store::CreateTaskRequest {
                description: "from feed",
                epic_id: Some(epic.id),
                ..crate::store::CreateTaskRequest::fixture("Feed Task", "/repo")
            },
            &crate::models::ChangeActor::Operator,
        )
        .await
        .unwrap();

        rt.spawn_refresh_epic(epic.id).await.unwrap();

        // First message: EpicMessage::Updated
        let msg1 = tokio::time::timeout(TEST_TIMEOUT, rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(
            matches!(
                msg1,
                Message::Epic(crate::tui::messages::EpicMessage::Updated(_))
            ),
            "Expected Epic::Updated first, got: {msg1:?}"
        );
        // Second message: TaskMessage::Updated for the linked task
        let msg2 = tokio::time::timeout(TEST_TIMEOUT, rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(
            matches!(
                &msg2,
                Message::Task(crate::tui::messages::TaskMessage::Updated(t)) if t.title == "Feed Task"
            ),
            "Expected Task::Updated with 'Feed Task', got: {msg2:?}"
        );
    }
}

/// `sync.allium: board_rows_complete`: the epic-only refresh carries whether
/// its rows were complete, so an epic read during an outage prunes no
/// selection.
mod epic_refresh_carries_completeness {
    use super::*;

    #[tokio::test]
    async fn an_epic_refresh_during_an_outage_keeps_the_selection() {
        let db = test_db().await;
        let epic = db.create_epic("E", "", None).await.unwrap();
        let (tx, _rx) = mpsc::unbounded_channel();
        let runner: Arc<dyn ProcessRunner> = Arc::new(MockProcessRunner::new(vec![]));
        let rt = make_runtime(db.clone(), tx, runner).await;
        let mut app = App::new(vec![]);
        rt.exec_refresh_epics_from_db(&mut app).await;
        app.update(Message::Epic(
            crate::tui::messages::EpicMessage::ToggleSelect(epic.id),
        ));
        assert!(app.selected_epics().contains(&epic.id));

        db.lose_the_connection();
        rt.exec_refresh_epics_from_db(&mut app).await;

        assert!(
            app.selected_epics().contains(&epic.id),
            "an absent epic is not a deleted one while the rows are incomplete"
        );
    }

    /// The epic-only read does not vouch for the task list the other prunes
    /// judge against: after an incomplete full read, a complete epic read
    /// leaves the board's rows marked incomplete until the next full read.
    #[tokio::test]
    async fn a_complete_epic_refresh_does_not_mark_the_board_complete() {
        let db = test_db().await;
        db.create_epic("E", "", None).await.unwrap();
        let (tx, _rx) = mpsc::unbounded_channel();
        let runner: Arc<dyn ProcessRunner> = Arc::new(MockProcessRunner::new(vec![]));
        let rt = make_runtime(db.clone(), tx, runner).await;
        let mut app = App::new(vec![]);
        let gone = crate::models::EpicId(999);
        app.update(Message::Epic(
            crate::tui::messages::EpicMessage::ToggleSelect(gone),
        ));
        app.update(Message::System(
            crate::tui::messages::SystemMessage::BoardRowsComplete(false),
        ));

        rt.exec_refresh_epics_from_db(&mut app).await;

        assert!(
            app.selected_epics().contains(&gone),
            "nothing is pruned until a full read says the rows are complete"
        );
    }

    /// A reconnect in the middle of a read: the rows were complete before
    /// and after, but under another subscription, so the read is not.
    #[tokio::test]
    async fn a_read_across_a_reseed_is_not_complete() {
        let db = test_db().await;
        let (_, complete) = crate::runtime::TuiRuntime::read_whole(&*db, async {
            let held = db.lose_the_connection();
            db.finish_the_reseed(&held);
        })
        .await;
        assert!(!complete);

        let (_, complete) = crate::runtime::TuiRuntime::read_whole(&*db, async {}).await;
        assert!(complete);
    }
}
