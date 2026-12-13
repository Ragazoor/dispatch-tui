//! The board's card-read handle (`crate::store::BoardReads`) over the same
//! rows every other read answers from.

use async_trait::async_trait;

use crate::models::{PollScopeId, TaskId};

use super::super::Store;

#[async_trait]
impl crate::store::RowsComplete for Store {
    async fn seeding(&self) -> Option<u64> {
        self.rows.seeding()
    }
}

/// Every method here is infallible by signature — the rows are already
/// decoded and in memory. A board that is not connected holds no rows and answers empty;
/// it does not answer an error, because "disconnected" is the connection's
/// state to report (`sync.allium`'s `ConnectionIndicator`) and reporting it
/// again per read would put the same outage on screen eight times.
#[async_trait]
impl crate::store::BoardReads for Store {
    async fn poll_owner(&self, target: PollScopeId) -> Option<String> {
        self.rows.poll_owner(target).map(|row| row.host)
    }

    async fn host_owner(&self, host_id: &str) -> Option<String> {
        self.rows.host_owner(host_id)
    }

    async fn unseen_task_ids(&self) -> Vec<TaskId> {
        self.rows.unseen_task_ids()
    }

    async fn revision(&self) -> u64 {
        self.rows.generation()
    }

    async fn orchestration_board(&self) -> crate::models::OrchestrationBoard {
        use super::decoded;
        use crate::sync::decode;
        let here = |host: &str| host == self.host;
        let open = self
            .rows
            .waiting_items()
            .into_iter()
            .filter(|i| i.resolved_at.is_empty() && here(&i.host))
            .collect();
        // Newest first, cut per epic before anything is decoded: the log
        // only grows, the board shows the newest few.
        let mut shown: std::collections::HashMap<i64, usize> = std::collections::HashMap::new();
        let newest = self
            .rows
            .orchestrator_log()
            .into_iter()
            .rev()
            .filter(|e| here(&e.host))
            .filter(|e| {
                let n = shown.entry(e.epic_id).or_default();
                *n += 1;
                *n <= crate::models::ORCHESTRATOR_LOG_SHOWN
            })
            .collect();
        let mut pass_ons = decoded(
            self.rows
                .board_log()
                .into_iter()
                .filter(|e| {
                    here(&e.host) && e.kind == crate::models::BoardLogKind::PassedOn.as_str()
                })
                .collect(),
            decode::board_log_entry,
        );
        pass_ons.sort_by_key(|e| e.id);
        let passed_on = pass_ons
            .into_iter()
            .filter_map(|e| e.item_id.map(|id| (id, e.text)))
            .collect();
        crate::models::OrchestrationBoard {
            passed_on,
            orchestrations: decoded(
                self.rows
                    .epic_orchestrations()
                    .into_iter()
                    .filter(|o| here(&o.host))
                    .collect(),
                decode::epic_orchestration,
            ),
            orchestrators: decoded(self.rows.orchestrators(), decode::orchestrator),
            open_items: decoded(open, decode::waiting_item),
            log: decoded(newest, decode::orchestrator_log_entry),
            ready_marks: decoded(self.rows.ready_marks(), decode::ready_mark),
            board_orchestrator: decoded(
                self.rows
                    .board_orchestrators()
                    .into_iter()
                    .filter(|b| here(&b.host))
                    .collect(),
                decode::board_orchestrator,
            )
            .pop(),
        }
    }
}
