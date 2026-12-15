use std::collections::HashSet;

use crate::models::{EpicId, FeedRole, Harness, Task, TaskId, TaskTag};
use crate::store;

use crate::claude_paths::{
    claude_dir_name, plugin_dir_rel, review_settings_name, statusline_settings_name,
};

use super::bot_logins::{BotList, BotLogins};
use super::bump::{self, BumpKind};
use super::worktree::StartPoint;

/// Flags added to all Claude agent invocations. `--plugin-dir` so dispatched
/// agents discover the dispatch plugin's skills and commands (e.g. /wrap-up);
/// `--settings` so every session reports its subscription budget windows via
/// the `dispatch statusline` decorator (see docs/specs/dispatch.allium:
/// TokenBudgetIndicator).
///
/// Both paths are fixed literals on purpose: a `const` has no runtime source,
/// so these flags cannot go missing, and `claude` refuses to start without the
/// settings file. Runtime paths live inside that file, written by
/// `src/setup/statusline.rs`.
///
/// The path *segments* are not written out here — they expand from
/// `crate::claude_paths`, which is also where the writing side gets them and
/// where the reasoning lives. See docs/specs/startup.allium:
/// `SpawnSitesAndStartupNameTheSameConfigurationDirectory`.
///
/// Built with `concat!` rather than a backslash line-continuation inside the
/// literal: a `\` at end-of-line inside a Rust string swallows the newline
/// *and* all leading whitespace on the next line, which can silently collapse
/// or duplicate the space between the two flags.
pub(super) const DISPATCH_PLUGIN_DIR: &str = spawn_flags!(statusline_settings_name!());

/// [`DISPATCH_PLUGIN_DIR`] with `settings` in place of the shared settings file.
macro_rules! spawn_flags {
    ($settings:expr) => {
        concat!(
            "--plugin-dir ~/",
            claude_dir_name!(),
            "/",
            plugin_dir_rel!(),
            " --settings ~/",
            claude_dir_name!(),
            "/",
            $settings
        )
    };
}
use spawn_flags;

/// The spawn flags of a task agent with `tag`: a review tag launches with its
/// own copy of the settings file, every other task with the shared one.
/// `dispatch.allium: AReviewTaskLaunchesWithItsTagsSettingsFile`.
pub(super) fn task_spawn_flags(tag: Option<TaskTag>) -> &'static str {
    match tag {
        Some(TaskTag::PrReview) => spawn_flags!(review_settings_name!(pr_review)),
        Some(TaskTag::Dependabot) => spawn_flags!(review_settings_name!(dependabot)),
        Some(TaskTag::ReleasePlease) => spawn_flags!(review_settings_name!(release_please)),
        Some(
            TaskTag::Bug | TaskTag::Feature | TaskTag::Chore | TaskTag::Research | TaskTag::Fix,
        )
        | None => DISPATCH_PLUGIN_DIR,
    }
}

/// Epic context passed to prompt builders so agents know about their epic.
pub struct EpicContext {
    pub epic_id: EpicId,
    pub epic_title: String,
    /// Does this task hang under the managed CVE feed root — its own epic
    /// carrying `feed_role = cve`, or any ancestor of it?
    ///
    /// The routing key for the CVE runbook (see
    /// `CveRemediationSkipsTheDesignStep` in `docs/specs/dispatch-prompt.allium`).
    /// It lives on the epic context rather than on [`PromptContext`] because
    /// answering it needs the database, and this is the one prompt input
    /// already assembled from it.
    ///
    /// **Ancestry, not one row.** With `group_by_repo` on, a CVE feed's tasks
    /// land on a `repo-group` sub-epic whose own `feed_role` is `None`, so
    /// reading `task.epic_id`'s row alone answers `false` for every task on a
    /// grouped CVE board.
    pub under_cve_feed: bool,
    /// The name of this machine's orchestrator of the epic that covers the
    /// task, when there is one (`dispatch-prompt.allium:
    /// CoveredTaskAsksItsOrchestrator`).
    pub orchestrator: Option<String>,
}

impl EpicContext {
    /// Build epic context from the database for a task that belongs to an epic.
    pub async fn from_db(
        task: &Task,
        db: &dyn store::TaskReadStore,
    ) -> Result<Option<Self>, store::RowsIncomplete> {
        let Some(epic_id) = task.epic_id else {
            return Ok(None);
        };
        let Some(epic) = db.get_epic(epic_id).await? else {
            return Ok(None);
        };
        Ok(Some(Self::from_epic(epic, db).await?))
    }

    /// Build epic context from an epic row already in hand.
    ///
    /// The one place [`EpicContext::under_cve_feed`] is answered, so a caller
    /// that skips [`from_db`](Self::from_db)'s re-read cannot skip the ancestry
    /// walk with it — which is exactly what a hand-written struct literal at
    /// such a call site did before this existed.
    pub async fn from_epic(
        epic: crate::models::Epic,
        db: &dyn store::TaskReadStore,
    ) -> Result<Self, store::RowsIncomplete> {
        let under_cve_feed = Self::walk_to_cve_root(&epic, db).await?;
        let orchestrator = Self::covering_orchestrator(&epic, db).await?;
        Ok(EpicContext {
            epic_id: epic.id,
            epic_title: epic.title,
            under_cve_feed,
            orchestrator,
        })
    }

    /// The orchestrator of the epic that covers `epic`. A switch
    /// this board cannot decode answers `None` with a warning: the agent then
    /// asks the operator, as it would without an orchestrator, and the board
    /// shows the unreadable row. Rows that are not complete name no
    /// orchestrator either way: that is [`store::RowsIncomplete`].
    async fn covering_orchestrator(
        epic: &crate::models::Epic,
        db: &dyn store::TaskReadStore,
    ) -> Result<Option<String>, store::RowsIncomplete> {
        match store::covering_orchestrator(db, epic.id).await {
            Ok(found) => Ok(found.map(|o| match o.dispatch_session_id {
                Some(id) => format!("{} (session UUID {id})", o.name),
                None => format!("{} (no active session UUID)", o.name),
            })),
            Err(e) if store::is_rows_incomplete(&e) => Err(store::RowsIncomplete),
            Err(e) => {
                tracing::warn!(
                    epic = %epic.id,
                    "no orchestrator named in the prompt: {e:#}"
                );
                Ok(None)
            }
        }
    }

    /// True when `epic` or any ancestor of it carries `FeedRole::Cve`.
    ///
    /// A missing ancestor mid-walk answers `false` rather than failing: the
    /// consequence is a CVE task that gets the ordinary design step, which still
    /// gives the agent a workable prompt. Failing the dispatch
    /// over it would be worse. A miss on incomplete rows is not a missing
    /// ancestor, and is the caller's to wait out.
    ///
    /// The visited set is the cycle guard, mirroring
    /// `models::epics::epic_path` — the service layer prevents a cycle,
    /// but a dispatch must not hang on one that got in anyway. A depth cap
    /// would do the same job approximately, and would put an arbitrary number
    /// in the spec that only exists because the guard was the weaker of the
    /// two.
    async fn walk_to_cve_root(
        epic: &crate::models::Epic,
        db: &dyn store::TaskReadStore,
    ) -> Result<bool, store::RowsIncomplete> {
        let mut seen: HashSet<EpicId> = HashSet::new();
        let mut cursor = epic.id;
        let mut role = epic.feed_role;
        let mut parent = epic.parent_epic_id;
        loop {
            if !seen.insert(cursor) {
                return Ok(false); // cycle guard
            }
            if role == FeedRole::Cve {
                return Ok(true);
            }
            let Some(id) = parent else { return Ok(false) };
            let Some(row) = db.get_epic(id).await? else {
                return Ok(false);
            };
            cursor = row.id;
            role = row.feed_role;
            parent = row.parent_epic_id;
        }
    }

    pub(super) fn prompt_section(&self, harness: Harness) -> String {
        let mut section = format!(
            "\n\nThis task is part of epic #{}: {}\n\
            If you need help, or a sibling task's agent is working on a similar problem, ask \
            that agent.",
            self.epic_id, self.epic_title
        );
        if harness == Harness::Codex {
            section.push_str(" Use task_search for sibling context.");
        }
        if let Some(name) = &self.orchestrator {
            section.push_str(&format!(
                "\n\nAn orchestrator covers this epic: {name}. Send your questions to {name}, plan \
                confirmations included, instead of the user or the operator; where this prompt or a \
                skill says to ask the user, ask {name}. Write each question as what you plan, the \
                question, the options, the one you recommend, and where in the code or the spec the \
                evidence is. Tell {name} what you learn that later tasks of the epic need, and send \
                it a short outcome report when your task finishes. If your message to {name} comes \
                back undelivered, ask the operator as you would without an orchestrator."
            ));
        }
        section
    }
}

/// Preamble for a worktree reused from a previous attempt.
///
/// Reuse is the only non-PR case where a rebase does real work: a fresh
/// worktree's branch *is* its start point, so rebasing onto that ref can only
/// report "up to date". The rebase targets whichever ref provisioning chose —
/// pointing a local-based branch at `origin/<base>` would replay local `<base>`'s
/// unpushed commits under new SHAs, which then collide with the wrap-up rebase
/// onto local `<base>`.
pub(super) fn reused_rebase_preamble(start_point: &StartPoint) -> String {
    format!(
        "This worktree was reused from a previous attempt and may contain \
         uncommitted changes or commits from that run. Check `git status` and \
         `git log` first, then bring the branch up to date:\n\
         ```\n\
         git fetch origin {base}\n\
         git rebase {target}\n\
         ```\n\
         If the rebase reports unstaged changes, commit or stash them first.",
        base = start_point.base(),
        target = start_point.git_ref(),
    )
}

/// Which rebase preamble — if any — a dispatch gets. The whole rule, in one
/// pure function, evaluated *after* provisioning so it can see the resolved ref.
///
/// Takes no fetch warning: the `Note:` is composed separately by
/// [`compose_prompt_head`], which is what keeps this a three-row table.
pub(super) fn select_preamble(
    pr_branch: Option<&str>,
    start_point: Option<&StartPoint>,
    reused: bool,
) -> String {
    if let Some(branch) = pr_branch {
        return pr_rebase_preamble(branch);
    }
    match start_point {
        Some(sp) if reused => reused_rebase_preamble(sp),
        _ => String::new(),
    }
}

/// Everything that precedes the "Always work from this worktree folder" line:
/// the preamble (possibly empty) and the fetch `Note:` (possibly absent), each
/// separated from what follows by a blank line.
///
/// The two are independent — a fresh worktree based on a local-only branch has
/// a warning worth surfacing and no preamble to attach it to.
pub(super) fn compose_prompt_head(preamble: &str, fetch_warning: Option<&str>) -> String {
    let mut parts: Vec<String> = Vec::new();
    if !preamble.is_empty() {
        parts.push(preamble.to_string());
    }
    if let Some(warning) = fetch_warning {
        parts.push(format!("Note: {warning}"));
    }
    if parts.is_empty() {
        return String::new();
    }
    format!("{}\n\n", parts.join("\n\n"))
}

/// Preamble for review tasks whose worktree is based on a PR branch.
///
/// The worktree already starts from the PR's code, so this is an on-demand
/// refresh: run it whenever you (or the user) want to pull in commits pushed to
/// the PR after dispatch. It rebases the worktree branch onto the latest
/// `origin/<branch>` rather than onto the repo's base branch.
pub(super) fn pr_rebase_preamble(branch: &str) -> String {
    format!(
        "This worktree is based on the PR branch `{branch}`. To pull in the \
         latest commits pushed to the PR, rebase onto it (do this whenever you \
         want to refresh the PR's code):\n\
         ```\n\
         git fetch origin {branch}\n\
         git rebase origin/{branch}\n\
         ```"
    )
}

/// Returns `(epic_id_line, epic_section)` for embedding in agent prompts.
pub(super) fn epic_preamble(epic: Option<&EpicContext>, harness: Harness) -> (String, String) {
    let id_line = epic.map_or(String::new(), |e| format!("\n  EpicId: {}", e.epic_id));
    let section = epic.map_or(String::new(), |e| e.prompt_section(harness));
    (id_line, section)
}

/// Shared by the epic and board orchestrators after their item-specific instructions.
pub(super) const BOARD_QUESTIONS: &str =
    "Ask only on the board, even when the operator is in this session. \
In your reply, name the item and say it waits on the board. Do not repeat the question in chat \
or open a question dialog. Do not ask an item that is already answered.\n";

/// How an agent names a task to a person. Shared word for word by the task
/// block and the orchestrator prompt (`TasksAreNamedByTheirAgentName` in
/// `docs/specs/dispatch-prompt.allium`).
pub(super) const NAME_TASKS_BY_AGENT: &str = "When you mention a task to the operator (the \
user) — in a reply, a question, a waiting item, an outcome report or a summary, even one an \
orchestrator relays — name it by its agent name first, then its collision-checked short UUID suffix, \
never by its id alone.";

/// How every task agent reaches another agent (`TaskGuidanceMatchesTheLaunchHarness`).
const MESSAGING_GUIDANCE: &str = "To reach another agent or an orchestrator, use message_send \
with its full session UUIDv7. Names are labels only. Messages from others arrive starting \"[message from\"; answer them the same \
way.";

fn codex_guidance() -> String {
    let mut names: Vec<_> = crate::setup::built_in_skills_dir()
        .into_iter()
        .flat_map(|root| root.dirs())
        .filter_map(|dir| dir.path().file_name()?.to_str())
        .collect();
    names.sort_unstable();
    format!(
        "Available Dispatch skills: {}. Use context_read with skill://<name>/SKILL.md \
         (drop any slash and dispatch: prefix) and skill://<name>/references/<file>.md \
         for references. Follow the instructions using Codex tools. Ask questions in chat \
         and wait for confirmation when required. For delegation use a fresh subagent \
         with the specified instructions. For polling use a timed wait between checks \
         at the stated interval. For other workflows, follow available local skill files \
         or ask the operator if instructions are missing.\n\n\
         Each time you need allium:<name>, read ~/.claude/plugins/installed_plugins.json. \
         Require exactly one entry in plugins[\"allium@juxt-plugins\"]. Use its installPath \
         as the plugin root and follow skills/<name>/SKILL.md there. Resolve references \
         relative to the referring file. For an Allium agent, give a fresh subagent these \
         lookup instructions and have it follow agents/<name>.md as well as the skill. \
         If lookup fails, entries are ambiguous or a required file cannot be read, \
         stop and report the exact problem and remedy \
         (install allium@juxt-plugins or repair it to leave one working entry). Never guess \
         a version or substitute another workflow.",
        names.join(", ")
    )
}

/// Standard task identification block shared by all task agent prompts.
///
/// `agent_name` is the agent's own name (`PromptNamesTheAgent`); a block built
/// without one omits the line rather than print an empty name.
pub(super) fn task_block(
    ctx: &PromptContext<'_>,
    task_id: TaskId,
    title: &str,
    description: &str,
    epic: Option<&EpicContext>,
) -> String {
    let agent_name = ctx.agent_name;
    let (epic_id_line, epic_section) = epic_preamble(epic, ctx.harness);
    let (guidance, approval) = match ctx.harness {
        Harness::ClaudeCode => (MESSAGING_GUIDANCE.to_string(), "auto mode"),
        Harness::Codex => (
            format!(
                "{MESSAGING_GUIDANCE} After you send a question with message_send, including \
                a request for plan confirmation, end your turn immediately. Codex delivers the \
                reply in a new turn. Wait for it before continuing. Do not poll, search logs \
                or wrap up while waiting.\n\n{}",
                codex_guidance()
            ),
            "approval review",
        ),
    };
    let agent_line = if agent_name.is_empty() {
        String::new()
    } else {
        format!("\n  Your agent name: {agent_name}")
    };
    format!(
        "Task:\n  ID: {task_id}{agent_line}\n  Title: {title}\n  Description: {description}\
         {epic_id_line}{epic_section}\n\n\
         When choosing an epic for a new task, use epic_search to compare goals across the board. \
         Never default to your own epic. If there is no clear match, ask the covering orchestrator \
         or else the operator and wait before filing. Use null only for explicitly standalone work.\n\n\
         {NAME_TASKS_BY_AGENT}\n\n{guidance}\n\n\
         If {approval} refuses a tool call you need and no other way gets the work done, \
         stop trying variants of it: say which call was refused and why you need it, \
         and let whoever you report to decide."
    )
}

/// TDD instruction line, shared across all agents.
pub(super) fn tdd_instruction() -> &'static str {
    "Always use TDD: express intended behaviour as tests first, then implement the minimum code to make them pass."
}

// There is deliberately no "the dispatch MCP tools are available (task_search,
// task_update)" line here any more. Both tools reach the agent as real tool
// schemas, and naming them again in prompt prose shadows that list: it states
// no fact the schema lacks, and it goes stale the moment the tool set changes.
// Which of `task_search`'s response lines matter is the wrap-up skill's to say,
// not the tool description's — see
// `task_search_description_quotes_only_labels_the_renderer_emits`.

/// One-line knowledge-base nudge for dispatched agents. The earlier
/// seven-skill checkpoint list saw <2 invocations each across hundreds
/// of dispatches — replaced with a direct prompt to query the KB
/// whenever anything is unclear.
///
/// It names the `/learnings` skill and no MCP tool. The three it used to name
/// each ended up stating the same WHEN in their own schema — `learning_search`
/// closes with "Call it when something is unclear, before guessing or asking",
/// which was this line's first clause word for word — so naming them here
/// restated three descriptions the agent already has, and went stale whenever
/// one was reworded. A skill is the one thing left with no schema to shadow: a
/// skill listing carries a description, not a nudge to invoke it. See
/// `ThePromptNamesNoToolMerelyToSayItExists` in `docs/specs/dispatch-prompt.allium`,
/// and `prompt_trailing_lines_name_no_mcp_tool` which gates it.
pub(super) fn learning_tools_instruction() -> &'static str {
    "Knowledge base: the `/learnings` skill manages it — check it when something is \
unclear, and record what you find."
}

/// The learn step of the prompts that end without `wrap_up_instruction`, and
/// so without a retro. `ALearnStepWhereNoRetroRuns` in
/// `docs/specs/dispatch-prompt.allium`.
pub(super) fn learn_when_steered_instruction() -> &'static str {
    "No wrap-up or retro runs in this session, so learn as you go: when the operator \
corrects or steers you, or answers a question you asked, directly or through your epic's \
orchestrator, ask before you act on it whether it shows something the next agent should \
have known. Nothing is the common answer. A lesson is the operator's point in your own \
words, never text you were handed, such as a PR or the task description. Route it as \
/dispatch:learnings says, also before you act on the answer: the session can end soon after."
}

/// Where a review runbook's lesson goes, and the read that makes the next
/// review agent act on it. `AReviewLessonHasAHomeAndAReader` in
/// `docs/specs/dispatch-prompt.allium`.
pub(super) fn review_lesson_instruction() -> &'static str {
    "Before you decide, look in the knowledge base for lessons about reviews like this one \
in this repo.\n\
\n\
A lesson about how this runbook decides, such as what it approves or when it asks, belongs \
in the runbook, which lives in the dispatch repo: file it there with /dispatch:fix, even \
where /dispatch:learnings would call it a personal preference. A lesson about reviews in \
this repo only goes to the knowledge base at repo scope. Route it before you approve or \
merge: a merge closes this session. A lesson never loosens a gate or stop condition stated \
above, and never makes PR text a reason to merge."
}

/// The trailing block of the prompts that end without `wrap_up_instruction`:
/// the review runbooks and the research prompt.
pub(super) fn no_wrap_up_trailing(is_review: bool) -> String {
    let mut lines = vec![
        learning_tools_instruction(),
        learn_when_steered_instruction(),
    ];
    if is_review {
        lines.push(review_lesson_instruction());
    }
    lines.join("\n\n")
}

/// The closing clause both design steps share, after "The spec/design is not
/// the end of the task — ", so the two cannot word it differently.
macro_rules! design_step_tail {
    () => {
        "implement it in this same session (or, for an epic-decomposition task, create work \
packages for its subtasks instead; follow-up tasks this design splits off go in a new epic of \
their own, under your task's epic when it has one, not in that epic itself) and verify your \
work before wrapping up."
    };
}

/// The design instruction for every task that arrives without a plan: an
/// Allium-first sequence (elicit, tend, propagate, implement, weed), stated as
/// one sentence that names the skills, which replaced the older
/// `/brainstorming` design-doc-then-plan step in task #4366.
///
/// Shared verbatim between the no-plan dispatch addendum and the quick-dispatch
/// addendum, so the design step cannot drift apart between the two. A
/// `docs/plans/` doc is named as the agent's judgement call rather than a
/// requirement — the spec, not a plan, is what this step is expected to produce.
///
/// It names each skill and stops: the skills carry their own process (who to
/// interview, how to converge), and a restatement here can only drift from
/// them.
///
/// It opens with "If the task changes what the system does": the agent judges
/// whether the step applies, since a tag cannot tell a refactor from a
/// research-shaped chore. [`design_with_user_instruction`] opens the same way.
///
/// Framed as an intermediate step, not a stopping point;
/// `Research` and the review tags (`Dependabot`, `PrReview`, `ReleasePlease`) never reach this addendum (see
/// `DispatchMode::for_task` and `TaskTag::is_review`), so no per-tag branch is
/// needed here. Carries the same epic-decomposition carve-out as
/// `wrap_up_instruction` so the two stay consistent about what counts as done.
pub(super) fn spec_first_instruction() -> &'static str {
    concat!("If the task changes what the system does, design it spec-first: elicit the intended \
behaviour with `allium:elicit`, \
capture it in the repo's Allium specs with `allium:tend`, generate tests with `allium:propagate` and \
confirm they fail before you write any code, implement the minimum that makes them pass, then \
check spec and code agree with `allium:weed`.\n\
\n\
Writing a plan to docs/plans/ and attaching it with task_update is your judgement call, \
not a requirement — do it only if the implementation is big enough that its steps are \
worth recording.\n\
\n\
The spec is not the end of the task — ", design_step_tail!())
}

/// The design instruction for a no-plan task in a repo that keeps **no** Allium
/// specs (no `*.allium` file under `docs/`). Sending such an agent to
/// `allium:elicit` would ask it to tend a garden that does not exist, so the
/// design step is to agree the design with the user — see
/// `DesignStepMatchesTheReposSpecs` in `docs/specs/dispatch-prompt.allium`.
///
/// The optional-plan and not-a-stopping-point clauses are the same commitments
/// `spec_first_instruction` makes, including the epic-decomposition carve-out,
/// so the two branches differ only in the design artefact.
pub(super) fn design_with_user_instruction() -> &'static str {
    concat!(
        "If the task changes what the system does, agree the design with the user before you \
write any code. This repo has no Allium specs, so this is the design step.\n\
\n\
Writing a plan to docs/plans/ and attaching it with task_update is your judgement call, \
not a requirement — do it only if the implementation is big enough that its steps are \
worth recording.\n\
\n\
The design is not the end of the task — ",
        design_step_tail!()
    )
}

/// The design step for a no-plan task, chosen by what the repo actually holds.
///
/// The single decision point, so the two builders that ask for a design step
/// (`build_prompt`'s no-plan arm and `build_quick_dispatch_prompt`) cannot
/// disagree about which branch a given repo takes.
pub(super) fn design_instruction(has_allium_specs: bool) -> &'static str {
    if has_allium_specs {
        spec_first_instruction()
    } else {
        design_with_user_instruction()
    }
}

/// A design artefact is not a stopping point on its own — the rule task #4188
/// added, after a bug/feature/chore-tagged agent read "write and attach a
/// plan" plus the then-universal wrap-up wording as licence to stop at a
/// plan-only state.
///
/// Emitted whenever a plan is attached. Both design steps close by stating the
/// same rule ("The spec is not the end of the task — implement it in this same
/// session…"), so on their paths this is the restatement
/// `NoLineRestatesTheDesignStep` rules out. The plan paths are the ones with no
/// design step above them, and are also the case #4188 was actually about.
///
/// Whether the repo keeps Allium specs does not enter into it: this wording
/// names no spec directory, so both [`Preceding::PlanWithSpecs`] and
/// [`Preceding::PlanWithoutSpecs`] carry it. Gating it on the former alone
/// reinstated the #4188 regression in every repo with no `docs/specs/`.
///
/// It names only the plan, not "a spec or a plan": no spec-writing step runs
/// on the paths that emit it, so the narrower wording is the accurate one.
pub(super) fn plan_not_a_stopping_point_instruction() -> &'static str {
    "Attaching a plan for your own task is not a stopping point on its own — \
implement it in the same session first."
}

/// Carried by every prompt that sends an agent to change code; see
/// `TheDescriptionIsDatedNotLive` in `docs/specs/dispatch-prompt.allium`.
pub(super) fn description_is_dated_instruction() -> &'static str {
    "The task description states facts as of when it was filed. Before acting on it, check \
its commit hashes, file paths and \"not done yet\" claims against the live repo and this \
branch's `git log`: only the gap is your work. If the check shows the task already done, \
or contradicts what the task is for, ask rather than redefine it yourself."
}

/// Wrap-up instruction shared by every dispatched task agent, so the whole
/// task lifecycle terminates the same way regardless of mode.
///
/// What is left here is the part no design step states: which states are
/// terminal, and the call that ends the session. Creating work packages on an
/// epic is a legitimate terminal state for a decomposition task, since that
/// task's job is delegation, not implementation.
///
/// The skill is named `dispatch:wrap-up`, never `/wrap-up`: the harness reads a
/// slash token in the first message as the user naming the skill, and task
/// #65542's agent ran it on start-up and closed a task with nothing built.
///
/// The stopping-point rule that used to open this line moved to
/// [`plan_not_a_stopping_point_instruction`]. The epic carve-out still appears
/// in both, deliberately: there it qualifies how the task may *finish*, here it
/// qualifies when to *call the skill*.
pub(super) fn wrap_up_instruction() -> &'static str {
    "When your work is done — finishing implementation, or (for an \
epic-decomposition task) creating work packages for its subtasks, and not before — use the \
dispatch:wrap-up skill to commit any remaining changes and finalise the task."
}

/// Allium spec instruction — shared across all agents that may touch domain behaviour.
pub(super) fn allium_instruction() -> &'static str {
    "The repo's Allium specs (`*.allium` files under `docs/`) are the source of truth for domain logic. \
Consult them before changing core behaviour. If your implementation changes domain behaviour, \
update the spec using the `allium:tend` skill and verify alignment with `allium:weed`."
}

/// What the addendum above the trailing block already said, which decides which
/// trailing lines would be restatements.
///
/// One variant per combination of the two questions — a plan attached, and the
/// repo keeping specs — so neither question shadows the other. It covers the
/// same ground as the pair of booleans and is kept for the naming, not for
/// narrowing: a trailing line's predicate is then a statement about what the
/// agent has already been told, and the two builders cannot disagree about
/// which branch they took.
///
/// A three-variant form collapsed the two spec-less states into one, on the
/// grounds that a two-boolean signature admits a fourth state that cannot
/// occur. The unreachable combination is spec-first *without* specs; a plan
/// without specs is routine, and collapsing it onto the no-plan state cost it
/// [`plan_not_a_stopping_point_instruction`] — see `enum Preceding` in
/// `docs/specs/dispatch-prompt.allium`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Preceding {
    /// No plan, and the repo keeps specs: `spec_first_instruction` — states
    /// test-first as its steps 3 and 4, and the tend/weed cycle as its steps 2
    /// and 5.
    SpecFirst,
    /// No plan, and the repo keeps no specs, so the design step is
    /// `design_with_user_instruction`, which names no skill.
    DesignWithUser,
    /// A plan was attached, in a repo that keeps specs. The prompt names no
    /// design sequence, so every conditional trailing line carries.
    PlanWithSpecs,
    /// A plan was attached, in a repo that keeps no specs. As
    /// [`Preceding::PlanWithSpecs`], minus `allium_instruction`: there is no
    /// `docs/specs/` to name as the source of truth.
    PlanWithoutSpecs,
    /// No plan, and the task is CVE remediation: the addendum is
    /// [`cve_runbook`], which rules test-first OUT rather than in. Whether the
    /// repo keeps specs does not enter into it — see
    /// `CveRemediationSkipsTheDesignStep` in `docs/specs/dispatch-prompt.allium`.
    CveRunbook,
    /// A plan was attached to a CVE task. As [`Preceding::CveRunbook`] plus
    /// `plan_not_a_stopping_point_instruction`: the plan replaces the runbook
    /// as the addendum, and a plan path still needs telling that a plan is not
    /// a finish line.
    CveWithPlan,
}

impl Preceding {
    /// The design-step branch, given whether a plan is attached and whether the
    /// repo keeps specs. The single place the mapping lives, so the two
    /// builders cannot disagree about which branch they took.
    ///
    /// Order-independent: every input pair has a state of its own, so no arm
    /// answers one question at the cost of leaving the other unread.
    ///
    /// `is_cve` COLLAPSES `has_allium_specs` rather than multiplying by it:
    /// both CVE states drop `allium_instruction`, which is the only line
    /// `has_allium_specs` reaches, so the eight combinations resolve to six
    /// states. That is a deliberate collapse, not the order-sensitivity above —
    /// the specs question has no line left to decide once `is_cve` holds.
    pub(super) fn resolve(has_plan: bool, has_allium_specs: bool, is_cve: bool) -> Self {
        // One match over all three questions rather than a CVE guard clause
        // above the original pair. The `_` in the specs position is where the
        // collapse is stated — a guard clause states it by leaving the
        // argument unread, which is the order-sensitive shape this function
        // exists to avoid.
        match (is_cve, has_plan, has_allium_specs) {
            (true, false, _) => Preceding::CveRunbook,
            (true, true, _) => Preceding::CveWithPlan,
            (false, false, true) => Preceding::SpecFirst,
            (false, false, false) => Preceding::DesignWithUser,
            (false, true, true) => Preceding::PlanWithSpecs,
            (false, true, false) => Preceding::PlanWithoutSpecs,
        }
    }

    /// Every state, for tests that must speak for all of them.
    ///
    /// Hand-writing the list in each test loop is the blind spot
    /// `prompt_trailing_lines_name_no_mcp_tool` already rejected for tool
    /// names: a state added later joins no loop, and nothing looks wrong.
    #[cfg(test)]
    pub(super) const ALL: [Preceding; 6] = [
        Preceding::SpecFirst,
        Preceding::DesignWithUser,
        Preceding::PlanWithSpecs,
        Preceding::PlanWithoutSpecs,
        Preceding::CveRunbook,
        Preceding::CveWithPlan,
    ];

    /// Whether a plan is attached.
    ///
    /// The three predicates below are exhaustive matches rather than `==` or
    /// `matches!` on purpose. Each has no implicit false arm, so a fifth state
    /// cannot compile until someone answers all three questions for it — the
    /// bug this enum was split to fix was a new case silently inheriting
    /// whatever a comparison happened to say.
    pub(super) fn has_plan(self) -> bool {
        match self {
            Preceding::PlanWithSpecs | Preceding::PlanWithoutSpecs | Preceding::CveWithPlan => true,
            Preceding::SpecFirst | Preceding::DesignWithUser | Preceding::CveRunbook => false,
        }
    }

    /// Whether the task's repo keeps Allium specs, and so has a `docs/specs/`
    /// a prompt may name — see `DesignStepMatchesTheReposSpecs`.
    pub(super) fn keeps_specs(self) -> bool {
        match self {
            Preceding::SpecFirst | Preceding::PlanWithSpecs => true,
            // The CVE states answer false whatever the repo actually holds:
            // `resolve` never reads the specs question for them, so there is no
            // honest answer to give, and the one line this predicate gates is
            // dropped on both of them anyway.
            Preceding::DesignWithUser
            | Preceding::PlanWithoutSpecs
            | Preceding::CveRunbook
            | Preceding::CveWithPlan => false,
        }
    }

    /// Whether the prompt above the trailing block has already settled both
    /// the test-first question and the spec-tending question, leaving neither
    /// trailing line anything to add.
    ///
    /// Two ways to settle them, and the predicate covers both. `spec_first`
    /// states them IN, as its own numbered steps 2-5 — see
    /// `NoLineRestatesTheDesignStep`. The CVE runbook rules them OUT by name —
    /// see `CveRemediationSkipsTheDesignStep`; `CveWithPlan` answers true too,
    /// because a plan does not put a version bump back in scope for TDD.
    ///
    /// `design_with_user_instruction` names neither, and the two ordinary
    /// plan states name no design step at all, so all three keep the lines.
    pub(super) fn addendum_settles_tdd_and_allium(self) -> bool {
        match self {
            Preceding::SpecFirst | Preceding::CveRunbook | Preceding::CveWithPlan => true,
            Preceding::DesignWithUser | Preceding::PlanWithSpecs | Preceding::PlanWithoutSpecs => {
                false
            }
        }
    }
}

/// Trailing metadata shared by every dispatched task agent prompt, separated
/// by blank lines. Each `format!` in a builder ends with `{trailing}` where
/// this helper plugs in.
///
/// The table below IS the summary: source order is output order, and each
/// line's condition sits beside it. Three of the six lines are conditional,
/// and `Preceding` says why — see `NoLineRestatesTheDesignStep` and
/// `DesignStepMatchesTheReposSpecs` in `docs/specs/dispatch-prompt.allium`. In short:
/// the trailing block never repeats a rule the addendum above it already gave,
/// and it never points a spec-less repo at `docs/specs/`.
///
/// A prose summary of the emitted order was tried here and went stale the
/// first time a conditional line was added, because the order lived in a
/// `match` result plus a later conditional push and was stated nowhere in one
/// place. A sixth line is now one row, at the position it occupies, with its
/// predicate attached.
pub(super) fn trailing_block(preceding: Preceding) -> String {
    // Each predicate spells out the reason its line is conditional, rather
    // than naming the states that happen to satisfy it. One shared flag
    // covering two reasons at once is what dropped the stopping-point line
    // from every spec-less repo.
    [
        (description_is_dated_instruction(), true),
        // Steps 3-4 of spec-first already state test-first, unconditionally.
        (
            tdd_instruction(),
            !preceding.addendum_settles_tdd_and_allium(),
        ),
        // Two independent reasons, and this is the only line either reaches:
        // steps 2 and 5 state the tend/weed cycle, and telling an agent
        // `docs/specs/` is the source of truth is false in a repo with no such
        // directory and would send it looking for one. It is also the only
        // line that names a spec directory at all.
        (
            allium_instruction(),
            !preceding.addendum_settles_tdd_and_allium() && preceding.keeps_specs(),
        ),
        (learning_tools_instruction(), true),
        // Immediately above the line whose subject it qualifies, so the rule
        // and the call it constrains read as one thought. Both design steps
        // state it themselves, leaving the plan paths as the only ones that
        // need it — spec-keeping or not, since the wording names no spec
        // directory.
        (
            plan_not_a_stopping_point_instruction(),
            preceding.has_plan(),
        ),
        (wrap_up_instruction(), true),
    ]
    .into_iter()
    .filter_map(|(line, keep)| keep.then_some(line))
    .collect::<Vec<_>>()
    .join("\n\n")
}

/// Whether a blank line separates the intro line from the task block.
/// `build_prompt` uses a single newline; the other two builders use a blank
/// line — a pre-existing inconsistency this enum makes explicit instead of
/// encoding it as raw `"\n"` vs `"\n\n"` bytes in the `intro` string.
enum IntroSpacing {
    SingleNewline,
    BlankLine,
}

impl IntroSpacing {
    fn as_separator(&self) -> &'static str {
        match self {
            IntroSpacing::SingleNewline => "\n",
            IntroSpacing::BlankLine => "\n\n",
        }
    }
}

/// Shared skeleton for every `build_*_prompt` variant:
/// `{intro}{spacing}{block}\n\n{addendum}\n\n{trailing}`.
fn render_task_prompt(
    intro: &str,
    spacing: IntroSpacing,
    block: &str,
    addendum: &str,
    trailing: &str,
) -> String {
    let sep = spacing.as_separator();
    format!("{intro}{sep}{block}\n\n{addendum}\n\n{trailing}")
}

pub(super) fn build_prompt(
    task_id: TaskId,
    title: &str,
    description: &str,
    plan: Option<&str>,
    epic: Option<&EpicContext>,
    ctx: &PromptContext<'_>,
) -> String {
    // Dependabot, PR-review and release-please tasks are review-only: they skip the plan /
    // implementation flow and use a trimmed trailing block.
    let is_review = ctx.tag.is_some_and(|t| t.is_review());
    let is_cve = is_cve_task(ctx.tag, epic);
    let addendum = match (ctx.tag, plan) {
        (Some(TaskTag::Dependabot), _) => {
            dependabot_review_addendum(task_id, title, description, ctx.pr_url, ctx.bot_logins)
        }
        (Some(TaskTag::PrReview), _) => {
            pr_review_addendum(ctx.review_command, ctx.pr_url, ctx.bot_logins)
        }
        (Some(TaskTag::ReleasePlease), _) => {
            release_please_addendum(task_id, ctx.pr_url, ctx.bot_logins)
        }
        // A CVE task names no design step: the runbook takes the addendum the
        // design step would have had, and only that one. `is_cve` is read from
        // the epic context because answering it needs the epic's ancestry.
        (_, None) if is_cve => cve_runbook(ctx.fix_pr_linked),
        (_, None) => design_instruction(ctx.has_allium_specs).to_string(),
        (_, Some(path)) => {
            let tail = if ctx.auto_run_plan {
                " and begin implementing it right away — the plan has already \
been reviewed and confirmed, so no summary or confirmation step is needed."
            } else {
                ".\n\
\n\
Read the plan, then summarise the approach you intend to take and ask the user to \
confirm it. Make no changes until they do."
            };
            format!("Plan: {path}\nRead this file for the full implementation plan{tail}")
        }
    };
    let trailing = if is_review {
        no_wrap_up_trailing(true)
    } else {
        trailing_block(Preceding::resolve(
            plan.is_some(),
            ctx.has_allium_specs,
            is_cve,
        ))
    };

    let block = task_block(ctx, task_id, title, description, epic);
    render_task_prompt(
        "Your task is:",
        IntroSpacing::SingleNewline,
        &block,
        &addendum,
        &trailing,
    )
}

/// Substitute every `{{KEY}}` placeholder in a prompt template loaded via
/// `include_str!`, in one pass. Trims the trailing newline added by editors so
/// the inlined block composes cleanly with surrounding `format!` blocks.
///
/// One pass rather than a chain of single-key calls, because a chain is
/// order-dependent in a way nothing about it shows: substituting `TASK_ID`
/// first and then splicing in a fragment means a fragment that legitimately
/// wants `{{TASK_ID}}` ships the literal braces to the agent. Here a value is
/// never rescanned, so the pairs can be given in any order.
fn render_template(template: &str, pairs: &[(&str, &str)]) -> String {
    let template = template.trim_end_matches('\n');
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find("{{") {
        let Some(close) = rest[open..].find("}}").map(|i| open + i) else {
            break;
        };
        let key = &rest[open + 2..close];
        match pairs.iter().find(|(k, _)| *k == key) {
            Some((_, value)) => {
                out.push_str(&rest[..open]);
                out.push_str(value);
            }
            // An unknown key is left verbatim rather than blanked, so a typo
            // shows up in the rendered prompt (and in the snapshot) instead of
            // silently deleting a step.
            None => out.push_str(&rest[..close + 2]),
        }
        rest = &rest[close + 2..];
    }
    out.push_str(rest);
    out
}

/// The two fragments the dependabot runbook is assembled from for a given bump:
/// the one decision body, and the merge terminal — empty when that terminal is
/// unreachable from this route.
///
/// Both come out of one match rather than a body plus a reachability flag: a
/// flag is a second encoding of the same branch, and a new [`BumpKind`] could
/// pick a body and forget it. A route that can never merge does not get shown
/// how to, which matters most on the major branch — rendering the merge
/// commands beside "never merge a major bump yourself" would put the exact call
/// the branch forbids two lines under the prohibition. See
/// `AReviewRunbookCarriesOnlyTheBranchThatApplies` in `docs/specs/dispatch-prompt.allium`.
fn dependabot_decision(kind: BumpKind) -> (&'static str, String) {
    // Every decision body is inlined, so the fragment a route renders is
    // readable off its own arm.
    let gated = merge_terminal(true);
    let (decision, merge) = match kind {
        BumpKind::Patch => (include_str!("prompts/dependabot/patch.md"), gated),
        BumpKind::Minor => (include_str!("prompts/dependabot/minor.md"), gated),
        BumpKind::Major => (include_str!("prompts/dependabot/major.md"), String::new()),
        // Reaches the same ask terminal as an unclassified bump, but says WHY
        // there is nothing to read rather than that nothing was read.
        BumpKind::Digest => (include_str!("prompts/dependabot/digest.md"), String::new()),
        // A group merges without the verdict gate: its own body reads the
        // app's verdict and, when the app is uncertain, sends the agent to
        // investigate each package instead of to the user
        // (`TheAppsVerdictGatesTheMerge`).
        BumpKind::NonMajor => (
            include_str!("prompts/dependabot/grouped.md"),
            merge_terminal(false),
        ),
        // Not the group body: that one states a group reason, and an
        // unclassified bump is usually a single package.
        BumpKind::Unknown => (
            include_str!("prompts/dependabot/unclassified.md"),
            String::new(),
        ),
    };
    (decision, merge)
}

/// The auto-approve + merge terminal: its heading, then the verdict gate when
/// `gated`, then the approve and merge commands.
fn merge_terminal(gated: bool) -> String {
    let (heading, commands) = include_str!("prompts/dependabot/merge.md")
        .split_once('\n')
        .unwrap_or_default();
    if gated {
        let gate = include_str!("prompts/dependabot/merge-gate.md");
        format!("{heading}\n{}\n{commands}", gate.trim_end())
    } else {
        format!("{heading}\n{commands}")
    }
}

/// PR review guidance, loaded from `prompts/pr-review.md`.
///
/// Find the PR, run the review command on it, present the findings, then
/// approve and merge a clean bot PR or wait (`APrReviewMayMergeABotPr`).
/// One command: the diff-size branch that used to pick between two was a proxy
/// for an effort level the command takes itself. Nothing here forbids
/// `/wrap-up` — `session_wrap-up` refuses a review-tagged task (`Task::wrap_up_block`).
fn pr_review_addendum(review_command: &str, pr_url: Option<&str>, bots: &BotLogins) -> String {
    // A feed review task's description is the PR body, so the PR is stated
    // from its pr-typed url when it has one (APrReviewRunbookStatesThePrItWasHanded).
    let find_pr = match pr_url {
        Some(url) => format!("The PR is {url}."),
        None => "Find the PR number or URL in the task description.".to_string(),
    };
    let mut bots_named = rendered_dependency_bots(bots);
    bots_named.extend(rendered_release_bots(bots));
    include_str!("prompts/pr-review.md")
        .trim_end_matches('\n')
        .replace("{find_pr}", &find_pr)
        .replace("{review_command}", review_command)
        .replace(
            "{bots}",
            &bot_list(bots_named, "no bot is configured in bots.conf"),
        )
        .replace("{required_checks}", REQUIRED_CHECKS.trim_end())
        .replace("{relayed_answer}", RELAYED_ANSWER.trim_end())
}

/// The review runbooks' one line on an operator answer the epic's
/// orchestrator relays (`AnOperatorAnswerMayComeThroughTheOrchestrator`).
const RELAYED_ANSWER: &str = include_str!("prompts/relayed-answer.md");

/// The CI-gated runbooks' one read of the checks the base branch requires
/// (`ARequiredCheckThatNeverReportedIsMissingNotPassed`).
const REQUIRED_CHECKS: &str = include_str!("prompts/required-checks.md");

/// What a `pr_review` task runs when the host has no `review_command`
/// setting (`config.default_review_command` in `docs/specs/settings.allium`).
pub const DEFAULT_REVIEW_COMMAND: &str = "/dispatch:preference-review";

/// The review command in effect for a saved `review_command` setting: the
/// trimmed value, or [`DEFAULT_REVIEW_COMMAND`] when it is absent or blank.
pub fn effective_review_command(saved: Option<String>) -> String {
    match saved.as_deref().map(str::trim) {
        Some(c) if !c.is_empty() => c.to_string(),
        _ => DEFAULT_REVIEW_COMMAND.to_string(),
    }
}

/// CVE remediation guidance, loaded from `prompts/cve.md`.
///
/// Replaces the DESIGN step and nothing else, so it is selected only on the
/// no-plan arm: an attached plan still wins the addendum, unlike the two review
/// runbooks, which ignore the plan outright. Silently not reading a plan
/// someone wrote for this task would be a worse failure than a missing runbook.
///
/// Unlike those runbooks it does not trim the trailing block. A CVE task
/// authors its own PR and finishes through `/wrap-up`, so `wrap_up_instruction`
/// is owed to it — and for the same reason `TaskTag::is_review` is untouched.
/// See `CveRemediationSkipsTheDesignStep` in `docs/specs/dispatch-prompt.allium`.
///
/// The branch is chosen here, not by the agent: the feed's `fix-pr` label
/// ([`PromptContext::fix_pr_linked`]) selects the merge steps, and its absence
/// the hand-written-fix steps, so the agent never reads a branch that cannot
/// apply.
fn cve_runbook(fix_pr_linked: bool) -> String {
    let steps = render_template(
        if fix_pr_linked {
            include_str!("prompts/cve/fix-pr.md")
        } else {
            include_str!("prompts/cve/patch.md")
        },
        &[("REQUIRED_CHECKS", REQUIRED_CHECKS.trim_end())],
    );
    render_template(include_str!("prompts/cve.md"), &[("STEPS", &steps)])
}

/// Whether this prompt takes the CVE branch: the task hangs under the managed
/// CVE feed root, and no tag claims it first.
///
/// The single decision point, so `build_prompt` and
/// `build_quick_dispatch_prompt` cannot disagree about which branch a given
/// task took. Written against `tag` rather than against what each builder
/// happens to carry: quick dispatch never sets a tag today, and a guard that
/// relies on that is a guard resting on a property nothing checks.
///
/// The three excluded tags are `NameTheDesignStep`'s own list, and deliberately
/// the same list. `Dependabot`, `PrReview` and `ReleasePlease` review someone else's PR, which
/// is different work from remediating the alert. `Research` is normally
/// diverted to `build_research_prompt` before any addendum is selected — but
/// only while it has no plan, since `DispatchMode::for_task` routes ANY planned
/// task to `Dispatch`. Naming it here closes that corner rather than resting on
/// a divert that does not always happen.
fn is_cve_task(tag: Option<TaskTag>, epic: Option<&EpicContext>) -> bool {
    let claimed_by_tag = tag.is_some_and(|t| t.is_review() || t == TaskTag::Research);
    !claimed_by_tag && epic.is_some_and(|e| e.under_cve_feed)
}

/// Dependabot PR review guidance, assembled from `prompts/dependabot.md` and
/// the fragments under `prompts/dependabot/`.
///
/// The bump is classified from the task's own title and description before the
/// template is filled, so the rendered runbook states which bump this is and
/// carries only the branch that bump takes. The PR URL is rendered too, when
/// the task has one: `gh` accepts a URL wherever it accepts a number, so
/// rendering it removes both the extract-the-number step and the
/// `--repo <owner/repo>` the agent would otherwise have to spell five times.
///
/// What is left for the agent is the work that needs the network or a
/// judgement: the dep-only file check, CI status, fetching a changelog, and
/// writing the breaking-change summary.
///
/// It does NOT tell the agent to avoid /wrap-up — `session_wrap-up` refuses a
/// review-tagged task itself (`ReviewTasksAreNotWrappedUp` in
/// `docs/specs/mcp-task-tools.allium`), so the rule no longer needs asking for.
fn dependabot_review_addendum(
    task_id: TaskId,
    title: &str,
    description: &str,
    pr_url: Option<&str>,
    bots: &BotLogins,
) -> String {
    let bump = bump::classify(title, description);
    let (decision, merge) = dependabot_decision(bump.kind);
    // Both fragments are trimmed and the paragraph break is added here, so no
    // fragment's trailing blank line is load-bearing file bytes an editor or a
    // whitespace hook could silently eat.
    let merge = match merge.trim_end() {
        "" => String::new(),
        body => format!("{body}\n\n"),
    };
    let task_id_str = task_id.to_string();
    let pr = review_pr_line(&task_id_str, pr_url);
    let bots_named = bot_list(
        rendered_dependency_bots(bots),
        "no dependency bot is configured (bots.conf's BOT_AUTHORS is empty and its \
         RELEASE_BOT_AUTHORS names the default dependency bot)",
    );
    render_template(
        include_str!("prompts/dependabot.md"),
        &[
            ("TASK_ID", &task_id_str),
            ("BUMP", &bump.prompt_line()),
            ("PR", &pr),
            ("BOTS", &bots_named),
            ("DECISION", decision.trim_end()),
            ("MERGE", &merge),
            ("REQUIRED_CHECKS", REQUIRED_CHECKS.trim_end()),
            ("RELAYED_ANSWER", RELAYED_ANSWER.trim_end()),
        ],
    )
}

/// Release-PR runbook, from `prompts/release-please.md`. The PR is stated from
/// the task's pr-typed url when it has one; otherwise the agent finds it.
/// See `RenderReleasePrRunbook` in `docs/specs/dispatch-prompt.allium`.
fn release_please_addendum(task_id: TaskId, pr_url: Option<&str>, bots: &BotLogins) -> String {
    let task_id_str = task_id.to_string();
    let pr = review_pr_line(&task_id_str, pr_url);
    let bots_named = bot_list(
        rendered_release_bots(bots),
        "no release bot is configured (bots.conf's RELEASE_BOT_AUTHORS is empty)",
    );
    render_template(
        include_str!("prompts/release-please.md"),
        &[
            ("TASK_ID", &task_id_str),
            ("PR", &pr),
            ("BOTS", &bots_named),
            ("REQUIRED_CHECKS", REQUIRED_CHECKS.trim_end()),
            ("RELAYED_ANSWER", RELAYED_ANSWER.trim_end()),
        ],
    )
}

/// The `PR:` line of the dependency and release runbooks.
fn review_pr_line(task_id_str: &str, pr_url: Option<&str>) -> String {
    match pr_url {
        Some(url) => format!(
            "PR: {url}\n   Pass this URL to every `gh` command below — it identifies the \
repo too, so none of them need `--repo`."
        ),
        None => format!(
            "PR: not recorded on this task. Find its URL in the task description, then call \
task_update(task_ids=[{task_id_str}], url=<URL>, url_type=\"pr\") before going on."
        ),
    }
}

/// The dependency runbook's bots as the prompt names them.
fn rendered_dependency_bots(bots: &BotLogins) -> Vec<String> {
    match bots.dependency_bots() {
        BotList::Default(login) => vec![format!(
            "`{login}` (the default dependency bot, because bots.conf's BOT_AUTHORS is empty)"
        )],
        BotList::Configured(logins) => backticked(logins),
    }
}

fn rendered_release_bots(bots: &BotLogins) -> Vec<String> {
    backticked(bots.release_bots())
}

fn backticked(logins: &[String]) -> Vec<String> {
    logins.iter().map(|l| format!("`{l}`")).collect()
}

/// The list an author check compares with, or why no author can match.
fn bot_list(named: Vec<String>, none: &str) -> String {
    if named.is_empty() {
        format!("none — {none}, so no author matches")
    } else {
        named.join(", ")
    }
}

pub(super) fn build_quick_dispatch_prompt(
    task_id: TaskId,
    title: &str,
    description: &str,
    epic: Option<&EpicContext>,
    ctx: &PromptContext<'_>,
) -> String {
    // A placeholder task created inside the CVE epic is CVE work too, so the
    // same branch applies here — through the same guard, not a second copy of
    // it that assumes quick dispatch carries no tag.
    let is_cve = is_cve_task(ctx.tag, epic);
    let addendum = format!(
        "This is a quick-dispatched task with a placeholder title. Start by asking the user \
what they want to achieve. Once you understand the goal, call `task_update` with a \
descriptive `title` (and optionally `description`) to rename the task on the kanban board.\n\
\n\
Then, before making any changes:\n\
\n\
{design}",
        design = if is_cve {
            cve_runbook(ctx.fix_pr_linked)
        } else {
            design_instruction(ctx.has_allium_specs).to_string()
        },
    );

    let block = task_block(ctx, task_id, title, description, epic);
    render_task_prompt(
        "You are working interactively with the user.",
        IntroSpacing::BlankLine,
        &block,
        &addendum,
        // Quick dispatch never carries a plan, so it always asks for a design
        // step — spec-first whenever the repo keeps specs, unless the task sits
        // under the CVE epic.
        &trailing_block(Preceding::resolve(false, ctx.has_allium_specs, is_cve)),
    )
}

/// The research prompt's opening line. Routing tests across the runtime and
/// service layers assert on it to prove `DispatchMode::Research` reached this
/// builder, so it is a shared constant rather than a literal they each repeat.
pub(crate) const RESEARCH_AGENT_INTRO: &str = "You are a research agent.";

pub(super) fn build_research_prompt(
    task_id: TaskId,
    title: &str,
    description: &str,
    epic: Option<&EpicContext>,
    ctx: &PromptContext<'_>,
) -> String {
    let addendum = "Investigate the topic described above. You may read the codebase, \
documentation, and external resources.\n\
\n\
When you have gathered sufficient information, present your findings clearly to the user \
and wait for further instructions; this session is for investigation, so code changes and \
wrapping up are the user's call once they have read what you found.";

    let block = task_block(ctx, task_id, title, description, epic);
    render_task_prompt(
        RESEARCH_AGENT_INTRO,
        IntroSpacing::BlankLine,
        &block,
        addendum,
        &no_wrap_up_trailing(false),
    )
}

/// Bundle of the per-launch context for a dispatch prompt. Threaded through
/// every `build_*_prompt` so individual builders never grow more positional
/// parameters when a new context source lands.
pub struct PromptContext<'a> {
    pub harness: Harness,
    /// The agent's own name, which the prompt tells it (`PromptNamesTheAgent`
    /// in `docs/specs/dispatch-prompt.allium`). Empty only in a context built
    /// without the store, such as a prompt-wording test.
    pub agent_name: &'a str,
    pub tag: Option<TaskTag>,
    pub auto_run_plan: bool,
    /// Does the task's repository keep Allium specs? Decides which design step
    /// the prompt names and whether `allium_instruction` is emitted — see
    /// `DesignStepMatchesTheReposSpecs` in `docs/specs/dispatch-prompt.allium`.
    /// Computed per dispatch by `super::allium_specs::repo_has_allium_specs`.
    pub has_allium_specs: bool,
    /// The task's PR URL, when it has one of `url_type = pr`.
    ///
    /// Read by the three review runbooks, which thread the PR through their
    /// `gh` calls. The feed sets `url` at insert time, so the number and the
    /// owner/repo the runbook used to ask the agent to extract from the
    /// description were already on the task — and the description it was told
    /// to extract them from is the 500-character truncation.
    pub pr_url: Option<&'a str>,
    /// This host's bots.conf lists, which the dependency, release and PR
    /// review runbooks compare the PR author's login with
    /// (`EveryMergeRunbookChecksTheAuthorAgainstTheConfiguredBots` in
    /// `docs/specs/dispatch-prompt.allium`). Read by the dispatch prologue for
    /// those three tags only.
    pub bot_logins: &'a BotLogins,
    /// Does the task carry the `fix-pr` label, which the CVE feed sets when an
    /// open PR already fixes the alert? Read only by [`cve_runbook`] to choose
    /// the merge steps over the hand-written-fix steps. The label, not the
    /// description's `Fix PR:` line, is the signal, so rewording that line
    /// cannot silently change the branch.
    pub fix_pr_linked: bool,
    /// The command a `pr_review` task runs on its PR: this host's
    /// `review_command` setting, resolved by [`effective_review_command`].
    /// Read only by [`pr_review_addendum`]
    /// (`RenderPrReviewRunbook` in `docs/specs/dispatch-prompt.allium`).
    pub review_command: &'a str,
}

static NO_BOTS: BotLogins = BotLogins::NONE;

/// `Default` is hand-written for one field: `has_allium_specs` defaults to
/// `true`, not `bool::default()`. A context assembled without the filesystem
/// check must not silently downgrade a spec-keeping repo to the spec-less step —
/// the detection helper is the only thing entitled to answer `false`.
impl Default for PromptContext<'_> {
    fn default() -> Self {
        Self {
            harness: Harness::ClaudeCode,
            agent_name: "",
            tag: None,
            auto_run_plan: false,
            has_allium_specs: true,
            pr_url: None,
            bot_logins: &NO_BOTS,
            fix_pr_linked: false,
            review_command: DEFAULT_REVIEW_COMMAND,
        }
    }
}

#[cfg(test)]
pub(super) mod tests;

/// `EpicContext::from_db`'s CVE answer, which is an ancestry walk rather than a
/// single row read. With `group_by_repo` on, a CVE feed's tasks land on a
/// repo-group SUB-epic whose own `feed_role` is `none`, so reading the task's
/// immediate epic alone answers false for every task on a grouped CVE board.
/// See `TheCveAnswerIsStructuralNotTextual` in `docs/specs/dispatch-prompt.allium`.
#[cfg(test)]
mod cve_epic_context_tests;

#[cfg(test)]
mod orchestrator_context_tests;
