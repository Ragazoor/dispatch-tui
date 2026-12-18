//! The views' bodies (`views.rs`) over a plain in-test store, the same
//! functions the module runs over a `ViewContext` and the in-memory store runs
//! over its own rows. Spec: `sync.allium: SubscribeOnceIdentityIsSettled`.

use super::*;

#[derive(Default)]
struct Store {
    epics: Vec<Epic>,
    tasks: Vec<Task>,
    packages: Vec<WorkPackage>,
    links: Vec<WorkPackageLink>,
    agents: Vec<Agent>,
    dispatch_requests: Vec<DispatchRequest>,
    session_requests: Vec<SessionRequest>,
    feed_requests: Vec<FeedRequest>,
    unseen: Vec<UnseenTask>,
    bookmarks: Vec<Bookmark>,
    poll_owners: Vec<PollOwner>,
    learnings: Vec<Learning>,
    settings: Vec<Setting>,
    usage_events: Vec<UsageEvent>,
    archived_tasks: Vec<ArchivedTask>,
    orchestrations: Vec<HostOrchestration>,
    orchestrators: Vec<Orchestrator>,
    log: Vec<OrchestratorLogEntry>,
    notes: Vec<EpicNote>,
    items: Vec<WaitingItem>,
    boards: Vec<BoardOrchestrator>,
    board_log: Vec<BoardLogEntry>,
}

fn keep<T: Clone>(rows: &[T], f: impl Fn(&T) -> bool) -> Vec<T> {
    rows.iter().filter(|r| f(r)).cloned().collect()
}

impl StoreReads for Store {
    fn epic(&self, id: u128) -> Option<Epic> {
        self.epics.iter().find(|e| e.id == id).cloned()
    }
    fn task(&self, id: u128) -> Option<Task> {
        self.tasks.iter().find(|t| t.id == id).cloned()
    }
    fn package(&self, id: i64) -> Option<WorkPackage> {
        self.packages.iter().find(|p| p.id == id).cloned()
    }
    fn epics_under(&self, parent: u128) -> Vec<Epic> {
        keep(&self.epics, |e| e.parent_epic_id == parent)
    }
    fn all_epics(&self) -> Vec<Epic> {
        self.epics.clone()
    }
    fn tasks_in_epic(&self, epic: u128) -> Vec<Task> {
        keep(&self.tasks, |t| t.epic_id == epic)
    }
    fn all_tasks(&self) -> Vec<Task> {
        self.tasks.clone()
    }
    fn all_packages(&self) -> Vec<WorkPackage> {
        self.packages.clone()
    }
    fn links_of_package(&self, id: i64) -> Vec<WorkPackageLink> {
        keep(&self.links, |l| l.work_package_id == id)
    }
    fn agents_of(&self, task: u128) -> Vec<Agent> {
        keep(&self.agents, |a| a.task_id == task)
    }
    fn dispatch_requests_of(&self, task: u128) -> Vec<DispatchRequest> {
        keep(&self.dispatch_requests, |d| d.task_id == task)
    }
    fn all_agents(&self) -> Vec<Agent> {
        self.agents.clone()
    }
    fn all_dispatch_requests(&self) -> Vec<DispatchRequest> {
        self.dispatch_requests.clone()
    }
    fn all_session_requests(&self) -> Vec<SessionRequest> {
        self.session_requests.clone()
    }
    fn all_feed_requests(&self) -> Vec<FeedRequest> {
        self.feed_requests.clone()
    }
    fn unseen_of(&self, who: &str) -> Vec<UnseenTask> {
        keep(&self.unseen, |u| u.subscriber == who)
    }
    fn bookmarks_of(&self, who: &str) -> Vec<Bookmark> {
        keep(&self.bookmarks, |b| b.subscriber == who)
    }
    fn orchestrations_of_epic(&self, epic: u128) -> Vec<HostOrchestration> {
        keep(&self.orchestrations, |o| o.epic_id == epic)
    }
    fn ready_mark_of(&self, _: u128) -> Option<ReadyMark> {
        None
    }
    fn changes_of_task(&self, _: u128) -> Vec<TaskChange> {
        Vec::new()
    }
    fn orchestrator(&self, id: i64) -> Option<Orchestrator> {
        self.orchestrators.iter().find(|o| o.id == id).cloned()
    }
    fn orchestrator_named(&self, name: &str) -> Option<Orchestrator> {
        self.orchestrators.iter().find(|o| o.name == name).cloned()
    }
    fn orchestrators_of_epic(&self, epic: u128) -> Vec<Orchestrator> {
        keep(&self.orchestrators, |o| o.epic_id == epic)
    }
    fn agent_named(&self, name: &str) -> bool {
        self.agents.iter().any(|a| a.name == name)
    }
    fn log_of_epic(&self, epic: u128) -> Vec<OrchestratorLogEntry> {
        keep(&self.log, |e| e.epic_id == epic)
    }
    fn board_orchestrator(&self) -> Option<BoardOrchestrator> {
        self.boards.iter().min_by_key(|b| b.id).cloned()
    }
    fn board_orchestrator_named(&self, name: &str) -> Option<BoardOrchestrator> {
        self.boards.iter().find(|b| b.name == name).cloned()
    }
    fn board_log_entries(&self) -> Vec<BoardLogEntry> {
        self.board_log.clone()
    }
    fn note(&self, id: i64) -> Option<EpicNote> {
        self.notes.iter().find(|n| n.id == id).cloned()
    }
    fn notes_of_epic(&self, epic: u128) -> Vec<EpicNote> {
        keep(&self.notes, |n| n.epic_id == epic)
    }
    fn waiting_item(&self, id: i64) -> Option<WaitingItem> {
        self.items.iter().find(|i| i.id == id).cloned()
    }
    fn items_of_epic(&self, epic: u128) -> Vec<WaitingItem> {
        keep(&self.items, |i| i.epic_id == epic)
    }
    fn items_of_task(&self, task: u128) -> Vec<WaitingItem> {
        keep(&self.items, |i| i.task_id == task)
    }
    fn subagents_of(&self, _: u128) -> Vec<TaskSubagent> {
        Vec::new()
    }
    fn watchers_of(&self, _: u128) -> Vec<TaskWatcher> {
        Vec::new()
    }
    fn retrievals_of(&self, _: u128) -> Vec<LearningRetrieval> {
        Vec::new()
    }
    fn verdicts_of(&self, _: u128) -> Vec<LearningVerdict> {
        Vec::new()
    }
    fn poll_owners_of(&self, scope_id: u128) -> Vec<PollOwner> {
        keep(&self.poll_owners, |p| p.scope_id == scope_id)
    }
    fn all_learnings(&self) -> Vec<Learning> {
        self.learnings.clone()
    }
    fn all_settings(&self) -> Vec<Setting> {
        self.settings.clone()
    }
    fn usage_events_recorded_by(&self, who: &str) -> Vec<UsageEvent> {
        keep(&self.usage_events, |e| e.recorded_by == who)
    }
    fn archived_task(&self, id: u128) -> Option<ArchivedTask> {
        self.archived_tasks.iter().find(|a| a.id == id).cloned()
    }
    fn all_archived_tasks(&self) -> Vec<ArchivedTask> {
        self.archived_tasks.clone()
    }
}

fn epic(id: u128, parent: u128, creator: &str) -> Epic {
    Epic {
        id,
        parent_epic_id: parent,
        created_by: creator.to_string(),
        ..blank_epic()
    }
}

fn task(id: u128, epic_id: u128, creator: &str, owner: &str) -> Task {
    Task {
        id,
        epic_id,
        created_by: creator.to_string(),
        owner: owner.to_string(),
        ..blank_task()
    }
}

fn ids<T,K>(rows: &[T], id: impl Fn(&T) -> K) -> Vec<K> {
    rows.iter().map(id).collect()
}

/// Epic 2 is under epic 1, epic 3 under 2 (bob made it), epic 4 under 3,
/// and epic 5 under 2. Epic 6 is a root bob made.
fn tree() -> Store {
    Store {
        epics: vec![
            epic(1, 0, "ann"),
            epic(2, 1, "ann"),
            epic(3, 2, "bob"),
            epic(4, 3, "bob"),
            epic(5, 2, "ann"),
            epic(6, 0, "bob"),
        ],
        ..Store::default()
    }
}

/// One person uses the store, so every epic, task and package is served,
/// whoever made it and wherever it sits (`sync.allium:
/// SubscribeOnceIdentityIsSettled`).
#[test]
fn every_epic_task_and_package_is_served_whoever_made_it() {
    let mut store = tree();
    store.tasks = vec![
        task(10, 2, "bob", ""),
        task(11, 0, "bob", "bob"),
        task(12, 6, "", ""),
    ];
    store.packages = vec![
        WorkPackage {
            id: 1,
            created_by: "bob".into(),
            ..blank_work_package()
        },
        WorkPackage {
            id: 2,
            created_by: String::new(),
            ..blank_work_package()
        },
    ];
    assert_eq!(ids(&epics_served(&store), |e| e.id), [1, 2, 3, 4, 5, 6]);
    assert_eq!(ids(&tasks_served(&store), |t| t.id), [10, 11, 12]);
    assert_eq!(ids(&packages_served(&store), |p| p.id), [1, 2]);
}

#[test]
fn every_link_of_every_package_is_served() {
    let mut store = tree();
    store.tasks = vec![task(10, 2, "bob", ""), task(11, 3, "bob", "")];
    store.packages = vec![
        WorkPackage {
            id: 1,
            created_by: "bob".into(),
            ..blank_work_package()
        },
        WorkPackage {
            id: 2,
            created_by: "ann".into(),
            ..blank_work_package()
        },
    ];
    let link = |package, item, kind: &str| WorkPackageLink {
        id: work_package_link_id(package, kind, item),
        work_package_id: package,
        kind: kind.to_string(),
        item_id: item,
        created_at: String::new(),
    };
    store.links = vec![
        link(1, 10, WORK_PACKAGE_ITEM_TASK),
        link(1, 3, WORK_PACKAGE_ITEM_EPIC),
        link(2, 11, WORK_PACKAGE_ITEM_TASK),
        // Package 9 is gone: its link is not served.
        link(9, 2, WORK_PACKAGE_ITEM_EPIC),
    ];
    let mut items: Vec<u128> = links_served(&store).into_iter().map(|l| l.item_id).collect();
    items.sort();
    assert_eq!(items, [3, 10, 11]);
}

/// ADR 0007: one board serves the store, so every agent and every request row
/// is served, whatever host it names and whoever holds its task
/// (`sync.allium: SubscribeToDispatchRequests`, `SubscribeToSessionRequests`,
/// `SubscribeToFeedRequests`).
#[test]
fn request_and_agent_rows_are_served_whatever_their_host() {
    let mut store = tree();
    store.dispatch_requests = vec![
        DispatchRequest {
            id: 1,
            task_id: 10,
            host: "ann-laptop".into(),
            ..blank_dispatch_request()
        },
        DispatchRequest {
            id: 2,
            task_id: 10,
            host: "gone-laptop".into(),
            ..blank_dispatch_request()
        },
    ];
    store.session_requests = vec![SessionRequest {
        id: 1,
        task_id: 11,
        host: String::new(),
        ..blank_session_request()
    }];
    store.feed_requests = vec![FeedRequest {
        id: 1,
        host: "gone-laptop".into(),
        ..blank_feed_request()
    }];
    store.agents = vec![
        Agent {
            id: 1,
            task_id: 10,
            host: "gone-laptop".into(),
            ..blank_agent()
        },
        Agent {
            id: 2,
            task_id: 11,
            host: String::new(),
            ..blank_agent()
        },
    ];
    assert_eq!(ids(&dispatch_requests_served(&store), |d| d.id), [1, 2]);
    assert_eq!(ids(&session_requests_served(&store), |s| s.id), [1]);
    assert_eq!(ids(&feed_requests_served(&store), |f| f.id), [1]);
    assert_eq!(ids(&agents_served(&store), |a| a.id), [1, 2]);
}

#[test]
fn unseen_marks_are_the_callers_own_on_tasks_that_exist() {
    let mut store = tree();
    store.tasks = vec![task(10, 2, "bob", "")];
    let mark = |who: &str, task_id| UnseenTask {
        id: unseen_id(who, task_id),
        task_id,
        subscriber: who.to_string(),
    };
    store.unseen = vec![mark("ann", 10), mark("ann", 11), mark("bob", 10)];
    // Task 11 is gone: its mark is not served.
    assert_eq!(ids(&own_unseen_of(&store, "ann"), |u| u.task_id), [10]);
    assert_eq!(ids(&own_unseen_of(&store, "bob"), |u| u.task_id), [10]);
}

#[test]
fn bookmarks_are_the_callers_own_on_tasks_that_exist() {
    let mut store = tree();
    store.tasks = vec![task(10, 2, "bob", "")];
    let mark = |who: &str, task_id| Bookmark {
        id: bookmark_id(who, task_id),
        task_id,
        subscriber: who.to_string(),
    };
    store.bookmarks = vec![mark("ann", 10), mark("ann", 11), mark("bob", 10)];
    assert_eq!(ids(&own_bookmarks_of(&store, "ann"), |b| b.task_id), [10]);
    assert_eq!(ids(&own_bookmarks_of(&store, "bob"), |b| b.task_id), [10]);
}

#[test]
fn every_poll_owner_whose_scope_exists_is_served() {
    let mut store = tree();
    store.tasks = vec![task(7, 6, "carol", "")];
    let owner = |id, scope: &str, scope_id| PollOwner {
        id,
        scope: scope.to_string(),
        scope_id,
        ..blank_poll_owner()
    };
    store.poll_owners = vec![
        owner(1, POLL_SCOPE_EPIC, 2),
        owner(2, POLL_SCOPE_EPIC, 6),
        owner(3, POLL_SCOPE_TASK, 7),
        // Epic 7 and task 6 do not exist.
        owner(4, POLL_SCOPE_EPIC, 7),
        owner(5, POLL_SCOPE_TASK, 6),
    ];
    assert_eq!(ids(&poll_owners_served(&store), |p| p.id), [1, 2, 3]);
}

#[test]
fn every_learning_is_served_to_everyone() {
    let mut store = tree();
    let learning = |id, scope: &str, author: &str| Learning {
        id,
        scope: scope.to_string(),
        author: author.to_string(),
        ..blank_learning()
    };
    store.learnings = vec![
        learning(1, "repo", "bob"),
        learning(2, "user", "bob"),
        learning(3, "epic", ""),
    ];
    assert_eq!(ids(&learnings_served(&store), |l| l.id), [1, 2, 3]);
}

#[test]
fn every_setting_is_served_whatever_host_it_names() {
    let mut store = tree();
    let setting = |id: &str, host: &str| Setting {
        id: id.into(),
        host: host.into(),
        key: "k".into(),
        value: "v".into(),
    };
    store.settings = vec![setting("h1/k", "h1"), setting("h2/j", "h2"), setting("/m", "")];
    let seen: Vec<String> = settings_served(&store).into_iter().map(|s| s.id).collect();
    assert_eq!(seen, ["h1/k", "h2/j", "/m"]);
}

#[test]
fn usage_is_summarised_for_whoever_recorded_it() {
    let mut store = tree();
    let event = |id, who: &str, action: &str, at: &str| UsageEvent {
        id,
        recorded_by: who.to_string(),
        category: "keybinding".to_string(),
        action: action.to_string(),
        recorded_at: at.to_string(),
        actor: "human".to_string(),
        ..blank_usage_event()
    };
    store.usage_events = vec![
        event(1, "ann", "open", "2026-01-01 10:00:00.000"),
        event(2, "ann", "open", "2026-01-03 10:00:00.000"),
        event(3, "ann", "close", "2026-01-02 10:00:00.000"),
        event(4, "bob", "open", "2026-01-02 10:00:00.000"),
        event(5, "", "open", "2026-01-02 10:00:00.000"),
    ];
    let filter = UsageFilter {
        limit: 50,
        ..UsageFilter::default()
    };
    let ann = usage_summary_for(&store, "ann", &filter);
    // Rarest first; only ann's rows, none of bob's or the nobody row.
    let shape: Vec<_> = ann
        .iter()
        .map(|r| (r.action.as_str(), r.count, r.last_used.as_str()))
        .collect();
    assert_eq!(
        shape,
        [
            ("close", 1, "2026-01-02 10:00:00.000"),
            ("open", 2, "2026-01-03 10:00:00.000")
        ]
    );
    assert_eq!(usage_summary_for(&store, "bob", &filter)[0].count, 1);
    assert!(usage_summary_for(&store, "carol", &filter).is_empty());

    let since = UsageFilter {
        since: Some("2026-01-02 10:00:00.000".to_string()),
        ..filter.clone()
    };
    let counts: Vec<_> = usage_summary_for(&store, "ann", &since)
        .iter()
        .map(|r| (r.action.clone(), r.count))
        .collect();
    assert_eq!(counts, [("close".to_string(), 1), ("open".to_string(), 1)]);

    let wrong_actor = UsageFilter {
        actor: Some("agent".to_string()),
        ..filter.clone()
    };
    assert!(usage_summary_for(&store, "ann", &wrong_actor).is_empty());
    let one = UsageFilter { limit: 1, ..filter };
    assert_eq!(usage_summary_for(&store, "ann", &one).len(), 1);
}

fn status_task(id: u128, epic_id: u128, status: &str) -> Task {
    Task {
        status: status.to_string(),
        ..task(id, epic_id, "ann", "")
    }
}

/// An epic delete has no status guard (`epics.allium: DeleteEpic`), so
/// unfinished tasks in its subtree block nothing.
#[test]
fn delete_check_passes_an_epic_whose_subtree_holds_unfinished_tasks() {
    let mut store = tree();
    store.tasks = vec![
        status_task(30, 5, "running"),
        status_task(20, 2, "done"),
        status_task(25, 2, "review"),
    ];
    assert_eq!(delete_check_for(&store, &[], &[1]), DeleteCheck::default());
}

#[test]
fn delete_check_passes_done_and_missing_rows() {
    let mut store = tree();
    store.tasks = vec![status_task(10, 2, "done")];
    assert_eq!(
        delete_check_for(&store, &[10, 999], &[999]),
        DeleteCheck::default()
    );
}

#[test]
fn delete_check_for_a_plain_task_reports_it_when_not_done() {
    let mut store = tree();
    store.tasks = vec![status_task(10, 2, "backlog")];
    let check = delete_check_for(&store, &[10], &[]);
    assert_eq!(check.blockers.len(), 1);
    assert_eq!(
        (check.blockers[0].epic_id, check.blockers[0].task_id),
        (0, 10)
    );
}

fn switched_on(epic_id: u128, host: &str) -> HostOrchestration {
    HostOrchestration {
        id: 0,
        epic_id,
        host: host.into(),
        start_rule: START_RULE_MARKED_ONLY.into(),
        max_parallel: 0,
        switched_on_at: String::new(),
        last_closed_at: String::new(),
        closing_pending: false,
    }
}

#[test]
fn an_orchestrators_name_skips_one_an_agent_holds() {
    let store = Store {
        orchestrations: vec![switched_on(1, "h")],
        agents: vec![Agent {
            name: AGENT_NAMES[0].into(),
            ..blank_agent()
        }],
        ..Store::default()
    };

    let row = check_ensure_orchestrator(&store, 1, 0)
        .unwrap()
        .expect("a new row");

    assert_eq!(row.name, AGENT_NAMES[1]);
}

#[test]
fn an_orchestrators_name_skips_one_another_orchestrator_holds() {
    let held = check_ensure_orchestrator(
        &Store {
            orchestrations: vec![switched_on(1, "h1")],
            ..Store::default()
        },
        1,
        0,
    )
    .unwrap()
    .unwrap();
    let store = Store {
        orchestrations: vec![switched_on(1, "h1"), switched_on(2, "h1")],
        orchestrators: vec![held.clone()],
        ..Store::default()
    };

    let row = check_ensure_orchestrator(&store, 2, 0).unwrap().unwrap();

    assert_eq!(held.name, AGENT_NAMES[0]);
    assert_eq!(row.name, AGENT_NAMES[1]);
}

/// An epic 2 whose parent, epic 9, does not exist.
fn broken_chain() -> Store {
    Store {
        epics: vec![epic(2, 9, "alice")],
        tasks: vec![task(5, 2, "alice", "")],
        ..Store::default()
    }
}

#[test]
fn a_chain_naming_a_missing_epic_is_refused_not_read_as_uncovered() {
    let store = broken_chain();
    let why = covering_orchestration(&store, 2).unwrap_err();
    assert!(why.contains("epic 00000000-0000-0000-0000-000000000009"), "{why}");
    assert!(check_start_limit(&store, &store.tasks[0]).is_err());
}

#[test]
fn a_chain_that_loops_is_refused() {
    let store = Store {
        epics: vec![epic(1, 2, "alice"), epic(2, 1, "alice")],
        ..Store::default()
    };
    for why in [
        covering_orchestration(&store, 1).unwrap_err(),
        surviving_ancestor(&store, 1, &[1, 2].into()).unwrap_err(),
    ] {
        assert!(why.contains("deeper than"), "{why}");
        let id = why.strip_prefix("epic ").unwrap().split_once("'s").unwrap().0;
        assert_eq!(spacetimedb::Uuid::parse_str(id).unwrap().as_u128(), 1);
    }
}

#[test]
fn switching_on_under_a_broken_chain_is_refused() {
    let store = Store {
        epics: vec![epic(2, 9, "alice"), epic(3, 2, "alice")],
        ..Store::default()
    };
    assert!(check_switch_orchestrator_on(&store, 3, None, None).is_err());
}

#[test]
fn a_whole_chain_with_no_switch_is_uncovered() {
    let store = Store {
        epics: vec![epic(1, 0, "alice"), epic(2, 1, "alice")],
        ..Store::default()
    };
    assert_eq!(covering_orchestration(&store, 2), Ok(None));
}


fn own_item(id: i64, host: &str) -> WaitingItem {
    WaitingItem {
        id,
        epic_id: 0,
        host: host.into(),
        task_id: 0,
        about: "limit full".into(),
        tried: "t".into(),
        recommendation: String::new(),
        raised_at: String::new(),
        resolved_at: String::new(),
        options: None,
        answered_at: String::new(),
        answer_option: 0,
        answer_text: String::new(),
        answered_by: String::new(),
        answer_rule: String::new(),
        notified_at: String::new(),
    }
}

/// A board orchestrator's own item has no epic to hold, so every own item
/// reaches the board, whatever host it names (`core.allium:
/// WaitingItem.is_own_item`, `ExactlyOneBoardOrchestrator`).
#[test]
fn every_own_item_reaches_the_board_whatever_its_host() {
    let store = Store {
        items: vec![own_item(1, "old-id"), own_item(2, "")],
        ..Store::default()
    };
    let ids: Vec<i64> = waiting_items_served(&store)
        .into_iter()
        .map(|i| i.id)
        .collect();
    assert_eq!(ids, vec![1, 2]);
}

fn board(id: i64, host: &str, name: &str) -> BoardOrchestrator {
    BoardOrchestrator {
        dispatch_session_id: None,
        id,
        host: host.into(),
        name: name.into(),
        tmux_window: String::new(),
        started_at: String::new(),
        restarted_once: false,
        session_died: false,
        last_turn_at: String::new(),
        operator_opened: false,
        restart_asked_at: String::new(),
    }
}

/// The view serves the one board orchestrator, the lowest id should the
/// store hold two, and the whole board log, whatever host each row names
/// (`core.allium: ExactlyOneBoardOrchestrator`).
#[test]
fn the_view_serves_the_one_board_orchestrator_and_its_whole_log() {
    let store = Store {
        boards: vec![board(2, "", "omar"), board(1, "old-id", "ines")],
        board_log: vec![
            board_log_entry(BOARD_LOG_SESSION, 0, 0, "session started"),
            board_log_entry(BOARD_LOG_SESSION, 0, 0, "session ended"),
        ],
        ..Store::default()
    };
    let names: Vec<String> = visible_board_orchestrators_of(&store)
        .into_iter()
        .map(|b| b.name)
        .collect();
    assert_eq!(names, vec!["ines".to_string()]);
    assert_eq!(store.board_log_entries().len(), 2);
}

/// `OrchestratorNamesAreUnique`: a board orchestrator's name is taken for
/// every other agent and orchestrator.
#[test]
fn a_board_orchestrators_name_is_taken() {
    let store = Store {
        boards: vec![board(1, "old-id", "ines")],
        ..Store::default()
    };
    assert!(name_taken(&store, "ines"));
    assert!(!name_taken(&store, "omar"));
}

/// `ExactlyOneBoardOrchestrator`: a row under any host stops a second one.
#[test]
fn no_second_board_orchestrator_is_created_whatever_the_host() {
    let store = Store {
        boards: vec![board(1, "old-id", "ines")],
        ..Store::default()
    };
    assert_eq!(check_ensure_board_orchestrator(&store, 0), Ok(None));
    let first = check_ensure_board_orchestrator(&Store::default(), 0)
        .unwrap()
        .expect("the first row");
    assert_eq!(first.host, "", "a new row writes no host");
}

/// B31's down item is told apart from the other own items by its fixed text
/// and its having no options, whatever host it names.
#[test]
fn only_the_down_item_counts_as_the_down_item() {
    let down = WaitingItem {
        about: BOARD_DOWN_ABOUT.into(),
        ..own_item(1, "old-id")
    };
    assert!(is_open_board_down_item(&down));
    assert!(is_open_board_down_item(&WaitingItem {
        host: String::new(),
        ..down.clone()
    }));
    assert!(!is_open_board_down_item(&own_item(2, "old-id")));
    let resolved = WaitingItem {
        resolved_at: "2026-12-11T00:00:00Z".into(),
        ..down.clone()
    };
    assert!(!is_open_board_down_item(&resolved));
    let with_options = WaitingItem {
        options: Some(Vec::new()),
        ..down
    };
    assert!(!is_open_board_down_item(&with_options));
}

// obligation: rule-failure.BoardOrchestratorClosesEpic.4
#[test]
fn a_live_agent_blocks_a_board_close_even_on_a_done_task() {
    let mut epic = blank_epic();
    epic.id = 1;
    let mut t = task(2, 1, "alice", "");
    t.status = DONE.into();
    let store = Store {
        tasks: vec![t],
        agents: vec![Agent {
            task_id: 2,
            state: AGENT_CURRENT.into(),
            tmux_window: "alice".into(),
            ..blank_agent()
        }],
        ..Store::default()
    };
    let patch = EpicPatch {
        board_close_reason: Some("finished".into()),
        status: Some(DONE.into()),
        ..EpicPatch::default()
    };
    assert!(board_close_entry(&store, &epic, &patch).unwrap_err().contains("live agents"));
}
