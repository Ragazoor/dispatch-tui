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
    /// `slots_taken` is at the limit or above.
    full: bool,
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
        .filter(|o| o.host == host && o.is_down())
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
    let switched: HashSet<EpicId> = s
        .orchestrations
        .iter()
        .filter(|o| o.host == host)
        .map(|o| o.epic_id)
        .collect();
    let ready_uncovered = s
        .tasks
        .iter()
        .filter(|t| s.ready.contains(&t.id))
        .filter_map(|t| t.epic_id.map(|e| (e, t.id)))
        .filter(|(e, _)| crate::models::is_candidate(*e, &switched, hidden, &s.epics))
        .collect();
    let board = crate::models::OrchestrationBoard {
        orchestrations: s
            .orchestrations
            .iter()
            .filter(|o| o.host == host)
            .cloned()
            .collect(),
        orchestrators: s.orchestrators.clone(),
        open_items: s
            .items
            .iter()
            .filter(|i| i.host == host && i.is_open())
            .cloned()
            .collect(),
        ..Default::default()
    };
    let slots =
        crate::models::slots_taken(&board, &s.epics, &s.tasks, host, &|e| hidden.contains(&e));
    BoardSeen {
        open_items,
        answered_own,
        down,
        summaries,
        ready_uncovered,
        full: slots >= crate::models::BOARD_MAX_ORCHESTRATORS,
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
    if prev.full && !now.full && !now.ready_uncovered.is_empty() {
        events.push(
            "a slot freed under the limit and a candidate waits (board-orchestrator_read)"
                .to_string(),
        );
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
    use crate::models::Orchestrator;

    fn orchestrator(epic: i64, restarted_once: bool, session_died: bool) -> Orchestrator {
        Orchestrator {
            id: epic,
            epic_id: EpicId(epic),
            host: "laptop".into(),
            name: format!("o{epic}"),
            tmux_window: None,
            started_at: None,
            restarted_once,
            session_died,
            last_turn_at: None,
        }
    }

    /// An epic orchestrator waiting for its first start, or for its one
    /// restart, is not down; only one whose restart is spent is.
    #[test]
    fn only_a_spent_restart_reads_as_down() {
        let s = OrchestratorTickInputs {
            orchestrations: Vec::new(),
            orchestrators: vec![
                orchestrator(1, false, false),
                orchestrator(2, false, true),
                orchestrator(3, true, true),
            ],
            epics: Vec::new(),
            tasks: Vec::new(),
            hidden_epics: None,
            items: Vec::new(),
            ready: HashSet::new(),
            changes: Vec::new(),
            log: Default::default(),
            requests: Vec::new(),
            board_orchestrator: None,
        };
        assert_eq!(
            board_seen("laptop", &s, &HashSet::new()).down,
            [EpicId(3)].into()
        );
    }

    /// Another machine's switch covers nothing here.
    #[test]
    fn a_switch_of_another_machine_leaves_the_epic_a_candidate() {
        let mut task = crate::models::TaskBuilder::new(9).build();
        task.epic_id = Some(EpicId(4));
        let s = OrchestratorTickInputs {
            orchestrations: vec![crate::models::EpicOrchestration {
                epic_id: EpicId(4),
                host: "desktop".into(),
                start_rule: crate::models::StartRule::MarkedOnly,
                max_parallel: None,
                switched_on_at: chrono::Utc::now(),
            }],
            orchestrators: Vec::new(),
            epics: vec![crate::models::EpicBuilder::new(4).build()],
            tasks: vec![task],
            hidden_epics: None,
            items: Vec::new(),
            ready: [crate::models::TaskId(9)].into(),
            changes: Vec::new(),
            log: Default::default(),
            requests: Vec::new(),
            board_orchestrator: None,
        };
        assert_eq!(
            board_seen("laptop", &s, &HashSet::new()).ready_uncovered,
            [(EpicId(4), crate::models::TaskId(9))].into()
        );
    }

    /// agent-health.allium: BoardOrchestratorWakes, a slot freeing.
    #[test]
    fn a_slot_freeing_wakes_only_while_a_candidate_waits() {
        let full = BoardSeen {
            full: true,
            ready_uncovered: [(EpicId(9), TaskId(40))].into(),
            ..BoardSeen::default()
        };
        let freed = BoardSeen {
            full: false,
            ..full.clone()
        };
        let freed_without_candidate = BoardSeen {
            full: false,
            ..BoardSeen::default()
        };

        assert_eq!(
            board_events(&full, &freed),
            ["a slot freed under the limit and a candidate waits (board-orchestrator_read)"]
        );
        assert!(board_events(&full, &freed_without_candidate).is_empty());
        assert!(board_events(&freed, &freed).is_empty());
    }

    /// The limit counts the switches here that need a session.
    #[test]
    fn four_switches_with_open_work_fill_the_limit() {
        let mut s = OrchestratorTickInputs {
            orchestrations: Vec::new(),
            orchestrators: Vec::new(),
            epics: Vec::new(),
            tasks: Vec::new(),
            hidden_epics: None,
            items: Vec::new(),
            ready: HashSet::new(),
            changes: Vec::new(),
            log: Default::default(),
            requests: Vec::new(),
            board_orchestrator: None,
        };
        for e in 1..=crate::models::BOARD_MAX_ORCHESTRATORS as i64 {
            s.epics.push(crate::models::EpicBuilder::new(e).build());
            let mut task = crate::models::TaskBuilder::new(100 + e).build();
            task.epic_id = Some(EpicId(e));
            s.tasks.push(task);
            s.orchestrations.push(crate::models::EpicOrchestration {
                epic_id: EpicId(e),
                host: "laptop".into(),
                start_rule: crate::models::StartRule::MarkedOnly,
                max_parallel: None,
                switched_on_at: chrono::Utc::now(),
            });
        }

        assert!(board_seen("laptop", &s, &HashSet::new()).full);
        assert!(
            !board_seen("laptop", &s, &[EpicId(1)].into()).full,
            "a hidden one frees its slot"
        );
    }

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
            full: false,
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
