//! A row the shared store delivered that this board cannot decode
//! (`observability.allium: BulkReadSkipsUndecodableRow`).

/// One row left out of the board's reads, with why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnreadableRow {
    /// Which table it came from, as the board names it: `"task"`, `"epic"`,
    /// `"orchestrator"`, …
    pub kind: &'static str,
    /// The row's key in that table: its id, or the epic or task id a switch
    /// or a ready mark is keyed by.
    pub key: String,
    pub reason: String,
}

/// The kinds of row, as [`UnreadableRow::kind`] names them.
pub mod row_kind {
    pub const TASK: &str = "task";
    pub const EPIC: &str = "epic";
    pub const LEARNING: &str = "learning";
    pub const LEARNING_RETRIEVAL: &str = "learning retrieval";
    pub const WORK_PACKAGE: &str = "work package";
    pub const WORK_PACKAGE_LINK: &str = "work package link";
    pub const DISPATCH_REQUEST: &str = "dispatch request";
    pub const AGENT: &str = "agent";
    pub const SESSION_REQUEST: &str = "session request";
    pub const FEED_REQUEST: &str = "feed request";
    pub const EPIC_ORCHESTRATION: &str = "epic orchestration";
    pub const ORCHESTRATOR: &str = "orchestrator";
    pub const ORCHESTRATOR_LOG_ENTRY: &str = "orchestrator log entry";
    pub const BOARD_ORCHESTRATOR: &str = "board orchestrator";
    pub const BOARD_LOG_ENTRY: &str = "board log entry";
    pub const TASK_CHANGE: &str = "task change";
    pub const EPIC_NOTE: &str = "epic note";
    pub const WAITING_ITEM: &str = "waiting item";
    pub const READY_MARK: &str = "ready mark";
    pub const REPO_PATH: &str = "repo path";
}

/// What a read that names one row says when the board holds it but cannot
/// decode it (`observability.allium: ReadByIdReportsAnUndecodableTask`,
/// `ReadByKeyReportsAnUnreadableOrchestrationRow`).
pub fn cannot_decode(row: impl std::fmt::Display, reason: impl std::fmt::Display) -> String {
    format!(
        "{row} is in the shared store but this board cannot decode it: {reason}. \
         A newer dispatch probably wrote it; update this board, and do not recreate it."
    )
}

/// The kinds the orchestrator tick reads, so the ones that hold it
/// (`orchestrators.allium: BoardRunsItsOrchestrators`).
pub const ORCHESTRATOR_TICK_KINDS: [&str; 9] = [
    row_kind::TASK,
    row_kind::EPIC,
    row_kind::EPIC_ORCHESTRATION,
    row_kind::ORCHESTRATOR,
    row_kind::READY_MARK,
    row_kind::WAITING_ITEM,
    row_kind::TASK_CHANGE,
    row_kind::ORCHESTRATOR_LOG_ENTRY,
    row_kind::BOARD_ORCHESTRATOR,
];

/// The rows of `kinds` among `rows`, one line each, for an MCP answer
/// (`observability.allium: UnreadableRowsAreNamed`). Empty when there are none.
pub fn unreadable_rows_note(rows: &[UnreadableRow], kinds: &[&str]) -> String {
    let named: Vec<String> = rows
        .iter()
        .filter(|r| kinds.contains(&r.kind))
        .map(|r| format!("- {} {}: {}", r.kind, r.key, r.reason))
        .collect();
    if named.is_empty() {
        return String::new();
    }
    format!(
        "\n\nThis board cannot decode {} row(s) of the shared store, so they are left out above (it is likely older than the binary that wrote them; do not recreate them):\n{}\n",
        named.len(),
        named.join("\n")
    )
}
