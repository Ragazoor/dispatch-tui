use crate::models::test_tmux_window;
use ratatui::buffer::Buffer;

use super::super::App;
use super::{make_app, make_epic_with_title, make_key, make_task, render_to_buffer};
use crate::models::{TaskId, TaskStatus};
use crossterm::event::KeyCode;

fn buffer_to_string(buf: &Buffer) -> String {
    let area = buf.area();
    let mut lines = Vec::with_capacity(area.height as usize);
    for y in area.top()..area.bottom() {
        let mut line = String::with_capacity(area.width as usize * 3);
        for x in area.left()..area.right() {
            line.push_str(buf[(x, y)].symbol());
        }
        line.truncate(line.trim_end().len());
        lines.push(line);
    }
    lines.join("\n")
}

fn render_to_string(app: &mut App, width: u16, height: u16) -> String {
    buffer_to_string(&render_to_buffer(app, width, height))
}

#[test]
fn snapshot_empty_kanban_board() {
    let mut app = App::new(vec![]);
    let rendered = render_to_string(&mut app, 120, 40);
    insta::assert_snapshot!(rendered);
}

#[test]
fn snapshot_kanban_with_tasks() {
    let mut app = make_app();
    let rendered = render_to_string(&mut app, 120, 40);
    insta::assert_snapshot!(rendered);
}

/// A Review column with one section folded and one open, so the folded
/// header's count and marker sit next to an ordinary one for comparison.
#[test]
fn snapshot_folded_review_section() {
    use crate::models::{ColumnSection, SubStatus};
    let mut tasks = Vec::new();
    for (id, sub, title) in [
        (1, SubStatus::Approved, "rename the diff pane"),
        (2, SubStatus::Approved, "drop the editor pane"),
        (3, SubStatus::Approved, "compress folder chains"),
        (4, SubStatus::AwaitingReview, "collapse sub-status"),
    ] {
        let mut t = make_task(id, TaskStatus::Review);
        t.sub_status = sub;
        t.title = title.to_string();
        t.url = Some(crate::models::TaskUrl::new(
            "https://github.com/o/r/pull/1",
            crate::models::UrlType::Pr,
        ));
        tasks.push(t);
    }
    let mut app = App::new(tasks);
    app.selection_mut().set_column(3); // Review = nav col 3
    app.folds
        .toggle(TaskStatus::Review, ColumnSection::Approved);
    let rendered = render_to_string(&mut app, 120, 40);
    insta::assert_snapshot!(rendered);
}

#[test]
fn snapshot_help_overlay() {
    let mut app = make_app();
    app.handle_key(make_key(KeyCode::Char('?')));
    let rendered = render_to_string(&mut app, 120, 40);
    insta::assert_snapshot!(rendered);
}

#[test]
fn snapshot_input_title_form() {
    use super::super::types::{InputMode, TaskDraft};
    let mut app = make_app();
    app.input.mode = InputMode::InputTitle;
    app.input.set_buffer("My new task".to_string());
    app.input.task_draft = Some(TaskDraft::default());
    let rendered = render_to_string(&mut app, 120, 40);
    insta::assert_snapshot!(rendered);
}

#[test]
fn snapshot_input_repo_path_form() {
    use super::super::types::{InputMode, TaskDraft};
    use crate::models::TaskTag;
    let mut app = make_app();
    app.board.repo_paths = vec!["/repo/alpha".to_string(), "/repo/beta".to_string()];
    app.input.mode = InputMode::InputRepoPath;
    app.input.set_buffer(String::new());
    app.input.task_draft = Some(TaskDraft {
        title: "My new task".to_string(),
        description: "A description".to_string(),
        tag: Some(TaskTag::Feature),
        ..TaskDraft::default()
    });
    let rendered = render_to_string(&mut app, 120, 40);
    insta::assert_snapshot!(rendered);
}

#[test]
fn snapshot_quick_dispatch_form() {
    use super::super::types::InputMode;
    let mut app = make_app();
    app.board.repo_paths = vec!["/repo/alpha".to_string(), "/repo/beta".to_string()];
    app.input.mode = InputMode::QuickDispatch;
    let rendered = render_to_string(&mut app, 120, 40);
    insta::assert_snapshot!(rendered);
}

#[test]
fn snapshot_quick_dispatch_new_entry() {
    // Renders the picker with a non-empty buffer that fuzzy-matches an existing
    // repo and also shows the "+ new path" entry at the bottom.
    use super::super::types::InputMode;
    let mut app = make_app();
    app.board.repo_paths = vec!["/home/code/project-work".to_string()];
    app.input.mode = InputMode::QuickDispatch;
    app.input.set_buffer("/home/code/work".to_string()); // fuzzy-matches existing, new entry shown
    let rendered = render_to_string(&mut app, 120, 40);
    insta::assert_snapshot!(rendered);
}

#[test]
fn snapshot_input_repo_path_form_with_new_entry() {
    // InputRepoPath now shows a "+ new path" entry when the buffer doesn't
    // exactly match any existing path — same contract as QuickDispatch.
    use super::super::types::{InputMode, TaskDraft};
    use crate::models::TaskTag;
    let mut app = make_app();
    app.board.repo_paths = vec!["/home/code/project-work".to_string()];
    app.input.mode = InputMode::InputRepoPath;
    app.input.set_buffer("/home/code/work".to_string()); // fuzzy-matches existing, new entry shown
    app.input.task_draft = Some(TaskDraft {
        title: "My new task".to_string(),
        description: "A description".to_string(),
        tag: Some(TaskTag::Feature),
        ..TaskDraft::default()
    });
    let rendered = render_to_string(&mut app, 120, 40);
    insta::assert_snapshot!(rendered);
}

#[test]
fn snapshot_input_base_branch_form_with_history() {
    // BaseBranchPicker (task #3422): the base-branch field of the manual
    // "new task" form renders the current repo's remembered branch history
    // as a filtered list, mirroring InputRepoPath's RepoPathPicker.
    use super::super::types::{InputMode, TaskDraft};
    use crate::models::TaskTag;
    let mut app = make_app();
    app.board.repo_base_branches = std::collections::HashMap::from([(
        "/repo/alpha".to_string(),
        vec![
            "develop".to_string(),
            "main".to_string(),
            "release".to_string(),
        ],
    )]);
    app.input.mode = InputMode::InputBaseBranch;
    app.input.set_buffer("develop".to_string()); // PrefillFromHistory: most-recently-used
    app.input.task_draft = Some(TaskDraft {
        title: "My new task".to_string(),
        description: "A description".to_string(),
        tag: Some(TaskTag::Feature),
        repo_path: "/repo/alpha".to_string(),
        ..TaskDraft::default()
    });
    let rendered = render_to_string(&mut app, 120, 40);
    insta::assert_snapshot!(rendered);
}

#[test]
fn snapshot_confirm_retry_form() {
    use super::super::types::InputMode;
    use crate::models::TaskId;
    let mut app = make_app();
    app.input.mode = InputMode::ConfirmRetry(TaskId(1));
    let rendered = render_to_string(&mut app, 120, 40);
    insta::assert_snapshot!(rendered);
}

/// Baseline regression coverage for second-line card badges across the
/// most common variants (tags, sub-statuses, PR labels). Locks the layout
/// before introducing label rendering so any unintended shift in spacing
/// or styling is caught by the snapshot diff.
#[test]
fn snapshot_card_badges_baseline() {
    use super::super::App;
    use crate::models::{SubStatus, TaskStatus, TaskTag};

    let mut tasks = Vec::new();
    let mk = |id: i64, status: TaskStatus, title: &str| {
        let mut t = make_task(id, status);
        t.title = title.to_string();
        t
    };

    // Backlog: tag pills
    let mut t = mk(1, TaskStatus::Backlog, "bug task");
    t.tag = Some(TaskTag::Bug);
    tasks.push(t);
    let mut t = mk(2, TaskStatus::Backlog, "feature task");
    t.tag = Some(TaskTag::Feature);
    tasks.push(t);
    let mut t = mk(3, TaskStatus::Backlog, "chore task");
    t.tag = Some(TaskTag::Chore);
    tasks.push(t);
    let mut t = mk(4, TaskStatus::Backlog, "fix task");
    t.tag = Some(TaskTag::Fix);
    tasks.push(t);

    // Running: sub-status badges
    let mut t = mk(5, TaskStatus::Running, "active");
    t.sub_status = SubStatus::Active;
    t.worktree = Some("/wt".to_string());
    t.tmux_window = Some(test_tmux_window("w"));
    tasks.push(t);
    let mut t = mk(6, TaskStatus::Running, "stale");
    t.sub_status = SubStatus::Stale;
    t.worktree = Some("/wt".to_string());
    t.tmux_window = Some(test_tmux_window("w"));
    // Pin the known-timestamp branch of the stale card renderer.
    t.last_pre_tool_use_at = Some(chrono::Utc::now() - chrono::Duration::minutes(12));
    tasks.push(t);
    let mut t = mk(7, TaskStatus::Running, "needs input");
    t.sub_status = SubStatus::NeedsInput;
    t.worktree = Some("/wt".to_string());
    t.tmux_window = Some(test_tmux_window("w"));
    tasks.push(t);
    let mut t = mk(8, TaskStatus::Running, "crashed");
    t.sub_status = SubStatus::Crashed;
    t.worktree = Some("/wt".to_string());
    // No window: detached out-prioritises crashed, which is what this row locks.
    t.tmux_window = None;
    tasks.push(t);

    // Review: PR labels + sub-statuses
    let mut t = mk(9, TaskStatus::Review, "awaiting review");
    t.sub_status = SubStatus::AwaitingReview;
    t.url = Some(crate::models::TaskUrl::new(
        "https://github.com/o/r/pull/42",
        crate::models::UrlType::Pr,
    ));
    tasks.push(t);
    let mut t = mk(10, TaskStatus::Review, "changes requested");
    t.sub_status = SubStatus::ChangesRequested;
    t.url = Some(crate::models::TaskUrl::new(
        "https://github.com/o/r/pull/43",
        crate::models::UrlType::Pr,
    ));
    tasks.push(t);
    let mut t = mk(11, TaskStatus::Review, "approved");
    t.sub_status = SubStatus::Approved;
    t.url = Some(crate::models::TaskUrl::new(
        "https://github.com/o/r/pull/44",
        crate::models::UrlType::Pr,
    ));
    tasks.push(t);

    // Done: merged PR
    let mut t = mk(12, TaskStatus::Done, "merged");
    t.url = Some(crate::models::TaskUrl::new(
        "https://github.com/o/r/pull/45",
        crate::models::UrlType::Pr,
    ));
    tasks.push(t);

    let mut app = App::new(tasks);
    app.spinner_tick = 0;
    let rendered = render_to_string(&mut app, 120, 40);
    insta::assert_snapshot!(rendered);
}

/// Render a card with labels alongside an existing PR badge to verify labels
/// compose with derived indicators on the second line without breaking
/// layout. Two cards: one under the cursor (highlighted background) and one
/// not, so the cursor-style interaction with label colours is also locked.
#[test]
fn snapshot_card_with_labels() {
    use super::super::App;
    use crate::models::TaskStatus;

    let mut t1 = make_task(1, TaskStatus::Backlog);
    t1.title = "CVE-2024-9999".to_string();
    t1.labels = vec!["scala-common".to_string(), "security".to_string()];

    let mut t2 = make_task(2, TaskStatus::Review);
    t2.title = "PR review".to_string();
    t2.labels = vec!["app-frontend".to_string()];
    t2.url = Some(crate::models::TaskUrl::new(
        "https://github.com/o/r/pull/77",
        crate::models::UrlType::Pr,
    ));

    let mut app = App::new(vec![t1, t2]);
    app.spinner_tick = 0;
    let rendered = render_to_string(&mut app, 120, 40);
    insta::assert_snapshot!(rendered);
}

#[test]
fn snapshot_card_dispatching_indicator() {
    use super::super::types::Message;
    use crate::models::TaskId;

    let mut app = make_app();
    app.update(Message::Task(
        crate::tui::messages::TaskMessage::MarkDispatching(TaskId(1)),
    ));
    // Pin the spinner frame so the rendered glyph is deterministic.
    app.spinner_tick = 0;

    let rendered = render_to_string(&mut app, 120, 40);
    insta::assert_snapshot!(rendered);
}

/// Locks the live-subagent-count suffix on a running card's second line.
#[test]
fn snapshot_card_running_with_subagents() {
    let mut t = make_task(1, TaskStatus::Running);
    t.title = "running with subagents".to_string();
    t.live_subagents = 3;

    let mut app = App::new(vec![t]);
    app.spinner_tick = 0;
    let rendered = render_to_string(&mut app, 120, 40);
    insta::assert_snapshot!(rendered);
}

#[test]
fn snapshot_input_epic_title_form() {
    use super::super::types::{EpicDraft, InputMode};
    let mut app = make_app();
    app.input.mode = InputMode::InputEpicTitle;
    app.input.set_buffer("My new epic".to_string());
    app.input.epic_draft = Some(EpicDraft::default());
    let rendered = render_to_string(&mut app, 120, 40);
    insta::assert_snapshot!(rendered);
}

fn make_feed_epic(id: i64, title: &str, sort_order: i64) -> crate::models::Epic {
    crate::models::EpicBuilder::new(id)
        .title(title)
        .sort_order(Some(sort_order))
        .feed_command(Some(&format!("feed-{title}")))
        .feed_interval_secs(Some(30))
        .build()
}

#[test]
fn snapshot_top_indicators_in_board_mode() {
    let mut app = App::new(vec![]);
    app.board.epics = vec![
        make_feed_epic(1, "My Feed", -2),
        make_feed_epic(2, "Another Feed", -1),
    ];
    let rendered = render_to_string(&mut app, 120, 40);
    insta::assert_snapshot!(rendered);
}

#[test]
fn snapshot_top_indicators_in_feed_epic_mode() {
    use super::super::types::Message;
    let mut app = App::new(vec![]);
    app.board.epics = vec![
        make_feed_epic(1, "My Feed", -2),
        make_feed_epic(2, "Another Feed", -1),
    ];
    let feed_epic_id = app
        .epics()
        .iter()
        .find(|e| e.feed_command.is_some())
        .unwrap()
        .id;
    app.update(Message::Epic(crate::tui::messages::EpicMessage::Enter(
        feed_epic_id,
    )));
    let rendered = render_to_string(&mut app, 120, 40);
    insta::assert_snapshot!(rendered);
}

#[test]
fn snapshot_group_indicator_on_non_feed_epic() {
    use super::super::types::Message;
    use super::make_epic;
    let mut app = App::new(vec![]);
    let mut epic = make_epic(1);
    epic.title = "My Feature".to_string();
    epic.group_by_repo = true;
    let epic_id = epic.id;
    app.board.epics = vec![epic];
    app.update(Message::Epic(crate::tui::messages::EpicMessage::Enter(
        epic_id,
    )));
    let rendered = render_to_string(&mut app, 120, 40);
    insta::assert_snapshot!(rendered);
}

#[test]
fn snapshot_append_only_indicator_on_feed_epic() {
    use super::super::types::Message;
    let mut app = App::new(vec![]);
    let mut epic = make_feed_epic(1, "Log Warnings", -2);
    epic.feed_append_only = true;
    let epic_id = epic.id;
    app.board.epics = vec![epic];
    app.update(Message::Epic(crate::tui::messages::EpicMessage::Enter(
        epic_id,
    )));
    let rendered = render_to_string(&mut app, 120, 40);
    insta::assert_snapshot!(rendered);
}

#[test]
fn snapshot_task_detail_overlay_peek() {
    use crate::tui::Message;
    let mut app = App::new(vec![]);
    let mut task = make_task(1, TaskStatus::Backlog);
    task.description = "First line of description.\nSecond line.\nThird line.".to_string();
    task.repo_path = "/repo/my-project".to_string();
    task.url = Some(crate::models::TaskUrl::new(
        "https://github.com/org/repo/pull/42",
        crate::models::UrlType::Pr,
    ));
    app.board.tasks.push(task);
    app.update(Message::Task(
        crate::tui::messages::TaskMessage::OpenDetail(TaskId(1)),
    ));
    let rendered = render_to_string(&mut app, 120, 40);
    insta::assert_snapshot!(rendered);
}

#[test]
fn snapshot_task_detail_overlay_zoomed() {
    use crate::tui::{Message, ViewMode};
    let mut app = App::new(vec![]);
    let mut task = make_task(1, TaskStatus::Backlog);
    task.description = "First line of description.\nSecond line.\nThird line.".to_string();
    task.repo_path = "/repo/my-project".to_string();
    app.board.tasks.push(task);
    app.update(Message::Task(
        crate::tui::messages::TaskMessage::OpenDetail(TaskId(1)),
    ));
    if let ViewMode::TaskDetail { ref mut zoomed, .. } = app.board.view_mode {
        *zoomed = true;
    }
    let rendered = render_to_string(&mut app, 120, 40);
    insta::assert_snapshot!(rendered);
}

#[test]
fn snapshot_task_detail_overlay_empty_optional_fields() {
    use crate::tui::Message;
    let mut app = App::new(vec![]);
    let mut task = make_task(1, TaskStatus::Backlog);
    task.description = "Just a description.".to_string();
    task.repo_path = "/repo/path".to_string();
    // pr_url, plan_path, epic_id all None (default from make_task)
    app.board.tasks.push(task);
    app.update(Message::Task(
        crate::tui::messages::TaskMessage::OpenDetail(TaskId(1)),
    ));
    let rendered = render_to_string(&mut app, 120, 40);
    insta::assert_snapshot!(rendered);
}

#[test]
fn flat_view_epic_headers() {
    use crate::models::EpicId;
    use crate::tui::tests::make_epic_with_title;

    let mut app = App::new(vec![]);
    let epic = make_epic_with_title(10, "My Feature");
    app.board.epics = vec![epic];
    let mut t1 = make_task(1, TaskStatus::Running);
    t1.epic_id = Some(EpicId(10));
    t1.sort_order = Some(10);
    let mut t2 = make_task(2, TaskStatus::Running);
    t2.epic_id = Some(EpicId(10));
    t2.sort_order = Some(20);
    app.board.tasks = vec![t1, t2];
    app.filter.lens = crate::tui::types::Lens::Flat;
    app.selection_mut().set_column(2); // Running column

    let rendered = render_to_string(&mut app, 120, 40);
    insta::assert_snapshot!(rendered);
}

#[test]
fn flat_view_nested_epic_header() {
    use crate::models::EpicId;
    use crate::tui::tests::make_epic_with_title;

    let mut app = App::new(vec![]);
    // root(10) "PR Reviews" -> children(20) "Bots PR" and (30) "Human PR".
    // Two branches meet at the root, so it draws (board-layout.allium:
    // EpicGroupTree); one child alone would draw flush with no root.
    let root = make_epic_with_title(10, "PR Reviews");
    let mut child = make_epic_with_title(20, "Bots PR");
    child.parent_epic_id = Some(EpicId(10));
    let mut other = make_epic_with_title(30, "Human PR");
    other.parent_epic_id = Some(EpicId(10));
    app.board.epics = vec![root, child, other];

    let mut t1 = make_task(1, TaskStatus::Running);
    t1.epic_id = Some(EpicId(20));
    t1.sort_order = Some(10);
    let mut t2 = make_task(2, TaskStatus::Running);
    t2.epic_id = Some(EpicId(30));
    t2.sort_order = Some(20);
    app.board.tasks = vec![t1, t2];
    app.filter.lens = crate::tui::types::Lens::Flat;
    app.selection_mut().set_column(2); // Running column

    let rendered = render_to_string(&mut app, 120, 40);
    insta::assert_snapshot!(rendered);
}

#[test]
fn flat_view_orphan_separator() {
    use crate::models::EpicId;
    use crate::tui::tests::make_epic_with_title;

    let mut app = App::new(vec![]);
    let epic = make_epic_with_title(10, "My Feature");
    app.board.epics = vec![epic];
    let mut t1 = make_task(1, TaskStatus::Running);
    t1.epic_id = Some(EpicId(10));
    let mut t2 = make_task(2, TaskStatus::Running);
    t2.epic_id = None; // orphan — should trigger OrphanSeparator
    app.board.tasks = vec![t1, t2];
    app.filter.lens = crate::tui::types::Lens::Flat;
    app.selection_mut().set_column(2); // Running column

    let rendered = render_to_string(&mut app, 120, 40);
    insta::assert_snapshot!(rendered);
}

/// Snapshot: backlog column in flat mode still shows epic cards (backlog excluded from flattening).
#[test]
fn flat_view_backlog_shows_epic_card() {
    use crate::models::EpicId;
    use crate::tui::tests::make_epic_with_title;

    let mut app = App::new(vec![]);
    let epic = make_epic_with_title(10, "My Feature");
    app.board.epics = vec![epic];
    let mut t1 = make_task(1, TaskStatus::Backlog);
    t1.epic_id = Some(EpicId(10));
    app.board.tasks = vec![t1];
    app.filter.lens = crate::tui::types::Lens::Flat;
    app.selection_mut().set_column(1); // Backlog column

    let rendered = render_to_string(&mut app, 120, 40);
    insta::assert_snapshot!(rendered);
}

/// Snapshot: done column in flat mode still shows epic cards (done excluded from flattening).
#[test]
fn flat_view_done_shows_the_task_and_the_finished_epics_card() {
    use crate::models::EpicId;
    use crate::tui::tests::make_epic_with_title;

    let mut app = App::new(vec![]);
    let mut epic = make_epic_with_title(10, "My Feature");
    epic.status = TaskStatus::Done;
    app.board.epics = vec![epic];
    let mut t1 = make_task(1, TaskStatus::Done);
    t1.epic_id = Some(EpicId(10));
    app.board.tasks = vec![t1];
    app.filter.lens = crate::tui::types::Lens::Flat;
    app.selection_mut().set_column(4); // Done column

    let rendered = render_to_string(&mut app, 120, 40);
    insta::assert_snapshot!(rendered);
}

#[test]
fn flat_view_substatus_indicators_above_epic_headers() {
    use crate::models::{EpicId, SubStatus};
    use crate::tui::tests::make_epic_with_title;

    let mut app = App::new(vec![]);

    let epic_a = make_epic_with_title(10, "Epic Alpha");
    let epic_b = make_epic_with_title(20, "Epic Beta");
    app.board.epics = vec![epic_a, epic_b];

    // Running column: NeedsInput (priority 3) and Active (priority 5) groups.
    // Expected column order:
    //   ──── needs input ────
    //   ── Epic Alpha ──────
    //   Task 1
    //   ──── active ─────────
    //   ── Epic Beta ───────
    //   Task 2
    //   ── Epic Alpha ──────   ← Epic Alpha appears again under "active"
    //   Task 3
    let mut t1 = make_task(1, TaskStatus::Running);
    t1.epic_id = Some(EpicId(10));
    t1.sub_status = SubStatus::NeedsInput;
    t1.sort_order = Some(10);

    let mut t2 = make_task(2, TaskStatus::Running);
    t2.epic_id = Some(EpicId(20));
    t2.sub_status = SubStatus::Active;
    t2.sort_order = Some(20);

    let mut t3 = make_task(3, TaskStatus::Running);
    t3.epic_id = Some(EpicId(10));
    t3.sub_status = SubStatus::Active;
    t3.sort_order = Some(30);

    app.board.tasks = vec![t1, t2, t3];
    app.filter.lens = crate::tui::types::Lens::Flat;
    app.selection_mut().set_column(2); // Running = nav col 2

    let rendered = render_to_string(&mut app, 120, 40);
    insta::assert_snapshot!(rendered);
}

/// Snapshot: ▼ appears at the bottom of the Backlog column when tasks overflow the visible area.
/// Uses height=20 so the kanban area is short (≈8 rows), and 5 tasks × 3 rows = 15 > 8.
#[test]
fn snapshot_scroll_indicator_down() {
    let tasks: Vec<_> = (1..=5).map(|i| make_task(i, TaskStatus::Backlog)).collect();
    let mut app = App::new(tasks);
    // Cursor at top: offset=0, only ▼ shows.
    app.selection_mut().set_row(1, 0);
    let rendered = render_to_string(&mut app, 120, 20);
    insta::assert_snapshot!(rendered);
}

/// Snapshot: ▲ appears at the top border of the Backlog column when scrolled past items above.
/// Cursor on the last task forces ratatui to scroll, making offset > 0.
#[test]
fn snapshot_scroll_indicator_up() {
    let tasks: Vec<_> = (1..=5).map(|i| make_task(i, TaskStatus::Backlog)).collect();
    let mut app = App::new(tasks);
    // Cursor on task 5 (row index 4): ratatui adjusts offset to show it → ▲ appears.
    app.selection_mut().set_row(1, 4);
    let rendered = render_to_string(&mut app, 120, 20);
    insta::assert_snapshot!(rendered);
}

#[test]
fn reparent_epic_overlay_renders() {
    use super::make_epic;
    use crate::models::EpicId;
    let mut app = make_app();
    app.board.epics = vec![make_epic(10), make_epic(20)];
    app.update(crate::tui::types::Message::Epic(
        crate::tui::messages::EpicMessage::StartReparent(EpicId(10)),
    ));

    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
    terminal
        .draw(|f| crate::tui::ui::render(f, &mut app))
        .unwrap();
    let buffer = terminal.backend().buffer().clone();
    insta::assert_snapshot!(format!("{:#?}", buffer));
}

#[test]
fn move_task_to_epic_overlay_renders() {
    use super::make_epic;
    use crate::models::TaskId;
    let mut app = make_app();
    app.board.epics = vec![make_epic(10), make_epic(20)];
    app.handle_start_move_to_epic(TaskId(1));

    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
    terminal
        .draw(|f| crate::tui::ui::render(f, &mut app))
        .unwrap();
    let buffer = terminal.backend().buffer().clone();
    insta::assert_snapshot!(format!("{:#?}", buffer));
}

#[test]
fn snapshot_board_with_active_search() {
    let mk = |id: i64, title: &str| {
        let mut t = make_task(id, TaskStatus::Backlog);
        t.title = title.to_string();
        t
    };
    let mut app = App::new(vec![
        mk(1, "Fix login bug"),
        mk(2, "Add search feature"),
        mk(3, "Refactor parser"),
    ]);
    app.search.query = "search".to_string();
    let rendered = render_to_string(&mut app, 120, 40);
    insta::assert_snapshot!(rendered);
}

#[test]
fn snapshot_board_in_search_input_mode() {
    use crate::tui::InputMode;
    let mk = |id: i64, title: &str| {
        let mut t = make_task(id, TaskStatus::Backlog);
        t.title = title.to_string();
        t
    };
    let mut app = App::new(vec![
        mk(1, "Fix login bug"),
        mk(2, "Add search feature"),
        mk(3, "Refactor parser"),
    ]);
    app.search.query = "search".to_string();
    // While in SearchTasks input mode the status bar shows the live search
    // prompt: "Search board: {query}_   [Enter] keep  [Esc] cancel".
    app.input.mode = InputMode::SearchTasks;
    let rendered = render_to_string(&mut app, 120, 40);
    insta::assert_snapshot!(rendered);
}

#[test]
fn snapshot_reparent_epic_popup() {
    use crate::models::EpicId;
    use crate::tui::messages::EpicMessage;
    use crate::tui::Message;

    let mut app = App::new(vec![make_task(1, TaskStatus::Backlog)]);
    app.board.epics = vec![
        make_epic_with_title(10, "Platform"),
        make_epic_with_title(20, "Backend"),
        make_epic_with_title(30, "Frontend"),
    ];
    // Use the opener handler so tree state is properly initialized.
    app.update(Message::Epic(EpicMessage::StartReparent(EpicId(10))));
    let rendered = render_to_string(&mut app, 120, 40);
    insta::assert_snapshot!(rendered);
}

#[test]
fn snapshot_reparent_epic_popup_after_nav() {
    use crate::models::EpicId;
    use crate::tui::messages::EpicMessage;
    use crate::tui::types::TreeNav;
    use crate::tui::Message;

    let mut app = App::new(vec![make_task(1, TaskStatus::Backlog)]);
    app.board.epics = vec![
        make_epic_with_title(10, "Platform"),
        make_epic_with_title(20, "Backend"),
        make_epic_with_title(30, "Frontend"),
    ];
    app.update(Message::Epic(EpicMessage::StartReparent(EpicId(10))));
    // Navigate down once so the cursor is on the first epic entry.
    app.update(Message::Epic(EpicMessage::ReparentNavigate(TreeNav::Down)));
    let rendered = render_to_string(&mut app, 120, 40);
    insta::assert_snapshot!(rendered);
}

#[test]
fn snapshot_move_task_to_epic_popup() {
    use crate::models::{TaskId, TaskStatus};
    use crate::tui::messages::TaskMessage;
    use crate::tui::Message;

    let mut app = App::new(vec![make_task(1, TaskStatus::Backlog)]);
    app.board.epics = vec![
        make_epic_with_title(10, "Platform"),
        make_epic_with_title(20, "Backend"),
    ];
    // Use the opener handler so tree state is properly initialized.
    app.update(Message::Task(TaskMessage::StartMoveToEpic(TaskId(1))));
    let rendered = render_to_string(&mut app, 120, 40);
    insta::assert_snapshot!(rendered);
}

#[test]
fn snapshot_repo_filter_popup() {
    use crate::tui::Message;

    let mut app = make_app();
    app.board.repo_paths = vec![
        "/home/user/projects/alpha".to_string(),
        "/home/user/projects/beta".to_string(),
        "/home/user/projects/gamma".to_string(),
    ];
    app.update(Message::BoardFilter(
        crate::tui::messages::BoardFilterMessage::Start,
    ));
    let rendered = render_to_string(&mut app, 120, 40);
    insta::assert_snapshot!(rendered);
}

#[test]
fn snapshot_repo_filter_popup_cursor_on_repo() {
    use crate::tui::messages::BoardFilterMessage;
    use crate::tui::Message;

    let mut app = make_app();
    app.board.repo_paths = vec![
        "/home/user/projects/alpha".to_string(),
        "/home/user/projects/beta".to_string(),
        "/home/user/projects/gamma".to_string(),
    ];
    app.update(Message::BoardFilter(BoardFilterMessage::Start));
    // Move cursor down once, from the first repo onto the second.
    app.update(Message::BoardFilter(BoardFilterMessage::MoveCursor(1)));
    let rendered = render_to_string(&mut app, 120, 40);
    insta::assert_snapshot!(rendered);
}

/// The Epics tab: an indented tree with two epics hidden on their own, a child
/// hidden by its parent, and a done epic left out.
#[test]
fn snapshot_board_filter_epics_tab() {
    use crate::models::{EpicId, TaskStatus};
    use crate::tui::messages::BoardFilterMessage;
    use crate::tui::Message;

    let mut app = make_app();
    let epic =
        |id: i64, parent: Option<i64>, title: &str, status: TaskStatus| crate::models::Epic {
            parent_epic_id: parent.map(EpicId),
            title: title.to_string(),
            status,
            ..crate::tui::tests::helpers::make_epic(id)
        };
    app.board.epics = vec![
        epic(10, None, "DB maintenance", TaskStatus::Running),
        epic(11, Some(10), "Staging", TaskStatus::Backlog),
        epic(12, Some(10), "Prod", TaskStatus::Backlog),
        epic(13, None, "Dependabot", TaskStatus::Done),
        epic(14, None, "Dispatch", TaskStatus::Running),
    ];
    app.filter.hidden_epics.insert(EpicId(11));
    app.filter.hidden_epics.insert(EpicId(14));
    app.board
        .epics
        .push(epic(15, Some(14), "Learnings", TaskStatus::Running));
    app.update(Message::BoardFilter(BoardFilterMessage::Start));
    app.update(Message::BoardFilter(BoardFilterMessage::SwitchTab(
        crate::tui::types::MoveDirection::Forward,
    )));
    // Every epic starts folded; unfold them to show the tree.
    app.update(Message::BoardFilter(BoardFilterMessage::ToggleAllEpicFolds));
    let rendered = render_to_string(&mut app, 120, 40);
    insta::assert_snapshot!(rendered);
}

/// The Work packages tab with one package hidden.
#[test]
fn snapshot_board_filter_packages_tab() {
    use crate::models::{WorkPackage, WorkPackageId};
    use crate::tui::messages::BoardFilterMessage;
    use crate::tui::Message;

    let mut app = make_app();
    let at = chrono::DateTime::from_timestamp(1_700_000_000, 0).expect("valid timestamp");
    app.board.work_packages = (1..=3)
        .map(|id| WorkPackage {
            id: WorkPackageId(id),
            title: format!("DB maintenance window {id}"),
            description: String::new(),
            sort_order: None,
            created_by: None,
            created_at: at,
            updated_at: at,
        })
        .collect();
    app.filter.hidden_packages.insert(WorkPackageId(2));
    app.update(Message::BoardFilter(BoardFilterMessage::Start));
    app.update(Message::BoardFilter(BoardFilterMessage::SwitchTab(
        crate::tui::types::MoveDirection::Backward,
    )));
    let rendered = render_to_string(&mut app, 120, 40);
    insta::assert_snapshot!(rendered);
}

#[test]
fn snapshot_top_row_budget_indicator_fresh() {
    use crate::models::budget::{BudgetSnapshot, BudgetWindow};

    // render_top_indicators reads the real wall clock for `now`, so a fresh
    // snapshot must be captured close to it, not at a fixed epoch. `now` here
    // and the `now` read inside render_top_indicators can differ by up to a
    // second or two (two separate Utc::now().timestamp() calls, and the
    // render's call always happens at or after this one — never before).
    // Offsets below are chosen mid-bucket (e.g. 8070s sits in the middle of
    // the "2h14m" second-range, not at its 8040s boundary with "2h13m") so
    // that skew can never flip the rendered digit and flake the snapshot.
    let now = chrono::Utc::now().timestamp();
    let mut app = make_app();
    app.budget = Some(BudgetSnapshot {
        five_hour: Some(BudgetWindow {
            used_percentage: 23.4,
            resets_at: now + 8070,
        }),
        seven_day: Some(BudgetWindow {
            used_percentage: 41.2,
            resets_at: now + 349_200,
        }),
        model: None,
        captured_at: now,
        windows_captured_at: None,
    });
    let rendered = render_to_string(&mut app, 120, 40);
    insta::assert_snapshot!(rendered);
}

#[test]
fn snapshot_top_row_budget_indicator_stale() {
    use crate::models::budget::{BudgetSnapshot, BudgetWindow};

    // captured_at far enough in the past (relative to render_top_indicators'
    // real wall-clock "now") to exceed BUDGET_STALE_AFTER (600s). 1_020s (17m)
    // is mid-bucket for the "17m old" age label too: the label only flips at
    // a 60s boundary (1_020..1_079 all render "17m"), and skew between this
    // `now` and render_top_indicators' own `Utc::now()` call only ever adds a
    // second or two, never subtracts — so it cannot cross either boundary.
    let now = chrono::Utc::now().timestamp();
    let captured_at = now - 1_020;
    let mut app = make_app();
    app.budget = Some(BudgetSnapshot {
        five_hour: Some(BudgetWindow {
            used_percentage: 91.0,
            resets_at: captured_at + 8070,
        }),
        seven_day: Some(BudgetWindow {
            used_percentage: 41.2,
            // Not 349_200: this offset is added to `captured_at` (already
            // 1_020s in the past), so its effective countdown is 1_020s
            // smaller than the fresh test's. 345_600 here lands mid-bucket
            // at 344_580s ("3d", with ~1_019s of margin to the next
            // boundary) — safe as-is; only the fresh test's 345_600 sat
            // exactly on a boundary.
            resets_at: captured_at + 345_600,
        }),
        model: None,
        captured_at,
        windows_captured_at: None,
    });
    let rendered = render_to_string(&mut app, 120, 40);
    insta::assert_snapshot!(rendered);
}

#[test]
/// A query flattens Backlog, so an epic that matches only by its own title
/// draws nothing there (board-layout.allium: "Flattened Mode").
fn snapshot_board_search_narrows_epic_cards() {
    use super::make_epic_with_title;
    let mut app = App::new(vec![]);
    app.board.epics = vec![
        make_epic_with_title(1, "Login redesign"),
        make_epic_with_title(2, "Billing rework"),
    ];
    app.search.query = "login".to_string();
    let rendered = render_to_string(&mut app, 120, 40);
    insta::assert_snapshot!(rendered);
}

/// A query flattens Backlog: matching tasks under nested epic headers, the
/// standalone one below the orphan separator (board-layout.allium:
/// "Flattened Mode").
#[test]
fn snapshot_searching_backlog_draws_the_epic_tree() {
    use crate::models::EpicId;
    let task = |id: i64, title: &str, epic: Option<i64>| {
        let mut t = make_task(id, TaskStatus::Backlog);
        t.title = title.to_string();
        t.epic_id = epic.map(EpicId);
        t
    };
    let mut app = App::new(vec![
        task(1, "fix one", Some(10)),
        task(2, "fix two", Some(20)),
        task(3, "fix three", Some(30)),
        task(4, "fix standalone", None),
    ]);
    let mut thirty = make_epic_with_title(30, "Thirty");
    thirty.parent_epic_id = Some(EpicId(10));
    app.board.epics = vec![
        make_epic_with_title(10, "Ten"),
        make_epic_with_title(20, "Twenty"),
        thirty,
    ];
    app.search.query = "fix".to_string();
    insta::assert_snapshot!(render_to_string(&mut app, 120, 30));
}

/// The orchestrator view: one card whose orchestrator has a row here, so its
/// name sits beside the title, and one resting with no row, title alone
/// (`board-visuals.allium`, "Orchestrator card").
#[test]
fn snapshot_orchestrator_view_cards() {
    use super::{cycle_lens_to, epic_task};
    use crate::models::{
        EpicId, EpicOrchestration, OrchestrationBoard, Orchestrator, StartRule, TmuxWindow,
    };
    use crate::tui::messages::EpicMessage;
    use crate::tui::types::Lens;
    use crate::tui::Message;
    let switch = |epic: i64| EpicOrchestration {
        epic_id: EpicId(epic),
        start_rule: StartRule::MarkedOnly,
        max_parallel: None,
        switched_on_at: chrono::Utc::now(),
    };
    let board = OrchestrationBoard {
        orchestrations: vec![switch(10), switch(20)],
        orchestrators: vec![Orchestrator {
            id: 1000,
            epic_id: EpicId(10),
            host: "here".to_string(),
            name: "leena".to_string(),
            tmux_window: Some(TmuxWindow::for_orchestrator(EpicId(10))),
            started_at: None,
            restarted_once: false,
            session_died: false,
            last_turn_at: None,
        }],
        ..OrchestrationBoard::default()
    };
    let mut app = App::new(vec![
        epic_task(1, 10, TaskStatus::Backlog),
        epic_task(2, 20, TaskStatus::Backlog),
    ]);
    app.board.epics = vec![
        make_epic_with_title(10, "Payments"),
        make_epic_with_title(20, "Search"),
    ];
    app.set_local_host_id("here".to_string());
    app.update(Message::Epic(EpicMessage::OrchestrationRefreshed(
        Box::new(board),
    )));
    cycle_lens_to(&mut app, Lens::Orchestrators);
    let rendered = render_to_string(&mut app, 120, 40);
    insta::assert_snapshot!(rendered);
}
