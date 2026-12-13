use super::*;

/// The machine whose board orchestrator these tests run.
const HOST: &str = "host-a";

fn switched(rows: &SharedRows, epic: EpicId) -> bool {
    rows.epic_orchestration(epic, HOST).is_some()
}

fn log_of(rows: &SharedRows) -> Vec<(String, i64, String)> {
    rows.board_log()
        .into_iter()
        .filter(|e| e.host == HOST)
        .map(|e| (e.kind, e.epic_id, e.text))
        .collect()
}

fn own_items(rows: &SharedRows) -> Vec<(String, bool)> {
    rows.waiting_items()
        .into_iter()
        .filter(|i| i.epic_id == 0 && i.host == HOST)
        .map(|i| (i.about, i.resolved_at.is_empty()))
        .collect()
}

fn down_item(rows: &SharedRows, epic: EpicId) -> Option<(i64, bool)> {
    rows.waiting_items()
        .into_iter()
        .find(|i| i.epic_id == epic.0 && i.task_id == 0)
        .map(|i| (i.id, i.resolved_at.is_empty()))
}

/// `board-orchestrator.allium: BoardOrchestratorSwitchesOn`,
/// `BoardOrchestratorSwitchesOff`, `BoardOrchestratorRestartsAnOrchestrator`,
/// `BoardOrchestratorResolvesTheDownItem`. Both sides switch, raise the
/// limit-full item once, restart a keeps-dying orchestrator once more,
/// resolve its item after a turn, refuse in the same words and end on the
/// same rows.
#[test]
fn memory_caller_lets_the_board_orchestrator_manage_like_the_real_module() {
    if !spacetime_available_or_skip() {
        return;
    }

    let instance = Instance::published("memory-caller-board-switch");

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
            .subscribe(&SubscriptionRequest::new(accepted.identity.clone(), HOST))
            .await
            .unwrap_or_else(|e| panic!("subscribe: {e}"));
        let real = SdkReducerCaller::new(connector, Arc::new(SettledIdentity::default()));
        register_profiles(&real, &mem, &accepted.identity).await;
        let identity = accepted.identity.clone();
        for caller in [&real as &dyn ReducerCaller, &mem as &dyn ReducerCaller] {
            caller
                .register_host(HOST.into(), String::new(), identity.clone())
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

        let host = HOST.to_string();
        assert_eq!(both!(ensure_board_orchestrator(host)), None);
        let mut epics = Vec::new();
        for title in ["Full", "On"] {
            let row = bindings::Epic {
                title: title.into(),
                created_by: identity.clone(),
                ..blank_epic()
            };
            let epic = real.create_epic(row.clone()).await.unwrap();
            mem.align_next_epic_id(epic.0);
            assert_eq!(epic, mem.create_epic(row).await.unwrap());
            wait_for!(rows_real.epic(epic).is_some());
            epics.push(epic);
        }
        let (full, on) = (epics[0], epics[1]);
        let reason = "task 4 is ready".to_string();

        // The limit-full item is raised once; a free slot switches on.
        assert_eq!(
            both!(board_switch_orchestrator_on(full.0, host, reason, true)),
            None
        );
        assert_eq!(
            both!(board_switch_orchestrator_on(full.0, host, reason, true)),
            None
        );
        let blank = String::new();
        let refused =
            both!(board_switch_orchestrator_on(on.0, host, blank, false)).expect("reason");
        assert!(refused.contains("reason"), "{refused}");
        assert_eq!(
            both!(board_switch_orchestrator_on(on.0, host, reason, false)),
            None
        );
        wait_for!(switched(&rows_real, on));
        assert!(switched(&rows_mem, on));
        assert!(!switched(&rows_mem, full));

        // A keeps-dying orchestrator: restarted once more, resolved after a turn.
        assert_eq!(both!(ensure_orchestrator(on, host)), None);
        wait_for!(!rows_real.orchestrators().is_empty());
        let id = rows_real.orchestrators()[0].id;
        assert_eq!(id, rows_mem.orchestrators()[0].id, "ids are assigned alike");
        let refused = both!(board_restart_orchestrator(id, host)).expect("not down");
        assert!(refused.contains("has not died twice in a row"), "{refused}");
        assert_eq!(both!(start_orchestrator_session(id, host, false)), None);
        assert_eq!(both!(end_orchestrator_session(id, host, true)), None);
        assert_eq!(both!(start_orchestrator_session(id, host, false)), None);
        assert_eq!(both!(end_orchestrator_session(id, host, true)), None);
        assert_eq!(both!(raise_orchestrator_down_item(id, host)), None);
        wait_for!(down_item(&rows_real, on).is_some());
        let (item_real, _) = down_item(&rows_real, on).expect("real item");
        let (item_mem, _) = down_item(&rows_mem, on).expect("mem item");
        let refused_real = real
            .board_resolve_down_item(item_real, host.clone())
            .await
            .unwrap();
        let refused_mem = mem
            .board_resolve_down_item(item_mem, host.clone())
            .await
            .unwrap();
        assert_eq!(format!("{refused_real:?}"), format!("{refused_mem:?}"));

        assert_eq!(both!(board_restart_orchestrator(id, host)), None);
        let refused = both!(board_restart_orchestrator(id, host)).expect("once only");
        assert!(refused.contains("has not died twice in a row"), "{refused}");
        assert_eq!(both!(start_orchestrator_session(id, host, false)), None);
        let early_real = real
            .board_resolve_down_item(item_real, host.clone())
            .await
            .unwrap();
        let early_mem = mem
            .board_resolve_down_item(item_mem, host.clone())
            .await
            .unwrap();
        assert_eq!(format!("{early_real:?}"), format!("{early_mem:?}"));
        assert!(
            format!("{early_mem:?}").contains("completed no turn"),
            "{early_mem:?}"
        );

        wait_for!(!rows_real.orchestrators()[0].name.is_empty());
        let name_real = rows_real.orchestrators()[0].name.clone();
        let name_mem = rows_mem.orchestrators()[0].name.clone();
        real.orchestrator_turn_completed(name_real)
            .await
            .unwrap()
            .applied()
            .unwrap();
        mem.orchestrator_turn_completed(name_mem)
            .await
            .unwrap()
            .applied()
            .unwrap();
        real.board_resolve_down_item(item_real, host.clone())
            .await
            .unwrap()
            .applied()
            .unwrap();
        mem.board_resolve_down_item(item_mem, host.clone())
            .await
            .unwrap()
            .applied()
            .unwrap();
        wait_for!(down_item(&rows_real, on).is_some_and(|(_, open)| !open));
        assert!(down_item(&rows_mem, on).is_some_and(|(_, open)| !open));

        // A restructuring switch-off, and a refused one of an unfinished epic.
        assert_eq!(both!(end_orchestrator_session(id, host, false)), None);
        let refused =
            both!(board_switch_orchestrator_off(on.0, host, false, reason)).expect("unfinished");
        assert!(refused.contains("not finished"), "{refused}");
        assert_eq!(
            both!(board_switch_orchestrator_off(on.0, host, true, reason)),
            None
        );
        wait_for!(!switched(&rows_real, on));
        assert!(!switched(&rows_mem, on));

        wait_for!(log_of(&rows_real).len() == log_of(&rows_mem).len());
        assert_eq!(log_of(&rows_real), log_of(&rows_mem));
        assert_eq!(own_items(&rows_real), own_items(&rows_mem));
        assert_eq!(
            own_items(&rows_mem).len(),
            1,
            "the limit-full item is raised once"
        );
    });
}
