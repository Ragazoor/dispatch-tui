//! A model alias outside the store's list is refused
//! (`tasks.allium: ModelIsAKnownAlias`, `epics.allium:
//! OrchestratorModelIsAKnownAlias`), run against the in-memory store.

use crate::common::*;
use dispatch_spacetime_module::*;
use spacetimedb::Table;

const UNKNOWN: &str = "gpt-9";

fn refusal(store: &Store, call: impl FnOnce(&spacetimedb::ReducerContext) -> Result<(), String>) -> String {
    store.call("alice", call).expect_err("the store refuses the alias")
}

#[test]
fn the_list_is_the_claude_aliases_and_the_codex_models() {
    assert_eq!(
        MODEL_ALIASES,
        &["haiku", "sonnet", "opus", "fable", "gpt-6.3-astra", "gpt-6.2-astra"]
    );
}

// obligation: rule-success.ModelIsAKnownAlias
#[test]
fn a_task_on_a_codex_model_is_accepted() {
    let store = Store::new();
    let epic = store.create_epic("alice", "E");
    for alias in ["gpt-6.3-astra", "gpt-6.2-astra"] {
        let id = store.create(
            "alice",
            Task {
                model: alias.into(),
                ..epic_task("t", epic, "backlog")
            },
        );
        assert_eq!(store.task(id).model, alias);
    }
}

#[test]
fn a_task_created_with_an_unknown_model_is_refused() {
    let store = Store::new();
    let epic = store.create_epic("alice", "E");
    let why = refusal(&store, |ctx| {
        create_task(
            ctx,
            Task {
                model: UNKNOWN.into(),
                ..epic_task("t", epic, "backlog")
            },
            ACTOR_OPERATOR.into(),
        )
    });
    assert_eq!(
        why,
        "task 00000000-0000-0000-0000-000000000000: unknown model 'gpt-9' (valid: haiku, sonnet, opus, fable, gpt-6.3-astra, gpt-6.2-astra)"
    );
    assert_eq!(store.max_task_id(), 0);
}

#[test]
fn a_known_model_and_none_are_accepted() {
    let store = Store::new();
    let epic = store.create_epic("alice", "E");
    for model in ["", "haiku", "fable"] {
        let id = store.create(
            "alice",
            Task {
                model: model.into(),
                ..epic_task("t", epic, "backlog")
            },
        );
        assert_eq!(store.task(id).model, model);
    }
}

#[test]
fn a_patch_to_an_unknown_model_is_refused_and_leaves_the_task() {
    let store = Store::new();
    let epic = store.create_epic("alice", "E");
    let id = store.create("alice", epic_task("t", epic, "backlog"));
    let why = refusal(&store, |ctx| {
        patch_task(
            ctx,
            id,
            TaskPatch {
                model: Some(UNKNOWN.into()),
                ..TaskPatch::default()
            },
            ACTOR_OPERATOR.into(),
        )
    });
    assert!(why.contains("unknown model 'gpt-9'"), "{why}");
    assert_eq!(store.task(id).model, "");
}

/// An unchanged stored value is not re-judged, so a row from before the rule
/// stays writable.
#[test]
fn a_task_stored_with_an_unknown_model_stays_writable() {
    let store = Store::new();
    let epic = store.create_epic("alice", "E");
    let id = store.create("alice", epic_task("t", epic, "backlog"));
    store
        .call("root", |ctx| {
            let row = ctx.db.tasks().id().find(id).expect("task");
            ctx.db.tasks().id().update(Task {
                model: UNKNOWN.into(),
                ..row
            });
            Ok(())
        })
        .expect("an old row");
    store
        .call("alice", |ctx| {
            patch_task(
                ctx,
                id,
                TaskPatch {
                    title: Some("renamed".into()),
                    ..TaskPatch::default()
                },
                ACTOR_OPERATOR.into(),
            )
        })
        .expect("an unrelated patch passes");
    assert_eq!(store.task(id).title, "renamed");
}

/// A restore brings its rows back as they were.
#[test]
fn a_seeded_task_is_not_judged() {
    let store = Store::new();
    let epic = store.create_epic("alice", "E");
    store
        .call_as_scheduler(|ctx| {
            seed_tasks(
                ctx,
                vec![Task {
                    id: crate::common::fixture_uuid(40),
                    model: UNKNOWN.into(),
                    ..epic_task("t", epic, "backlog")
                }],
            )
        })
        .expect("seed_tasks");
    assert_eq!(store.task(crate::common::fixture_uuid(40)).model, UNKNOWN);
}

#[test]
fn an_epic_created_with_an_unknown_orchestrator_model_is_refused() {
    let store = Store::new();
    let why = refusal(&store, |ctx| {
        create_epic(
            ctx,
            Epic {
                title: "E".into(),
                orchestrator_model: UNKNOWN.into(),
                ..blank_epic()
            },
        )
    });
    assert_eq!(
        why,
        "epic 00000000-0000-0000-0000-000000000000: unknown orchestrator_model 'gpt-9' (valid: haiku, sonnet, opus, fable, gpt-6.3-astra, gpt-6.2-astra)"
    );
    assert_eq!(store.db().epics().iter().count(), 0);
}

// obligation: rule-success.OrchestratorModelIsAKnownAlias
#[test]
fn an_epic_orchestrator_accepts_astra_on_create_and_patch() {
    let store = Store::new();
    store.call("alice", |ctx| create_epic(ctx, Epic {
        title: "E".into(),
        orchestrator_model: "gpt-6.3-astra".into(),
        ..blank_epic()
    })).unwrap();
    let epic = store.create_epic("alice", "E2");
    store.call("alice", |ctx| update_epic(ctx, epic, EpicPatch {
        orchestrator_model: Some("gpt-6.2-astra".into()),
        ..EpicPatch::default()
    })).unwrap();
    assert_eq!(store.epic(epic).orchestrator_model, "gpt-6.2-astra");
}

// obligation: rule-failure.OrchestratorModelIsAKnownAlias.1
#[test]
fn an_epic_patch_to_an_unknown_orchestrator_model_is_refused() {
    let store = Store::new();
    let epic = store.create_epic("alice", "E");
    let unknown = EpicPatch {
        orchestrator_model: Some(UNKNOWN.into()),
        ..EpicPatch::default()
    };
    type EpicWrite = fn(&spacetimedb::ReducerContext, u128, EpicPatch) -> Result<(), String>;
    for write in [update_epic as EpicWrite, patch_epic] {
        let why = refusal(&store, |ctx| write(ctx, epic, unknown.clone()));
        assert!(why.contains("unknown orchestrator_model"), "{why}");
    }
    assert_eq!(store.epic(epic).orchestrator_model, "");
    store
        .call("alice", |ctx| {
            update_epic(
                ctx,
                epic,
                EpicPatch {
                    orchestrator_model: Some("sonnet".into()),
                    ..EpicPatch::default()
                },
            )
        })
        .expect("a known alias");
    assert_eq!(store.epic(epic).orchestrator_model, "sonnet");
}

#[test]
fn an_epic_stored_with_an_unknown_orchestrator_model_stays_writable() {
    let store = Store::new();
    let epic = store.create_epic("alice", "E");
    store
        .call("root", |ctx| {
            let row = ctx.db.epics().id().find(epic).expect("epic");
            ctx.db.epics().id().update(Epic {
                orchestrator_model: UNKNOWN.into(),
                ..row
            });
            Ok(())
        })
        .expect("an old row");
    store
        .call("alice", |ctx| {
            update_epic(
                ctx,
                epic,
                EpicPatch {
                    title: Some("renamed".into()),
                    ..EpicPatch::default()
                },
            )
        })
        .expect("an unrelated patch passes");
    assert_eq!(store.epic(epic).title, "renamed");
}

/// A phoenix successor copies its predecessor's model, so a predecessor
/// stored before the rule with an unknown one gets no successor; its close
/// still completes, as for `BaseBranchIsABranchName`.
#[test]
fn a_phoenix_task_with_an_unknown_model_closes_without_a_successor() {
    let store = Store::new();
    let epic = store.create_epic("alice", "E");
    let id = store.create("alice", epic_task("t", epic, "review"));
    store
        .call("root", |ctx| {
            let row = ctx.db.tasks().id().find(id).expect("task");
            ctx.db.tasks().id().update(Task {
                model: UNKNOWN.into(),
                phoenix: true,
                ..row
            });
            Ok(())
        })
        .expect("an old row");
    store
        .call("alice", |ctx| {
            patch_task(ctx, id, status_patch("done"), ACTOR_OPERATOR.into())
        })
        .expect("the close completes");
    assert_eq!(store.task(id).status, "done");
    assert_eq!(store.db().tasks().iter().count(), 1);
}

// obligation: rule-success.DefaultTaskModelIsAKnownAlias
// obligation: rule-failure.DefaultTaskModelIsAKnownAlias.1
#[test]
fn default_task_model_accepts_every_task_alias_and_rejects_unknown_atomically() {
    let store = Store::new();
    let epic = store.create_epic("alice", "E");
    for alias in MODEL_ALIASES.iter().copied().chain([""]) {
        store.call("alice", |ctx| update_epic(ctx, epic, EpicPatch {
            default_task_model: Some(alias.into()),
            ..EpicPatch::default()
        })).unwrap();
        assert_eq!(store.epic(epic).default_task_model, alias);
    }
    let why = refusal(&store, |ctx| patch_epic(ctx, epic, EpicPatch {
        title: Some("changed".into()),
        default_task_model: Some(UNKNOWN.into()),
        ..EpicPatch::default()
    }));
    assert!(why.contains("unknown default_task_model"), "{why}");
    assert_eq!(store.epic(epic).title, "E");
}

// obligation: rule-success.NewTaskCopiesItsEpicModel
// obligation: rule-failure.NewTaskCopiesItsEpicModel.1
// obligation: rule-failure.NewTaskCopiesItsEpicModel.2
// obligation: rule-failure.NewTaskCopiesItsEpicModel.3
#[test]
fn epic_model_is_copied_once_at_creation() {
    let store = Store::new();
    let root = store.create_epic("alice", "Root");
    let child = store.create_sub_epic("alice", root);
    let leaf = store.create_sub_epic("alice", child);
    let set = |id, alias: &str| {
        store.call("alice", |ctx| update_epic(ctx, id, EpicPatch {
            default_task_model: Some(alias.into()),
            ..EpicPatch::default()
        })).unwrap();
    };
    let task = || epic_task("T", leaf, "backlog");
    let before = store.create("alice", task());
    set(root, "gpt-6.3-astra");
    let inherited = store.create_signalled("alice", task());
    assert_eq!(store.task(inherited).model, "gpt-6.3-astra");
    set(child, "sonnet");
    let closer = store.create("alice", task());
    assert_eq!(store.task(closer).model, "sonnet");
    set(leaf, "haiku");
    let local = store.create("alice", task());
    assert_eq!(store.task(local).model, "haiku");
    let own = store.create("alice", Task { model: "opus".into(), ..task() });
    assert_eq!(store.task(own).model, "opus");
    set(root, "fable");
    store.call("alice", |ctx| set_task_epic(ctx, inherited, root, String::new(), ACTOR_OPERATOR.into())).unwrap();
    assert_eq!(store.task(inherited).model, "gpt-6.3-astra");
    assert_eq!(store.task(before).model, "");
    store.call("alice", |ctx| patch_task(ctx, local, TaskPatch {
        model: Some(String::new()),
        ..TaskPatch::default()
    }, ACTOR_OPERATOR.into())).unwrap();
    assert_eq!(store.task(local).model, "");
    let restored = crate::common::fixture_uuid(401);
    store.call_as_scheduler(|ctx| seed_tasks(ctx, vec![Task { id: restored, ..task() }])).unwrap();
    assert_eq!(store.task(restored).model, "");
}
