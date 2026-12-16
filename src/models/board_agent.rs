//! The board orchestrator's row and its log (`core.allium:
//! BoardOrchestrator`, `BoardLogEntry`, `BoardLogKind`).

use std::collections::{BTreeMap, HashSet};

use chrono::{DateTime, Utc};

use crate::define_str_enum;

use super::{Epic, EpicId, TmuxWindow};

/// `core.allium: BoardOrchestrator`: the one board orchestrator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardOrchestrator {
    pub dispatch_session_id: Option<super::DispatchSessionId>,
    pub id: i64,
    pub host: String,
    pub name: String,
    pub tmux_window: Option<TmuxWindow>,
    pub started_at: Option<DateTime<Utc>>,
    pub restarted_once: bool,
    pub session_died: bool,
    pub last_turn_at: Option<DateTime<Utc>>,
    pub operator_opened: bool,
    pub restart_asked_at: Option<DateTime<Utc>>,
}

impl BoardOrchestrator {
    pub fn is_live(&self) -> bool {
        self.tmux_window.is_some()
    }

    /// Down after a second death in a row: nothing starts it until the
    /// operator opens it (`board-orchestrator.allium: board_is_down`).
    pub fn is_down(&self) -> bool {
        !self.is_live() && self.restarted_once && self.session_died
    }

    /// What the operator and its reads see of it (`board_state`, B15).
    pub fn state(&self) -> &'static str {
        if self.is_live() {
            "live"
        } else if self.is_down() {
            "down"
        } else {
            "resting"
        }
    }
}

/// `board-orchestrator.allium: is_candidate`, given that a task of `epic`
/// itself is marked ready: no switch (`switched`) covers it, and the board
/// does not hide it (`hidden`, the hide-list's closure).
pub fn is_candidate(
    epic: EpicId,
    switched: &HashSet<EpicId>,
    hidden: &HashSet<EpicId>,
    epics: &[Epic],
) -> bool {
    !hidden.contains(&epic)
        && !super::epic_path(epic, epics)
            .iter()
            .any(|id| switched.contains(id))
}

/// The candidate epics, oldest ready first. `ready` is
/// each ready task's own epic and when it was marked.
pub fn candidate_epics(
    ready: &[(EpicId, DateTime<Utc>)],
    switched: &HashSet<EpicId>,
    hidden: &HashSet<EpicId>,
    epics: &[Epic],
) -> Vec<EpicId> {
    let mut oldest: BTreeMap<EpicId, DateTime<Utc>> = BTreeMap::new();
    for (epic, at) in ready {
        if is_candidate(*epic, switched, hidden, epics) {
            let entry = oldest.entry(*epic).or_insert(*at);
            *entry = (*entry).min(*at);
        }
    }
    let mut out: Vec<_> = oldest.into_iter().collect();
    out.sort_by(|a, b| a.1.cmp(&b.1).then(a.0 .0.cmp(&b.0 .0)));
    out.into_iter().map(|(epic, _)| epic).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::EpicBuilder;

    fn at(s: &str) -> DateTime<Utc> {
        s.parse().unwrap()
    }

    /// is_candidate: a ready task in a sub-epic makes the sub-epic the
    /// candidate; a switch on it or above it, or a hide, rules it out.
    #[test]
    fn candidates_are_uncovered_unhidden_epics_oldest_ready_first() {
        let epics = [
            EpicBuilder::new(1).build(),
            EpicBuilder::new(2).parent(Some(1)).build(),
            EpicBuilder::new(3).build(),
            EpicBuilder::new(4).build(),
            EpicBuilder::new(5).build(),
        ];
        let ready = [
            (EpicId(3), at("2026-12-10T12:00:00Z")),
            (EpicId(2), at("2026-12-10T11:00:00Z")),
            (EpicId(3), at("2026-12-10T09:00:00Z")),
            (EpicId(4), at("2026-12-10T08:00:00Z")),
            (EpicId(5), at("2026-12-10T07:00:00Z")),
        ];
        let switched: HashSet<EpicId> = [EpicId(4)].into();
        let hidden: HashSet<EpicId> = [EpicId(5)].into();

        assert_eq!(
            candidate_epics(&ready, &switched, &hidden, &epics),
            vec![EpicId(3), EpicId(2)]
        );
        let above: HashSet<EpicId> = [EpicId(1)].into();
        assert!(!is_candidate(EpicId(2), &above, &hidden, &epics));
    }

    #[test]
    fn the_state_word_follows_the_row() {
        let row = BoardOrchestrator {
            dispatch_session_id: None,
            id: 1,
            host: "h".into(),
            name: "ines".into(),
            tmux_window: None,
            started_at: None,
            restarted_once: false,
            session_died: false,
            last_turn_at: None,
            restart_asked_at: None,
            operator_opened: false,
        };
        assert_eq!(row.state(), "resting");
        let down = BoardOrchestrator {
            restarted_once: true,
            session_died: true,
            ..row.clone()
        };
        assert_eq!(down.state(), "down");
        let live = BoardOrchestrator {
            tmux_window: TmuxWindow::parse("ines"),
            ..row
        };
        assert_eq!(live.state(), "live");
    }
}

/// `core.allium: BoardLogKind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoardLogKind {
    Answered,
    PassedOn,
    SwitchedOn,
    SwitchedOff,
    ClosedEpic,
    Restarted,
    Raised,
    Session,
}

define_str_enum!(BoardLogKind, "board log kind" {
    Answered => "answered",
    PassedOn => "passed_on",
    SwitchedOn => "switched_on",
    SwitchedOff => "switched_off",
    ClosedEpic => "closed_epic",
    Restarted => "restarted",
    Raised => "raised",
    Session => "session",
});

/// `core.allium: BoardLogEntry`: one line of a machine's board orchestrator's
/// log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardLogEntry {
    pub id: i64,
    pub host: String,
    pub at: DateTime<Utc>,
    pub kind: BoardLogKind,
    pub item_id: Option<i64>,
    pub epic_id: Option<EpicId>,
    pub text: String,
}
