use super::*;

/// The orchestration-fidelity scenario: create two epics and a task inside
/// the first, claim and release the task (including the worktree-attached
/// refusal), patch the epic, move the task to the second epic and back
/// (`set_task_epic`, exercising the epic-chain recalculation on both the
/// source and destination), round-trip repo config, round-trip a
/// subscription, then delete the task and both epics — asserting after every
/// step that the real store and `MemoryReducerCaller` agree.
#[test]
fn memory_caller_matches_the_real_reducers() {
    if !spacetime_available_or_skip() {
        return;
    }

    let instance = Instance::published("memory-caller-conformance");

    let rows_real = Arc::new(SharedRows::new());
    let rows_mem = Arc::new(SharedRows::new());
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let mem = MemoryReducerCaller::new(rows_mem.clone(), clock);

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
        // `owner_board` must be non-empty hex (it becomes a SQL literal
        // matched against `owner`/`created_by`); this scenario never relies on
        // those two subscriptions, so any valid-looking hex string does.
        connector
            .subscribe(&SubscriptionRequest::new(
                accepted.identity.clone(),
                "host-a",
            ))
            .await
            .unwrap_or_else(|e| panic!("subscribe: {e}"));
        let real = SdkReducerCaller::new(connector, Arc::new(SettledIdentity::default()));
        // The host-naming reducers below act for "host-a" and "host-b", which
        // D11 lets only their owner do (`store-split.allium`): register both
        // as this connection's own, on both sides.
        let mem = mem
            .with_sender(accepted.identity.clone())
            .with_identity_rules();
        register_profiles(&real, &mem, &accepted.identity).await;
        for host in ["host-a", "host-b", "host-c"] {
            for caller in [&real as &dyn ReducerCaller, &mem as &dyn ReducerCaller] {
                caller
                    .register_host(host.into(), String::new(), accepted.identity.clone())
                    .await
                    .unwrap()
                    .applied()
                    .unwrap();
            }
        }

        // The board stamps its identity on every task it creates
        // (`src/sync/encode.rs`), and `own_tasks` serves the caller what they
        // created: a blank `created_by` would never come back.
        let own_task_in_epic = |epic_id: i64| bindings::Task {
            created_by: accepted.identity.clone(),
            ..blank_task_in_epic(epic_id)
        };

        let mut woken = rows_real.changed();
        macro_rules! wait_for {
            ($cond:expr) => {
                tokio::time::timeout(Duration::from_secs(10), async {
                    while !$cond {
                        woken.changed().await.expect("subscription must deliver");
                    }
                })
                .await
                .unwrap_or_else(|_| {
                    panic!(
                        "real store never reached the expected state: {}",
                        stringify!($cond)
                    )
                })
            };
        }

        let compare_task = |id: i64| {
            assert_eq!(
                rows_real.task(TaskId(id)).map(|t| task_shape(&t)),
                rows_mem.task(TaskId(id)).map(|t| task_shape(&t)),
                "task {id}"
            );
        };
        let compare_epic = |id: i64| {
            assert_eq!(
                rows_real.epic(EpicId(id)).map(|e| epic_shape(&e)),
                rows_mem.epic(EpicId(id)).map(|e| epic_shape(&e)),
                "epic {id}"
            );
        };
        // `owner` is a bindings/DB-only column `crate::models::Task` does not
        // carry (see `TaskShape`'s doc comment), so this reads it directly:
        // over SQL on the real side, off `MemoryReducerCaller`'s own table on
        // the fake side. The one field `set_task_epic` mutates natively that
        // `compare_task` cannot see.
        let compare_owner = |id: i64| {
            assert_eq!(
                column(
                    &instance,
                    &format!("SELECT owner FROM tasks WHERE id = {id}")
                ),
                mem.task_owner(id).unwrap_or_default(),
                "task {id} owner"
            );
        };
        let compare_learning = |id: LearningId| {
            assert_eq!(
                rows_real.learning(id).as_ref().map(learning_shape),
                rows_mem.learning(id).as_ref().map(learning_shape),
                "learning {id:?}"
            );
        };

        // -- create_epic (two: the task's home, and a destination to move it to) --
        let epic_id_real = real
            .create_epic(bindings::Epic {
                created_by: accepted.identity.clone(),
                ..blank_epic()
            })
            .await
            .unwrap()
            .0;
        wait_for!(rows_real.epic(EpicId(epic_id_real)).is_some());
        mem.align_next_epic_id(epic_id_real);
        let epic_id_mem = mem
            .create_epic(bindings::Epic {
                created_by: accepted.identity.clone(),
                ..blank_epic()
            })
            .await
            .unwrap()
            .0;
        compare_epic(epic_id_real);

        let epic2_id_real = real
            .create_epic(bindings::Epic {
                created_by: accepted.identity.clone(),
                ..blank_epic()
            })
            .await
            .unwrap()
            .0;
        wait_for!(rows_real.epic(EpicId(epic2_id_real)).is_some());
        mem.align_next_epic_id(epic2_id_real);
        let epic2_id_mem = mem
            .create_epic(bindings::Epic {
                created_by: accepted.identity.clone(),
                ..blank_epic()
            })
            .await
            .unwrap()
            .0;
        compare_epic(epic2_id_real);

        // -- task_create (in the epic, backlog) ----------------------------------
        let task_id_real = real
            .create_task(own_task_in_epic(epic_id_real), "operator".to_string())
            .await
            .unwrap();
        wait_for!(rows_real.task(task_id_real).is_some());
        mem.align_next_task_id(task_id_real.0);
        let task_id_mem = mem
            .create_task(own_task_in_epic(epic_id_mem), "operator".to_string())
            .await
            .unwrap();
        compare_task(task_id_real.0);
        compare_epic(epic_id_real);

        // -- patch_epic -------------------------------------------------------------
        real.patch_epic(
            EpicId(epic_id_real),
            bindings::EpicPatch {
                title: Some("renamed conformance epic".into()),
                ..blank_epic_patch()
            },
        )
        .await
        .unwrap();
        wait_for!(rows_real
            .epic(EpicId(epic_id_real))
            .is_some_and(|e| e.title == "renamed conformance epic"));
        mem.patch_epic(
            EpicId(epic_id_mem),
            bindings::EpicPatch {
                title: Some("renamed conformance epic".into()),
                ..blank_epic_patch()
            },
        )
        .await
        .unwrap();
        compare_epic(epic_id_real);

        // -- set_task_epic: move the (backlog) task to the second epic --------------
        real.set_task_epic(task_id_real, Some(EpicId(epic2_id_real)), String::new(), "operator".to_string())
            .await
            .unwrap();
        wait_for!(rows_real
            .task(task_id_real)
            .is_some_and(|t| t.epic_id == Some(EpicId(epic2_id_real))));
        mem.set_task_epic(task_id_mem, Some(EpicId(epic2_id_mem)), String::new(), "operator".to_string())
            .await
            .unwrap();
        compare_task(task_id_real.0);
        compare_epic(epic_id_real);
        compare_epic(epic2_id_real);
        compare_owner(task_id_real.0);

        // Move it back, so the delete section below only has one epic's worth
        // of tasks to clean up.
        real.set_task_epic(task_id_real, Some(EpicId(epic_id_real)), String::new(), "operator".to_string())
            .await
            .unwrap();
        wait_for!(rows_real
            .task(task_id_real)
            .is_some_and(|t| t.epic_id == Some(EpicId(epic_id_real))));
        mem.set_task_epic(task_id_mem, Some(EpicId(epic_id_mem)), String::new(), "operator".to_string())
            .await
            .unwrap();
        compare_task(task_id_real.0);
        compare_epic(epic_id_real);
        compare_epic(epic2_id_real);
        compare_owner(task_id_real.0);

        // -- repo configuration ---------------------------------------------------
        real.save_repo_path(
            "/repo".into(),
            ts("2026-01-01 00:00:00.000"),
            "host-a".into(),
            "org/repo".into(),
        )
        .await
        .unwrap();
        wait_for!(!rows_real.repo_paths().is_empty());
        mem.save_repo_path(
            "/repo".into(),
            ts("2026-01-01 00:00:00.000"),
            "host-a".into(),
            "org/repo".into(),
        )
        .await
        .unwrap();
        assert_eq!(rows_real.repo_paths(), rows_mem.repo_paths(), "repo_paths");
        assert_eq!(
            rows_real.repo_paths_saved_by("host-a"),
            rows_mem.repo_paths_saved_by("host-a"),
            "repo_paths host stamp"
        );
        assert_eq!(
            rows_real.repo_paths_saved_by("host-a"),
            vec!["/repo".to_string()]
        );

        real.set_verify_command("/repo".into(), "host-a".into(), "cargo test".into())
            .await
            .unwrap();
        wait_for!(rows_real.verify_command("/repo", "host-a").unwrap().as_deref() == Some("cargo test"));
        mem.set_verify_command("/repo".into(), "host-a".into(), "cargo test".into())
            .await
            .unwrap();
        assert_eq!(
            rows_real.verify_command("/repo", "host-a").unwrap(),
            rows_mem.verify_command("/repo", "host-a").unwrap(),
            "verify_command"
        );

        // -- the repository's default wrap-up mode, and a create that takes it --
        real.set_default_wrap_up_mode("/repo".into(), "host-a".into(), "rebase".into())
            .await
            .unwrap();
        wait_for!(rows_real.repo_wrap_up_defaults().get("/repo").copied().is_some());
        mem.set_default_wrap_up_mode("/repo".into(), "host-a".into(), "rebase".into())
            .await
            .unwrap();
        assert_eq!(
            rows_real.repo_wrap_up_defaults().get("/repo").copied(),
            rows_mem.repo_wrap_up_defaults().get("/repo").copied(),
            "default_wrap_up_mode"
        );
        // Born done, so the epic's delete at the end of the scenario takes it.
        let born_done = |epic_id| bindings::Task {
            status: "done".into(),
            ..own_task_in_epic(epic_id)
        };
        let defaulted_real = real
            .create_task(born_done(epic_id_real), "operator".to_string())
            .await
            .unwrap();
        wait_for!(rows_real.task(defaulted_real).is_some());
        mem.align_next_task_id(defaulted_real.0);
        mem.create_task(born_done(epic_id_mem), "operator".to_string())
            .await
            .unwrap();
        compare_task(defaulted_real.0);
        assert_eq!(
            rows_real.task(defaulted_real).and_then(|t| t.wrap_up_mode),
            Some(dispatch_tui::models::WrapUpMode::Rebase),
            "a create with no mode takes the repository's default"
        );
        real.set_default_wrap_up_mode("/repo".into(), "host-a".into(), String::new())
            .await
            .unwrap();
        mem.set_default_wrap_up_mode("/repo".into(), "host-a".into(), String::new())
            .await
            .unwrap();
        wait_for!(rows_real.repo_wrap_up_defaults().get("/repo").copied().is_none());
        assert_eq!(rows_mem.repo_wrap_up_defaults().get("/repo").copied(), None);

        real.record_base_branch("/repo".into(), "main".into(), ts("2026-01-01 00:00:00.000"))
            .await
            .unwrap();
        wait_for!(!rows_real.base_branches().is_empty());
        mem.record_base_branch("/repo".into(), "main".into(), ts("2026-01-01 00:00:00.000"))
            .await
            .unwrap();
        assert_eq!(
            rows_real.base_branches(),
            rows_mem.base_branches(),
            "base_branches"
        );

        // dispatch.allium: BranchHistoryCapped — both sides prune the path's
        // history to the cap on the write that passes it.
        let cap = dispatch_spacetime_module::MAX_BASE_BRANCHES_PER_REPO;
        for i in 1..=cap {
            let stamp = ts(&format!("2026-01-01 00:00:{i:02}.000"));
            real.record_base_branch("/repo".into(), format!("b{i:02}"), stamp)
                .await
                .unwrap();
            mem.record_base_branch("/repo".into(), format!("b{i:02}"), stamp)
                .await
                .unwrap();
        }
        wait_for!(!rows_real
            .base_branches()
            .contains(&("/repo".to_string(), "main".to_string())));
        assert_eq!(
            rows_real.base_branches(),
            rows_mem.base_branches(),
            "base_branches after the cap"
        );
        assert_eq!(rows_real.base_branches().len(), cap);

        // N3/N2: a path is one row per (path, host); adopt stamps only an
        // unowned row; delete removes the caller's or an unowned row and
        // refuses a path only another host has.
        for caller in [&real as &dyn ReducerCaller, &mem as &dyn ReducerCaller] {
            caller
                .save_repo_path(
                    "/repo".into(),
                    ts("2026-01-03 00:00:00.000"),
                    "host-b".into(),
                    "org/repo".into(),
                )
                .await
                .unwrap();
            caller
                .adopt_repo_path("/repo".into(), "host-c".into())
                .await
                .unwrap();
            let refused = caller
                .delete_repo_path("/repo".into(), "host-c".into())
                .await
                .unwrap();
            assert!(
                matches!(refused, ReducerOutcome::Refused(ref m) if m.contains("host-a") || m.contains("host-b")),
                "another host's path is refused, naming it: {refused:?}"
            );
        }
        wait_for!(rows_real.repo_paths_saved_by("host-b") == vec!["/repo".to_string()]);
        assert_eq!(
            rows_real.repo_paths_saved_by("host-c"),
            rows_mem.repo_paths_saved_by("host-c"),
            "adopt and refused delete"
        );
        assert_eq!(
            rows_real.repo_paths_saved_by("host-b"),
            rows_mem.repo_paths_saved_by("host-b"),
            "a second host owns its own row of the path"
        );
        assert_eq!(rows_real.repo_paths(), rows_mem.repo_paths(), "repo_paths");

        for caller in [&real as &dyn ReducerCaller, &mem as &dyn ReducerCaller] {
            caller
                .delete_repo_path("/repo".into(), "host-a".into())
                .await
                .unwrap();
            caller
                .delete_repo_path("/repo".into(), "host-b".into())
                .await
                .unwrap();
        }
        wait_for!(rows_real.repo_paths().is_empty());
        assert!(rows_mem.repo_paths().is_empty());

        // A3/A7: repo-path writes name a host and only its owner may make
        // them; a verify command is set through the calling host's own row.
        let mut foreign = Vec::new();
        for caller in [&real as &dyn ReducerCaller, &mem as &dyn ReducerCaller] {
            foreign.push(vec![
                caller
                    .save_repo_path(
                        "/forged".into(),
                        ts("2026-01-04 00:00:00.000"),
                        "not-mine".into(),
                        String::new(),
                    )
                    .await
                    .unwrap(),
                caller
                    .adopt_repo_path("/forged".into(), "not-mine".into())
                    .await
                    .unwrap(),
                caller
                    .delete_repo_path("/forged".into(), "not-mine".into())
                    .await
                    .unwrap(),
                caller
                    .set_verify_command("/forged".into(), "not-mine".into(), "x".into())
                    .await
                    .unwrap(),
            ]);
            // Two machines, two repositories, one path.
            for (host, github) in [("host-a", "org/one"), ("host-b", "org/two")] {
                caller
                    .save_repo_path(
                        "/code/x".into(),
                        ts("2026-01-04 00:00:00.000"),
                        host.into(),
                        github.into(),
                    )
                    .await
                    .unwrap();
            }
            caller
                .set_verify_command("/code/x".into(), "host-b".into(), "make two".into())
                .await
                .unwrap();
        }
        for (real_out, mem_out) in foreign[0].iter().zip(&foreign[1]) {
            assert!(
                matches!(real_out, ReducerOutcome::Refused(_))
                    && matches!(mem_out, ReducerOutcome::Refused(_)),
                "a repo-path write for a host the sender does not own is refused: {real_out:?} / {mem_out:?}"
            );
        }
        wait_for!(rows_real.verify_command("/code/x", "host-b").unwrap().is_some());
        for host in ["host-a", "host-b"] {
            assert_eq!(
                rows_real.verify_command("/code/x", host).unwrap(),
                rows_mem.verify_command("/code/x", host).unwrap(),
                "verify_command is read from {host}'s own row"
            );
        }
        assert_eq!(rows_real.verify_command("/code/x", "host-a").unwrap(), None);
        assert_eq!(rows_real.repo_paths(), rows_mem.repo_paths(), "repo_paths");
        for caller in [&real as &dyn ReducerCaller, &mem as &dyn ReducerCaller] {
            for host in ["host-a", "host-b"] {
                caller
                    .delete_repo_path("/code/x".into(), host.into())
                    .await
                    .unwrap();
            }
        }
        wait_for!(rows_real.repo_paths().is_empty());

        // -- subscriptions ----------------------------------------------------------
        // The connection's OWN identity, not an arbitrary hex string: this
        // connection's subscription asks for `subscriptions WHERE subscriber =
        // '{accepted.identity}'` (`subscription_queries`), so a row filed
        // under any other subscriber would never arrive here to compare.
        let subscriber = accepted.identity.as_str();
        real.subscribe_to_epic(subscriber.into(), EpicId(epic_id_real))
            .await
            .unwrap();
        wait_for!(rows_real.subscribed_epics(subscriber) == vec![EpicId(epic_id_real)]);
        mem.subscribe_to_epic(subscriber.into(), EpicId(epic_id_mem))
            .await
            .unwrap();
        assert_eq!(
            rows_real.subscribed_epics(subscriber),
            rows_mem.subscribed_epics(subscriber),
            "subscribed_epics after subscribe"
        );

        real.unsubscribe_from_epic(subscriber.into(), EpicId(epic_id_real))
            .await
            .unwrap();
        wait_for!(rows_real.subscribed_epics(subscriber).is_empty());
        mem.unsubscribe_from_epic(subscriber.into(), EpicId(epic_id_mem))
            .await
            .unwrap();
        assert_eq!(
            rows_real.subscribed_epics(subscriber),
            rows_mem.subscribed_epics(subscriber),
            "subscribed_epics after unsubscribe"
        );

        // -- people and display names -----------------------------------------------
        // The real module registers a profile when the connection opens
        // (`RegisterUserProfile`); the memory store has no connect event, so it
        // is told. Then the same name rules apply on both sides.
        let me = accepted.identity.as_str();
        wait_for!(
            rows_real.display_name_of(me).is_empty() && rows_real.shown_name_of(me) == me[..8]
        );
        mem.register_user_profile();
        mem.register_user_profile(); // idempotent
        assert_eq!(
            rows_real.shown_name_of(me),
            rows_mem.shown_name_of(me),
            "the prefix shown before any name is set"
        );
        for refused in [
            "",
            "   ",
            &"x".repeat(65),
            "Al\nice",
            "Al\u{E0041}ice",
            "Al\u{2028}ice",
        ] {
            let real_outcome = real.set_display_name(refused.into()).await.unwrap();
            let mem_outcome = mem.set_display_name(refused.into()).await.unwrap();
            assert!(
                matches!(real_outcome, ReducerOutcome::Refused(_)),
                "real store accepted {refused:?}"
            );
            assert!(
                matches!(mem_outcome, ReducerOutcome::Refused(_)),
                "memory store accepted {refused:?}"
            );
        }
        real.set_display_name("  Alice  ".into())
            .await
            .unwrap()
            .applied()
            .unwrap();
        wait_for!(rows_real.display_name_of(me) == "Alice");
        mem.set_display_name("  Alice  ".into())
            .await
            .unwrap()
            .applied()
            .unwrap();
        assert_eq!(
            rows_real.display_name_of(me),
            rows_mem.display_name_of(me),
            "the trimmed name after set_display_name"
        );
        assert_eq!(rows_real.shown_name_of(me), "Alice");
        assert_eq!(
            dispatch_spacetime_module::shown_name("", me),
            me[..8],
            "the module's shown_name is the 8-character prefix"
        );
        assert_eq!(
            dispatch_tui::models::shown_name("", me),
            dispatch_spacetime_module::shown_name("", me),
            "the board's shown_name and the module's agree"
        );

        // -- new-task signal --------------------------------------------------------
        // A task created with the signal on is marked for every known person,
        // with no subscription; seeing one task clears that task only;
        // moving it out clears it too.
        let signalled_real = real
            .create_task_signalled(own_task_in_epic(epic2_id_real), "operator".to_string())
            .await
            .unwrap();
        wait_for!(rows_real.unseen_task_ids() == vec![signalled_real]);
        mem.align_next_task_id(signalled_real.0);
        let signalled_mem = mem
            .create_task_signalled(own_task_in_epic(epic2_id_mem), "operator".to_string())
            .await
            .unwrap();
        assert_eq!(
            rows_real.unseen_task_ids(),
            rows_mem.unseen_task_ids(),
            "unseen after a signalled create"
        );

        let sibling_real = real
            .create_task_signalled(own_task_in_epic(epic2_id_real), "operator".to_string())
            .await
            .unwrap();
        wait_for!(rows_real.unseen_task_ids().len() == 2);
        mem.align_next_task_id(sibling_real.0);
        let sibling_mem = mem
            .create_task_signalled(own_task_in_epic(epic2_id_mem), "operator".to_string())
            .await
            .unwrap();

        real.mark_task_seen(subscriber.into(), signalled_real)
            .await
            .unwrap();
        wait_for!(rows_real.unseen_task_ids() == vec![sibling_real]);
        mem.mark_task_seen(subscriber.into(), signalled_mem)
            .await
            .unwrap();
        assert_eq!(
            rows_real.unseen_task_ids(),
            rows_mem.unseen_task_ids(),
            "unseen after seeing one task"
        );

        real.mark_task_seen(subscriber.into(), sibling_real)
            .await
            .unwrap();
        wait_for!(rows_real.unseen_task_ids().is_empty());
        mem.mark_task_seen(subscriber.into(), sibling_mem)
            .await
            .unwrap();
        assert_eq!(
            rows_real.unseen_task_ids(),
            rows_mem.unseen_task_ids(),
            "unseen after seeing the other"
        );

        let moved_real = real
            .create_task_signalled(own_task_in_epic(epic2_id_real), "operator".to_string())
            .await
            .unwrap();
        wait_for!(rows_real.unseen_task_ids() == vec![moved_real]);
        // allow-unaligned-create: each side keeps its own ids in this section
        let moved_mem = mem
            .create_task_signalled(own_task_in_epic(epic2_id_mem), "operator".to_string())
            .await
            .unwrap();
        real.set_task_epic(moved_real, Some(EpicId(epic_id_real)), String::new(), "operator".to_string())
            .await
            .unwrap();
        wait_for!(rows_real.unseen_task_ids().is_empty());
        mem.set_task_epic(moved_mem, Some(EpicId(epic_id_mem)), String::new(), "operator".to_string())
            .await
            .unwrap();
        assert_eq!(
            rows_real.unseen_task_ids(),
            rows_mem.unseen_task_ids(),
            "unseen after the task moves to another epic"
        );

        // Finishing a marked task clears it as well, and leaves nothing behind
        // for the delete section below.
        let done_patch = || bindings::TaskPatch {
            status: Some("done".into()),
            ..blank_task_patch()
        };
        let finished_real = real
            .create_task_signalled(own_task_in_epic(epic2_id_real), "operator".to_string())
            .await
            .unwrap();
        wait_for!(rows_real.unseen_task_ids() == vec![finished_real]);
        // allow-unaligned-create: each side keeps its own ids in this section
        let finished_mem = mem
            .create_task_signalled(own_task_in_epic(epic2_id_mem), "operator".to_string())
            .await
            .unwrap();
        real.patch_task(finished_real, done_patch(), "operator".to_string()).await.unwrap();
        wait_for!(rows_real.unseen_task_ids().is_empty());
        mem.patch_task(finished_mem, done_patch(), "operator".to_string()).await.unwrap();
        assert_eq!(
            rows_real.unseen_task_ids(),
            rows_mem.unseen_task_ids(),
            "unseen after the task is finished"
        );
        for (real_id, mem_id) in [
            (signalled_real, signalled_mem),
            (sibling_real, sibling_mem),
            (moved_real, moved_mem),
            (finished_real, finished_mem),
        ] {
            real.patch_task(real_id, done_patch(), "operator".to_string()).await.unwrap();
            mem.patch_task(mem_id, done_patch(), "operator".to_string()).await.unwrap();
            real.delete_task(real_id).await.unwrap().applied().unwrap();
            wait_for!(rows_real.task(real_id).is_none());
            mem.delete_task(mem_id).await.unwrap().applied().unwrap();
        }

        real.unsubscribe_from_epic(subscriber.into(), EpicId(epic2_id_real))
            .await
            .unwrap();
        wait_for!(rows_real.subscribed_epics(subscriber).is_empty());
        mem.unsubscribe_from_epic(subscriber.into(), EpicId(epic2_id_mem))
            .await
            .unwrap();

        // -- settings ---------------------------------------------------------------
        // Scoped by HOST (`docs/specs/settings.allium`), not by owner — "host-a"
        // is the same host this scenario's subscription already asks
        // `settings WHERE host = 'host-a'` for (`subscription_queries`), so a
        // save lands in `rows_real` without a second subscribe.
        real.save_setting("host-a".into(), "theme".into(), "dark".into())
            .await
            .unwrap();
        wait_for!(rows_real.setting("theme").as_deref() == Some("dark"));
        mem.save_setting("host-a".into(), "theme".into(), "dark".into())
            .await
            .unwrap();
        assert_eq!(
            rows_real.setting("theme"),
            rows_mem.setting("theme"),
            "setting after save"
        );

        // A second save of the same (host, key) upserts rather than adding a
        // row (`SaveSetting`'s `@guidance`).
        real.save_setting("host-a".into(), "theme".into(), "light".into())
            .await
            .unwrap();
        wait_for!(rows_real.setting("theme").as_deref() == Some("light"));
        mem.save_setting("host-a".into(), "theme".into(), "light".into())
            .await
            .unwrap();
        assert_eq!(
            rows_real.setting("theme"),
            rows_mem.setting("theme"),
            "setting after re-save"
        );

        // An empty host is refused on both sides, and the value already saved
        // above is left untouched.
        let real_empty_host = real
            .save_setting(String::new(), "theme".into(), "purple".into())
            .await
            .unwrap();
        let mem_empty_host = mem
            .save_setting(String::new(), "theme".into(), "purple".into())
            .await
            .unwrap();
        let real_identity_key = real
            .save_setting("host-a".into(), "user_identity_token".into(), "x".into())
            .await
            .unwrap();
        let mem_identity_key = mem
            .save_setting("host-a".into(), "user_identity_token".into(), "x".into())
            .await
            .unwrap();
        assert!(!real_identity_key.won(), "real must refuse an identity key");
        assert!(!mem_identity_key.won(), "mem must refuse an identity key");
        assert!(!real_empty_host.won(), "real must refuse an empty host");
        assert!(!mem_empty_host.won(), "mem must refuse an empty host");
        assert_eq!(
            rows_real.setting("theme"),
            rows_mem.setting("theme"),
            "setting after refused save"
        );

        // -- managed-feed settings: one change (`SetManagedFeedSettings`) --------
        let write = |key: &str, value: Option<&str>| bindings::SettingWrite {
            key: key.into(),
            value: value.map(String::from),
        };
        let good = vec![
            write("reviews_feed_command", Some("echo one")),
            write("reviews_feed_interval_secs", Some("600")),
        ];
        real.set_managed_feed_settings("host-a".into(), good.clone())
            .await
            .unwrap()
            .applied()
            .unwrap();
        wait_for!(rows_real.setting("reviews_feed_interval_secs").as_deref() == Some("600"));
        mem.set_managed_feed_settings("host-a".into(), good)
            .await
            .unwrap()
            .applied()
            .unwrap();
        for key in ["reviews_feed_command", "reviews_feed_interval_secs"] {
            assert_eq!(rows_real.setting(key), rows_mem.setting(key), "{key}");
        }

        // A later write that is refused leaves the earlier ones unwritten.
        for bad in [
            vec![
                write("reviews_feed_command", Some("echo two")),
                write("reviews_feed_interval_secs", Some("soon")),
            ],
            vec![
                write("reviews_feed_command", Some("echo two")),
                write("theme", Some("dark")),
            ],
        ] {
            assert!(!real
                .set_managed_feed_settings("host-a".into(), bad.clone())
                .await
                .unwrap()
                .won());
            assert!(!mem
                .set_managed_feed_settings("host-a".into(), bad)
                .await
                .unwrap()
                .won());
            for rows in [&rows_real, &rows_mem] {
                assert_eq!(
                    rows.setting("reviews_feed_command").as_deref(),
                    Some("echo one"),
                    "a refused batch writes nothing"
                );
            }
        }

        // A write with no value clears its key.
        let clear = vec![write("reviews_feed_command", None)];
        real.set_managed_feed_settings("host-a".into(), clear.clone())
            .await
            .unwrap()
            .applied()
            .unwrap();
        wait_for!(rows_real.setting("reviews_feed_command").is_none());
        mem.set_managed_feed_settings("host-a".into(), clear)
            .await
            .unwrap()
            .applied()
            .unwrap();
        assert!(rows_mem.setting("reviews_feed_command").is_none());
        assert_eq!(
            rows_real.setting("reviews_feed_interval_secs"),
            rows_mem.setting("reviews_feed_interval_secs")
        );

        // A host this connection does not own is refused the same way, for a
        // save, a clear and both poll-owner reducers (D11, store-split.allium).
        let real_foreign = [
            real.save_setting("not-mine".into(), "theme".into(), "x".into())
                .await
                .unwrap(),
            real.clear_setting("not-mine".into(), "theme".into())
                .await
                .unwrap(),
            real.claim_poll_owner(PollScopeId::Epic(EpicId(1)), "not-mine".into())
                .await
                .unwrap(),
            real.override_poll_owner(PollScopeId::Epic(EpicId(1)), "not-mine".into())
                .await
                .unwrap(),
        ];
        let mem_foreign = [
            mem.save_setting("not-mine".into(), "theme".into(), "x".into())
                .await
                .unwrap(),
            mem.clear_setting("not-mine".into(), "theme".into())
                .await
                .unwrap(),
            mem.claim_poll_owner(PollScopeId::Epic(EpicId(1)), "not-mine".into())
                .await
                .unwrap(),
            mem.override_poll_owner(PollScopeId::Epic(EpicId(1)), "not-mine".into())
                .await
                .unwrap(),
        ];
        for (real_out, mem_out) in real_foreign.iter().zip(&mem_foreign) {
            assert!(!real_out.won(), "real must refuse a host it does not own");
            assert!(!mem_out.won(), "mem must refuse a host it does not own");
        }
        assert_eq!(rows_real.setting("theme"), rows_mem.setting("theme"));

        // Clearing a key that was never set is a no-op, not a refusal
        // (`ClearSetting`'s `@guidance`).
        let real_noop_clear = real
            .clear_setting("host-a".into(), "never-set".into())
            .await
            .unwrap();
        let mem_noop_clear = mem
            .clear_setting("host-a".into(), "never-set".into())
            .await
            .unwrap();
        assert!(real_noop_clear.won(), "clearing an absent key is a no-op");
        assert!(mem_noop_clear.won(), "clearing an absent key is a no-op");

        real.clear_setting("host-a".into(), "theme".into())
            .await
            .unwrap();
        wait_for!(rows_real.setting("theme").is_none());
        mem.clear_setting("host-a".into(), "theme".into())
            .await
            .unwrap();
        assert!(rows_mem.setting("theme").is_none());

        // Reused below and by the final delete section: task #4971's
        // `delete_task`/`batch_delete` `requires: task.status = done` guard
        // means every task this scenario deletes must be marked done first.
        let mark_done = || bindings::TaskPatch {
            status: Some("done".into()),
            ..blank_task_patch()
        };

        // -- usage events (usage) ---------------------------------------------------
        let usage_event = |actor: &str| bindings::UsageEvent {
            id: 0,
            recorded_at: "2026-01-01 00:00:00.000".into(),
            category: "tool".into(),
            action: "used".into(),
            detail: None,
            actor: actor.into(),
            recorded_by: String::new(),
        };
        for _ in 0..5 {
            real.record_usage_event(usage_event("conformance"))
                .await
                .unwrap();
        }
        for _ in 0..5 {
            mem.record_usage_event(usage_event("conformance"))
                .await
                .unwrap();
        }
        // Usage is served on demand (`own_usage_summary`), not by a view, so
        // both backends are asked the same question.
        let usage_total =
            |rows: Vec<bindings::UsageSummaryRow>| rows.iter().map(|s| s.count).sum::<i64>();
        let usage_real = real.own_usage_summary(None, None, None, 50).await.unwrap();
        let usage_mem = mem.own_usage_summary(None, None, None, 50).await.unwrap();
        assert_eq!(usage_total(usage_real), 5, "usage_events on the store");
        assert_eq!(usage_total(usage_mem), 5, "usage_events on the twin");

        // -- learnings, retrievals and verdicts (learnings, task #5003) -------------
        let helped_real = real.create_learning(blank_learning()).await.unwrap();
        wait_for!(rows_real.learning(helped_real).is_some());
        mem.align_next_learning_id(helped_real.0);
        let helped_mem = mem.create_learning(blank_learning()).await.unwrap();
        compare_learning(helped_real);

        let wrong_real = real.create_learning(blank_learning()).await.unwrap();
        wait_for!(rows_real.learning(wrong_real).is_some());
        mem.align_next_learning_id(wrong_real.0);
        let wrong_mem = mem.create_learning(blank_learning()).await.unwrap();

        // `ApprovedLearningsHaveScopeRef` (`docs/specs/learnings.allium`),
        // enforced server-side by both `create_learning`s.
        let bad_scope_real = real
            .create_learning(bindings::Learning {
                scope: "epic".into(),
                scope_ref: None,
                ..blank_learning()
            })
            .await;
        // allow-unaligned-create: both refuse, which the assertion below checks
        let bad_scope_mem = mem
            .create_learning(bindings::Learning {
                scope: "epic".into(),
                scope_ref: None,
                ..blank_learning()
            })
            .await;
        assert_eq!(
            bad_scope_real.is_err(),
            bad_scope_mem.is_err(),
            "scope-ref validation"
        );

        // `RecordLearningViaMcp`: the task scope is gone, so both stores refuse
        // it, whatever scope_ref comes with it.
        let task_scope = || bindings::Learning {
            scope: "task".into(),
            scope_ref: Some("1".into()),
            ..blank_learning()
        };
        assert!(
            real.create_learning(task_scope()).await.is_err(),
            "the real store must refuse scope=task"
        );
        assert!(
            mem.create_learning(task_scope()).await.is_err(),
            "the memory store must refuse scope=task"
        );

        let revise = || bindings::LearningPatch {
            status: None,
            summary: Some("revised".into()),
            embedding: None,
        };
        real.patch_learning(helped_real, revise()).await.unwrap();
        wait_for!(rows_real
            .learning(helped_real)
            .is_some_and(|l| l.summary == "revised"));
        mem.patch_learning(helped_mem, revise()).await.unwrap();
        compare_learning(helped_real);

        real.record_learning_retrieval(task_id_real, helped_real, RetrievalSource::QueryLearnings)
            .await
            .unwrap();
        wait_for!(!rows_real.retrievals_for_task(task_id_real).is_empty());
        mem.record_learning_retrieval(task_id_mem, helped_mem, RetrievalSource::QueryLearnings)
            .await
            .unwrap();
        assert_eq!(
            rows_real.retrievals_for_task(task_id_real).len(),
            rows_mem.retrievals_for_task(task_id_mem).len(),
            "retrievals after record_learning_retrieval"
        );

        real.record_learning_retrieval(task_id_real, wrong_real, RetrievalSource::QueryLearnings)
            .await
            .unwrap();
        wait_for!(rows_real.retrievals_for_task(task_id_real).len() == 2);
        mem.record_learning_retrieval(task_id_mem, wrong_mem, RetrievalSource::QueryLearnings)
            .await
            .unwrap();

        let verdicts = |helped_id: LearningId, wrong_id: LearningId| {
            vec![
                (helped_id, LearningVerdict::Helped),
                (wrong_id, LearningVerdict::Wrong),
            ]
        };
        real.apply_learning_verdicts(task_id_real, verdicts(helped_real, wrong_real))
            .await
            .unwrap();
        wait_for!(rows_real
            .learning(helped_real)
            .is_some_and(|l| l.upvote_count == 1));
        mem.apply_learning_verdicts(task_id_mem, verdicts(helped_mem, wrong_mem))
            .await
            .unwrap();
        compare_learning(helped_real);
        compare_learning(wrong_real);

        // One verdict stands per (task, learning): the same ratings again change
        // nothing, and a changed verdict moves the score by the difference.
        let flipped = |helped_id: LearningId, wrong_id: LearningId| {
            vec![
                (helped_id, LearningVerdict::Wrong),
                (wrong_id, LearningVerdict::Wrong),
            ]
        };
        real.apply_learning_verdicts(task_id_real, verdicts(helped_real, wrong_real))
            .await
            .unwrap();
        real.apply_learning_verdicts(task_id_real, flipped(helped_real, wrong_real))
            .await
            .unwrap();
        wait_for!(rows_real
            .learning(helped_real)
            .is_some_and(|l| l.upvote_count == -1));
        mem.apply_learning_verdicts(task_id_mem, verdicts(helped_mem, wrong_mem))
            .await
            .unwrap();
        mem.apply_learning_verdicts(task_id_mem, flipped(helped_mem, wrong_mem))
            .await
            .unwrap();
        compare_learning(helped_real);
        compare_learning(wrong_real);

        // A task that never retrieved the learning is refused by both.
        let stranger_real = real.apply_learning_verdicts(
            TaskId(task_id_real.0 + 1_000),
            verdicts(helped_real, wrong_real),
        );
        let stranger_mem = mem.apply_learning_verdicts(
            TaskId(task_id_mem.0 + 1_000),
            verdicts(helped_mem, wrong_mem),
        );
        let (stranger_real, stranger_mem) =
            (stranger_real.await.unwrap(), stranger_mem.await.unwrap());
        assert!(!stranger_real.won() && !stranger_mem.won(), "both refuse");
        compare_learning(helped_real);

        // (An unknown verdict string is unrepresentable through the typed
        // `LearningVerdict`; the module's own tests cover that refusal.)

        // -- archive_stale_learnings --------------------------------------------------
        // `blank_learning`'s fixed, already-stale `created_at`/`updated_at`
        // makes this deterministic rather than waiting on wall-clock time.
        let stale_real = real.create_learning(blank_learning()).await.unwrap();
        wait_for!(rows_real.learning(stale_real).is_some());
        mem.align_next_learning_id(stale_real.0);
        mem.create_learning(blank_learning()).await.unwrap();
        real.archive_stale_learnings(ts("2025-01-01 00:00:00.000"))
            .await
            .unwrap();
        wait_for!(rows_real
            .learning(stale_real)
            .is_some_and(|l| l.status == dispatch_tui::models::LearningStatus::Archived));
        mem.archive_stale_learnings(ts("2025-01-01 00:00:00.000"))
            .await
            .unwrap();
        compare_learning(stale_real);

        // -- delete_learning + its retrieval cascade ---------------------------------
        real.delete_learning(wrong_real).await.unwrap();
        wait_for!(rows_real.learning(wrong_real).is_none());
        mem.delete_learning(wrong_mem).await.unwrap();
        assert!(rows_mem.learning(wrong_mem).is_none());

        // A missing id is refused, for a delete and for a patch.
        let missing_real = real.delete_learning(wrong_real).await.unwrap();
        let missing_mem = mem.delete_learning(wrong_mem).await.unwrap();
        assert!(!missing_real.won(), "double delete");
        assert_eq!(missing_real.won(), missing_mem.won(), "double delete");
        let revise = || bindings::LearningPatch {
            status: None,
            summary: Some("revised".into()),
            embedding: None,
        };
        let missing_real = real.patch_learning(wrong_real, revise()).await.unwrap();
        let missing_mem = mem.patch_learning(wrong_mem, revise()).await.unwrap();
        assert!(!missing_real.won(), "patching a missing learning is refused");
        assert_eq!(missing_real.won(), missing_mem.won(), "patch of a missing learning");

        // -- agent session state: subagents + hooks (agent_state) -------------------
        let run = || bindings::TaskPatch {
            status: Some("running".into()),
            sub_status: Some("active".into()),
            worktree: Some("/repo/.worktrees/scenario".into()),
            ..blank_task_patch()
        };
        real.patch_task(task_id_real, run(), "operator".to_string()).await.unwrap();
        wait_for!(rows_real
            .task(task_id_real)
            .is_some_and(|t| t.status == TaskStatus::Running));
        mem.patch_task(task_id_mem, run(), "operator".to_string()).await.unwrap();
        compare_task(task_id_real.0);
        let missing_real = real.patch_task(TaskId(999_999), run(), "operator".to_string()).await.unwrap();
        let missing_mem = mem.patch_task(TaskId(999_999), run(), "operator".to_string()).await.unwrap();
        assert!(!missing_real.won(), "patching a missing task is refused");
        assert_eq!(missing_real.won(), missing_mem.won(), "patch of a missing task");
        // The hook facts are the current agent's (agents A4), and an agent
        // comes from the backfill: a worktree and none.
        let backfilled = instance.call("backfill_agents", &[]);
        assert!(backfilled.status.success(), "{}", describe(&backfilled));
        mem.backfill_agents().unwrap().applied().unwrap();
        wait_for!(rows_real.current_agent(task_id_real).is_some());

        let real_live = real
            .subagent_start(
                task_id_real,
                "agent-a".into(),
                "session-1".into(),
                ts("2026-01-01 00:00:00.000"),
            )
            .await
            .unwrap();
        wait_for!(rows_real
            .task(task_id_real)
            .is_some_and(|t| t.live_subagents == real_live));
        let mem_live = mem
            .subagent_start(
                task_id_mem,
                "agent-a".into(),
                "session-1".into(),
                ts("2026-01-01 00:00:00.000"),
            )
            .await
            .unwrap();
        assert_eq!(real_live, mem_live, "subagent_start live count");
        compare_task(task_id_real.0);

        real.record_pre_tool_use(
            task_id_real,
            SubStatus::Active,
            ts("2026-01-01 00:00:01.000"),
        )
        .await
        .unwrap();
        wait_for!(rows_real
            .task(task_id_real)
            .is_some_and(|t| t.last_pre_tool_use_at.is_some()));
        mem.record_pre_tool_use(
            task_id_mem,
            SubStatus::Active,
            ts("2026-01-01 00:00:01.000"),
        )
        .await
        .unwrap();
        compare_task(task_id_real.0);

        real.record_session_state(task_id_real, true).await.unwrap();
        wait_for!(rows_real
            .task(task_id_real)
            .is_some_and(|t| t.session_busy));
        mem.record_session_state(task_id_mem, true).await.unwrap();
        compare_task(task_id_real.0);

        real.record_notification(
            task_id_real,
            NotificationWrite::Raise,
            ts("2026-01-01 00:00:02.000"),
        )
        .await
        .unwrap();
        wait_for!(rows_real
            .task(task_id_real)
            .is_some_and(|t| t.sub_status == dispatch_tui::models::SubStatus::NeedsInput));
        mem.record_notification(
            task_id_mem,
            NotificationWrite::Raise,
            ts("2026-01-01 00:00:02.000"),
        )
        .await
        .unwrap();
        compare_task(task_id_real.0);

        // A Stop while a subagent is live defers rather than flips.
        let real_deferred = real
            .try_record_stop(task_id_real, ts("2026-01-01 00:00:03.000"), dispatch_tui::models::BackgroundWork::default())
            .await
            .unwrap();
        wait_for!(rows_real.task(task_id_real).is_some_and(|t| t.stop_pending));
        let mem_deferred = mem
            .try_record_stop(task_id_mem, ts("2026-01-01 00:00:03.000"), dispatch_tui::models::BackgroundWork::default())
            .await
            .unwrap();
        assert_eq!(
            real_deferred, mem_deferred,
            "try_record_stop deferred outcome"
        );
        compare_task(task_id_real.0);

        real.record_user_prompt_submit(
            task_id_real,
            ts("2026-01-01 00:00:04.000"),
            ts("2026-01-01 00:00:04.500"),
        )
        .await
        .unwrap();
        wait_for!(rows_real
            .task(task_id_real)
            .is_some_and(|t| !t.stop_pending));
        mem.record_user_prompt_submit(
            task_id_mem,
            ts("2026-01-01 00:00:04.000"),
            ts("2026-01-01 00:00:04.500"),
        )
        .await
        .unwrap();
        compare_task(task_id_real.0);

        let real_stop = real
            .subagent_stop(task_id_real, "agent-a".into(), "session-1".into())
            .await
            .unwrap();
        wait_for!(rows_real
            .task(task_id_real)
            .is_some_and(|t| t.live_subagents == 0));
        let mem_stop = mem
            .subagent_stop(task_id_mem, "agent-a".into(), "session-1".into())
            .await
            .unwrap();
        assert_eq!(real_stop.live, mem_stop.live, "subagent_stop live count");
        assert_eq!(
            real_stop.is_review, mem_stop.is_review,
            "subagent_stop is_review"
        );
        compare_task(task_id_real.0);

        // subagent_clear / subagent_clear_and_void_pending_stop, over a fresh
        // subagent so there is something live to drain.
        real.subagent_start(
            task_id_real,
            "agent-b".into(),
            "session-2".into(),
            ts("2026-01-01 00:00:05.000"),
        )
        .await
        .unwrap();
        wait_for!(rows_real
            .task(task_id_real)
            .is_some_and(|t| t.live_subagents == 1));
        mem.subagent_start(
            task_id_mem,
            "agent-b".into(),
            "session-2".into(),
            ts("2026-01-01 00:00:05.000"),
        )
        .await
        .unwrap();
        compare_task(task_id_real.0);

        let real_cleared = real.subagent_clear(task_id_real).await.unwrap();
        wait_for!(rows_real
            .task(task_id_real)
            .is_some_and(|t| t.live_subagents == 0));
        let mem_cleared = mem.subagent_clear(task_id_mem).await.unwrap();
        assert_eq!(
            real_cleared.live, mem_cleared.live,
            "subagent_clear live count"
        );
        compare_task(task_id_real.0);

        real.subagent_clear_and_void_pending_stop(task_id_real)
            .await
            .unwrap();
        mem.subagent_clear_and_void_pending_stop(task_id_mem)
            .await
            .unwrap();
        compare_task(task_id_real.0);

        // mark_pr_learnings_gate_shown: no board-visible field (bindings-only,
        // per `TaskShape`'s doc comment), so only the outcome parity matters —
        // the write itself is already committed by the time `.await` returns.
        real.mark_pr_learnings_gate_shown(task_id_real, ts("2026-01-01 00:00:06.000"))
            .await
            .unwrap();
        let real_gate_repeat = real
            .mark_pr_learnings_gate_shown(task_id_real, ts("2026-01-01 00:00:07.000"))
            .await
            .unwrap();
        mem.mark_pr_learnings_gate_shown(task_id_mem, ts("2026-01-01 00:00:06.000"))
            .await
            .unwrap();
        let mem_gate_repeat = mem
            .mark_pr_learnings_gate_shown(task_id_mem, ts("2026-01-01 00:00:07.000"))
            .await
            .unwrap();
        assert_eq!(
            real_gate_repeat.won(),
            mem_gate_repeat.won(),
            "repeat PR-learnings-gate outcome"
        );

        // batch_patch_sub_status: no recalculation, ignores a missing id.
        let updates = |task_id: TaskId| {
            vec![
                (task_id, SubStatus::Stale),
                (TaskId(999_999), SubStatus::Active),
            ]
        };
        real.batch_patch_sub_status(updates(task_id_real), "operator".to_string())
            .await
            .unwrap();
        wait_for!(rows_real
            .task(task_id_real)
            .is_some_and(|t| t.sub_status == dispatch_tui::models::SubStatus::Stale));
        mem.batch_patch_sub_status(updates(task_id_mem), "operator".to_string())
            .await
            .unwrap();
        compare_task(task_id_real.0);

        // A background wait (task #99124): a subagent and a shell live at the
        // Stop; the subagent's end leaves the Stop deferred for the shell; an
        // idle_prompt is ignored; the cap then applies it.
        let shell = dispatch_tui::models::BackgroundWork {
            shells: 1,
            ..Default::default()
        };
        real.subagent_start(
            task_id_real,
            "agent-c".into(),
            "session-2".into(),
            ts("2026-01-01 00:00:05.500"),
        )
        .await
        .unwrap();
        wait_for!(rows_real
            .task(task_id_real)
            .is_some_and(|t| t.live_subagents == 1));
        mem.subagent_start(
            task_id_mem,
            "agent-c".into(),
            "session-2".into(),
            ts("2026-01-01 00:00:05.500"),
        )
        .await
        .unwrap();
        let real_waiting = real
            .try_record_stop(task_id_real, ts("2026-01-01 00:00:05.600"), shell)
            .await
            .unwrap();
        wait_for!(rows_real
            .task(task_id_real)
            .is_some_and(|t| t.waiting_on_background()));
        let mem_waiting = mem
            .try_record_stop(task_id_mem, ts("2026-01-01 00:00:05.600"), shell)
            .await
            .unwrap();
        assert_eq!(real_waiting, mem_waiting, "background stop outcome");
        compare_task(task_id_real.0);

        real.subagent_stop(task_id_real, "agent-c".into(), "session-2".into())
            .await
            .unwrap();
        wait_for!(rows_real
            .task(task_id_real)
            .is_some_and(|t| t.live_subagents == 0));
        mem.subagent_stop(task_id_mem, "agent-c".into(), "session-2".into())
            .await
            .unwrap();
        assert!(
            rows_real
                .task(task_id_real)
                .is_some_and(|t| t.status == dispatch_tui::models::TaskStatus::Running
                    && t.waiting_on_background()),
            "the subagent drain must leave a Stop held by background work deferred"
        );
        compare_task(task_id_real.0);

        real.record_notification(
            task_id_real,
            NotificationWrite::RaiseIfNoOwnWorkLive,
            ts("2026-01-01 00:00:05.700"),
        )
        .await
        .unwrap();
        mem.record_notification(
            task_id_mem,
            NotificationWrite::RaiseIfNoOwnWorkLive,
            ts("2026-01-01 00:00:05.700"),
        )
        .await
        .unwrap();
        compare_task(task_id_real.0);

        // The Stop (at 00:00:05.600) is past the module's cap on both
        // stores' own clocks: it applies.
        real.expire_background_wait(task_id_real).await.unwrap();
        wait_for!(rows_real
            .task(task_id_real)
            .is_some_and(|t| t.status == dispatch_tui::models::TaskStatus::Review));
        mem.expire_background_wait(task_id_mem).await.unwrap();
        compare_task(task_id_real.0);

        // `DetectCrashedAgent` on a row the Stop already moved to review: both
        // refuse and write nothing.
        let held = dispatch_tui::models::TmuxWindow::for_task(TaskId(777));
        let other = dispatch_tui::models::TmuxWindow::for_task(TaskId(778));
        // The window a check saw, with the launch each side's board copy shows.
        let seen_on = |rows: &SharedRows, id: TaskId, window: &dispatch_tui::models::TmuxWindow| {
            dispatch_tui::models::WindowSeen {
                window: window.clone(),
                launch: rows.task(id).expect("the task exists").window_launch,
            }
        };
        let seen_real = |w: &dispatch_tui::models::TmuxWindow| seen_on(&rows_real, task_id_real, w);
        let seen_mem = |w: &dispatch_tui::models::TmuxWindow| seen_on(&rows_mem, task_id_mem, w);
        let crash_real = real
            .mark_agent_crashed(task_id_real, seen_real(&held), "operator".to_string())
            .await
            .unwrap()
            .won();
        let crash_mem = mem
            .mark_agent_crashed(task_id_mem, seen_mem(&held), "operator".to_string())
            .await
            .unwrap()
            .won();
        assert!(!crash_real, "a row that left running is not crashed");
        assert_eq!(crash_real, crash_mem, "crash of a row in review");
        compare_task(task_id_real.0);

        // A running row whose agent holds the window.
        let run_in = || bindings::TaskPatch {
            tmux_window: Some(held.as_str().to_string()),
            ..run()
        };
        real.patch_task(task_id_real, run_in(), "operator".to_string()).await.unwrap().applied().unwrap();
        wait_for!(rows_real
            .task(task_id_real)
            .is_some_and(|t| t.status == TaskStatus::Running && t.tmux_window.is_some()));
        mem.patch_task(task_id_mem, run_in(), "operator".to_string()).await.unwrap().applied().unwrap();
        compare_task(task_id_real.0);

        // Another window is refused by both: a resume gave the agent this one.
        let crash_real = real
            .mark_agent_crashed(task_id_real, seen_real(&other), "operator".to_string())
            .await
            .unwrap()
            .won();
        let crash_mem = mem
            .mark_agent_crashed(task_id_mem, seen_mem(&other), "operator".to_string())
            .await
            .unwrap()
            .won();
        assert!(!crash_real, "another window is not crashed");
        assert_eq!(crash_real, crash_mem, "crash for another window");
        compare_task(task_id_real.0);

        // A running row's persist that repeats the held window is no launch
        // (`core.allium: Agent.window_launch`), so a check issued before it
        // still names the live launch.
        let launch_before = seen_real(&held).launch;
        let repeat = || bindings::TaskPatch {
            tmux_window: Some(held.as_str().to_string()),
            title: Some("repeat".into()),
            ..blank_task_patch()
        };
        real.patch_task(task_id_real, repeat(), "operator".to_string()).await.unwrap().applied().unwrap();
        wait_for!(rows_real.task(task_id_real).is_some_and(|t| t.title == "repeat"));
        mem.patch_task(task_id_mem, repeat(), "operator".to_string()).await.unwrap().applied().unwrap();
        compare_task(task_id_real.0);
        assert_eq!(seen_real(&held).launch, launch_before, "a repeat is no launch");
        assert_eq!(seen_mem(&held).launch, seen_real(&held).launch);

        // A live subagent and a deferred Stop, for the crash to void.
        real.subagent_start(
            task_id_real,
            "agent-z".into(),
            "session-9".into(),
            ts("2026-01-01 00:00:09.000"),
        )
        .await
        .unwrap();
        wait_for!(rows_real.task(task_id_real).is_some_and(|t| t.live_subagents == 1));
        mem.subagent_start(
            task_id_mem,
            "agent-z".into(),
            "session-9".into(),
            ts("2026-01-01 00:00:09.000"),
        )
        .await
        .unwrap();
        real.try_record_stop(
            task_id_real,
            ts("2026-01-01 00:00:09.500"),
            dispatch_tui::models::BackgroundWork::default(),
        )
        .await
        .unwrap();
        wait_for!(rows_real.task(task_id_real).is_some_and(|t| t.stop_pending));
        mem.try_record_stop(
            task_id_mem,
            ts("2026-01-01 00:00:09.500"),
            dispatch_tui::models::BackgroundWork::default(),
        )
        .await
        .unwrap();
        compare_task(task_id_real.0);

        // The held window: both crash it in one call.
        let before_crash_real = seen_real(&held);
        let before_crash_mem = seen_mem(&held);
        let crash_real = real
            .mark_agent_crashed(task_id_real, seen_real(&held), "operator".to_string())
            .await
            .unwrap()
            .won();
        wait_for!(rows_real
            .task(task_id_real)
            .is_some_and(|t| t.sub_status == dispatch_tui::models::SubStatus::Crashed));
        let crash_mem = mem
            .mark_agent_crashed(task_id_mem, seen_mem(&held), "operator".to_string())
            .await
            .unwrap()
            .won();
        assert!(crash_real, "the held window is crashed");
        assert_eq!(crash_real, crash_mem, "crash of the held window");
        wait_for!(rows_real
            .task(task_id_real)
            .is_some_and(|t| t.live_subagents == 0 && !t.stop_pending));
        compare_task(task_id_real.0);

        // Again: the window is gone, so both refuse.
        let crash_real = real
            .mark_agent_crashed(task_id_real, seen_real(&held), "operator".to_string())
            .await
            .unwrap()
            .won();
        let crash_mem = mem
            .mark_agent_crashed(task_id_mem, seen_mem(&held), "operator".to_string())
            .await
            .unwrap()
            .won();
        assert!(!crash_real, "a second crash is refused");
        assert_eq!(crash_real, crash_mem, "a second crash");

        // `ForgetWindowOfStoppedAgent`: a running row whose agent holds the
        // window keeps it. A resume reuses the window's name, so the running
        // check is what refuses.
        real.patch_task(task_id_real, run_in(), "operator".to_string()).await.unwrap().applied().unwrap();
        wait_for!(rows_real
            .task(task_id_real)
            .is_some_and(|t| t.tmux_window.is_some()));
        mem.patch_task(task_id_mem, run_in(), "operator".to_string()).await.unwrap().applied().unwrap();
        compare_task(task_id_real.0);
        // A late `WindowGone` from a check issued before the crash names the
        // same window but the earlier launch: both refuse, and the resumed
        // agent stays live.
        let crash_real = real
            .mark_agent_crashed(task_id_real, before_crash_real, "operator".to_string())
            .await
            .unwrap()
            .won();
        let crash_mem = mem
            .mark_agent_crashed(task_id_mem, before_crash_mem, "operator".to_string())
            .await
            .unwrap()
            .won();
        assert!(!crash_real, "a window from an earlier launch is not crashed");
        assert_eq!(crash_real, crash_mem, "crash from an earlier launch");
        compare_task(task_id_real.0);
        let release_real = real
            .release_agent_window(task_id_real, seen_real(&held), "operator".to_string())
            .await
            .unwrap()
            .won();
        let release_mem = mem
            .release_agent_window(task_id_mem, seen_mem(&held), "operator".to_string())
            .await
            .unwrap()
            .won();
        assert!(!release_real, "a running row keeps its window");
        assert_eq!(release_real, release_mem, "release of a running row");
        compare_task(task_id_real.0);

        // A stopped row holding the window.
        let stopped = || bindings::TaskPatch {
            status: Some("review".into()),
            sub_status: Some("awaiting_review".into()),
            ..blank_task_patch()
        };
        real.patch_task(task_id_real, stopped(), "operator".to_string()).await.unwrap().applied().unwrap();
        wait_for!(rows_real
            .task(task_id_real)
            .is_some_and(|t| t.status == TaskStatus::Review));
        mem.patch_task(task_id_mem, stopped(), "operator".to_string()).await.unwrap().applied().unwrap();
        compare_task(task_id_real.0);

        // Another window is refused by both.
        let release_real = real
            .release_agent_window(task_id_real, seen_real(&other), "operator".to_string())
            .await
            .unwrap()
            .won();
        let release_mem = mem
            .release_agent_window(task_id_mem, seen_mem(&other), "operator".to_string())
            .await
            .unwrap()
            .won();
        assert!(!release_real, "another window is not released");
        assert_eq!(release_real, release_mem, "release of another window");
        compare_task(task_id_real.0);

        // The held window: both release it, and only it.
        let release_real = real
            .release_agent_window(task_id_real, seen_real(&held), "operator".to_string())
            .await
            .unwrap()
            .won();
        wait_for!(rows_real
            .task(task_id_real)
            .is_some_and(|t| t.tmux_window.is_none()));
        let release_mem = mem
            .release_agent_window(task_id_mem, seen_mem(&held), "operator".to_string())
            .await
            .unwrap()
            .won();
        assert!(release_real, "the held window is released");
        assert_eq!(release_real, release_mem, "release of the held window");
        compare_task(task_id_real.0);

        // Again: the window is gone, so both refuse.
        let release_real = real
            .release_agent_window(task_id_real, seen_real(&held), "operator".to_string())
            .await
            .unwrap()
            .won();
        let release_mem = mem
            .release_agent_window(task_id_mem, seen_mem(&held), "operator".to_string())
            .await
            .unwrap()
            .won();
        assert!(!release_real, "a second release is refused");
        assert_eq!(release_real, release_mem, "a second release");

        // Every hook write requires the caller to act for the task's host
        // (`agent-health.allium`, "Hook-Based Status Transitions"). A host
        // nobody registered has no owner, so both sides refuse every hook
        // write to a task it holds, and write nothing.
        let held = || bindings::Task {
            host: "host-unregistered".into(),
            ..own_task_in_epic(epic_id_real)
        };
        let held_real = real.create_task(held(), "operator".to_string()).await.unwrap();
        wait_for!(rows_real.task(held_real).is_some());
        mem.align_next_task_id(held_real.0);
        let held_mem = mem
            .create_task(bindings::Task {
                epic_id: epic_id_mem,
                ..held()
            }, "operator".to_string())
            .await
            .unwrap();
        // Running, so Stop's refusal is the host check and not the status.
        real.patch_task(held_real, run(), "operator".to_string()).await.unwrap().applied().unwrap();
        wait_for!(rows_real
            .task(held_real)
            .is_some_and(|t| t.status == TaskStatus::Running));
        mem.patch_task(held_mem, run(), "operator".to_string()).await.unwrap().applied().unwrap();
        compare_task(held_real.0);
        let later = ts("2026-01-01 02:00:00.000");
        for (caller, id) in [
            (&real as &dyn ReducerCaller, held_real),
            (&mem as &dyn ReducerCaller, held_mem),
        ] {
            // Stop reads a refusal as a no-op (`None`), on both sides.
            assert_eq!(
                caller
                    .try_record_stop(id, later, dispatch_tui::models::BackgroundWork::default())
                    .await
                    .unwrap(),
                None
            );
            let refused = [
                caller.record_pre_tool_use(id, SubStatus::Active, later).await.unwrap(),
                caller
                    .record_notification(id, NotificationWrite::Raise, later)
                    .await
                    .unwrap(),
                caller.record_user_prompt_submit(id, later, later).await.unwrap(),
                caller.subagent_clear_and_void_pending_stop(id).await.unwrap(),
            ];
            // The detach's draining clear refuses too, as an error.
            assert!(caller.subagent_clear(id).await.is_err());
            for outcome in &refused {
                assert!(!outcome.won(), "a hook write on a host nobody owns: {outcome:?}");
            }
            assert!(caller
                .subagent_start(id, "agent-x".into(), "session-x".into(), later)
                .await
                .is_err());
            assert!(caller
                .subagent_stop(id, "agent-x".into(), "session-x".into())
                .await
                .is_err());
        }
        compare_task(held_real.0);
        // Out of the epic's way before the scenario deletes it.
        real.patch_task(held_real, mark_done(), "operator".to_string()).await.unwrap();
        wait_for!(rows_real
            .task(held_real)
            .is_some_and(|t| t.status == TaskStatus::Done));
        mem.patch_task(held_mem, mark_done(), "operator".to_string()).await.unwrap();
        real.delete_task(held_real).await.unwrap().applied().unwrap();
        wait_for!(rows_real.task(held_real).is_none());
        mem.delete_task(held_mem).await.unwrap().applied().unwrap();
        assert!(rows_mem.task(held_mem).is_none());

        // -- work packages (`work-packages.allium`) -----------------------------
        // `updated_at` is the store's own clock on a patch, so it is left out
        // of the comparison, on `SameEndState`'s reasoning.
        //
        // The real store's auto-inc ids are not dense (a fresh block of 4096
        // after a restart or reallocation), so ids are never compared across
        // the two sides. Shapes and links name a package by its creation
        // order, and a returned id is checked to be the newest row on its
        // own side.
        type PackageShape = (String, String, Option<i64>, Option<String>);
        let package_shapes = |rows: &SharedRows| -> Vec<PackageShape> {
            rows.work_packages()
                .into_iter()
                .map(|p| (p.title, p.description, p.sort_order, p.created_by))
                .collect()
        };
        let package_links = |rows: &SharedRows| -> Vec<(usize, dispatch_tui::models::WorkPackageItem)> {
            let mut ids: Vec<_> = rows.work_packages().into_iter().map(|p| p.id).collect();
            ids.sort();
            rows.work_package_links()
                .into_iter()
                .map(|l| {
                    (
                        ids.iter().position(|id| *id == l.work_package_id),
                        l.item,
                    )
                })
                .map(|(pos, item)| (pos.unwrap_or(usize::MAX), item))
                .collect()
        };
        let is_newest_package = |rows: &SharedRows, id: dispatch_tui::models::WorkPackageId| {
            rows.work_packages().iter().map(|p| p.id).max() == Some(id)
        };
        let package_row = || bindings::WorkPackage {
            id: 0,
            title: "  Window 1 ".into(),
            description: "the plan".into(),
            sort_order: None,
            created_by: accepted.identity.clone(),
            created_at: "2026-01-01 00:00:00.000".into(),
            updated_at: "2026-01-01 00:00:00.000".into(),
            workspace_id: 0,
            visibility: "public".into(),
        };
        let package_real = real.create_work_package(package_row()).await.unwrap();
        wait_for!(!rows_real.work_packages().is_empty());
        let package_mem = mem.create_work_package(package_row()).await.unwrap();
        assert!(is_newest_package(&rows_real, package_real));
        assert!(is_newest_package(&rows_mem, package_mem));
        assert_eq!(package_shapes(&rows_real), package_shapes(&rows_mem));

        let blank = bindings::WorkPackage {
            title: "  ".into(),
            ..package_row()
        };
        assert!(real.create_work_package(blank.clone()).await.is_err());
        assert!(mem.create_work_package(blank).await.is_err());

        let task_item = dispatch_tui::models::WorkPackageItem::Task(task_id_real);
        let epic_item = dispatch_tui::models::WorkPackageItem::Epic(EpicId(epic_id_real));
        for item in [task_item, epic_item, task_item] {
            let r = real
                .link_work_package_item(package_real, item)
                .await
                .unwrap();
            let m = mem.link_work_package_item(package_mem, item).await.unwrap();
            assert_eq!(r.won(), m.won(), "link {item:?}");
        }
        wait_for!(rows_real.work_package_links().len() == 2);
        assert_eq!(
            package_links(&rows_real),
            package_links(&rows_mem),
            "links after linking"
        );

        let unknown = dispatch_tui::models::WorkPackageItem::Task(TaskId(987_654));
        let r = real
            .link_work_package_item(package_real, unknown)
            .await
            .unwrap();
        let m = mem
            .link_work_package_item(package_mem, unknown)
            .await
            .unwrap();
        assert!(!r.won(), "a link to an unknown task is refused");
        assert_eq!(r.won(), m.won(), "link to an unknown task");

        for _ in 0..2 {
            let r = real
                .unlink_work_package_item(package_real, epic_item)
                .await
                .unwrap();
            let m = mem
                .unlink_work_package_item(package_mem, epic_item)
                .await
                .unwrap();
            assert_eq!(r.won(), m.won(), "unlink");
        }
        wait_for!(rows_real.work_package_links().len() == 1);
        assert_eq!(
            package_links(&rows_real),
            package_links(&rows_mem)
        );

        let rename = || bindings::WorkPackagePatch {
            title: Some(" Window 2".into()),
            description: None,
            sort_order: None,
        };
        real.patch_work_package(package_real, rename())
            .await
            .unwrap();
        wait_for!(rows_real
            .work_packages()
            .first()
            .is_some_and(|p| p.title == "Window 2"));
        mem.patch_work_package(package_mem, rename()).await.unwrap();
        assert_eq!(package_shapes(&rows_real), package_shapes(&rows_mem));

        // The manual order is the patch's third field: written when given,
        // left alone when not (`work-packages.allium: UpdateWorkPackage`).
        let reorder = || bindings::WorkPackagePatch {
            title: None,
            description: None,
            sort_order: Some(5),
        };
        real.patch_work_package(package_real, reorder())
            .await
            .unwrap();
        wait_for!(rows_real
            .work_packages()
            .first()
            .is_some_and(|p| p.sort_order == Some(5)));
        mem.patch_work_package(package_mem, reorder())
            .await
            .unwrap();
        assert_eq!(package_shapes(&rows_real), package_shapes(&rows_mem));
        assert_eq!(package_shapes(&rows_real)[0].2, Some(5));

        let missing = dispatch_tui::models::WorkPackageId(987_654);
        let r = real.patch_work_package(missing, rename()).await.unwrap();
        let m = mem.patch_work_package(missing, rename()).await.unwrap();
        assert!(!r.won(), "patching a missing package is refused");
        assert_eq!(r.won(), m.won(), "patch of a missing package");

        // The atomic twins: package and links (or patch, unlinks and links)
        // in one transaction on both sides.
        let with_links_real = real
            .create_work_package_with_links(package_row(), vec![task_item, epic_item, task_item])
            .await
            .unwrap();
        wait_for!(rows_real.work_packages().len() == 2);
        let with_links_mem = mem
            .create_work_package_with_links(package_row(), vec![task_item, epic_item, task_item])
            .await
            .unwrap();
        assert!(
            is_newest_package(&rows_real, with_links_real),
            "real: id of a create with links"
        );
        assert!(
            is_newest_package(&rows_mem, with_links_mem),
            "memory: id of a create with links"
        );
        wait_for!(rows_real.work_package_links().len() == 3);
        assert_eq!(package_shapes(&rows_real), package_shapes(&rows_mem));
        assert_eq!(
            package_links(&rows_real),
            package_links(&rows_mem),
            "links after a create with links"
        );

        // A missing item mid-list refuses the whole call: no package, no link.
        let bad_links = vec![task_item, unknown, epic_item];
        let r = real
            .create_work_package_with_links(package_row(), bad_links.clone())
            .await;
        let m = mem
            .create_work_package_with_links(package_row(), bad_links)
            .await;
        assert!(
            r.is_err() && m.is_err(),
            "a missing item refuses the create"
        );
        let blank_row = bindings::WorkPackage {
            title: " ".into(),
            ..package_row()
        };
        assert!(real
            .create_work_package_with_links(blank_row.clone(), vec![])
            .await
            .is_err());
        assert!(mem
            .create_work_package_with_links(blank_row, vec![])
            .await
            .is_err());
        assert_eq!(package_shapes(&rows_real), package_shapes(&rows_mem));
        assert_eq!(
            package_links(&rows_real),
            package_links(&rows_mem),
            "a refused create writes no link"
        );

        let retitle = || bindings::WorkPackagePatch {
            title: Some(" Window 3".into()),
            description: None,
            sort_order: None,
        };
        let r = real
            .update_work_package_with_links(
                with_links_real,
                retitle(),
                vec![task_item],
                vec![],
            )
            .await
            .unwrap();
        let m = mem
            .update_work_package_with_links(
                with_links_mem,
                retitle(),
                vec![task_item],
                vec![],
            )
            .await
            .unwrap();
        assert!(r.won() && m.won(), "a valid update is applied");
        wait_for!(rows_real.work_package_links().len() == 2);
        assert_eq!(package_shapes(&rows_real), package_shapes(&rows_mem));
        assert_eq!(
            package_links(&rows_real),
            package_links(&rows_mem),
            "links after an update with links"
        );

        // Refused calls change nothing: a missing item mid-list, the same item
        // in both lists, a missing package.
        let refusals = |package: dispatch_tui::models::WorkPackageId| {
            vec![
                (package, vec![epic_item], vec![task_item, unknown]),
                (package, vec![epic_item], vec![epic_item]),
                (
                    dispatch_tui::models::WorkPackageId(987_654),
                    vec![],
                    vec![task_item],
                ),
            ]
        };
        for ((pr, ur, lr), (pm, um, lm)) in refusals(with_links_real)
            .into_iter()
            .zip(refusals(with_links_mem))
        {
            let r = real
                .update_work_package_with_links(pr, retitle(), ur, lr)
                .await
                .unwrap();
            let m = mem
                .update_work_package_with_links(pm, retitle(), um, lm)
                .await
                .unwrap();
            assert!(!r.won() && !m.won(), "refused update");
        }
        assert_eq!(package_shapes(&rows_real), package_shapes(&rows_mem));
        assert_eq!(
            package_links(&rows_real),
            package_links(&rows_mem),
            "a refused update writes no link"
        );

        // Later steps count on the first package being the only one.
        real.delete_work_package(with_links_real).await.unwrap();
        wait_for!(rows_real.work_packages().len() == 1);
        mem.delete_work_package(with_links_mem).await.unwrap();
        assert_eq!(package_shapes(&rows_real), package_shapes(&rows_mem));

        // -- poll ownership (agent_state) ----------------------------------------
        real.claim_poll_owner(PollScopeId::Task(task_id_real), "host-a".into())
            .await
            .unwrap();
        wait_for!(rows_real
            .poll_owner(PollScopeId::Task(task_id_real))
            .is_some());
        mem.claim_poll_owner(PollScopeId::Task(task_id_mem), "host-a".into())
            .await
            .unwrap();
        assert_eq!(
            rows_real.poll_owner(PollScopeId::Task(task_id_real)),
            rows_mem.poll_owner(PollScopeId::Task(task_id_mem)),
            "poll_owner after claim"
        );

        // A second claim leaves the existing owner alone.
        real.claim_poll_owner(PollScopeId::Task(task_id_real), "host-b".into())
            .await
            .unwrap();
        mem.claim_poll_owner(PollScopeId::Task(task_id_mem), "host-b".into())
            .await
            .unwrap();
        assert_eq!(
            rows_real.poll_owner(PollScopeId::Task(task_id_real)),
            rows_mem.poll_owner(PollScopeId::Task(task_id_mem)),
            "poll_owner unchanged after a second claim"
        );

        real.override_poll_owner(PollScopeId::Task(task_id_real), "host-b".into())
            .await
            .unwrap();
        wait_for!(rows_real
            .poll_owner(PollScopeId::Task(task_id_real))
            .is_some_and(|p| p.host == "host-b"));
        mem.override_poll_owner(PollScopeId::Task(task_id_mem), "host-b".into())
            .await
            .unwrap();
        assert_eq!(
            rows_real.poll_owner(PollScopeId::Task(task_id_real)),
            rows_mem.poll_owner(PollScopeId::Task(task_id_mem)),
            "poll_owner after override"
        );

        // -- host registry (agent_state) -----------------------------------------
        // No board-visible reader on either side (see `SharedRows`'s own
        // comment on `hosts`), so only outcome parity is comparable here.
        let real_host = real
            .register_host("conformance-host".into(), "label".into(), String::new())
            .await
            .unwrap();
        let mem_host = mem
            .register_host("conformance-host".into(), "label".into(), String::new())
            .await
            .unwrap();
        assert_eq!(real_host.won(), mem_host.won(), "register_host");
        let real_host_empty = real
            .register_host(String::new(), "label".into(), String::new())
            .await
            .unwrap();
        let mem_host_empty = mem
            .register_host(String::new(), "label".into(), String::new())
            .await
            .unwrap();
        assert_eq!(
            real_host_empty.won(),
            mem_host_empty.won(),
            "register_host with an empty id"
        );

        // -- feed ingestion + repo-group/managed-role epics (agent_state) --------
        // `title` (not just `feed_command`) must differ from every other epic
        // this scenario creates: `create_epic`'s id read-back matches on
        // `(title, parent_epic_id, created_at, created_by)`
        // (`matches_created_epic`, src/sync/sdk_connector.rs) — NOT on
        // `feed_command` — so an otherwise-`blank_epic()` fixture would
        // collide with `epic_id_real`/`epic2_id_real` and read back the
        // wrong id.
        //
        // `created_by` must be this connection's OWN identity, not the
        // literal `"tester"` `blank_epic()` defaults to: nothing here follows
        // the new epic, so the `own_epics` view is what makes it visible for
        // the id read-back at all.
        let feed_epic = |parent_epic_id: i64| bindings::Epic {
            title: "feed epic".into(),
            feed_command: "some-command".into(),
            parent_epic_id,
            created_by: accepted.identity.clone(),
            ..blank_epic()
        };
        let feed_epic_id_real = real.create_epic(feed_epic(epic_id_real)).await.unwrap().0;
        wait_for!(rows_real.epic(EpicId(feed_epic_id_real)).is_some());
        mem.align_next_epic_id(feed_epic_id_real);
        let feed_epic_id_mem = mem.create_epic(feed_epic(epic_id_mem)).await.unwrap().0;

        let feed_item = |external_id: &str| bindings::FeedIngestItem {
            item: bindings::FeedTaskUpsertItem {
                external_id: external_id.into(),
                title: "feed task".into(),
                description: String::new(),
                repo_path: "/repo".into(),
                status: "backlog".into(),
                sub_status: "none".into(),
                base_branch: "main".into(),
                tag: String::new(),
                labels: "[]".into(),
                sort_order: None,
                url: String::new(),
                url_type: String::new(),
                wrap_up_mode: String::new(),
            },
            signals: Vec::new(),
        };
        // `created_by` is this connection's own identity here too: a feed
        // task's home epic (`feed_epic_id_real`) is not a followed epic, so
        // only the `own_tasks` view makes the inserted rows arrive on this
        // subscription at all.
        real.ingest_feed(
            EpicId(feed_epic_id_real),
            vec![feed_item("feed-a"), feed_item("feed-b")],
            false,
            accepted.identity.clone(),
            "host-a".into(),
        )
        .await
        .unwrap();
        wait_for!(rows_real.tasks_for_epic(EpicId(feed_epic_id_real)).len() == 2);
        mem.ingest_feed(
            EpicId(feed_epic_id_mem),
            vec![feed_item("feed-a"), feed_item("feed-b")],
            false,
            "conformance".into(),
            "host-a".into(),
        )
        .await
        .unwrap();
        assert_eq!(
            rows_real.tasks_for_epic(EpicId(feed_epic_id_real)).len(),
            rows_mem.tasks_for_epic(EpicId(feed_epic_id_mem)).len(),
            "feed task count after first upsert"
        );

        // Non-additive: absent items are removed.
        real.ingest_feed(
            EpicId(feed_epic_id_real),
            vec![feed_item("feed-a")],
            false,
            accepted.identity.clone(),
            "host-a".into(),
        )
        .await
        .unwrap();
        wait_for!(rows_real.tasks_for_epic(EpicId(feed_epic_id_real)).len() == 1);
        mem.ingest_feed(
            EpicId(feed_epic_id_mem),
            vec![feed_item("feed-a")],
            false,
            "conformance".into(),
            "host-a".into(),
        )
        .await
        .unwrap();
        assert_eq!(
            rows_real.tasks_for_epic(EpicId(feed_epic_id_real)).len(),
            rows_mem.tasks_for_epic(EpicId(feed_epic_id_mem)).len(),
            "feed task count after stale-delete"
        );

        // An empty emission reconciles the feed epic down to nothing.
        real.ingest_feed(
            EpicId(feed_epic_id_real),
            vec![],
            false,
            accepted.identity.clone(),
            "host-a".into(),
        )
        .await
        .unwrap();
        wait_for!(rows_real
            .tasks_for_epic(EpicId(feed_epic_id_real))
            .is_empty());
        mem.ingest_feed(
            EpicId(feed_epic_id_mem),
            vec![],
            false,
            "conformance".into(),
            "host-a".into(),
        )
        .await
        .unwrap();
        assert!(rows_mem.tasks_for_epic(EpicId(feed_epic_id_mem)).is_empty());

        // -- retirement on delete_task (agent_state) -----------------------------
        // Retirement only fires from the guarded `delete_task`, never from a
        // feed's own stale-reconciliation delete — see the module's own
        // `delete_stale_feed_tasks_in_epic` vs. `delete_task_side_effects`.
        real.ingest_feed(
            EpicId(feed_epic_id_real),
            vec![feed_item("retire-me")],
            false,
            accepted.identity.clone(),
            "host-a".into(),
        )
        .await
        .unwrap();
        wait_for!(!rows_real
            .tasks_for_epic(EpicId(feed_epic_id_real))
            .is_empty());
        mem.ingest_feed(
            EpicId(feed_epic_id_mem),
            vec![feed_item("retire-me")],
            false,
            "conformance".into(),
            "host-a".into(),
        )
        .await
        .unwrap();
        let retire_task_real = rows_real.tasks_for_epic(EpicId(feed_epic_id_real))[0].id;
        let retire_task_mem = rows_mem.tasks_for_epic(EpicId(feed_epic_id_mem))[0].id;
        real.patch_task(retire_task_real, mark_done(), "operator".to_string())
            .await
            .unwrap();
        wait_for!(rows_real
            .task(retire_task_real)
            .is_some_and(|t| t.status == TaskStatus::Done));
        mem.patch_task(retire_task_mem, mark_done(), "operator".to_string()).await.unwrap();
        real.delete_task(retire_task_real).await.unwrap().applied().unwrap();
        wait_for!(rows_real.task(retire_task_real).is_none());
        mem.delete_task(retire_task_mem).await.unwrap().applied().unwrap();
        // The retired record is private to the module (no view serves it), so
        // the pair is compared by what it does: ingesting the retired item
        // again inserts nothing.
        real.ingest_feed(
            EpicId(feed_epic_id_real),
            vec![feed_item("retire-me")],
            false,
            accepted.identity.clone(),
            "host-a".into(),
        )
        .await
        .unwrap();
        mem.ingest_feed(
            EpicId(feed_epic_id_mem),
            vec![feed_item("retire-me")],
            false,
            "conformance".into(),
            "host-a".into(),
        )
        .await
        .unwrap();
        assert_eq!(
            rows_real.tasks_for_epic(EpicId(feed_epic_id_real)).len(),
            rows_mem.tasks_for_epic(EpicId(feed_epic_id_mem)).len(),
            "a retired feed item is not ingested again"
        );

        real.delete_epic(EpicId(feed_epic_id_real)).await.unwrap().applied().unwrap();
        wait_for!(rows_real.epic(EpicId(feed_epic_id_real)).is_none());
        mem.delete_epic(EpicId(feed_epic_id_mem)).await.unwrap().applied().unwrap();

        // -- delete_task's learnings cascade (learnings, task #5003) ----------------
        // `delete_task_side_effects`'s learnings half: a sourced learning is
        // detached (`SET NULL`) rather than deleted, and every retrieval
        // recorded against the doomed task is dropped.
        let sourced_real = real
            .create_learning(bindings::Learning {
                source_task_id: Some(task_id_real.0),
                ..blank_learning()
            })
            .await
            .unwrap();
        wait_for!(rows_real.learning(sourced_real).is_some());
        mem.align_next_learning_id(sourced_real.0);
        let sourced_mem = mem
            .create_learning(bindings::Learning {
                source_task_id: Some(task_id_mem.0),
                ..blank_learning()
            })
            .await
            .unwrap();
        real.record_learning_retrieval(task_id_real, sourced_real, RetrievalSource::QueryLearnings)
            .await
            .unwrap();
        wait_for!(!rows_real.retrievals_for_task(task_id_real).is_empty());
        mem.record_learning_retrieval(task_id_mem, sourced_mem, RetrievalSource::QueryLearnings)
            .await
            .unwrap();

        // -- delete_task, then delete_epic ---------------------------------------
        // task #4971 added `delete_task`'s `requires: task.status = done` guard
        // (spacetime/module/src/lib.rs::delete_task) — this scenario predates
        // that guard, so the task must be marked done first or the real side
        // refuses the delete while the (guard-unaware) mem side does not.
        real.patch_task(task_id_real, mark_done(), "operator".to_string()).await.unwrap();
        wait_for!(rows_real
            .task(task_id_real)
            .is_some_and(|t| t.status == TaskStatus::Done));
        mem.patch_task(task_id_mem, mark_done(), "operator".to_string()).await.unwrap();
        compare_task(task_id_real.0);
        compare_epic(epic_id_real);

        real.delete_task(task_id_real).await.unwrap().applied().unwrap();
        wait_for!(rows_real.task(task_id_real).is_none());
        mem.delete_task(task_id_mem).await.unwrap().applied().unwrap();
        assert!(rows_mem.task(task_id_mem).is_none());
        compare_epic(epic_id_real);

        // `work-packages.allium: DeletingAnItemRemovesItsLinks` — the task was
        // the package's last link.
        wait_for!(rows_real.work_package_links().is_empty());
        assert!(rows_mem.work_package_links().is_empty());
        real.delete_work_package(package_real).await.unwrap();
        wait_for!(rows_real.work_packages().is_empty());
        mem.delete_work_package(package_mem).await.unwrap();
        assert!(rows_mem.work_packages().is_empty());

        // ArchiveDeletedTask: the learning keeps naming its archived source.
        wait_for!(rows_real
            .learning(sourced_real)
            .is_some_and(|l| l.source_task_id == Some(task_id_real)));
        compare_learning(sourced_real);
        assert!(rows_real.retrievals_for_task(task_id_real).is_empty());
        assert!(rows_mem.retrievals_for_task(task_id_mem).is_empty());

        real.delete_epic(EpicId(epic_id_real)).await.unwrap().applied().unwrap();
        wait_for!(rows_real.epic(EpicId(epic_id_real)).is_none());
        mem.delete_epic(EpicId(epic_id_mem)).await.unwrap().applied().unwrap();
        assert!(rows_mem.epic(EpicId(epic_id_mem)).is_none());

        real.delete_epic(EpicId(epic2_id_real)).await.unwrap().applied().unwrap();
        wait_for!(rows_real.epic(EpicId(epic2_id_real)).is_none());
        mem.delete_epic(EpicId(epic2_id_mem)).await.unwrap().applied().unwrap();
        assert!(rows_mem.epic(EpicId(epic2_id_mem)).is_none());
    });
}
