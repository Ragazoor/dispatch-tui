use super::*;

/// The machine whose board orchestrator these tests run.
const HOST: &str = "host-a";

/// A board orchestrator as both sides keep it: the part of the row that is
/// neither a clock stamp nor the name, which each side picks from its own
/// clock.
fn board_of(rows: &SharedRows) -> Option<(String, bool, bool, bool, bool)> {
    rows.board_orchestrators()
        .into_iter()
        .find(|b| b.host == HOST)
        .map(|b| {
            (
                b.tmux_window.is_empty().to_string(),
                b.restarted_once,
                b.session_died,
                b.operator_opened,
                b.last_turn_at.is_empty(),
            )
        })
}

fn log_of(rows: &SharedRows) -> Vec<(String, String)> {
    rows.board_log()
        .into_iter()
        .filter(|e| e.host == HOST)
        .map(|e| (e.kind, e.text))
        .collect()
}

fn own_items(rows: &SharedRows) -> Vec<(String, bool)> {
    rows.waiting_items()
        .into_iter()
        .filter(|i| i.epic_id == 0 && i.host == HOST)
        .map(|i| (i.about, i.resolved_at.is_empty()))
        .collect()
}

fn name_of(rows: &SharedRows) -> String {
    rows.board_orchestrators()
        .into_iter()
        .find(|b| b.host == HOST)
        .map(|b| b.name)
        .expect("a board orchestrator")
}

/// `board-orchestrator.allium: BoardRunsItsBoardOrchestrator`,
/// `StartBoardOrchestratorSession`, `EndBoardOrchestratorSession`,
/// `BoardOrchestratorWindowGone`, `OperatorOpensTheBoardOrchestrator`,
/// `BoardOrchestratorTurnClearsTheRestartFlag`,
/// `BoardOrchestratorThatKeepsDyingWaitsForTheOperator`. Both sides run a
/// session through two deaths, the down item, the operator's open and the
/// turn that resolves it, refuse in the same words and end on the same rows.
#[test]
fn memory_caller_runs_the_board_orchestrator_like_the_real_module() {
    if !spacetime_available_or_skip() {
        return;
    }

    let instance = Instance::published("memory-caller-board-orchestrator");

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
        assert!(both!(start_board_orchestrator_session(host, false)).is_some());
        assert_eq!(both!(ensure_board_orchestrator(host)), None);
        assert_eq!(both!(ensure_board_orchestrator(host)), None);
        wait_for!(board_of(&rows_real).is_some());

        assert_eq!(both!(start_board_orchestrator_session(host, false)), None);
        assert!(both!(start_board_orchestrator_session(host, false)).is_some());
        assert_eq!(both!(end_board_orchestrator_session(host, true)), None);
        assert_eq!(both!(start_board_orchestrator_session(host, true)), None);
        assert_eq!(both!(end_board_orchestrator_session(host, true)), None);
        assert!(both!(start_board_orchestrator_session(host, true)).is_some());
        assert_eq!(both!(raise_board_orchestrator_down_item(host)), None);
        assert_eq!(both!(raise_board_orchestrator_down_item(host)), None);
        assert_eq!(both!(open_board_orchestrator(host)), None);
        assert_eq!(both!(start_board_orchestrator_session(host, true)), None);
        assert!(both!(end_board_orchestrator_session(host, false)).is_some());

        wait_for!(log_of(&rows_real).len() == log_of(&rows_mem).len());
        let real_name = name_of(&rows_real);
        let mem_name = name_of(&rows_mem);
        let refused_real = real
            .board_orchestrator_turn_completed("nobody".to_string())
            .await
            .unwrap();
        let refused_mem = mem
            .board_orchestrator_turn_completed("nobody".to_string())
            .await
            .unwrap();
        assert_eq!(format!("{refused_real:?}"), format!("{refused_mem:?}"));
        real.board_orchestrator_turn_completed(real_name)
            .await
            .unwrap()
            .applied()
            .unwrap();
        mem.board_orchestrator_turn_completed(mem_name)
            .await
            .unwrap()
            .applied()
            .unwrap();
        wait_for!(own_items(&rows_real).iter().all(|(_, open)| !open));

        wait_for!(board_of(&rows_real) == board_of(&rows_mem));
        assert_eq!(log_of(&rows_real), log_of(&rows_mem));
        assert_eq!(own_items(&rows_real), own_items(&rows_mem));
        assert_eq!(
            own_items(&rows_mem).len(),
            1,
            "the down item is raised once"
        );
    });
}
