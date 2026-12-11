//! The per-caller views' bodies (`views.rs`) over a plain in-test store, the
//! same functions the module runs over a `ViewContext` and the in-memory store
//! runs over its own rows. Spec: `docs/architecture.md`, "Read enforcement: per-caller views".

use super::*;

#[derive(Default)]
struct Store {
    epics: Vec<Epic>,
    tasks: Vec<Task>,
    packages: Vec<WorkPackage>,
    subscriptions: Vec<Subscription>,
    links: Vec<WorkPackageLink>,
    agents: Vec<Agent>,
    dispatch_requests: Vec<DispatchRequest>,
    session_requests: Vec<SessionRequest>,
    feed_requests: Vec<FeedRequest>,
    unseen: Vec<UnseenTask>,
    bookmarks: Vec<Bookmark>,
    poll_owners: Vec<PollOwner>,
    learnings: Vec<Learning>,
    hosts: Vec<Host>,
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
    fn epic(&self, id: i64) -> Option<Epic> {
        self.epics.iter().find(|e| e.id == id).cloned()
    }
    fn task(&self, id: i64) -> Option<Task> {
        self.tasks.iter().find(|t| t.id == id).cloned()
    }
    fn package(&self, id: i64) -> Option<WorkPackage> {
        self.packages.iter().find(|p| p.id == id).cloned()
    }
    fn subscriptions_of(&self, who: &str) -> Vec<Subscription> {
        keep(&self.subscriptions, |s| s.subscriber == who)
    }
    fn epics_under(&self, parent: i64) -> Vec<Epic> {
        keep(&self.epics, |e| e.parent_epic_id == parent)
    }
    fn epics_created_by(&self, who: &str) -> Vec<Epic> {
        keep(&self.epics, |e| e.created_by == who)
    }
    fn tasks_in_epic(&self, epic: i64) -> Vec<Task> {
        keep(&self.tasks, |t| t.epic_id == epic)
    }
    fn tasks_owned_by(&self, who: &str) -> Vec<Task> {
        keep(&self.tasks, |t| t.owner == who)
    }
    fn tasks_created_by(&self, who: &str) -> Vec<Task> {
        keep(&self.tasks, |t| t.created_by == who)
    }
    fn packages_created_by(&self, who: &str) -> Vec<WorkPackage> {
        keep(&self.packages, |p| p.created_by == who)
    }
    fn links_of_package(&self, id: i64) -> Vec<WorkPackageLink> {
        keep(&self.links, |l| l.work_package_id == id)
    }
    fn agents_of(&self, task: i64) -> Vec<Agent> {
        keep(&self.agents, |a| a.task_id == task)
    }
    fn dispatch_requests_of(&self, task: i64) -> Vec<DispatchRequest> {
        keep(&self.dispatch_requests, |d| d.task_id == task)
    }
    fn session_requests_of(&self, task: i64) -> Vec<SessionRequest> {
        keep(&self.session_requests, |s| s.task_id == task)
    }
    fn agents_on_host(&self, host: &str) -> Vec<Agent> {
        keep(&self.agents, |a| a.host == host)
    }
    fn dispatch_requests_on_host(&self, host: &str) -> Vec<DispatchRequest> {
        keep(&self.dispatch_requests, |d| d.host == host)
    }
    fn session_requests_on_host(&self, host: &str) -> Vec<SessionRequest> {
        keep(&self.session_requests, |s| s.host == host)
    }
    fn feed_requests_on_host(&self, host: &str) -> Vec<FeedRequest> {
        keep(&self.feed_requests, |f| f.host == host)
    }
    fn unseen_of(&self, who: &str) -> Vec<UnseenTask> {
        keep(&self.unseen, |u| u.subscriber == who)
    }
    fn bookmarks_of(&self, who: &str) -> Vec<Bookmark> {
        keep(&self.bookmarks, |b| b.subscriber == who)
    }
    fn orchestration_of(&self, epic: i64, host: &str) -> Option<HostOrchestration> {
        self.orchestrations
            .iter()
            .find(|o| o.epic_id == epic && o.host == host)
            .cloned()
    }
    fn orchestrations_of_epic(&self, epic: i64) -> Vec<HostOrchestration> {
        keep(&self.orchestrations, |o| o.epic_id == epic)
    }
    fn ready_mark_of(&self, _: i64) -> Option<ReadyMark> {
        None
    }
    fn changes_of_task(&self, _: i64) -> Vec<TaskChange> {
        Vec::new()
    }
    fn orchestrator(&self, id: i64) -> Option<Orchestrator> {
        self.orchestrators.iter().find(|o| o.id == id).cloned()
    }
    fn orchestrator_named(&self, name: &str) -> Option<Orchestrator> {
        self.orchestrators.iter().find(|o| o.name == name).cloned()
    }
    fn orchestrators_of_epic(&self, epic: i64) -> Vec<Orchestrator> {
        keep(&self.orchestrators, |o| o.epic_id == epic)
    }
    fn agent_named(&self, name: &str) -> bool {
        self.agents.iter().any(|a| a.name == name)
    }
    fn log_of_epic(&self, epic: i64) -> Vec<OrchestratorLogEntry> {
        keep(&self.log, |e| e.epic_id == epic)
    }
    fn board_orchestrator_of(&self, host: &str) -> Option<BoardOrchestrator> {
        self.boards.iter().find(|b| b.host == host).cloned()
    }
    fn board_orchestrator_named(&self, name: &str) -> Option<BoardOrchestrator> {
        self.boards.iter().find(|b| b.name == name).cloned()
    }
    fn board_log_of(&self, host: &str) -> Vec<BoardLogEntry> {
        keep(&self.board_log, |e| e.host == host)
    }
    fn note(&self, id: i64) -> Option<EpicNote> {
        self.notes.iter().find(|n| n.id == id).cloned()
    }
    fn notes_of_epic(&self, epic: i64) -> Vec<EpicNote> {
        keep(&self.notes, |n| n.epic_id == epic)
    }
    fn waiting_item(&self, id: i64) -> Option<WaitingItem> {
        self.items.iter().find(|i| i.id == id).cloned()
    }
    fn items_of_epic(&self, epic: i64) -> Vec<WaitingItem> {
        keep(&self.items, |i| i.epic_id == epic)
    }
    fn items_of_task(&self, task: i64) -> Vec<WaitingItem> {
        keep(&self.items, |i| i.task_id == task)
    }
    fn subagents_of(&self, _: i64) -> Vec<TaskSubagent> {
        Vec::new()
    }
    fn watchers_of(&self, _: i64) -> Vec<TaskWatcher> {
        Vec::new()
    }
    fn retrievals_of(&self, _: i64) -> Vec<LearningRetrieval> {
        Vec::new()
    }
    fn verdicts_of(&self, _: i64) -> Vec<LearningVerdict> {
        Vec::new()
    }
    fn poll_owners_of(&self, scope_id: i64) -> Vec<PollOwner> {
        keep(&self.poll_owners, |p| p.scope_id == scope_id)
    }
    fn all_learnings(&self) -> Vec<Learning> {
        self.learnings.clone()
    }
    fn hosts_owned_by(&self, owner: &str) -> Vec<Host> {
        keep(&self.hosts, |h| h.owner == owner)
    }
    fn settings_of(&self, host: &str) -> Vec<Setting> {
        keep(&self.settings, |s| s.host == host)
    }
    fn usage_events_recorded_by(&self, who: &str) -> Vec<UsageEvent> {
        keep(&self.usage_events, |e| e.recorded_by == who)
    }
    fn archived_task(&self, id: i64) -> Option<ArchivedTask> {
        self.archived_tasks.iter().find(|a| a.id == id).cloned()
    }
    fn all_archived_tasks(&self) -> Vec<ArchivedTask> {
        self.archived_tasks.clone()
    }
}

fn epic(id: i64, parent: i64, creator: &str) -> Epic {
    Epic {
        id,
        parent_epic_id: parent,
        created_by: creator.to_string(),
        ..blank_epic()
    }
}

fn task(id: i64, epic_id: i64, creator: &str, owner: &str) -> Task {
    Task {
        id,
        epic_id,
        created_by: creator.to_string(),
        owner: owner.to_string(),
        ..blank_task()
    }
}

fn follow(who: &str, epic_id: i64) -> Subscription {
    Subscription {
        id: format!("{who}/{epic_id}"),
        epic_id,
        subscriber: who.to_string(),
    }
}

fn ids<T>(rows: &[T], id: impl Fn(&T) -> i64) -> Vec<i64> {
    rows.iter().map(id).collect()
}

/// Ann follows epic 1. Epic 2 is under it, epic 3 under 2 (bob made it),
/// epic 4 under 3, and epic 5 under 2. Epic 6 is a root bob made that nobody
/// follows.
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
        subscriptions: vec![follow("ann", 1)],
        ..Store::default()
    }
}

#[test]
fn covered_epics_walks_down_at_any_depth_whoever_made_each_epic() {
    let store = tree();
    assert_eq!(
        ids(&covered_epics_of(&store, "ann"), |e| e.id),
        [1, 2, 3, 4, 5]
    );
    // Bob follows nothing: delivery narrows by follows, not by who made it.
    assert!(covered_epics_of(&store, "bob").is_empty());
}

#[test]
fn covered_tasks_follow_the_covered_epics() {
    let mut store = tree();
    store.tasks = vec![
        task(10, 2, "bob", ""),
        task(11, 3, "bob", ""),
        task(12, 6, "bob", ""),
    ];
    assert_eq!(ids(&covered_tasks_of(&store, "ann"), |t| t.id), [10, 11]);
    assert!(covered_tasks_of(&store, "bob").is_empty());
}

#[test]
fn own_creations_are_what_the_caller_made_or_owns() {
    let mut store = tree();
    store.tasks = vec![task(10, 6, "ann", ""), task(11, 0, "ann", "ann")];
    assert_eq!(ids(&own_tasks_of(&store, "ann"), |t| t.id), [10, 11]);
    assert_eq!(ids(&own_epics_of(&store, "ann"), |e| e.id), [1, 2, 5]);
    assert_eq!(ids(&own_epics_of(&store, "bob"), |e| e.id), [3, 4, 6]);
}

#[test]
fn an_epic_less_task_belongs_to_its_owner_alone() {
    let mut store = tree();
    store.tasks = vec![task(11, 0, "bob", "bob")];
    assert!(held_tasks_of(&store, "ann").is_empty());
    assert_eq!(ids(&held_tasks_of(&store, "bob"), |t| t.id), [11]);
}

#[test]
fn held_epics_are_the_ones_the_caller_made_or_covers() {
    let store = tree();
    assert_eq!(ids(&held_epics_of(&store, "ann"), |e| e.id), [1, 2, 3, 4, 5]);
    assert_eq!(ids(&held_epics_of(&store, "bob"), |e| e.id), [3, 4, 6]);
    assert!(held_epics_of(&store, "carol").is_empty());
}

#[test]
fn packages_are_served_to_their_creator() {
    let mut store = tree();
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
    assert_eq!(ids(&own_packages_of(&store, "ann"), |p| p.id), [2]);
    assert_eq!(ids(&own_packages_of(&store, "bob"), |p| p.id), [1]);
}

#[test]
fn every_link_of_a_held_package_is_served() {
    let mut store = tree();
    store.tasks = vec![task(10, 2, "bob", ""), task(11, 3, "bob", "")];
    store.packages = vec![WorkPackage {
        id: 1,
        created_by: "bob".into(),
        ..blank_work_package()
    }];
    let link = |item, kind: &str| WorkPackageLink {
        id: work_package_link_id(1, kind, item),
        work_package_id: 1,
        kind: kind.to_string(),
        item_id: item,
        created_at: String::new(),
    };
    store.links = vec![
        link(10, WORK_PACKAGE_ITEM_TASK),
        link(11, WORK_PACKAGE_ITEM_TASK),
        link(3, WORK_PACKAGE_ITEM_EPIC),
        link(2, WORK_PACKAGE_ITEM_EPIC),
    ];
    let seen = |who| {
        links_visible_to(&store, who)
            .into_iter()
            .map(|l| l.item_id)
            .collect::<Vec<_>>()
    };
    assert!(seen("ann").is_empty());
    let mut bob = seen("bob");
    bob.sort();
    assert_eq!(bob, [2, 3, 10, 11]);
}

#[test]
fn rows_about_a_task_are_served_only_for_tasks_the_caller_holds() {
    let mut store = tree();
    store.tasks = vec![task(10, 2, "bob", ""), task(11, 6, "carol", "")];
    store.agents = vec![
        Agent {
            id: 1,
            task_id: 10,
            ..blank_agent()
        },
        Agent {
            id: 2,
            task_id: 11,
            ..blank_agent()
        },
    ];
    // Ann covers task 10; bob made it; nobody but carol holds task 11.
    assert_eq!(ids(&agents_of_held(&store, "ann"), |a| a.id), [1]);
    assert_eq!(ids(&agents_of_held(&store, "bob"), |a| a.id), [1]);
    assert_eq!(ids(&agents_of_held(&store, "carol"), |a| a.id), [2]);
}

/// Y3: a request row follows the HOST, not whether the caller holds the task.
/// A caller who dispatched a task and then stopped holding it (an unfollowed
/// epic) still gets the requests and agents on their own hosts, and nobody
/// else's.
#[test]
fn request_and_agent_rows_follow_the_callers_hosts_not_the_held_task() {
    let mut store = tree();
    // Task 10 sits in bob's epic 6, which ann neither made nor follows.
    store.tasks = vec![task(10, 6, "bob", "")];
    store.hosts = vec![
        Host {
            id: "ann-laptop".into(),
            owner: "ann".into(),
            label: String::new(),
        },
        Host {
            id: "bob-laptop".into(),
            owner: "bob".into(),
            label: String::new(),
        },
    ];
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
            host: "bob-laptop".into(),
            ..blank_dispatch_request()
        },
    ];
    store.session_requests = vec![SessionRequest {
        id: 1,
        task_id: 10,
        host: "ann-laptop".into(),
        ..blank_session_request()
    }];
    store.agents = vec![Agent {
        id: 1,
        task_id: 10,
        host: "ann-laptop".into(),
        ..blank_agent()
    }];
    assert_eq!(
        ids(&dispatch_requests_of_held(&store, "ann"), |d| d.id),
        [1]
    );
    assert_eq!(ids(&session_requests_of_held(&store, "ann"), |s| s.id), [1]);
    // A feed request is about no held task: only its host's owner sees it.
    store.feed_requests = vec![FeedRequest {
        id: 1,
        host: "ann-laptop".into(),
        ..blank_feed_request()
    }];
    assert_eq!(ids(&feed_requests_of_owner(&store, "ann"), |f| f.id), [1]);
    assert!(feed_requests_of_owner(&store, "bob").is_empty());
    assert_eq!(ids(&agents_of_held(&store, "ann"), |a| a.id), [1]);
    // Bob holds the task, so he sees every request about it.
    assert_eq!(
        ids(&dispatch_requests_of_held(&store, "bob"), |d| d.id),
        [1, 2]
    );
}

/// M12: a task that has a current agent, or an open request, on a host the
/// caller owns is held by the caller, though no follow covers it. Otherwise
/// the host's reactor gets a wrap-up request for a task `get_task` cannot
/// answer, and the task's subagent rows vanish from the agent tree.
#[test]
fn a_task_running_on_the_callers_host_is_held_without_a_follow() {
    let mut store = tree();
    store.subscriptions.retain(|s| s.subscriber != "ann");
    // Task 10 is in an epic ann no longer follows.
    store.tasks = vec![task(10, 2, "bob", ""), task(11, 2, "bob", "")];
    store.hosts = vec![Host {
        id: "ann-laptop".into(),
        owner: "ann".into(),
        label: String::new(),
    }];
    assert!(held_tasks_of(&store, "ann").is_empty());

    store.agents = vec![Agent {
        id: 1,
        task_id: 10,
        host: "ann-laptop".into(),
        state: AGENT_CURRENT.into(),
        ..blank_agent()
    }];
    assert_eq!(ids(&held_tasks_of(&store, "ann"), |t| t.id), [10]);
    // Bob's host is not ann's: the task is not ann's to hold on that account.
    store.agents[0].host = "bob-laptop".into();
    assert!(held_tasks_of(&store, "ann").is_empty());

    // An ended agent holds nothing; an open request does; a finished one not.
    store.agents[0].host = "ann-laptop".into();
    store.agents[0].state = AGENT_ENDED.into();
    assert!(held_tasks_of(&store, "ann").is_empty());
    store.dispatch_requests = vec![DispatchRequest {
        id: 1,
        task_id: 10,
        host: "ann-laptop".into(),
        state: DISPATCH_PROVISIONING.into(),
        ..blank_dispatch_request()
    }];
    assert_eq!(ids(&held_tasks_of(&store, "ann"), |t| t.id), [10]);
    store.dispatch_requests[0].state = DISPATCH_FAILED.into();
    assert!(held_tasks_of(&store, "ann").is_empty());
    store.session_requests = vec![SessionRequest {
        id: 1,
        task_id: 11,
        host: "ann-laptop".into(),
        state: SESSION_RUNNING.into(),
        ..blank_session_request()
    }];
    assert_eq!(ids(&held_tasks_of(&store, "ann"), |t| t.id), [11]);
    // The rows about the held task follow.
    store.agents[0].state = AGENT_CURRENT.into();
    store.agents[0].task_id = 11;
    assert_eq!(ids(&agents_of_held(&store, "ann"), |a| a.id), [1]);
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
fn a_poll_owner_follows_its_epic_or_its_task() {
    let mut store = tree();
    store.tasks = vec![task(6, 6, "carol", "")];
    let owner = |id, scope: &str, scope_id| PollOwner {
        id,
        scope: scope.to_string(),
        scope_id,
        ..blank_poll_owner()
    };
    store.poll_owners = vec![
        owner(1, POLL_SCOPE_EPIC, 2),
        owner(2, POLL_SCOPE_EPIC, 6),
        // Task 6 is in epic 6; the id collides with epic 6 on purpose.
        owner(3, POLL_SCOPE_TASK, 6),
    ];
    // Ann holds epic 2 (covered); bob holds epic 6 (made); carol task 6.
    assert_eq!(ids(&poll_owners_visible_to(&store, "ann"), |p| p.id), [1]);
    assert_eq!(ids(&poll_owners_visible_to(&store, "bob"), |p| p.id), [2]);
    assert_eq!(ids(&poll_owners_visible_to(&store, "carol"), |p| p.id), [3]);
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
    assert_eq!(ids(&learnings_visible_to(&store), |l| l.id), [1, 2, 3]);
}

#[test]
fn settings_are_served_to_the_owner_of_their_host_only() {
    let mut store = tree();
    store.hosts = vec![
        Host {
            id: "h1".into(),
            label: String::new(),
            owner: "ann".into(),
        },
        Host {
            id: "h2".into(),
            label: String::new(),
            owner: "bob".into(),
        },
    ];
    store.settings = vec![
        Setting {
            id: "h1/k".into(),
            host: "h1".into(),
            key: "k".into(),
            value: "v".into(),
        },
        Setting {
            id: "h2/k".into(),
            host: "h2".into(),
            key: "k".into(),
            value: "v".into(),
        },
    ];
    let seen = |who| {
        settings_visible_to(&store, who)
            .into_iter()
            .map(|s| s.id)
            .collect::<Vec<_>>()
    };
    assert_eq!(seen("ann"), ["h1/k"]);
    assert_eq!(seen("bob"), ["h2/k"]);
    assert!(seen("carol").is_empty());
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

fn status_task(id: i64, epic_id: i64, status: &str) -> Task {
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

fn switched_on(epic_id: i64, host: &str) -> HostOrchestration {
    HostOrchestration {
        id: 0,
        epic_id,
        host: host.into(),
        start_rule: START_RULE_MARKED_ONLY.into(),
        max_parallel: 0,
        switched_on_at: String::new(),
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

    let row = check_ensure_orchestrator(&store, 1, "h", 0)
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
        "h1",
        0,
    )
    .unwrap()
    .unwrap();
    let store = Store {
        orchestrations: vec![switched_on(1, "h1"), switched_on(1, "h2")],
        orchestrators: vec![held.clone()],
        ..Store::default()
    };

    let row = check_ensure_orchestrator(&store, 1, "h2", 0).unwrap().unwrap();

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
    let why = covering_orchestration(&store, 2, "h1").unwrap_err();
    assert!(why.contains("epic 9"), "{why}");
    assert!(check_start_limit(&store, &store.tasks[0], "h1").is_err());
}

#[test]
fn a_chain_that_loops_is_refused() {
    let store = Store {
        epics: vec![epic(1, 2, "alice"), epic(2, 1, "alice")],
        ..Store::default()
    };
    let why = covering_orchestration(&store, 1, "h1").unwrap_err();
    assert!(why.contains("deeper than"), "{why}");
}

#[test]
fn switching_on_under_a_broken_chain_is_refused() {
    let store = Store {
        epics: vec![epic(2, 9, "alice"), epic(3, 2, "alice")],
        ..Store::default()
    };
    assert!(check_switch_orchestrator_on(&store, 3, "h1", None, None).is_err());
}

#[test]
fn a_whole_chain_with_no_switch_is_uncovered() {
    let store = Store {
        epics: vec![epic(1, 0, "alice"), epic(2, 1, "alice")],
        ..Store::default()
    };
    assert_eq!(covering_orchestration(&store, 2, "h1"), Ok(None));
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

/// A board orchestrator's own item has no epic to hold, so it reaches the
/// owner of its machine (`core.allium: WaitingItem.is_own_item`).
#[test]
fn a_board_orchestrators_own_item_reaches_its_machines_owner_only() {
    let store = Store {
        hosts: vec![
            Host {
                id: "ann-laptop".into(),
                owner: "ann".into(),
                label: String::new(),
            },
            Host {
                id: "bob-laptop".into(),
                owner: "bob".into(),
                label: String::new(),
            },
        ],
        items: vec![own_item(1, "ann-laptop"), own_item(2, "bob-laptop")],
        ..Store::default()
    };
    let ids = |who: &str| -> Vec<i64> {
        waiting_items_of_held(&store, who).into_iter().map(|i| i.id).collect()
    };
    assert_eq!(ids("ann"), vec![1]);
    assert_eq!(ids("bob"), vec![2]);
    assert!(ids("carol").is_empty());
}

fn board(id: i64, host: &str, name: &str) -> BoardOrchestrator {
    BoardOrchestrator {
        id,
        host: host.into(),
        name: name.into(),
        tmux_window: String::new(),
        started_at: String::new(),
        restarted_once: false,
        session_died: false,
        last_turn_at: String::new(),
        operator_opened: false,
    }
}

fn two_owners() -> Vec<Host> {
    vec![
        Host {
            id: "ann-laptop".into(),
            owner: "ann".into(),
            label: String::new(),
        },
        Host {
            id: "bob-laptop".into(),
            owner: "bob".into(),
            label: String::new(),
        },
    ]
}

/// A board orchestrator and its log reach the owner of its machine only
/// (`core.allium: BoardOrchestrator`, `BoardLogEntry`).
#[test]
fn a_board_orchestrator_and_its_log_reach_its_machines_owner_only() {
    let store = Store {
        hosts: two_owners(),
        boards: vec![board(1, "ann-laptop", "ines"), board(2, "bob-laptop", "omar")],
        board_log: vec![
            board_log_entry("ann-laptop", BOARD_LOG_SESSION, 0, 0, "session started"),
            board_log_entry("bob-laptop", BOARD_LOG_SESSION, 0, 0, "session started"),
        ],
        ..Store::default()
    };
    let names = |who: &str| -> Vec<String> {
        board_orchestrators_of_owned(&store, who)
            .into_iter()
            .map(|b| b.name)
            .collect()
    };
    assert_eq!(names("ann"), vec!["ines".to_string()]);
    assert_eq!(names("bob"), vec!["omar".to_string()]);
    assert!(names("carol").is_empty());
    let hosts = |who: &str| -> Vec<String> {
        board_log_of_owned(&store, who).into_iter().map(|e| e.host).collect()
    };
    assert_eq!(hosts("ann"), vec!["ann-laptop".to_string()]);
    assert!(hosts("carol").is_empty());
}

/// `OrchestratorNamesAreUnique`: a board orchestrator's name is taken for
/// every other agent and orchestrator.
#[test]
fn a_board_orchestrators_name_is_taken() {
    let store = Store {
        boards: vec![board(1, "ann-laptop", "ines")],
        ..Store::default()
    };
    assert!(name_taken(&store, "ines"));
    assert!(!name_taken(&store, "omar"));
}

#[test]
fn a_hosts_second_board_orchestrator_is_not_created() {
    let store = Store {
        boards: vec![board(1, "ann-laptop", "ines")],
        ..Store::default()
    };
    assert_eq!(check_ensure_board_orchestrator(&store, "ann-laptop", 0), Ok(None));
    let new = check_ensure_board_orchestrator(&store, "bob-laptop", 0)
        .unwrap()
        .expect("a row for the new host");
    assert_ne!(new.name, "ines");
    assert!(check_ensure_board_orchestrator(&store, " ", 0).is_err());
}

/// B31's down item is told apart from the machine's other own items by its
/// fixed text and its having no options.
#[test]
fn only_the_down_item_counts_as_the_down_item() {
    let down = WaitingItem {
        about: BOARD_DOWN_ABOUT.into(),
        ..own_item(1, "ann-laptop")
    };
    assert!(is_open_board_down_item(&down, "ann-laptop"));
    assert!(!is_open_board_down_item(&down, "bob-laptop"));
    assert!(!is_open_board_down_item(&own_item(2, "ann-laptop"), "ann-laptop"));
    let resolved = WaitingItem {
        resolved_at: "2026-12-11T00:00:00Z".into(),
        ..down.clone()
    };
    assert!(!is_open_board_down_item(&resolved, "ann-laptop"));
    let with_options = WaitingItem {
        options: Some(Vec::new()),
        ..down
    };
    assert!(!is_open_board_down_item(&with_options, "ann-laptop"));
}
