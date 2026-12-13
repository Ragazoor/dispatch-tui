use super::*;

/// The host the board orchestrator's row is written under.
const HOST: &str = "host-a";
/// Another host a later call names: the row is found without its host
/// (`core.allium: ExactlyOneBoardOrchestrator`).
const OTHER: &str = "host-b";

/// A board orchestrator as both sides keep it: the part of the row that is
/// neither a clock stamp nor the name, which each side picks from its own
/// clock.
fn board_of(rows: &SharedRows) -> Option<(String, bool, bool, bool, bool)> {
    rows.board_orchestrators()
        .into_iter()
        .min_by_key(|b| b.id)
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
        .map(|e| (e.kind, e.text))
        .collect()
}

fn own_items(rows: &SharedRows) -> Vec<(String, bool)> {
    rows.waiting_items()
        .into_iter()
        .filter(|i| i.epic_id == 0)
        .map(|i| (i.about, i.resolved_at.is_empty()))
        .collect()
}

fn name_of(rows: &SharedRows) -> String {
    rows.board_orchestrators()
        .into_iter()
        .min_by_key(|b| b.id)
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
/// Every call after the create names another host and still finds the row.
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
        let other = OTHER.to_string();
        assert_eq!(both!(ensure_board_orchestrator(other)), None);

        assert_eq!(both!(start_board_orchestrator_session(other, false)), None);
        assert!(both!(start_board_orchestrator_session(other, false)).is_some());
        assert_eq!(both!(end_board_orchestrator_session(other, true)), None);
        assert_eq!(both!(start_board_orchestrator_session(other, true)), None);
        assert_eq!(both!(end_board_orchestrator_session(other, true)), None);
        assert!(both!(start_board_orchestrator_session(other, true)).is_some());
        assert_eq!(both!(raise_board_orchestrator_down_item(other)), None);
        assert_eq!(both!(raise_board_orchestrator_down_item(host)), None);
        assert_eq!(both!(open_board_orchestrator(other)), None);
        assert_eq!(both!(start_board_orchestrator_session(other, true)), None);
        assert!(both!(end_board_orchestrator_session(other, false)).is_some());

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
        assert_eq!(rows_real.board_orchestrators().len(), 1);
        assert_eq!(rows_mem.board_orchestrators().len(), 1);
    });
}

/// The items as both sides keep them, clock stamps read as set or not.
fn items_of(rows: &SharedRows) -> Vec<(i64, String, bool, String, String, bool)> {
    let mut all: Vec<_> = rows
        .waiting_items()
        .into_iter()
        .map(|i| {
            (
                i.epic_id,
                i.about,
                i.notified_at.is_empty(),
                i.answered_by,
                i.answer_rule,
                i.resolved_at.is_empty(),
            )
        })
        .collect();
    all.sort();
    all
}

/// `board-orchestrator.allium: BoardOrchestratorAnswersAnItem`,
/// `BoardOrchestratorRecordsADialogAnswer`, `BoardOrchestratorPassesOn`,
/// `BoardOrchestratorRaisesItsOwnItem`, `BoardOrchestratorResolvesItsOwnItem`,
/// `TriageWaitRunsOut`; `orchestrators.allium:
/// OrchestratorPassesOnToTheOperator`'s notification while the board
/// orchestrator runs. Both sides take and refuse the same writes in the same
/// words and end on the same items and log.
#[test]
fn memory_caller_handles_the_board_orchestrators_items_like_the_real_module() {
    if !spacetime_available_or_skip() {
        return;
    }

    let instance = Instance::published("memory-caller-board-orchestrator-items");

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
        let host = HOST.to_string();
        let none_rule: Option<String> = None;
        let none_max: Option<i64> = None;
        both!(switch_orchestrator_on(epic, host, none_rule, none_max)).expect("switch on");
        both!(ensure_orchestrator(epic, host)).expect("ensure");
        both!(ensure_board_orchestrator(host)).expect("ensure the board orchestrator");
        both!(start_board_orchestrator_session(host, false)).expect("start it");
        wait_for!(!rows_real.orchestrators().is_empty() && board_of(&rows_real).is_some());
        let (o_real, o_mem) = (
            rows_real.orchestrators()[0].name.clone(),
            rows_mem.orchestrators()[0].name.clone(),
        );

        let options = vec![
            dispatch_tui::models::ItemOption {
                label: "yes".into(),
                leads_to: "it goes ahead".into(),
                recommended: true,
            },
            dispatch_tui::models::ItemOption {
                label: "no".into(),
                leads_to: "it stops".into(),
                recommended: false,
            },
        ];
        let mut raised = Vec::new();
        for about in [
            "pass me on",
            "answer me by a rule",
            "answer me in the chat",
            "leave me",
        ] {
            let (tried, about) = ("tried".to_string(), about.to_string());
            let r = real
                .raise_waiting_item(
                    o_real.clone(),
                    0,
                    about.clone(),
                    tried.clone(),
                    options.clone(),
                )
                .await
                .unwrap()
                .into_result()
                .unwrap();
            let m = mem
                .raise_waiting_item(o_mem.clone(), 0, about, tried, options.clone())
                .await
                .unwrap()
                .into_result()
                .unwrap();
            assert_eq!(r, m, "both sides number the items alike");
            raised.push(r[0]);
        }
        let [pass_me, by_rule, in_chat, untriaged] = raised[..] else {
            panic!("four items")
        };

        let blank = String::from(" ");
        both!(pass_on_waiting_item(pass_me, host, blank)).expect_err("no reason");
        let reason = String::from("no rule covers it");
        let other = OTHER.to_string();
        both!(pass_on_waiting_item(pass_me, other, reason)).expect("pass on");
        both!(pass_on_waiting_item(pass_me, host, reason)).expect_err("passed already");
        let (one, rule) = (1_i64, String::from("board.md:3 \"Answer it\""));
        let (none, by) = (String::new(), String::from("board_orchestrator"));
        both!(answer_waiting_item(by_rule, one, none, by, rule, host)).expect("by rule");
        let (chat, no_rule) = (String::from("operator_in_board_chat"), String::new());
        both!(answer_waiting_item(in_chat, one, none, chat, no_rule, host)).expect("in chat");
        both!(triage_wait_ran_out(untriaged, host)).expect("triage");
        both!(triage_wait_ran_out(pass_me, other)).expect("passed: nothing");

        let (about, tried) = (String::from("limit full"), String::from("the limit is 4"));
        let own = both!(raise_board_orchestrator_item(other, about, tried, options))
            .expect("own item")
            .0[0];
        both!(pass_on_waiting_item(own, host, reason)).expect_err("own item");
        both!(triage_wait_ran_out(own, host)).expect_err("own item");
        both!(board_orchestrator_resolve_item(own, host)).expect_err("unanswered");
        both!(board_orchestrator_resolve_item(by_rule, host)).expect_err("an epic's item");
        let (operator, nobody) = (String::from("operator"), String::new());
        both!(answer_waiting_item(
            own, one, none, operator, no_rule, nobody
        ))
        .expect("operator");
        both!(board_orchestrator_resolve_item(own, other)).expect("resolve");

        wait_for!(items_of(&rows_real) == items_of(&rows_mem));
        wait_for!(log_of(&rows_real) == log_of(&rows_mem));
        let items = items_of(&rows_mem);
        assert!(
            items
                .iter()
                .filter(|i| i.0 != 0)
                .any(|i| i.1 == "answer me by a rule" && i.2),
            "an item the board orchestrator answers never notifies: {items:?}"
        );
    });
}
