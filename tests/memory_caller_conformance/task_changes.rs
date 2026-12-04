use super::*;

/// The task's changes as (field, from, to, actor), oldest first: the id and
/// the time are each store's own.
fn changes_of(rows: &SharedRows, task: TaskId) -> Vec<(String, String, String, String)> {
    let mut all: Vec<bindings::TaskChange> = rows
        .task_changes()
        .into_iter()
        .filter(|c| c.task_id == task.0)
        .collect();
    all.sort_by_key(|c| c.id);
    all.into_iter()
        .map(|c| (c.field, c.from_value, c.to_value, c.actor))
        .collect()
}

/// `tasks.allium: TaskWriteRecordsItsChange`, `TaskChangesGoWithTheTask`.
/// The in-memory caller records a create, a status move, a ready mark and its
/// clear with the actor each call names, refuses an actor no client may name
/// and an orchestrator actor naming no orchestrator in the store's words, and drops the changes with the task, as the module
/// does.
#[test]
fn memory_caller_records_task_changes_like_the_real_module() {
    if !spacetime_available_or_skip() {
        return;
    }

    let instance = Instance::published("memory-caller-task-changes");

    let rows_real = Arc::new(SharedRows::new());
    let rows_mem = Arc::new(SharedRows::new());
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);

    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    runtime.block_on(async move {
        let connector = Arc::new(SpacetimeSdkConnector::new(
            instance.database(),
            rows_real.clone(),
        ));
        let accepted = connector
            .connect(&instance.host(), None)
            .await
            .unwrap_or_else(|e| panic!("connect: {e}"));
        let mem = MemoryReducerCaller::new(rows_mem.clone(), clock)
            .with_sender(accepted.identity.clone())
            .with_identity_rules();
        connector
            .subscribe(&SubscriptionRequest::new(
                accepted.identity.clone(),
                "host-a",
            ))
            .await
            .unwrap_or_else(|e| panic!("subscribe: {e}"));
        let real = SdkReducerCaller::new(connector, Arc::new(SettledIdentity::default()));
        register_profiles(&real, &mem, &accepted.identity).await;
        let identity = accepted.identity.clone();

        let mut woken = rows_real.changed();
        macro_rules! wait_for {
            ($cond:expr) => {
                tokio::time::timeout(Duration::from_secs(10), async {
                    while !$cond {
                        woken.changed().await.expect("subscription must deliver");
                    }
                })
                .await
                .unwrap_or_else(|_| panic!("real store never reached the expected state"))
            };
        }

        for caller in [&real as &dyn ReducerCaller, &mem as &dyn ReducerCaller] {
            caller
                .register_host("host-a".into(), String::new(), identity.clone())
                .await
                .unwrap()
                .applied()
                .unwrap();
        }
        let row = bindings::Task {
            created_by: identity.clone(),
            owner: identity.clone(),
            ..blank_task_in_epic(0)
        };
        let task = real
            .create_task(row.clone(), "agent:ismail4".to_string())
            .await
            .unwrap();
        mem.align_next_task_id(task.0);
        assert_eq!(
            task,
            mem.create_task(row, "agent:ismail4".to_string())
                .await
                .unwrap()
        );

        let review = bindings::TaskPatch {
            status: Some("review".into()),
            ..blank_task_patch()
        };
        for caller in [&real as &dyn ReducerCaller, &mem as &dyn ReducerCaller] {
            let refused = caller
                .patch_task(task, review.clone(), "somebody".to_string())
                .await
                .unwrap();
            assert!(
                matches!(&refused, ReducerOutcome::Refused(why) if why.contains("not a change actor")),
                "{refused:?}"
            );
        }
        // tasks.allium: ActorNamesAHeldOrchestrator.
        for caller in [&real as &dyn ReducerCaller, &mem as &dyn ReducerCaller] {
            assert_eq!(
                caller
                    .patch_task(task, review.clone(), "orchestrator:maja2".to_string())
                    .await
                    .unwrap(),
                ReducerOutcome::Refused("no orchestrator is named maja2".into())
            );
        }
        for caller in [&real as &dyn ReducerCaller, &mem as &dyn ReducerCaller] {
            caller
                .patch_task(task, review.clone(), "session".to_string())
                .await
                .unwrap()
                .applied()
                .unwrap();
        }
        let backlog = bindings::TaskPatch {
            status: Some("backlog".into()),
            ..blank_task_patch()
        };
        for caller in [&real as &dyn ReducerCaller, &mem as &dyn ReducerCaller] {
            caller
                .patch_task(task, backlog.clone(), "operator".to_string())
                .await
                .unwrap()
                .applied()
                .unwrap();
            caller
                .mark_task_ready(task, "operator".into(), String::new())
                .await
                .unwrap()
                .applied()
                .unwrap();
            caller
                .clear_ready_mark(task, "session".to_string())
                .await
                .unwrap()
                .applied()
                .unwrap();
        }

        let expected = changes_of(&rows_mem, task);
        assert!(
            expected.contains(&(
                "status".into(),
                "backlog".into(),
                "review".into(),
                "session".into()
            )),
            "{expected:?}"
        );
        assert_eq!(expected.first().map(|c| c.3.as_str()), Some("agent:ismail4"));
        wait_for!(changes_of(&rows_real, task) == expected);

        // core.allium: TaskChangesKeepTheNewest.
        for caller in [&real as &dyn ReducerCaller, &mem as &dyn ReducerCaller] {
            for _ in 0..dispatch_spacetime_module::TASK_CHANGES_KEPT / 2 + 1 {
                caller
                    .mark_task_ready(task, "operator".into(), String::new())
                    .await
                    .unwrap()
                    .applied()
                    .unwrap();
                caller
                    .clear_ready_mark(task, "session".to_string())
                    .await
                    .unwrap()
                    .applied()
                    .unwrap();
            }
        }
        let kept = changes_of(&rows_mem, task);
        assert_eq!(kept.len(), dispatch_spacetime_module::TASK_CHANGES_KEPT + 1);
        assert_eq!(kept[0].0, "created");
        wait_for!(changes_of(&rows_real, task) == kept);

        // A failed start: the claim names its caller, the reactor's release
        // names the reactor. A close names its caller.
        let second = bindings::Task {
            created_by: identity.clone(),
            owner: identity.clone(),
            ..blank_task_in_epic(0)
        };
        let started = real
            .create_task(second.clone(), "operator".to_string())
            .await
            .unwrap();
        mem.align_next_task_id(started.0);
        assert_eq!(
            started,
            mem.create_task(second, "operator".to_string())
                .await
                .unwrap()
        );
        for caller in [&real as &dyn ReducerCaller, &mem as &dyn ReducerCaller] {
            let ids = match caller
                .request_dispatch(
                    started,
                    "host-a".into(),
                    "mcp".into(),
                    String::new(),
                    "agent:ismail4".to_string(),
                )
                .await
                .unwrap()
            {
                ReducerOutcome::Applied(ids) => ids,
                refused => panic!("the start was refused: {refused:?}"),
            };
            let request = dispatch_tui::models::DispatchRequestId(ids[0]);
            caller
                .claim_dispatch_request(request, "host-a".into())
                .await
                .unwrap()
                .applied()
                .unwrap();
            caller
                .report_dispatch_failed(request, "host-a".into(), "no worktree".into())
                .await
                .unwrap()
                .applied()
                .unwrap();
            caller
                .close_task(started, "host-a".into(), "session".to_string())
                .await
                .unwrap()
                .applied()
                .unwrap();
        }
        let expected = changes_of(&rows_mem, started);
        for change in [
            ("status", "backlog", "running", "agent:ismail4"),
            ("status", "running", "backlog", "system:reactor"),
            ("status", "backlog", "done", "session"),
        ] {
            let change = (
                change.0.to_string(),
                change.1.to_string(),
                change.2.to_string(),
                change.3.to_string(),
            );
            assert!(expected.contains(&change), "{change:?} in {expected:?}");
        }
        wait_for!(changes_of(&rows_real, started) == expected);

        let done = bindings::TaskPatch {
            status: Some("done".into()),
            ..blank_task_patch()
        };
        for caller in [&real as &dyn ReducerCaller, &mem as &dyn ReducerCaller] {
            caller
                .patch_task(task, done.clone(), "operator".to_string())
                .await
                .unwrap()
                .applied()
                .unwrap();
        }
        wait_for!(rows_real.task(task).is_some_and(|t| t.status == TaskStatus::Done));
        for caller in [&real as &dyn ReducerCaller, &mem as &dyn ReducerCaller] {
            caller.delete_task(task).await.unwrap().applied().unwrap();
        }
        assert!(changes_of(&rows_mem, task).is_empty());
        wait_for!(changes_of(&rows_real, task).is_empty());
    });
}

/// The task's changes as `changes_of` reads them, with an agent actor cut to
/// its kind: each side names its own agents.
fn changes_by_kind(rows: &SharedRows, task: TaskId) -> Vec<(String, String, String, String)> {
    changes_of(rows, task)
        .into_iter()
        .map(|(field, from, to, actor)| {
            let actor = if actor.starts_with("agent:") {
                "agent:".to_string()
            } else {
                actor
            };
            (field, from, to, actor)
        })
        .collect()
}

/// `tasks.allium: ActorOfAStoreWrite`: the writes the store makes on its own
/// name the same actor on both sides: a hook names the task's agent, a batch
/// names its caller, a PR report the PR poller and a phoenix respawn the
/// schedule.
#[test]
fn memory_caller_names_the_store_writers_like_the_real_module() {
    if !spacetime_available_or_skip() {
        return;
    }

    let instance = Instance::published("memory-caller-store-writers");

    let rows_real = Arc::new(SharedRows::new());
    let rows_mem = Arc::new(SharedRows::new());
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);

    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    runtime.block_on(async move {
        let connector = Arc::new(SpacetimeSdkConnector::new(
            instance.database(),
            rows_real.clone(),
        ));
        let accepted = connector
            .connect(&instance.host(), None)
            .await
            .unwrap_or_else(|e| panic!("connect: {e}"));
        let mem = MemoryReducerCaller::new(rows_mem.clone(), clock)
            .with_sender(accepted.identity.clone())
            .with_identity_rules();
        connector
            .subscribe(&SubscriptionRequest::new(
                accepted.identity.clone(),
                "host-a",
            ))
            .await
            .unwrap_or_else(|e| panic!("subscribe: {e}"));
        let real = SdkReducerCaller::new(connector, Arc::new(SettledIdentity::default()));
        register_profiles(&real, &mem, &accepted.identity).await;
        let identity = accepted.identity.clone();

        let mut woken = rows_real.changed();
        macro_rules! wait_for {
            ($cond:expr) => {
                tokio::time::timeout(Duration::from_secs(10), async {
                    while !$cond {
                        woken.changed().await.expect("subscription must deliver");
                    }
                })
                .await
                .unwrap_or_else(|_| panic!("real store never reached the expected state"))
            };
        }

        for caller in [&real as &dyn ReducerCaller, &mem as &dyn ReducerCaller] {
            caller
                .register_host("host-a".into(), String::new(), identity.clone())
                .await
                .unwrap()
                .applied()
                .unwrap();
        }
        let task = create_task_both(
            &real,
            &mem,
            &rows_real,
            &rows_mem,
            bindings::Task {
                created_by: identity.clone(),
                owner: identity.clone(),
                url: "https://github.com/o/r/pull/1".into(),
                url_type: "pr".into(),
                ..blank_task_in_epic(0)
            },
        )
        .await;
        let review = bindings::TaskPatch {
            status: Some("review".into()),
            ..blank_task_patch()
        };
        for caller in [&real as &dyn ReducerCaller, &mem as &dyn ReducerCaller] {
            let ids = match caller
                .request_dispatch(
                    task,
                    "host-a".into(),
                    "mcp".into(),
                    String::new(),
                    "operator".to_string(),
                )
                .await
                .unwrap()
            {
                ReducerOutcome::Applied(ids) => ids,
                refused => panic!("the start was refused: {refused:?}"),
            };
            let request = dispatch_tui::models::DispatchRequestId(ids[0]);
            caller
                .claim_dispatch_request(request, "host-a".into())
                .await
                .unwrap()
                .applied()
                .unwrap();
            assert!(caller
                .report_dispatch_provisioned(
                    request,
                    "host-a".into(),
                    "/repo/.worktrees/w".into(),
                    "task-w".into(),
                    false,
                )
                .await
                .unwrap()
                .won());
            caller
                .record_notification(
                    task,
                    NotificationWrite::Raise,
                    "2026-01-01T00:00:02Z".parse().unwrap(),
                )
                .await
                .unwrap()
                .applied()
                .unwrap();
            caller
                .batch_patch_sub_status(
                    vec![(task, dispatch_tui::models::SubStatus::Active)],
                    "system:health".to_string(),
                )
                .await
                .unwrap()
                .applied()
                .unwrap();
            caller
                .patch_task(task, review.clone(), "operator".to_string())
                .await
                .unwrap()
                .applied()
                .unwrap();
            caller
                .report_pr_status(task, "host-a".into(), "MERGED".into(), String::new())
                .await
                .unwrap()
                .applied()
                .unwrap();
        }
        let expected = changes_by_kind(&rows_mem, task);
        for change in [
            ("sub_status", "active", "needs_input", "agent:"),
            ("sub_status", "needs_input", "active", "system:health"),
            ("status", "review", "done", "system:pr_poller"),
        ] {
            let change = (
                change.0.to_string(),
                change.1.to_string(),
                change.2.to_string(),
                change.3.to_string(),
            );
            assert!(expected.contains(&change), "{change:?} in {expected:?}");
        }
        wait_for!(changes_by_kind(&rows_real, task) == expected);

        // A phoenix task's successor is created by the schedule.
        let phoenix = create_task_both(
            &real,
            &mem,
            &rows_real,
            &rows_mem,
            bindings::Task {
                created_by: identity.clone(),
                owner: identity.clone(),
                title: "recurring".into(),
                phoenix: true,
                ..blank_task_in_epic(0)
            },
        )
        .await;
        let done = bindings::TaskPatch {
            status: Some("done".into()),
            ..blank_task_patch()
        };
        for caller in [&real as &dyn ReducerCaller, &mem as &dyn ReducerCaller] {
            caller
                .patch_task(phoenix, done.clone(), "operator".to_string())
                .await
                .unwrap()
                .applied()
                .unwrap();
        }
        let successor = |rows: &SharedRows| {
            rows.tasks()
                .into_iter()
                .find(|t| t.title == "recurring" && t.id != phoenix)
                .map(|t| t.id)
        };
        wait_for!(successor(&rows_real).is_some());
        let created = |rows: &SharedRows| {
            successor(rows)
                .map(|id| changes_by_kind(rows, id))
                .unwrap_or_default()
        };
        assert_eq!(
            created(&rows_mem),
            vec![(
                "created".to_string(),
                String::new(),
                "backlog".to_string(),
                "system:schedule".to_string()
            )]
        );
        wait_for!(created(&rows_real) == created(&rows_mem));
    });
}
