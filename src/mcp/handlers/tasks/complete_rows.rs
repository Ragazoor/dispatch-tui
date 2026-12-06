//! `mcp-task-tools.allium: ToolsWaitForCompleteRows` past the entry check:
//! the reads a tool makes after the call began trust only complete rows.

use std::future::Future;
use std::time::Duration;

use serde_json::Value;

use crate::mcp::McpState;
use crate::models::TaskId;
use crate::store::read_whole;

use super::{tool_error, JsonRpcResponse};

/// Why a read past the entry check says nothing, in the words every answer
/// about it uses.
pub(super) const ROWS_NOT_COMPLETE: &str =
    "the shared store is not connected or its rows have not all arrived";

/// The seeding of the rows when the call began.
pub(super) struct CallSeeding(Option<u64>);

impl CallSeeding {
    pub(super) async fn now(state: &McpState) -> Self {
        Self(state.db.seeding().await)
    }

    /// `refusal`, which a read made before the call's write gave, unless the
    /// rows stopped being complete since the call began: then the
    /// not-connected error.
    pub(super) async fn refusal(
        &self,
        state: &McpState,
        id: Option<Value>,
        refusal: JsonRpcResponse,
    ) -> JsonRpcResponse {
        if state.db.still_seeded(self.0).await {
            refusal
        } else {
            tool_error(id, super::super::dispatch::ROWS_INCOMPLETE)
        }
    }
}

/// How a wait on a request row ended.
pub(super) enum Waited<T> {
    /// The row as complete rows last showed it: finished, or still open (or
    /// absent) when the wait ended.
    Seen(Option<T>),
    /// The rows were not complete when the wait ended.
    RowsIncomplete,
}

/// Wait for the row `read` returns to finish, for at most `cap`. Wakes on
/// `changes`, never on a timer of its own, so a reseed wakes it too. Only a
/// read of complete rows counts; the error of a row this board cannot
/// decode comes back at once.
pub(super) async fn wait_for_row<T, Fut>(
    state: &McpState,
    cap: Duration,
    changes: &mut tokio::sync::watch::Receiver<u64>,
    read: impl Fn() -> Fut,
    is_open: impl Fn(&T) -> bool,
) -> anyhow::Result<Waited<T>>
where
    Fut: Future<Output = anyhow::Result<Option<T>>>,
{
    let until = tokio::time::Instant::now() + cap;
    loop {
        let (row, complete) = read_whole(&*state.db, read()).await;
        let row = row?;
        if complete && row.as_ref().is_some_and(|r| !is_open(r)) {
            return Ok(Waited::Seen(row));
        }
        match tokio::time::timeout_at(until, changes.changed()).await {
            Ok(Ok(())) => continue,
            // The cap passed, or the rows' sender is gone (the board is going
            // away): answer with what is known.
            Ok(Err(_)) | Err(_) if complete => return Ok(Waited::Seen(row)),
            Ok(Err(_)) | Err(_) => return Ok(Waited::RowsIncomplete),
        }
    }
}

/// The reference an answer names task `id` by: read now from complete rows,
/// where it names the agent that runs the task, and `entry` otherwise.
pub(super) async fn current_task_ref(state: &McpState, id: TaskId, entry: String) -> String {
    let (now, complete) = read_whole(&*state.db, super::super::types::task_ref(state, id)).await;
    if complete {
        now
    } else {
        entry
    }
}
