use super::*;

/// The machine whose switches these tests turn.
const HOST: &str = "host-a";

/// The switch and the ready mark, as the module and the twin keep them: the
/// part of a row that is not a clock stamp.
fn switch_of(rows: &SharedRows, epic: EpicId) -> Option<(String, i64)> {
    rows.epic_orchestration(epic, HOST)
        .map(|o| (o.start_rule, o.max_parallel))
}

fn switch_off_on(host: &str) -> bindings::SwitchChange {
    bindings::SwitchChange {
        kind: "off".into(),
        start_rule: None,
        max_parallel: None,
        host: host.into(),
    }
}

fn mark_of(rows: &SharedRows, task: TaskId) -> Option<(String, String)> {
    rows.ready_mark(task).map(|m| (m.marked_by, m.agent_name))
}

/// `orchestrators.allium: SwitchOrchestratorOn`, `ChangeOrchestratorSettings`,
/// `SwitchOrchestratorOff`; `epics.allium: ReparentingKeepsOneOrchestratorOnAPath`,
/// `DeleteEpic`; `tasks.allium: MarkTaskReady`, `ClearReadyMark`,
/// `LeavingBacklogDropsTheReadyMark`. Both sides switch, refuse in the same
/// words, and end the switch and the mark on the same writes.
#[test]
fn memory_caller_keeps_orchestrators_and_ready_marks_like_the_real_module() {
    if !spacetime_available_or_skip() {
        return;
    }

    let instance = Instance::published("memory-caller-orchestrators");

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
        for caller in [&real as &dyn ReducerCaller, &mem as &dyn ReducerCaller] {
            caller
                .register_host(HOST.into(), String::new(), accepted.identity.clone())
                .await
                .unwrap()
                .applied()
                .unwrap();
        }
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

        // One call on both sides: the same verdict, refusals in the same words.
        macro_rules! both {
            ($call:ident ( $($arg:expr),* )) => {{
                let r = real.$call($($arg.clone()),*).await.unwrap();
                let m = mem.$call($($arg.clone()),*).await.unwrap();
                match (r, m) {
                    (ReducerOutcome::Applied(_), ReducerOutcome::Applied(_)) => None,
                    (ReducerOutcome::Refused(r), ReducerOutcome::Refused(m)) => {
                        assert_eq!(r, m, "both sides must refuse in the same words");
                        Some(r)
                    }
                    other => panic!("the two sides disagree: {other:?}"),
                }
            }};
        }

        let epic = |title: &str, parent: i64| bindings::Epic {
            title: title.into(),
            parent_epic_id: parent,
            created_by: identity.clone(),
            ..blank_epic()
        };
        let make_epic = |title: &'static str, parent: EpicId| {
            let row = epic(title, parent.0);
            let real = &real;
            let mem = &mem;
            async move {
                let id = real.create_epic(row.clone()).await.unwrap();
                mem.align_next_epic_id(id.0);
                assert_eq!(id, mem.create_epic(row).await.unwrap());
                id
            }
        };
        let root = make_epic("Root", EpicId(0)).await;
        let sub = make_epic("Sub", root).await;
        let other = make_epic("Other", EpicId(0)).await;
        let doomed = make_epic("Doomed", EpicId(0)).await;
        wait_for!(rows_real.epic(doomed).is_some());

        let none_rule: Option<String> = None;
        let none_max: Option<i64> = None;

        // Switch on, with the defaults, and the refusals.
        assert_eq!(
            both!(switch_orchestrator_on(
                sub,
                HOST.to_string(),
                none_rule,
                none_max
            )),
            None
        );
        let below = both!(switch_orchestrator_on(
            root,
            HOST.to_string(),
            none_rule,
            none_max
        ))
        .expect("an orchestrator below refuses");
        assert!(below.contains("below this one"), "{below}");
        assert!(both!(switch_orchestrator_on(
            sub,
            HOST.to_string(),
            none_rule,
            none_max
        ))
        .is_some());
        assert!(both!(switch_orchestrator_on(
            other,
            HOST.to_string(),
            none_rule,
            Some(0_i64)
        ))
        .is_some());
        assert!(both!(switch_orchestrator_on(
            other,
            HOST.to_string(),
            Some("sometimes".to_string()),
            none_max
        ))
        .is_some());
        assert_eq!(switch_of(&rows_mem, sub), Some(("marked_only".into(), 0)));
        wait_for!(switch_of(&rows_real, sub) == Some(("marked_only".into(), 0)));

        // Settings change only what is named.
        assert_eq!(
            both!(change_orchestrator_settings(
                sub,
                HOST.to_string(),
                Some("everything".to_string()),
                Some(4_i64)
            )),
            None
        );
        assert!(both!(change_orchestrator_settings(
            other,
            HOST.to_string(),
            none_rule,
            Some(2_i64)
        ))
        .is_some());
        assert_eq!(switch_of(&rows_mem, sub), Some(("everything".into(), 4)));
        wait_for!(switch_of(&rows_real, sub) == Some(("everything".into(), 4)));
        // A limit of 0 sets it back to the default.
        assert_eq!(
            both!(change_orchestrator_settings(
                sub,
                HOST.to_string(),
                none_rule,
                Some(0_i64)
            )),
            None
        );
        assert_eq!(switch_of(&rows_mem, sub), Some(("everything".into(), 0)));
        wait_for!(switch_of(&rows_real, sub) == Some(("everything".into(), 0)));
        assert_eq!(
            both!(change_orchestrator_settings(
                sub,
                HOST.to_string(),
                none_rule,
                Some(4_i64)
            )),
            None
        );
        wait_for!(switch_of(&rows_real, sub) == Some(("everything".into(), 4)));

        // The ready mark.
        let task_row = bindings::Task {
            created_by: identity.clone(),
            ..blank_task_in_epic(other.0)
        };
        let task = real
            .create_task(task_row.clone(), "operator".to_string())
            .await
            .unwrap();
        mem.align_next_task_id(task.0);
        assert_eq!(
            task,
            mem.create_task(task_row, "operator".to_string())
                .await
                .unwrap()
        );
        wait_for!(rows_real.task(task).is_some());

        assert!(both!(mark_task_ready(task, "agent".to_string(), String::new())).is_some());
        assert!(both!(mark_task_ready(
            task,
            "operator".to_string(),
            "folke3".to_string()
        ))
        .is_some());
        assert!(both!(mark_task_ready(
            TaskId(9_999_999),
            "operator".to_string(),
            String::new()
        ))
        .is_some());
        assert_eq!(
            both!(mark_task_ready(
                task,
                "agent".to_string(),
                "folke3".to_string()
            )),
            Some("no agent is named folke3; an agent's ready mark names the agent".to_string())
        );
        assert_eq!(
            both!(mark_task_ready(task, "operator".to_string(), String::new())),
            None
        );
        let marked = Some(("operator".to_string(), String::new()));
        assert_eq!(mark_of(&rows_mem, task), marked, "the first marker stays");
        wait_for!(mark_of(&rows_real, task) == marked);

        assert_eq!(both!(clear_ready_mark(task, "operator".to_string())), None);
        assert_eq!(
            both!(clear_ready_mark(task, "operator".to_string())),
            None,
            "clearing twice is no error"
        );
        assert_eq!(mark_of(&rows_mem, task), None);
        wait_for!(mark_of(&rows_real, task).is_none());

        // Leaving backlog drops the mark; a task outside backlog is refused.
        assert_eq!(
            both!(mark_task_ready(task, "operator".to_string(), String::new())),
            None
        );
        wait_for!(mark_of(&rows_real, task).is_some());
        let to_review = bindings::TaskPatch {
            status: Some("review".into()),
            ..blank_task_patch()
        };
        assert_eq!(
            both!(patch_task(task, to_review, "operator".to_string())),
            None
        );
        assert_eq!(mark_of(&rows_mem, task), None);
        wait_for!(mark_of(&rows_real, task).is_none());
        let refused = both!(mark_task_ready(task, "operator".to_string(), String::new()))
            .expect("a review task is refused");
        assert_eq!(refused, "only a backlog task can be marked ready");

        // A re-parent under an orchestrated epic switches the moved switch off.
        assert_eq!(
            both!(switch_orchestrator_on(
                other,
                HOST.to_string(),
                none_rule,
                none_max
            )),
            None
        );
        wait_for!(switch_of(&rows_real, other).is_some());
        let under_sub = bindings::EpicPatch {
            parent_epic_id: Some(sub.0),
            ..blank_epic_patch()
        };
        assert_eq!(both!(patch_epic(other, under_sub)), None);
        assert_eq!(switch_of(&rows_mem, other), None);
        wait_for!(switch_of(&rows_real, other).is_none());
        assert!(switch_of(&rows_mem, sub).is_some(), "the one above stays");

        // Switch off.
        assert_eq!(both!(switch_orchestrator_off(sub, HOST.to_string())), None);
        let off_again =
            both!(switch_orchestrator_off(sub, HOST.to_string())).expect("nothing to switch off");
        assert_eq!(off_again, format!("epic {} has no orchestrator", sub.0));
        assert_eq!(switch_of(&rows_mem, sub), None);
        wait_for!(switch_of(&rows_real, sub).is_none());

        // A delete takes the switch with the epic.
        assert_eq!(
            both!(switch_orchestrator_on(
                doomed,
                HOST.to_string(),
                none_rule,
                none_max
            )),
            None
        );
        wait_for!(switch_of(&rows_real, doomed).is_some());
        assert_eq!(both!(delete_epic(doomed)), None);
        assert_eq!(switch_of(&rows_mem, doomed), None);
        wait_for!(switch_of(&rows_real, doomed).is_none() && rows_real.epic(doomed).is_none());
    });
}

/// An orchestrator row as the module and the twin keep it, without its id,
/// name and clock stamps: (host, window, restarted_once, session_died,
/// has a turn).
/// What [`orchestrator_of`] shows for a window named after its orchestrator.
const OWN_NAME: &str = "<the orchestrator's name>";

fn orchestrator_of(rows: &SharedRows, epic: EpicId) -> Option<(String, String, bool, bool, bool)> {
    rows.orchestrators()
        .into_iter()
        .find(|o| o.epic_id == epic.0)
        .map(|o| {
            (
                o.host,
                // The two stores may pick different names for the same row.
                if !o.tmux_window.is_empty() && o.tmux_window == o.name {
                    OWN_NAME.to_string()
                } else {
                    o.tmux_window
                },
                o.restarted_once,
                o.session_died,
                !o.last_turn_at.is_empty(),
            )
        })
}

/// `orchestrators.allium: BoardRunsItsOrchestrators`,
/// `StartOrchestratorSession`, `OrchestratorWindowGone`,
/// `OrchestratorTurnClearsTheRestartFlag`, `EndOrchestratorSession`,
/// `SwitchOrchestratorOff`. Both sides create one row per epic and host,
/// spend and give back the one restart alike, refuse in the same words, and
/// remove the row with the switch.
#[test]
fn memory_caller_runs_orchestrator_sessions_like_the_real_module() {
    if !spacetime_available_or_skip() {
        return;
    }

    let instance = Instance::published("memory-caller-orchestrator-sessions");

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
        macro_rules! both {
            ($call:ident ( $($arg:expr),* )) => {{
                let r = real.$call($($arg.clone()),*).await.unwrap();
                let m = mem.$call($($arg.clone()),*).await.unwrap();
                match (r, m) {
                    (ReducerOutcome::Applied(_), ReducerOutcome::Applied(_)) => None,
                    (ReducerOutcome::Refused(r), ReducerOutcome::Refused(m)) => {
                        assert_eq!(r, m, "both sides must refuse in the same words");
                        Some(r)
                    }
                    other => panic!("the two sides disagree: {other:?}"),
                }
            }};
        }

        let row = bindings::Epic {
            title: "E".into(),
            created_by: identity.clone(),
            ..blank_epic()
        };
        let epic = real.create_epic(row.clone()).await.unwrap();
        mem.align_next_epic_id(epic.0);
        assert_eq!(epic, mem.create_epic(row).await.unwrap());
        wait_for!(rows_real.epic(epic).is_some());
        let host = "host-a".to_string();

        let refused = both!(ensure_orchestrator(epic, host)).expect("no switch");
        assert_eq!(refused, format!("epic {} has no orchestrator", epic.0));

        let none_rule: Option<String> = None;
        let none_max: Option<i64> = None;
        assert_eq!(
            both!(switch_orchestrator_on(
                epic,
                HOST.to_string(),
                none_rule,
                none_max
            )),
            None
        );
        assert_eq!(both!(ensure_orchestrator(epic, host)), None);
        assert_eq!(
            both!(ensure_orchestrator(epic, host)),
            None,
            "a second ensure is no error"
        );
        wait_for!(orchestrator_of(&rows_real, epic).is_some());
        let fresh = Some((host.clone(), String::new(), false, false, false));
        assert_eq!(orchestrator_of(&rows_mem, epic), fresh);
        assert_eq!(orchestrator_of(&rows_real, epic), fresh);
        assert_eq!(rows_mem.orchestrators().len(), 1);

        let id_of = |rows: &SharedRows| rows.orchestrators()[0].id;
        let (id_real, id_mem) = (id_of(&rows_real), id_of(&rows_mem));
        assert_eq!(id_real, id_mem, "ids are assigned alike");
        let id = id_real;
        let window = OWN_NAME.to_string();

        // Start, die, the one restart, die again: the budget is spent.
        assert_eq!(both!(start_orchestrator_session(id, host, false)), None);
        let refused = both!(start_orchestrator_session(id, host, false)).expect("already live");
        assert!(refused.contains("already running"), "{refused}");
        assert_eq!(both!(end_orchestrator_session(id, host, true)), None);
        assert_eq!(both!(start_orchestrator_session(id, host, false)), None);
        let restarted = Some((host.clone(), window.clone(), true, false, false));
        assert_eq!(orchestrator_of(&rows_mem, epic), restarted);
        wait_for!(orchestrator_of(&rows_real, epic) == restarted);
        assert_eq!(both!(end_orchestrator_session(id, host, true)), None);
        let refused = both!(start_orchestrator_session(id, host, false)).expect("died twice");
        assert!(refused.contains("died twice in a row"), "{refused}");

        // The operator's ask gives a fresh restart; a live one is refused.
        assert_eq!(both!(restart_orchestrator(id, host)), None);
        let asked = Some((host.clone(), String::new(), false, true, false));
        assert_eq!(orchestrator_of(&rows_mem, epic), asked);
        wait_for!(orchestrator_of(&rows_real, epic) == asked);
        assert_eq!(both!(start_orchestrator_session(id, host, false)), None);
        let refused = both!(restart_orchestrator(id, host)).expect("live");
        assert!(refused.contains("already running"), "{refused}");

        // A turn of the live session gives the restart back.
        let name_real = rows_real.orchestrators()[0].name.clone();
        let name_mem = rows_mem.orchestrators()[0].name.clone();
        assert!(real
            .orchestrator_turn_completed(name_real.clone())
            .await
            .unwrap()
            .applied()
            .is_ok());
        assert!(mem
            .orchestrator_turn_completed(name_mem.clone())
            .await
            .unwrap()
            .applied()
            .is_ok());
        let after_turn = Some((host.clone(), window.clone(), false, false, true));
        assert_eq!(orchestrator_of(&rows_mem, epic), after_turn);
        wait_for!(orchestrator_of(&rows_real, epic) == after_turn);
        assert_eq!(both!(end_orchestrator_session(id, host, true)), None);

        // A late turn of the session that died is refused.
        let refused_real = real
            .orchestrator_turn_completed(name_real)
            .await
            .unwrap()
            .applied()
            .expect_err("down");
        let refused_mem = mem
            .orchestrator_turn_completed(name_mem)
            .await
            .unwrap()
            .applied()
            .expect_err("down");
        assert_eq!(format!("{refused_real}"), format!("{refused_mem}"));
        assert!(
            format!("{refused_mem}").contains("is not running"),
            "{refused_mem}"
        );
        assert_eq!(both!(start_orchestrator_session(id, host, false)), None);
        assert_eq!(both!(end_orchestrator_session(id, host, false)), None);
        let refused = both!(end_orchestrator_session(id, host, false)).expect("not running");
        assert!(refused.contains("is not running"), "{refused}");
        let refused = both!(orchestrator_turn_completed("nobody".to_string())).expect("unknown");
        assert_eq!(refused, "no orchestrator is named nobody");

        // The switch takes the row with it.
        assert_eq!(both!(switch_orchestrator_off(epic, HOST.to_string())), None);
        assert!(rows_mem.orchestrators().is_empty());
        wait_for!(rows_real.orchestrators().is_empty());
    });
}

/// `store-split.allium: RequestDispatch`'s limit in an orchestrated epic
/// (`orchestrators.allium: running_here`), and its one-winner claim. Both
/// sides stop a burst at the limit with the same words, give the slot back
/// when a request fails, and let only one of two machines start one task.
#[test]
fn memory_caller_holds_starts_to_the_limit_like_the_real_module() {
    use dispatch_tui::models::DispatchRequestId;

    if !spacetime_available_or_skip() {
        return;
    }

    let instance = Instance::published("memory-caller-start-limit");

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
        for host in ["host-a", "host-b"] {
            for caller in [&real as &dyn ReducerCaller, &mem as &dyn ReducerCaller] {
                caller
                    .register_host(host.into(), String::new(), identity.clone())
                    .await
                    .unwrap()
                    .applied()
                    .unwrap();
            }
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
        macro_rules! both {
            ($call:ident ( $($arg:expr),* )) => {{
                let r = real.$call($($arg.clone()),*).await.unwrap();
                let m = mem.$call($($arg.clone()),*).await.unwrap();
                match (r, m) {
                    (ReducerOutcome::Applied(r), ReducerOutcome::Applied(m)) => {
                        Ok((r, m))
                    }
                    (ReducerOutcome::Refused(r), ReducerOutcome::Refused(m)) => {
                        assert_eq!(r, m, "both sides must refuse in the same words");
                        Err(r)
                    }
                    other => panic!("the two sides disagree: {other:?}"),
                }
            }};
        }

        let row = bindings::Epic {
            title: "E".into(),
            created_by: identity.clone(),
            ..blank_epic()
        };
        let epic = real.create_epic(row.clone()).await.unwrap();
        mem.align_next_epic_id(epic.0);
        assert_eq!(epic, mem.create_epic(row).await.unwrap());
        wait_for!(rows_real.epic(epic).is_some());
        let none_rule: Option<String> = None;
        both!(switch_orchestrator_on(
            epic,
            HOST.to_string(),
            none_rule,
            Some(1_i64)
        ))
        .expect("switch on");

        let task_row = bindings::Task {
            created_by: identity.clone(),
            ..blank_task_in_epic(epic.0)
        };
        let first = create_task_both(&real, &mem, &rows_real, &rows_mem, task_row.clone()).await;
        let second = create_task_both(&real, &mem, &rows_real, &rows_mem, task_row).await;
        let (host_a, host_b, mcp, derive) = (
            "host-a".to_string(),
            "host-b".to_string(),
            "mcp".to_string(),
            String::new(),
        );

        // A burst stops at the limit, on both sides, in the same words.
        let (r_ids, m_ids) = both!(request_dispatch(
            first,
            host_a,
            mcp,
            derive,
            "operator".to_string()
        ))
        .expect("the first start");
        let refused = both!(request_dispatch(
            second,
            host_a,
            mcp,
            derive,
            "operator".to_string()
        ))
        .expect_err("the epic is at its limit");
        assert_eq!(
            refused,
            format!("epic {} already runs 1 of 1 tasks", epic.0)
        );

        // Another machine has its own slots; but the first claim on a task
        // wins, so host b cannot start the task host a holds.
        assert!(both!(request_dispatch(
            first,
            host_b,
            mcp,
            derive,
            "operator".to_string()
        ))
        .is_err());

        // Each machine has its own switch (O20): host b switches the same
        // epic on, and switching it off leaves host a's.
        let none_max: Option<i64> = None;
        both!(switch_orchestrator_on(epic, host_b, none_rule, none_max)).expect("host b's switch");
        wait_for!(rows_real.epic_orchestration(epic, "host-b").is_some());
        assert!(rows_mem.epic_orchestration(epic, "host-b").is_some());
        both!(switch_orchestrator_off(epic, host_b)).expect("host b's switch off");
        both!(switch_orchestrator_off(epic, host_b)).expect_err("host b has none left");
        wait_for!(rows_real.epic_orchestration(epic, "host-b").is_none());
        assert!(rows_mem.epic_orchestration(epic, "host-a").is_some());
        assert!(rows_real.epic_orchestration(epic, "host-a").is_some());

        // A failed request gives the slot back.
        let (r_req, m_req) = (DispatchRequestId(r_ids[0]), DispatchRequestId(m_ids[0]));
        wait_for!(rows_real.dispatch_request(r_req).unwrap().is_some());
        for (caller, req) in [
            (&real as &dyn ReducerCaller, r_req),
            (&mem as &dyn ReducerCaller, m_req),
        ] {
            caller
                .claim_dispatch_request(req, host_a.clone())
                .await
                .unwrap()
                .applied()
                .unwrap();
            caller
                .report_dispatch_failed(req, host_a.clone(), "boom".into())
                .await
                .unwrap()
                .applied()
                .unwrap();
        }
        wait_for!(rows_real
            .dispatch_request(r_req)
            .unwrap()
            .is_some_and(|r| !r.is_open()));
        both!(request_dispatch(
            second,
            host_a,
            mcp,
            derive,
            "operator".to_string()
        ))
        .expect("the slot is free again");
    });
}

/// What both sides keep of an epic's memory: the log as (kind, task, question,
/// text), the notes as (text, done) and the items as (task, about, open).
type Memory = (
    Vec<(String, i64, String, String)>,
    Vec<(String, bool)>,
    Vec<(
        i64,
        String,
        bool,
        Vec<String>,
        i64,
        String,
        bool,
        String,
        String,
        bool,
    )>,
);

fn memory_of(rows: &SharedRows, epic: EpicId) -> Memory {
    let log = rows
        .orchestrator_log()
        .into_iter()
        .filter(|e| e.epic_id == epic.0)
        .map(|e| (e.kind, e.task_id, e.question, e.text))
        .collect();
    let notes = rows
        .epic_notes()
        .into_iter()
        .filter(|n| n.epic_id == epic.0)
        .map(|n| (n.text, n.done))
        .collect();
    let items = rows
        .waiting_items()
        .into_iter()
        .filter(|i| i.epic_id == epic.0)
        .map(|i| {
            (
                i.task_id,
                i.about,
                i.resolved_at.is_empty(),
                i.options.into_iter().flatten().map(|o| o.label).collect(),
                i.answer_option,
                i.answer_text,
                !i.answered_at.is_empty(),
                i.answered_by,
                i.answer_rule,
                !i.notified_at.is_empty(),
            )
        })
        .collect();
    (log, notes, items)
}

/// `orchestrators.allium`: an orchestrated epic's memory (its log, notes and
/// waiting items) and the rules that write and end it, on both sides alike:
/// the orchestrator's start and its entry, answers, items and their resolve,
/// notes, the summary, the session entries, the down item, a finished task
/// resolving its items, switch-off resolving the rest, and the epic's delete
/// removing it all.
#[test]
fn memory_caller_keeps_an_orchestrators_memory_like_the_real_module() {
    if !spacetime_available_or_skip() {
        return;
    }

    let instance = Instance::published("memory-caller-orchestrator-memory");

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
        macro_rules! both {
            ($call:ident ( $($arg:expr),* )) => {{
                let r = real.$call($($arg.clone()),*).await.unwrap();
                let m = mem.$call($($arg.clone()),*).await.unwrap();
                match (r, m) {
                    (ReducerOutcome::Applied(r), ReducerOutcome::Applied(m)) => Ok((r, m)),
                    (ReducerOutcome::Refused(r), ReducerOutcome::Refused(m)) => {
                        assert_eq!(r, m, "both sides must refuse in the same words");
                        Err(r)
                    }
                    other => panic!("the two sides disagree: {other:?}"),
                }
            }};
        }

        let row = bindings::Epic {
            title: "E".into(),
            created_by: identity.clone(),
            ..blank_epic()
        };
        let epic = real.create_epic(row.clone()).await.unwrap();
        mem.align_next_epic_id(epic.0);
        assert_eq!(epic, mem.create_epic(row).await.unwrap());
        wait_for!(rows_real.epic(epic).is_some());
        let task_row = bindings::Task {
            created_by: identity.clone(),
            ..blank_task_in_epic(epic.0)
        };
        let first = create_task_both(&real, &mem, &rows_real, &rows_mem, task_row.clone()).await;
        let second = create_task_both(&real, &mem, &rows_real, &rows_mem, task_row).await;
        let host = "host-a".to_string();
        let none_rule: Option<String> = None;
        let none_max: Option<i64> = None;
        both!(switch_orchestrator_on(
            epic,
            HOST.to_string(),
            none_rule,
            none_max
        ))
        .expect("switch on");
        both!(ensure_orchestrator(epic, host)).expect("ensure");
        wait_for!(!rows_real.orchestrators().is_empty());
        let (o_real, o_mem) = (
            rows_real.orchestrators()[0].clone(),
            rows_mem.orchestrators()[0].clone(),
        );
        assert_eq!(o_real.id, o_mem.id);
        let id = o_real.id;

        // Each side's orchestrator has a name of its own, so a write that
        // names it is made on each side with its own name.
        macro_rules! each {
            ($call:ident ( $($arg:expr),* )) => {{
                let r = real.$call(o_real.name.clone(), $($arg.clone()),*).await.unwrap();
                let m = mem.$call(o_mem.name.clone(), $($arg.clone()),*).await.unwrap();
                match (r, m) {
                    (ReducerOutcome::Applied(r), ReducerOutcome::Applied(m)) => Ok((r, m)),
                    (ReducerOutcome::Refused(r), ReducerOutcome::Refused(m)) => {
                        assert_eq!(r, m, "both sides must refuse in the same words");
                        Err(r)
                    }
                    other => panic!("the two sides disagree: {other:?}"),
                }
            }};
        }

        // The session's start and end write their entries; a second death in
        // a row raises one epic-wide item, however often it is asked.
        both!(start_orchestrator_session(id, host, true)).expect("start");
        both!(end_orchestrator_session(id, host, false)).expect("end");
        both!(raise_orchestrator_down_item(id, host)).expect("not down: nothing");
        for _ in 0..2 {
            both!(start_orchestrator_session(id, host, false)).expect("start");
            both!(end_orchestrator_session(id, host, true)).expect("died");
        }
        both!(raise_orchestrator_down_item(id, host)).expect("down");
        both!(raise_orchestrator_down_item(id, host)).expect("down, asked again");

        // A start of a task outside the epic is refused on both sides.
        let outside_epic = bindings::Epic {
            title: "Outside".into(),
            created_by: identity.clone(),
            ..blank_epic()
        };
        let other = real.create_epic(outside_epic.clone()).await.unwrap();
        mem.align_next_epic_id(other.0);
        assert_eq!(other, mem.create_epic(outside_epic).await.unwrap());
        wait_for!(rows_real.epic(other).is_some());
        let outside = create_task_both(
            &real,
            &mem,
            &rows_real,
            &rows_mem,
            bindings::Task {
                created_by: identity.clone(),
                ..blank_task_in_epic(other.0)
            },
        )
        .await;
        let wanted = format!("task {} is not in epic {}", outside.0, epic.0);
        for (caller, name) in [
            (&real as &dyn ReducerCaller, o_real.name.clone()),
            (&mem as &dyn ReducerCaller, o_mem.name.clone()),
        ] {
            match caller
                .orchestrator_request_dispatch(outside, host.clone(), name, "r".into())
                .await
                .unwrap()
            {
                ReducerOutcome::Refused(why) => assert!(why.contains(&wanted), "{why}"),
                other => panic!("an outside start must be refused: {other:?}"),
            }
        }

        // A close of a task outside the epic, or without a reason, is refused
        // alike; a close of a task of the epic writes its closed_task entry.
        let third = create_task_both(
            &real,
            &mem,
            &rows_real,
            &rows_mem,
            bindings::Task {
                created_by: identity.clone(),
                ..blank_task_in_epic(epic.0)
            },
        )
        .await;
        for (caller, name) in [
            (&real as &dyn ReducerCaller, o_real.name.clone()),
            (&mem as &dyn ReducerCaller, o_mem.name.clone()),
        ] {
            match caller
                .orchestrator_close_task(outside, host.clone(), name.clone(), "r".into())
                .await
                .unwrap()
            {
                ReducerOutcome::Refused(why) => assert!(why.contains(&wanted), "{why}"),
                other => panic!("an outside close must be refused: {other:?}"),
            }
            assert_eq!(
                caller
                    .orchestrator_close_task(third, host.clone(), name, " ".into())
                    .await
                    .unwrap(),
                ReducerOutcome::Refused("the reason must not be empty".into())
            );
        }
        // D6: a task with a PR is not the orchestrator's to close.
        let with_pr = create_task_both(
            &real,
            &mem,
            &rows_real,
            &rows_mem,
            bindings::Task {
                created_by: identity.clone(),
                url: "https://github.com/a/b/pull/1".into(),
                url_type: "pr".into(),
                ..blank_task_in_epic(epic.0)
            },
        )
        .await;
        let r = real
            .orchestrator_close_task(with_pr, host.clone(), o_real.name.clone(), "r".into())
            .await
            .unwrap();
        let m = mem
            .orchestrator_close_task(with_pr, host.clone(), o_mem.name.clone(), "r".into())
            .await
            .unwrap();
        assert_eq!(r, m);
        match r {
            ReducerOutcome::Refused(why) => {
                assert!(
                    why.contains(&format!("task {} has a PR", with_pr.0)),
                    "{why}"
                )
            }
            other => panic!("a close of a task with a PR must be refused: {other:?}"),
        }
        both!(close_task(with_pr, host, "operator".to_string())).expect("the operator's close");

        // Y2 (tasks.allium: OrchestratorMoveKeepsAWorkingAgent): a move back
        // to backlog by the orchestrator would kill the live window, so both
        // sides refuse it in the same words and keep the window.
        let working = create_task_both(
            &real,
            &mem,
            &rows_real,
            &rows_mem,
            bindings::Task {
                created_by: identity.clone(),
                ..blank_task_in_epic(epic.0)
            },
        )
        .await;
        for caller in [&real as &dyn ReducerCaller, &mem as &dyn ReducerCaller] {
            let ids = match caller
                .request_dispatch(
                    working,
                    host.clone(),
                    "mcp".into(),
                    String::new(),
                    "operator".to_string(),
                )
                .await
                .unwrap()
            {
                ReducerOutcome::Applied(ids) => ids,
                other => panic!("the start was refused: {other:?}"),
            };
            let request = dispatch_tui::models::DispatchRequestId(ids[0]);
            caller
                .claim_dispatch_request(request, host.clone())
                .await
                .unwrap()
                .applied()
                .unwrap();
            assert!(caller
                .report_dispatch_provisioned(
                    request,
                    host.clone(),
                    "/repo/.worktrees/w".into(),
                    "task-w".into(),
                    false,
                )
                .await
                .unwrap()
                .won());
        }
        let backlog = bindings::TaskPatch {
            status: Some("backlog".into()),
            ..blank_task_patch()
        };
        let r = real
            .update_task(
                working,
                None,
                String::new(),
                host.clone(),
                backlog.clone(),
                String::new(),
                None,
                format!("orchestrator:{}", o_real.name),
            )
            .await
            .unwrap();
        let m = mem
            .update_task(
                working,
                None,
                String::new(),
                host.clone(),
                backlog,
                String::new(),
                None,
                format!("orchestrator:{}", o_mem.name),
            )
            .await
            .unwrap();
        assert_eq!(r, m);
        match r {
            ReducerOutcome::Refused(why) => assert!(
                why.contains(&format!(
                    "task {} has a live agent in window task-w",
                    working.0
                )),
                "{why}"
            ),
            other => panic!("an orchestrator's move back must be refused: {other:?}"),
        }
        assert_eq!(
            rows_mem.task(working).map(|t| t.status),
            Some(dispatch_tui::models::TaskStatus::Running)
        );
        both!(close_task(working, host, "operator".to_string())).expect("the operator's close");
        let scoped_out = String::from("the operator scoped it out");
        let r = real
            .orchestrator_close_task(third, host.clone(), o_real.name.clone(), scoped_out.clone())
            .await
            .unwrap();
        let m = mem
            .orchestrator_close_task(third, host.clone(), o_mem.name.clone(), scoped_out)
            .await
            .unwrap();
        assert!(r.won() && m.won(), "{r:?} {m:?}");

        // A start writes its reason in the request's transaction; a blank
        // reason is refused before anything is written.
        let blank = String::from(" ");
        let reason = String::from("first step of the plan");
        let r = real
            .orchestrator_request_dispatch(first, host.clone(), o_real.name.clone(), blank.clone())
            .await
            .unwrap();
        let m = mem
            .orchestrator_request_dispatch(first, host.clone(), o_mem.name.clone(), blank)
            .await
            .unwrap();
        assert_eq!(r, m);
        assert_eq!(
            r,
            ReducerOutcome::Refused("the reason must not be empty".into())
        );
        let r = real
            .orchestrator_request_dispatch(first, host.clone(), o_real.name.clone(), reason.clone())
            .await
            .unwrap();
        let m = mem
            .orchestrator_request_dispatch(first, host.clone(), o_mem.name.clone(), reason)
            .await
            .unwrap();
        assert!(r.won() && m.won(), "{r:?} {m:?}");
        // The start's entry carries its request's stamp on both sides
        // (`started_by_orchestrator`).
        let stamps = |rows: &SharedRows| {
            let entry = rows
                .orchestrator_log()
                .into_iter()
                .find(|e| e.kind == "started_task" && e.task_id == first.0)
                .map(|e| e.at);
            let request = rows
                .dispatch_requests()
                .into_iter()
                .find(|q| q.task_id == first)
                .map(|q| q.requested_at.format("%Y-%m-%d %H:%M:%S%.3f").to_string());
            (entry, request)
        };
        let (entry, request) = stamps(&rows_mem);
        assert!(entry.is_some() && request.is_some());
        wait_for!({
            let (entry, request) = stamps(&rows_real);
            entry.is_some() && request.is_some()
        });
        for (entry, request) in [stamps(&rows_mem), stamps(&rows_real)] {
            let (entry, request) = (entry.unwrap(), request.unwrap());
            assert_eq!(entry, request, "the entry carries the request's stamp");
        }

        let (question, answer, why) = (
            "rebase or pr?".to_string(),
            "rebase".to_string(),
            "the epic says so".to_string(),
        );
        each!(record_orchestrator_answer(first, question, answer, why)).expect("answer");
        // One retry per trouble: the second record is refused alike.
        let (crashed, resumed) = ("crashed".to_string(), "resumed the agent".to_string());
        each!(record_orchestrator_trouble(first, crashed, resumed)).expect("the one retry");
        let refused = each!(record_orchestrator_trouble(first, crashed, resumed))
            .expect_err("a second retry");
        assert!(refused.contains("waiting-item_create"), "{refused}");
        // A covered task entering review is logged by the store.
        let review_patch = bindings::TaskPatch {
            status: Some("review".into()),
            ..blank_task_patch()
        };
        both!(patch_task(first, review_patch, "operator".to_string())).expect("first in review");
        let option =
            |label: &str, leads_to: &str, recommended: bool| dispatch_tui::models::ItemOption {
                label: label.into(),
                leads_to: leads_to.into(),
                recommended,
            };
        let (about, tried, rec) = (
            "  may I drop the column?  ".to_string(),
            "read the migration".to_string(),
            vec![
                option(" keep it ", "nothing breaks", true),
                option("drop it", "the migration runs", false),
            ],
        );
        let (r_item, m_item) =
            each!(raise_waiting_item(second.0, about, tried, rec)).expect("raise");
        assert_eq!(r_item, m_item, "item ids are assigned alike");
        let (wide, _) =
            each!(raise_waiting_item(0_i64, about, tried, rec)).expect("raise an epic-wide item");
        let wide = wide[0];
        let no_choice = vec![option("only", "x", true)];
        let refused =
            each!(raise_waiting_item(0_i64, about, tried, no_choice)).expect_err("one option");
        assert_eq!(refused, "a waiting item needs 2 to 4 options, not 1");
        let (blank, out_of_range) = (" ".to_string(), String::new());
        let (operator, board, no_rule, no_host, here) = (
            dispatch_spacetime_module::ANSWERED_BY_OPERATOR.to_string(),
            dispatch_spacetime_module::ANSWERED_BY_BOARD_ORCHESTRATOR.to_string(),
            String::new(),
            String::new(),
            HOST.to_string(),
        );
        let rule = "board.md:3 \"Answer wrap-up questions with rebase\"".to_string();
        let refused = both!(answer_waiting_item(
            r_item[0], 0_i64, blank, operator, no_rule, no_host
        ))
        .expect_err("no answer");
        assert_eq!(refused, "an answer needs an option or a text");
        let refused = both!(answer_waiting_item(
            r_item[0],
            3_i64,
            out_of_range,
            operator,
            no_rule,
            no_host
        ))
        .expect_err("option 3");
        assert_eq!(
            refused,
            format!(
                "waiting item {} has 2 options; there is no option 3",
                r_item[0]
            )
        );
        let typed = " tell the team ".to_string();
        both!(answer_waiting_item(
            r_item[0], 2_i64, typed, operator, no_rule, no_host
        ))
        .expect("answer");
        let refused = both!(answer_waiting_item(
            r_item[0], 1_i64, typed, operator, no_rule, no_host
        ))
        .expect_err("answer again");
        assert_eq!(
            refused,
            format!("waiting item {} is already answered", r_item[0])
        );
        // Only the board orchestrator's answer cites a rule, and it must.
        let refused = both!(answer_waiting_item(
            wide, 1_i64, no_rule, board, no_rule, here
        ))
        .expect_err("a board answer with no rule");
        assert_eq!(
            refused,
            "an answer by the board orchestrator cites a rule as <file>:<line> with its text quoted"
        );
        let refused = both!(answer_waiting_item(
            wide, 1_i64, no_rule, operator, rule, no_host
        ))
        .expect_err("an operator answer with a rule");
        assert_eq!(refused, "only the board orchestrator's answer cites a rule");
        // Another machine of the same owner: its items are its own board
        // orchestrator's.
        let elsewhere = "host-b".to_string();
        for caller in [&real as &dyn ReducerCaller, &mem as &dyn ReducerCaller] {
            caller
                .register_host(elsewhere.clone(), String::new(), identity.clone())
                .await
                .unwrap()
                .applied()
                .unwrap();
        }
        let refused = both!(answer_waiting_item(
            wide, 1_i64, no_rule, board, rule, elsewhere
        ))
        .expect_err("another machine's item");
        assert_eq!(
            refused,
            format!("waiting item {wide} is of another machine")
        );
        let note = "v3 is next".to_string();
        let (r_note, m_note) = each!(write_epic_note(note)).expect("note");
        assert_eq!(r_note, m_note, "note ids are assigned alike");
        let (no_text, done): (Option<String>, Option<bool>) = (None, Some(true));
        each!(change_epic_note(r_note[0], no_text, done)).expect("tick");
        let (no_text, no_done): (Option<String>, Option<bool>) = (None, None);
        let refused = each!(change_epic_note(r_note[0], no_text, no_done)).expect_err("nothing");
        assert!(refused.contains("needs its text"), "{refused}");
        let stale = "a stale fact".to_string();
        let (r_stale, m_stale) = each!(write_epic_note(stale)).expect("a second note");
        assert_eq!(r_stale, m_stale);
        each!(remove_epic_note(r_stale[0])).expect("remove");
        let summary = "done".to_string();
        let refused = each!(record_orchestrator_summary(summary)).expect_err("not done");
        assert!(refused.contains("is not done"), "{refused}");

        both!(resolve_waiting_item(r_item[0])).expect("resolve");
        let again = both!(resolve_waiting_item(r_item[0])).expect_err("resolve again");
        assert_eq!(
            again,
            format!("waiting item {} is already resolved", r_item[0])
        );

        // Z7: a caller that does not act for the orchestrator's host is
        // refused by every host-scoped reducer, alike on both sides, and
        // writes nothing.
        let rows_other = Arc::new(SharedRows::new());
        let connector2 = Arc::new(SpacetimeSdkConnector::new(
            instance.database(),
            rows_other.clone(),
        ));
        let accepted2 = connector2
            .connect(&instance.host(), None)
            .await
            .unwrap_or_else(|e| panic!("connect: {e}"));
        connector2
            .subscribe(&SubscriptionRequest::new(
                accepted2.identity.clone(),
                "host-other",
            ))
            .await
            .unwrap_or_else(|e| panic!("subscribe: {e}"));
        let other_real = SdkReducerCaller::new(connector2, Arc::new(SettledIdentity::default()));
        let other_mem = mem.as_user(accepted2.identity.clone());
        other_mem.register_user_profile();
        let before = memory_of(&rows_mem, epic);
        let note_id = r_note[0];
        let a = String::from("host-a");
        for (what, r, m) in [
            (
                "switch on",
                other_real
                    .switch_orchestrator_on(epic, a.clone(), None, None)
                    .await,
                other_mem
                    .switch_orchestrator_on(epic, a.clone(), None, None)
                    .await,
            ),
            (
                "settings",
                other_real
                    .change_orchestrator_settings(epic, a.clone(), None, Some(2))
                    .await,
                other_mem
                    .change_orchestrator_settings(epic, a.clone(), None, Some(2))
                    .await,
            ),
            (
                "switch off",
                other_real.switch_orchestrator_off(epic, a.clone()).await,
                other_mem.switch_orchestrator_off(epic, a.clone()).await,
            ),
            (
                "editor switch",
                other_real
                    .edit_epic(epic, blank_epic_patch(), None, Some(switch_off_on(&a)))
                    .await,
                other_mem
                    .edit_epic(epic, blank_epic_patch(), None, Some(switch_off_on(&a)))
                    .await,
            ),
            (
                "start",
                other_real
                    .orchestrator_request_dispatch(
                        second,
                        a.clone(),
                        o_real.name.clone(),
                        "r".into(),
                    )
                    .await,
                other_mem
                    .orchestrator_request_dispatch(
                        second,
                        a.clone(),
                        o_mem.name.clone(),
                        "r".into(),
                    )
                    .await,
            ),
            (
                "close",
                other_real
                    .orchestrator_close_task(second, a.clone(), o_real.name.clone(), "r".into())
                    .await,
                other_mem
                    .orchestrator_close_task(second, a.clone(), o_mem.name.clone(), "r".into())
                    .await,
            ),
            (
                "answer",
                other_real
                    .record_orchestrator_answer(
                        o_real.name.clone(),
                        first,
                        "q".into(),
                        "a".into(),
                        "r".into(),
                    )
                    .await,
                other_mem
                    .record_orchestrator_answer(
                        o_mem.name.clone(),
                        first,
                        "q".into(),
                        "a".into(),
                        "r".into(),
                    )
                    .await,
            ),
            (
                "trouble",
                other_real
                    .record_orchestrator_trouble(
                        o_real.name.clone(),
                        second,
                        "stale".into(),
                        "pinged".into(),
                    )
                    .await,
                other_mem
                    .record_orchestrator_trouble(
                        o_mem.name.clone(),
                        second,
                        "stale".into(),
                        "pinged".into(),
                    )
                    .await,
            ),
            (
                "raise",
                other_real
                    .raise_waiting_item(
                        o_real.name.clone(),
                        second.0,
                        "x".into(),
                        "y".into(),
                        rec.clone(),
                    )
                    .await,
                other_mem
                    .raise_waiting_item(
                        o_mem.name.clone(),
                        second.0,
                        "x".into(),
                        "y".into(),
                        rec.clone(),
                    )
                    .await,
            ),
            (
                "down item",
                other_real.raise_orchestrator_down_item(id, a.clone()).await,
                other_mem.raise_orchestrator_down_item(id, a.clone()).await,
            ),
            (
                "write note",
                other_real
                    .write_epic_note(o_real.name.clone(), "x".into())
                    .await,
                other_mem
                    .write_epic_note(o_mem.name.clone(), "x".into())
                    .await,
            ),
            (
                "change note",
                other_real
                    .change_epic_note(o_real.name.clone(), note_id, Some("y".into()), None)
                    .await,
                other_mem
                    .change_epic_note(o_mem.name.clone(), note_id, Some("y".into()), None)
                    .await,
            ),
            (
                "remove note",
                other_real
                    .remove_epic_note(o_real.name.clone(), note_id)
                    .await,
                other_mem
                    .remove_epic_note(o_mem.name.clone(), note_id)
                    .await,
            ),
            (
                "session start",
                other_real
                    .start_orchestrator_session(id, a.clone(), false)
                    .await,
                other_mem
                    .start_orchestrator_session(id, a.clone(), false)
                    .await,
            ),
            (
                "session end",
                other_real
                    .end_orchestrator_session(id, a.clone(), false)
                    .await,
                other_mem
                    .end_orchestrator_session(id, a.clone(), false)
                    .await,
            ),
            (
                "restart",
                other_real.restart_orchestrator(id, a.clone()).await,
                other_mem.restart_orchestrator(id, a.clone()).await,
            ),
            (
                "ensure",
                other_real.ensure_orchestrator(epic, a.clone()).await,
                other_mem.ensure_orchestrator(epic, a.clone()).await,
            ),
            (
                "board switch on",
                other_real
                    .board_switch_orchestrator_on(epic.0, a.clone(), "r".into(), false)
                    .await,
                other_mem
                    .board_switch_orchestrator_on(epic.0, a.clone(), "r".into(), false)
                    .await,
            ),
            (
                "board switch off",
                other_real
                    .board_switch_orchestrator_off(epic.0, a.clone(), true, "r".into())
                    .await,
                other_mem
                    .board_switch_orchestrator_off(epic.0, a.clone(), true, "r".into())
                    .await,
            ),
            (
                "board restart",
                other_real.board_restart_orchestrator(id, a.clone()).await,
                other_mem.board_restart_orchestrator(id, a.clone()).await,
            ),
            (
                "board resolve down item",
                other_real.board_resolve_down_item(id, a.clone()).await,
                other_mem.board_resolve_down_item(id, a.clone()).await,
            ),
            (
                "turn completed",
                other_real
                    .orchestrator_turn_completed(o_real.name.clone())
                    .await,
                other_mem
                    .orchestrator_turn_completed(o_mem.name.clone())
                    .await,
            ),
            (
                "board orchestrator's answer",
                other_real
                    .answer_waiting_item(
                        wide,
                        1,
                        String::new(),
                        board.clone(),
                        rule.clone(),
                        here.clone(),
                    )
                    .await,
                other_mem
                    .answer_waiting_item(
                        wide,
                        1,
                        String::new(),
                        board.clone(),
                        rule.clone(),
                        here.clone(),
                    )
                    .await,
            ),
        ] {
            match (r.unwrap(), m.unwrap()) {
                (ReducerOutcome::Refused(r), ReducerOutcome::Refused(m)) => {
                    assert_eq!(r, m, "{what}: both sides must refuse in the same words");
                    assert!(
                        r.contains("may not act for it"),
                        "{what}: refused by the host check, not an earlier rule: {r}"
                    );
                }
                other => panic!("{what}: a stranger must be refused on both sides: {other:?}"),
            }
        }
        assert_eq!(
            memory_of(&rows_mem, epic),
            before,
            "a stranger writes nothing"
        );
        both!(answer_waiting_item(wide, 1_i64, no_rule, board, rule, here))
            .expect("the board orchestrator answers under a rule");

        // A finished task resolves its items; switch-off resolves the rest.
        let done_patch = bindings::TaskPatch {
            status: Some("done".into()),
            ..blank_task_patch()
        };
        both!(patch_task(second, done_patch, "operator".to_string())).expect("second done");

        let expected = memory_of(&rows_mem, epic);
        assert_eq!(expected.0.len(), 14, "{:?}", expected.0);
        assert_eq!(expected.1.len(), 1, "{:?}", expected.1);
        assert_eq!(expected.2.len(), 3, "{:?}", expected.2);
        wait_for!(memory_of(&rows_real, epic) == expected);

        both!(switch_orchestrator_off(epic, HOST.to_string())).expect("off");
        assert!(memory_of(&rows_mem, epic).2.iter().all(|i| !i.2));
        wait_for!(memory_of(&rows_real, epic) == memory_of(&rows_mem, epic));

        // The memory goes with the epic. Its tasks are finished first.
        both!(patch_task(first, done_patch, "operator".to_string())).expect("first done");
        both!(delete_task(first)).expect("delete first");
        both!(delete_task(second)).expect("delete second");
        both!(delete_epic(epic)).expect("delete epic");
        let gone = (vec![], vec![], vec![]);
        assert_eq!(memory_of(&rows_mem, epic), gone);
        wait_for!(memory_of(&rows_real, epic) == gone);
    });
}

/// `epics.allium: EditEpicIsOneTransaction`: the epic editor's save is one
/// call on both sides. All three parts apply together, and a refused part,
/// fields, grouping or switch, leaves the epic, its tasks and its switch as
/// they were, refused in the same words.
#[test]
fn memory_caller_edits_an_epic_in_one_call_like_the_real_module() {
    if !spacetime_available_or_skip() {
        return;
    }

    let instance = Instance::published("memory-caller-edit-epic");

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
        for caller in [&real as &dyn ReducerCaller, &mem as &dyn ReducerCaller] {
            caller
                .register_host(HOST.into(), String::new(), accepted.identity.clone())
                .await
                .unwrap()
                .applied()
                .unwrap();
        }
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

        macro_rules! both {
            ($call:ident ( $($arg:expr),* )) => {{
                let r = real.$call($($arg.clone()),*).await.unwrap();
                let m = mem.$call($($arg.clone()),*).await.unwrap();
                match (r, m) {
                    (ReducerOutcome::Applied(_), ReducerOutcome::Applied(_)) => None,
                    (ReducerOutcome::Refused(r), ReducerOutcome::Refused(m)) => {
                        assert_eq!(r, m, "both sides must refuse in the same words");
                        Some(r)
                    }
                    other => panic!("the two sides disagree: {other:?}"),
                }
            }};
        }

        let make_epic = |row: bindings::Epic| {
            let real = &real;
            let mem = &mem;
            async move {
                let id = real.create_epic(row.clone()).await.unwrap();
                mem.align_next_epic_id(id.0);
                assert_eq!(id, mem.create_epic(row).await.unwrap());
                id
            }
        };
        let epic = |title: &str, parent: EpicId| bindings::Epic {
            title: title.into(),
            parent_epic_id: parent.0,
            created_by: identity.clone(),
            ..blank_epic()
        };
        let above = make_epic(epic("Above", EpicId(0))).await;
        let mid = make_epic(epic("Mid", above)).await;
        let lonely = make_epic(epic("Lonely", EpicId(0))).await;
        let log = make_epic(bindings::Epic {
            feed_append_only: true,
            ..epic("Log", EpicId(0))
        })
        .await;
        let task_row = bindings::Task {
            repo_path: "/x/alpha".into(),
            created_by: identity.clone(),
            ..blank_task_in_epic(mid.0)
        };
        let task = real
            .create_task(task_row.clone(), "operator".to_string())
            .await
            .unwrap();
        mem.align_next_task_id(task.0);
        assert_eq!(
            task,
            mem.create_task(task_row, "operator".to_string())
                .await
                .unwrap()
        );
        wait_for!(rows_real.epic(log).is_some() && rows_real.task(task).is_some());
        let none_rule: Option<String> = None;
        let none_max: Option<i64> = None;
        assert_eq!(
            both!(switch_orchestrator_on(
                above,
                HOST.to_string(),
                none_rule,
                none_max
            )),
            None
        );

        let renamed = |title: &str| bindings::EpicPatch {
            title: Some(title.into()),
            ..blank_epic_patch()
        };
        let switch_on = Some(bindings::SwitchChange {
            kind: "on".into(),
            start_rule: Some("everything".into()),
            max_parallel: Some(2),
            host: HOST.into(),
        });
        let title_of = |rows: &SharedRows, id: EpicId| rows.epic(id).map(|e| e.title);
        let grouped =
            |rows: &SharedRows, id: EpicId| rows.epic(id).is_some_and(|e| e.group_by_repo);

        // All three parts in one call.
        assert_eq!(
            both!(edit_epic(lonely, renamed("Lonely2"), Some(true), switch_on)),
            None
        );
        wait_for!(switch_of(&rows_real, lonely).is_some());
        for rows in [&rows_real, &rows_mem] {
            assert_eq!(title_of(rows, lonely).as_deref(), Some("Lonely2"));
            assert!(grouped(rows, lonely));
            assert_eq!(switch_of(rows, lonely), Some(("everything".into(), 2)));
        }

        // The fields refused: a missing epic.
        let why = both!(edit_epic(
            EpicId(9_999_996),
            renamed("Gone"),
            None::<bool>,
            switch_on
        ))
        .expect("a missing epic is refused");
        assert!(why.contains("does not exist"), "{why}");

        // The grouping refused: an append-only epic keeps its title.
        assert!(both!(edit_epic(
            log,
            renamed("Renamed"),
            Some(true),
            None::<bindings::SwitchChange>
        ))
        .is_some());
        for rows in [&rows_real, &rows_mem] {
            assert_eq!(title_of(rows, log).as_deref(), Some("Log"));
            assert!(!grouped(rows, log));
        }

        // The switch refused after a grouping that would move a task: the
        // title, the flag and the task stay as they were.
        let why = both!(edit_epic(mid, renamed("Mid2"), Some(true), switch_on))
            .expect("an orchestrator above refuses");
        assert!(why.contains("above this one"), "{why}");
        for rows in [&rows_real, &rows_mem] {
            assert_eq!(title_of(rows, mid).as_deref(), Some("Mid"));
            assert!(!grouped(rows, mid));
            assert_eq!(rows.task(task).unwrap().epic_id, Some(mid));
            assert_eq!(switch_of(rows, mid), None);
        }
    });
}
