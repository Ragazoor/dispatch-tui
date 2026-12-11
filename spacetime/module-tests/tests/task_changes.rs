//! Every task change names who made it (`core.allium: TaskChange`;
//! `tasks.allium: TaskWriteRecordsItsChange`, `ActorOfAClientWrite`,
//! `ActorOfAStoreWrite`, `TaskChangesGoWithTheTask`), run against the
//! in-memory store.

use crate::common::*;
use dispatch_spacetime_module::*;
#[allow(unused_imports)]
use spacetimedb::Table;

/// The task's changes, oldest first, as (field, from, to, actor).
fn changes(store: &Store, task: i64) -> Vec<(String, String, String, String)> {
    let mut rows: Vec<TaskChange> = store.db().task_changes().task_id().filter(task).collect();
    rows.sort_by_key(|c| c.id);
    rows.into_iter()
        .map(|c| (c.field, c.from_value, c.to_value, c.actor))
        .collect()
}

fn change(field: &str, from: &str, to: &str, actor: &str) -> (String, String, String, String) {
    (field.into(), from.into(), to.into(), actor.into())
}

fn agent_of(store: &Store, task: i64) -> String {
    store
        .db()
        .agents()
        .task_id()
        .filter(task)
        .map(|a| a.name)
        .next()
        .expect("the task's agent")
}

#[test]
fn a_create_records_who_created_the_task() {
    let store = Store::new();
    let epic = store.create_epic("alice", "E");
    store
        .call("alice", |ctx| {
            create_task(ctx, epic_task("t", epic, "backlog"), agent_actor("ismail4"))
        })
        .expect("create");
    let task = store.max_task_id();
    assert_eq!(
        changes(&store, task),
        vec![change("created", "", "backlog", "agent:ismail4")]
    );
}

/// The name of an orchestrator the store holds, over `epic` on HOST_A.
fn orchestrator_over(store: &Store, epic: i64) -> String {
    store.register_host_for(HOST_A, "alice");
    store
        .call("alice", |ctx| switch_orchestrator_on(ctx, epic, HOST_A.into(), None, None))
        .expect("switch on");
    store
        .call("alice", |ctx| {
            ensure_orchestrator(ctx, epic, HOST_A.to_string())
        })
        .expect("ensure");
    store
        .db()
        .orchestrators()
        .epic_id()
        .filter(epic)
        .next()
        .expect("the orchestrator")
        .name
}

#[test]
fn a_status_move_records_from_to_and_actor() {
    let store = Store::new();
    let epic = store.create_epic("alice", "E");
    let task = store.create("alice", epic_task("t", epic, "backlog"));
    let name = orchestrator_over(&store, epic);
    let actor = orchestrator_actor(&name);
    store
        .call("alice", |ctx| {
            patch_task(ctx, task, status_patch("review"), actor.clone())
        })
        .expect("patch");
    let recorded = changes(&store, task);
    assert!(recorded.contains(&change("status", "backlog", "review", &actor)));
    assert!(recorded.contains(&change("sub_status", "none", "awaiting_review", &actor)));
}

/// U5 (`tasks.allium: ActorNamesAHeldOrchestrator`): a change cannot be
/// pinned on an orchestrator the store does not hold.
#[test]
fn an_orchestrator_actor_naming_no_orchestrator_is_refused() {
    let store = Store::new();
    let epic = store.create_epic("alice", "E");
    let task = store.create("alice", epic_task("t", epic, "backlog"));

    let why = store
        .call("alice", |ctx| {
            patch_task(
                ctx,
                task,
                status_patch("review"),
                orchestrator_actor("maja2"),
            )
        })
        .unwrap_err();

    assert_eq!(why, "no orchestrator is named maja2");
    assert_eq!(store.task(task).status, "backlog");
    assert_eq!(changes(&store, task).len(), 1, "only the create");
}

#[test]
fn a_write_that_repeats_the_stored_value_records_nothing() {
    let store = Store::new();
    let epic = store.create_epic("alice", "E");
    let task = store.create("alice", epic_task("t", epic, "backlog"));
    store
        .call("alice", |ctx| {
            patch_task(
                ctx,
                task,
                status_patch("backlog"),
                ACTOR_OPERATOR.to_string(),
            )
        })
        .expect("patch");
    assert_eq!(changes(&store, task).len(), 1, "only the create");
}

#[test]
fn an_epic_move_records_the_epics() {
    let store = Store::new();
    let a = store.create_epic("alice", "A");
    let b = store.create_epic("alice", "B");
    let task = store.create("alice", epic_task("t", a, "backlog"));
    store
        .call("alice", |ctx| {
            set_task_epic(ctx, task, b, String::new(), ACTOR_SESSION.to_string())
        })
        .expect("move");
    assert!(changes(&store, task).contains(&change(
        "epic",
        &a.to_string(),
        &b.to_string(),
        "session"
    )));
}

#[test]
fn an_actor_no_client_may_name_is_refused_and_writes_nothing() {
    let store = Store::new();
    let epic = store.create_epic("alice", "E");
    let task = store.create("alice", epic_task("t", epic, "backlog"));
    for bad in ["", "somebody", "system:nonsense", "orchestrator:"] {
        let refused = store.call("alice", |ctx| {
            patch_task(ctx, task, status_patch("review"), bad.to_string())
        });
        assert!(refused.is_err(), "{bad:?} must be refused");
    }
    assert_eq!(store.task(task).status, "backlog");
}

#[test]
fn a_ready_mark_names_its_marker_and_a_clear_names_its_caller() {
    let store = Store::new();
    let epic = store.create_epic("alice", "E");
    let task = store.create("alice", epic_task("t", epic, "backlog"));
    store
        .call("alice", |ctx| {
            mark_task_ready(ctx, task, "operator".into(), String::new())
        })
        .expect("mark");
    store
        .call("alice", |ctx| {
            clear_ready_mark(ctx, task, agent_actor("ismail4"))
        })
        .expect("clear");
    store
        .call("alice", |ctx| {
            clear_ready_mark(ctx, task, ACTOR_OPERATOR.to_string())
        })
        .expect("a second clear changes nothing");
    let ready: Vec<_> = changes(&store, task)
        .into_iter()
        .filter(|c| c.0 == "ready")
        .collect();
    assert_eq!(
        ready,
        vec![
            change("ready", "", "ready", "operator"),
            change("ready", "ready", "", "agent:ismail4"),
        ]
    );
}

#[test]
fn an_agents_ready_mark_names_the_agent() {
    let store = Store::new();
    let epic = store.create_epic("alice", "E");
    let marker = store.create("alice", epic_task("m", epic, "backlog"));
    let name = agent_of(&store, marker);
    let task = store.create("alice", epic_task("t", epic, "backlog"));
    store
        .call("alice", |ctx| {
            mark_task_ready(ctx, task, "agent".into(), name.clone())
        })
        .expect("mark");
    assert!(changes(&store, task).contains(&change("ready", "", "ready", &agent_actor(&name))));
}

#[test]
fn a_hook_names_the_tasks_own_agent() {
    let store = Store::new();
    store.register_host_for(HOST_A, "alice");
    let task = store.create("alice", user_task("t", "alice"));
    dispatch_to_running(&store, task, HOST_A);
    let name = agent_of(&store, task);
    store
        .call("alice", |ctx| {
            record_notification(ctx, task, "raise".into(), "2026-10-10 12:05:00".into())
        })
        .expect("notification");
    assert!(changes(&store, task).contains(&change(
        "sub_status",
        "active",
        "needs_input",
        &agent_actor(&name)
    )));
}

#[test]
fn a_start_names_who_asked_and_its_failure_names_the_reactor() {
    let store = Store::new();
    store.register_host_for(HOST_A, "alice");
    let task = store.create("alice", user_task("t", "alice"));
    store
        .call("alice", |ctx| {
            request_dispatch(
                ctx,
                task,
                HOST_A.into(),
                "mcp".into(),
                String::new(),
                agent_actor("ismail4"),
            )
        })
        .expect("request");
    let request = store
        .db()
        .dispatch_requests()
        .iter()
        .find(|r| r.task_id == task)
        .expect("the request");
    store
        .call("alice", |ctx| {
            claim_dispatch_request(ctx, request.id, HOST_A.into())
        })
        .expect("claim");
    store
        .call("alice", |ctx| {
            report_dispatch_failed(ctx, request.id, HOST_A.into(), "no worktree".into())
        })
        .expect("fail");
    let recorded = changes(&store, task);
    assert!(recorded.contains(&change("status", "backlog", "running", "agent:ismail4")));
    assert!(recorded.contains(&change("status", "running", "backlog", "system:reactor")));
}

#[test]
fn a_pr_report_names_the_pr_poller() {
    let store = Store::new();
    store.register_host_for(HOST_A, "alice");
    let task = store.create(
        "alice",
        Task {
            url: "https://github.com/o/r/pull/1".into(),
            url_type: "pr".into(),
            ..user_task("t", "alice")
        },
    );
    dispatch_to_running(&store, task, HOST_A);
    store
        .call("alice", |ctx| {
            patch_task(
                ctx,
                task,
                status_patch("review"),
                ACTOR_OPERATOR.to_string(),
            )
        })
        .expect("review");
    store
        .call("alice", |ctx| {
            report_pr_status(ctx, task, HOST_A.into(), "MERGED".into(), String::new())
        })
        .expect("report");
    assert!(changes(&store, task).contains(&change(
        "status",
        "review",
        "done",
        "system:pr_poller"
    )));
}

#[test]
fn a_close_names_its_caller() {
    let store = Store::new();
    let epic = store.create_epic("alice", "E");
    let task = store.create("alice", epic_task("t", epic, "backlog"));
    let actor = orchestrator_actor(&orchestrator_over(&store, epic));
    store
        .call("alice", |ctx| {
            close_task(ctx, task, HOST_A.into(), actor.clone())
        })
        .expect("close");
    assert!(changes(&store, task).contains(&change("status", "backlog", "done", &actor)));
}

#[test]
fn a_task_keeps_its_created_change_and_its_newest_others() {
    let store = Store::new();
    let epic = store.create_epic("alice", "E");
    store
        .call("alice", |ctx| {
            create_task(ctx, epic_task("t", epic, "backlog"), agent_actor("ismail4"))
        })
        .expect("create");
    let task = store.max_task_id();
    let mut written = Vec::new();
    for n in 0..TASK_CHANGES_KEPT / 2 + 3 {
        store
            .call("alice", |ctx| {
                mark_task_ready(ctx, task, READY_MARKER_OPERATOR.into(), String::new())
            })
            .expect("mark");
        written.push(change("ready", "", "ready", "operator"));
        let actor = format!("agent:a{n}");
        store
            .call("alice", |ctx| clear_ready_mark(ctx, task, actor.clone()))
            .expect("clear");
        written.push(change("ready", "ready", "", &actor));
    }
    let recorded = changes(&store, task);
    assert_eq!(recorded.len(), TASK_CHANGES_KEPT + 1);
    assert_eq!(
        recorded[0],
        change("created", "", "backlog", "agent:ismail4")
    );
    assert_eq!(
        recorded[1..],
        written[written.len() - TASK_CHANGES_KEPT..],
        "the oldest others went first"
    );
}

#[test]
fn deleting_the_task_removes_its_changes() {
    let store = Store::new();
    let epic = store.create_epic("alice", "E");
    let task = store.create("alice", epic_task("t", epic, "done"));
    assert!(!changes(&store, task).is_empty());
    store
        .call("alice", |ctx| delete_task(ctx, task))
        .expect("delete");
    assert!(changes(&store, task).is_empty());
}

/// `tasks.allium: TrimTaskChangesOnUpgrade`. Rows written before the cap
/// held are dropped on the first connection after the module that added the
/// sweep; the created change stays, and a task under the cap loses nothing.
#[test]
fn the_upgrade_trims_changes_kept_from_before_the_cap() {
    let store = Store::new();
    store
        .call("alice", |ctx| {
            stamp_rules_version_on_connect(ctx);
            Ok(())
        })
        .expect("first connect");
    let epic = store.create_epic("alice", "E");
    let task = store.create("alice", epic_task("t", epic, "done"));
    let other = store.create("alice", epic_task("u", epic, "done"));
    let old_rows = TASK_CHANGES_KEPT + 7;
    store
        .call("alice", |ctx| {
            for n in 0..old_rows {
                ctx.db.task_changes().insert(TaskChange {
                    id: 0,
                    task_id: task,
                    at: format!("2026-01-01 00:00:{n:02}"),
                    field: CHANGE_STATUS.into(),
                    from_value: String::new(),
                    to_value: n.to_string(),
                    actor: ACTOR_OPERATOR.into(),
                });
            }
            Ok(())
        })
        .expect("rows from before the cap");
    store
        .call("root", |ctx| {
            ctx.db.rules_version().id().update(RulesVersion {
                id: 1,
                version: TASK_CHANGES_TRIM_RULES_VERSION - 1,
            });
            Ok(())
        })
        .expect("rewind");
    store
        .call("alice", |ctx| {
            stamp_rules_version_on_connect(ctx);
            Ok(())
        })
        .expect("connect");

    let kept = changes(&store, task);
    assert_eq!(kept.len(), TASK_CHANGES_KEPT + 1, "{kept:?}");
    assert_eq!(kept[0].0, "created");
    assert_eq!(kept[1].2, (old_rows - TASK_CHANGES_KEPT).to_string());
    assert_eq!(kept[TASK_CHANGES_KEPT].2, (old_rows - 1).to_string());
    assert_eq!(changes(&store, other).len(), 1);
}
