use super::*;

// -- Epics ------------------------------------------------------------------

#[tokio::test]
async fn create_epic_generates_distinct_uuid_v7_keys() {
    let (caller, rows) = caller();
    let id1 = caller.create_epic(blank_epic()).await.unwrap();
    let id2 = caller.create_epic(blank_epic()).await.unwrap();
    assert_ne!(id1, id2);
    for id in [id1, id2] {
        assert_eq!(id.to_string().parse::<EpicId>(), Ok(id));
    }
    assert_eq!(rows.epics().len(), 2);
}

/// `spacetime-seed.allium: StoreRefusesUnknownStatus`, through the module's own
/// `validate_status`: a create with an unknown status writes nothing.
#[tokio::test]
async fn create_epic_refuses_an_unknown_status() {
    let (caller, rows) = caller();
    let why = caller
        .create_epic(bindings::Epic {
            status: "archived".into(),
            ..blank_epic()
        })
        .await
        .unwrap_err();
    assert!(why.to_string().contains("unknown status"), "{why}");
    assert!(rows.epics().is_empty());
}

#[tokio::test]
async fn epic_requires_explicit_completion_and_reopens_with_work() {
    let (caller, rows) = caller();
    let epic_id = caller.create_epic(blank_epic()).await.unwrap();
    let task_id = caller
        .create_task(
            bindings::Task {
                epic_id: epic_id.0,
                owner: String::new(),
                ..blank_task()
            },
            "operator".to_string(),
        )
        .await
        .unwrap();

    caller
        .patch_task(
            task_id,
            bindings::TaskPatch {
                status: Some("done".into()),
                ..blank_task_patch()
            },
            "operator".to_string(),
        )
        .await
        .unwrap();
    let epic = rows.epic(epic_id).unwrap();

    assert_eq!(epic.status, crate::models::TaskStatus::Backlog);
    assert!(epic.completed_at.is_none());
    caller
        .patch_epic(
            epic_id,
            bindings::EpicPatch {
                status: Some("done".into()),
                ..blank_epic_patch()
            },
        )
        .await
        .unwrap();
    let epic = rows.epic(epic_id).unwrap();
    assert_eq!(epic.status, crate::models::TaskStatus::Done);
    let completed_at = epic.completed_at;
    assert!(completed_at.is_some());

    caller
        .patch_task(
            task_id,
            bindings::TaskPatch {
                status: Some("backlog".into()),
                ..blank_task_patch()
            },
            "operator".to_string(),
        )
        .await
        .unwrap();
    let epic = rows.epic(epic_id).unwrap();
    assert_eq!(epic.status, crate::models::TaskStatus::Backlog);
    // `completed_at` records the last completion and does not clear on a
    // regression out of done — `stamps_completion`'s own rule.
    assert_eq!(epic.completed_at, completed_at);
}

#[tokio::test]
async fn set_task_epic_recalculates_both_the_source_and_destination_epic() {
    let (caller, rows) = caller();
    let epic_a = caller.create_epic(blank_epic()).await.unwrap();
    let epic_b = caller.create_epic(blank_epic()).await.unwrap();
    let task_id = caller
        .create_task(
            bindings::Task {
                epic_id: epic_a.0,
                owner: String::new(),
                status: "done".into(),
                ..blank_task()
            },
            "operator".to_string(),
        )
        .await
        .unwrap();
    caller
        .patch_epic(
            epic_a,
            bindings::EpicPatch {
                status: Some("done".into()),
                ..blank_epic_patch()
            },
        )
        .await
        .unwrap();
    assert_eq!(
        rows.epic(epic_a).unwrap().status,
        crate::models::TaskStatus::Done
    );

    caller
        .set_task_epic(task_id, Some(epic_b), String::new(), "operator".to_string())
        .await
        .unwrap();

    // Removing the final child leaves the explicit close in place.
    assert_eq!(
        rows.epic(epic_a).unwrap().status,
        crate::models::TaskStatus::Done
    );
    // epic_b gained a done child and stays open.
    assert_eq!(
        rows.epic(epic_b).unwrap().status,
        crate::models::TaskStatus::Backlog
    );
}

#[tokio::test]
async fn delete_epic_cascades_to_sub_epics_and_their_tasks() {
    let (caller, rows) = caller();
    let parent = caller.create_epic(blank_epic()).await.unwrap();
    let child = caller
        .create_epic(bindings::Epic {
            parent_epic_id: parent.0,
            ..blank_epic()
        })
        .await
        .unwrap();
    let task_id = caller
        .create_task(
            bindings::Task {
                epic_id: child.0,
                owner: String::new(),
                ..blank_task()
            },
            "operator".to_string(),
        )
        .await
        .unwrap();
    // `delete_epic` refuses while any task in the subtree is not `done`
    // (task #4971).
    caller
        .patch_task(
            task_id,
            bindings::TaskPatch {
                status: Some("done".into()),
                ..blank_task_patch()
            },
            "operator".to_string(),
        )
        .await
        .unwrap();

    caller.delete_epic(parent).await.unwrap();

    assert!(rows.epic(parent).is_none());
    assert!(rows.epic(child).is_none());
    assert!(rows.task(task_id).is_none());
}

#[tokio::test]
async fn delete_epic_takes_a_subtree_task_that_is_not_done() {
    let (caller, rows) = caller();
    let parent = caller.create_epic(blank_epic()).await.unwrap();
    let child = caller
        .create_epic(bindings::Epic {
            parent_epic_id: parent.0,
            ..blank_epic()
        })
        .await
        .unwrap();
    let task_id = caller
        .create_task(
            bindings::Task {
                epic_id: child.0,
                owner: String::new(),
                ..blank_task()
            },
            "operator".to_string(),
        )
        .await
        .unwrap();

    let outcome = caller.delete_epic(parent).await.unwrap();

    assert!(outcome.won());
    assert!(rows.epic(parent).is_none());
    assert!(rows.epic(child).is_none());
    assert!(rows.task(task_id).is_none());
}

#[tokio::test]
async fn batch_delete_removes_a_plain_task_and_an_epic_subtree_together() {
    let (caller, rows) = caller();
    let plain_epic = caller.create_epic(blank_epic()).await.unwrap();
    let plain_task = caller
        .create_task(
            bindings::Task {
                epic_id: plain_epic.0,
                owner: String::new(),
                ..blank_task()
            },
            "operator".to_string(),
        )
        .await
        .unwrap();
    caller
        .patch_task(
            plain_task,
            bindings::TaskPatch {
                status: Some("done".into()),
                ..blank_task_patch()
            },
            "operator".to_string(),
        )
        .await
        .unwrap();

    let doomed_epic = caller.create_epic(blank_epic()).await.unwrap();
    let doomed_task = caller
        .create_task(
            bindings::Task {
                epic_id: doomed_epic.0,
                owner: String::new(),
                ..blank_task()
            },
            "operator".to_string(),
        )
        .await
        .unwrap();
    caller
        .patch_task(
            doomed_task,
            bindings::TaskPatch {
                status: Some("done".into()),
                ..blank_task_patch()
            },
            "operator".to_string(),
        )
        .await
        .unwrap();

    let outcome = caller
        .batch_delete(vec![plain_task], vec![doomed_epic])
        .await
        .unwrap();

    assert!(outcome.won());
    assert!(rows.task(plain_task).is_none());
    assert!(rows.epic(doomed_epic).is_none());
    assert!(rows.task(doomed_task).is_none());
    // Untouched: neither selected.
    assert!(rows.epic(plain_epic).is_some());
}

#[tokio::test]
async fn batch_delete_takes_an_epic_whose_task_is_not_done() {
    let (caller, rows) = caller();
    let done_epic = caller.create_epic(blank_epic()).await.unwrap();
    let done_task = caller
        .create_task(
            bindings::Task {
                epic_id: done_epic.0,
                owner: String::new(),
                ..blank_task()
            },
            "operator".to_string(),
        )
        .await
        .unwrap();
    caller
        .patch_task(
            done_task,
            bindings::TaskPatch {
                status: Some("done".into()),
                ..blank_task_patch()
            },
            "operator".to_string(),
        )
        .await
        .unwrap();

    let not_done_epic = caller.create_epic(blank_epic()).await.unwrap();
    let not_done_task = caller
        .create_task(
            bindings::Task {
                epic_id: not_done_epic.0,
                owner: String::new(),
                ..blank_task()
            },
            "operator".to_string(),
        )
        .await
        .unwrap();

    let outcome = caller
        .batch_delete(vec![], vec![done_epic, not_done_epic])
        .await
        .unwrap();

    assert!(outcome.won());
    assert!(rows.epic(done_epic).is_none());
    assert!(rows.task(done_task).is_none());
    assert!(rows.epic(not_done_epic).is_none());
    assert!(rows.task(not_done_task).is_none());
}

#[tokio::test]
async fn patch_epic_applies_the_epic_patch_helper() {
    let (caller, rows) = caller();
    let epic_id = caller.create_epic(blank_epic()).await.unwrap();
    caller
        .patch_epic(
            epic_id,
            bindings::EpicPatch {
                title: Some("renamed".into()),
                ..blank_epic_patch()
            },
        )
        .await
        .unwrap();
    assert_eq!(rows.epic(epic_id).unwrap().title, "renamed");
}

#[tokio::test]
async fn delete_epic_refuses_a_subtree_nested_past_the_depth_cap() {
    let (caller, rows) = caller();
    let root = caller.create_epic(blank_epic()).await.unwrap();
    let mut parent = root;
    for _ in 0..=MAX_EPIC_DEPTH {
        parent = caller
            .create_epic(bindings::Epic {
                parent_epic_id: parent.0,
                ..blank_epic()
            })
            .await
            .unwrap();
    }
    let outcome = caller.delete_epic(root).await.unwrap();
    assert!(
        matches!(&outcome, ReducerOutcome::Refused(why) if why.contains("levels deep")),
        "{outcome:?}"
    );
    assert!(rows.epic(root).is_some(), "nothing is half-deleted");
    assert!(rows.epic(parent).is_some());
}

/// `apply_update_epic` applies the whole patch, and a refused part writes
/// nothing.
#[tokio::test]
async fn update_epic_applies_every_part_or_none() {
    let (caller, rows) = caller();
    let id = caller.create_epic(blank_epic()).await.unwrap();

    let ok = caller
        .update_epic(
            id,
            bindings::EpicPatch {
                title: Some("renamed".into()),
                ..blank_epic_patch()
            },
        )
        .await
        .unwrap();
    assert!(matches!(ok, ReducerOutcome::Applied(_)), "{ok:?}");
    let row = rows.epics().into_iter().find(|e| e.id == id).unwrap();
    assert_eq!(row.title, "renamed");

    let refused = caller
        .update_epic(
            id,
            bindings::EpicPatch {
                title: Some("not applied".into()),
                parent_epic_id: Some(9_999_999),
                ..blank_epic_patch()
            },
        )
        .await
        .unwrap();
    assert!(matches!(refused, ReducerOutcome::Refused(_)), "{refused:?}");
    let row = rows.epics().into_iter().find(|e| e.id == id).unwrap();
    assert_eq!(
        row.title, "renamed",
        "a refused part leaves the title alone"
    );
}

// -- Refusals leave nothing behind (review finding Y3) -----------------------

/// An epic whose parent names an epic that does not exist, as only a store
/// written before the chain checks could hold one.
async fn epic_with_a_dangling_parent(caller: &MemoryReducerCaller, title: &str) -> EpicId {
    let epic = caller
        .create_epic(bindings::Epic {
            title: title.into(),
            ..blank_epic()
        })
        .await
        .unwrap();
    caller.lock().epics.get_mut(&epic.0).unwrap().parent_epic_id = 999;
    epic
}

// obligation: rule-success.NewTaskCopiesItsEpicModel
#[tokio::test]
async fn an_unresolved_epic_model_refuses_creation_without_guessing() {
    let (caller, _) = caller();
    let epic = epic_with_a_dangling_parent(&caller, "E").await;
    let why = caller
        .create_task(
            bindings::Task {
                epic_id: epic.0,
                owner: String::new(),
                ..blank_task()
            },
            "operator".to_string(),
        )
        .await
        .unwrap_err();
    assert!(
        why.to_string().contains("cannot determine task model"),
        "{why}"
    );
    assert!(caller.lock().tasks.is_empty());
}

/// The module refuses a move into review under a broken chain only after it
/// wrote the row, and rolls the write back; the twin must not keep it.
#[tokio::test]
async fn a_review_write_under_a_dangling_parent_is_refused_whole() {
    let (caller, _rows) = caller();
    let epic = epic_with_a_dangling_parent(&caller, "E").await;
    let task = caller
        .create_task(
            bindings::Task {
                // Supply a model so creation does not need the broken chain.
                model: "opus".into(),
                epic_id: epic.0,
                owner: String::new(),
                ..blank_task()
            },
            "operator".to_string(),
        )
        .await
        .unwrap();
    let changes_before = caller.lock().task_changes.len();

    let outcome = caller
        .patch_task(
            task,
            bindings::TaskPatch {
                status: Some("review".into()),
                ..blank_task_patch()
            },
            "operator".to_string(),
        )
        .await
        .unwrap();

    assert!(
        matches!(&outcome, ReducerOutcome::Refused(why) if why.contains(&format!("epic {}", crate::models::EpicId(999)))),
        "{outcome:?}"
    );
    let tables = caller.lock();
    assert_eq!(tables.tasks[&task.0].status, "backlog");
    assert_eq!(tables.task_changes.len(), changes_before);
}
