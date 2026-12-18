use super::agents::{prompt_launch_command, LaunchFlags};
use super::mock_sequence::{
    pr_view_reply, DispatchScript, FinishRun, PrHead, Step, COMPANION_PANE_ID,
};
use super::prompts::{
    allium_instruction, build_prompt, build_quick_dispatch_prompt, epic_preamble,
    reused_rebase_preamble, spec_first_instruction, task_block, tdd_instruction,
    wrap_up_instruction, EpicContext, PromptContext,
};
use super::worktree::{provision_worktree, BaseRef, StartPoint, FETCH_MAX_ATTEMPTS};
use super::*;
use crate::models::test_tmux_window;
use crate::models::TaskBuilder;

use crate::models::{EpicId, Task, TaskId};
use crate::process::{AgentBinaries, MockProcessRunner, SUBPROCESS_TIMEOUT};
use crate::tmux;
use std::time::Duration;

/// What a task with no model and Code Mode on launches with.
pub(crate) const DEFAULT_CHOICES: crate::models::AgentChoices = crate::models::AgentChoices {
    model: crate::models::TaskModel::DEFAULT,
    code_mode_off: false,
};

// -----------------------------------------------------------------------
// Shared helper tests
// -----------------------------------------------------------------------

#[test]
fn task_block_contains_id_title_description() {
    let block = task_block(
        &PromptContext {
            agent_name: "atlas",
            ..Default::default()
        },
        TaskId(5),
        "My title",
        "My description",
        None,
    );
    assert!(block.contains("5"));
    assert!(block.contains("My title"));
    assert!(block.contains("My description"));
}

/// `TaskGuidanceMatchesTheLaunchHarness`: both harnesses reach other agents
/// with message_send, and no prompt names Claude Code's own messaging tools.
#[test]
fn task_block_teaches_message_send_on_both_harnesses() {
    for harness in [
        crate::models::Harness::ClaudeCode,
        crate::models::Harness::Codex,
    ] {
        let block = task_block(
            &PromptContext {
                agent_name: "atlas",
                harness,
                ..Default::default()
            },
            TaskId(5),
            "T",
            "D",
            None,
        );
        assert!(block.contains("message_send"), "{block}");
        assert!(block.contains("[message from"), "{block}");
        assert_eq!(
            block.contains("end your turn"),
            harness == crate::models::Harness::Codex,
            "{block}"
        );
        assert!(
            !block.contains("ListAgents") && !block.contains("SendMessage"),
            "{block}"
        );
    }
}

/// `PromptNamesTheAgent`: the agent is told its own name.
#[test]
fn task_block_names_the_agent() {
    let block = task_block(
        &PromptContext {
            agent_name: "atlas",
            ..Default::default()
        },
        TaskId(5),
        "T",
        "D",
        None,
    );
    assert!(block.contains("Your agent name: atlas"), "{block}");
}

#[test]
fn task_block_without_an_agent_name_omits_the_line() {
    let block = task_block(&PromptContext::default(), TaskId(5), "T", "D", None);
    assert!(!block.contains("Your agent name"), "{block}");
}

// obligation: NewTasksChooseEpicByGoal
#[test]
fn task_block_guides_epic_choice_by_goal() {
    let epic = EpicContext {
        epic_id: EpicId(3),
        epic_title: "Big Epic".into(),
        under_cve_feed: false,
        orchestrator: None,
    };
    for harness in [
        crate::models::Harness::ClaudeCode,
        crate::models::Harness::Codex,
    ] {
        for context in [None, Some(&epic)] {
            let block = task_block(
                &PromptContext {
                    harness,
                    ..Default::default()
                },
                TaskId(1),
                "T",
                "D",
                context,
            );
            for cue in [
                "epic_search",
                "goal",
                "no clear match",
                "orchestrator",
                "operator",
                "before filing",
            ] {
                assert!(block.contains(cue), "missing {cue}: {block}");
            }
        }
    }
}

#[test]
fn task_block_includes_epic_section_when_present() {
    let ctx = EpicContext {
        epic_id: EpicId(3),
        epic_title: "Big Epic".to_string(),
        under_cve_feed: false,
        orchestrator: None,
    };
    let block = task_block(
        &PromptContext {
            agent_name: "atlas",
            ..Default::default()
        },
        TaskId(1),
        "T",
        "D",
        Some(&ctx),
    );
    assert!(block.contains("EpicId: 00000000-0000-0000-0000-000000000003"));
    assert!(block.contains("Big Epic"));
}

#[test]
fn tdd_instruction_mentions_tests_first() {
    let instr = tdd_instruction();
    assert!(instr.contains("tests first") || instr.contains("behaviour as tests"));
}

#[test]
fn spec_first_instruction_mentions_docs_plans_and_update_task() {
    let instr = spec_first_instruction();
    assert!(instr.contains("docs/plans/"));
    assert!(instr.contains("task_update"));
}

#[test]
fn allium_instruction_mentions_spec_and_skills() {
    let instr = allium_instruction();
    assert!(instr.contains("*.allium"));
    assert!(instr.contains("allium:tend"));
    assert!(instr.contains("allium:weed"));
}

pub(super) fn make_task(repo_path: &str) -> Task {
    let mut task = TaskBuilder::new(0x0194ed5b_f38a_71a7_93fe_7d246f201bae)
        .title("Fix bug")
        .description("A nasty crash")
        .repo_path(repo_path)
        .build();
    task.dispatch_session_id = Some(crate::models::DispatchSessionId(
        0x0194ed5b_f38a_71a7_93fe_7d246f201baf,
    ));
    task
}

/// A `git worktree remove` call, if the mock recorded one.
fn worktree_remove_call(calls: &[(String, Vec<String>)]) -> Option<&(String, Vec<String>)> {
    calls.iter().find(|(prog, args)| {
        prog == "git"
            && args.contains(&"worktree".to_string())
            && args.contains(&"remove".to_string())
    })
}

/// The `git worktree add` call, by verb rather than by position.
///
/// `git worktree prune` now runs immediately before it
/// (`StaleAdminRecordIsPrunedBeforeWorktreeAdd` in docs/specs/dispatch.allium),
/// so "the last git call" and "the first git call" no longer name the add.
/// Assertions about the start point read it from here instead, and stay true
/// the next time a call is inserted around it.
fn worktree_add_call(calls: &[(String, Vec<String>)]) -> &(String, Vec<String>) {
    calls
        .iter()
        .find(|(prog, args)| {
            prog == "git"
                && args.contains(&"worktree".to_string())
                && args.contains(&"add".to_string())
        })
        .expect("no git worktree add was recorded")
}

fn find_call_arg(calls: &[(String, Vec<String>)], call_idx: usize, pattern: &str) -> String {
    calls[call_idx]
        .1
        .iter()
        .find(|a| a.contains(pattern))
        .unwrap_or_else(|| panic!("call {call_idx} missing arg matching {pattern:?}"))
        .clone()
}

fn make_test_repo() -> (tempfile::TempDir, String) {
    let dir = tempfile::TempDir::new().unwrap();
    let path = dir.path().to_str().unwrap().to_string();
    (dir, path)
}

/// A temp repo with `.worktrees/<slug>` already created, which is what puts
/// `provision_worktree` on its reuse branch.
///
/// `pub(crate)` rather than `pub(super)`: the service-layer dispatch-seam tests
/// need the same precondition, and a second copy of it would mean the day
/// `.worktrees/` moves, one of the two silently starts exercising the
/// fresh-worktree branch instead.
/// Create a directory that passes for a linked worktree: it holds the `.git`
/// pointer, which is what separates a worktree from a husk on the reuse path.
pub(crate) fn create_worktree_dir(path: impl AsRef<std::path::Path>) {
    let path = path.as_ref();
    std::fs::create_dir_all(path).unwrap();
    std::fs::write(path.join(".git"), "gitdir: /nowhere\n").unwrap();
}

pub(crate) fn make_test_repo_with_worktree(
    slug: &str,
) -> (tempfile::TempDir, String, std::path::PathBuf) {
    let (dir, repo_path) = make_test_repo();
    let worktree_dir = dir.path().join(".worktrees").join(slug);
    create_worktree_dir(&worktree_dir);
    (dir, repo_path, worktree_dir)
}

/// Turn `<base>/.worktrees/<slug>` into a real LINKED worktree.
///
/// Re-exported from [`crate::worktree_admin::tests`], which is where the
/// function that READS this shape lives. One encoding of what git writes, in
/// the same module as the code that parses it, so the two cannot drift the day
/// the pointer's shape changes.
pub(crate) use crate::worktree_admin::tests::make_linked_worktree;

const RESUME_SESSION: crate::models::DispatchSessionId =
    crate::models::DispatchSessionId(0x0194ed5b_f38a_71a7_93fe_7d246f201baf);

pub(crate) fn bind_claude_fixture(
    home: &std::path::Path,
    path: &str,
    session: crate::models::DispatchSessionId,
) {
    claude_conversation_in(home, path);
    let bindings = home.join(".local/state/dispatch/bindings");
    std::fs::create_dir_all(&bindings).unwrap();
    std::fs::write(bindings.join(session.to_string()), "session\n").unwrap();
    std::fs::write(bindings.join(format!("{session}.harness")), "claude_code\n").unwrap();
}

pub(crate) fn resume_config(worktree: &str) -> std::path::PathBuf {
    let dir = std::path::Path::new(worktree);
    let home = dir.join("home");
    std::fs::create_dir_all(dir.join("admin")).unwrap();
    std::fs::write(dir.join(".git"), "gitdir: admin\n").unwrap();
    bind_claude_fixture(&home, worktree, RESUME_SESSION);
    claude_json_with_dispatch_entry(&home)
}

/// A Claude Code conversation kept for `worktree`, under the config home
/// [`claude_json_with_dispatch_entry`] puts in `dir`, so a resume there has
/// one to continue (`ResumeNeedsASessionOfTheModelsHarness`).
pub(crate) fn claude_conversation_in(dir: &std::path::Path, worktree: &str) {
    let key: String = worktree
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let projects = crate::setup::claude_dir_in(dir).join("projects").join(key);
    std::fs::create_dir_all(&projects).unwrap();
    std::fs::write(projects.join("session.jsonl"), "{}\n").unwrap();
}

/// A `~/.claude.json` holding exactly the entry the startup configuration
/// check writes.
pub(crate) fn claude_json_with_dispatch_entry(dir: &std::path::Path) -> std::path::PathBuf {
    let path = dir.join("claude.json");
    std::fs::write(
        &path,
        serde_json::to_string(&crate::setup::merge_mcp_config(None, crate::DEFAULT_PORT).value)
            .unwrap(),
    )
    .unwrap();
    path
}

#[test]
fn find_call_arg_returns_matching_arg() {
    let calls = vec![
        (
            "git".to_string(),
            vec!["worktree".to_string(), "add".to_string()],
        ),
        (
            "tmux".to_string(),
            vec!["new-window".to_string(), "-d".to_string()],
        ),
    ];
    let arg = find_call_arg(&calls, 1, "new-window");
    assert_eq!(arg, "new-window");
}

#[test]
#[should_panic(expected = "call 0 missing arg matching \"nonexistent\"")]
fn find_call_arg_panics_with_message_on_missing() {
    let calls = vec![("git".to_string(), vec!["status".to_string()])];
    find_call_arg(&calls, 0, "nonexistent");
}

#[test]
fn make_test_repo_returns_live_directory() {
    let (dir, repo_path) = make_test_repo();
    assert!(dir.path().exists());
    assert_eq!(repo_path, dir.path().to_str().unwrap());
}

#[test]
fn make_test_repo_with_worktree_creates_directory() {
    let (dir, _repo_path, worktree_dir) =
        make_test_repo_with_worktree("0194ed5b-f38a-71a7-93fe-7d246f201bae-fix-bug");
    assert!(worktree_dir.exists());
    assert_eq!(
        worktree_dir,
        dir.path()
            .join(".worktrees")
            .join("0194ed5b-f38a-71a7-93fe-7d246f201bae-fix-bug")
    );
}

#[test]
fn resolve_repo_path_matches_directory_name() {
    let paths = vec![
        "/home/user/projects/frontend".to_string(),
        "/home/user/projects/backend".to_string(),
    ];
    assert_eq!(
        resolve_repo_path("org/backend", &paths),
        Some("/home/user/projects/backend".to_string()),
    );
}

#[test]
fn resolve_repo_path_returns_none_when_no_match() {
    let paths = vec!["/home/user/projects/frontend".to_string()];
    assert_eq!(resolve_repo_path("org/backend", &paths), None);
}

#[test]
fn resolve_repo_path_handles_empty_paths() {
    assert_eq!(resolve_repo_path("org/repo", &[]), None);
}

/// Answers `git -C <dir> remote get-url origin` from a fixed table. A url of
/// `NOT_A_REPOSITORY` answers as git does for such a path; a dir not in the
/// table is one git could not read (a timeout).
struct RemoteTable(Vec<(&'static str, &'static str)>);

const NOT_A_REPOSITORY: &str = "fatal: not a git repository";

impl ProcessRunner for RemoteTable {
    fn run(&self, _: &str, args: &[&str]) -> anyhow::Result<std::process::Output> {
        let dir = args.get(1).copied().unwrap_or_default();
        match self.0.iter().find(|(d, _)| *d == dir) {
            Some((_, url)) if *url == NOT_A_REPOSITORY => {
                MockProcessRunner::fail_with_code(128, NOT_A_REPOSITORY)
            }
            Some((_, url)) => MockProcessRunner::ok_with_stdout(format!("{url}\n").as_bytes()),
            None => Err(anyhow::anyhow!("git timed out")),
        }
    }
}

fn item_for(url: &str) -> crate::models::FeedItem {
    serde_json::from_value(serde_json::json!({
        "external_id": "1", "title": "T", "description": "", "url": url,
        "status": "backlog", "tag": "bug",
    }))
    .unwrap()
}

/// F2: two clones share a directory name; the item's `owner/repo` picks the one
/// whose origin is that repository, not the first by name.
#[test]
fn feed_item_repo_path_matches_the_clone_by_owner_and_repo() {
    let paths = vec!["/work/orga/api".to_string(), "/work/orgb/api".to_string()];
    let runner = RemoteTable(vec![
        ("/work/orga/api", "git@github.com:orgA/api.git"),
        ("/work/orgb/api", "https://github.com/orgB/api.git"),
    ]);
    let items = [
        item_for("https://github.com/orgB/api/pull/3"),
        item_for("https://github.com/orgA/api/pull/4"),
    ];
    assert_eq!(
        resolve_feed_item_repo_paths(&items, &paths, &runner),
        vec!["/work/orgb/api".to_string(), "/work/orga/api".to_string()],
    );
}

/// F2: a lone clone of `orgA/api` is not the clone for `orgB/api`.
#[test]
fn feed_item_repo_path_rejects_a_clone_of_a_different_owner() {
    let paths = vec!["/work/api".to_string()];
    let runner = RemoteTable(vec![("/work/api", "https://github.com/orgA/api.git")]);
    let items = [item_for("https://github.com/orgB/api/pull/3")];
    assert_eq!(
        resolve_feed_item_repo_paths(&items, &paths, &runner),
        vec![String::new()],
    );
}

/// A clone whose remote cannot be read keeps the old short-name match: the
/// remote is a tie-breaker, not a new way for a feed task to lose its repo.
#[test]
fn feed_item_repo_path_falls_back_to_the_name_when_the_remote_is_unreadable() {
    let paths = vec!["/work/api".to_string()];
    let items = [item_for("https://github.com/orgB/api/pull/3")];
    assert_eq!(
        resolve_feed_item_repo_paths(&items, &paths, &RemoteTable(vec![])),
        vec!["/work/api".to_string()],
    );
}

/// Y7: a saved path whose clone is gone (or that is no repository) is no
/// candidate, so the item resolves to the real clone, or to none.
#[test]
fn feed_item_repo_path_skips_a_saved_path_that_is_not_a_repository() {
    let paths = vec!["/old/api".to_string(), "/work/api".to_string()];
    let runner = RemoteTable(vec![
        ("/old/api", NOT_A_REPOSITORY),
        ("/work/api", "https://github.com/org/api.git"),
    ]);
    let items = [item_for("https://github.com/org/api/pull/3")];
    assert_eq!(
        resolve_feed_item_repo_paths(&items, &paths, &runner),
        vec!["/work/api".to_string()],
    );
    let only_stale = RemoteTable(vec![("/old/api", NOT_A_REPOSITORY)]);
    assert_eq!(
        resolve_feed_item_repo_paths(&items, &["/old/api".to_string()], &only_stale),
        vec![String::new()],
    );
}

#[test]
fn build_prompt_contains_task_info() {
    let prompt = build_prompt(
        TaskId(0x0194ed5b_f38a_71a7_93fe_7d246f201bae),
        "Fix bug",
        "A nasty crash",
        None,
        None,
        &PromptContext::default(),
    );
    assert!(prompt.contains("0194ed5b-f38a-71a7-93fe-7d246f201bae"));
    assert!(prompt.contains("Fix bug"));
    assert!(prompt.contains("A nasty crash"));
}

/// Every implementation prompt states test-first, but not in the same words:
/// the spec-first path states it as steps 3-4 ("confirm they fail before you
/// write any code"), and the with-plan and design-with-user paths state it as the
/// `tdd_instruction` line. Asserting the acronym would only pin the second.
#[test]
fn every_implementation_prompt_states_test_first() {
    let no_plan = build_prompt(
        TaskId(7),
        "Title",
        "Desc",
        None,
        None,
        &PromptContext::default(),
    );
    assert!(
        no_plan.contains("confirm they fail before you write any code"),
        "spec-first path must state test-first, got: {no_plan}"
    );

    let with_plan = build_prompt(
        TaskId(7),
        "Title",
        "Desc",
        Some("/tmp/p.md"),
        None,
        &PromptContext::default(),
    );
    assert!(
        with_plan.contains("behaviour as tests first"),
        "with-plan path must state test-first, got: {with_plan}"
    );
}

#[test]
fn build_prompt_mentions_wrap_up_skill() {
    let prompt = build_prompt(
        TaskId(7),
        "Title",
        "Desc",
        Some("docs/plans/p.md"),
        None,
        &PromptContext::default(),
    );
    assert!(
        prompt.contains("dispatch:wrap-up"),
        "with-plan prompt should tell agent to use dispatch:wrap-up skill"
    );
    assert!(
        prompt.contains("finalise the task"),
        "with-plan prompt should use the universal wrap-up wording"
    );
}

#[test]
fn build_prompt_without_plan_includes_wrap_up_universally() {
    // wrap_up_instruction is universal across every dispatched-agent prompt
    // — no-plan agents must implement the plan they attach before calling
    // dispatch:wrap-up, and need the same finalise step (commit/finalise) as any
    // other implementing agent.
    let prompt = build_prompt(
        TaskId(7),
        "Title",
        "Desc",
        None,
        None,
        &PromptContext::default(),
    );
    assert!(
        prompt.contains("dispatch:wrap-up"),
        "no-plan prompt should mention dispatch:wrap-up (universal, reached after implementing)"
    );
}

#[test]
fn build_prompt_without_plan_says_where_an_optional_plan_goes() {
    let prompt = build_prompt(
        TaskId(1),
        "Task",
        "Desc",
        None,
        None,
        &PromptContext::default(),
    );
    assert!(
        prompt.contains("docs/plans/"),
        "no-plan prompt should say where a plan goes if the agent writes one"
    );
    assert!(
        prompt.contains("task_update"),
        "no-plan prompt should say how to attach that plan via MCP"
    );
}

#[test]
fn build_prompt_without_plan_sends_the_agent_to_elicit_a_spec() {
    let prompt = build_prompt(
        TaskId(1),
        "Task",
        "Desc",
        None,
        None,
        &PromptContext::default(),
    );
    assert!(
        prompt.contains("allium:elicit"),
        "no-plan prompt should name the interview skill"
    );
    assert!(
        prompt.contains("Allium specs"),
        "no-plan prompt should name the Allium spec as the design artefact"
    );
}

/// The design step no longer *requires* a plan doc — it is offered as an
/// option, conditional on the size of the implementation.
#[test]
fn build_prompt_without_plan_makes_the_plan_doc_optional() {
    let prompt = build_prompt(
        TaskId(1),
        "Task",
        "Desc",
        None,
        None,
        &PromptContext::default(),
    );
    assert!(
        prompt.contains("only if the implementation is big enough"),
        "no-plan prompt should condition the plan doc on implementation size"
    );
    assert!(
        !prompt.contains("implementation plan directly"),
        "no-plan prompt should no longer instruct writing a plan as the design output"
    );
}

#[test]
fn build_prompt_with_plan_asks_permission_before_implementing() {
    let prompt = build_prompt(
        TaskId(1),
        "Task",
        "Desc",
        Some("docs/plans/plan.md"),
        None,
        &PromptContext::default(),
    );
    assert!(prompt.contains("docs/plans/plan.md"));
    assert!(
        prompt.contains("ask the user to confirm") && prompt.contains("Make no changes"),
        "with-plan prompt should ask for confirmation and gate changes on it"
    );
    assert!(
        !prompt.contains("step by step"),
        "with-plan prompt should not say 'Follow it step by step' — agent reviews first"
    );
}

/// The prose tool notice's absence is checked for every prompt by
/// `SHARED_ABSENT_LINES`. What this covers is the routing the tool schema
/// cannot carry, which must survive that removal.
///
/// Quick dispatch's rename is the one surviving case, and the only example
/// `ThePromptNamesNoToolMerelyToSayItExists` still gives: nothing in
/// `task_update`'ss schema can imply that *this* task arrived with a
/// placeholder title and needs renaming off it before anything else.
///
/// It used to assert `learning_search` in the no-plan prompt instead, on the
/// guarantee's second example — that only the prompt said WHEN to call it.
/// That premise did not survive `learning_search`'s own description gaining
/// "Call it when something is unclear, before guessing or asking", so the
/// nudge stopped naming any tool and this test moved to the case that is
/// still real. The trailing block's freedom from tool names is now pinned
/// from the other side by `prompt_trailing_lines_name_no_mcp_tool`.
#[test]
fn build_prompt_names_the_tools_it_actually_needs_the_agent_to_call() {
    let prompt =
        build_quick_dispatch_prompt(TaskId(1), "Quick task", "", None, &PromptContext::default());
    assert!(
        prompt.contains("call `task_update` with a descriptive `title`"),
        "quick dispatch must name the specific rename call its schema cannot \
imply, got: {prompt}"
    );
}

mod agent_launch;
mod build_output;
mod codex_launch;
mod companion_pane;
mod dispatch_requests;
mod finish_and_guards;
mod pr_review;
mod pr_status;
mod process_runner;
mod resume;
mod reused_branch;
mod session_requests;
mod stored_worktree;
mod window_kills;
mod worktree_safety;

// Helpers other test files (here and in `mock_sequence`) reach through this module.
pub(in crate::dispatch) use finish_and_guards::run_finish;
pub(in crate::dispatch) use pr_review::pr_review_task;
