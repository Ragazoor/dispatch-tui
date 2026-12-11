//! The per-caller views, served from this store's rows. Mirrors the module's
//! `views.rs` (`docs/architecture.md`: "Read enforcement: per-caller views"): the module's own
//! view bodies run here over [`Tables`], so the double and the module cannot
//! disagree about what each caller receives. `tests/memory_caller_conformance.rs` compares
//! the two against a live store.

use dispatch_spacetime_module as module;
use dispatch_spacetime_module::StoreReads;

use super::{MemoryReducerCaller, Tables};

fn keep<T: Clone>(rows: impl Iterator<Item = T>, f: impl Fn(&T) -> bool) -> Vec<T> {
    rows.filter(|r| f(r)).collect()
}

impl StoreReads for Tables {
    fn epic(&self, id: i64) -> Option<module::Epic> {
        self.epics.get(&id).cloned()
    }
    fn task(&self, id: i64) -> Option<module::Task> {
        self.tasks.get(&id).cloned()
    }
    fn package(&self, id: i64) -> Option<module::WorkPackage> {
        self.work_packages.get(&id).cloned()
    }
    fn subscriptions_of(&self, subscriber: &str) -> Vec<module::Subscription> {
        keep(self.subscriptions.values().cloned(), |s| {
            s.subscriber == subscriber
        })
    }
    fn epics_under(&self, parent: i64) -> Vec<module::Epic> {
        keep(self.epics.values().cloned(), |e| e.parent_epic_id == parent)
    }
    fn epics_created_by(&self, who: &str) -> Vec<module::Epic> {
        keep(self.epics.values().cloned(), |e| e.created_by == who)
    }
    fn tasks_in_epic(&self, epic_id: i64) -> Vec<module::Task> {
        keep(self.tasks.values().cloned(), |t| t.epic_id == epic_id)
    }
    fn tasks_owned_by(&self, who: &str) -> Vec<module::Task> {
        keep(self.tasks.values().cloned(), |t| t.owner == who)
    }
    fn tasks_created_by(&self, who: &str) -> Vec<module::Task> {
        keep(self.tasks.values().cloned(), |t| t.created_by == who)
    }
    fn packages_created_by(&self, who: &str) -> Vec<module::WorkPackage> {
        keep(self.work_packages.values().cloned(), |p| {
            p.created_by == who
        })
    }
    fn links_of_package(&self, package_id: i64) -> Vec<module::WorkPackageLink> {
        keep(self.work_package_links.values().cloned(), |l| {
            l.work_package_id == package_id
        })
    }
    fn agents_of(&self, task_id: i64) -> Vec<module::Agent> {
        keep(self.agents.values().cloned(), |a| a.task_id == task_id)
    }
    fn dispatch_requests_of(&self, task_id: i64) -> Vec<module::DispatchRequest> {
        keep(self.dispatch_requests.values().cloned(), |d| {
            d.task_id == task_id
        })
    }
    fn agents_on_host(&self, host: &str) -> Vec<module::Agent> {
        keep(self.agents.values().cloned(), |a| a.host == host)
    }
    fn dispatch_requests_on_host(&self, host: &str) -> Vec<module::DispatchRequest> {
        keep(self.dispatch_requests.values().cloned(), |d| d.host == host)
    }
    fn feed_requests_on_host(&self, host: &str) -> Vec<module::FeedRequest> {
        keep(self.feed_requests.values().cloned(), |f| f.host == host)
    }
    fn session_requests_on_host(&self, host: &str) -> Vec<module::SessionRequest> {
        keep(self.session_requests.values().cloned(), |s| s.host == host)
    }
    fn session_requests_of(&self, task_id: i64) -> Vec<module::SessionRequest> {
        keep(self.session_requests.values().cloned(), |s| {
            s.task_id == task_id
        })
    }
    fn orchestration_of(&self, epic_id: i64, host: &str) -> Option<module::HostOrchestration> {
        self.epic_orchestrations
            .values()
            .find(|o| o.epic_id == epic_id && o.host == host)
            .cloned()
    }
    fn orchestrations_of_epic(&self, epic_id: i64) -> Vec<module::HostOrchestration> {
        keep(self.epic_orchestrations.values().cloned(), |o| {
            o.epic_id == epic_id
        })
    }
    fn ready_mark_of(&self, task_id: i64) -> Option<module::ReadyMark> {
        self.ready_marks.get(&task_id).cloned()
    }
    fn changes_of_task(&self, task_id: i64) -> Vec<module::TaskChange> {
        keep(self.task_changes.values().cloned(), |c| {
            c.task_id == task_id
        })
    }
    fn orchestrator(&self, id: i64) -> Option<module::Orchestrator> {
        self.orchestrators.get(&id).cloned()
    }
    fn orchestrator_named(&self, name: &str) -> Option<module::Orchestrator> {
        self.orchestrators
            .values()
            .find(|o| o.name == name)
            .cloned()
    }
    fn orchestrators_of_epic(&self, epic_id: i64) -> Vec<module::Orchestrator> {
        keep(self.orchestrators.values().cloned(), |o| {
            o.epic_id == epic_id
        })
    }
    fn agent_named(&self, name: &str) -> bool {
        self.agents.values().any(|a| a.name == name)
    }
    fn log_of_epic(&self, epic_id: i64) -> Vec<module::OrchestratorLogEntry> {
        keep(self.orchestrator_log.values().cloned(), |e| {
            e.epic_id == epic_id
        })
    }
    fn board_orchestrator_of(&self, host: &str) -> Option<module::BoardOrchestrator> {
        self.board_orchestrators
            .values()
            .find(|b| b.host == host)
            .cloned()
    }
    fn board_orchestrator_named(&self, name: &str) -> Option<module::BoardOrchestrator> {
        self.board_orchestrators
            .values()
            .find(|b| b.name == name)
            .cloned()
    }
    fn board_log_of(&self, host: &str) -> Vec<module::BoardLogEntry> {
        keep(self.board_log.values().cloned(), |e| e.host == host)
    }
    fn note(&self, id: i64) -> Option<module::EpicNote> {
        self.epic_notes.get(&id).cloned()
    }
    fn notes_of_epic(&self, epic_id: i64) -> Vec<module::EpicNote> {
        keep(self.epic_notes.values().cloned(), |n| n.epic_id == epic_id)
    }
    fn waiting_item(&self, id: i64) -> Option<module::WaitingItem> {
        self.waiting_items.get(&id).cloned()
    }
    fn items_of_epic(&self, epic_id: i64) -> Vec<module::WaitingItem> {
        keep(self.waiting_items.values().cloned(), |i| {
            i.epic_id == epic_id
        })
    }
    fn items_of_task(&self, task_id: i64) -> Vec<module::WaitingItem> {
        keep(self.waiting_items.values().cloned(), |i| {
            i.task_id == task_id
        })
    }
    fn bookmarks_of(&self, subscriber: &str) -> Vec<module::Bookmark> {
        keep(self.bookmarks.values().cloned(), |b| {
            b.subscriber == subscriber
        })
    }
    fn unseen_of(&self, subscriber: &str) -> Vec<module::UnseenTask> {
        keep(self.unseen_tasks.values().cloned(), |u| {
            u.subscriber == subscriber
        })
    }
    fn subagents_of(&self, task_id: i64) -> Vec<module::TaskSubagent> {
        keep(self.task_subagents.iter().cloned(), |s| {
            s.task_id == task_id
        })
    }
    /// `task_watchers` is dead upstream and this store keeps no rows for it.
    fn watchers_of(&self, _task_id: i64) -> Vec<module::TaskWatcher> {
        Vec::new()
    }
    fn retrievals_of(&self, task_id: i64) -> Vec<module::LearningRetrieval> {
        keep(self.learning_retrievals.values().cloned(), |l| {
            l.task_id == task_id
        })
    }
    fn verdicts_of(&self, task_id: i64) -> Vec<module::LearningVerdict> {
        keep(self.learning_verdicts.values().cloned(), |l| {
            l.task_id == task_id
        })
    }
    fn poll_owners_of(&self, scope_id: i64) -> Vec<module::PollOwner> {
        keep(self.poll_owners.values().cloned(), |p| {
            p.scope_id == scope_id
        })
    }
    fn all_learnings(&self) -> Vec<module::Learning> {
        self.learnings.values().cloned().collect()
    }
    fn hosts_owned_by(&self, owner: &str) -> Vec<module::Host> {
        keep(self.hosts.values().cloned(), |h| h.owner == owner)
    }
    fn settings_of(&self, host: &str) -> Vec<module::Setting> {
        keep(self.settings.values().cloned(), |s| s.host == host)
    }
    fn usage_events_recorded_by(&self, who: &str) -> Vec<module::UsageEvent> {
        keep(self.usage_events.values().cloned(), |e| {
            e.recorded_by == who
        })
    }
    fn archived_task(&self, id: i64) -> Option<module::ArchivedTask> {
        self.archived_tasks.get(&id).cloned()
    }
    fn all_archived_tasks(&self) -> Vec<module::ArchivedTask> {
        self.archived_tasks.values().cloned().collect()
    }
}

impl MemoryReducerCaller {
    /// The row keys the named view would hold for this store's sender, sorted,
    /// for the conformance suite to compare with the live view
    /// (`SELECT * FROM <view>`). A row's key is its id, or its derived id for a
    /// table keyed by a string. `None` for a name that is not a view.
    pub fn view_keys(&self, view: &str) -> Option<Vec<String>> {
        let who = self.sender.as_str();
        let t = &*self.lock();
        let ids = |v: Vec<i64>| v.into_iter().map(|i| i.to_string()).collect::<Vec<_>>();
        let mut keys = match view {
            "own_epics" => ids(module::own_epics_of(t, who).iter().map(|e| e.id).collect()),
            "own_tasks" => ids(module::own_tasks_of(t, who).iter().map(|e| e.id).collect()),
            "own_packages" => ids(module::own_packages_of(t, who)
                .iter()
                .map(|e| e.id)
                .collect()),
            "covered_epics" => ids(module::covered_epics_of(t, who)
                .iter()
                .map(|e| e.id)
                .collect()),
            "covered_tasks" => ids(module::covered_tasks_of(t, who)
                .iter()
                .map(|e| e.id)
                .collect()),
            "visible_agents" => ids(module::agents_of_held(t, who)
                .iter()
                .map(|e| e.id)
                .collect()),
            "visible_dispatch_requests" => ids(module::dispatch_requests_of_held(t, who)
                .iter()
                .map(|e| e.id)
                .collect()),
            "visible_session_requests" => ids(module::session_requests_of_held(t, who)
                .iter()
                .map(|e| e.id)
                .collect()),
            "own_unseen_tasks" => module::own_unseen_of(t, who)
                .into_iter()
                .map(|u| u.id)
                .collect(),
            "visible_host_orchestrations" => ids(module::orchestrations_of_held(t, who)
                .iter()
                .map(|o| o.id)
                .collect()),
            "visible_ready_marks" => ids(module::ready_marks_of_held(t, who)
                .iter()
                .map(|m| m.task_id)
                .collect()),
            "visible_orchestrators" => ids(module::orchestrators_of_held(t, who)
                .iter()
                .map(|o| o.id)
                .collect()),
            "visible_orchestrator_log" => ids(module::orchestrator_log_of_held(t, who)
                .iter()
                .map(|e| e.id)
                .collect()),
            "visible_board_orchestrators" => ids(module::board_orchestrators_of_owned(t, who)
                .iter()
                .map(|b| b.id)
                .collect()),
            "visible_board_log" => ids(module::board_log_of_owned(t, who)
                .iter()
                .map(|e| e.id)
                .collect()),
            "visible_task_changes" => ids(module::task_changes_of_held(t, who)
                .iter()
                .map(|c| c.id)
                .collect()),
            "visible_epic_notes" => ids(module::epic_notes_of_held(t, who)
                .iter()
                .map(|n| n.id)
                .collect()),
            "visible_waiting_items" => ids(module::waiting_items_of_held(t, who)
                .iter()
                .map(|i| i.id)
                .collect()),
            "own_bookmarks" => module::own_bookmarks_of(t, who)
                .into_iter()
                .map(|b| b.id)
                .collect(),
            "visible_task_subagents" => module::subagents_of_held(t, who)
                .into_iter()
                .map(|s| format!("{}/{}/{}", s.task_id, s.agent_id, s.session_id))
                .collect(),
            "visible_task_watchers" => ids(module::watchers_of_held(t, who)
                .iter()
                .map(|e| e.id)
                .collect()),
            "visible_learning_retrievals" => ids(module::retrievals_of_held(t, who)
                .iter()
                .map(|e| e.id)
                .collect()),
            "visible_learning_verdicts" => ids(module::verdicts_of_held(t, who)
                .iter()
                .map(|e| e.id)
                .collect()),
            "visible_poll_owners" => ids(module::poll_owners_visible_to(t, who)
                .iter()
                .map(|e| e.id)
                .collect()),
            "visible_work_package_links" => module::links_visible_to(t, who)
                .into_iter()
                .map(|l| l.id)
                .collect(),
            "visible_learnings" => ids(module::learnings_visible_to(t)
                .iter()
                .map(|e| e.id)
                .collect()),
            "own_subscriptions" => module::own_subscriptions_of(t, who)
                .into_iter()
                .map(|s| s.id)
                .collect(),
            "own_settings" => module::settings_visible_to(t, who)
                .into_iter()
                .map(|s| s.id)
                .collect(),
            _ => return None,
        };
        keys.sort();
        Some(keys)
    }
}
