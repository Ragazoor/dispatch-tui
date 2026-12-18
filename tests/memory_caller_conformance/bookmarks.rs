use super::*;

/// `tasks.allium: SetBookmark` and `BookmarkEndsWithTheTaskFinishing`. The
/// in-memory caller sets, repeats and clears a bookmark, refuses a Done or
/// missing task in the store's words, and ends the bookmark when a merged PR
/// moves the task to Done (a write path other than `patch_task`), refuse
/// another person's bookmark, and write fields and bookmark of `update_task`
/// as one change — with the same outcome and the same rows on both sides.
#[test]
fn memory_caller_keeps_bookmarks_like_the_real_module() {
    if !spacetime_available_or_skip() {
        return;
    }

    let instance = Instance::published("memory-caller-bookmarks");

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
            .subscribe()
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

        let row = bindings::Task {
            created_by: identity.clone(),
            owner: identity.clone(),
            status: "review".into(),
            sub_status: "awaiting_review".into(),
            url: "https://github.com/acme/repo/pull/7".into(),
            url_type: "pr".into(),
            ..blank_task_in_epic(0)
        };
        let task = real
            .create_task(row.clone(), "operator".to_string())
            .await
            .unwrap();
        mem.align_next_task_id(task.0);
        assert_eq!(
            task,
            mem.create_task(row, "operator".to_string()).await.unwrap()
        );
        wait_for!(rows_real.task(task).is_some());

        // Both sides, one call, one outcome.
        let set = |id: TaskId, on: bool| {
            let real = &real;
            let mem = &mem;
            let identity = identity.clone();
            async move {
                let r = real.set_bookmark(identity.clone(), id, on).await.unwrap();
                let m = mem.set_bookmark(identity, id, on).await.unwrap();
                match (r, m) {
                    (ReducerOutcome::Applied(_), ReducerOutcome::Applied(_)) => None,
                    (ReducerOutcome::Refused(r), ReducerOutcome::Refused(m)) => {
                        assert_eq!(r, m, "both sides must refuse in the same words");
                        Some(r)
                    }
                    other => panic!("the two sides disagree: {other:?}"),
                }
            }
        };

        assert_eq!(set(task, true).await, None);
        assert_eq!(set(task, true).await, None, "setting twice is not an error");
        assert_eq!(rows_mem.bookmarked_task_ids(), vec![task]);
        wait_for!(rows_real.bookmarked_task_ids() == vec![task]);

        assert_eq!(set(task, false).await, None);
        assert!(rows_mem.bookmarked_task_ids().is_empty());
        wait_for!(rows_real.bookmarked_task_ids().is_empty());

        assert!(set(TaskId(9_999_999), true).await.is_some(), "missing task");

        // A merged PR moves the task to Done outside patch_task: the bookmark
        // still ends.
        assert_eq!(set(task, true).await, None);
        wait_for!(rows_real.bookmarked_task_ids() == vec![task]);
        for caller in [&real as &dyn ReducerCaller, &mem as &dyn ReducerCaller] {
            caller
                .report_pr_status(task, "MERGED".into(), String::new(), String::new())
                .await
                .unwrap()
                .applied()
                .unwrap();
        }
        assert_eq!(
            rows_mem.task(task).map(|t| t.status.as_str().to_string()),
            Some("done".to_string())
        );
        assert!(rows_mem.bookmarked_task_ids().is_empty());
        wait_for!(rows_real.bookmarked_task_ids().is_empty());

        let refused = set(task, true).await.expect("a done task is refused");
        assert_eq!(refusal_id::<TaskId>(&refused), task);
        assert!(refused.contains("done"), "{refused}");
        assert_eq!(set(task, false).await, None, "removing is never refused");

        // A second subscriber owns a separate bookmark on this task.
        let live = {
            let row = bindings::Task {
                created_by: identity.clone(),
                owner: identity.clone(),
                title: "before".into(),
                ..blank_task_in_epic(0)
            };
            let id = real
                .create_task(row.clone(), "operator".to_string())
                .await
                .unwrap();
            mem.align_next_task_id(id.0);
            assert_eq!(
                id,
                mem.create_task(row, "operator".to_string()).await.unwrap()
            );
            wait_for!(rows_real.task(id).is_some());
            id
        };
        let rows_other = Arc::new(SharedRows::new());
        let connector = Arc::new(SpacetimeSdkConnector::new(
            instance.database(),
            rows_other.clone(),
        ));
        let other = connector
            .connect(&instance.host(), None)
            .await
            .unwrap()
            .identity;
        assert_ne!(other, identity);
        connector.subscribe().await.unwrap();
        let other_real = SdkReducerCaller::new(connector, Arc::new(SettledIdentity::default()));
        let other_mem = mem.as_user(other.clone());
        for on in [true, false] {
            for caller in [&other_real as &dyn ReducerCaller, &other_mem] {
                caller
                    .set_bookmark(other.clone(), live, !on)
                    .await
                    .unwrap()
                    .applied()
                    .unwrap();
            }
            real_rows_reach(&rows_other, "other subscriber's bookmark state", || {
                rows_other.bookmarked_task_ids().contains(&live) != on
            })
            .await;
            for caller in [&real as &dyn ReducerCaller, &mem] {
                let direct = caller.set_bookmark(other.clone(), live, on).await.unwrap();
                let patch = bindings::TaskPatch {
                    title: Some("never".into()),
                    ..blank_task_patch()
                };
                let combined = caller
                    .update_task(
                        live,
                        None,
                        String::new(),
                        patch,
                        other.clone(),
                        Some(on),
                        "operator".into(),
                    )
                    .await
                    .unwrap();
                for result in [direct, combined] {
                    assert_eq!(
                        result,
                        ReducerOutcome::Refused(
                            "you can only set or clear your own bookmark".into()
                        )
                    );
                }
            }
            assert_eq!(rows_other.bookmarked_task_ids().contains(&live), !on);
            assert_eq!(rows_mem.bookmarked_task_ids_of(&other).contains(&live), !on);
            assert!(rows_real.bookmarked_task_ids().is_empty());
            assert!(rows_mem.bookmarked_task_ids_of(&identity).is_empty());
            for rows in [&rows_real, &rows_mem] {
                assert_eq!(rows.task(live).unwrap().title, "before");
            }
        }
        for caller in [&other_real as &dyn ReducerCaller, &other_mem] {
            caller
                .set_bookmark(other.clone(), live, false)
                .await
                .unwrap()
                .applied()
                .unwrap();
        }

        for caller in [&real as &dyn ReducerCaller, &mem] {
            assert_eq!(
                caller.set_bookmark(" ".into(), live, true).await.unwrap(),
                ReducerOutcome::Refused("cannot bookmark without an identity".into())
            );
        }

        // `update_task` carries the bookmark: the fields and the mark are one
        // change (`UpdateTaskViaMcp`), on both sides.
        let retitle = |title: &str| bindings::TaskPatch {
            title: Some(title.into()),
            ..blank_task_patch()
        };
        for caller in [&real as &dyn ReducerCaller, &mem as &dyn ReducerCaller] {
            caller
                .update_task(
                    live,
                    None,
                    String::new(),
                    retitle("after"),
                    identity.clone(),
                    Some(true),
                    "operator".to_string(),
                )
                .await
                .unwrap()
                .applied()
                .unwrap();
        }
        assert_eq!(rows_mem.bookmarked_task_ids(), vec![live]);
        wait_for!(rows_real.bookmarked_task_ids() == vec![live]);
        assert_eq!(rows_mem.task(live).map(|t| t.title), Some("after".into()));
        wait_for!(rows_real.task(live).map(|t| t.title) == Some("after".into()));

        // A refused bookmark undoes the fields with it: the call that moves
        // the task into Done and bookmarks it in one change is refused, and the
        // title stays.
        let mut refusals = Vec::new();
        for caller in [&real as &dyn ReducerCaller, &mem as &dyn ReducerCaller] {
            let outcome = caller
                .update_task(
                    live,
                    None,
                    String::new(),
                    bindings::TaskPatch {
                        status: Some("done".into()),
                        title: Some("never".into()),
                        ..blank_task_patch()
                    },
                    identity.clone(),
                    Some(true),
                    "operator".to_string(),
                )
                .await
                .unwrap();
            match outcome {
                ReducerOutcome::Refused(why) => refusals.push(why),
                other => panic!("done and bookmarked together must be refused: {other:?}"),
            }
        }
        assert_eq!(
            refusals[0], refusals[1],
            "both sides refuse in the same words"
        );
        assert_eq!(rows_mem.task(live).map(|t| t.title), Some("after".into()));
        assert_eq!(rows_mem.bookmarked_task_ids(), vec![live]);
        wait_for!(rows_real.bookmarked_task_ids() == vec![live]);
        assert_eq!(
            rows_real
                .task(live)
                .map(|t| (t.title, t.status.as_str().to_string())),
            Some(("after".to_string(), "backlog".to_string())),
            "the real store kept nothing of the refused call"
        );
    });
}
