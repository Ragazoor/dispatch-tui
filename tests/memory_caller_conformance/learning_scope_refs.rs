//! Task #99287: the learning `scope_ref` refusals, the embedding repair
//! write, the re-scope of a deleted epic's learnings and the refusal order of a
//! package link, on the real module and on the twin.
//! (`learnings.allium: RecordLearningViaMcp`, `ReScopeLearningsOnEpicDelete`.)

use super::move_paths::{make_epic, refusal_of as refusal, Pair, World};
use super::*;

/// One learning, with the same id on both sides.
async fn learning_both(p: &Pair<'_>, row: bindings::Learning) -> LearningId {
    let id = p.real.create_learning(row.clone()).await.unwrap();
    p.wait(|r| r.learning(id).is_some()).await;
    p.mem.align_next_learning_id(id.0);
    assert_eq!(p.mem.create_learning(row).await.unwrap(), id);
    id
}

#[test]
fn learning_scope_refs_and_package_links_match_the_module() {
    if !spacetime_available_or_skip() {
        return;
    }
    let instance = Instance::published("memory-caller-learning-scope-refs");

    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    runtime.block_on(async move {
        let world = World::start(instance).await;
        let p = world.pair();

        // -- a blank repo ref, and an epic ref that names no epic ---------------
        for (scope, scope_ref) in [
            ("repo", ""),
            ("repo", "  "),
            ("epic", "9999"),
            ("epic", "abc"),
        ] {
            let row = bindings::Learning {
                scope: scope.into(),
                scope_ref: Some(scope_ref.into()),
                ..blank_learning()
            };
            let real = p.real.create_learning(row.clone()).await;
            // allow-unaligned-create: both must refuse, so neither makes an id
            let mem = p.mem.create_learning(row).await;
            match (real, mem) {
                (Err(r), Err(m)) => assert_eq!(
                    r.to_string(),
                    m.to_string(),
                    "{scope} {scope_ref:?}: the two refusals differ"
                ),
                other => panic!("{scope} {scope_ref:?}: both must refuse, got {other:?}"),
            }
        }

        // -- the embedding repair write leaves updated_at -----------------------
        let user = learning_both(&p, blank_learning()).await;
        let stamp = p.rows_real.learning(user).unwrap().updated_at;
        assert_eq!(p.rows_mem.learning(user).unwrap().updated_at, stamp);
        let embed = || bindings::LearningPatch {
            status: None,
            summary: None,
            embedding: Some(Some(vec![1, 2, 3, 4])),
        };
        p.real
            .patch_learning(user, embed())
            .await
            .unwrap()
            .applied()
            .unwrap();
        p.wait(|r| r.learnings_missing_embedding().iter().all(|l| l.id != user))
            .await;
        p.mem
            .patch_learning(user, embed())
            .await
            .unwrap()
            .applied()
            .unwrap();
        assert_eq!(
            p.rows_real.learning(user).unwrap().updated_at,
            stamp,
            "module"
        );
        assert_eq!(p.rows_mem.learning(user).unwrap().updated_at, stamp, "twin");

        // -- the sorted mark: its refusals, and it leaves updated_at -------------
        for ids in [vec![], vec![user, LearningId(99_999)]] {
            let real = p.real.mark_learnings_sorted(ids.clone()).await.unwrap();
            let mem = p.mem.mark_learnings_sorted(ids.clone()).await.unwrap();
            assert_eq!(refusal(real), refusal(mem), "{ids:?}");
        }
        p.real
            .mark_learnings_sorted(vec![user])
            .await
            .unwrap()
            .applied()
            .unwrap();
        p.wait(|r| r.learning(user).is_some_and(|l| l.sorted_at.is_some()))
            .await;
        p.mem
            .mark_learnings_sorted(vec![user])
            .await
            .unwrap()
            .applied()
            .unwrap();
        for (side, rows) in [("module", &p.rows_real), ("twin", &p.rows_mem)] {
            let l = rows.learning(user).unwrap();
            assert!(l.sorted_at.is_some(), "{side}");
            assert_eq!(l.updated_at, stamp, "{side}");
        }

        // -- a repo-group sub-epic deleted by hand moves its learnings up -------
        let root = p.epic(true).await;
        let in_root = bindings::Task {
            repo_path: "/x/alpha".into(),
            created_by: p.identity.clone(),
            ..blank_task_in_epic(root)
        };
        let task = p
            .real
            .create_task(in_root.clone(), "operator".to_string())
            .await
            .unwrap();
        p.wait(|r| r.task(task).is_some()).await;
        // The create routes the task into a repo-group sub-epic it makes, so
        // the twin's next epic id is aligned to that one too.
        let sub = p.rows_real.task(task).unwrap().epic_id.unwrap();
        p.mem.align_next_task_id(task.0);
        p.mem.align_next_epic_id(sub.0);
        assert_eq!(
            p.mem
                .create_task(in_root, "operator".to_string())
                .await
                .unwrap(),
            task
        );
        assert_eq!(p.rows_mem.task(task).unwrap().epic_id, Some(sub));
        let done = || bindings::TaskPatch {
            status: Some("done".into()),
            ..blank_task_patch()
        };
        p.real
            .patch_task(task, done(), "operator".to_string())
            .await
            .unwrap()
            .applied()
            .unwrap();
        p.wait(|r| {
            r.task(task)
                .is_some_and(|t| t.status == dispatch_tui::models::TaskStatus::Done)
        })
        .await;
        p.mem
            .patch_task(task, done(), "operator".to_string())
            .await
            .unwrap()
            .applied()
            .unwrap();
        let scoped = learning_both(
            &p,
            bindings::Learning {
                scope: "epic".into(),
                scope_ref: Some(sub.to_string()),
                ..blank_learning()
            },
        )
        .await;
        p.real
            .delete_epic(
                sub,
                vec![bindings::DeleteTarget {
                    repo_path: "/x/alpha".into(),
                    ..delete_target(task)
                }],
            )
            .await
            .unwrap()
            .applied()
            .unwrap();
        let root_ref = EpicId(root).to_string();
        p.wait(|r| {
            r.learning(scoped)
                .is_some_and(|l| l.scope_ref.as_deref() == Some(root_ref.as_str()))
        })
        .await;
        p.mem
            .delete_epic(
                sub,
                vec![bindings::DeleteTarget {
                    repo_path: "/x/alpha".into(),
                    ..delete_target(task)
                }],
            )
            .await
            .unwrap()
            .applied()
            .unwrap();
        assert!(p.rows_mem.epic(sub).is_none());
        assert_eq!(
            p.rows_real.learning(scoped).map(|l| learning_shape(&l)),
            p.rows_mem.learning(scoped).map(|l| learning_shape(&l)),
            "the re-scoped learning"
        );

        // -- a hand-made epic's learnings move up; a root's are archived --------
        let top = p.epic(false).await;
        let sub = make_epic(
            &p,
            bindings::Epic {
                parent_epic_id: top,
                ..blank_epic()
            },
        )
        .await;
        let on_sub = learning_both(
            &p,
            bindings::Learning {
                scope: "epic".into(),
                scope_ref: Some(EpicId(sub).to_string()),
                ..blank_learning()
            },
        )
        .await;
        p.real
            .delete_epic(EpicId(sub), vec![])
            .await
            .unwrap()
            .applied()
            .unwrap();
        let top_ref = EpicId(top).to_string();
        p.wait(|r| {
            r.learning(on_sub)
                .is_some_and(|l| l.scope_ref.as_deref() == Some(top_ref.as_str()))
        })
        .await;
        p.mem
            .delete_epic(EpicId(sub), vec![])
            .await
            .unwrap()
            .applied()
            .unwrap();
        assert_eq!(
            p.rows_real.learning(on_sub).map(|l| learning_shape(&l)),
            p.rows_mem.learning(on_sub).map(|l| learning_shape(&l)),
            "the learning moved to the parent"
        );
        p.real
            .delete_epic(EpicId(top), vec![])
            .await
            .unwrap()
            .applied()
            .unwrap();
        p.wait(|r| {
            r.learning(on_sub)
                .is_some_and(|l| l.status == dispatch_tui::models::LearningStatus::Archived)
        })
        .await;
        p.mem
            .delete_epic(EpicId(top), vec![])
            .await
            .unwrap()
            .applied()
            .unwrap();
        assert_eq!(
            p.rows_real.learning(on_sub).map(|l| learning_shape(&l)),
            p.rows_mem.learning(on_sub).map(|l| learning_shape(&l)),
            "the learning archived with its root"
        );

        // -- approving a learning whose epic is gone is refused alike -----------
        // (learnings.allium: ReScopeLearningsOnEpicDelete, Z8)
        let approve = || bindings::LearningPatch {
            status: Some("approved".into()),
            summary: None,
            embedding: None,
        };
        let real = refusal(p.real.patch_learning(on_sub, approve()).await.unwrap());
        let mem = refusal(p.mem.patch_learning(on_sub, approve()).await.unwrap());
        assert_eq!(real, mem);
        assert_eq!(
            real,
            format!("learning {}: epic {} does not exist", on_sub.0, EpicId(top))
        );
        assert_eq!(
            p.rows_mem.learning(on_sub).map(|l| l.status),
            Some(dispatch_tui::models::LearningStatus::Archived)
        );

        // -- a link into a missing package names the package, whatever the item --
        let package_row = bindings::WorkPackage {
            id: 0,
            title: "Plan".into(),
            description: String::new(),
            sort_order: None,
            created_by: p.identity.clone(),
            created_at: "2026-01-01 00:00:00.000".into(),
            updated_at: "2026-01-01 00:00:00.000".into(),
            workspace_id: 0,
            visibility: "public".into(),
        };
        let real_package = p
            .real
            .create_work_package(package_row.clone())
            .await
            .unwrap();
        let mem_package = p.mem.create_work_package(package_row).await.unwrap();
        // Deleted again on both sides: the link below names a missing package.
        p.real
            .delete_work_package(real_package)
            .await
            .unwrap()
            .applied()
            .unwrap();
        p.mem
            .delete_work_package(mem_package)
            .await
            .unwrap()
            .applied()
            .unwrap();
        let missing_task = dispatch_tui::models::WorkPackageItem::Task(TaskId(987_654));
        let sides: [(
            &str,
            &dyn ReducerCaller,
            dispatch_tui::models::WorkPackageId,
        ); 2] = [
            ("module", p.other_real, real_package),
            ("twin", p.other_mem, mem_package),
        ];
        for (side, caller, package) in sides {
            let why = refusal(
                caller
                    .link_work_package_item(package, missing_task)
                    .await
                    .unwrap(),
            );
            assert!(
                why.ends_with(&format!("no work package {package}")),
                "{side}: {why}"
            );
        }

        // -- rating for a task that does not exist: "task N not found" ----------
        let callers: [(&str, &dyn ReducerCaller); 2] = [("module", p.real), ("twin", p.mem)];
        for (side, caller) in callers {
            let why = refusal(
                caller
                    .apply_learning_verdicts(TaskId(999_999), vec![(user, LearningVerdict::Helped)])
                    .await
                    .unwrap(),
            );
            assert!(
                why.ends_with(&format!("task {} not found", TaskId(999_999))),
                "{side}: {why}"
            );
        }
    });
}
