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
