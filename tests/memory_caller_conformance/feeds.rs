use super::*;

/// One feed item as the board posts it (`encode::feed_ingest_item`'s shape),
/// sent to BOTH callers.
fn ingest_item(external_id: &str, url: &str, signals: &[&str]) -> bindings::FeedIngestItem {
    bindings::FeedIngestItem {
        item: bindings::FeedTaskUpsertItem {
            external_id: external_id.into(),
            title: format!("title {external_id}"),
            description: String::new(),
            repo_path: String::new(),
            status: "backlog".into(),
            sub_status: "none".into(),
            base_branch: "main".into(),
            tag: "pr-review".into(),
            labels: "[]".into(),
            sort_order: None,
            url: url.into(),
            url_type: if url.is_empty() { "" } else { "pr" }.into(),
            wrap_up_mode: String::new(),
        },
        signals: signals.iter().map(|s| s.to_string()).collect(),
    }
}

/// Where every feed task sits: `(external_id, parent title, own title)`,
/// sorted, read from the board's rows. Ids are left out on purpose: the two
/// sides must agree about the layout, not about which integer each got.
fn feed_layout(rows: &SharedRows, root: EpicId) -> Vec<(String, String, String)> {
    let epics = rows.epics();
    let title_of = |id: EpicId| {
        epics
            .iter()
            .find(|e| e.id == id)
            .map(|e| e.title.clone())
            .unwrap_or_default()
    };
    let mut out = Vec::new();
    for epic in &epics {
        for task in rows.tasks_for_epic(epic.id) {
            if let Some(ext) = task.external_id {
                let parent = epic.parent_epic_id.map(title_of).unwrap_or_default();
                out.push((ext, parent, epic.title.clone()));
            }
        }
    }
    let _ = root;
    out.sort();
    out
}

/// `feeds.allium: IngestFeedEmission`. The in-memory caller ingests an
/// emission the way the real module does: roles, repo groups, moves, the
/// stale delete, additive mode and the refusals.
#[test]
fn memory_caller_ingests_a_feed_like_the_real_module() {
    if !spacetime_available_or_skip() {
        return;
    }

    let instance = Instance::published("memory-caller-ingest");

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
        for caller in [&real as &dyn ReducerCaller, &mem as &dyn ReducerCaller] {
            caller
                .register_host("host-a".into(), String::new(), identity.clone())
                .await
                .unwrap()
                .applied()
                .unwrap();
        }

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

        let parent = bindings::Epic {
            title: "Reviews".into(),
            feed_role: "reviews-parent".into(),
            feed_command: "gh-reviews".into(),
            feed_interval_secs: 60,
            created_by: identity.clone(),
            ..blank_epic()
        };
        let root = real.create_epic(parent.clone()).await.unwrap().0;
        wait_for!(rows_real.epic(EpicId(root)).is_some());
        mem.align_next_epic_id(root);
        assert_eq!(mem.create_epic(parent).await.unwrap().0, root);

        // Nobody follows the reviews parent: a new review request is marked
        // for every known person (`feeds.allium: NewReviewRequestIsSignalled`).
        // Task ids are not compared across the two stores: each numbers the
        // role groups' inserts in its own order. The PR names a task in both.
        let unseen_prs = |rows: &SharedRows| {
            let unseen = rows.unseen_task_ids();
            let mut prs: Vec<String> = rows
                .tasks()
                .into_iter()
                .filter(|t| unseen.contains(&t.id))
                .filter_map(|t| t.external_id)
                .collect();
            prs.sort();
            prs
        };

        let pr = |n: u32| format!("https://github.com/org/repo-{n}/pull/{n}");
        let ingest = |items: Vec<bindings::FeedIngestItem>, additive: bool| {
            let real = &real;
            let mem = &mem;
            let identity = identity.clone();
            async move {
                let r = real
                    .ingest_feed(
                        EpicId(root),
                        items.clone(),
                        additive,
                        identity.clone(),
                        "host-a".into(),
                    )
                    .await
                    .unwrap();
                let m = mem
                    .ingest_feed(EpicId(root), items, additive, identity, "host-a".into())
                    .await
                    .unwrap();
                (r, m)
            }
        };
        let same_layout = |expected: usize| {
            let want = feed_layout(&rows_mem, EpicId(root));
            assert_eq!(want.len(), expected, "{want:?}");
            want
        };

        // -- cycle 1: routing, role sub-epics, an excluded PR ---------------------
        let (r, m) = ingest(
            vec![
                ingest_item("pr-1", &pr(1), &["direct-request"]),
                ingest_item("pr-2", &pr(2), &["team-request"]),
                ingest_item("pr-3", &pr(3), &["author-bot"]),
                ingest_item("pr-4", &pr(4), &["author-me"]),
            ],
            false,
        )
        .await;
        r.applied().unwrap();
        m.applied().unwrap();
        let want = same_layout(3);
        wait_for!(feed_layout(&rows_real, EpicId(root)) == want);
        assert_eq!(
            want,
            vec![
                ("pr-1".into(), "Reviews".into(), "My Reviews".into()),
                ("pr-2".into(), "Reviews".into(), "Team Reviews".into()),
                ("pr-3".into(), "Reviews".into(), "Bots".into()),
            ]
        );
        // The new My Reviews and Team Reviews PRs are signalled; Bots is not.
        assert_eq!(
            unseen_prs(&rows_mem),
            vec!["pr-1".to_string(), "pr-2".to_string()]
        );
        wait_for!(unseen_prs(&rows_real) == unseen_prs(&rows_mem));

        // -- cycle 2: pr-2 is reviewed (a move), pr-3 is gone (a delete) ----------
        let (r, m) = ingest(
            vec![
                ingest_item("pr-1", &pr(1), &["direct-request"]),
                ingest_item("pr-2", &pr(2), &["team-request", "reviewed"]),
            ],
            false,
        )
        .await;
        r.applied().unwrap();
        m.applied().unwrap();
        let want = same_layout(2);
        wait_for!(feed_layout(&rows_real, EpicId(root)) == want);
        // A move into My Reviews is not a new task: pr-2's Team Reviews mark
        // ends with the move, and the move writes none.
        assert_eq!(unseen_prs(&rows_mem), vec!["pr-1".to_string()]);
        assert_eq!(unseen_prs(&rows_real), unseen_prs(&rows_mem));

        // -- cycle 2b: pr-1 leaves My Reviews, so its mark ends -------------------
        // (`tasks.allium: UnseenMarkEndsWithTheTaskLeavingItsEpic`).
        let (r, m) = ingest(
            vec![
                ingest_item("pr-1", &pr(1), &["team-request"]),
                ingest_item("pr-2", &pr(2), &["team-request", "reviewed"]),
            ],
            false,
        )
        .await;
        r.applied().unwrap();
        m.applied().unwrap();
        let want = same_layout(2);
        wait_for!(feed_layout(&rows_real, EpicId(root)) == want);
        assert_eq!(unseen_prs(&rows_mem), Vec::<String>::new());
        wait_for!(unseen_prs(&rows_real).is_empty());

        // -- cycle 3: additive removes nothing ------------------------------------
        let (r, m) = ingest(vec![ingest_item("pr-5", &pr(5), &["team-request"])], true).await;
        r.applied().unwrap();
        m.applied().unwrap();
        let want = same_layout(3);
        wait_for!(feed_layout(&rows_real, EpicId(root)) == want);
        // The additive path signals its inserts the same way.
        assert_eq!(unseen_prs(&rows_mem), vec!["pr-5".to_string()]);
        wait_for!(unseen_prs(&rows_real) == unseen_prs(&rows_mem));

        // -- refusals --------------------------------------------------------------
        let (r, m) = ingest(vec![], false).await;
        r.applied().unwrap();
        m.applied().unwrap();
        let role = rows_real
            .epics()
            .into_iter()
            .find(|e| e.feed_role == dispatch_tui::models::FeedRole::Bots)
            .expect("the Bots sub-epic exists")
            .id;
        let on_role = real
            .ingest_feed(role, vec![], false, identity.clone(), "host-a".into())
            .await
            .unwrap();
        let on_role_mem = mem
            .ingest_feed(role, vec![], false, identity.clone(), "host-a".into())
            .await
            .unwrap();
        match (on_role, on_role_mem) {
            (ReducerOutcome::Refused(r), ReducerOutcome::Refused(m)) => {
                assert!(
                    r.contains(&m) || m.contains(&r),
                    "real {r:?} vs memory {m:?}"
                );
                assert!(m.contains("reconciled only via its reviews parent"), "{m}");
            }
            other => panic!("both sides must refuse a role sub-epic, got {other:?}"),
        }
        let missing = real
            .ingest_feed(
                EpicId(9999),
                vec![],
                false,
                identity.clone(),
                "host-a".into(),
            )
            .await
            .unwrap();
        let missing_mem = mem
            .ingest_feed(
                EpicId(9999),
                vec![],
                false,
                identity.clone(),
                "host-a".into(),
            )
            .await
            .unwrap();
        assert!(matches!(missing, ReducerOutcome::Refused(_)), "{missing:?}");
        assert!(
            matches!(missing_mem, ReducerOutcome::Refused(_)),
            "{missing_mem:?}"
        );

        // -- feed requests (`store-split.allium: FeedRequest`) -----------------------
        // Both sides must answer every step alike. host-a is this board's host
        // (its rows arrive on the subscription); host-b is a second host of the
        // same person that asks host-a, the poll owner, to refresh.
        for caller in [&real as &dyn ReducerCaller, &mem as &dyn ReducerCaller] {
            caller
                .register_host("host-b".into(), String::new(), identity.clone())
                .await
                .unwrap()
                .applied()
                .unwrap();
        }
        let root_id = EpicId(root);
        macro_rules! both {
            ($call:ident($($arg:expr),*)) => {{
                let r = real.$call($($arg.clone()),*).await.unwrap();
                let m = mem.$call($($arg.clone()),*).await.unwrap();
                assert_eq!(r.won(), m.won(), "{}: real {r:?} vs memory {m:?}", stringify!($call));
                r.won()
            }};
        }
        // A call naming a feed request: each side gets its own generated id.
        macro_rules! both_req {
            ($call:ident($rid:expr, $mid:expr, $($arg:expr),*)) => {{
                let r = real.$call($rid, $($arg.clone()),*).await.unwrap();
                let m = mem.$call($mid, $($arg.clone()),*).await.unwrap();
                assert_eq!(r.won(), m.won(), "{}: real {r:?} vs memory {m:?}", stringify!($call));
                r.won()
            }};
        }
        let host_a = "host-a".to_string();
        let host_b = "host-b".to_string();
        // No poll owner yet: refused on both.
        assert!(!both!(request_feed_refresh(root_id, host_b)));
        let a = PollScopeId::Epic(root_id);
        assert!(both!(claim_poll_owner(a, host_a)));
        // The owner may not ask itself; the other host may.
        assert!(!both!(request_feed_refresh(root_id, host_a)));
        assert!(both!(request_feed_refresh(root_id, host_b)));
        // Coalesced into the open request.
        assert!(both!(request_feed_refresh(root_id, host_b)));
        wait_for!(rows_real.feed_requests().len() == 1);
        assert_eq!(rows_mem.feed_requests().len(), 1);
        let real_id = rows_real.feed_requests()[0].id;
        let mem_id = rows_mem.feed_requests()[0].id;
        // Only the row's own host claims it; a report needs a running row.
        assert!(!both_req!(claim_feed_request(real_id, mem_id, host_b)));
        assert!(!both_req!(report_feed_request_done(
            real_id, mem_id, host_a
        )));
        assert!(both_req!(claim_feed_request(real_id, mem_id, host_a)));
        assert!(both_req!(report_feed_request_done(real_id, mem_id, host_a)));
        assert!(!both_req!(report_feed_request_done(
            real_id, mem_id, host_a
        )));
        wait_for!(
            rows_real.feed_requests()[0].state == dispatch_tui::models::FeedRequestState::Done
        );
        assert_eq!(
            rows_mem.feed_requests()[0].state,
            dispatch_tui::models::FeedRequestState::Done
        );

        // -- review Q8: an ask after the first finished is a new row -------------------
        assert!(both!(request_feed_refresh(root_id, host_b)));
        wait_for!(rows_real.feed_requests().len() == 2);
        assert_eq!(rows_mem.feed_requests().len(), 2);
        let second = rows_real
            .feed_requests()
            .into_iter()
            .map(|r| r.id)
            .max()
            .unwrap();
        let second_mem = rows_mem
            .feed_requests()
            .into_iter()
            .map(|r| r.id)
            .max()
            .unwrap();
        // -- review Q4: a running row is not claimed again inside the grace ------------
        assert!(both_req!(claim_feed_request(second, second_mem, host_a)));
        assert!(!both_req!(claim_feed_request(second, second_mem, host_a)));
        // -- review Q8: an ask while the owner runs the second is a third row ----------
        assert!(both!(request_feed_refresh(root_id, host_b)));
        wait_for!(rows_real.feed_requests().len() == 3);
        assert_eq!(rows_mem.feed_requests().len(), 3);

        // -- review Q9: an ingest from a host that does not hold the claim -------------
        let refused_real = real
            .ingest_feed(root_id, vec![], false, identity.clone(), host_b.clone())
            .await
            .unwrap();
        let refused_mem = mem
            .ingest_feed(root_id, vec![], false, identity.clone(), host_b.clone())
            .await
            .unwrap();
        match (refused_real, refused_mem) {
            (ReducerOutcome::Refused(r), ReducerOutcome::Refused(m)) => {
                assert_eq!(r, m);
                assert!(m.contains("claimed by host-a"), "{m}");
            }
            other => panic!("both sides must refuse a host without the claim, got {other:?}"),
        }

        // -- review Q1: a teardown row names the agent's window --------------------
        let (r, m) = ingest(vec![ingest_item("pr-9", &pr(9), &["team-request"])], false).await;
        r.applied().unwrap();
        m.applied().unwrap();
        let task_of = |rows: &SharedRows| {
            rows.tasks()
                .into_iter()
                .find(|t| t.external_id.as_deref() == Some("pr-9"))
                .map(|t| t.id)
        };
        wait_for!(task_of(&rows_real).is_some());
        let id9_real = task_of(&rows_real).unwrap();
        let id9_mem = task_of(&rows_mem).unwrap();
        // Hand the task to host-b (the caller's own), still in backlog: only
        // an untouched task is deleted when its item leaves; a worked-on one
        // is kept in done (`KeepWorkedOnFeedTask`). The window is the
        // current agent's, so back-fill the agent, then give it the window.
        for (caller, id9) in [
            (&real as &dyn ReducerCaller, id9_real),
            (&mem as &dyn ReducerCaller, id9_mem),
        ] {
            caller
                .patch_task(
                    id9,
                    bindings::TaskPatch {
                        worktree: Some("/repo/.worktrees/9-pr".into()),
                        host: Some("host-b".into()),
                        ..blank_task_patch()
                    },
                    "operator".to_string(),
                )
                .await
                .unwrap()
                .applied()
                .unwrap();
        }
        let backfilled = instance.call("backfill_agents", &[]);
        assert!(backfilled.status.success(), "{}", describe(&backfilled));
        mem.backfill_agents().unwrap().applied().unwrap();
        for (caller, id9) in [
            (&real as &dyn ReducerCaller, id9_real),
            (&mem as &dyn ReducerCaller, id9_mem),
        ] {
            caller
                .patch_task(
                    id9,
                    bindings::TaskPatch {
                        tmux_window: Some("task-9".into()),
                        ..blank_task_patch()
                    },
                    "operator".to_string(),
                )
                .await
                .unwrap()
                .applied()
                .unwrap();
        }
        // The item leaves the feed on host-a's ingest: host-b owes a teardown.
        let (r, m) = ingest(vec![], false).await;
        r.applied().unwrap();
        m.applied().unwrap();
        // The row is for host-b, so host-a's subscription does not deliver it:
        // the real side is read with SQL, the twin from its rows.
        let t_mem = rows_mem
            .feed_requests()
            .into_iter()
            .find(|r| r.kind == dispatch_tui::models::FeedRequestKind::Teardown)
            .expect("the twin writes a teardown row");
        assert_eq!(t_mem.host, "host-b");
        assert_eq!(t_mem.worktree.as_deref(), Some("/repo/.worktrees/9-pr"));
        assert_eq!(
            t_mem.tmux_window.as_ref().map(|w| w.as_str()),
            Some("task-9")
        );
        let t_real = instance
            .sql("SELECT host, worktree, tmux_window FROM feed_requests WHERE kind = 'teardown'");
        for expected in ["host-b", "/repo/.worktrees/9-pr", "task-9"] {
            assert!(
                t_real.contains(expected),
                "the real module's teardown row must name {expected}: {t_real}"
            );
        }
    });
}

/// `feeds.allium: GroupedFeedUpsert`, migration by move. A task whose item
/// now names another repo moves between two PRESENT sub-epics, and the sub-epic
/// it leaves is upserted first. Every move runs before any group's stale
/// delete, so the task survives the move on the real module and the twin alike.
#[test]
fn grouped_ingest_moves_a_task_between_present_sub_epics() {
    if !spacetime_available_or_skip() {
        return;
    }

    let instance = Instance::published("memory-caller-grouped-move");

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
        for caller in [&real as &dyn ReducerCaller, &mem as &dyn ReducerCaller] {
            caller
                .register_host("host-a".into(), String::new(), identity.clone())
                .await
                .unwrap()
                .applied()
                .unwrap();
        }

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

        let grouped = bindings::Epic {
            title: "Feed".into(),
            feed_command: "gh-feed".into(),
            feed_interval_secs: 60,
            group_by_repo: true,
            created_by: identity.clone(),
            ..blank_epic()
        };
        let root = real.create_epic(grouped.clone()).await.unwrap().0;
        wait_for!(rows_real.epic(EpicId(root)).is_some());
        mem.align_next_epic_id(root);
        assert_eq!(mem.create_epic(grouped).await.unwrap().0, root);

        let ingest = |items: Vec<bindings::FeedIngestItem>| {
            let real = &real;
            let mem = &mem;
            let identity = identity.clone();
            async move {
                let r = real
                    .ingest_feed(
                        EpicId(root),
                        items.clone(),
                        false,
                        identity.clone(),
                        "host-a".into(),
                    )
                    .await
                    .unwrap();
                let m = mem
                    .ingest_feed(EpicId(root), items, false, identity, "host-a".into())
                    .await
                    .unwrap();
                (r, m)
            }
        };

        // Two items with no URL: both land in "other".
        let (r, m) = ingest(vec![
            ingest_item("x-1", "", &[]),
            ingest_item("x-2", "", &[]),
        ])
        .await;
        r.applied().unwrap();
        m.applied().unwrap();
        let want = feed_layout(&rows_mem, EpicId(root));
        wait_for!(feed_layout(&rows_real, EpicId(root)) == want);
        let moving = rows_mem
            .tasks()
            .into_iter()
            .find(|t| t.external_id.as_deref() == Some("x-1"))
            .unwrap()
            .id;
        // x-2 comes back unchanged below. Both stores stamp milliseconds, so
        // a rewrite of it would show (`UnchangedFeedItemIsNotRewritten`).
        let stamp_of = |rows: &SharedRows, ext: &str| {
            rows.tasks()
                .into_iter()
                .find(|t| t.external_id.as_deref() == Some(ext))
                .map(|t| t.updated_at)
        };
        let unchanged_real = stamp_of(&rows_real, "x-2");
        let unchanged_mem = stamp_of(&rows_mem, "x-2");

        // x-1 now names repo-1; x-2 keeps "other" present, and first.
        let (r, m) = ingest(vec![
            ingest_item("x-2", "", &[]),
            ingest_item("x-1", "https://github.com/org/repo-1/pull/1", &[]),
        ])
        .await;
        r.applied().unwrap();
        m.applied().unwrap();
        let want = feed_layout(&rows_mem, EpicId(root));
        assert_eq!(
            want,
            vec![
                ("x-1".into(), "Feed".into(), "repo-1".into()),
                ("x-2".into(), "Feed".into(), "other".into()),
            ]
        );
        wait_for!(feed_layout(&rows_real, EpicId(root)) == want);
        assert!(
            rows_mem.tasks().iter().any(|t| t.id == moving),
            "a move keeps the row"
        );
        // The x-1 move landing on the real side proves the whole
        // transaction did, so x-2's row is final there too.
        assert_eq!(
            stamp_of(&rows_real, "x-2"),
            unchanged_real,
            "the real module rewrote an unchanged feed item"
        );
        assert_eq!(
            stamp_of(&rows_mem, "x-2"),
            unchanged_mem,
            "the in-memory caller rewrote an unchanged feed item"
        );
    });
}

/// `feeds.allium: KeepWorkedOnFeedTask` and `UpsertFeedTasks`' coming-back
/// clause, on the real module and the twin alike: a trusted cycle deletes the
/// untouched item and keeps the worked-on one in done; the item's return puts
/// it back in backlog.
#[test]
fn ingest_keeps_a_worked_on_feed_task_like_the_real_module() {
    if !spacetime_available_or_skip() {
        return;
    }

    let instance = Instance::published("memory-caller-keep-left-feed");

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
        for caller in [&real as &dyn ReducerCaller, &mem as &dyn ReducerCaller] {
            caller
                .register_host("host-a".into(), String::new(), identity.clone())
                .await
                .unwrap()
                .applied()
                .unwrap();
        }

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

        let flat = bindings::Epic {
            title: "Feed".into(),
            feed_command: "gh-feed".into(),
            feed_interval_secs: 60,
            created_by: identity.clone(),
            ..blank_epic()
        };
        let root = real.create_epic(flat.clone()).await.unwrap().0;
        wait_for!(rows_real.epic(EpicId(root)).is_some());
        mem.align_next_epic_id(root);
        assert_eq!(mem.create_epic(flat).await.unwrap().0, root);

        let ingest = |items: Vec<bindings::FeedIngestItem>| {
            let real = &real;
            let mem = &mem;
            let identity = identity.clone();
            async move {
                real.ingest_feed(
                    EpicId(root),
                    items.clone(),
                    false,
                    identity.clone(),
                    "host-a".into(),
                )
                .await
                .unwrap()
                .applied()
                .unwrap();
                mem.ingest_feed(EpicId(root), items, false, identity, "host-a".into())
                    .await
                    .unwrap()
                    .applied()
                    .unwrap();
            }
        };
        // `(external_id, status)` of every feed task, sorted.
        let statuses = |rows: &SharedRows| {
            let mut out: Vec<(String, String)> = rows
                .tasks()
                .into_iter()
                .filter_map(|t| {
                    t.external_id
                        .clone()
                        .map(|e| (e, t.status.as_str().to_string()))
                })
                .collect();
            out.sort();
            out
        };
        let id_of = |rows: &SharedRows, ext: &str| {
            rows.tasks()
                .into_iter()
                .find(|t| t.external_id.as_deref() == Some(ext))
                .unwrap()
                .id
        };

        ingest(vec![
            ingest_item("x-1", "", &[]),
            ingest_item("x-2", "", &[]),
        ])
        .await;
        wait_for!(statuses(&rows_real).len() == 2);

        // x-1 is worked on: in review on both sides.
        let review = bindings::TaskPatch {
            status: Some("review".into()),
            sub_status: Some("awaiting_review".into()),
            ..blank_task_patch()
        };
        real.patch_task(
            id_of(&rows_real, "x-1"),
            review.clone(),
            "operator".to_string(),
        )
        .await
        .unwrap()
        .applied()
        .unwrap();
        mem.patch_task(id_of(&rows_mem, "x-1"), review, "operator".to_string())
            .await
            .unwrap()
            .applied()
            .unwrap();

        // Both items leave: x-2 (backlog) goes, x-1 is kept in done.
        ingest(vec![]).await;
        let want = vec![("x-1".to_string(), "done".to_string())];
        assert_eq!(statuses(&rows_mem), want);
        wait_for!(statuses(&rows_real) == want);

        // x-1 comes back: new work, in backlog.
        ingest(vec![ingest_item("x-1", "", &[])]).await;
        let want = vec![("x-1".to_string(), "backlog".to_string())];
        assert_eq!(statuses(&rows_mem), want);
        wait_for!(statuses(&rows_real) == want);

        // Worked on again, the item leaves: kept in done, the first absence.
        let running = bindings::TaskPatch {
            status: Some("running".into()),
            sub_status: Some("active".into()),
            ..blank_task_patch()
        };
        real.patch_task(
            id_of(&rows_real, "x-1"),
            running.clone(),
            "operator".to_string(),
        )
        .await
        .unwrap()
        .applied()
        .unwrap();
        mem.patch_task(
            id_of(&rows_mem, "x-1"),
            running.clone(),
            "operator".to_string(),
        )
        .await
        .unwrap()
        .applied()
        .unwrap();
        ingest(vec![]).await;
        let want = vec![("x-1".to_string(), "done".to_string())];
        assert_eq!(statuses(&rows_mem), want);
        wait_for!(statuses(&rows_real) == want);

        // Resumed by hand while still absent: a later cycle leaves it running
        // instead of closing it under its agent again.
        real.patch_task(
            id_of(&rows_real, "x-1"),
            running.clone(),
            "operator".to_string(),
        )
        .await
        .unwrap()
        .applied()
        .unwrap();
        mem.patch_task(id_of(&rows_mem, "x-1"), running, "operator".to_string())
            .await
            .unwrap()
            .applied()
            .unwrap();
        ingest(vec![]).await;
        let want = vec![("x-1".to_string(), "running".to_string())];
        assert_eq!(statuses(&rows_mem), want);
        wait_for!(statuses(&rows_real) == want);
    });
}

/// `feeds.allium: KeepWorkedOnFeedTask` and `UpsertFeedTasks`: a kept card a
/// person moved back to backlog is not deleted by the next absent cycle, and an
/// item the store's task rules refuse refuses the whole ingest, on both sides.
#[test]
fn memory_caller_keeps_a_kept_card_moved_to_backlog_and_refuses_a_bad_item() {
    if !spacetime_available_or_skip() {
        return;
    }

    let instance = Instance::published("memory-caller-kept-backlog");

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
        for caller in [&real as &dyn ReducerCaller, &mem as &dyn ReducerCaller] {
            caller
                .register_host("host-a".into(), String::new(), identity.clone())
                .await
                .unwrap()
                .applied()
                .unwrap();
        }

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

        let flat = bindings::Epic {
            title: "Feed".into(),
            feed_command: "gh-feed".into(),
            feed_interval_secs: 60,
            created_by: identity.clone(),
            ..blank_epic()
        };
        let root = real.create_epic(flat.clone()).await.unwrap().0;
        wait_for!(rows_real.epic(EpicId(root)).is_some());
        mem.align_next_epic_id(root);
        assert_eq!(mem.create_epic(flat).await.unwrap().0, root);

        let ingest = |items: Vec<bindings::FeedIngestItem>| {
            let real = &real;
            let mem = &mem;
            let identity = identity.clone();
            async move {
                let r = real
                    .ingest_feed(
                        EpicId(root),
                        items.clone(),
                        false,
                        identity.clone(),
                        "host-a".into(),
                    )
                    .await
                    .unwrap();
                let m = mem
                    .ingest_feed(EpicId(root), items, false, identity, "host-a".into())
                    .await
                    .unwrap();
                (r, m)
            }
        };
        let task_of = |rows: &SharedRows, ext: &str| {
            rows.tasks()
                .into_iter()
                .find(|t| t.external_id.as_deref() == Some(ext))
        };
        let move_to = |status: &str, sub_status: &str| bindings::TaskPatch {
            status: Some(status.into()),
            sub_status: Some(sub_status.into()),
            ..blank_task_patch()
        };

        let (r, m) = ingest(vec![ingest_item("k-1", "", &[])]).await;
        r.applied().unwrap();
        m.applied().unwrap();
        wait_for!(task_of(&rows_real, "k-1").is_some());
        let id_real = task_of(&rows_real, "k-1").unwrap().id;
        let id_mem = task_of(&rows_mem, "k-1").unwrap().id;
        for (caller, id) in [
            (&real as &dyn ReducerCaller, id_real),
            (&mem as &dyn ReducerCaller, id_mem),
        ] {
            caller
                .patch_task(id, move_to("review", "awaiting_review"), "operator".into())
                .await
                .unwrap()
                .applied()
                .unwrap();
        }
        wait_for!(task_of(&rows_real, "k-1").is_some_and(|t| t.status == TaskStatus::Review));

        // The item leaves: the worked-on card is kept, in done.
        let (r, m) = ingest(vec![]).await;
        r.applied().unwrap();
        m.applied().unwrap();
        wait_for!(task_of(&rows_real, "k-1").is_some_and(|t| t.status == TaskStatus::Done));
        assert_eq!(
            task_of(&rows_mem, "k-1").map(|t| t.status),
            Some(TaskStatus::Done)
        );

        // A person moves it back to backlog; the next absent cycle keeps it.
        for (caller, id) in [
            (&real as &dyn ReducerCaller, id_real),
            (&mem as &dyn ReducerCaller, id_mem),
        ] {
            caller
                .patch_task(id, move_to("backlog", "none"), "operator".into())
                .await
                .unwrap()
                .applied()
                .unwrap();
        }
        wait_for!(task_of(&rows_real, "k-1").is_some_and(|t| t.status == TaskStatus::Backlog));
        let (r, m) = ingest(vec![]).await;
        r.applied().unwrap();
        m.applied().unwrap();
        // A refused write below syncs after this ingest, so the real side has
        // delivered whatever this cycle wrote by then.
        assert!(
            task_of(&rows_mem, "k-1").is_some(),
            "memory deleted the kept card"
        );

        // An item whose sub_status its status does not allow refuses the ingest.
        // The item before it writes nothing either.
        let title_before = task_of(&rows_mem, "k-1").map(|t| t.title);
        let mut renamed = ingest_item("k-1", "", &[]);
        renamed.item.title = "renamed by the refused ingest".into();
        let mut bad = ingest_item("bad-1", "", &[]);
        bad.item.sub_status = "conflict".into();
        let (r, m) = ingest(vec![renamed, bad]).await;
        assert!(
            matches!(&r, ReducerOutcome::Refused(why) if why.contains("bad-1")),
            "{r:?}"
        );
        assert!(
            matches!(&m, ReducerOutcome::Refused(why) if why.contains("bad-1")),
            "{m:?}"
        );
        assert!(
            task_of(&rows_real, "k-1").is_some(),
            "real deleted the kept card"
        );
        assert_eq!(task_of(&rows_real, "k-1").map(|t| t.title), title_before);
        assert_eq!(task_of(&rows_mem, "k-1").map(|t| t.title), title_before);
        assert!(task_of(&rows_real, "bad-1").is_none());
        assert!(task_of(&rows_mem, "bad-1").is_none());
    });
}

/// `feeds.allium: ExcludeFromReviews`, `ApprovedReviewStaysOpen`: on both
/// sides a review in progress is held while its PR is approved and open, and
/// moves to done once the PR leaves the emission.
#[test]
fn an_approved_review_in_progress_is_held_like_the_real_module() {
    if !spacetime_available_or_skip() {
        return;
    }

    let instance = Instance::published("memory-caller-approved-held");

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
        for caller in [&real as &dyn ReducerCaller, &mem as &dyn ReducerCaller] {
            caller
                .register_host("host-a".into(), String::new(), identity.clone())
                .await
                .unwrap()
                .applied()
                .unwrap();
        }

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

        let parent = bindings::Epic {
            title: "Reviews".into(),
            feed_role: "reviews-parent".into(),
            feed_command: "gh-reviews".into(),
            feed_interval_secs: 60,
            created_by: identity.clone(),
            ..blank_epic()
        };
        let root = real.create_epic(parent.clone()).await.unwrap().0;
        wait_for!(rows_real.epic(EpicId(root)).is_some());
        mem.align_next_epic_id(root);
        assert_eq!(mem.create_epic(parent).await.unwrap().0, root);

        let pr = "https://github.com/org/repo/pull/1";
        let ingest = |signals: &'static [&'static str]| {
            let real = &real;
            let mem = &mem;
            let identity = identity.clone();
            async move {
                let items = if signals.is_empty() {
                    vec![]
                } else {
                    vec![ingest_item("pr-1", pr, signals)]
                };
                real.ingest_feed(
                    EpicId(root),
                    items.clone(),
                    false,
                    identity.clone(),
                    "host-a".into(),
                )
                .await
                .unwrap()
                .applied()
                .unwrap();
                mem.ingest_feed(EpicId(root), items, false, identity, "host-a".into())
                    .await
                    .unwrap()
                    .applied()
                    .unwrap();
            }
        };
        let status_of = |rows: &SharedRows| {
            rows.tasks()
                .into_iter()
                .find(|t| t.external_id.as_deref() == Some("pr-1"))
                .map(|t| t.status)
        };
        let id_of = |rows: &SharedRows| {
            rows.tasks()
                .into_iter()
                .find(|t| t.external_id.as_deref() == Some("pr-1"))
                .unwrap()
                .id
        };

        ingest(&["team-request"]).await;
        wait_for!(status_of(&rows_real).is_some());
        let review = bindings::TaskPatch {
            status: Some("review".into()),
            sub_status: Some("awaiting_review".into()),
            ..blank_task_patch()
        };
        for (caller, id) in [
            (&real as &dyn ReducerCaller, id_of(&rows_real)),
            (&mem as &dyn ReducerCaller, id_of(&rows_mem)),
        ] {
            caller
                .patch_task(id, review.clone(), "operator".into())
                .await
                .unwrap()
                .applied()
                .unwrap();
        }
        wait_for!(status_of(&rows_real) == Some(TaskStatus::Review));

        // Approved, still open: held in review on both sides.
        ingest(&["reviewed", "approved"]).await;
        assert_eq!(status_of(&rows_mem), Some(TaskStatus::Review));
        // The PR leaves: done on both sides. Reaching done proves the held
        // cycle wrote no left_feed mark, which would have stopped this move.
        ingest(&[]).await;
        assert_eq!(status_of(&rows_mem), Some(TaskStatus::Done));
        wait_for!(status_of(&rows_real) == Some(TaskStatus::Done));
    });
}
