//! What the board shows of the board orchestrator's machine: its inbox and
//! the status bar segment's counts (`board-orchestrator.allium`).

use chrono::{DateTime, Utc};

use super::{
    needs_session, orchestrator_state, subtree_tasks, Epic, EpicId, OrchestrationBoard, Task,
    TaskStatus, WaitingItem,
};

/// `board-orchestrator.allium: config.board_max_orchestrators`.
pub const BOARD_MAX_ORCHESTRATORS: usize = 4;

/// `board-orchestrator.allium: config.board_triage_wait`.
pub const BOARD_TRIAGE_WAIT: std::time::Duration = std::time::Duration::from_secs(10 * 60);

/// `board-orchestrator.allium: waits_on_operator(host)`: the open,
/// unanswered items of `host` that are its own or have notified.
pub fn waits_on_operator<'a>(items: &'a [WaitingItem], host: &str) -> Vec<&'a WaitingItem> {
    items
        .iter()
        .filter(|i| i.host == host && i.waits_for_operator())
        .filter(|i| i.is_own_item() || i.notified_at.is_some())
        .collect()
}

/// The state of `host`'s switch of `epic`: its orchestrator's
/// `orchestrator_state`, or `None` before it has a row there.
fn switch_state(
    board: &OrchestrationBoard,
    epic: EpicId,
    subtree: &[&Task],
    host: &str,
    hidden_here: bool,
) -> Option<&'static str> {
    board
        .orchestrator_on(epic, host)
        .map(|o| orchestrator_state(o, subtree, &board.open_items, hidden_here))
}

/// `board-orchestrator.allium: slots_taken(host)`: `host`'s switches whose
/// orchestrator is live or wanted; a switch with no orchestrator row yet
/// counts while its epic needs a session there and is not hidden there.
pub fn slots_taken(
    board: &OrchestrationBoard,
    epics: &[Epic],
    tasks: &[Task],
    host: &str,
    hidden_here: &dyn Fn(EpicId) -> bool,
) -> usize {
    board
        .orchestrations
        .iter()
        .filter(|s| s.host == host)
        .filter(|s| {
            let subtree = subtree_tasks(s.epic_id, epics, tasks);
            let hidden = hidden_here(s.epic_id);
            match switch_state(board, s.epic_id, &subtree, host, hidden) {
                Some(state) => matches!(state, "working" | "idle" | "down"),
                None => {
                    let open_work = subtree.iter().any(|t| t.status != TaskStatus::Done);
                    !hidden && needs_session(open_work, &board.open_items, s.epic_id, host)
                }
            }
        })
        .count()
}

/// `board-orchestrator.allium: down_here(host)`: `host`'s orchestrators
/// whose state is down.
pub fn down_here(
    board: &OrchestrationBoard,
    epics: &[Epic],
    tasks: &[Task],
    host: &str,
    hidden_here: &dyn Fn(EpicId) -> bool,
) -> usize {
    board
        .orchestrators
        .iter()
        .filter(|o| o.host == host)
        .filter(|o| {
            let subtree = subtree_tasks(o.epic_id, epics, tasks);
            orchestrator_state(o, &subtree, &board.open_items, hidden_here(o.epic_id)) == "down"
        })
        .count()
}

/// One part of the inbox: the own items (`epic` is `None`) or one epic's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InboxGroup<'a> {
    pub epic: Option<EpicId>,
    pub items: Vec<&'a WaitingItem>,
}

/// `board-layout.allium`, "Inbox": `host`'s open items, the own items
/// first, then one group per epic ordered by its oldest item; inside each,
/// the items that wait for the operator first, then the answered ones, each
/// by when it was raised, then by id.
pub fn inbox_groups<'a>(items: &'a [WaitingItem], host: &str) -> Vec<InboxGroup<'a>> {
    let mut groups: Vec<InboxGroup<'a>> = Vec::new();
    for item in items.iter().filter(|i| i.host == host && i.is_open()) {
        match groups.iter_mut().find(|g| g.epic == item.epic_id) {
            Some(group) => group.items.push(item),
            None => groups.push(InboxGroup {
                epic: item.epic_id,
                items: vec![item],
            }),
        }
    }
    let oldest = |g: &InboxGroup<'_>| -> (DateTime<Utc>, i64) {
        g.items
            .iter()
            .map(|i| (i.raised_at, i.id))
            .min()
            .unwrap_or((DateTime::<Utc>::MIN_UTC, 0))
    };
    groups.sort_by_cached_key(|g| (g.epic.is_some(), oldest(g)));
    for group in &mut groups {
        group
            .items
            .sort_by_key(|i| (!i.waits_for_operator(), i.raised_at, i.id));
    }
    groups
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{
        EpicBuilder, EpicOrchestration, ItemAnswer, Orchestrator, StartRule, TaskBuilder,
    };
    use chrono::TimeZone;

    const HERE: &str = "here";

    fn at(minute: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 11, 10, minute, 0).unwrap()
    }

    fn item(id: i64, epic: Option<i64>, minute: u32) -> WaitingItem {
        WaitingItem {
            id,
            epic_id: epic.map(EpicId),
            host: HERE.into(),
            task_id: None,
            about: format!("question {id}"),
            tried: String::new(),
            options: vec![],
            recommendation: "go".into(),
            raised_at: at(minute),
            answer: None,
            notified_at: Some(at(minute)),
            resolved_at: None,
        }
    }

    fn answered(mut i: WaitingItem) -> WaitingItem {
        i.answer = Some(ItemAnswer {
            at: at(59),
            option: None,
            text: Some("yes".into()),
            by: crate::models::AnsweredBy::Operator,
            rule: None,
        });
        i
    }

    fn ids(groups: &[InboxGroup<'_>]) -> Vec<(Option<i64>, Vec<i64>)> {
        groups
            .iter()
            .map(|g| (g.epic.map(|e| e.0), g.items.iter().map(|i| i.id).collect()))
            .collect()
    }

    /// "Inbox": own items first, epics by their oldest item, waiting items
    /// before answered ones; another machine's and resolved items are left
    /// out.
    #[test]
    fn the_inbox_puts_own_items_first_then_epics_by_their_oldest_item() {
        let mut elsewhere = item(9, Some(1), 0);
        elsewhere.host = "there".into();
        let mut resolved = item(8, Some(1), 0);
        resolved.resolved_at = Some(at(1));
        let items = vec![
            item(1, Some(20), 5),
            answered(item(2, Some(10), 1)),
            item(3, Some(10), 7),
            item(4, None, 30),
            item(5, Some(20), 2),
            elsewhere,
            resolved,
        ];
        assert_eq!(
            ids(&inbox_groups(&items, HERE)),
            vec![
                (None, vec![4]),
                (Some(10), vec![3, 2]),
                (Some(20), vec![5, 1]),
            ]
        );
    }

    /// B23: an unanswered item counts once it notified or when it is the
    /// board orchestrator's own; an answered one never does.
    #[test]
    fn waiting_counts_notified_and_own_items_left_unanswered() {
        let mut silent = item(1, Some(1), 0);
        silent.notified_at = None;
        let mut own_silent = item(2, None, 0);
        own_silent.notified_at = None;
        let items = vec![
            silent,
            own_silent,
            item(3, Some(1), 0),
            answered(item(4, Some(1), 0)),
        ];
        let ids: Vec<i64> = waits_on_operator(&items, HERE)
            .iter()
            .map(|i| i.id)
            .collect();
        assert_eq!(ids, vec![2, 3]);
    }

    fn switch(epic: i64, host: &str) -> EpicOrchestration {
        EpicOrchestration {
            epic_id: EpicId(epic),
            host: host.into(),
            start_rule: StartRule::MarkedOnly,
            max_parallel: None,
            switched_on_at: at(0),
        }
    }

    fn orchestrator(epic: i64, live: bool) -> Orchestrator {
        Orchestrator {
            id: epic,
            epic_id: EpicId(epic),
            host: HERE.into(),
            name: format!("o{epic}"),
            tmux_window: live.then(|| crate::models::test_tmux_window("dispatch:o")),
            started_at: None,
            restarted_once: false,
            session_died: false,
            last_turn_at: None,
        }
    }

    /// B18: live and wanted orchestrators take a slot, a switch with no row
    /// takes one while its epic has work, a resting or hidden one does not,
    /// and another machine's switch is not counted; down counts the wanted
    /// orchestrators that are not live.
    #[test]
    fn slots_count_live_and_wanted_switches_and_down_counts_the_dead() {
        let epics: Vec<Epic> = (1..=6).map(|e| EpicBuilder::new(e).build()).collect();
        let open = |id: i64, epic: i64| {
            TaskBuilder::new(id)
                .epic(Some(epic))
                .status(TaskStatus::Backlog)
                .build()
        };
        let tasks = vec![open(1, 1), open(2, 2), open(3, 3), open(5, 5), open(6, 6)];
        let board = OrchestrationBoard {
            orchestrations: vec![
                switch(1, HERE), // live
                switch(2, HERE), // down: work, no window
                switch(3, HERE), // no row yet, has work
                switch(4, HERE), // resting: no work
                switch(5, HERE), // hidden here
                switch(6, "there"),
            ],
            orchestrators: vec![
                orchestrator(1, true),
                orchestrator(2, false),
                orchestrator(4, false),
                orchestrator(5, false),
            ],
            ..OrchestrationBoard::default()
        };
        let hidden = |e: EpicId| e == EpicId(5);
        assert_eq!(slots_taken(&board, &epics, &tasks, HERE, &hidden), 3);
        assert_eq!(down_here(&board, &epics, &tasks, HERE, &hidden), 1);
    }
}
