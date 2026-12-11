//! The board orchestrator's row and its log (`core.allium:
//! BoardOrchestrator`, `BoardLogEntry`, `BoardLogKind`).

use chrono::{DateTime, Utc};

use crate::define_str_enum;

use super::{EpicId, TmuxWindow};

/// `core.allium: BoardOrchestrator`: the board orchestrator of one machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardOrchestrator {
    pub id: i64,
    pub host: String,
    pub name: String,
    pub tmux_window: Option<TmuxWindow>,
    pub started_at: Option<DateTime<Utc>>,
    pub restarted_once: bool,
    pub session_died: bool,
    pub last_turn_at: Option<DateTime<Utc>>,
    pub operator_opened: bool,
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
}

/// `core.allium: BoardLogKind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoardLogKind {
    Answered,
    PassedOn,
    SwitchedOn,
    SwitchedOff,
    Restarted,
    Raised,
    Session,
}

define_str_enum!(BoardLogKind, "board log kind" {
    Answered => "answered",
    PassedOn => "passed_on",
    SwitchedOn => "switched_on",
    SwitchedOff => "switched_off",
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
