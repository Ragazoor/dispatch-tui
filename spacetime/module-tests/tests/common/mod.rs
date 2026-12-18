//! A tiny harness over the in-memory store: one `Store` per test, reducers
//! called as a named user, a clock the test moves by hand.

use dispatch_spacetime_module::*;
use spacetimedb::test_utils::{TestAuth, TestContext};
#[allow(unused_imports)]
use spacetimedb::Table;
use spacetimedb::{ConnectionId, Identity, ReducerContext, TimeDuration, Timestamp};

/// 2026-10-10 12:00:00 UTC, the instant every test's clock starts at.
const START_MICROS: i64 = 1_791_633_600_000_000;

pub const HOST_A: &str = "host-a";
pub const HOST_B: &str = "host-b";

pub struct Store {
    ctx: TestContext,
    /// Whether `call` registers its caller's profile first, as a board's
    /// connection does.
    enrol_callers: bool,
}

impl Store {
    /// An empty store where every caller has a profile by the time it calls,
    /// as if its board had connected (`people.allium: RegisterUserProfile`).
    pub fn new() -> Self {
        let mut store = Store::bare();
        store.enrol_callers = true;
        store
    }

    /// An empty store with no profiles: a test connects its callers itself.
    pub fn bare() -> Self {
        let ctx = TestContext::new().expect("the in-memory store initialises");
        ctx.clock
            .set(Timestamp::from_micros_since_unix_epoch(START_MICROS));
        Store {
            ctx,
            enrol_callers: false,
        }
    }

    /// Give `who` a profile, once, as their first connection does. A known
    /// person is one with a profile: a signalled task marks every one.
    pub fn enrol(&self, who: &str) {
        let identity = identity_of(who);
        let db = &self.ctx.db;
        if db.user_profiles().identity().find(&identity).is_none() {
            db.user_profiles().insert(UserProfile {
                identity,
                display_name: String::new(),
                is_super_admin: false,
                created_at: String::new(),
            });
        }
    }

    /// The table handles, for reading back what a reducer wrote.
    pub fn db(&self) -> &spacetimedb::Local {
        &self.ctx.db
    }

    pub fn advance_secs(&self, secs: i64) {
        self.ctx
            .clock
            .advance(TimeDuration::from_micros(secs * 1_000_000));
    }

    /// Run `reducer` as the client named `who`, in one transaction.
    pub fn call<T>(
        &self,
        who: &str,
        reducer: impl FnOnce(&ReducerContext) -> Result<T, String>,
    ) -> Result<T, String> {
        if self.enrol_callers {
            self.enrol(who);
        }
        let payload = format!(r#"{{"iss":"test-issuer","sub":"{who}"}}"#);
        let auth = TestAuth::from_jwt_payload(payload, ConnectionId::from_u128(1))
            .expect("a valid test JWT payload");
        self.ctx.with_reducer_tx(auth, reducer)
    }

    /// Run `reducer` as the module's own scheduler, as a fired timer does.
    pub fn call_as_scheduler<T>(
        &self,
        reducer: impl FnOnce(&ReducerContext) -> Result<T, String>,
    ) -> Result<T, String> {
        self.ctx.with_reducer_tx(TestAuth::internal(), reducer)
    }

    /// Put a `hosts` row for `host`, owned by the client `who`, as an older
    /// board's call registered one, and enrol `who` as that call did. No
    /// reducer writes the table now.
    pub fn seed_host(&self, host: &str, who: &str) {
        self.enrol(who);
        self.call_as_scheduler(|ctx| {
            ctx.db.hosts().insert(Host {
                id: host.into(),
                label: host.into(),
                owner: identity_of(who),
            });
            Ok(())
        })
        .expect("seeding a host row");
    }

    /// Create a task as `who` and return the id the store gave it.
    pub fn create(&self, who: &str, row: Task) -> u128 {
        let before: Vec<_> = self.db().tasks().iter().map(|t| t.id).collect();
        self.call(who, |ctx| create_task(ctx, row, "operator".to_string()))
            .expect("create_task");
        self.db().tasks().iter().map(|t| t.id).find(|id| !before.contains(id)).expect("new task")
    }

    /// [`Self::create`] with the new-task signal on
    /// (`mcp-task-tools.allium: SignalMarksTheTaskForEveryone`).
    pub fn create_signalled(&self, who: &str, row: Task) -> u128 {
        let before: Vec<_> = self.db().tasks().iter().map(|t| t.id).collect();
        self.call(who, |ctx| {
            create_task_signalled(ctx, row, "operator".to_string())
        })
        .expect("create_task_signalled");
        self.db().tasks().iter().map(|t| t.id).find(|id| !before.contains(id)).expect("new task")
    }

    /// Create a top-level epic and return the id the store gave it.
    pub fn create_epic(&self, who: &str, title: &str) -> u128 {
        let row = Epic {
            title: title.into(),
            ..blank_epic()
        };
        let before: Vec<_> = self.db().epics().iter().map(|e| e.id).collect();
        self.call(who, |ctx| create_epic(ctx, row))
            .expect("create_epic");
        self.db()
            .epics()
            .iter()
            .map(|e| e.id)
            .find(|id| !before.contains(id))
            .expect("an epic")
    }

    /// Create an epic under `parent` and return the id the store gave it.
    pub fn create_sub_epic(&self, who: &str, parent: u128) -> u128 {
        let row = Epic {
            title: format!("sub of {parent}"),
            parent_epic_id: parent,
            ..blank_epic()
        };
        let before: Vec<_> = self.db().epics().iter().map(|e| e.id).collect();
        self.call(who, |ctx| create_epic(ctx, row))
            .expect("create_epic");
        self.db()
            .epics()
            .iter()
            .map(|e| e.id)
            .find(|id| !before.contains(id))
            .expect("an epic")
    }

    pub fn max_task_id(&self) -> u128 {
        self.db().tasks().iter().map(|t| t.id).max().unwrap_or(0)
    }

    pub fn task(&self, id: u128) -> Task {
        self.db().tasks().id().find(id).expect("the task exists")
    }

    pub fn epic(&self, id: u128) -> Epic {
        self.db().epics().id().find(id).expect("the epic exists")
    }
}

/// The identity the module sees for the client `who`, in `Host.owner`'s spelling.
pub fn identity_of(who: &str) -> String {
    Identity::from_claims("test-issuer", who)
        .to_hex()
        .to_string()
}

/// A backlog task on the user board of `owner`.
pub fn user_task(title: &str, owner: &str) -> Task {
    Task {
        title: title.into(),
        repo_path: "/repo".into(),
        owner: identity_of(owner),
        ..blank_task()
    }
}

/// A task inside `epic_id`, which has no owner of its own.
pub fn epic_task(title: &str, epic_id: u128, status: &str) -> Task {
    Task {
        title: title.into(),
        repo_path: "/repo".into(),
        epic_id,
        status: status.into(),
        sub_status: default_sub_status(status).into(),
        owner: String::new(),
        ..blank_task()
    }
}

/// A patch that sets only `status`.
pub fn status_patch(status: &str) -> TaskPatch {
    TaskPatch {
        status: Some(status.into()),
        ..TaskPatch::default()
    }
}

/// An epic patch that sets only `status`.
pub fn epic_status_patch(status: &str) -> EpicPatch {
    EpicPatch {
        status: Some(status.into()),
        ..EpicPatch::default()
    }
}

/// Dispatch `task_id` from `host` through the public reducers, leaving it
/// running there with the window `task-<id>`.
pub fn dispatch_to_running(store: &Store, task_id: u128) {
    store
        .call("alice", |ctx| {
            request_dispatch(
                ctx,
                task_id,
                "user".into(),
                String::new(),
                "operator".to_string(),
            )
        })
        .expect("request_dispatch");
    let request = store
        .db()
        .dispatch_requests()
        .iter()
        .filter(|r| r.task_id == task_id)
        .map(|r| r.id)
        .max()
        .expect("the request");
    store
        .call("alice", |ctx| {
            claim_dispatch_request(ctx, request)
        })
        .expect("claim");
    store
        .call("alice", |ctx| {
            report_dispatch_provisioned(
                ctx,
                request,
                format!("/wt/{task_id}-t"),
                format!("task-{task_id}"),
                false,
            )
        })
        .expect("report provisioned");
}

/// The window of `task_id`'s current agent, `""` when it has none.
pub fn held_window(store: &Store, task_id: u128) -> String {
    store
        .db()
        .agents()
        .iter()
        .find(|a| a.task_id == task_id && a.state == "current")
        .map(|a| a.tmux_window)
        .unwrap_or_default()
}

/// Stable keys for rows supplied to restore reducers.
pub const fn fixture_uuid(n:u128) -> u128 { 0x0194ed5b_f38a_71a7_93fe_7d246f200000 | n }

/// Snapshot the named tasks and direct members of the listed fixture epics.
pub fn targets(ctx: &ReducerContext, tasks: &[u128], epics: &[u128]) -> Vec<DeleteTarget> {
    ctx.db.tasks().iter()
        .filter(|t| tasks.contains(&t.id) || epics.contains(&t.epic_id))
        .map(|t| DeleteTarget {
            id: t.id,
            repo_path: t.repo_path,
            worktree: t.worktree,
            tmux_window: current_window(ctx, t.id),
        })
        .collect()
}
