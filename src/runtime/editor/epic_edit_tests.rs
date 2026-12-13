use super::*;
use crate::process::{MockProcessRunner, ProcessRunner};
use crate::store::{EpicCrud, EpicRead, PollOwnershipStore, Store, MEMORY_HOST_ID};
use std::sync::Arc;
use tokio::sync::mpsc;

async fn runtime_and_app() -> (Arc<Store>, TuiRuntime, App) {
    let db = Arc::new(Store::open_in_memory().unwrap());
    let (tx, _rx) = mpsc::unbounded_channel();
    let runner: Arc<dyn ProcessRunner> = Arc::new(MockProcessRunner::new(vec![]));
    let rt = crate::runtime::tests::make_runtime(db.clone(), tx, runner).await;
    let app = App::new(vec![]);
    (db, rt, app)
}

fn saved(title: &str, interval: &str) -> EditorOutcome {
    EditorOutcome::Saved(format!(
            "--- TITLE ---\n{title}\n--- DESCRIPTION ---\n\n--- FEED_COMMAND ---\ntrue\n--- FEED_INTERVAL_SECS ---\n{interval}\n"
        ))
}

/// A sub-floor interval parses cleanly — the grammar only checks spelling —
/// and is then refused by the service. The refusal must not be followed by
/// the optimistic local update: reporting an error while rendering the
/// refused value tells the user the save failed against evidence it
/// succeeded, and only self-corrects on the next DB refresh.
/// (epics.allium: EditEpic)
#[tokio::test]
async fn a_refused_epic_edit_emits_no_edited_message_and_writes_nothing() {
    let (db, rt, mut app) = runtime_and_app().await;
    let epic = db.create_epic("Original", "", None).await.unwrap();

    let commands = rt
        .finalize_epic_edit(&mut app, epic.clone(), None, saved("Renamed", "10"))
        .await;

    assert!(
        commands.is_empty(),
        "a refused edit must not emit the Edited message, got {commands:?}"
    );
    assert!(
        app.error_popup()
            .is_some_and(|m| m.contains("feed_interval_secs")),
        "the user must be told which field was refused, got {:?}",
        app.error_popup()
    );

    let after = db.get_epic(epic.id).await.unwrap().unwrap();
    assert_eq!(
        after.title, "Original",
        "the title must not survive a refused edit"
    );
    assert_eq!(after.feed_interval_secs, None);
}

/// The accepting half, so the guard above cannot pass by refusing
/// everything.
#[tokio::test]
async fn an_epic_edit_at_the_floor_is_applied() {
    let (db, rt, mut app) = runtime_and_app().await;
    let epic = db.create_epic("Original", "", None).await.unwrap();

    rt.finalize_epic_edit(&mut app, epic.clone(), None, saved("Renamed", "60"))
        .await;

    let after = db.get_epic(epic.id).await.unwrap().unwrap();
    assert_eq!(after.title, "Renamed");
    assert_eq!(
        after.feed_interval_secs,
        Some(crate::models::MIN_FEED_INTERVAL_SECS)
    );
}

/// `epics.allium: EditEpic`, `feeds.allium: OverrideFeedOwner`: changing
/// `feed_command` while a DIFFERENT host holds this epic's `core/PollOwner`
/// claim takes the claim over without asking, and the edit applies.
#[tokio::test]
async fn changing_feed_command_against_a_foreign_owner_takes_the_claim_over() {
    let db = Arc::new(Store::open_in_memory().unwrap());
    let epic = db.create_epic("Original", "", None).await.unwrap();
    let runner: Arc<dyn ProcessRunner> = Arc::new(MockProcessRunner::new(vec![]));
    let (tx, _rx) = mpsc::unbounded_channel();
    db.claim_poll_owner(crate::models::PollScopeId::Epic(epic.id))
        .await
        .unwrap();
    let rt = super::tests::editor_runtime_on_host(db.clone(), runner, tx, "this-host");
    let mut app = App::new(vec![]);
    app.update(Message::Epic(crate::tui::messages::EpicMessage::Refresh(
        vec![epic.clone()],
    )));

    rt.finalize_epic_edit(&mut app, epic.clone(), None, saved("Renamed", "60"))
        .await;

    assert_eq!(
        db.get_epic(epic.id).await.unwrap().unwrap().title,
        "Renamed",
        "the edit itself must apply"
    );
    assert_eq!(*app.input_mode(), crate::tui::InputMode::Normal);
    assert_eq!(
        app.status_message(),
        Some("Feed-poll ownership for epic Renamed reassigned to this host.")
    );
}

/// No take-over when this host already owns the claim.
#[tokio::test]
async fn changing_feed_command_when_this_host_already_owns_it_takes_nothing_over() {
    let db = Arc::new(Store::open_in_memory().unwrap());
    let epic = db.create_epic("Original", "", None).await.unwrap();
    let runner: Arc<dyn ProcessRunner> = Arc::new(MockProcessRunner::new(vec![]));
    let (tx, _rx) = mpsc::unbounded_channel();
    db.claim_poll_owner(crate::models::PollScopeId::Epic(epic.id))
        .await
        .unwrap();
    let rt = super::tests::editor_runtime_on_host(db.clone(), runner, tx, MEMORY_HOST_ID);
    let mut app = App::new(vec![]);

    rt.finalize_epic_edit(&mut app, epic.clone(), None, saved("Renamed", "60"))
        .await;

    assert_eq!(*app.input_mode(), crate::tui::InputMode::Normal);
    assert!(!app
        .status_message()
        .unwrap_or_default()
        .contains("reassigned"));
}

/// No prompt when the edit resubmits the SAME `feed_command` the epic
/// already had — the take-over check is keyed on a genuine change, not
/// on every save that happens to touch the FEED_COMMAND section
/// (epics.allium: EditEpic).
#[tokio::test]
async fn resubmitting_the_same_feed_command_takes_nothing_over() {
    let db = Arc::new(Store::open_in_memory().unwrap());
    let epic = db.create_epic("Original", "", None).await.unwrap();
    db.patch_epic(
        epic.id,
        &crate::store::EpicPatch::new().feed_command(Some("true")),
    )
    .await
    .unwrap();
    let epic = db.get_epic(epic.id).await.unwrap().unwrap();
    let runner: Arc<dyn ProcessRunner> = Arc::new(MockProcessRunner::new(vec![]));
    let (tx, _rx) = mpsc::unbounded_channel();
    db.claim_poll_owner(crate::models::PollScopeId::Epic(epic.id))
        .await
        .unwrap();
    let rt = super::tests::editor_runtime_on_host(db.clone(), runner, tx, "this-host");
    let mut app = App::new(vec![]);

    // Same FEED_COMMAND value the epic already carries — only the title
    // is genuinely new.
    rt.finalize_epic_edit(&mut app, epic.clone(), None, saved("Renamed", "60"))
        .await;

    assert_eq!(*app.input_mode(), crate::tui::InputMode::Normal);
    assert!(!app
        .status_message()
        .unwrap_or_default()
        .contains("reassigned"));
}

/// An empty FEED_COMMAND section CLEARS the value (epics.allium:
/// EditEpic) rather than leaving it — that also must not offer a
/// take-over, since the new value is absent, not conflicting.
#[tokio::test]
async fn clearing_feed_command_takes_nothing_over() {
    let db = Arc::new(Store::open_in_memory().unwrap());
    let epic = db.create_epic("Original", "", None).await.unwrap();
    db.patch_epic(
        epic.id,
        &crate::store::EpicPatch::new().feed_command(Some("true")),
    )
    .await
    .unwrap();
    let epic = db.get_epic(epic.id).await.unwrap().unwrap();
    let runner: Arc<dyn ProcessRunner> = Arc::new(MockProcessRunner::new(vec![]));
    let (tx, _rx) = mpsc::unbounded_channel();
    db.claim_poll_owner(crate::models::PollScopeId::Epic(epic.id))
        .await
        .unwrap();
    let rt = super::tests::editor_runtime_on_host(db.clone(), runner, tx, "this-host");
    let mut app = App::new(vec![]);

    let outcome = EditorOutcome::Saved(
        "--- TITLE ---\nRenamed\n--- DESCRIPTION ---\n\n--- FEED_COMMAND ---\n\n\
             --- FEED_INTERVAL_SECS ---\n60\n"
            .to_string(),
    );
    rt.finalize_epic_edit(&mut app, epic.clone(), None, outcome)
        .await;

    assert_eq!(
        db.get_epic(epic.id).await.unwrap().unwrap().feed_command,
        None,
        "an empty FEED_COMMAND section must clear the value"
    );
    assert_eq!(*app.input_mode(), crate::tui::InputMode::Normal);
    assert!(!app
        .status_message()
        .unwrap_or_default()
        .contains("reassigned"));
}

/// W3: the snapshot is taken when the editor opens. A save that changes only
/// the description must not write the snapshot's title back over a rename
/// made while the editor was open.
#[tokio::test]
async fn an_epic_edit_writes_only_the_fields_the_user_changed() {
    let (db, rt, mut app) = runtime_and_app().await;
    let snapshot = db.create_epic("Original", "", None).await.unwrap();
    rt.epic_svc
        .update_epic(UpdateEpicParams {
            title: Some("Renamed meanwhile".into()),
            ..UpdateEpicParams::for_epic(snapshot.id)
        })
        .await
        .unwrap();

    let text = "--- TITLE ---\nOriginal\n--- DESCRIPTION ---\nNew desc\n\
                --- FEED_COMMAND ---\n\n--- FEED_INTERVAL_SECS ---\n\n";
    rt.finalize_epic_edit(
        &mut app,
        snapshot.clone(),
        None,
        EditorOutcome::Saved(text.into()),
    )
    .await;

    let after = db.get_epic(snapshot.id).await.unwrap().unwrap();
    assert_eq!(after.description, "New desc");
    assert_eq!(after.title, "Renamed meanwhile", "title was reverted");
}

/// A save with any parse error writes nothing and keeps its text
/// (tasks.allium: EditorParseErrorsRefuseTheSave).
#[tokio::test]
async fn an_epic_save_with_any_parse_error_writes_nothing() {
    let cases = [
        ("FEED_INTERVAL_SECS", "sideways"),
        ("GROUP_BY_REPO", "maybe"),
        ("ORCHESTRATOR", "perhaps"),
        ("START_RULE", "whenever"),
        ("MAX_PARALLEL", "lots"),
        ("ORCHESTRATOR_MODEL", "opuss"),
    ];
    for (section, value) in cases {
        let (db, rt, mut app) = runtime_and_app().await;
        let epic = db.create_epic("Original", "", None).await.unwrap();
        let text = epic_text_with(&epic, section, value);

        rt.finalize_epic_edit(
            &mut app,
            epic.clone(),
            None,
            EditorOutcome::Saved(text.clone()),
        )
        .await;

        let after = db.get_epic(epic.id).await.unwrap().unwrap();
        assert_eq!(after.title, "Original", "{section}: the save was applied");
        let shown = app.error_popup().unwrap_or_default().to_string();
        assert!(
            shown.contains("not saved") && shown.contains(section),
            "{section}: the refusal names the section, got {shown:?}"
        );
        let (_, _, content) = rt.editor_opening(EditKind::EpicEdit(Box::new(epic.clone()), None));
        assert_eq!(content, text, "{section}: the text was not kept");
    }
}

fn epic_text_with(epic: &models::Epic, section: &str, value: &str) -> String {
    let text = crate::editor::format_epic_for_editor(epic, None)
        .replace("--- TITLE ---\nOriginal\n", "--- TITLE ---\nRenamed\n");
    super::tests::task_text_with_on(&text, section, value)
}

/// An accepted save changes only the sent fields on the board's current row,
/// never pastes the opened snapshot over newer data (epics.allium: EditEpic).
#[tokio::test]
async fn an_accepted_epic_edit_keeps_newer_board_data_it_did_not_send() {
    let (db, rt, mut app) = runtime_and_app().await;
    let opened = db.create_epic("Original", "", None).await.unwrap();
    // While the editor was open, the store moved the epic to review.
    let mut current = opened.clone();
    current.status = crate::models::TaskStatus::Review;
    app.update(Message::Epic(crate::tui::messages::EpicMessage::Refresh(
        vec![current],
    )));

    let outcome = EditorOutcome::Saved(
        "--- TITLE ---\nOriginal\n--- DESCRIPTION ---\nnew words\n--- FEED_COMMAND ---\n\n\
         --- FEED_INTERVAL_SECS ---\n\n"
            .to_string(),
    );
    rt.finalize_epic_edit(&mut app, opened.clone(), None, outcome)
        .await;

    let shown = app
        .epics()
        .iter()
        .find(|e| e.id == opened.id)
        .expect("the epic is on the board");
    assert_eq!(shown.description, "new words", "the sent field shows");
    assert_eq!(
        shown.status,
        crate::models::TaskStatus::Review,
        "the newer status stays"
    );
}

fn saved_with_switch(title: &str, on: &str, rule: &str, limit: &str) -> EditorOutcome {
    EditorOutcome::Saved(format!(
        "--- TITLE ---\n{title}\n--- DESCRIPTION ---\n\n--- FEED_COMMAND ---\n\n--- FEED_INTERVAL_SECS ---\n\n--- ORCHESTRATOR ---\n{on}\n--- START_RULE ---\n{rule}\n--- MAX_PARALLEL ---\n{limit}\n"
    ))
}

/// epics.allium: EditEpic, "The orchestrator section": on from off.
#[tokio::test]
async fn the_edit_form_switches_an_orchestrator_on_with_its_settings() {
    let (db, rt, mut app) = runtime_and_app().await;
    let epic = db.create_epic("E", "", None).await.unwrap();

    rt.finalize_epic_edit(
        &mut app,
        epic.clone(),
        None,
        saved_with_switch("E", "on", "everything", "2"),
    )
    .await;

    let on = db
        .epic_orchestration(epic.id)
        .await
        .unwrap()
        .expect("switched on");
    assert_eq!(on.start_rule, crate::models::StartRule::Everything);
    assert_eq!(on.max_parallel, Some(2));
}

/// Off from on, and an emptied limit on an epic that stays on.
#[tokio::test]
async fn the_edit_form_resets_the_limit_and_switches_off() {
    let (db, rt, mut app) = runtime_and_app().await;
    let epic = db.create_epic("E", "", None).await.unwrap();
    db.switch_orchestrator_on(epic.id, None, Some(2))
        .await
        .unwrap();
    let opened = db.epic_orchestration(epic.id).await.unwrap();

    rt.finalize_epic_edit(
        &mut app,
        epic.clone(),
        opened.clone(),
        saved_with_switch("E", "on", "marked_only", ""),
    )
    .await;
    assert_eq!(
        db.epic_orchestration(epic.id)
            .await
            .unwrap()
            .unwrap()
            .max_parallel,
        None
    );

    let opened = db.epic_orchestration(epic.id).await.unwrap();
    rt.finalize_epic_edit(
        &mut app,
        epic.clone(),
        opened,
        saved_with_switch("E", "off", "marked_only", ""),
    )
    .await;
    assert!(db.epic_orchestration(epic.id).await.unwrap().is_none());
}

/// A refused switch refuses the whole save (epics.allium:
/// EditEpicIsOneTransaction).
#[tokio::test]
async fn a_refused_switch_refuses_the_rest_of_the_edit() {
    let (db, rt, mut app) = runtime_and_app().await;
    let above = db.create_epic("Above", "", None).await.unwrap();
    db.switch_orchestrator_on(above.id, None, None)
        .await
        .unwrap();
    let epic = db.create_epic("E", "", Some(above.id)).await.unwrap();

    rt.finalize_epic_edit(
        &mut app,
        epic.clone(),
        None,
        saved_with_switch("Renamed", "on", "marked_only", ""),
    )
    .await;

    assert_eq!(db.get_epic(epic.id).await.unwrap().unwrap().title, "E");
    assert!(db.epic_orchestration(epic.id).await.unwrap().is_none());
    assert!(
        app.error_popup()
            .is_some_and(|m| m.contains("above this one has an orchestrator")),
        "{:?}",
        app.error_popup()
    );
}

/// A switch refused after a grouping that would move tasks leaves the
/// grouping, the tasks and the fields as they were.
#[tokio::test]
async fn a_refused_switch_undoes_the_grouping_of_the_same_save() {
    let (db, rt, mut app) = runtime_and_app().await;
    let above = db.create_epic("Above", "", None).await.unwrap();
    db.switch_orchestrator_on(above.id, None, None)
        .await
        .unwrap();
    let epic = db.create_epic("E", "", Some(above.id)).await.unwrap();
    task_on(&db, epic.id, "/x/alpha").await;
    let text = "--- TITLE ---\nRenamed\n--- DESCRIPTION ---\n\n--- FEED_COMMAND ---\n\n\
                --- FEED_INTERVAL_SECS ---\n\n--- GROUP_BY_REPO ---\non\n\
                --- ORCHESTRATOR ---\non\n--- START_RULE ---\nmarked_only\n\
                --- MAX_PARALLEL ---\n\n";

    rt.finalize_epic_edit(
        &mut app,
        epic.clone(),
        None,
        EditorOutcome::Saved(text.into()),
    )
    .await;

    let after = db.get_epic(epic.id).await.unwrap().unwrap();
    assert_eq!(after.title, "E");
    assert!(!after.group_by_repo);
    assert_eq!(db.list_tasks_for_epic(epic.id).await.len(), 1);
    assert!(db.list_sub_epics(epic.id).await.is_empty());
    assert!(db.epic_orchestration(epic.id).await.unwrap().is_none());
}

// ---- the grouping section (epics.allium: EditEpic, GroupByRepoFromEditor) ----

fn saved_with_group(title: &str, feed_command: &str, interval: &str, group: &str) -> EditorOutcome {
    EditorOutcome::Saved(format!(
        "--- TITLE ---\n{title}\n--- DESCRIPTION ---\n\n--- FEED_COMMAND ---\n{feed_command}\n--- FEED_INTERVAL_SECS ---\n{interval}\n--- GROUP_BY_REPO ---\n{group}\n"
    ))
}

/// Puts `epic` on the board as the store holds it.
async fn on_board(db: &Store, app: &mut App, epic: crate::models::EpicId) {
    let stored = db.get_epic(epic).await.unwrap().unwrap();
    app.update(Message::Epic(crate::tui::messages::EpicMessage::Refresh(
        vec![stored],
    )));
}

fn shown_group(app: &App, epic: crate::models::EpicId) -> bool {
    app.epics()
        .iter()
        .find(|e| e.id == epic)
        .expect("the epic is on the board")
        .group_by_repo
}

async fn task_on(db: &Store, epic: crate::models::EpicId, repo: &str) {
    use crate::store::{CreateTaskRequest, TaskCrud};
    db.create_task(
        CreateTaskRequest {
            epic_id: Some(epic),
            ..CreateTaskRequest::fixture("task", repo)
        },
        &crate::models::ChangeActor::Operator,
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn grouping_on_moves_a_non_feed_epics_tasks_into_repo_sub_epics() {
    let (db, rt, mut app) = runtime_and_app().await;
    let epic = db.create_epic("Root", "", None).await.unwrap();
    task_on(&db, epic.id, "/x/alpha").await;
    on_board(&db, &mut app, epic.id).await;

    rt.finalize_epic_edit(
        &mut app,
        epic.clone(),
        None,
        saved_with_group("Root", "", "", "on"),
    )
    .await;

    assert!(db.get_epic(epic.id).await.unwrap().unwrap().group_by_repo);
    assert!(db.list_tasks_for_epic(epic.id).await.is_empty());
    assert_eq!(db.list_sub_epics(epic.id).await.len(), 1);
    assert!(
        shown_group(&app, epic.id),
        "the header shows the stored flag"
    );
    assert!(app.error_popup().is_none(), "{:?}", app.error_popup());
}

#[tokio::test]
async fn grouping_off_pulls_the_tasks_back_to_the_epic() {
    let (db, rt, mut app) = runtime_and_app().await;
    let epic = db.create_epic("Root", "", None).await.unwrap();
    task_on(&db, epic.id, "/x/alpha").await;
    rt.finalize_epic_edit(
        &mut app,
        epic.clone(),
        None,
        saved_with_group("Root", "", "", "on"),
    )
    .await;
    let grouped = db.get_epic(epic.id).await.unwrap().unwrap();

    rt.finalize_epic_edit(
        &mut app,
        grouped,
        None,
        saved_with_group("Root", "", "", "off"),
    )
    .await;

    assert!(!db.get_epic(epic.id).await.unwrap().unwrap().group_by_repo);
    assert_eq!(db.list_tasks_for_epic(epic.id).await.len(), 1);
}

#[tokio::test]
async fn an_empty_or_unparseable_grouping_section_leaves_the_flag() {
    let (db, rt, mut app) = runtime_and_app().await;
    let epic = db.create_epic("Root", "", None).await.unwrap();
    db.patch_epic(epic.id, &crate::store::EpicPatch::new().group_by_repo(true))
        .await
        .unwrap();
    let opened = db.get_epic(epic.id).await.unwrap().unwrap();

    rt.finalize_epic_edit(
        &mut app,
        opened.clone(),
        None,
        saved_with_group("Root", "", "", ""),
    )
    .await;
    assert!(db.get_epic(epic.id).await.unwrap().unwrap().group_by_repo);

    rt.finalize_epic_edit(
        &mut app,
        opened,
        None,
        saved_with_group("Renamed", "", "", "of"),
    )
    .await;
    let after = db.get_epic(epic.id).await.unwrap().unwrap();
    assert!(after.group_by_repo, "a typo must not turn grouping off");
    assert_eq!(after.title, "Root", "a typo refuses the whole save");
    assert!(
        app.error_popup()
            .is_some_and(|m| m.contains("GROUP_BY_REPO")),
        "got {:?}",
        app.error_popup()
    );
}

/// The reachable refusal: grouping an append-only epic. It is reported, it
/// refuses the other fields with it, and the header never shows the refused
/// value.
#[tokio::test]
async fn a_refused_grouping_leaves_the_epic_fields_unchanged() {
    let (db, rt, mut app) = runtime_and_app().await;
    let epic = db.create_epic("Log", "", None).await.unwrap();
    db.patch_epic(
        epic.id,
        &crate::store::EpicPatch::new().feed_append_only(true),
    )
    .await
    .unwrap();
    let opened = db.get_epic(epic.id).await.unwrap().unwrap();
    let opened_again = opened.clone();
    on_board(&db, &mut app, epic.id).await;

    rt.finalize_epic_edit(
        &mut app,
        opened,
        None,
        saved_with_group("Renamed", "", "", "on"),
    )
    .await;

    let after = db.get_epic(epic.id).await.unwrap().unwrap();
    assert_eq!(after.title, "Log");
    let (_, _, content) =
        rt.editor_opening(EditKind::EpicEdit(Box::new(opened_again.clone()), None));
    assert!(
        content.contains("Renamed"),
        "the typed title is kept, got {content:?}"
    );
    assert!(!after.group_by_repo);
    assert!(!shown_group(&app, epic.id));
    assert!(
        app.error_popup()
            .is_some_and(|m| m.contains("updating epic")),
        "{:?}",
        app.error_popup()
    );
}

/// A save whose fields write is refused sends no grouping write.
#[tokio::test]
async fn a_refused_edit_sends_no_grouping_write() {
    let (db, rt, mut app) = runtime_and_app().await;
    let epic = db.create_epic("Root", "", None).await.unwrap();

    rt.finalize_epic_edit(
        &mut app,
        epic.clone(),
        None,
        saved_with_group("Root", "true", "10", "on"),
    )
    .await;

    assert!(!db.get_epic(epic.id).await.unwrap().unwrap().group_by_repo);
}

/// The grouping write follows the fields write, so a feed command set in the
/// same save makes the epic a feed epic first and no task migration runs.
#[tokio::test]
async fn grouping_set_with_a_new_feed_command_moves_no_task() {
    let (db, rt, mut app) = runtime_and_app().await;
    let epic = db.create_epic("Root", "", None).await.unwrap();
    task_on(&db, epic.id, "/x/alpha").await;

    rt.finalize_epic_edit(
        &mut app,
        epic.clone(),
        None,
        saved_with_group("Root", "true", "", "on"),
    )
    .await;

    let after = db.get_epic(epic.id).await.unwrap().unwrap();
    assert!(after.group_by_repo);
    assert_eq!(after.feed_command.as_deref(), Some("true"));
    assert_eq!(db.list_tasks_for_epic(epic.id).await.len(), 1);
    assert!(db.list_sub_epics(epic.id).await.is_empty());
}

fn saved_with_model(model: &str) -> EditorOutcome {
    EditorOutcome::Saved(format!(
        "--- TITLE ---\nE\n--- DESCRIPTION ---\n\n--- FEED_COMMAND ---\n\n--- FEED_INTERVAL_SECS ---\n\n--- ORCHESTRATOR ---\noff\n--- START_RULE ---\nmarked_only\n--- MAX_PARALLEL ---\n\n--- ORCHESTRATOR_MODEL ---\n{model}\n"
    ))
}

/// epics.allium: EditEpic, "The orchestrator's model": set on an epic that
/// is off, then cleared, each written to the store.
#[tokio::test]
async fn the_edit_form_sets_and_clears_the_orchestrator_model() {
    let (db, rt, mut app) = runtime_and_app().await;
    let epic = db.create_epic("E", "", None).await.unwrap();

    rt.finalize_epic_edit(&mut app, epic.clone(), None, saved_with_model("sonnet"))
        .await;
    let after = db.get_epic(epic.id).await.unwrap().unwrap();
    assert_eq!(
        after.orchestrator_model,
        Some(crate::models::TaskModel::Sonnet)
    );
    assert!(db.epic_orchestration(epic.id).await.unwrap().is_none());

    rt.finalize_epic_edit(&mut app, after, None, saved_with_model(""))
        .await;
    assert_eq!(
        db.get_epic(epic.id)
            .await
            .unwrap()
            .unwrap()
            .orchestrator_model,
        None
    );
}
