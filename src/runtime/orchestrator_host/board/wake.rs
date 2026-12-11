//! What wakes the board orchestrator (`agent-health.allium:
//! BoardOrchestratorWakes`). Pure: the tick reads, this decides.

use std::collections::{BTreeSet, HashSet};

use crate::models::{EpicId, LogEntryKind, TaskId};
use crate::store::OrchestratorTickInputs;

/// What one tick saw of this machine, for the board orchestrator.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(in crate::runtime::orchestrator_host) struct BoardSeen {
    open_items: BTreeSet<i64>,
    answered_own: BTreeSet<i64>,
    down: BTreeSet<EpicId>,
    summaries: BTreeSet<(EpicId, i64)>,
    ready_uncovered: BTreeSet<(EpicId, TaskId)>,
}

pub(in crate::runtime::orchestrator_host) fn board_seen(
    host: &str,
    s: &OrchestratorTickInputs,
    hidden: &HashSet<EpicId>,
) -> BoardSeen {
    let open_items = s
        .items
        .iter()
        .filter(|i| i.host == host && i.is_open())
        .map(|i| i.id)
        .collect();
    let answered_own = s
        .items
        .iter()
        .filter(|i| i.host == host && i.epic_id.is_none() && i.answer.is_some())
        .map(|i| i.id)
        .collect();
    let down = s
        .orchestrators
        .iter()
        .filter(|o| o.host == host)
        .filter(|o| {
            let subtree = crate::models::epics::subtree_tasks(o.epic_id, &s.epics, &s.tasks);
            crate::models::orchestrator_state(o, &subtree, &s.items, hidden.contains(&o.epic_id))
                == "down"
        })
        .map(|o| o.epic_id)
        .collect();
    let summaries = s
        .log
        .iter()
        .flat_map(|(epic, entries)| {
            entries
                .iter()
                .filter(|e| e.host == host && e.kind == LogEntryKind::Summary)
                .map(|e| (*epic, e.id))
        })
        .collect();
    let switched: HashSet<EpicId> = s.orchestrations.iter().map(|o| o.epic_id).collect();
    let covered = |epic: EpicId| {
        crate::models::epic_path(epic, &s.epics)
            .iter()
            .any(|id| switched.contains(id))
    };
    let ready_uncovered = s
        .tasks
        .iter()
        .filter(|t| s.ready.contains(&t.id))
        .filter_map(|t| t.epic_id.map(|e| (e, t.id)))
        .filter(|(e, _)| !covered(*e) && !hidden.contains(e))
        .collect();
    BoardSeen {
        open_items,
        answered_own,
        down,
        summaries,
        ready_uncovered,
    }
}

/// The events between two ticks, each naming ids only.
pub(in crate::runtime::orchestrator_host) fn board_events(
    prev: &BoardSeen,
    now: &BoardSeen,
) -> Vec<String> {
    let mut events = Vec::new();
    for item in now.open_items.difference(&prev.open_items) {
        events.push(format!(
            "item #{item} was raised on this machine (board-orchestrator_read)"
        ));
    }
    for item in now.answered_own.difference(&prev.answered_own) {
        events.push(format!(
            "the operator answered your item #{item} (board-orchestrator_read)"
        ));
    }
    for epic in now.down.difference(&prev.down) {
        events.push(format!(
            "the orchestrator of epic #{} is down (board-orchestrator_read)",
            epic.0
        ));
    }
    for (epic, _) in now.summaries.difference(&prev.summaries) {
        events.push(format!(
            "epic #{} recorded its closing summary (epic_search)",
            epic.0
        ));
    }
    for (epic, task) in now.ready_uncovered.difference(&prev.ready_uncovered) {
        events.push(format!(
            "task #{} was marked ready in epic #{}, which no orchestrator of this machine covers (task_search)",
            task.0, epic.0
        ));
    }
    events
}

/// The one line a tick sends.
pub(in crate::runtime::orchestrator_host) fn board_wake_line(events: &[String]) -> String {
    format!("[dispatch] Board: {}.", events.join("; "))
}

/// The line to a session this board did not start.
pub(in crate::runtime::orchestrator_host) const BOARD_RESTARTED: &str =
    "[dispatch] Board: the board restarted, so it does not know what changed while it was down; read board-orchestrator_read.";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_changed_is_no_event() {
        let seen = BoardSeen {
            open_items: [1].into(),
            ..BoardSeen::default()
        };
        assert!(board_events(&seen, &seen).is_empty());
    }

    #[test]
    fn each_new_thing_is_one_event_naming_ids_only() {
        let now = BoardSeen {
            open_items: [5].into(),
            answered_own: [6].into(),
            down: [EpicId(7)].into(),
            summaries: [(EpicId(8), 30)].into(),
            ready_uncovered: [(EpicId(9), TaskId(40))].into(),
        };

        let line = board_wake_line(&board_events(&BoardSeen::default(), &now));

        assert_eq!(
            line,
            "[dispatch] Board: item #5 was raised on this machine (board-orchestrator_read); \
             the operator answered your item #6 (board-orchestrator_read); \
             the orchestrator of epic #7 is down (board-orchestrator_read); \
             epic #8 recorded its closing summary (epic_search); \
             task #40 was marked ready in epic #9, which no orchestrator of this machine covers (task_search)."
        );
    }
}
