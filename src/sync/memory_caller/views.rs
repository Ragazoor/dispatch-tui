//! The views, served from this store's rows. Mirrors the module's
//! `views.rs` (`docs/architecture.md`: "Read enforcement: views"): the module's own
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
    fn epic(&self, id: u128) -> Option<module::Epic> {
        self.epics.get(&id).cloned()
    }
    fn task(&self, id: u128) -> Option<module::Task> {
        self.tasks.get(&id).cloned()
    }
    fn package(&self, id: i64) -> Option<module::WorkPackage> {
        self.work_packages.get(&id).cloned()
    }
    fn epics_under(&self, parent: u128) -> Vec<module::Epic> {
        keep(self.epics.values().cloned(), |e| e.parent_epic_id == parent)
    }
    fn all_epics(&self) -> Vec<module::Epic> {
        self.epics.values().cloned().collect()
    }
    fn tasks_in_epic(&self, epic_id: u128) -> Vec<module::Task> {
        keep(self.tasks.values().cloned(), |t| t.epic_id == epic_id)
    }
    fn all_tasks(&self) -> Vec<module::Task> {
        self.tasks.values().cloned().collect()
    }
    fn all_packages(&self) -> Vec<module::WorkPackage> {
        self.work_packages.values().cloned().collect()
    }
    fn links_of_package(&self, package_id: i64) -> Vec<module::WorkPackageLink> {
        keep(self.work_package_links.values().cloned(), |l| {
            l.work_package_id == package_id
        })
    }
    fn agents_of(&self, task_id: u128) -> Vec<module::Agent> {
        keep(self.agents.values().cloned(), |a| a.task_id == task_id)
    }
    fn dispatch_requests_of(&self, task_id: u128) -> Vec<module::DispatchRequest> {
        keep(self.dispatch_requests.values().cloned(), |d| {
            d.task_id == task_id
        })
    }
    fn all_agents(&self) -> Vec<module::Agent> {
        self.agents.values().cloned().collect()
    }
    fn all_dispatch_requests(&self) -> Vec<module::DispatchRequest> {
        self.dispatch_requests.values().cloned().collect()
    }
    fn all_feed_requests(&self) -> Vec<module::FeedRequest> {
        self.feed_requests.values().cloned().collect()
    }
    fn all_session_requests(&self) -> Vec<module::SessionRequest> {
        self.session_requests.values().cloned().collect()
    }
    fn orchestrations_of_epic(&self, epic_id: u128) -> Vec<module::HostOrchestration> {
        keep(self.epic_orchestrations.values().cloned(), |o| {
            o.epic_id == epic_id
        })
    }
    fn ready_mark_of(&self, task_id: u128) -> Option<module::ReadyMark> {
        self.ready_marks.get(&task_id).cloned()
    }
    fn changes_of_task(&self, task_id: u128) -> Vec<module::TaskChange> {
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
    fn orchestrators_of_epic(&self, epic_id: u128) -> Vec<module::Orchestrator> {
        keep(self.orchestrators.values().cloned(), |o| {
            o.epic_id == epic_id
        })
    }
    fn agent_named(&self, name: &str) -> bool {
        self.agents.values().any(|a| a.name == name)
    }
    fn log_of_epic(&self, epic_id: u128) -> Vec<module::OrchestratorLogEntry> {
        keep(self.orchestrator_log.values().cloned(), |e| {
            e.epic_id == epic_id
        })
    }
    fn board_orchestrator(&self) -> Option<module::BoardOrchestrator> {
        self.board_orchestrators
            .values()
            .min_by_key(|b| b.id)
            .cloned()
    }
    fn board_orchestrator_named(&self, name: &str) -> Option<module::BoardOrchestrator> {
        self.board_orchestrators
            .values()
            .find(|b| b.name == name)
            .cloned()
    }
    fn board_log_entries(&self) -> Vec<module::BoardLogEntry> {
        self.board_log.values().cloned().collect()
    }
    fn note(&self, id: i64) -> Option<module::EpicNote> {
        self.epic_notes.get(&id).cloned()
    }
    fn notes_of_epic(&self, epic_id: u128) -> Vec<module::EpicNote> {
        keep(self.epic_notes.values().cloned(), |n| n.epic_id == epic_id)
    }
    fn waiting_item(&self, id: i64) -> Option<module::WaitingItem> {
        self.waiting_items.get(&id).cloned()
    }
    fn items_of_epic(&self, epic_id: u128) -> Vec<module::WaitingItem> {
        keep(self.waiting_items.values().cloned(), |i| {
            i.epic_id == epic_id
        })
    }
    fn items_of_task(&self, task_id: u128) -> Vec<module::WaitingItem> {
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
    fn subagents_of(&self, task_id: u128) -> Vec<module::TaskSubagent> {
        keep(self.task_subagents.iter().cloned(), |s| {
            s.task_id == task_id
        })
    }
    /// `task_watchers` is dead upstream and this store keeps no rows for it.
    fn watchers_of(&self, _task_id: u128) -> Vec<module::TaskWatcher> {
        Vec::new()
    }
    fn retrievals_of(&self, task_id: u128) -> Vec<module::LearningRetrieval> {
        keep(self.learning_retrievals.values().cloned(), |l| {
            l.task_id == task_id
        })
    }
    fn verdicts_of(&self, task_id: u128) -> Vec<module::LearningVerdict> {
        keep(self.learning_verdicts.values().cloned(), |l| {
            l.task_id == task_id
        })
    }
    fn poll_owners_of(&self, scope_id: u128) -> Vec<module::PollOwner> {
        keep(self.poll_owners.values().cloned(), |p| {
            p.scope_id == scope_id
        })
    }
    fn all_learnings(&self) -> Vec<module::Learning> {
        self.learnings.values().cloned().collect()
    }
    fn all_settings(&self) -> Vec<module::Setting> {
        self.settings.values().cloned().collect()
    }
    fn usage_events_recorded_by(&self, who: &str) -> Vec<module::UsageEvent> {
        keep(self.usage_events.values().cloned(), |e| {
            e.recorded_by == who
        })
    }
    fn archived_task(&self, id: u128) -> Option<module::ArchivedTask> {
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
        fn keys<T, K: ToString>(rows: Vec<T>, key: impl Fn(&T) -> K) -> Vec<String> {
            rows.iter().map(|r| key(r).to_string()).collect()
        }
        let mut keys = match view {
            "own_epics" => keys(module::epics_served(t), |e| e.id),
            "own_tasks" => keys(module::tasks_served(t), |e| e.id),
            "own_packages" => keys(module::packages_served(t), |e| e.id),
            "visible_agents" => keys(module::agents_served(t), |e| e.id),
            "visible_dispatch_requests" => keys(module::dispatch_requests_served(t), |e| e.id),
            "visible_session_requests" => keys(module::session_requests_served(t), |e| e.id),
            "own_unseen_tasks" => keys(module::own_unseen_of(t, who), |u| u.id.clone()),
            "visible_host_orchestrations" => keys(module::orchestrations_served(t), |o| o.id),
            "visible_ready_marks" => keys(module::ready_marks_served(t), |m| m.task_id),
            "visible_orchestrators" => keys(module::orchestrators_served(t), |o| o.id),
            "visible_orchestrator_log" => keys(module::orchestrator_log_served(t), |e| e.id),
            "visible_board_orchestrators" => {
                keys(module::visible_board_orchestrators_of(t), |b| b.id)
            }
            "visible_board_log" => keys(t.board_log_entries(), |e| e.id),
            "visible_task_changes" => keys(module::task_changes_served(t), |c| c.id),
            "visible_epic_notes" => keys(module::epic_notes_served(t), |n| n.id),
            "visible_waiting_items" => keys(module::waiting_items_served(t), |i| i.id),
            "own_bookmarks" => keys(module::own_bookmarks_of(t, who), |b| b.id.clone()),
            "visible_task_subagents" => keys(module::subagents_served(t), |s| {
                format!("{}/{}/{}", s.task_id, s.agent_id, s.session_id)
            }),
            "visible_task_watchers" => keys(module::watchers_served(t), |e| e.id),
            "visible_learning_retrievals" => keys(module::retrievals_served(t), |e| e.id),
            "visible_learning_verdicts" => keys(module::verdicts_served(t), |e| e.id),
            "visible_poll_owners" => keys(module::poll_owners_served(t), |e| e.id),
            "visible_work_package_links" => keys(module::links_served(t), |l| l.id.clone()),
            "visible_learnings" => keys(module::learnings_served(t), |e| e.id),
            "own_settings" => keys(module::settings_served(t), |s| s.id.clone()),
            _ => return None,
        };
        keys.sort();
        Some(keys)
    }
}
