//! What wakes the board orchestrator (`agent-health.allium:
//! BoardOrchestratorWakes`). Pure: the tick reads, this decides.

use std::collections::{BTreeSet, HashSet};

use crate::models::{EpicId, LogEntryKind, TaskId};
use crate::store::OrchestratorTickInputs;

/// What one tick saw, for the board orchestrator.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(in crate::runtime::orchestrator_runner) struct BoardSeen {
    pub(super) restart_asked_at: Option<chrono::DateTime<chrono::Utc>>,
    open_items: BTreeSet<i64>,
    answered_own: BTreeSet<i64>,
    down: BTreeSet<EpicId>,
    summaries: BTreeSet<(EpicId, i64)>,
    ready_uncovered: BTreeSet<(EpicId, TaskId)>,
    /// `slots_taken` is at the limit or above.
    full: bool,
    /// Epics whose keeps-dying item is open while their orchestrator's
    /// current session has completed a turn.
    working_again: BTreeSet<EpicId>,
}

/// `board-orchestrator.allium: slots_taken` over a tick's rows, with
/// `items` for its open items.
pub(in crate::runtime::orchestrator_runner) fn slots_in(
    s: &OrchestratorTickInputs,
    items: &[crate::models::WaitingItem],
    hidden: &HashSet<EpicId>,
) -> usize {
    let board = crate::models::OrchestrationBoard {
        orchestrations: s.orchestrations.clone(),
        orchestrators: s.orchestrators.clone(),
        open_items: items.to_vec(),
        ..Default::default()
    };
    crate::models::slots_taken(&board, &s.epics, &s.tasks, &|e| hidden.contains(&e))
}

pub(in crate::runtime::orchestrator_runner) fn board_seen(
    s: &OrchestratorTickInputs,
    hidden: &HashSet<EpicId>,
) -> BoardSeen {
    let open_items = s
        .items
        .iter()
        .filter(|i| i.is_open())
        .map(|i| i.id)
        .collect();
    let answered_own = s
        .items
        .iter()
        .filter(|i| i.epic_id.is_none() && i.answer.is_some())
        .map(|i| i.id)
        .collect();
    let down = s
        .orchestrators
        .iter()
        .filter(|o| o.is_down())
        .map(|o| o.epic_id)
        .collect();
    let summaries = s
        .log
        .iter()
        .flat_map(|(epic, entries)| {
            entries
                .iter()
                .filter(|e| e.kind == LogEntryKind::Summary)
                .map(|e| (*epic, e.id))
        })
        .collect();
    let switched: HashSet<EpicId> = s.orchestrations.iter().map(|o| o.epic_id).collect();
    let ready_uncovered = s
        .tasks
        .iter()
        .filter(|t| s.ready.contains(&t.id))
        .filter_map(|t| t.epic_id.map(|e| (e, t.id)))
        .filter(|(e, _)| crate::models::is_candidate(*e, &switched, hidden, &s.epics))
        .collect();
    let open: Vec<_> = s.items.iter().filter(|i| i.is_open()).cloned().collect();
    let slots = slots_in(s, &open, hidden);
    let working_again = s
        .items
        .iter()
        .filter(|i| i.is_open() && i.is_keeps_dying_item())
        .filter_map(|i| i.epic_id)
        .filter(|epic| {
            s.orchestrators.iter().any(|o| {
                o.epic_id == *epic
                    && o.is_live()
                    && matches!((o.started_at, o.last_turn_at), (Some(start), Some(turn)) if turn >= start)
            })
        })
        .collect();
    BoardSeen {
        restart_asked_at: s
            .board_orchestrator
            .as_ref()
            .and_then(|b| b.restart_asked_at),
        open_items,
        answered_own,
        down,
        summaries,
        ready_uncovered,
        full: slots >= crate::models::BOARD_MAX_ORCHESTRATORS,
        working_again,
    }
}

/// The events between two ticks, each naming ids only.
pub(in crate::runtime::orchestrator_runner) fn board_events(
    prev: &BoardSeen,
    now: &BoardSeen,
) -> Vec<String> {
    let mut events = Vec::new();
    for item in now.open_items.difference(&prev.open_items) {
        events.push(format!("item #{item} was raised (board-orchestrator_read)"));
    }
    for item in now.answered_own.difference(&prev.answered_own) {
        events.push(format!(
            "the operator answered your item #{item} (board-orchestrator_read)"
        ));
    }
    for epic in now.down.difference(&prev.down) {
        events.push(format!(
            "the orchestrator of epic #{epic} is down (board-orchestrator_read)"
        ));
    }
    for (epic, _) in now.summaries.difference(&prev.summaries) {
        events.push(format!(
            "epic #{epic} recorded its closing summary (epic_search)"
        ));
    }
    for (epic, task) in now.ready_uncovered.difference(&prev.ready_uncovered) {
        events.push(format!(
            "task #{task} was marked ready in epic #{epic}, which no orchestrator covers (task_search)"
        ));
    }
    for epic in now.working_again.difference(&prev.working_again) {
        events.push(format!(
            "the orchestrator of epic {epic} completed a turn while its keeps-dying item is open (board-orchestrator_read)"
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
pub(in crate::runtime::orchestrator_runner) fn board_wake_line(events: &[String]) -> String {
    format!("[dispatch] Board: {}.", events.join("; "))
}

/// The line to a session this board did not start.
pub(in crate::runtime::orchestrator_runner) const BOARD_RESTARTED: &str =
    "the board restarted, so read board-orchestrator_read for changes. If you need new tools and no restart is pending, call board-orchestrator_restart with confirm true and end your turn. If that tool is missing, ask the operator to have a fresh session call it";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::Orchestrator;

    fn orchestrator(epic: u128, restarted_once: bool, session_died: bool) -> Orchestrator {
        Orchestrator {
            dispatch_session_id: None,
            migrated_directory: String::new(),
            id: i64::try_from(epic).unwrap(),
            epic_id: EpicId(epic),
            host: "laptop".into(),
            name: format!("o{epic}"),
            tmux_window: None,
            started_at: None,
            restarted_once,
            session_died,
            last_turn_at: None,
            restart_asked_at: None,
        }
    }

    /// An epic orchestrator waiting for its first start, or for its one
    /// restart, is not down; only one whose restart is spent is.
    #[test]
    fn only_a_spent_restart_reads_as_down() {
        let s = OrchestratorTickInputs {
            seeding: 1,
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
        assert_eq!(board_seen(&s, &HashSet::new()).down, [EpicId(3)].into());
    }

    /// A switch covers its epic whatever host its row names.
    #[test]
    fn a_switch_covers_its_epic_whatever_its_host() {
        let mut task = crate::models::TaskBuilder::new(9).build();
        task.epic_id = Some(EpicId(4));
        let s = OrchestratorTickInputs {
            seeding: 1,
            orchestrations: vec![crate::models::EpicOrchestration {
                epic_id: EpicId(4),
                host: "desktop".into(),
                start_rule: crate::models::StartRule::MarkedOnly,
                max_parallel: None,
                switched_on_at: chrono::Utc::now(),
                closing_requested_at: String::new(),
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
            board_seen(&s, &HashSet::new()).ready_uncovered,
            std::collections::BTreeSet::new()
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

    /// agent-health.allium: BoardOrchestratorWakes, a restarted
    /// orchestrator working again while its keeps-dying item is open.
    #[test]
    fn a_turn_after_the_restart_wakes_once() {
        let open = BoardSeen::default();
        let working = BoardSeen {
            working_again: [EpicId(7)].into(),
            ..BoardSeen::default()
        };

        assert_eq!(
            board_events(&open, &working),
            [format!("the orchestrator of epic {} completed a turn while its keeps-dying item is open (board-orchestrator_read)", EpicId(7))]
        );
        assert!(board_events(&working, &working).is_empty());
    }

    /// The keeps-dying item's epic counts once its live orchestrator has
    /// completed a turn in its current session.
    #[test]
    fn working_again_needs_a_turn_in_the_current_session() {
        let at = |secs| chrono::DateTime::from_timestamp(secs, 0).expect("a time");
        let orchestrator = |turn: Option<i64>| Orchestrator {
            dispatch_session_id: None,
            migrated_directory: String::new(),
            id: 1,
            epic_id: EpicId(7),
            host: "laptop".into(),
            name: "o".into(),
            tmux_window: Some(crate::models::test_tmux_window("dispatch:@3")),
            started_at: Some(at(100)),
            restarted_once: false,
            session_died: false,
            last_turn_at: turn.map(at),
            restart_asked_at: None,
        };
        let item = crate::models::WaitingItem {
            id: 3,
            epic_id: Some(EpicId(7)),
            host: "laptop".into(),
            task_id: None,
            about: crate::models::KEEPS_DYING_ABOUT.into(),
            tried: String::new(),
            recommendation: String::new(),
            options: vec![],
            answer: None,
            raised_at: at(50),
            notified_at: None,
            resolved_at: None,
        };
        let seen = |turn| {
            let s = OrchestratorTickInputs {
                seeding: 1,
                orchestrations: Vec::new(),
                orchestrators: vec![orchestrator(turn)],
                epics: Vec::new(),
                tasks: Vec::new(),
                hidden_epics: None,
                items: vec![item.clone()],
                ready: HashSet::new(),
                changes: Vec::new(),
                log: Default::default(),
                requests: Vec::new(),
                board_orchestrator: None,
            };
            board_seen(&s, &HashSet::new()).working_again
        };

        assert!(seen(None).is_empty());
        assert!(seen(Some(90)).is_empty(), "a turn of the dead session");
        assert_eq!(seen(Some(120)), [EpicId(7)].into());
    }

    /// The limit counts the switches here that need a session.
    #[test]
    fn four_switches_with_open_work_fill_the_limit() {
        let mut s = OrchestratorTickInputs {
            seeding: 1,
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
        for e in 1..=crate::models::BOARD_MAX_ORCHESTRATORS as u128 {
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
                closing_requested_at: String::new(),
            });
        }

        assert!(board_seen(&s, &HashSet::new()).full);
        assert!(
            !board_seen(&s, &[EpicId(1)].into()).full,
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
        let epic: EpicId = "0194ed5b-f38a-71a7-93fe-7d246f200007".parse().unwrap();
        let task: TaskId = "0194ed5b-f38a-71a7-93fe-7d246f200008".parse().unwrap();
        let now = BoardSeen {
            open_items: [5].into(),
            answered_own: [6].into(),
            down: [epic].into(),
            summaries: [(epic, 30)].into(),
            ready_uncovered: [(epic, task)].into(),
            working_again: [epic].into(),
            ..BoardSeen::default()
        };
        let events = board_events(&BoardSeen::default(), &now);
        let line = board_wake_line(&events);
        assert!(line.starts_with("[dispatch] Board: item #5 was raised (board-orchestrator_read); the operator answered your item #6 (board-orchestrator_read); "));
        assert_eq!(events.len(), 6);
        for event in &events[2..] {
            let address = event
                .split_once("epic ")
                .unwrap()
                .1
                .split_whitespace()
                .next()
                .unwrap();
            assert_eq!(
                address.trim_matches(['#', ',']).parse::<EpicId>(),
                Ok(epic),
                "{event}"
            );
        }
        let address = events[4]
            .strip_prefix("task #")
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap();
        assert_eq!(address.parse::<TaskId>(), Ok(task));
    }
}
