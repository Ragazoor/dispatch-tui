//! Which delivered dispatch request rows this host must serve (`store-split.allium: DispatchRequest`).
//!
//! [`DispatchRequestObserver`](crate::dispatch::DispatchRequestObserver) is
//! the pure decision behind `store-split.allium: HostClaimsDispatch`'s
//! trigger, kept free of I/O so it can be pinned without a store: of the rows
//! a subscription delivers (a live insert, or the initial rows a starting
//! board receives — D5), the board claims and provisions the `requested` rows
//! naming THIS host, each handed out once however often the row pump
//! redelivers the whole set.
//!
//! What the board does with FAILED rows (the DispatchingFeedback popup) is
//! the App's, pinned in `src/tui/tests/dispatch_requests.rs`.

use chrono::{TimeZone, Utc};

use crate::dispatch::{DispatchRequestObserver, DEADLINE_PASSED};
use crate::models::DISPATCH_REQUEST_TIMEOUT;
use crate::models::{
    DispatchMode, DispatchOrigin, DispatchRequest, DispatchRequestId, DispatchRequestState, TaskId,
};

const HOST: &str = "host-a";
const OTHER_HOST: &str = "host-b";

fn row(
    id: i64,
    task: u128,
    host: &str,
    origin: DispatchOrigin,
    state: DispatchRequestState,
) -> DispatchRequest {
    let requested_at = Utc.with_ymd_and_hms(2026, 10, 11, 12, 0, 0).unwrap();
    let finished = matches!(
        state,
        DispatchRequestState::Dispatched | DispatchRequestState::Failed
    );
    DispatchRequest {
        id: DispatchRequestId(id),
        task_id: TaskId(task),
        host: host.to_string(),
        requested_by: "owner".to_string(),
        reused_worktree: false,
        mode: DispatchMode::Dispatch,
        origin,
        state,
        requested_at,
        claimed_at: (state != DispatchRequestState::Requested).then_some(requested_at),
        finished_at: finished.then_some(requested_at + chrono::Duration::seconds(5)),
        reason: (state == DispatchRequestState::Failed).then(|| "worktree add failed".into()),
        worktree: None,
        tmux_window: None,
        deadline: requested_at + chrono::Duration::seconds(60),
    }
}

/// `config.dispatch_request_timeout` (store-split.allium): the one deadline
/// the host stops at, which UnprovisionedIndicator's claim-stamp fallback
/// reads too.
#[test]
fn the_request_timeout_is_sixty_seconds() {
    assert_eq!(DISPATCH_REQUEST_TIMEOUT, std::time::Duration::from_secs(60));
}

/// `ProvisioningStopsAtTheDeadline`'s reason, as the row records it.
#[test]
fn the_deadline_stop_reports_deadline_passed() {
    assert_eq!(DEADLINE_PASSED, "deadline passed");
}

/// Every `requested` row is this board's to provision, whatever host it
/// names (`sync.allium: SubscribeToDispatchRequests`).
#[test]
fn requested_rows_are_served_whatever_their_host() {
    let mut observer = DispatchRequestObserver::default();
    let rows = vec![
        row(
            1,
            10,
            HOST,
            DispatchOrigin::User,
            DispatchRequestState::Requested,
        ),
        row(
            2,
            11,
            OTHER_HOST,
            DispatchOrigin::User,
            DispatchRequestState::Requested,
        ),
        row(
            3,
            12,
            HOST,
            DispatchOrigin::Mcp,
            DispatchRequestState::Provisioning,
        ),
        row(
            4,
            13,
            HOST,
            DispatchOrigin::Quick,
            DispatchRequestState::Dispatched,
        ),
        row(
            5,
            14,
            HOST,
            DispatchOrigin::EpicChain,
            DispatchRequestState::Failed,
        ),
    ];

    let to_serve = observer.observe(&rows);

    let ids: Vec<_> = to_serve.iter().map(|r| r.id).collect();
    assert_eq!(ids, vec![DispatchRequestId(1), DispatchRequestId(2)]);
}

/// A redelivered row (every row change re-reads the whole board) is handed
/// out once. The module refuses a second claim anyway; this keeps the board
/// from asking twice.
#[test]
fn a_requested_row_is_served_once() {
    let mut observer = DispatchRequestObserver::default();
    let rows = vec![row(
        1,
        10,
        HOST,
        DispatchOrigin::User,
        DispatchRequestState::Requested,
    )];

    assert_eq!(observer.observe(&rows).len(), 1);
    assert!(observer.observe(&rows).is_empty());
}

/// D5 catch-up: a row already `requested` in the initial rows is served on
/// the first observation, like a live insert — whatever origin wrote it.
#[test]
fn requested_rows_in_the_initial_rows_are_served() {
    let mut observer = DispatchRequestObserver::default();
    let rows = vec![
        row(
            5,
            10,
            HOST,
            DispatchOrigin::EpicChain,
            DispatchRequestState::Requested,
        ),
        row(
            6,
            11,
            HOST,
            DispatchOrigin::Quick,
            DispatchRequestState::Requested,
        ),
    ];

    assert_eq!(observer.observe(&rows).len(), 2);
}

#[test]
fn a_passed_deadline_starts_no_scope_and_no_sccache_server() {
    use crate::clock::FixedClock;
    use crate::dispatch::DeadlineRunner;
    use crate::process::{AgentScope, MockProcessRunner, ProcessRunner};
    use std::sync::Arc;

    let start = Utc.with_ymd_and_hms(2026, 11, 3, 12, 0, 0).unwrap();
    let clock = FixedClock::new(start);
    let mock = Arc::new(
        MockProcessRunner::new(vec![]).with_agent_scope(AgentScope::new("dispatch-agents.slice")),
    );
    let runner = DeadlineRunner::new(
        mock.clone(),
        Arc::new(clock.clone()),
        start + chrono::Duration::seconds(10),
    );

    assert!(runner.agent_scope().is_some(), "time left: scope is asked");
    runner.start_sccache_server();
    assert_eq!(mock.sccache_server_starts(), 1);

    clock.advance(chrono::Duration::seconds(11));

    assert_eq!(runner.agent_scope(), None, "no time left: launch unwrapped");
    runner.start_sccache_server();
    assert_eq!(mock.sccache_server_starts(), 1, "no second start past it");
}

#[test]
fn the_first_scope_probe_is_skipped_when_it_cannot_fit_before_the_deadline() {
    use crate::clock::FixedClock;
    use crate::dispatch::DeadlineRunner;
    use crate::process::{AgentScope, ProcessRunner};
    use std::sync::Arc;

    /// Inert runner whose scope is not decided yet, so asking would probe.
    struct Undecided(Arc<crate::process::MockProcessRunner>);
    impl ProcessRunner for Undecided {
        fn run(&self, p: &str, a: &[&str]) -> anyhow::Result<std::process::Output> {
            self.0.run(p, a)
        }
        fn agent_scope(&self) -> Option<AgentScope> {
            Some(AgentScope::new("dispatch-agents.slice"))
        }
        fn agent_scope_cached(&self) -> Option<Option<AgentScope>> {
            None
        }
        fn start_sccache_server_within(&self, limit: std::time::Duration) {
            self.0.start_sccache_server_within(limit);
        }
    }

    let start = Utc.with_ymd_and_hms(2026, 11, 3, 12, 0, 0).unwrap();
    let mock = Arc::new(crate::process::MockProcessRunner::new(vec![]));
    let short = DeadlineRunner::new(
        Arc::new(Undecided(mock.clone())),
        Arc::new(FixedClock::new(start)),
        start + chrono::Duration::seconds(12),
    );
    assert_eq!(
        short.agent_scope(),
        None,
        "12 s left: no probe that can run 30 s"
    );
    short.start_sccache_server();
    assert_eq!(
        mock.sccache_start_limit(),
        Some(std::time::Duration::from_secs(12)),
        "the sccache start is bounded by the time left"
    );

    let long = DeadlineRunner::new(
        Arc::new(Undecided(mock)),
        Arc::new(FixedClock::new(start)),
        start + chrono::Duration::seconds(60),
    );
    assert!(long.agent_scope().is_some(), "60 s left: the probe fits");
}
