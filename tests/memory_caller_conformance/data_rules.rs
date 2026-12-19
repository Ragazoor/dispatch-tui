use super::*;

/// The module's `MAX_EPIC_DEPTH`, which a delete refuses to walk past.
const MODULE_MAX_EPIC_DEPTH: usize = 64;

/// The task and epic data rules the reducers hold
/// are enforced identically by `MemoryReducerCaller`.
///
/// The twin calls the module's own pure rule functions, so the verdicts agree
/// by construction; what this checks is the part written by hand on each side —
/// routing a task into its repo sub-epic, rerouting on a repo change, cleaning
/// up the emptied sub-epic, and `regroup_epic`/`flatten_epic` — and that a
/// refusal leaves the same state behind.
#[test]
fn memory_caller_enforces_the_same_data_rules_as_the_real_reducers() {
    if !spacetime_available_or_skip() {
        return;
    }

    let instance = Instance::published("memory-caller-rules");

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
        // Epics the scenario creates are seen through `own_creations`
        // (`created_by = identity`), so the twin writes as the same identity.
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
        let same_epic = |id: u128| {
            let shape = |rows: &SharedRows| {
                rows.epic(EpicId(id)).map(|e| EpicShape {
                    created_at: chrono::DateTime::UNIX_EPOCH,
                    ..epic_shape(&e)
                })
            };
            assert_eq!(shape(&rows_real), shape(&rows_mem), "epic {id}");
        };
        let same_task = |id: u128| {
            assert_eq!(
                rows_real.task(TaskId(id)).map(|t| task_shape(&t)),
                rows_mem.task(TaskId(id)).map(|t| task_shape(&t)),
                "task {id}"
            );
        };
        // Both refused, with the same reason, and nothing changed.
        let refused = |real: ReducerOutcome, mem: ReducerOutcome| -> String {
            match (real, mem) {
                (ReducerOutcome::Refused(r), ReducerOutcome::Refused(m)) => {
                    assert!(
                        r.contains(&m) || m.contains(&r),
                        "real {r:?} vs memory {m:?}"
                    );
                    m
                }
                other => panic!("both sides must refuse, got {other:?}"),
            }
        };

        // -- a grouped root, and a task created in it ---------------------------
        // obligation: rule-success.DefaultTaskModelIsAKnownAlias
        let grouped = bindings::Epic {
            default_task_model: "gpt-6.2-astra".into(),
            group_by_repo: true,
            created_by: identity.clone(),
            ..blank_epic()
        };
        let root = real.create_epic(grouped.clone()).await.unwrap().0;
        wait_for!(rows_real.epic(EpicId(root)).is_some());
        mem.align_next_epic_id(root);
        assert_eq!(mem.create_epic(grouped).await.unwrap().0, root);

        let in_root = |repo: &str| bindings::Task {
            repo_path: repo.into(),
            created_by: identity.clone(),
            ..blank_task_in_epic(root)
        };
        // A new group consumes the last rank, then the task cannot get one.
        // Neither the group nor any other row may survive the refusal.
        let last = bindings::Epic {
            title: "last".into(),
            created_by: identity.clone(),
            sort_order: Some(i64::MAX - 1),
            ..blank_epic()
        };
        let last = create_epic_both(&real, &mem, &rows_real, &rows_mem, last).await;
        for (caller, rows) in [
            (&real as &dyn ReducerCaller, &rows_real),
            (&mem as &dyn ReducerCaller, &rows_mem),
        ] {
            let before = (rows.epics(), rows.tasks());
            let err = caller
                .create_task(in_root("/x/overflow"), "operator".into())
                .await
                .unwrap_err();
            assert!(
                err.to_string().contains("no higher card rank is available"),
                "{err}"
            );
            assert_eq!((rows.epics(), rows.tasks()), before);
            caller
                .delete_epic(last, vec![])
                .await
                .unwrap()
                .applied()
                .unwrap();
        }
        wait_for!(rows_real.epic(last).is_none());

        let task = real
            .create_task(in_root("/x/alpha"), "operator".to_string())
            .await
            .unwrap();
        wait_for!(rows_real.task(task).is_some());
        mem.align_next_epic_id(rows_real.task(task).unwrap().epic_id.unwrap().0);
        mem.align_next_task_id(task.0);
        assert_eq!(
            mem.create_task(in_root("/x/alpha"), "operator".to_string())
                .await
                .unwrap(),
            task
        );
        same_task(task.0);
        let sub = rows_real.task(task).unwrap().epic_id.unwrap().0;
        assert_eq!(
            rows_real.task(task).unwrap().model,
            Some(dispatch_tui::models::TaskModel::Gpt62Astra)
        );
        assert_ne!(sub, root, "the task was routed into a repo sub-epic");
        wait_for!(rows_real.epic(EpicId(sub)).is_some());
        same_epic(sub);
        same_epic(root);

        // Ownership is checked before a create gets an id. The task key is
        // still nil, and the epic is the group the task was routed into.
        for caller in [&real as &dyn ReducerCaller, &mem] {
            let surplus_owner = bindings::Task {
                owner: identity.clone(),
                ..in_root("/x/alpha")
            };
            let why = caller
                .create_task(surplus_owner, "operator".into())
                .await
                .unwrap_err()
                .to_string();
            let (prefix, epic) = why.split_once("task is in ").unwrap();
            assert!(prefix.ends_with(&format!("task {}: ", TaskId(0))), "{why}");
            assert_eq!(refusal_id::<EpicId>(epic), EpicId(sub));
        }

        // -- sub-status legality -------------------------------------------------
        let illegal = bindings::TaskPatch {
            sub_status: Some("active".into()),
            ..blank_task_patch()
        };
        let why = refused(
            real.patch_task(task, illegal.clone(), "operator".to_string())
                .await
                .unwrap(),
            mem.patch_task(task, illegal, "operator".to_string())
                .await
                .unwrap(),
        );
        assert!(why.contains("sub_status 'active' is not valid for status 'backlog'"));
        same_task(task.0);

        // -- an insert is judged on its pair (InsertedTaskSubStatusMustFit) -----
        let unfit_insert = bindings::Task {
            sub_status: "active".into(),
            ..in_root("/x/alpha")
        };
        let real_why = real
            .create_task(unfit_insert.clone(), "operator".to_string())
            .await
            .expect_err("the store refuses an unfit insert")
            .to_string();
        let mem_why = mem
            .create_task(unfit_insert, "operator".to_string())
            .await
            .expect_err("the memory caller refuses it too")
            .to_string();
        for why in [&real_why, &mem_why] {
            assert!(
                why.contains("sub_status 'active' is not valid for status 'backlog'"),
                "{why}"
            );
        }
        same_task(task.0);

        // -- unknown status (spacetime-seed.allium: StoreRefusesUnknownStatus) --
        let unknown_task_status = bindings::TaskPatch {
            status: Some("archived".into()),
            ..blank_task_patch()
        };
        let why = refused(
            real.patch_task(task, unknown_task_status.clone(), "operator".to_string())
                .await
                .unwrap(),
            mem.patch_task(task, unknown_task_status, "operator".to_string())
                .await
                .unwrap(),
        );
        assert!(why.contains("unknown status \"archived\""), "{why}");
        assert_eq!(refusal_id::<TaskId>(&why), task);
        same_task(task.0);

        // -- a base branch is a branch name (tasks.allium: BaseBranchIsABranchName)
        let option_as_base = bindings::TaskPatch {
            base_branch: Some("--octopus".into()),
            ..blank_task_patch()
        };
        let why = refused(
            real.patch_task(task, option_as_base.clone(), "operator".to_string())
                .await
                .unwrap(),
            mem.patch_task(task, option_as_base, "operator".to_string())
                .await
                .unwrap(),
        );
        assert!(
            why.contains("'--octopus' is not a valid branch name"),
            "{why}"
        );
        assert_eq!(refusal_id::<TaskId>(&why), task);
        same_task(task.0);
        let option_as_base_insert = bindings::Task {
            base_branch: "--octopus".into(),
            ..in_root("/x/alpha")
        };
        let real_why = real
            .create_task(option_as_base_insert.clone(), "operator".to_string())
            .await
            .expect_err("the store refuses an option as a base branch")
            .to_string();
        let mem_why = mem
            .create_task(option_as_base_insert, "operator".to_string())
            .await
            .expect_err("the memory caller refuses it too")
            .to_string();
        for why in [&real_why, &mem_why] {
            assert!(
                why.contains("'--octopus' is not a valid branch name"),
                "{why}"
            );
        }

        // -- a model is a known alias (tasks.allium: ModelIsAKnownAlias,
        // epics.allium: OrchestratorModelIsAKnownAlias)
        let unknown_model = bindings::TaskPatch {
            model: Some("gpt-9".into()),
            ..blank_task_patch()
        };
        let why = refused(
            real.patch_task(task, unknown_model.clone(), "operator".to_string())
                .await
                .unwrap(),
            mem.patch_task(task, unknown_model, "operator".to_string())
                .await
                .unwrap(),
        );
        assert!(why.contains("unknown model 'gpt-9'"), "{why}");
        assert_eq!(refusal_id::<TaskId>(&why), task);
        same_task(task.0);
        let unknown_model_insert = bindings::Task {
            model: "gpt-9".into(),
            ..in_root("/x/alpha")
        };
        let real_why = real
            .create_task(unknown_model_insert.clone(), "operator".to_string())
            .await
            .expect_err("the store refuses an unknown model")
            .to_string();
        let mem_why = mem
            .create_task(unknown_model_insert, "operator".to_string())
            .await
            .expect_err("the memory caller refuses it too")
            .to_string();
        for why in [&real_why, &mem_why] {
            assert!(why.contains("unknown model 'gpt-9'"), "{why}");
        }
        // obligation: rule-success.OrchestratorModelIsAKnownAlias
        let astra = bindings::EpicPatch {
            orchestrator_model: Some("gpt-6.3-astra".into()),
            ..blank_epic_patch()
        };
        real.patch_epic(EpicId(root), astra.clone())
            .await
            .unwrap()
            .applied()
            .unwrap();
        mem.patch_epic(EpicId(root), astra)
            .await
            .unwrap()
            .applied()
            .unwrap();
        same_epic(root);
        // obligation: rule-failure.DefaultTaskModelIsAKnownAlias.1
        for (field, patch, insert) in [
            (
                "orchestrator_model",
                bindings::EpicPatch {
                    orchestrator_model: Some("gpt-9".into()),
                    ..blank_epic_patch()
                },
                bindings::Epic {
                    orchestrator_model: "gpt-9".into(),
                    ..blank_epic()
                },
            ),
            (
                "default_task_model",
                bindings::EpicPatch {
                    default_task_model: Some("gpt-9".into()),
                    ..blank_epic_patch()
                },
                bindings::Epic {
                    default_task_model: "gpt-9".into(),
                    ..blank_epic()
                },
            ),
        ] {
            let why = refused(
                real.patch_epic(EpicId(root), patch.clone()).await.unwrap(),
                mem.patch_epic(EpicId(root), patch).await.unwrap(),
            );
            assert_eq!(refusal_id::<EpicId>(&why), EpicId(root));
            same_epic(root);
            let real_why = real
                .create_epic(insert.clone())
                .await
                .expect_err("the store refuses an unknown model")
                .to_string();
            let mem_why = mem
                .create_epic(insert)
                .await
                .expect_err("the memory caller refuses it too")
                .to_string();
            for reason in [&why, &real_why, &mem_why] {
                assert!(
                    reason.contains(&format!("unknown {field} 'gpt-9'")),
                    "{reason}"
                );
            }
        }

        let unknown_epic_status = bindings::EpicPatch {
            status: Some("archived".into()),
            ..blank_epic_patch()
        };
        let why = refused(
            real.patch_epic(EpicId(root), unknown_epic_status.clone())
                .await
                .unwrap(),
            mem.patch_epic(EpicId(root), unknown_epic_status)
                .await
                .unwrap(),
        );
        assert!(why.contains("unknown status \"archived\""), "{why}");
        assert_eq!(refusal_id::<EpicId>(&why), EpicId(root));
        same_epic(root);

        // -- reparent checks -----------------------------------------------------
        let into_own_sub_epic = bindings::EpicPatch {
            parent_epic_id: Some(sub),
            ..blank_epic_patch()
        };
        let why = refused(
            real.patch_epic(EpicId(root), into_own_sub_epic.clone())
                .await
                .unwrap(),
            mem.patch_epic(EpicId(root), into_own_sub_epic)
                .await
                .unwrap(),
        );
        assert!(why.contains("cycle"), "{why}");
        let detach = bindings::EpicPatch {
            parent_epic_id: Some(0),
            ..blank_epic_patch()
        };
        let why = refused(
            real.patch_epic(EpicId(sub), detach.clone()).await.unwrap(),
            mem.patch_epic(EpicId(sub), detach).await.unwrap(),
        );
        assert!(why.contains("Cannot reparent an auto-created repo-group sub-epic"));
        same_epic(root);
        same_epic(sub);

        // -- a repo change re-routes the task and removes the emptied sub-epic ---
        let to_beta = bindings::TaskPatch {
            repo_path: Some("/x/beta".into()),
            ..blank_task_patch()
        };
        real.patch_task(task, to_beta.clone(), "operator".to_string())
            .await
            .unwrap();
        wait_for!(rows_real.epic(EpicId(sub)).is_none());
        mem.align_next_epic_id(rows_real.task(task).unwrap().epic_id.unwrap().0);
        mem.patch_task(task, to_beta, "operator".to_string())
            .await
            .unwrap();
        assert!(rows_mem.epic(EpicId(sub)).is_none());
        same_task(task.0);
        let beta = rows_real.task(task).unwrap().epic_id.unwrap().0;
        wait_for!(rows_real.epic(EpicId(beta)).is_some());
        same_epic(beta);
        same_epic(root);

        // -- flatten, then regroup -----------------------------------------------
        let ungroup = bindings::EpicPatch {
            group_by_repo: Some(false),
            ..blank_epic_patch()
        };
        real.patch_epic(EpicId(root), ungroup.clone())
            .await
            .unwrap();
        mem.patch_epic(EpicId(root), ungroup).await.unwrap();
        real.flatten_epic(EpicId(root))
            .await
            .unwrap()
            .applied()
            .unwrap();
        wait_for!(rows_real.epic(EpicId(beta)).is_none());
        mem.flatten_epic(EpicId(root))
            .await
            .unwrap()
            .applied()
            .unwrap();
        assert!(rows_mem.epic(EpicId(beta)).is_none());
        same_task(task.0);
        same_epic(root);

        let regroup = bindings::EpicPatch {
            group_by_repo: Some(true),
            ..blank_epic_patch()
        };
        real.patch_epic(EpicId(root), regroup.clone())
            .await
            .unwrap();
        mem.patch_epic(EpicId(root), regroup).await.unwrap();
        real.regroup_epic(EpicId(root))
            .await
            .unwrap()
            .applied()
            .unwrap();
        wait_for!(rows_real
            .task(task)
            .is_some_and(|t| t.epic_id != Some(EpicId(root))));
        mem.align_next_epic_id(rows_real.task(task).unwrap().epic_id.unwrap().0);
        mem.regroup_epic(EpicId(root))
            .await
            .unwrap()
            .applied()
            .unwrap();
        same_task(task.0);
        let regrouped = rows_real.task(task).unwrap().epic_id.unwrap().0;
        wait_for!(rows_real.epic(EpicId(regrouped)).is_some());
        same_epic(regrouped);
        same_epic(root);

        // -- set_epic_group_by_repo: the flag and the move are one call ---------
        let regrouped_sub = regrouped;
        for caller in [&real as &dyn ReducerCaller, &mem as &dyn ReducerCaller] {
            caller
                .set_epic_group_by_repo(EpicId(root), false)
                .await
                .unwrap()
                .applied()
                .unwrap();
        }
        wait_for!(rows_real.epic(EpicId(regrouped_sub)).is_none());
        assert!(rows_mem.epic(EpicId(regrouped_sub)).is_none());
        assert_eq!(rows_real.task(task).unwrap().epic_id, Some(EpicId(root)));
        same_task(task.0);
        same_epic(root);
        assert!(!rows_real.epic(EpicId(root)).unwrap().group_by_repo);
        real.set_epic_group_by_repo(EpicId(root), true)
            .await
            .unwrap()
            .applied()
            .unwrap();
        wait_for!(rows_real
            .task(task)
            .is_some_and(|t| t.epic_id != Some(EpicId(root))));
        mem.align_next_epic_id(rows_real.task(task).unwrap().epic_id.unwrap().0);
        mem.set_epic_group_by_repo(EpicId(root), true)
            .await
            .unwrap()
            .applied()
            .unwrap();
        same_task(task.0);
        let toggled_back = rows_real.task(task).unwrap().epic_id.unwrap().0;
        wait_for!(rows_real.epic(EpicId(toggled_back)).is_some());
        same_epic(toggled_back);
        same_epic(root);
        assert!(rows_real.epic(EpicId(root)).unwrap().group_by_repo);

        // An append-only epic refuses grouping, and its flag stays off.
        let append_only = bindings::Epic {
            feed_append_only: true,
            created_by: identity.clone(),
            ..blank_epic()
        };
        let append_id = real.create_epic(append_only.clone()).await.unwrap().0;
        wait_for!(rows_real.epic(EpicId(append_id)).is_some());
        mem.align_next_epic_id(append_id);
        assert_eq!(mem.create_epic(append_only).await.unwrap().0, append_id);
        refused(
            real.set_epic_group_by_repo(EpicId(append_id), true)
                .await
                .unwrap(),
            mem.set_epic_group_by_repo(EpicId(append_id), true)
                .await
                .unwrap(),
        );
        same_epic(append_id);
        assert!(!rows_real.epic(EpicId(append_id)).unwrap().group_by_repo);

        // A missing epic is refused, not a no-op.
        let why = refused(
            real.set_epic_group_by_repo(EpicId(9_999_997), true)
                .await
                .unwrap(),
            mem.set_epic_group_by_repo(EpicId(9_999_997), true)
                .await
                .unwrap(),
        );
        assert!(why.contains("does not exist"), "{why}");

        // -- epic_id moves through set_task_epic, never patch_task --------------
        let by_patch = bindings::TaskPatch {
            epic_id: Some(root),
            ..blank_task_patch()
        };
        let why = refused(
            real.patch_task(task, by_patch.clone(), "operator".to_string())
                .await
                .unwrap(),
            mem.patch_task(task, by_patch, "operator".to_string())
                .await
                .unwrap(),
        );
        assert!(why.contains("set_task_epic"), "{why}");
        same_task(task.0);

        // -- the batch skips an entry the status does not allow ------------------
        let batch = vec![(task, dispatch_tui::models::SubStatus::Approved)];
        real.batch_patch_sub_status(batch.clone(), "operator".to_string())
            .await
            .unwrap()
            .applied()
            .unwrap();
        mem.batch_patch_sub_status(batch, "operator".to_string())
            .await
            .unwrap()
            .applied()
            .unwrap();
        same_task(task.0);
        assert_eq!(
            rows_real.task(task).unwrap().sub_status,
            SubStatus::None,
            "backlog never holds approved"
        );

        // -- set_task_epic names an epic that does not exist ---------------------
        let missing = EpicId(9_999_999);
        let why = refused(
            real.set_task_epic(task, Some(missing), String::new(), "operator".to_string())
                .await
                .unwrap(),
            mem.set_task_epic(task, Some(missing), String::new(), "operator".to_string())
                .await
                .unwrap(),
        );
        assert!(why.contains("does not exist"), "{why}");
        same_task(task.0);

        // -- set_task_epic names a task that does not exist -----------------------
        let gone_task = TaskId(9_999_998);
        let why = refused(
            real.set_task_epic(gone_task, None, "someone".into(), "operator".to_string())
                .await
                .unwrap(),
            mem.set_task_epic(gone_task, None, "someone".into(), "operator".to_string())
                .await
                .unwrap(),
        );
        assert!(why.contains("not found"), "{why}");

        // -- update_task: the relink and the patch are one transaction -----------
        let plain = bindings::Epic {
            created_by: identity.clone(),
            ..blank_epic()
        };
        let other = real.create_epic(plain.clone()).await.unwrap().0;
        wait_for!(rows_real.epic(EpicId(other)).is_some());
        mem.align_next_epic_id(other);
        assert_eq!(mem.create_epic(plain).await.unwrap().0, other);
        let before = rows_real.task(task).unwrap();
        let illegal_with_repo = bindings::TaskPatch {
            repo_path: Some("/x/elsewhere".into()),
            sub_status: Some("active".into()),
            ..blank_task_patch()
        };
        let why = refused(
            real.update_task(
                task,
                Some(Some(EpicId(other))),
                String::new(),
                illegal_with_repo.clone(),
                String::new(),
                None,
                "operator".to_string(),
            )
            .await
            .unwrap(),
            mem.update_task(
                task,
                Some(Some(EpicId(other))),
                String::new(),
                illegal_with_repo,
                String::new(),
                None,
                "operator".to_string(),
            )
            .await
            .unwrap(),
        );
        assert!(why.contains("is not valid for status"), "{why}");
        same_task(task.0);
        let after = rows_real.task(task).unwrap();
        assert_eq!(after.epic_id, before.epic_id, "the task did not move");
        assert_eq!(after.repo_path, before.repo_path, "the repo did not change");
        same_epic(other);

        let retitle = bindings::TaskPatch {
            title: Some("never written".into()),
            ..blank_task_patch()
        };
        let why = refused(
            real.update_task(
                task,
                Some(Some(missing)),
                String::new(),
                retitle.clone(),
                String::new(),
                None,
                "operator".to_string(),
            )
            .await
            .unwrap(),
            mem.update_task(
                task,
                Some(Some(missing)),
                String::new(),
                retitle,
                String::new(),
                None,
                "operator".to_string(),
            )
            .await
            .unwrap(),
        );
        assert!(why.contains("does not exist"), "{why}");
        same_task(task.0);

        let gone = TaskId(9_999_999);
        let why = refused(
            real.update_task(
                gone,
                None,
                String::new(),
                blank_task_patch(),
                String::new(),
                None,
                "operator".to_string(),
            )
            .await
            .unwrap(),
            mem.update_task(
                gone,
                None,
                String::new(),
                blank_task_patch(),
                String::new(),
                None,
                "operator".to_string(),
            )
            .await
            .unwrap(),
        );
        assert!(why.contains("not found"), "{why}");

        let missing_epic = EpicId(9_999_999);
        // -- update_epic: a refused part leaves the title unchanged -------------
        let before = rows_real.epic(EpicId(other)).unwrap().title;
        // A rename under a missing parent: the parent half is refused.
        let rename_and_move = || bindings::EpicPatch {
            title: Some("never written".into()),
            parent_epic_id: Some(9_999_999),
            ..blank_epic_patch()
        };
        let why = refused(
            real.update_epic(EpicId(other), rename_and_move())
                .await
                .unwrap(),
            mem.update_epic(EpicId(other), rename_and_move())
                .await
                .unwrap(),
        );
        assert!(why.contains("does not exist"), "{why}");
        same_epic(other);
        assert_eq!(rows_real.epic(EpicId(other)).unwrap().title, before);
        let why = refused(
            real.update_epic(missing_epic, blank_epic_patch())
                .await
                .unwrap(),
            mem.update_epic(missing_epic, blank_epic_patch())
                .await
                .unwrap(),
        );
        assert!(why.contains("does not exist"), "{why}");

        // -- Done is stamped by the store, whatever the patch names ---------------
        let finishing = |title: &str| bindings::Task {
            title: title.into(),
            created_by: identity.clone(),
            ..blank_task_in_epic(other)
        };
        let done_real = real
            .create_task(finishing("finishing"), "operator".to_string())
            .await
            .unwrap();
        wait_for!(rows_real.task(done_real).is_some());
        mem.align_next_task_id(done_real.0);
        let done_mem = mem
            .create_task(finishing("finishing"), "operator".to_string())
            .await
            .unwrap();
        let stale = "2001-01-01 00:00:00.000";
        let to_done = bindings::TaskPatch {
            status: Some("done".into()),
            completed_at: Some(stale.into()),
            ..blank_task_patch()
        };
        real.update_task(
            done_real,
            None,
            String::new(),
            to_done.clone(),
            String::new(),
            None,
            "operator".to_string(),
        )
        .await
        .unwrap()
        .applied()
        .unwrap();
        mem.update_task(
            done_mem,
            None,
            String::new(),
            to_done,
            String::new(),
            None,
            "operator".to_string(),
        )
        .await
        .unwrap()
        .applied()
        .unwrap();
        wait_for!(rows_real
            .task(done_real)
            .is_some_and(|t| t.status == TaskStatus::Done));
        for (side, rows, id) in [
            ("real", &rows_real, done_real),
            ("memory", &rows_mem, done_mem),
        ] {
            let stamped = rows.task(id).unwrap().completed_at;
            assert!(
                stamped.is_some_and(|at| at.timestamp() > 1_577_836_800),
                "{side} store kept the stale completion: {stamped:?}"
            );
        }

        // -- a subtree nested past the depth cap is refused, not half-deleted ----
        let owned_epic = |parent_epic_id: u128| bindings::Epic {
            parent_epic_id,
            created_by: identity.clone(),
            ..blank_epic()
        };
        let deep_root = real.create_epic(owned_epic(0)).await.unwrap().0;
        mem.align_next_epic_id(deep_root);
        assert_eq!(mem.create_epic(owned_epic(0)).await.unwrap().0, deep_root);
        let mut parent = deep_root;
        for _ in 0..=MODULE_MAX_EPIC_DEPTH {
            let child = owned_epic(parent);
            wait_for!(rows_real.epic(EpicId(parent)).is_some());
            let id = real.create_epic(child.clone()).await.unwrap().0;
            mem.align_next_epic_id(id);
            assert_eq!(mem.create_epic(child).await.unwrap().0, id);
            parent = id;
        }
        wait_for!(rows_real.epic(EpicId(parent)).is_some());
        let why = refused(
            real.delete_epic(EpicId(deep_root), vec![]).await.unwrap(),
            mem.delete_epic(EpicId(deep_root), vec![]).await.unwrap(),
        );
        assert!(why.contains("levels deep"), "{why}");
        assert_eq!(refusal_id::<EpicId>(&why), EpicId(deep_root));
        let why = refused(
            real.batch_delete(vec![], vec![EpicId(deep_root)], vec![])
                .await
                .unwrap(),
            mem.batch_delete(vec![], vec![EpicId(deep_root)], vec![])
                .await
                .unwrap(),
        );
        assert!(why.contains("levels deep"), "{why}");
        assert_eq!(refusal_id::<EpicId>(&why), EpicId(deep_root));
        same_epic(deep_root);
        same_epic(parent);

        // -- EveryParentEpicExists: no write leaves a dangling parent ------------
        let missing = 987_654;
        let real_err = real.create_epic(owned_epic(missing)).await.unwrap_err();
        let mem_err = mem.create_epic(owned_epic(missing)).await.unwrap_err();
        assert!(
            format!("{real_err:#}").contains(&format!("{mem_err:#}"))
                || format!("{mem_err:#}").contains(&format!("{real_err:#}")),
            "real {real_err:#} vs memory {mem_err:#}"
        );
        let to_missing = bindings::EpicPatch {
            parent_epic_id: Some(missing),
            ..blank_epic_patch()
        };
        refused(
            real.update_epic(EpicId(parent), to_missing.clone())
                .await
                .unwrap(),
            mem.update_epic(EpicId(parent), to_missing).await.unwrap(),
        );
        same_epic(parent);
        let doomed_root = real.create_epic(owned_epic(0)).await.unwrap().0;
        mem.align_next_epic_id(doomed_root);
        assert_eq!(mem.create_epic(owned_epic(0)).await.unwrap().0, doomed_root);
        wait_for!(rows_real.epic(EpicId(doomed_root)).is_some());
        let doomed_child = real.create_epic(owned_epic(doomed_root)).await.unwrap().0;
        mem.align_next_epic_id(doomed_child);
        assert_eq!(
            mem.create_epic(owned_epic(doomed_root)).await.unwrap().0,
            doomed_child
        );
        wait_for!(rows_real.epic(EpicId(doomed_child)).is_some());
        real.batch_delete(vec![], vec![EpicId(doomed_root)], vec![])
            .await
            .unwrap()
            .applied()
            .unwrap();
        mem.batch_delete(vec![], vec![EpicId(doomed_root)], vec![])
            .await
            .unwrap()
            .applied()
            .unwrap();
        wait_for!(rows_real.epic(EpicId(doomed_child)).is_none());
        same_epic(doomed_root);
        same_epic(doomed_child);

        // -- a status move with no sub_status resets it (SubStatusAutoreset) ---
        let lone = bindings::Task {
            title: "status only".into(),
            created_by: identity.clone(),
            ..blank_task_in_epic(deep_root)
        };
        let lone_task = real
            .create_task(lone.clone(), "operator".to_string())
            .await
            .unwrap();
        wait_for!(rows_real.task(lone_task).is_some());
        mem.align_next_task_id(lone_task.0);
        assert_eq!(
            mem.create_task(lone, "operator".to_string()).await.unwrap(),
            lone_task
        );
        for (status, sub_status) in [("running", "active"), ("review", "awaiting_review")] {
            let move_only = bindings::TaskPatch {
                status: Some(status.into()),
                ..blank_task_patch()
            };
            real.patch_task(lone_task, move_only.clone(), "operator".to_string())
                .await
                .unwrap();
            wait_for!(rows_real
                .task(lone_task)
                .is_some_and(|t| t.status.as_str() == status));
            mem.patch_task(lone_task, move_only, "operator".to_string())
                .await
                .unwrap();
            assert_eq!(
                rows_real.task(lone_task).unwrap().sub_status.as_str(),
                sub_status
            );
            same_task(lone_task.0);
        }

        // -- check_deletable: the delete pre-check reads the store ---------------
        // The same answer from the real module and the double, for a plain
        // task that is not done, a deep subtree (refused for its depth), and
        // an id the store does not hold (nothing to protect).
        for (tasks, epics) in [
            (vec![lone_task], vec![]),
            (vec![], vec![EpicId(deep_root)]),
            (vec![TaskId(987_654)], vec![EpicId(987_654)]),
        ] {
            let real_check = real
                .check_deletable(tasks.clone(), epics.clone())
                .await
                .unwrap();
            if epics == [EpicId(deep_root)] {
                assert_eq!(
                    refusal_id::<EpicId>(real_check.refusal.as_deref().unwrap()),
                    EpicId(deep_root)
                );
            }
            let mem_check = mem.check_deletable(tasks, epics).await.unwrap();
            assert_eq!(real_check, mem_check);
        }
        let blocked = real.check_deletable(vec![lone_task], vec![]).await.unwrap();
        assert_eq!(blocked.blockers.len(), 1, "{blocked:?}");
        assert_eq!(blocked.blockers[0].status, "review");

        for caller in [&real as &dyn ReducerCaller, &mem] {
            for outcome in [
                caller.delete_task(lone_task).await.unwrap(),
                caller
                    .batch_delete(vec![lone_task], vec![], vec![delete_target(lone_task)])
                    .await
                    .unwrap(),
            ] {
                let ReducerOutcome::Refused(why) = outcome else {
                    panic!("expected an unfinished task to block deletion");
                };
                assert!(why.contains("not done"), "{why}");
                assert_eq!(refusal_id::<TaskId>(&why), lone_task);
            }
        }

        // -- DeleteEpic has no status guard; BatchDelete takes a task selected
        // inside a selected epic whatever its status --------------------------
        for batch in [false, true] {
            let root = real.create_epic(owned_epic(0)).await.unwrap().0;
            mem.align_next_epic_id(root);
            assert_eq!(mem.create_epic(owned_epic(0)).await.unwrap().0, root);
            wait_for!(rows_real.epic(EpicId(root)).is_some());
            let task = bindings::Task {
                title: "not done".into(),
                created_by: identity.clone(),
                ..blank_task_in_epic(root)
            };
            let id = real
                .create_task(task.clone(), "operator".to_string())
                .await
                .unwrap();
            wait_for!(rows_real.task(id).is_some());
            mem.align_next_task_id(id.0);
            assert_eq!(
                mem.create_task(task, "operator".to_string()).await.unwrap(),
                id
            );
            let (tasks, epics) = (if batch { vec![id] } else { vec![] }, vec![EpicId(root)]);
            let real_check = real
                .check_deletable(tasks.clone(), epics.clone())
                .await
                .unwrap();
            assert_eq!(
                real_check,
                mem.check_deletable(tasks.clone(), epics.clone())
                    .await
                    .unwrap()
            );
            assert!(
                real_check.blockers.is_empty() && real_check.refusal.is_none(),
                "{real_check:?}"
            );
            for stale in [
                vec![],
                vec![bindings::DeleteTarget {
                    worktree: "/old".into(),
                    ..delete_target(id)
                }],
                vec![bindings::DeleteTarget {
                    tmux_window: "old".into(),
                    ..delete_target(id)
                }],
                vec![bindings::DeleteTarget {
                    repo_path: "/old".into(),
                    ..delete_target(id)
                }],
            ] {
                // Each store assigned its own display name. Check each
                // against its own agent before comparing the two refusals.
                let normalize = |rows: &SharedRows, outcome| {
                    let ReducerOutcome::Refused(why) = outcome else {
                        panic!("expected stale targets to be refused");
                    };
                    let name = rows.task(id).unwrap().agent_name.unwrap();
                    assert!(why.contains(&format!("{name} — not done ({id})")), "{why}");
                    why.replace(&format!("{name} —"), "<agent> —")
                };
                let mut reasons = Vec::new();
                for (caller, rows) in [
                    (&real as &dyn ReducerCaller, &rows_real),
                    (&mem as &dyn ReducerCaller, &rows_mem),
                ] {
                    let outcome = if batch {
                        caller
                            .batch_delete(tasks.clone(), epics.clone(), stale.clone())
                            .await
                    } else {
                        caller.delete_epic(EpicId(root), stale.clone()).await
                    };
                    reasons.push(normalize(rows, outcome.unwrap()));
                }
                assert_eq!(reasons[0], reasons[1]);
                same_task(id.0);
                same_epic(root);
            }
            if batch {
                real.batch_delete(tasks.clone(), epics.clone(), vec![delete_target(id)])
                    .await
                    .unwrap()
                    .applied()
                    .unwrap();
                mem.batch_delete(tasks, epics, vec![delete_target(id)])
                    .await
                    .unwrap()
                    .applied()
                    .unwrap();
            } else {
                real.delete_epic(EpicId(root), vec![delete_target(id)])
                    .await
                    .unwrap()
                    .applied()
                    .unwrap();
                mem.delete_epic(EpicId(root), vec![delete_target(id)])
                    .await
                    .unwrap()
                    .applied()
                    .unwrap();
            }
            wait_for!(rows_real.task(id).is_none());
            same_task(id.0);
            same_epic(root);
        }

        // -- UniqueFeedRolePerParent / UniqueRepoGroupPerParent -----------------
        let role_epic = |feed_role: &str| bindings::Epic {
            parent_epic_id: deep_root,
            feed_role: feed_role.into(),
            created_by: identity.clone(),
            ..blank_epic()
        };
        let first = real
            .create_epic(role_epic(dispatch_spacetime_module::ROLE_MY_REVIEWS))
            .await
            .unwrap()
            .0;
        wait_for!(rows_real.epic(EpicId(first)).is_some());
        mem.align_next_epic_id(first);
        assert_eq!(
            mem.create_epic(role_epic(dispatch_spacetime_module::ROLE_MY_REVIEWS))
                .await
                .unwrap()
                .0,
            first
        );
        let second = real.create_epic(role_epic("none")).await.unwrap().0;
        wait_for!(rows_real.epic(EpicId(second)).is_some());
        mem.align_next_epic_id(second);
        assert_eq!(mem.create_epic(role_epic("none")).await.unwrap().0, second);
        let same_role = bindings::EpicPatch {
            feed_role: Some(dispatch_spacetime_module::ROLE_MY_REVIEWS.into()),
            ..blank_epic_patch()
        };
        let why = refused(
            real.patch_epic(EpicId(second), same_role.clone())
                .await
                .unwrap(),
            mem.patch_epic(EpicId(second), same_role).await.unwrap(),
        );
        assert!(why.contains("already exists"), "{why}");
        same_epic(second);
        let real_why = real
            .create_epic(role_epic(dispatch_spacetime_module::ROLE_MY_REVIEWS))
            .await
            .unwrap_err()
            .to_string();
        let mem_why = mem
            .create_epic(role_epic(dispatch_spacetime_module::ROLE_MY_REVIEWS))
            .await
            .unwrap_err()
            .to_string();
        assert!(
            real_why.contains("already exists") && mem_why.contains("already exists"),
            "real {real_why:?} vs memory {mem_why:?}"
        );

        // obligation: entity-optional.SavedRepoPath.last_used
        // Rediscovery may stamp an origin but cannot undo operator use.
        for caller in [&real as &dyn ReducerCaller, &mem as &dyn ReducerCaller] {
            for (path, used, github) in [
                ("/agent", None, ""),
                ("/operator", Some(ts("2026-01-05 00:00:00.000")), ""),
                ("/operator", None, "org/project"),
            ] {
                caller
                    .save_repo_path(path.into(), used, github.into())
                    .await
                    .unwrap()
                    .applied()
                    .unwrap();
            }
        }
        wait_for!(rows_real.repo_github_paths().contains_key("/operator"));
        assert_eq!(rows_real.repo_paths(), rows_mem.repo_paths());
        assert_eq!(rows_real.repo_paths(), ["/operator", "/agent"]);

        // -- a repository shares one verify command (VerifyCommandIsPerRepository)
        for caller in [&real as &dyn ReducerCaller, &mem as &dyn ReducerCaller] {
            caller
                .save_repo_path(
                    "/home/a/api".into(),
                    Some(ts("2026-01-05 00:00:00.000")),
                    "org/api".into(),
                )
                .await
                .unwrap();
            caller
                .set_verify_command("/home/a/api".into(), "make ci".into())
                .await
                .unwrap();
            caller
                .save_repo_path(
                    "/home/b/api".into(),
                    Some(ts("2026-01-05 00:00:00.000")),
                    String::new(),
                )
                .await
                .unwrap();
            caller
                .set_verify_command("/home/b/api".into(), "cargo test".into())
                .await
                .unwrap();
            caller
                .save_repo_path(
                    "/home/b/api".into(),
                    Some(ts("2026-01-05 00:00:00.000")),
                    "org/api".into(),
                )
                .await
                .unwrap();
        }
        wait_for!(rows_real.verify_command("/home/b/api").unwrap().as_deref() == Some("make ci"));
        assert_eq!(
            rows_mem.verify_command("/home/b/api").unwrap().as_deref(),
            Some("make ci")
        );

        // -- a row with no GitHub path is its own repository (SavedRepoPath) --
        for caller in [&real as &dyn ReducerCaller, &mem as &dyn ReducerCaller] {
            for (path, github) in [("/home/y/api", ""), ("/home/z/api", "org/z")] {
                caller
                    .save_repo_path(
                        path.into(),
                        Some(ts("2026-01-05 00:00:00.000")),
                        github.into(),
                    )
                    .await
                    .unwrap();
            }
            caller
                .set_verify_command("/home/z/api".into(), "make z".into())
                .await
                .unwrap();
        }
        wait_for!(rows_real.verify_command("/home/z/api").unwrap().as_deref() == Some("make z"));
        for rows in [&rows_real, &rows_mem] {
            assert_eq!(rows.verify_command("/home/y/api").unwrap(), None);
        }

        // -- an epic's own patch never re-derives it (RecalculateEpicStatus) ----
        let placed = bindings::Epic {
            created_by: identity.clone(),
            ..blank_epic()
        };
        let placed = real.create_epic(placed.clone()).await.unwrap().0;
        wait_for!(rows_real.epic(EpicId(placed)).is_some());
        mem.align_next_epic_id(placed);
        mem.create_epic(bindings::Epic {
            created_by: identity.clone(),
            ..blank_epic()
        })
        .await
        .unwrap();
        let open = bindings::Task {
            created_by: identity.clone(),
            ..blank_task_in_epic(placed)
        };
        let open_id = real
            .create_task(open.clone(), "operator".to_string())
            .await
            .unwrap();
        wait_for!(rows_real.task(open_id).is_some());
        mem.align_next_task_id(open_id.0);
        mem.create_task(open, "operator".to_string()).await.unwrap();
        for patch in [
            bindings::EpicPatch {
                status: Some("done".into()),
                ..blank_epic_patch()
            },
            bindings::EpicPatch {
                title: Some("renamed".into()),
                ..blank_epic_patch()
            },
        ] {
            real.patch_epic(EpicId(placed), patch.clone())
                .await
                .unwrap()
                .applied()
                .unwrap();
            mem.patch_epic(EpicId(placed), patch)
                .await
                .unwrap()
                .applied()
                .unwrap();
        }
        wait_for!(rows_real
            .epic(EpicId(placed))
            .is_some_and(|e| e.title == "renamed"));
        assert_eq!(
            rows_real.epic(EpicId(placed)).unwrap().status,
            dispatch_tui::models::TaskStatus::Done,
            "a manual done with an open child stands"
        );
        same_epic(placed);
    });
}
