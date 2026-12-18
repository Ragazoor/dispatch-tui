use super::*;
use crate::models::{EpicBuilder, TaskBuilder, TaskStatus};
use proptest::prelude::*;

// --- resolve_editor ---

#[test]
fn visual_wins_over_editor() {
    assert_eq!(resolve_editor(Some("vim"), Some("nano")), vec!["vim"]);
}

#[test]
fn editor_is_used_when_visual_is_unset() {
    assert_eq!(resolve_editor(None, Some("nano")), vec!["nano"]);
}

#[test]
fn falls_back_to_vi_when_neither_is_set() {
    assert_eq!(resolve_editor(None, None), vec![EDITOR_FALLBACK]);
}

/// An exported-but-empty variable is how a shell spells "unset" in practice
/// (`export EDITOR=`), and an empty argv would be unrunnable.
#[test]
fn an_empty_value_counts_as_unset() {
    assert_eq!(resolve_editor(Some(""), Some("nano")), vec!["nano"]);
    assert_eq!(resolve_editor(Some(""), Some("")), vec![EDITOR_FALLBACK]);
    assert_eq!(resolve_editor(Some("   "), None), vec![EDITOR_FALLBACK]);
}

/// The value is argv, not a shell command: it is split on whitespace and
/// executed directly, so flags in `$EDITOR` work and nothing in it is
/// shell-interpreted.
#[test]
fn a_multi_word_value_splits_into_argv() {
    assert_eq!(resolve_editor(Some("vim -p"), None), vec!["vim", "-p"]);
    assert_eq!(
        resolve_editor(Some("  code   -w  "), None),
        vec!["code", "-w"]
    );
}

/// Whatever the ambient environment says, the resolver's contract holds:
/// callers pass the result straight to tmux, where an empty argv is an
/// error.
#[test]
fn editor_from_env_is_never_empty() {
    assert!(!editor_from_env().is_empty());
}

const FEED_INTERVAL_SLOW_SECS: i64 = 300;
const FEED_INTERVAL_MED_SECS: i64 = 120;
const FEED_INTERVAL_FAST_SECS: i64 = 60;

fn make_epic(title: &str, description: &str) -> Epic {
    EpicBuilder::new(1)
        .title(title)
        .description(description)
        .build()
}

#[test]
fn epic_editor_roundtrip_basic() {
    let epic = make_epic("My Epic", "A description");
    let content = format_epic_for_editor(&epic, None);
    let fields = parse_epic_editor_output(&content);
    assert_eq!(fields.title, "My Epic");
    assert_eq!(fields.description, "A description");
}

#[test]
fn epic_editor_roundtrip_multiline_description() {
    let epic = make_epic("Title", "Line 1\nLine 2\nLine 3");
    let content = format_epic_for_editor(&epic, None);
    let fields = parse_epic_editor_output(&content);
    assert_eq!(fields.description, "Line 1\nLine 2\nLine 3");
}

#[test]
fn epic_editor_roundtrip_colons_in_title() {
    let epic = make_epic("Fix: auth system", "desc");
    let content = format_epic_for_editor(&epic, None);
    let fields = parse_epic_editor_output(&content);
    assert_eq!(fields.title, "Fix: auth system");
}

#[test]
fn epic_editor_unknown_header_is_content() {
    let input = "--- TITLE ---\nHello\n--- UNKNOWN ---\nStuff\n--- DESCRIPTION ---\nmy desc\n";
    let fields = parse_epic_editor_output(input);
    assert_eq!(fields.title, "Hello\n--- UNKNOWN ---\nStuff");
    assert_eq!(fields.description, "my desc");
}

#[test]
fn description_with_header_shaped_line_keeps_the_rest() {
    let input = "--- DESCRIPTION ---\nbefore\n--- Notes ---\nafter\n--- STATUS ---\nstill text\n";
    assert_eq!(
        parse_description_editor_output(input),
        "before\n--- Notes ---\nafter\n--- STATUS ---\nstill text"
    );
}

#[test]
fn task_description_with_unknown_header_keeps_the_rest() {
    let input = "--- TITLE ---\nT\n--- DESCRIPTION ---\nbefore\n--- Notes ---\nafter\n--- STATUS ---\nbacklog\n";
    let fields = parse_editor_content(input);
    assert_eq!(fields.description, "before\n--- Notes ---\nafter");
    assert_eq!(fields.status, Some(crate::models::TaskStatus::Backlog));
}

#[test]
fn a_sections_first_line_keeps_its_indentation() {
    let input = "--- DESCRIPTION ---\n\n    indented\nnext\n\n";
    assert_eq!(parse_description_editor_output(input), "    indented\nnext");
}

#[test]
fn epic_editor_empty_input() {
    let fields = parse_epic_editor_output("");
    assert_eq!(fields.title, "");
    assert_eq!(fields.description, "");
}

fn make_task(
    title: &str,
    description: &str,
    repo_path: &str,
    status: TaskStatus,
    plan: Option<&str>,
) -> Task {
    TaskBuilder::new(1)
        .title(title)
        .description(description)
        .repo_path(repo_path)
        .status(status)
        .plan(plan)
        .build()
}

#[test]
fn editor_roundtrip_basic() {
    let task = make_task(
        "My Task",
        "A description",
        "/repo",
        TaskStatus::Backlog,
        Some("docs/plan.md"),
    );
    let content = format_editor_content(&task);
    let fields = parse_editor_content(&content);
    assert_eq!(fields.title, "My Task");
    assert_eq!(fields.description, "A description");
    assert_eq!(fields.repo_path, "/repo");
    assert_eq!(fields.status, Some(TaskStatus::Backlog));
    assert_eq!(fields.plan, "docs/plan.md");
}

#[test]
fn format_editor_content_maps_each_field_to_its_own_section() {
    // Regression guard for the positional-format fragility: each field
    // must land under its own section header, not a neighbour's. A
    // reordering mistake in the format! call would move a value to the
    // wrong section and this test would catch it directly (without going
    // through parse, which would silently "fix" a swap between
    // same-shaped string fields).
    let mut task = make_task(
        "field-title",
        "field-description",
        "field-repo-path",
        TaskStatus::Running,
        Some("field-plan"),
    );
    task.tag = Some(crate::models::TaskTag::Bug);
    task.base_branch = "field-base-branch".into();
    task.wrap_up_mode = Some(crate::models::WrapUpMode::Pr);
    task.model = Some(crate::models::TaskModel::Haiku);
    task.url = Some(crate::models::TaskUrl::new(
        "field-url",
        crate::models::UrlType::Issue,
    ));

    let content = format_editor_content(&task);
    let sections = parse_sections(&content);

    assert_eq!(
        sections.get("TITLE").map(String::as_str),
        Some("field-title")
    );
    assert_eq!(
        sections.get("DESCRIPTION").map(String::as_str),
        Some("field-description")
    );
    assert_eq!(
        sections.get("REPO_PATH").map(String::as_str),
        Some("field-repo-path")
    );
    assert_eq!(sections.get("STATUS").map(String::as_str), Some("running"));
    assert_eq!(sections.get("PLAN").map(String::as_str), Some("field-plan"));
    assert_eq!(sections.get("TAG").map(String::as_str), Some("bug"));
    assert_eq!(
        sections.get("BASE_BRANCH").map(String::as_str),
        Some("field-base-branch")
    );
    assert_eq!(sections.get("WRAP_UP_MODE").map(String::as_str), Some("pr"));
    assert_eq!(sections.get("MODEL").map(String::as_str), Some("haiku"));
    assert_eq!(sections.get("URL").map(String::as_str), Some("field-url"));
    assert_eq!(sections.get("URL_TYPE").map(String::as_str), Some("issue"));
}

#[test]
fn editor_includes_base_branch() {
    let task = make_task("T", "D", "/repo", TaskStatus::Backlog, None);
    let content = format_editor_content(&task);
    assert!(
        content.contains("--- BASE_BRANCH ---"),
        "should have BASE_BRANCH section"
    );
    assert!(content.contains("main"), "should contain the branch value");
}

#[test]
fn editor_roundtrip_base_branch() {
    let mut task = make_task("T", "D", "/repo", TaskStatus::Backlog, None);
    task.base_branch = "develop".into();
    let content = format_editor_content(&task);
    let fields = parse_editor_content(&content);
    assert_eq!(fields.base_branch, "develop");
}

#[test]
fn parse_base_branch_from_editor_output() {
    let input = "--- TITLE ---\nT\n--- BASE_BRANCH ---\nstaging\n";
    let fields = parse_editor_content(input);
    assert_eq!(fields.base_branch, "staging");
}

#[test]
fn parse_base_branch_missing_returns_empty() {
    let input = "--- TITLE ---\nT\n--- STATUS ---\nbacklog\n";
    let fields = parse_editor_content(input);
    assert_eq!(fields.base_branch, "");
}

#[test]
fn editor_roundtrip_colons_in_title() {
    let task = make_task("Fix: auth bug", "desc", "/repo", TaskStatus::Backlog, None);
    let content = format_editor_content(&task);
    let fields = parse_editor_content(&content);
    assert_eq!(fields.title, "Fix: auth bug");
}

#[test]
fn editor_roundtrip_colons_in_description() {
    let task = make_task(
        "Title",
        "Step 1: do this\nStep 2: do that",
        "/repo",
        TaskStatus::Backlog,
        None,
    );
    let content = format_editor_content(&task);
    let fields = parse_editor_content(&content);
    assert_eq!(fields.description, "Step 1: do this\nStep 2: do that");
}

#[test]
fn editor_multiline_description() {
    let task = make_task(
        "Title",
        "Line 1\nLine 2\nLine 3",
        "/repo",
        TaskStatus::Done,
        None,
    );
    let content = format_editor_content(&task);
    let fields = parse_editor_content(&content);
    assert_eq!(fields.description, "Line 1\nLine 2\nLine 3");
}

#[test]
fn editor_unknown_header_is_content() {
    let input = "--- TITLE ---\nHello\n--- UNKNOWN ---\nStuff\n--- STATUS ---\nbacklog\n";
    let fields = parse_editor_content(input);
    assert_eq!(fields.title, "Hello\n--- UNKNOWN ---\nStuff");
    assert_eq!(fields.status, Some(TaskStatus::Backlog));
}

#[test]
fn description_editor_roundtrip_empty() {
    let content = format_description_for_editor("");
    let result = parse_description_editor_output(&content);
    assert_eq!(result, "");
}

#[test]
fn description_editor_roundtrip_multiline() {
    let content = format_description_for_editor("Line 1\nLine 2\nLine 3");
    let result = parse_description_editor_output(&content);
    assert_eq!(result, "Line 1\nLine 2\nLine 3");
}

#[test]
fn description_editor_roundtrip_with_dashes() {
    let content = format_description_for_editor("Some --- dashes --- in text");
    let result = parse_description_editor_output(&content);
    assert_eq!(result, "Some --- dashes --- in text");
}

proptest! {
    #[test]
    fn task_description_roundtrips_with_header_lines(
        lines in proptest::collection::vec(
            prop_oneof![
                Just("--- STATUS ---".to_string()),
                Just("  --- DESCRIPTION ---  ".to_string()),
                Just("\\--- TAG ---".to_string()),
                Just("\\\\--- PLAN ---".to_string()),
                Just("--- Notes ---".to_string()),
                "[a-z]{1,8}",
            ],
            1..6,
        )
    ) {
        // Leading/trailing blank lines are trimmed by design, so the pool has none.
        let desc = lines.join("\n");
        let task = TaskBuilder::new(1).description(desc.as_str()).build();
        let fields = parse_editor_content(&format_editor_content(&task));
        prop_assert_eq!(fields.description, desc.trim_end().to_string());
    }
}

#[test]
fn description_header_line_survives_task_roundtrip() {
    let desc = "before\n--- STATUS ---\nafter\n--- DESCRIPTION ---\nlast";
    let task = TaskBuilder::new(1).description(desc).build();
    let fields = parse_editor_content(&format_editor_content(&task));
    assert_eq!(fields.description, desc);
    assert_eq!(fields.status, Some(task.status));
}

#[test]
fn description_header_line_survives_epic_roundtrip() {
    let desc = "x\n--- FEED_COMMAND ---\ny";
    let epic = make_epic("T", desc);
    let fields = parse_epic_editor_output(&format_epic_for_editor(&epic, None));
    assert_eq!(fields.description, desc);
    assert_eq!(fields.feed_command, "");
}

#[test]
fn description_header_line_survives_description_editor_roundtrip() {
    let desc = "a\n--- DESCRIPTION ---\nb\n  --- DESCRIPTION ---  \n\\--- DESCRIPTION ---";
    let content = format_description_for_editor(desc);
    assert_eq!(parse_description_editor_output(&content), desc);
}

#[test]
fn title_that_looks_like_a_header_survives_roundtrip() {
    let task = TaskBuilder::new(1).title("--- STATUS ---").build();
    let fields = parse_editor_content(&format_editor_content(&task));
    assert_eq!(fields.title, "--- STATUS ---");
}

#[test]
fn escaping_leaves_ordinary_lines_alone() {
    let desc = "\\not a header\n--- Notes ---\n--- status ---";
    let content = format_description_for_editor(desc);
    assert_eq!(content, format!("--- DESCRIPTION ---\n{desc}\n"));
}

proptest! {
    #[test]
    fn parse_editor_content_never_panics(input in "\\PC{0,2000}") {
        // parse_editor_content should never panic on arbitrary input
        let _ = parse_editor_content(&input);
    }
}

// --- apply_task_editor_fields -----------------------------------------

fn sample_task() -> Task {
    let mut t = make_task(
        "Original title",
        "Original description",
        "/orig/repo",
        TaskStatus::Running,
        Some("docs/plan.md"),
    );
    t.tag = Some(crate::models::TaskTag::Bug);
    t.base_branch = "develop".into();
    t
}

#[test]
fn apply_task_editor_fields_roundtrip() {
    let task = sample_task();
    let content = format_editor_content(&task);
    let fields = parse_editor_content(&content);
    let applied = apply_task_editor_fields(&task, fields);
    assert_eq!(applied.title, task.title);
    assert_eq!(applied.description, task.description);
    assert_eq!(applied.repo_path, task.repo_path);
    assert_eq!(applied.status, task.status);
    assert_eq!(
        applied.plan_path,
        FieldUpdate::Set(task.plan_path.clone().unwrap())
    );
    assert_eq!(applied.tag, task.tag);
    assert_eq!(
        applied.base_branch.as_deref(),
        Some(task.base_branch.as_str())
    );
}

#[test]
fn apply_task_empty_title_preserves_prior() {
    let task = sample_task();
    let fields = EditorFields {
        description: "New desc".into(),
        ..Default::default()
    };
    let applied = apply_task_editor_fields(&task, fields);
    assert_eq!(applied.title, "Original title");
    assert_eq!(applied.description, "New desc");
    // empty repo_path preserves prior
    assert_eq!(applied.repo_path, "/orig/repo");
}

#[test]
fn editor_includes_wrap_up_mode_section() {
    let mut task = make_task("T", "D", "/repo", TaskStatus::Backlog, None);
    task.wrap_up_mode = Some(crate::models::WrapUpMode::Rebase);
    let content = format_editor_content(&task);
    assert!(
        content.contains("--- WRAP_UP_MODE ---"),
        "should have WRAP_UP_MODE section: {content}"
    );
    assert!(
        content.contains("rebase"),
        "should contain wrap-up mode value"
    );
}

#[test]
fn editor_roundtrip_wrap_up_mode() {
    let mut task = make_task("T", "D", "/repo", TaskStatus::Backlog, None);
    task.wrap_up_mode = Some(crate::models::WrapUpMode::Pr);
    let content = format_editor_content(&task);
    let fields = parse_editor_content(&content);
    assert_eq!(fields.wrap_up_mode, Some(crate::models::WrapUpMode::Pr));
}

#[test]
fn editor_wrap_up_mode_none_when_empty() {
    let input = "--- TITLE ---\nT\n--- WRAP_UP_MODE ---\n\n";
    let fields = parse_editor_content(input);
    assert_eq!(fields.wrap_up_mode, None);
}

#[test]
fn apply_task_editor_wrap_up_mode_set() {
    let task = make_task("T", "D", "/repo", TaskStatus::Backlog, None);
    let fields = EditorFields {
        title: "T".into(),
        wrap_up_mode: Some(crate::models::WrapUpMode::Done),
        ..Default::default()
    };
    let applied = apply_task_editor_fields(&task, fields);
    assert_eq!(applied.wrap_up_mode, Some(crate::models::WrapUpMode::Done));
}

#[test]
fn apply_task_editor_wrap_up_mode_clear() {
    let mut task = make_task("T", "D", "/repo", TaskStatus::Backlog, None);
    task.wrap_up_mode = Some(crate::models::WrapUpMode::Rebase);
    let fields = EditorFields {
        title: "T".into(),
        wrap_up_mode: None,
        ..Default::default()
    };
    let applied = apply_task_editor_fields(&task, fields);
    assert_eq!(
        applied.wrap_up_mode, None,
        "empty wrap_up_mode section should clear it"
    );
}

// MODEL section (tasks.allium: EditTask, SetModel)

#[test]
fn editor_roundtrip_model() {
    let mut task = make_task("T", "D", "/repo", TaskStatus::Backlog, None);
    task.model = Some(crate::models::TaskModel::Fable);
    let fields = parse_editor_content(&format_editor_content(&task));
    assert_eq!(fields.model, Some(crate::models::TaskModel::Fable));
}

#[test]
fn editor_model_section_is_empty_for_a_task_on_the_default() {
    let task = make_task("T", "D", "/repo", TaskStatus::Backlog, None);
    let content = format_editor_content(&task);
    let sections = parse_sections(&content);
    assert_eq!(sections.get("MODEL").map(String::as_str), Some(""));
}

#[test]
fn editor_unknown_model_records_an_error_and_clears() {
    let input = "--- TITLE ---\nT\n--- MODEL ---\ngpt\n";
    let fields = parse_editor_content(input);
    assert_eq!(fields.model, None);
    assert!(
        fields
            .errors
            .iter()
            .any(|e| e.to_string().contains("MODEL")),
        "an unparseable MODEL section is reported"
    );
}

#[test]
fn apply_task_editor_model_sets_and_clears() {
    let mut task = make_task("T", "D", "/repo", TaskStatus::Backlog, None);
    let applied = apply_task_editor_fields(
        &task,
        EditorFields {
            title: "T".into(),
            model: Some(crate::models::TaskModel::Opus),
            ..Default::default()
        },
    );
    assert_eq!(applied.model, Some(crate::models::TaskModel::Opus));

    task.model = Some(crate::models::TaskModel::Opus);
    let applied = apply_task_editor_fields(
        &task,
        EditorFields {
            title: "T".into(),
            ..Default::default()
        },
    );
    assert_eq!(applied.model, None, "an empty MODEL section clears it");
}

#[test]
fn apply_task_editor_fields_resolved_plan_path_matches_set() {
    let task = sample_task();
    let fields = EditorFields {
        plan: "docs/new-plan.md".into(),
        ..Default::default()
    };
    let applied = apply_task_editor_fields(&task, fields);
    assert_eq!(
        applied.plan_path,
        FieldUpdate::Set("docs/new-plan.md".into())
    );
    assert_eq!(
        applied.resolved_plan_path.as_deref(),
        Some("docs/new-plan.md")
    );
}

#[test]
fn apply_task_editor_fields_resolved_plan_path_none_when_cleared() {
    let task = sample_task();
    let fields = EditorFields::default();
    let applied = apply_task_editor_fields(&task, fields);
    assert_eq!(applied.plan_path, FieldUpdate::Clear);
    assert_eq!(applied.resolved_plan_path, None);
}

#[test]
fn apply_task_empty_plan_clears_plan() {
    let task = sample_task();
    assert!(task.plan_path.is_some());
    let fields = EditorFields {
        tag: Some(crate::models::TaskTag::Bug),
        ..Default::default()
    };
    let applied = apply_task_editor_fields(&task, fields);
    assert_eq!(
        applied.plan_path,
        FieldUpdate::Clear,
        "empty plan should clear plan"
    );
}

#[test]
fn apply_task_empty_tag_clears_tag() {
    let task = sample_task();
    let fields = EditorFields::default();
    let applied = apply_task_editor_fields(&task, fields);
    assert!(applied.tag.is_none());
}

#[test]
fn parse_invalid_status_records_error_and_preserves_prior_on_apply() {
    let input = "--- TITLE ---\nT\n--- STATUS ---\nnonsense\n";
    let parsed = parse_editor_content(input);
    assert!(parsed.status.is_none());
    assert_eq!(parsed.errors.len(), 1);
    assert_eq!(parsed.errors[0].field, "STATUS");
    assert!(parsed.errors[0].message.contains("nonsense"));

    let task = sample_task();
    let applied = apply_task_editor_fields(&task, parsed);
    assert_eq!(applied.status, task.status);
}

#[test]
fn parse_invalid_tag_records_error_and_clears_on_apply() {
    let input = "--- TITLE ---\nT\n--- TAG ---\nnot-a-real-tag\n";
    let parsed = parse_editor_content(input);
    assert!(parsed.tag.is_none());
    assert_eq!(parsed.errors.len(), 1);
    assert_eq!(parsed.errors[0].field, "TAG");

    let task = sample_task();
    let applied = apply_task_editor_fields(&task, parsed);
    assert!(applied.tag.is_none());
}

#[test]
fn parse_valid_input_has_no_errors() {
    let task = sample_task();
    let parsed = parse_editor_content(&format_editor_content(&task));
    assert!(parsed.errors.is_empty(), "got: {:?}", parsed.errors);
    assert_eq!(parsed.status, Some(task.status));
    assert_eq!(parsed.tag, task.tag);
}

#[test]
fn apply_task_empty_base_branch_preserves_prior() {
    let task = sample_task();
    let fields = EditorFields::default();
    let applied = apply_task_editor_fields(&task, fields);
    // When the field is "" we preserve by returning None so the DB
    // patch does not touch it. The runtime's merger then keeps the
    // prior value.
    assert!(applied.base_branch.is_none());
}

#[test]
fn apply_task_unchanged_content_yields_same_task() {
    // Regression guard: if a user opens the editor and closes without
    // changes, the applied result must equal the original task's values.
    let task = sample_task();
    let content = format_editor_content(&task);
    let fields = parse_editor_content(&content);
    let applied = apply_task_editor_fields(&task, fields);
    assert_eq!(applied.title, task.title);
    assert_eq!(applied.description, task.description);
    assert_eq!(applied.repo_path, task.repo_path);
    assert_eq!(applied.status, task.status);
    assert_eq!(
        applied.plan_path,
        FieldUpdate::Set(task.plan_path.clone().unwrap())
    );
    assert_eq!(applied.tag, task.tag);
    // No url on the task → no url change requested.
    assert_eq!(applied.url, None);
}

// --- url editing ------------------------------------------------------

use crate::models::{TaskUrl, UrlType};
use crate::service::UrlUpdate;

fn sample_task_with_url(url: TaskUrl) -> Task {
    let mut t = sample_task();
    t.url = Some(url);
    t
}

#[test]
fn editor_includes_url_sections() {
    let task = sample_task_with_url(TaskUrl::new("https://github.com/o/r/pull/9", UrlType::Pr));
    let content = format_editor_content(&task);
    assert!(content.contains("--- URL ---"), "{content}");
    assert!(content.contains("--- URL_TYPE ---"), "{content}");
    assert!(content.contains("https://github.com/o/r/pull/9"));
    assert!(content.contains("pr"));
}

#[test]
fn url_roundtrip_no_url_is_noop() {
    let task = sample_task();
    let fields = parse_editor_content(&format_editor_content(&task));
    let applied = apply_task_editor_fields(&task, fields);
    assert_eq!(applied.url, None);
}

#[test]
fn url_roundtrip_pr_is_noop() {
    let task = sample_task_with_url(TaskUrl::new("https://github.com/o/r/pull/42", UrlType::Pr));
    let fields = parse_editor_content(&format_editor_content(&task));
    let applied = apply_task_editor_fields(&task, fields);
    // Unchanged edit → no url update.
    assert_eq!(applied.url, None);
}

#[test]
fn url_roundtrip_security_alert_preserves_type() {
    // A security_alert url whose string contains neither /pull/ nor
    // /issues/ would infer to Other — round-trip must keep security_alert.
    let task = sample_task_with_url(TaskUrl::new(
        "https://github.com/o/r/security/dependabot/3",
        UrlType::SecurityAlert,
    ));
    let fields = parse_editor_content(&format_editor_content(&task));
    let applied = apply_task_editor_fields(&task, fields);
    assert_eq!(applied.url, None, "unchanged round-trip must be a no-op");
}

#[test]
fn url_security_alert_type_preserved_when_type_section_cleared() {
    // User blanks URL_TYPE but leaves the (unchanged) security-alert url.
    // The prior type must be preserved, not inferred down to Other.
    let url = TaskUrl::new(
        "https://github.com/o/r/security/dependabot/3",
        UrlType::SecurityAlert,
    );
    let task = sample_task_with_url(url.clone());
    let fields = EditorFields {
        url: url.url.clone(),
        url_type: None, // section cleared
        ..Default::default()
    };
    let applied = apply_task_editor_fields(&task, fields);
    // url unchanged → no-op, and the type stayed security_alert.
    assert_eq!(applied.url, None);
}

#[test]
fn url_empty_clears_existing_url() {
    let task = sample_task_with_url(TaskUrl::new("https://github.com/o/r/pull/1", UrlType::Pr));
    let fields = EditorFields {
        url: String::new(),
        ..Default::default()
    };
    let applied = apply_task_editor_fields(&task, fields);
    assert_eq!(applied.url, Some(UrlUpdate::Clear));
}

#[test]
fn url_empty_on_task_without_url_is_noop() {
    let task = sample_task();
    let fields = EditorFields {
        url: String::new(),
        ..Default::default()
    };
    let applied = apply_task_editor_fields(&task, fields);
    assert_eq!(applied.url, None);
}

#[test]
fn apply_task_editor_fields_resolved_url_reflects_new_value_even_when_unchanged() {
    // resolved_url must reflect the post-edit url regardless of whether
    // `url` itself is None (unchanged, no diff to forward to the DB).
    let task = sample_task_with_url(TaskUrl::new("https://github.com/o/r/pull/9", UrlType::Pr));
    let fields = parse_editor_content(&format_editor_content(&task));
    let applied = apply_task_editor_fields(&task, fields);
    assert_eq!(applied.url, None, "unchanged edit is a no-op diff");
    assert_eq!(
        applied.resolved_url,
        Some(TaskUrl::new("https://github.com/o/r/pull/9", UrlType::Pr)),
        "resolved_url must still carry the post-edit value"
    );
}

#[test]
fn apply_task_editor_fields_resolved_url_none_when_cleared() {
    let task = sample_task_with_url(TaskUrl::new("https://github.com/o/r/pull/1", UrlType::Pr));
    let fields = EditorFields {
        url: String::new(),
        ..Default::default()
    };
    let applied = apply_task_editor_fields(&task, fields);
    assert_eq!(applied.url, Some(UrlUpdate::Clear));
    assert_eq!(applied.resolved_url, None);
}

#[test]
fn url_new_with_empty_type_infers_pr() {
    let task = sample_task();
    let fields = EditorFields {
        url: "https://github.com/o/r/pull/7".into(),
        url_type: None,
        ..Default::default()
    };
    let applied = apply_task_editor_fields(&task, fields);
    assert_eq!(
        applied.url,
        Some(UrlUpdate::Set(TaskUrl::new(
            "https://github.com/o/r/pull/7",
            UrlType::Pr
        )))
    );
}

#[test]
fn url_new_with_empty_type_infers_issue() {
    let task = sample_task();
    let fields = EditorFields {
        url: "https://github.com/o/r/issues/7".into(),
        url_type: None,
        ..Default::default()
    };
    let applied = apply_task_editor_fields(&task, fields);
    assert_eq!(
        applied.url,
        Some(UrlUpdate::Set(TaskUrl::new(
            "https://github.com/o/r/issues/7",
            UrlType::Issue
        )))
    );
}

#[test]
fn url_explicit_type_wins() {
    let task = sample_task();
    let fields = EditorFields {
        url: "https://example.com/x".into(),
        url_type: Some(UrlType::SecurityAlert),
        ..Default::default()
    };
    let applied = apply_task_editor_fields(&task, fields);
    assert_eq!(
        applied.url,
        Some(UrlUpdate::Set(TaskUrl::new(
            "https://example.com/x",
            UrlType::SecurityAlert
        )))
    );
}

#[test]
fn parse_invalid_url_type_records_error_and_falls_back_to_infer() {
    let input = "--- URL ---\nhttps://github.com/o/r/pull/5\n--- URL_TYPE ---\nbogus\n";
    let parsed = parse_editor_content(input);
    assert!(parsed.url_type.is_none());
    assert_eq!(parsed.errors.len(), 1);
    assert_eq!(parsed.errors[0].field, "URL_TYPE");

    let task = sample_task();
    let applied = apply_task_editor_fields(&task, parsed);
    // url still applied, type inferred from the /pull/ path.
    assert_eq!(
        applied.url,
        Some(UrlUpdate::Set(TaskUrl::new(
            "https://github.com/o/r/pull/5",
            UrlType::Pr
        )))
    );
}

#[test]
fn url_changed_string_reinfers_type() {
    // Prior type was security_alert; user replaces the url with a /pull/
    // link and blanks the type → infer pr (prior type must NOT stick to a
    // different url).
    let task = sample_task_with_url(TaskUrl::new(
        "https://github.com/o/r/security/dependabot/3",
        UrlType::SecurityAlert,
    ));
    let fields = EditorFields {
        url: "https://github.com/o/r/pull/9".into(),
        url_type: None,
        ..Default::default()
    };
    let applied = apply_task_editor_fields(&task, fields);
    assert_eq!(
        applied.url,
        Some(UrlUpdate::Set(TaskUrl::new(
            "https://github.com/o/r/pull/9",
            UrlType::Pr
        )))
    );
}

/// `format_editor_content` and `parse_editor_content` each name every
/// section as a string literal, in two lists nothing structural ties
/// together. A section added to one and misspelled in the other compiles
/// fine and silently never round-trips — this is what catches that.
#[test]
fn every_formatted_section_is_a_section_the_parser_reads() {
    let task = make_task("T", "D", "/repo", TaskStatus::Backlog, None);
    let mut formatted: Vec<String> = parse_sections(&format_editor_content(&task))
        .keys()
        .map(|k| k.to_string())
        .collect();
    formatted.sort();
    assert_eq!(
        formatted,
        vec![
            "BASE_BRANCH",
            "CODE_MODE_OFF",
            "DESCRIPTION",
            "MODEL",
            "PHOENIX",
            "PLAN",
            "REPO_PATH",
            "STATUS",
            "TAG",
            "TITLE",
            "URL",
            "URL_TYPE",
            "WRAP_UP_MODE",
        ],
        "the editor's section set changed — update parse_editor_content to match"
    );
}

// --- FEED_INTERVAL_SECS -----------------------------------------------

#[test]
fn epic_editor_feed_interval_accepts_a_suffixed_literal() {
    let input = "--- TITLE ---\nT\n--- FEED_INTERVAL_SECS ---\n10m\n";
    let parsed = parse_epic_editor_output(input);
    assert_eq!(parsed.feed_interval_secs, Some(600));
    assert!(parsed.errors.is_empty());
}

#[test]
fn epic_editor_feed_interval_still_reads_a_bare_integer_as_seconds() {
    let input = "--- TITLE ---\nT\n--- FEED_INTERVAL_SECS ---\n300\n";
    let parsed = parse_epic_editor_output(input);
    assert_eq!(parsed.feed_interval_secs, Some(300));
    assert!(parsed.errors.is_empty());
}

#[test]
fn epic_editor_feed_interval_rejects_zero() {
    let input = "--- TITLE ---\nT\n--- FEED_INTERVAL_SECS ---\n0\n";
    let parsed = parse_epic_editor_output(input);
    assert_eq!(parsed.feed_interval_secs, None);
    assert_eq!(parsed.errors.len(), 1);
    assert_eq!(parsed.errors[0].field, "FEED_INTERVAL_SECS");
}

#[test]
fn apply_epic_editor_fields_roundtrip() {
    let epic = make_epic("E title", "E desc");
    let content = format_epic_for_editor(&epic, None);
    let fields = parse_epic_editor_output(&content);
    let applied = apply_epic_editor_fields(&epic, fields);
    assert_eq!(applied.title, epic.title);
    assert_eq!(applied.description, epic.description);
    assert_eq!(applied.feed_command, FieldUpdate::Clear);
    assert_eq!(applied.feed_interval_secs, None);
}

#[test]
fn apply_epic_empty_fields_preserve_prior() {
    let epic = make_epic("E title", "E desc");
    let fields = EpicEditorFields {
        description: "new desc".into(),
        ..Default::default()
    };
    let applied = apply_epic_editor_fields(&epic, fields);
    assert_eq!(applied.title, "E title");
    assert_eq!(applied.description, "new desc");
    assert_eq!(applied.feed_command, FieldUpdate::Clear);
    assert_eq!(applied.feed_interval_secs, None);
}

#[test]
fn epic_editor_includes_feed_command_section() {
    let mut epic = make_epic("T", "D");
    epic.feed_command = Some("scripts/fetch-dependabot.sh".into());
    let content = format_epic_for_editor(&epic, None);
    assert!(content.contains("--- FEED_COMMAND ---"));
    assert!(content.contains("scripts/fetch-dependabot.sh"));
}

#[test]
fn epic_editor_includes_feed_interval_section() {
    let mut epic = make_epic("T", "D");
    epic.feed_interval_secs = Some(FEED_INTERVAL_SLOW_SECS);
    let content = format_epic_for_editor(&epic, None);
    assert!(content.contains("--- FEED_INTERVAL_SECS ---"));
    assert!(content.contains("300"));
}

#[test]
fn epic_editor_roundtrip_feed_command_set() {
    let mut epic = make_epic("T", "D");
    epic.feed_command = Some("my-script.sh".into());
    let content = format_epic_for_editor(&epic, None);
    let fields = parse_epic_editor_output(&content);
    assert_eq!(fields.feed_command, "my-script.sh");
}

#[test]
fn epic_editor_roundtrip_feed_command_empty() {
    let epic = make_epic("T", "D");
    let content = format_epic_for_editor(&epic, None);
    let fields = parse_epic_editor_output(&content);
    assert_eq!(fields.feed_command, "");
}

#[test]
fn epic_editor_roundtrip_feed_interval_set() {
    let mut epic = make_epic("T", "D");
    epic.feed_interval_secs = Some(FEED_INTERVAL_MED_SECS);
    let content = format_epic_for_editor(&epic, None);
    let fields = parse_epic_editor_output(&content);
    assert_eq!(fields.feed_interval_secs, Some(FEED_INTERVAL_MED_SECS));
    assert!(fields.errors.is_empty());
}

#[test]
fn parse_epic_invalid_feed_interval_records_error() {
    let input = "--- TITLE ---\nT\n--- FEED_INTERVAL_SECS ---\nnot-a-number\n";
    let parsed = parse_epic_editor_output(input);
    assert_eq!(parsed.feed_interval_secs, None);
    assert_eq!(parsed.errors.len(), 1);
    assert_eq!(parsed.errors[0].field, "FEED_INTERVAL_SECS");
}

#[test]
fn apply_epic_feed_command_set() {
    let epic = make_epic("T", "D");
    let fields = EpicEditorFields {
        title: "T".into(),
        description: "D".into(),
        feed_command: "my-script.sh".into(),
        feed_interval_secs: None,
        orchestrator: None,
        start_rule: None,
        max_parallel: None,
        group_by_repo: None,
        orchestrator_model: None,
        default_task_model: None,
        ephemeral: None,
        errors: Vec::new(),
    };
    let applied = apply_epic_editor_fields(&epic, fields);
    assert_eq!(
        applied.feed_command,
        crate::service::FieldUpdate::Set("my-script.sh".into())
    );
    assert_eq!(applied.feed_interval_secs, None);
}

#[test]
fn apply_epic_feed_command_clear() {
    let mut epic = make_epic("T", "D");
    epic.feed_command = Some("old-script.sh".into());
    let fields = EpicEditorFields {
        title: "T".into(),
        description: "D".into(),
        feed_command: String::new(),
        feed_interval_secs: None,
        orchestrator: None,
        start_rule: None,
        max_parallel: None,
        group_by_repo: None,
        orchestrator_model: None,
        default_task_model: None,
        ephemeral: None,
        errors: Vec::new(),
    };
    let applied = apply_epic_editor_fields(&epic, fields);
    assert_eq!(applied.feed_command, crate::service::FieldUpdate::Clear);
}

#[test]
fn apply_epic_feed_interval_valid() {
    let epic = make_epic("T", "D");
    let fields = EpicEditorFields {
        title: "T".into(),
        description: "D".into(),
        feed_command: String::new(),
        feed_interval_secs: Some(FEED_INTERVAL_SLOW_SECS),
        orchestrator: None,
        start_rule: None,
        max_parallel: None,
        group_by_repo: None,
        orchestrator_model: None,
        default_task_model: None,
        ephemeral: None,
        errors: Vec::new(),
    };
    let applied = apply_epic_editor_fields(&epic, fields);
    assert_eq!(applied.feed_interval_secs, Some(FEED_INTERVAL_SLOW_SECS));
}

#[test]
fn apply_epic_editor_fields_full_roundtrip() {
    let mut epic = make_epic("E title", "E desc");
    epic.feed_command = Some("scripts/fetch-dependabot.sh".into());
    epic.feed_interval_secs = Some(FEED_INTERVAL_FAST_SECS);
    let content = format_epic_for_editor(&epic, None);
    let fields = parse_epic_editor_output(&content);
    let applied = apply_epic_editor_fields(&epic, fields);
    assert_eq!(applied.title, "E title");
    assert_eq!(
        applied.feed_command,
        crate::service::FieldUpdate::Set("scripts/fetch-dependabot.sh".into())
    );
    assert_eq!(applied.feed_interval_secs, Some(FEED_INTERVAL_FAST_SECS));
}

// --- CODE_MODE_OFF (tasks.allium: EditTask) ---

fn task_with_code_mode_off(off: bool) -> Task {
    let mut t = sample_task();
    t.code_mode_off = off;
    t
}

#[test]
fn the_code_mode_off_section_round_trips_the_flag() {
    assert!(format_editor_content(&task_with_code_mode_off(true))
        .contains("--- CODE_MODE_OFF ---\ntrue"));
    assert!(format_editor_content(&task_with_code_mode_off(false))
        .contains("--- CODE_MODE_OFF ---\nfalse"));
}

#[test]
fn the_code_mode_off_section_takes_the_phoenix_spellings() {
    for (raw, want) in [
        ("on", true),
        ("YES", true),
        ("1", true),
        ("off", false),
        ("No", false),
    ] {
        let fields =
            parse_editor_content(&format!("--- TITLE ---\nT\n--- CODE_MODE_OFF ---\n{raw}\n"));
        assert_eq!(fields.code_mode_off, Some(want), "{raw:?}");
    }
}

#[test]
fn an_unparseable_code_mode_off_section_records_an_error() {
    let fields = parse_editor_content("--- TITLE ---\nT\n--- CODE_MODE_OFF ---\nmaybe\n");
    assert_eq!(fields.code_mode_off, None);
    assert_eq!(fields.errors.len(), 1);
    assert_eq!(fields.errors[0].field, "CODE_MODE_OFF");
}

#[test]
fn an_empty_code_mode_off_section_turns_code_mode_back_on() {
    let applied = apply_task_editor_fields(
        &task_with_code_mode_off(true),
        parse_editor_content("--- TITLE ---\nT\n--- CODE_MODE_OFF ---\n\n"),
    );
    assert!(!applied.code_mode_off);
    let applied = apply_task_editor_fields(
        &task_with_code_mode_off(false),
        parse_editor_content("--- TITLE ---\nT\n--- CODE_MODE_OFF ---\ntrue\n"),
    );
    assert!(applied.code_mode_off);
}

fn task_with_phoenix(phoenix: bool) -> Task {
    let mut t = sample_task();
    t.phoenix = phoenix;
    t
}

fn parse_phoenix(section: &str) -> (Option<bool>, Vec<EditorParseError>) {
    let input = format!("--- TITLE ---\nT\n--- PHOENIX ---\n{section}\n");
    let fields = parse_editor_content(&input);
    (fields.phoenix, fields.errors)
}

#[test]
fn the_section_round_trips_the_flag() {
    assert!(format_editor_content(&task_with_phoenix(true)).contains("--- PHOENIX ---\ntrue"));
    assert!(format_editor_content(&task_with_phoenix(false)).contains("--- PHOENIX ---\nfalse"));
}

/// The wide spelling set is the mitigation for the clear-on-unparseable
/// rule below: it makes an accidentally cleared recurrence something a
/// human has to work at. See EditTask in docs/specs/tasks.allium.
#[test]
fn every_documented_spelling_parses_case_insensitively() {
    for raw in ["true", "TRUE", "True", "yes", "YES", "on", "1"] {
        assert_eq!(parse_phoenix(raw).0, Some(true), "{raw:?} should be true");
    }
    for raw in ["false", "FALSE", "no", "NO", "off", "0"] {
        assert_eq!(parse_phoenix(raw).0, Some(false), "{raw:?} should be false");
    }
}

/// PHOENIX joins the enum-ish sections under their one parse rule: empty
/// and unparseable are treated identically — no value — and unparseable
/// additionally records an error.
#[test]
fn an_empty_section_yields_no_value_and_no_error() {
    let (value, errors) = parse_phoenix("");
    assert_eq!(value, None);
    assert!(errors.is_empty());
}

#[test]
fn an_unparseable_section_yields_no_value_and_records_an_error() {
    let (value, errors) = parse_phoenix("maybe");
    assert_eq!(value, None);
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0].field, "PHOENIX");
}

/// "No value" means false for this field — the same "clear it" the TAG and
/// WRAP_UP_MODE sections mean.
#[test]
fn no_value_clears_the_flag() {
    let applied = apply_task_editor_fields(
        &task_with_phoenix(true),
        parse_editor_content("--- TITLE ---\nT\n--- PHOENIX ---\n\n"),
    );
    assert!(!applied.phoenix);
}

#[test]
fn a_true_section_arms_the_flag() {
    let applied = apply_task_editor_fields(
        &task_with_phoenix(false),
        parse_editor_content("--- TITLE ---\nT\n--- PHOENIX ---\nyes\n"),
    );
    assert!(applied.phoenix);
}

#[test]
fn resolve_editor_honours_quotes() {
    assert_eq!(
        resolve_editor(None, Some(r#""/opt/my editor/vim" -p"#)),
        vec!["/opt/my editor/vim", "-p"]
    );
}

#[test]
fn resolve_editor_falls_back_on_unbalanced_quotes() {
    assert_eq!(resolve_editor(None, Some(r#""vim"#)), vec![EDITOR_FALLBACK]);
}

// --- single-line fields drop stray leading and trailing spaces ---

#[test]
fn task_single_line_fields_are_trimmed() {
    let input = "--- TITLE ---\n  T  \n--- DESCRIPTION ---\n  keep indent\n--- REPO_PATH ---\n  /r \n--- PLAN ---\n  p.md \n--- BASE_BRANCH ---\n main\n--- URL ---\n  http://x \n";
    let f = parse_editor_content(input);
    assert_eq!(f.title, "T");
    assert_eq!(f.description, "  keep indent");
    assert_eq!(f.repo_path, "/r");
    assert_eq!(f.plan, "p.md");
    assert_eq!(f.base_branch, "main");
    assert_eq!(f.url, "http://x");
}

#[test]
fn epic_single_line_fields_are_trimmed() {
    let input =
        "--- TITLE ---\n  E \n--- DESCRIPTION ---\n  keep\n--- FEED_COMMAND ---\n  echo hi \n";
    let f = parse_epic_editor_output(input);
    assert_eq!(f.title, "E");
    assert_eq!(f.description, "  keep");
    assert_eq!(f.feed_command, "echo hi");
}

// -- the orchestrator section (epics.allium: EditEpic) ----------------------

fn orchestration(
    rule: crate::models::StartRule,
    limit: Option<i64>,
) -> crate::models::EpicOrchestration {
    crate::models::EpicOrchestration {
        epic_id: crate::models::EpicId(1),
        host: "host-a".into(),
        start_rule: rule,
        max_parallel: limit,
        switched_on_at: chrono::Utc::now(),
        closing_requested_at: String::new(),
    }
}

fn section(on: &str, rule: &str, limit: &str) -> EpicEditorFields {
    parse_epic_editor_output(&format!(
        "--- TITLE ---\nT\n--- ORCHESTRATOR ---\n{on}\n--- START_RULE ---\n{rule}\n--- MAX_PARALLEL ---\n{limit}\n"
    ))
}

#[test]
fn the_editor_opens_with_the_switch_as_it_stands() {
    let epic = make_epic("T", "D");
    let off = format_epic_for_editor(&epic, None);
    assert!(
        off.contains(
            "--- ORCHESTRATOR ---\noff\n--- START_RULE ---\nmarked_only\n--- MAX_PARALLEL ---\n\n"
        ),
        "{off}"
    );

    let on = orchestration(crate::models::StartRule::MayMarkReady, Some(2));
    let fields = parse_epic_editor_output(&format_epic_for_editor(&epic, Some(&on)));
    assert_eq!(fields.orchestrator, Some(true));
    assert_eq!(
        fields.start_rule,
        Some(crate::models::StartRule::MayMarkReady)
    );
    assert_eq!(fields.max_parallel, Some(Some(2)));
    assert!(fields.errors.is_empty());
    assert_eq!(
        orchestration_change(Some(&on), &fields),
        None,
        "an untouched section sends nothing"
    );
}

#[test]
fn switching_on_and_off_from_the_editor() {
    assert_eq!(
        orchestration_change(None, &section("on", "may_mark_ready", "4")),
        Some(OrchestrationChange::On {
            start_rule: Some(crate::models::StartRule::MayMarkReady),
            max_parallel: Some(4),
        })
    );
    let on = orchestration(crate::models::StartRule::MarkedOnly, None);
    assert_eq!(
        orchestration_change(Some(&on), &section("off", "marked_only", "")),
        Some(OrchestrationChange::Off)
    );
    assert_eq!(
        orchestration_change(None, &section("off", "may_mark_ready", "4")),
        None
    );
}

#[test]
fn an_emptied_limit_goes_back_to_the_default_and_a_changed_rule_is_sent_alone() {
    let on = orchestration(crate::models::StartRule::MarkedOnly, Some(2));
    assert_eq!(
        orchestration_change(Some(&on), &section("on", "marked_only", "")),
        Some(OrchestrationChange::Settings {
            start_rule: None,
            max_parallel: Some(0),
        })
    );
    assert_eq!(
        orchestration_change(Some(&on), &section("on", "may_mark_ready", "2")),
        Some(OrchestrationChange::Settings {
            start_rule: Some(crate::models::StartRule::MayMarkReady),
            max_parallel: None,
        })
    );
}

#[test]
fn an_unparseable_orchestrator_value_is_a_parse_error_and_leaves_the_switch() {
    let on = orchestration(crate::models::StartRule::MarkedOnly, Some(2));
    let fields = section("maybe", "sometimes", "0");
    assert_eq!(fields.errors.len(), 3, "{:?}", fields.errors);
    assert_eq!(orchestration_change(Some(&on), &fields), None);
    assert_eq!(orchestration_change(None, &fields), None);
}

// ---- the grouping section (epics.allium: EditEpic, "The grouping section") ----

#[test]
fn the_editor_opens_with_the_grouping_flag_as_it_stands() {
    let mut epic = make_epic("T", "D");
    let off = format_epic_for_editor(&epic, None);
    assert!(off.contains("--- GROUP_BY_REPO ---\noff\n"), "{off}");

    epic.group_by_repo = true;
    let on = format_epic_for_editor(&epic, None);
    let fields = parse_epic_editor_output(&on);
    assert_eq!(fields.group_by_repo, Some(true));
    assert!(fields.errors.is_empty());
}

fn grouping(value: &str) -> EpicEditorFields {
    parse_epic_editor_output(&format!(
        "--- TITLE ---\nT\n--- GROUP_BY_REPO ---\n{value}\n"
    ))
}

#[test]
fn the_grouping_section_reads_on_and_off() {
    assert_eq!(grouping("on").group_by_repo, Some(true));
    assert_eq!(grouping("off").group_by_repo, Some(false));
}

#[test]
fn an_empty_or_missing_grouping_section_leaves_the_flag_as_it_was() {
    let empty = grouping("");
    assert_eq!(empty.group_by_repo, None);
    assert!(empty.errors.is_empty());

    let missing = parse_epic_editor_output("--- TITLE ---\nT\n");
    assert_eq!(missing.group_by_repo, None);
    assert!(missing.errors.is_empty());
}

#[test]
fn an_unparseable_grouping_section_is_a_parse_error_and_no_change() {
    let fields = grouping("of");
    assert_eq!(fields.group_by_repo, None);
    assert_eq!(fields.errors.len(), 1);
    assert_eq!(fields.errors[0].field, "GROUP_BY_REPO");
}

// -- the orchestrator's model (epics.allium: EditEpic, "The orchestrator's model")

#[test]
fn the_editor_opens_with_the_orchestrator_model_whether_on_or_off() {
    let mut epic = make_epic("T", "D");
    let none = format_epic_for_editor(&epic, None);
    assert!(none.contains("--- ORCHESTRATOR_MODEL ---\n\n"), "{none}");

    epic.orchestrator_model = Some(crate::models::TaskModel::Sonnet);
    let off = format_epic_for_editor(&epic, None);
    assert!(
        off.contains("--- ORCHESTRATOR_MODEL ---\nsonnet\n"),
        "{off}"
    );
    let fields = parse_epic_editor_output(&off);
    assert!(fields.errors.is_empty(), "{:?}", fields.errors);
    let applied = apply_epic_editor_fields(&epic, fields);
    assert_eq!(
        applied.orchestrator_model,
        Some(crate::models::TaskModel::Sonnet)
    );
}

#[test]
fn an_emptied_orchestrator_model_clears_and_a_new_one_sets() {
    let mut epic = make_epic("T", "D");
    epic.orchestrator_model = Some(crate::models::TaskModel::Opus);
    let cleared = parse_epic_editor_output("--- TITLE ---\nT\n--- ORCHESTRATOR_MODEL ---\n\n");
    assert_eq!(
        apply_epic_editor_fields(&epic, cleared).orchestrator_model,
        None
    );

    let set =
        parse_epic_editor_output("--- TITLE ---\nT\n--- ORCHESTRATOR_MODEL ---\n gpt-6.3-astra \n");
    assert_eq!(
        apply_epic_editor_fields(&epic, set).orchestrator_model,
        Some(crate::models::TaskModel::Gpt63Astra)
    );
}

#[test]
fn a_missing_orchestrator_model_section_keeps_the_model() {
    let mut epic = make_epic("T", "D");
    epic.orchestrator_model = Some(crate::models::TaskModel::Haiku);
    let fields = parse_epic_editor_output("--- TITLE ---\nT\n");
    assert!(fields.errors.is_empty(), "{:?}", fields.errors);
    assert_eq!(
        apply_epic_editor_fields(&epic, fields).orchestrator_model,
        Some(crate::models::TaskModel::Haiku)
    );
}

#[test]
fn an_unparseable_orchestrator_model_is_a_parse_error_and_keeps_the_model() {
    let mut epic = make_epic("T", "D");
    epic.orchestrator_model = Some(crate::models::TaskModel::Fable);
    let fields = parse_epic_editor_output("--- TITLE ---\nT\n--- ORCHESTRATOR_MODEL ---\ngpt\n");
    assert_eq!(fields.errors.len(), 1, "{:?}", fields.errors);
    assert_eq!(fields.errors[0].field, "ORCHESTRATOR_MODEL");
    assert!(
        fields.errors[0].message.contains("haiku"),
        "{}",
        fields.errors[0].message
    );
    assert_eq!(
        apply_epic_editor_fields(&epic, fields).orchestrator_model,
        Some(crate::models::TaskModel::Fable)
    );
}

// -- ephemeral (epics.allium: EditEpic, "Ephemeral") --

#[test]
fn the_editor_opens_with_ephemeral_and_reads_it_back() {
    let mut epic = make_epic("T", "D");
    let off = format_epic_for_editor(&epic, None);
    assert!(off.contains("--- EPHEMERAL ---\noff\n"), "{off}");

    epic.ephemeral = true;
    let on = format_epic_for_editor(&epic, None);
    assert!(on.contains("--- EPHEMERAL ---\non\n"), "{on}");
    let fields = parse_epic_editor_output(&on);
    assert!(fields.errors.is_empty(), "{:?}", fields.errors);
    assert!(apply_epic_editor_fields(&epic, fields).ephemeral);
}

#[test]
fn a_missing_or_empty_ephemeral_section_keeps_the_flag() {
    let mut epic = make_epic("T", "D");
    epic.ephemeral = true;
    for text in [
        "--- TITLE ---\nT\n",
        "--- TITLE ---\nT\n--- EPHEMERAL ---\n\n",
    ] {
        let fields = parse_epic_editor_output(text);
        assert!(fields.errors.is_empty(), "{:?}", fields.errors);
        assert!(apply_epic_editor_fields(&epic, fields).ephemeral, "{text}");
    }
}

#[test]
fn an_unparseable_ephemeral_is_a_parse_error() {
    let epic = make_epic("T", "D");
    let fields = parse_epic_editor_output("--- TITLE ---\nT\n--- EPHEMERAL ---\nmaybe\n");
    assert_eq!(fields.errors.len(), 1, "{:?}", fields.errors);
    assert_eq!(fields.errors[0].field, "EPHEMERAL");
    assert!(!apply_epic_editor_fields(&epic, fields).ephemeral);
}

// --- Every value the editors write parses back without an error, so the
// refusal of a save with parse errors never locks a row out
// (tasks.allium: EditorParseErrorsRefuseTheSave) ---

#[test]
fn every_task_value_the_editor_writes_parses_back_cleanly() {
    use crate::models::{TaskModel, TaskTag, TaskUrl, UrlType, WrapUpMode};
    let base = make_task("T", "D", "/repo", TaskStatus::Backlog, None);
    let mut tasks = Vec::new();
    for status in TaskStatus::ALL {
        tasks.push(crate::models::Task {
            status: *status,
            ..base.clone()
        });
    }
    for tag in TaskTag::ALL {
        tasks.push(crate::models::Task {
            tag: Some(*tag),
            ..base.clone()
        });
    }
    for mode in WrapUpMode::ALL {
        tasks.push(crate::models::Task {
            wrap_up_mode: Some(*mode),
            ..base.clone()
        });
    }
    for model in TaskModel::ALL {
        tasks.push(crate::models::Task {
            model: Some(*model),
            ..base.clone()
        });
    }
    for url_type in UrlType::ALL {
        tasks.push(crate::models::Task {
            url: Some(TaskUrl {
                url: "https://example.com/x".into(),
                url_type: *url_type,
            }),
            ..base.clone()
        });
    }
    tasks.push(crate::models::Task {
        phoenix: true,
        ..base.clone()
    });
    for task in tasks {
        let fields = parse_editor_content(&format_editor_content(&task));
        assert!(
            fields.errors.is_empty(),
            "{:?}",
            fields
                .errors
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
        );
    }
}

#[test]
fn every_epic_value_the_editor_writes_parses_back_cleanly() {
    use crate::models::{StartRule, TaskModel};
    let base = make_epic("E", "D");
    let mut cases = Vec::new();
    for rule in StartRule::ALL {
        for limit in [None, Some(2)] {
            let switch = crate::models::EpicOrchestration {
                epic_id: base.id,
                host: "host-a".into(),
                start_rule: *rule,
                max_parallel: limit,
                switched_on_at: chrono::Utc::now(),
                closing_requested_at: String::new(),
            };
            cases.push((base.clone(), Some(switch)));
        }
    }
    for model in TaskModel::ALL {
        let epic = Epic {
            orchestrator_model: Some(*model),
            ..base.clone()
        };
        cases.push((epic, None));
    }
    cases.push((
        Epic {
            group_by_repo: true,
            feed_command: Some("true".into()),
            feed_interval_secs: Some(600),
            ..base.clone()
        },
        None,
    ));
    for (epic, switch) in cases {
        let fields = parse_epic_editor_output(&format_epic_for_editor(&epic, switch.as_ref()));
        assert!(
            fields.errors.is_empty(),
            "{:?}",
            fields
                .errors
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
        );
    }
}

// obligation: rule-success.EditEpic
// obligation: rule-failure.EditEpic.1
#[test]
fn default_task_model_section_round_trips_clears_and_preserves() {
    let mut epic = make_epic("E", "");
    epic.default_task_model = Some(crate::models::TaskModel::Gpt63Astra);
    let text = format_epic_for_editor(&epic, None);
    assert!(text.contains("--- DEFAULT_TASK_MODEL ---\ngpt-6.3-astra\n"));
    let parse = |s| parse_epic_editor_output(s);
    for input in [&text[..], "--- TITLE ---\nE\n"] {
        let fields = parse(input);
        assert!(fields.errors.is_empty());
        assert_eq!(
            apply_epic_editor_fields(&epic, fields).default_task_model,
            epic.default_task_model
        );
    }
    let empty = parse("--- TITLE ---\nE\n--- DEFAULT_TASK_MODEL ---\n\n");
    assert_eq!(
        apply_epic_editor_fields(&epic, empty).default_task_model,
        None
    );
    let bad = parse("--- TITLE ---\nE\n--- DEFAULT_TASK_MODEL ---\nunknown\n");
    assert_eq!(bad.errors[0].field, "DEFAULT_TASK_MODEL");
}
