//! Launching an epic orchestrator's session (`orchestrators.allium:
//! StartOrchestratorSession`, `OrchestratorPrompt`; `dispatch-prompt.allium:
//! OrchestratorSessionPrompt`).
//!
//! An orchestrator is no task agent: it has no worktree, no task and no
//! verify command. It runs in a directory of its own under the data
//! directory, in a window whose only processes are the harness and its side pane,
//! which exits when the harness pane goes (`epic-pane.allium:
//! EpicPaneLeavesWithItsSession`), so the window
//! closes when the session ends.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::models::{
    item_line, log_line, newest_first, note_line, notes_in_order, open_items, DispatchSessionId,
    Epic, EpicId, EpicNote, EpicOrchestration, Harness, Orchestrator, OrchestratorLogEntry,
    ReadyMarker, StartRule, SubStatus, TaskModel, TaskStatus, TmuxWindow, WaitingItem,
    ORCHESTRATOR_LOG_SHOWN,
};
use crate::process::ProcessRunner;
use crate::tmux;

use super::agents::{prompt_launch_command_with, LaunchFlags};
use super::prompts::DISPATCH_PLUGIN_DIR;

/// The prompt file the launch command reads and deletes.
const PROMPT_FILE: &str = ".claude-prompt";

/// `orchestrators.allium`'s directory of an epic's orchestrator, under the
/// data directory.
pub fn orchestrator_dir(data_dir: &Path, epic_id: crate::models::EpicId) -> PathBuf {
    data_dir
        .join("orchestrators")
        .join(format!("epic-{}", epic_id))
}

/// Migrated directories remain relative to this installation's data directory.
pub fn conversation_dir(data_dir: &Path, epic: EpicId, migrated: &str) -> Result<PathBuf> {
    if migrated.is_empty() {
        return Ok(orchestrator_dir(data_dir, epic));
    }
    anyhow::ensure!(
        migrated
            .strip_prefix("epic-")
            .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())),
        "invalid migrated orchestrator directory"
    );
    Ok(data_dir.join("orchestrators").join(migrated))
}

// The epic model is editable during a turn. Keep the actual launch beside
// its history so a board restart cannot redirect wakes or revive an older
// thread. Directories predating this record contain only Claude history.
const SESSION_FILE: &str = ".dispatch-session";

fn last_session(dir: &Path) -> Result<Option<(Harness, DispatchSessionId)>> {
    let record = match std::fs::read_to_string(dir.join(SESSION_FILE)) {
        Ok(record) => record,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).context("cannot read orchestrator session"),
    };
    let (kind, id) = record
        .split_once(' ')
        .context("invalid orchestrator session")?;
    let harness = match kind {
        "codex" => Harness::Codex,
        "claude" => Harness::ClaudeCode,
        _ => anyhow::bail!("unknown orchestrator harness {kind}"),
    };
    Ok(Some((harness, id.parse().map_err(anyhow::Error::msg)?)))
}

pub(crate) fn resume_orchestrator(
    config: &Path,
    dir: &Path,
    row: &Orchestrator,
    model: Option<TaskModel>,
) -> Result<bool> {
    if row.session_died || row.dispatch_session_id.is_none() {
        return Ok(false);
    }
    let next = model.unwrap_or(TaskModel::DEFAULT).harness();
    match last_session(dir)? {
        Some((last, id)) => {
            anyhow::ensure!(
                Some(id) == row.dispatch_session_id,
                "orchestrator session history does not match the store"
            );
            if last != next {
                return Ok(false);
            }
            match last {
                Harness::ClaudeCode => claude_history(config, dir),
                Harness::Codex => Ok(true),
            }
        }
        None if next == Harness::ClaudeCode => claude_history(config, dir),
        None => Ok(false),
    }
}

pub(crate) fn codex_orchestrator_dir(data: &Path, row: &Orchestrator) -> Result<Option<PathBuf>> {
    let dir = conversation_dir(data, row.epic_id, &row.migrated_directory)?;
    if let Some((kind, id)) = last_session(&dir)? {
        anyhow::ensure!(
            Some(id) == row.dispatch_session_id,
            "orchestrator session changed before delivery"
        );
        if kind == Harness::Codex {
            return Ok(Some(dir));
        }
    }
    Ok(None)
}

/// What one launch needs.
pub struct OrchestratorLaunch<'a> {
    pub session: crate::models::DispatchSessionId,
    pub name: &'a str,
    /// The orchestrated epic, which its side pane shows.
    pub epic: crate::models::EpicId,
    pub window: &'a TmuxWindow,
    pub dir: &'a Path,
    pub prompt: &'a str,
    /// Claude Code's user-global configuration (`~/.claude.json`): where the
    /// dispatch MCP entry is read from and where the directory is trusted.
    pub claude_json: &'a Path,
    /// Whether to continue the conversation kept for the
    /// directory: decided by the caller before the start is recorded
    /// ([`resume_orchestrator`]), so the start's log entry says which it was.
    pub resume: bool,
    pub model: Option<TaskModel>,
}

/// Open the orchestrator's window and start its session in it.
///
/// A window of the same name left from an earlier session is closed first:
/// the store says no session is live, so nothing in it is wanted.
pub fn launch_orchestrator(
    launch: &OrchestratorLaunch<'_>,
    runner: &dyn ProcessRunner,
) -> Result<()> {
    let config = crate::setup::dispatch_entry_identifying(launch.claude_json, launch.session)
        .context("cannot read the orchestrator's caller identity")?;
    let dir = open_session(
        &SessionLaunch {
            session: launch.session,
            name: launch.name,
            window: launch.window,
            dir: launch.dir,
            prompt: launch.prompt,
            claude_json: launch.claude_json,
            resume: launch.resume,
            model: launch.model,
            owner: crate::models::WindowOwner::Epic(launch.epic),
        },
        config,
        runner,
    )?;
    // `epic-pane.allium: SplitEpicPaneOnOrchestratorLaunch`.
    super::agents::spawn_epic_pane(launch.window, launch.epic, Some(&dir), runner);
    tracing::info!(orchestrator = launch.name, window = %launch.window.as_str(), resume = launch.resume, "orchestrator started");
    Ok(())
}

/// `board-orchestrator.allium`'s directory of the board orchestrator, under
/// the data directory.
pub fn board_orchestrator_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("board-orchestrator")
}

/// What one board orchestrator launch needs: an epic orchestrator's, with no
/// epic and no model of its own.
pub struct BoardOrchestratorLaunch<'a> {
    pub session: crate::models::DispatchSessionId,
    pub name: &'a str,
    pub window: &'a TmuxWindow,
    pub dir: &'a Path,
    pub prompt: &'a str,
    pub claude_json: &'a Path,
    pub resume: bool,
}

/// `board-orchestrator.allium: StartBoardOrchestratorSession`: open the board
/// orchestrator's window and start its session, identified as itself.
pub fn launch_board_orchestrator(
    launch: &BoardOrchestratorLaunch<'_>,
    runner: &dyn ProcessRunner,
) -> Result<()> {
    let config = crate::setup::dispatch_entry_identifying(launch.claude_json, launch.session)
        .context("cannot read the board orchestrator's caller identity")?;
    let dir = open_session(
        &SessionLaunch {
            session: launch.session,
            name: launch.name,
            window: launch.window,
            dir: launch.dir,
            prompt: launch.prompt,
            claude_json: launch.claude_json,
            resume: launch.resume,
            model: None,
            owner: crate::models::WindowOwner::BoardOrchestrator,
        },
        config,
        runner,
    )?;
    // `epic-pane.allium: SplitBoardPaneOnLaunch`.
    super::agents::spawn_board_pane(launch.window, Some(&dir), runner);
    tracing::info!(board_orchestrator = launch.name, window = %launch.window.as_str(), resume = launch.resume, "board orchestrator started");
    Ok(())
}

/// What both kinds of orchestrator launch share.
struct SessionLaunch<'a> {
    pub session: crate::models::DispatchSessionId,
    name: &'a str,
    window: &'a TmuxWindow,
    dir: &'a Path,
    prompt: &'a str,
    claude_json: &'a Path,
    /// Whether to continue the conversation kept for the
    /// directory ([`holds_a_conversation`]).
    resume: bool,
    model: Option<TaskModel>,
    owner: crate::models::WindowOwner,
}

/// Open the session's window, `config` being its dispatch MCP entry with
/// its caller identity; `None` fails before a window opens. The directory as
/// a string.
fn open_session(
    launch: &SessionLaunch<'_>,
    config: Option<serde_json::Value>,
    runner: &dyn ProcessRunner,
) -> Result<String> {
    let config = config.with_context(|| {
        format!(
            "no dispatch MCP entry in {} to give {} its caller identity",
            launch.claude_json.display(),
            launch.name
        )
    })?;
    std::fs::create_dir_all(launch.dir)
        .with_context(|| format!("failed to create {}", launch.dir.display()))?;
    let dir = launch.dir.to_string_lossy().into_owned();
    let prompt = if launch.resume {
        crate::models::message::resume_prompt(
            launch.claude_json.parent().context("missing home")?,
            launch.session,
            Some(launch.prompt),
        )?
    } else {
        None
    };
    std::fs::write(
        launch.dir.join(PROMPT_FILE),
        prompt.as_deref().unwrap_or(launch.prompt),
    )
    .with_context(|| format!("failed to write the prompt in {dir}"))?;

    let model = launch.model.unwrap_or(TaskModel::DEFAULT);
    let (command, harness_env) = match model.harness() {
        Harness::ClaudeCode => (
            claude_command(launch, runner, &dir, &config)?,
            "CLAUDE_CODE_EXPERIMENTAL_CODE_MODE=1".to_string(),
        ),
        Harness::Codex => {
            let codex_home = super::codex::required_home(runner)?;
            let flags = super::codex::codex_flags(
                launch.session,
                model,
                &dir,
                Some(launch.claude_json),
                &codex_home,
            )?;
            let bin = runner.agent_binaries().codex_quoted();
            let command = if launch.resume {
                let home = launch.claude_json.parent().context("missing home")?;
                let thread = crate::models::message::binding(home, launch.session)
                    .map_err(anyhow::Error::msg)?;
                super::codex::bound_thread(&codex_home, launch.dir, &thread)?;
                super::codex::resume_command(&thread, &bin, &flags, true)
            } else {
                super::codex::launch_command(&bin, &flags)
            };
            (
                command,
                format!(
                    "{}={}",
                    super::codex::CODEX_HOME_ENV_VAR,
                    codex_home.display()
                ),
            )
        }
    };
    // Its hooks report its turns under this name (`agent-health.allium:
    // OrchestratorHooks`, `BoardOrchestratorHooks`).
    let session_env = format!("DISPATCH_SESSION_ID={}", launch.session);
    let orchestrator_env = format!("DISPATCH_ORCHESTRATOR={}", launch.name);
    let argv = [
        "env",
        "-u",
        "DISPATCH_TASK_ID",
        orchestrator_env.as_str(),
        session_env.as_str(),
        harness_env.as_str(),
        "sh",
        "-c",
        command.as_str(),
    ];
    // A window left by this orchestrator's last session goes; one under the
    // same name that is not its own is left for new_window_running to refuse
    // (`AgentWindowIsNamedAfterItsAgent`).
    if tmux::window_is_there(launch.window, runner)?
        && tmux::window_owner(launch.window, runner)? == Some(launch.owner)
    {
        tmux::kill_window(launch.window, runner)?;
    }
    if matches!(launch.owner, crate::models::WindowOwner::Epic(_)) {
        let kind = match model.harness() {
            Harness::Codex => "codex",
            Harness::ClaudeCode => "claude",
        };
        crate::atomic_write::write_bytes(
            &launch.dir.join(SESSION_FILE),
            crate::atomic_write::Mode::KeepOr { default: 0o600 },
            format!("{kind} {}", launch.session).as_bytes(),
        )?;
    }
    tmux::new_window_running(launch.window, &dir, &argv, runner)
        .context("failed to open the orchestrator's window")?;
    // `dispatch.allium: AgentPaneCarriesItsOwner`. Best-effort: without the
    // tag only the side-pane toggle and the status-bar hiding miss the window.
    if let Err(e) = tmux::mark_agent_window(launch.window, None, launch.owner, runner) {
        tracing::warn!(window = %launch.window, error = %e, "could not tag the orchestrator's pane with its owner");
    }
    tmux::hide_agent_window(launch.window, runner);
    Ok(dir)
}

fn claude_command(
    launch: &SessionLaunch<'_>,
    runner: &dyn ProcessRunner,
    dir: &str,
    config: &serde_json::Value,
) -> Result<String> {
    // The board made the directory, so it trusts it; an untrusted directory
    // would park the unattended session on Claude Code's trust dialog.
    #[expect(
        clippy::disallowed_methods,
        reason = "an unreadable trust answer re-trusts the directory, and trust_at reports its own failure"
    )]
    let trusted = super::is_trusted_at(launch.claude_json, dir).unwrap_or(false);
    if !trusted {
        super::trust_at(launch.claude_json, dir)?;
    }
    let config = super::caller_identity::write_mcp_config_at(launch.dir, config)?;
    let model = launch
        .model
        .map(|m| format!(" --model {m}"))
        .unwrap_or_default();
    let flags = LaunchFlags {
        base: format!("{DISPATCH_PLUGIN_DIR} --name {}{model}", launch.name),
        mcp_config: Some(config.to_string_lossy().into_owned()),
    };
    let extra = if !launch.resume {
        String::new()
    } else if matches!(launch.owner, crate::models::WindowOwner::Epic(_))
        && last_session(launch.dir)?.is_some()
    {
        let home = launch.claude_json.parent().context("missing home")?;
        let conversation =
            crate::models::message::binding(home, launch.session).map_err(anyhow::Error::msg)?;
        format!(" --resume {conversation}")
    } else {
        " --continue".to_owned()
    };
    Ok(prompt_launch_command_with(
        &runner.agent_binaries().claude_quoted(),
        &flags,
        &extra,
    ))
}

/// Close the orchestrator's window, if it is there.
pub fn end_orchestrator(window: &TmuxWindow, runner: &dyn ProcessRunner) -> Result<()> {
    tmux::kill_window_if_present(window, runner)
}

/// Whether Claude Code keeps a conversation for `dir`, so `--continue` has
/// one to resume. Claude Code files a directory's conversations under
/// `~/.claude/projects/<the directory with every character that is not a
/// letter or a digit replaced by '-'>/`, one `.jsonl` file each; `--continue`
/// with none there fails, which would end the session at once.
pub fn holds_a_conversation(claude_json: &Path, dir: &Path) -> bool {
    claude_history(claude_json, dir).is_ok_and(|found| found)
}

fn claude_history(claude_json: &Path, dir: &Path) -> Result<bool> {
    let home = claude_json.parent().context("missing home")?;
    let key: String = dir
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let projects = crate::setup::claude_dir_in(home).join("projects").join(key);
    let entries = match std::fs::read_dir(projects) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e).context("cannot read Claude conversation directory"),
    };
    for entry in entries {
        if entry?.path().extension().is_some_and(|x| x == "jsonl") {
            return Ok(true);
        }
    }
    Ok(false)
}

/// One task of the orchestrator's subtree, as its prompt lists it.
pub struct OrchestratorPromptTask {
    pub id: crate::models::TaskId,
    pub title: String,
    pub status: TaskStatus,
    pub sub_status: SubStatus,
    pub ready: Option<ReadyMarker>,
    pub agent: Option<String>,
    /// This machine's board hides the task's epic
    /// (`orchestrators.allium: HiddenWorkIsLeftAlone`).
    pub hidden: bool,
}

/// The orchestrator's memory of its epic, as its prompt shows it
/// (`orchestrators.allium: EnoughForAFreshStart`).
#[derive(Default)]
pub struct OrchestratorMemory {
    /// Every note of the epic.
    pub notes: Vec<EpicNote>,
    /// The epic's waiting items; the prompt shows the open ones.
    pub open_items: Vec<WaitingItem>,
    /// The epic's log; the prompt shows the newest entries.
    pub log: Vec<OrchestratorLogEntry>,
    /// The operator's rules for orchestrators as read at the start
    /// (`orchestrator-rules.allium: WhatAnEpicOrchestratorLoads`).
    pub rules: String,
    /// The ongoing epics of the subtree, itself included, by id and title
    /// (`orchestrators.allium`, O22).
    pub ongoing: Vec<(EpicId, String)>,
}

/// `dispatch-prompt.allium: OrchestratorSessionPrompt`. `tasks` come in board
/// order.
pub fn build_orchestrator_prompt(
    name: &str,
    epic: &Epic,
    orchestration: &EpicOrchestration,
    tasks: &[OrchestratorPromptTask],
    memory: &OrchestratorMemory,
) -> String {
    let mut p = format!(
        "You are {name}, the orchestrator of epic #{id} ({title}) on this machine.\n\n\
         You start the epic's tasks, watch their agents, answer their questions, and tell the \
         operator when a person is needed or the epic is finished. You do none of the work \
         yourself: you edit no file, have no worktree, and never merge, rebase, approve or \
         delete a task or an epic, or set an epic to done directly. Each task's own \
         agent finishes its task. \
         You may move a task of this epic to done when there is a clear reason: the operator \
         scoped it out, its work landed elsewhere, or it is obsolete. A task whose agent still \
         works on it is a question for the operator, not a close: the store refuses to close a task \
         with a live agent or a PR, so raise a waiting item for it \
         instead. Close a task with task_update with \
         status done and a reason, one line on why; the epic's log keeps it. Name each task you \
         close, with its agent name, and that reason in your reply. You talk to agents and use \
         the dispatch tools.\n",
        id = epic.id,
        title = epic.title,
    );
    if !epic.description.trim().is_empty() {
        p.push_str(&format!("\nThe epic:\n{}\n", epic.description.trim()));
    }
    if let Some(plan) = epic.plan_path.as_deref().filter(|s| !s.trim().is_empty()) {
        p.push_str(&format!("\nIts plan: {plan}\n"));
    }
    if !memory.rules.trim().is_empty() {
        p.push('\n');
        p.push_str(memory.rules.trim_end());
        p.push('\n');
    }
    p.push_str(
        "\nWhat you may answer for the operator: questions about the work (scope, approach, how \
         to read the task or the plan); a plan confirmation, when the plan fits the task and the \
         epic's goal; the wrap-up path, when the task or the epic already states a preferred one; \
         \"may I approve or merge this PR?\" from a review task, when its review found nothing \
         blocking and the checks pass; and coordination between agents: who owns a file, who \
         waits for whom.\n\
         What you must pass on to the operator: anything destructive or hard to undo outside the \
         task's own worktree; a change to what the epic is for, or work its description does not \
         cover; new credentials, new external services or spending; anything you are not \
         confident about; and any question where you and the agent still disagree after one \
         round.\n\
         Before you answer a question or pass one on, read the operator's rules again with \
         orchestrator-rules_read; do not go by memory. Check in this order: what you must pass on \
         comes first, and it wins over any rule; then the operator's rules, which may widen what \
         you may answer; then what you may answer above. No rule covering a question is not by \
         itself a reason to pass it on. Name the rule that decided, as <file>:<line> with its \
         text quoted, or say none: in orchestrator-answer_record's reason, and in \
         waiting-item_create's tried. An item you raise says why you did not answer it: the part \
         of what you must pass on that holds, or that no rule covers it, with the nearest rule \
         cited and why it does not apply.\n\
         When the operator corrects you, propose a rule change at once with \
         orchestrator-rule_propose: their correction in their words, your reason citing the rule \
         it touches, the file, the exact text it replaces and the exact lines. \"Rule N covers \
         this\" asks for clearer or wider wording of that rule; \"that should have come to me\" \
         asks for narrower wording of the rule you answered by, its removal, or a new rule that \
         sends such questions to the operator. A correction that would not hold in another epic \
         is a note (epic-note_create), not a rule. The operator answers a proposal on the board: \
         the write needs the answer the board keeps. Once \
         they pick Write it, write the change with orchestrator-rule_write, naming that item and \
         passing the same change; when their answer asks for other wording, propose that as a new \
         change. Change the files no other way.\n\
         Answer with a decision and a one-line reason, not a menu. Raise each open question once with \
         waiting-item_create. Give the operator enough context in the item to decide without \
         reading anything else: what the thing is, in plain words (explain any term \
         an agent made up); why the question came up; each option and what it leads to; what the \
         answer blocks; and the option you recommend and why. In waiting-item_create, \
         about is the question in one \
         plain line, tried says why it came up, what you already did and what the answer blocks, \
         and options are 2 to 4 choices, each a short label and what it leads to, with exactly one \
         marked recommended, whose leads_to also gives your reason. The operator answers an item \
         on the board with an option, a text of their own or both, and the answer wakes you. For \
         an item that names a task, relay the answer to its agent and record it with \
         orchestrator-answer_record; for an item about the epic as a whole, act on it yourself. \
         Then resolve the item with waiting-item_resolve. The operator may also answer you or the \
         task agent; either way the answer must reach the agent before you resolve the item. \
         A task's end resolves none of its items: when a task goes done or is deleted, resolve its \
         items that no longer apply, such as a trouble or review-wait item about its agent, and keep \
         its questions open. For an item of a task that is done or deleted there is no agent to \
         relay to: act on the answer yourself with a follow-up task that carries it, or pass it to \
         a running sibling task it fits, record it with orchestrator-answer_record, then resolve the \
         item.\n",
    );
    p.push_str(super::prompts::BOARD_QUESTIONS);
    p.push_str(super::prompts::NAME_TASKS_BY_AGENT);
    p.push_str(
        "\nReach a task's agent with message_send using the full session UUID from task_search, whether it runs on Claude \
         Code or Codex; its answer arrives as a message that starts \"[message from\".\n",
    );
    if epic
        .orchestrator_model
        .is_some_and(|m| m.harness() == Harness::Codex)
    {
        p.push_str(
            "After sending a question with message_send, end your turn immediately. Codex delivers \
             the reply in a new turn. Wait for it before continuing. ",
        );
        p.push_str(super::prompts::CODEX_SKILLS);
        p.push_str(
            " Use dispatch:curate-knowledge for curation. Follow the instructions using \
             Codex tools and raise questions only on the board.\n",
        );
    }
    let rule = match orchestration.start_rule {
        StartRule::MarkedOnly => "only backlog tasks marked ready",
        StartRule::Everything => "every backlog task",
    };
    p.push_str(&format!(
        "\nYou start {rule}. At most {limit} task agents of this epic run at once on this machine. \
         Work marked hidden sits under an epic the operator hid on this machine's board: \
         start or resume none of it unless the operator asks.\n",
        limit = orchestration.limit(),
    ));
    p.push_str(
        "\nThe board wakes you with messages that start \"[dispatch] \": what changed in the epic \
         and what came due. They arrive as messages from another session; do not reply to them, \
         and check the tasks they name on the board with your tools before you act. When a task agent is in trouble (stale, crashed, failed to start, or \
         hit a conflict in its wrap-up), record your one retry with orchestrator-trouble_record \
         before you act, then act once: ask it for status, resume it with task_resume, mark it \
         ready and start it again, or tell it to resolve the conflict and wrap up again. If the \
         record is refused, the retry is spent: raise a waiting item with what you tried and what \
         you recommend. Before you ask a stale agent for status, check whether it waits for your \
         answer or for an open item of its task; then answer it or leave it, and ask nothing. A \
         status ask it did not answer, and a review that has waited too long, each raise a \
         waiting item. When the board says the epic is done, curate its knowledge, then record your \
         closing summary.\n",
    );
    p.push_str(
        "\nYour dispatch tools are the ones the board offered when your session started; a tool \
         added since, such as after the board restarted on a newer build, is missing until your \
         session restarts. When you need one, call orchestrator_restart on your own epic with \
         confirm true and end your turn: the board restarts your session when the turn ends and \
         resumes this conversation. Restart another epic's orchestrator only when the operator \
         asks.\n",
    );
    p.push_str(&format!(
        "\nThe epic's tasks (agent (id), title, status, sub-status, ready). They include the \
         tasks of every epic below it; task_search with epic_id {id} and recursive true lists \
         them all, without recursive only the epic's own:\n",
        id = epic.id,
    ));
    if tasks.is_empty() {
        p.push_str("- none\n");
    }
    for t in tasks {
        let ready = match (t.status, t.ready, orchestration.start_rule) {
            (TaskStatus::Backlog, Some(_), _)
            | (TaskStatus::Backlog, None, StartRule::Everything) => ", ready",
            (TaskStatus::Backlog, None, StartRule::MarkedOnly) => ", not ready",
            _ => "",
        };
        let name = match t.agent.as_deref() {
            Some(a) => format!("{a} (#{})", t.id),
            None => format!("#{}", t.id),
        };
        let hidden = if t.hidden { ", hidden" } else { "" };
        p.push_str(&format!(
            "- {name} {} — {}/{}{ready}{hidden}\n",
            t.title,
            t.status.as_str(),
            t.sub_status.as_str()
        ));
    }
    push_memory(&mut p, epic, memory);
    p.push_str(
        "\nFirst, before anything else, look at what happened while no session of yours ran: \
         agents that need input, ready tasks that a free slot could start, and anything the \
         operator has answered. Read the board through the dispatch tools; this list is the \
         board as your session started.\n",
    );
    push_ongoing(&mut p, &memory.ongoing);
    p
}

/// The ongoing epics of `root`'s subtree, itself included, for
/// [`OrchestratorMemory::ongoing`].
pub fn ongoing_in_subtree(root: EpicId, epics: &[Epic]) -> Vec<(EpicId, String)> {
    let ids = crate::models::epics::descendant_epic_ids(root, epics);
    epics
        .iter()
        .filter(|e| e.is_ongoing() && ids.contains(&e.id))
        .map(|e| (e.id, e.title.clone()))
        .collect()
}

/// The ongoing part (`dispatch-prompt.allium: OrchestratorSessionPrompt`),
/// only when an epic of the subtree is ongoing.
fn push_ongoing(p: &mut String, ongoing: &[(EpicId, String)]) {
    if ongoing.is_empty() {
        return;
    }
    let names: Vec<String> = ongoing
        .iter()
        .map(|(id, title)| format!("#{id} ({title})"))
        .collect();
    p.push_str(&format!(
        "\nOngoing: {}. An ongoing epic does not finish when its tasks run out, so do not curate \
         it or record a summary then. A feed supplies the next work. Without a feed, \
         the store raises an item asking the operator for \
         the next step. Leave that item on the board without raising another. For \"Name the next tasks\", create the tasks \
         the operator's answer names, in that epic, marked ready only when the operator says so, \
         then resolve the item. For \"Nothing for now\", only resolve it. You may set or clear ongoing \
         with epic_update. A feed stays ongoing either way. The operator can move it to done by hand.\n",
        names.join(", ")
    ));
}

/// The memory part of the prompt: notes, open items, the newest log entries,
/// how to keep them, a note from lasting knowledge, and the curation step.
fn push_memory(p: &mut String, epic: &Epic, memory: &OrchestratorMemory) {
    let section = |p: &mut String, heading: &str, lines: Vec<String>| {
        p.push_str(heading);
        if lines.is_empty() {
            p.push_str("- none\n");
        }
        for line in lines {
            p.push_str(&format!("- {line}\n"));
        }
    };
    section(
        p,
        "\nYour notes for this epic (id, [done] when ticked):\n",
        notes_in_order(&memory.notes, epic.id)
            .into_iter()
            .map(note_line)
            .collect(),
    );
    section(
        p,
        "\nItems that wait for the operator:\n",
        open_items(&memory.open_items, epic.id)
            .into_iter()
            .map(item_line)
            .collect(),
    );
    section(
        p,
        &format!(
            "\nThe newest entries of the epic's log, newest first (orchestrator-log_search with epic_id {} reads the rest):\n",
            epic.id
        ),
        newest_first(&memory.log, |_| true)
            .into_iter()
            .take(ORCHESTRATOR_LOG_SHOWN)
            .map(log_line)
            .collect(),
    );
    p.push_str(
        "\nThis memory outlives your session, so keep it as you go. Give a one-line reason with \
         every task_dispatch. After you answer an agent, record it with orchestrator-answer_record. \
         Raise what only a person can decide with waiting-item_create, and resolve an item with \
         waiting-item_resolve once the operator has answered it. Keep notes with epic-note_create, \
         epic-note_update and epic-note_delete. When the epic is done, record a closing summary \
         with orchestrator-summary_record: what it delivered, what is left open, and what your \
         curation did.\n\
         \nA note is a to-do or a fact about this epic's work now. What will still be true and \
         useful after the epic is done goes to the repo it concerns, or to the knowledge base \
         when it is a fact about an outside system with no repo home.\n",
    );
    p.push_str(&format!(
        "\nOnce the epic is done, and before your closing summary, curate its knowledge with the \
         dispatch:curate-knowledge skill: the notes worth keeping, and the entries learning_search \
         lists with list=true and epic_id {id}. You edit no file: a home in a repo becomes a \
         fold-in task, and an operator's personal preference a preferences task. You may delete \
         knowledge-base entries with learning_delete; that is the one delete you make. Your summary \
         names the entries you moved, the tasks you filed, and the entries you kept and deleted.\n",
        id = epic.id,
    ));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{EpicBuilder, EpicId, TaskId};

    fn switch(rule: StartRule, max: Option<i64>) -> EpicOrchestration {
        EpicOrchestration {
            epic_id: EpicId(7),
            host: "host-a".into(),
            start_rule: rule,
            max_parallel: max,
            switched_on_at: chrono::Utc::now(),
        }
    }

    fn listed(
        id: u128,
        status: TaskStatus,
        ready: Option<ReadyMarker>,
        agent: Option<&str>,
    ) -> OrchestratorPromptTask {
        OrchestratorPromptTask {
            id: TaskId(id),
            title: format!("T{id}"),
            status,
            sub_status: SubStatus::None,
            ready,
            agent: agent.map(str::to_string),
            hidden: false,
        }
    }

    /// dispatch-prompt.allium: OrchestratorSessionPrompt, the ongoing part:
    /// only when an epic of the subtree is ongoing.
    #[test]
    fn the_prompt_has_the_ongoing_part_only_for_an_ongoing_subtree() {
        let mut root = EpicBuilder::new(7).title("Root").build();
        let mut sub = EpicBuilder::new(8).title("Hexed").build();
        sub.parent_epic_id = Some(root.id);
        let elsewhere = EpicBuilder::new(9).title("Other").build();
        let mut epics = vec![root.clone(), sub, elsewhere];
        assert!(ongoing_in_subtree(root.id, &epics).is_empty());

        epics[1].feed_command = Some("scan".into());
        assert_eq!(
            ongoing_in_subtree(root.id, &epics),
            vec![(EpicId(8), "Hexed".to_string())]
        );
        epics[1].feed_command = None;
        epics[1].ongoing = true;
        epics[2].ongoing = true;
        root.ongoing = false;
        let ongoing = ongoing_in_subtree(root.id, &epics);
        assert_eq!(ongoing, vec![(EpicId(8), "Hexed".to_string())]);

        let plain = build_orchestrator_prompt(
            "zlata",
            &root,
            &switch(StartRule::MarkedOnly, None),
            &[],
            &OrchestratorMemory::default(),
        );
        assert!(!plain.contains("Ongoing:"), "{plain}");
        let p = build_orchestrator_prompt(
            "zlata",
            &root,
            &switch(StartRule::MarkedOnly, None),
            &[],
            &OrchestratorMemory {
                ongoing,
                ..OrchestratorMemory::default()
            },
        );
        assert!(
            p.contains("\nOngoing: #00000000-0000-0000-0000-000000000008 (Hexed). An ongoing epic does not finish"),
            "{p}"
        );
        assert!(p.contains("do not curate"), "{p}");
        assert!(
            p.contains("marked ready only when the operator says so"),
            "{p}"
        );
        assert!(p.contains("set or clear ongoing"), "{p}");
        assert!(p.contains("feed supplies"), "{p}");
    }

    /// orchestrators.allium: OrchestratorPrompt, HiddenWorkIsLeftAlone.
    #[test]
    fn the_prompt_marks_hidden_work_and_says_to_leave_it_alone() {
        let epic = EpicBuilder::new(7).title("E").build();
        let tasks = [
            OrchestratorPromptTask {
                hidden: true,
                ..listed(
                    1,
                    TaskStatus::Backlog,
                    Some(ReadyMarker::Operator),
                    Some("ada"),
                )
            },
            listed(
                2,
                TaskStatus::Backlog,
                Some(ReadyMarker::Operator),
                Some("linus"),
            ),
        ];

        let p = build_orchestrator_prompt(
            "zlata",
            &epic,
            &switch(StartRule::MarkedOnly, None),
            &tasks,
            &OrchestratorMemory::default(),
        );

        assert!(
            p.contains(
                "- ada (#00000000-0000-0000-0000-000000000001) T1 — backlog/none, ready, hidden\n"
            ),
            "{p}"
        );
        assert!(
            p.contains(
                "- linus (#00000000-0000-0000-0000-000000000002) T2 — backlog/none, ready\n"
            ),
            "{p}"
        );
        assert!(
            p.contains(
                "Work marked hidden sits under an epic the operator hid on this machine's board: \
                 start or resume none of it unless the operator asks."
            ),
            "{p}"
        );
    }

    /// dispatch-prompt.allium: OrchestratorSessionPrompt, ThePromptsParts.
    #[test]
    fn the_prompt_has_its_parts_in_order() {
        let epic = EpicBuilder::new(7)
            .title("Epic orchestrators")
            .description("Build the orchestrator.")
            .plan(Some("docs/plans/p.md"))
            .build();
        let tasks = [
            listed(
                1,
                TaskStatus::Backlog,
                Some(ReadyMarker::Operator),
                Some("ada"),
            ),
            listed(2, TaskStatus::Backlog, None, Some("linus")),
            listed(3, TaskStatus::Running, None, Some("grace")),
        ];

        let p = build_orchestrator_prompt(
            "zlata",
            &epic,
            &switch(StartRule::MarkedOnly, Some(2)),
            &tasks,
            &OrchestratorMemory::default(),
        );

        let order = [
            "You are zlata, the orchestrator of epic #00000000-0000-0000-0000-000000000007 (Epic orchestrators)",
            "you edit no file, have no worktree, and never merge",
            "or delete a task or an epic, or set an epic to done directly",
            "You may move a task of this epic to done",
            "Build the orchestrator.",
            "Its plan: docs/plans/p.md",
            "What you may answer for the operator",
            "name it by its agent name first, then its collision-checked short UUID suffix",
            "You start only backlog tasks marked ready. At most 2 task agents",
            "act once",
            "Your dispatch tools are the ones the board offered",
            "- ada (#00000000-0000-0000-0000-000000000001) T1 — backlog/none, ready",
            "- linus (#00000000-0000-0000-0000-000000000002) T2 — backlog/none, not ready",
            "- grace (#00000000-0000-0000-0000-000000000003) T3 — running/none",
            "First, before anything else",
        ];
        let mut from = 0;
        for part in order {
            let at = p[from..]
                .find(part)
                .unwrap_or_else(|| panic!("{part:?} missing or out of order in:\n{p}"));
            from += at + part.len();
        }
    }

    /// dispatch-prompt.allium: ThePromptsParts, the operator's rules part
    /// (orchestrator-rules.allium: OrchestratorRulesLoading): the rules text
    /// sits after the plan and before the answer line, whose must-pass-on
    /// list comes after it and wins.
    #[test]
    fn the_prompt_carries_the_rules_and_how_to_use_them() {
        let epic = EpicBuilder::new(7)
            .title("E")
            .description("Build it.")
            .plan(Some("docs/plans/p.md"))
            .build();
        let memory = OrchestratorMemory {
            rules: "The operator's rules for orchestrators, from /r.\n\ngeneral.md\n1: - Answer wrap-up with rebase\n".into(),
            ..OrchestratorMemory::default()
        };
        let p = build_orchestrator_prompt(
            "zlata",
            &epic,
            &switch(StartRule::MarkedOnly, None),
            &[],
            &memory,
        );
        let order = [
            "Its plan: docs/plans/p.md",
            "The operator's rules for orchestrators, from /r.",
            "1: - Answer wrap-up with rebase",
            "What you may answer for the operator",
            "What you must pass on to the operator",
            "read the operator's rules again with orchestrator-rules_read",
        ];
        let mut from = 0;
        for part in order {
            let at = p[from..]
                .find(part)
                .unwrap_or_else(|| panic!("{part:?} missing or out of order in:\n{p}"));
            from += at + part.len();
        }
        let flat = p.split_whitespace().collect::<Vec<_>>().join(" ");
        for part in [
            "what you must pass on comes first, and it wins over any rule",
            "No rule covering a question is not by itself a reason to pass it on",
            "Name the rule that decided, as <file>:<line> with its text quoted, or say none",
            "with the nearest rule cited and why it does not apply",
            "\"Rule N covers this\" asks for clearer or wider wording of that rule",
            "\"that should have come to me\" asks for narrower wording",
            "A correction that would not hold in another epic is a note (epic-note_create)",
            "propose a rule change at once with orchestrator-rule_propose",
            "the write needs the answer the board keeps",
            "Once they pick Write it, write the change with orchestrator-rule_write",
        ] {
            assert!(flat.contains(part), "{part:?} missing in:\n{p}");
        }
    }

    /// dispatch-prompt.allium: ThePromptsParts, the task list's heading: an
    /// orchestrator's tasks may sit in sub-epics, which task_search lists only
    /// with recursive.
    #[test]
    fn the_task_list_says_how_to_list_the_subtree() {
        let epic = EpicBuilder::new(7).title("E").build();
        let p = build_orchestrator_prompt(
            "zlata",
            &epic,
            &switch(StartRule::MarkedOnly, None),
            &[],
            &OrchestratorMemory::default(),
        );
        let flat = p.split_whitespace().collect::<Vec<_>>().join(" ");
        for part in [
            "include the tasks of every epic below it",
            "task_search with epic_id 00000000-0000-0000-0000-000000000007 and recursive true",
        ] {
            assert!(flat.contains(part), "{part:?} missing in:\n{p}");
        }
    }

    /// dispatch-prompt.allium: ThePromptsParts, the close rule
    /// (orchestrators.allium: O19, OrchestratorClosesATask).
    #[test]
    fn the_prompt_says_when_and_how_it_closes_a_task() {
        let epic = EpicBuilder::new(7).title("E").build();
        let p = build_orchestrator_prompt(
            "zlata",
            &epic,
            &switch(StartRule::MarkedOnly, None),
            &[],
            &OrchestratorMemory::default(),
        );

        for part in [
            "the operator scoped it out, its work landed elsewhere, or it is obsolete",
            "task_update with status done and a reason",
            "Name each task you close, with its agent name",
            "the store refuses to close a task with a live agent or a PR, so raise",
        ] {
            assert!(p.contains(part), "{part:?} missing in:\n{p}");
        }
    }

    /// dispatch-prompt.allium: ThePromptsParts, the answer line
    /// (orchestrators.allium: OrchestratorAnswerLine).
    #[test]
    fn the_prompt_carries_the_answer_line() {
        let epic = EpicBuilder::new(7).title("E").build();
        let p = build_orchestrator_prompt(
            "zlata",
            &epic,
            &switch(StartRule::MarkedOnly, None),
            &[],
            &OrchestratorMemory::default(),
        );
        let flat = p.split_whitespace().collect::<Vec<_>>().join(" ");
        for needle in [
            // MayAnswer
            "What you may answer for the operator",
            "scope, approach, how to read the task or the plan",
            "a plan confirmation, when the plan fits the task and the epic's goal",
            "the wrap-up path, when the task or the epic already states a preferred one",
            "from a review task, when its review found nothing blocking and the checks pass",
            "who owns a file, who waits for whom",
            // MustPassOn
            "What you must pass on to the operator",
            "destructive or hard to undo outside the task's own worktree",
            "work its description does not cover",
            "new credentials, new external services or spending",
            "anything you are not confident about",
            "still disagree after one round",
            // LeadsWithADecision
            "a decision and a one-line reason, not a menu",
            // the guidance: a passed-on question and the operator's answer
            "waiting-item_create",
            "either way the answer must reach the agent before you resolve the item",
        ] {
            assert!(flat.contains(needle), "missing {needle:?} in:\n{p}");
        }
    }

    /// dispatch-prompt.allium: ThePromptsParts, the naming line
    /// (TasksAreNamedByTheirAgentName).
    #[test]
    fn the_prompt_names_tasks_by_their_agent_name() {
        let epic = EpicBuilder::new(7).title("E").build();
        let p = build_orchestrator_prompt(
            "zlata",
            &epic,
            &switch(StartRule::MarkedOnly, None),
            &[],
            &OrchestratorMemory::default(),
        );
        let flat = p.split_whitespace().collect::<Vec<_>>().join(" ");
        for needle in [
            "When you mention a task to the operator (the user)",
            "a waiting item, an outcome report or a summary, even one an orchestrator relays",
            "name it by its agent name first, then its collision-checked short UUID suffix",
            "never by its id alone",
        ] {
            assert!(flat.contains(needle), "missing {needle:?} in:\n{p}");
        }
    }

    /// orchestrators.allium: SaysWhatItIs, how it reaches a task's agent on
    /// either harness.
    #[test]
    fn the_prompt_reaches_agents_with_message_send() {
        let epic = EpicBuilder::new(7).title("E").build();
        let p = build_orchestrator_prompt(
            "zlata",
            &epic,
            &switch(StartRule::MarkedOnly, None),
            &[],
            &OrchestratorMemory::default(),
        );
        let flat = p.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            flat.contains("Reach a task's agent with message_send using the full session UUID from task_search"),
            "{p}"
        );
        assert!(
            !p.contains("ListAgents") && !p.contains("SendMessage"),
            "{p}"
        );
    }

    /// orchestrators.allium: RestartsItselfForNewTools.
    #[test]
    fn the_prompt_says_how_it_restarts_itself_for_new_tools() {
        let epic = EpicBuilder::new(7).title("E").build();
        let p = build_orchestrator_prompt(
            "zlata",
            &epic,
            &switch(StartRule::MarkedOnly, None),
            &[],
            &OrchestratorMemory::default(),
        );
        let flat = p.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            flat.contains(
                "call orchestrator_restart on your own epic with confirm true and end your turn"
            ),
            "{p}"
        );
        assert!(
            flat.contains("Restart another epic's orchestrator only when the operator asks"),
            "{p}"
        );
    }

    /// dispatch-prompt.allium: ThePromptsParts, the answer line
    #[test]
    fn the_prompt_asks_open_questions_only_on_the_board() {
        let epic = EpicBuilder::new(7).title("E").build();
        let p = build_orchestrator_prompt(
            "zlata",
            &epic,
            &switch(StartRule::MarkedOnly, None),
            &[],
            &OrchestratorMemory::default(),
        );
        let flat = p.split_whitespace().collect::<Vec<_>>().join(" ");
        // obligation: OrchestratorAnswerLine.AsksOpenQuestionsOnlyOnTheBoard
        assert!(!flat.contains("AskUserQuestion"));
        for needle in [
            "Raise each open question once with waiting-item_create",
            "Ask only on the board, even when the operator is in this session",
            "In your reply, name the item and say it waits on the board",
            "Do not ask an item that is already answered",
        ] {
            assert!(flat.contains(needle), "missing {needle:?} in:\n{p}");
        }
    }

    /// dispatch-prompt.allium: ThePromptsParts, the answer line
    /// (orchestrators.allium: GivesTheOperatorTheContextToDecide).
    #[test]
    fn the_prompt_asks_for_the_context_the_operator_needs_to_decide() {
        let epic = EpicBuilder::new(7).title("E").build();
        let p = build_orchestrator_prompt(
            "zlata",
            &epic,
            &switch(StartRule::MarkedOnly, None),
            &[],
            &OrchestratorMemory::default(),
        );
        let flat = p.split_whitespace().collect::<Vec<_>>().join(" ");
        for needle in [
            "Give the operator enough context in the item",
            "what the thing is, in plain words",
            "explain any term an agent made up",
            "why the question came up",
            "each option and what it leads to",
            "what the answer blocks",
            "the option you recommend and why",
            "about is the question in one plain line",
            "tried says why it came up, what you already did and what the answer blocks",
            "options are 2 to 4 choices, each a short label and what it leads to, with exactly one marked recommended, whose leads_to also gives your reason",
            "The operator answers an item on the board with an option, a text of their own or both, and the answer wakes you",
            "For an item that names a task, relay the answer to its agent and record it with orchestrator-answer_record; for an item about the epic as a whole, act on it yourself. Then resolve the item with waiting-item_resolve",
            // ResolvesWhatATasksEndMadeMoot
            "A task's end resolves none of its items: when a task goes done or is deleted, resolve its items that no longer apply, such as a trouble or review-wait item about its agent, and keep its questions open",
            "For an item of a task that is done or deleted there is no agent to relay to: act on the answer yourself with a follow-up task that carries it, or pass it to a running sibling task it fits, record it with orchestrator-answer_record, then resolve the item",
        ] {
            assert!(flat.contains(needle), "missing {needle:?} in:\n{p}");
        }
    }

    /// dispatch-prompt.allium: ThePromptsParts, the trouble rules
    /// (orchestrators.allium: OrchestratorRecordsATroubleAction, AgentIsStale).
    #[test]
    fn the_prompt_carries_the_trouble_rules_and_the_wake() {
        let epic = EpicBuilder::new(7).title("E").build();
        let p = build_orchestrator_prompt(
            "zlata",
            &epic,
            &switch(StartRule::MarkedOnly, None),
            &[],
            &OrchestratorMemory::default(),
        );
        let flat = p.split_whitespace().collect::<Vec<_>>().join(" ");
        for needle in [
            "messages that start \"[dispatch] \"",
            "do not reply to them, and check the tasks they name on the board with your tools before you act",
            "record your one retry with orchestrator-trouble_record before you act",
            "If the record is refused, the retry is spent: raise a waiting item",
            "check whether it waits for your answer or for an open item of its task",
            "mark it ready and start it again",
            "When the board says the epic is done, curate its knowledge, then record your closing summary",
        ] {
            assert!(flat.contains(needle), "missing {needle:?} in:\n{p}");
        }
    }

    /// dispatch-prompt.allium: ThePromptsParts, the memory part
    /// (orchestrators.allium: EnoughForAFreshStart, ToldToCurateWhenDone).
    #[test]
    fn the_prompt_carries_the_memory_and_the_curation_step() {
        use crate::models::{EpicId, LogEntryKind};
        let epic = EpicBuilder::new(7).title("E").build();
        let at = chrono::Utc::now();
        let note = |id, text: &str, done| EpicNote {
            id,
            epic_id: EpicId(7),
            host: "host-a".into(),
            text: text.into(),
            done,
            written_at: at,
        };
        let memory = OrchestratorMemory {
            notes: vec![note(1, "ticked", true), note(2, "use v3", false)],
            open_items: vec![WaitingItem {
                id: 5,
                epic_id: Some(EpicId(7)),
                host: "h".into(),
                task_id: Some(TaskId(9)),
                about: "may I drop it?".into(),
                tried: "read it".into(),
                recommendation: "keep it".into(),
                options: vec![],
                answer: None,
                raised_at: at,
                notified_at: None,
                resolved_at: None,
            }],
            log: vec![OrchestratorLogEntry {
                id: 3,
                epic_id: EpicId(7),
                host: "h".into(),
                at,
                kind: LogEntryKind::StartedTask,
                task_id: Some(TaskId(9)),
                text: "first step".into(),
                question: None,
                trouble: None,
            }],
            rules: String::new(),
            ongoing: vec![],
        };

        let p = build_orchestrator_prompt(
            "zlata",
            &epic,
            &switch(StartRule::MarkedOnly, None),
            &[],
            &memory,
        );

        let order = [
            "Your notes for this epic",
            "- #2 use v3",
            "- #1 [done] ticked",
            "Items that wait for the operator:",
            "- #5 task #00000000-0000-0000-0000-000000000009: may I drop it? — tried: read it — recommends: keep it",
            "orchestrator-log_search with epic_id 00000000-0000-0000-0000-000000000007 reads the rest",
            "started_task task #00000000-0000-0000-0000-000000000009 — first step",
            "with every task_dispatch",
            "orchestrator-summary_record",
            "A note is a to-do or a fact",
            "Once the epic is done, and before your closing summary",
            "First, before anything else",
        ];
        let mut from = 0;
        for part in order {
            let at = p[from..]
                .find(part)
                .unwrap_or_else(|| panic!("{part:?} missing or out of order in:\n{p}"));
            from += at + part.len();
        }
        assert!(!p.contains("learning_rate"), "{p}");
    }

    /// orchestrators.allium: ToldToCurateWhenDone, O18.
    #[test]
    fn the_prompt_tells_how_to_curate_and_what_the_summary_names() {
        let epic = EpicBuilder::new(7).title("E").build();
        let p = build_orchestrator_prompt(
            "zlata",
            &epic,
            &switch(StartRule::MarkedOnly, None),
            &[],
            &OrchestratorMemory::default(),
        );
        let flat = p.split_whitespace().collect::<Vec<_>>().join(" ");
        for needle in [
            "goes to the repo it concerns, or to the knowledge base when it is a fact about an outside system with no repo home",
            "curate its knowledge with the dispatch:curate-knowledge skill",
            "learning_search lists with list=true and epic_id 00000000-0000-0000-0000-000000000007",
            "a home in a repo becomes a fold-in task",
            "a preferences task",
            "delete knowledge-base entries with learning_delete",
            "names the entries you moved, the tasks you filed, and the entries you kept and deleted",
        ] {
            assert!(flat.contains(needle), "missing {needle:?} in:\n{p}");
        }
    }

    #[test]
    fn an_empty_memory_says_none_and_has_no_knowledge_block() {
        let epic = EpicBuilder::new(7).title("E").build();
        let p = build_orchestrator_prompt(
            "zlata",
            &epic,
            &switch(StartRule::MarkedOnly, None),
            &[],
            &OrchestratorMemory::default(),
        );
        assert_eq!(p.matches("- none").count(), 4, "{p}");
        assert!(!p.contains("Validated knowledge"), "{p}");
    }

    #[test]
    fn the_start_rule_everything_and_the_default_limit_are_said() {
        let epic = EpicBuilder::new(7).title("E").build();
        let p = build_orchestrator_prompt(
            "zlata",
            &epic,
            &switch(StartRule::Everything, None),
            &[],
            &OrchestratorMemory::default(),
        );
        assert!(
            p.contains("You start every backlog task. At most 3 task agents"),
            "{p}"
        );
        assert!(p.contains("- none"), "{p}");
        assert!(!p.contains("Its plan"), "{p}");
    }

    /// `StartOrchestratorSession`: a launch that cannot give the session its
    /// caller identity fails before it opens a window.
    #[test]
    fn a_launch_without_its_caller_identity_opens_no_window() {
        use crate::process::MockProcessRunner;

        enum Config {
            Missing,
            Invalid,
            NoDispatchEntry,
            Unwritable,
        }
        for (case, says) in [
            (Config::Missing, "no dispatch MCP entry"),
            (Config::Invalid, "Invalid JSON"),
            (Config::NoDispatchEntry, "no dispatch MCP entry"),
            (
                Config::Unwritable,
                "failed to write the caller-identity MCP config",
            ),
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let claude_json = tmp.path().join(".claude.json");
            let dir = tmp.path().join("orchestrators").join("epic-1");
            match case {
                Config::Missing => {}
                Config::Invalid => std::fs::write(&claude_json, "not json").unwrap(),
                Config::NoDispatchEntry => {
                    std::fs::write(&claude_json, r#"{"mcpServers":{"other":{}}}"#).unwrap()
                }
                Config::Unwritable => {
                    let written =
                        crate::dispatch::tests::claude_json_with_dispatch_entry(tmp.path());
                    std::fs::rename(written, &claude_json).unwrap();
                    std::fs::create_dir_all(dir.join("dispatch-mcp.json")).unwrap();
                }
            }
            let window = TmuxWindow::legacy_for_orchestrator(crate::models::EpicId(1));
            let runner = MockProcessRunner::new(vec![]);

            let launched = launch_orchestrator(
                &OrchestratorLaunch {
                    session: crate::models::DispatchSessionId(
                        0x0194ed5b_f38a_71a7_93fe_7d246f201bae,
                    ),
                    name: "zlata",
                    epic: crate::models::EpicId(0x0194ed5b_f38a_71a7_93fe_7d246f200001),
                    window: &window,
                    dir: &dir,
                    prompt: "go",
                    claude_json: &claude_json,
                    resume: false,
                    model: None,
                },
                &runner,
            );

            let err = format!("{:#}", launched.unwrap_err());
            assert!(err.contains(says), "{err}");
            assert!(
                runner.recorded_calls().is_empty(),
                "{:?}",
                runner.recorded_calls()
            );
        }
    }

    /// orchestrators.allium: StartOrchestratorSession's guidance. A window under
    /// the orchestrator's name that its own last session left is closed first;
    /// one that is not its own is left, and the launch is refused.
    #[test]
    fn a_launch_closes_only_its_own_window_under_its_name() {
        use crate::process::MockProcessRunner;

        for (tag, own) in [
            ("epic:0194ed5b-f38a-71a7-93fe-7d246f200001", true),
            ("", false),
            ("epic:0194ed5b-f38a-71a7-93fe-7d246f200002", false),
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let claude_json = tmp.path().join(".claude.json");
            let written = crate::dispatch::tests::claude_json_with_dispatch_entry(tmp.path());
            std::fs::rename(written, &claude_json).unwrap();
            let dir = tmp.path().join("orchestrators").join("epic-1");
            let window = TmuxWindow::parse("zlata").unwrap();
            let mut script = vec![
                MockProcessRunner::ok_with_stdout(b"zlata\n"), // the window is there
                MockProcessRunner::ok_with_stdout(format!("%3\t\t{tag}\n").as_bytes()), // its panes
            ];
            if own {
                script.extend([
                    MockProcessRunner::ok(), // kill-window
                    MockProcessRunner::ok(), // has_window: the name is free
                ]);
            } else {
                script.push(MockProcessRunner::ok_with_stdout(b"zlata\n")); // has_window: taken
            }
            script.extend((0..8).map(|_| MockProcessRunner::ok()));
            let runner = MockProcessRunner::new(script).with_windows(&["zlata"]);

            let launched = launch_orchestrator(
                &OrchestratorLaunch {
                    session: crate::models::DispatchSessionId(
                        0x0194ed5b_f38a_71a7_93fe_7d246f201bae,
                    ),
                    name: "zlata",
                    epic: crate::models::EpicId(0x0194ed5b_f38a_71a7_93fe_7d246f200001),
                    window: &window,
                    dir: &dir,
                    prompt: "go",
                    claude_json: &claude_json,
                    resume: false,
                    model: None,
                },
                &runner,
            );

            let killed = runner
                .recorded_calls()
                .iter()
                .any(|(_, args)| args.first().is_some_and(|a| a == "kill-window"));
            assert_eq!(killed, own, "tag {tag:?}: {:?}", runner.recorded_calls());
            assert_eq!(launched.is_ok(), own, "tag {tag:?}: {launched:?}");
        }
    }

    /// orchestrators.allium: OrchestratorLaunchesOnItsEpicsModel.
    #[test]
    fn the_launch_passes_the_epics_model_and_none_without_one() {
        use crate::models::TaskModel;
        use crate::process::MockProcessRunner;

        for (model, resume) in [
            (Some(TaskModel::Sonnet), false),
            (Some(TaskModel::Haiku), true),
            (None, false),
            (None, true),
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let claude_json = tmp.path().join(".claude.json");
            let written = crate::dispatch::tests::claude_json_with_dispatch_entry(tmp.path());
            std::fs::rename(written, &claude_json).unwrap();
            let dir = tmp.path().join("orchestrators").join("epic-1");
            let window = TmuxWindow::legacy_for_orchestrator(crate::models::EpicId(1));
            let runner = MockProcessRunner::new((0..10).map(|_| MockProcessRunner::ok()).collect());

            launch_orchestrator(
                &OrchestratorLaunch {
                    session: crate::models::DispatchSessionId(
                        0x0194ed5b_f38a_71a7_93fe_7d246f201bae,
                    ),
                    name: "zlata",
                    epic: crate::models::EpicId(0x0194ed5b_f38a_71a7_93fe_7d246f200001),
                    window: &window,
                    dir: &dir,
                    prompt: "go",
                    claude_json: &claude_json,
                    resume,
                    model,
                },
                &runner,
            )
            .unwrap();

            let calls = runner.recorded_calls();
            let command = calls
                .iter()
                .flat_map(|(_, args)| args.iter())
                .find(|a| a.contains("--name zlata"))
                .unwrap_or_else(|| panic!("no launch command in {calls:?}"));
            match model {
                Some(m) => assert!(command.contains(&format!(" --model {m} ")), "{command}"),
                None => assert!(!command.contains("--model"), "{command}"),
            }
            assert_eq!(command.contains("--continue"), resume, "{command}");
        }
    }
}

#[test]
fn migrated_directory_is_retained_and_never_escapes_its_root() {
    let root = Path::new("/data");
    let id = EpicId(0x0194ed5b_f38a_71a7_93fe_7d246f201bae);
    assert_eq!(
        conversation_dir(root, id, "epic-17").unwrap(),
        root.join("orchestrators/epic-17")
    );
    assert_eq!(
        conversation_dir(root, id, "").unwrap(),
        orchestrator_dir(root, id)
    );
    assert!(conversation_dir(root, id, "../other").is_err());
}
