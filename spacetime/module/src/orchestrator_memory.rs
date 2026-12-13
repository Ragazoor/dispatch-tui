//! An orchestrated epic's memory: its log, its notes and the items that wait
//! for the operator (`core.allium: OrchestratorLogEntry`, `EpicNote`,
//! `WaitingItem`; `orchestrators.allium: OrchestratorStartsATask`,
//! `OrchestratorClosesATask`,
//! `OrchestratorAnswersAnAgent`, `OrchestratorPassesOnToTheOperator`,
//! `WaitingItemResolved`, `FinishedTaskResolvesItsItems`,
//! `DeletedTaskResolvesItsItems`, `OrchestratorRecordsItsSummary`,
//! `OrchestratorThatKeepsDyingWaitsForTheOperator`, `WriteEpicNote`,
//! `ChangeEpicNote`, `RemoveEpicNote`).
//!
//! Every write but an item's resolve is an orchestrator's own: it names the
//! orchestrator, and the epic comes from its row. The checks are pure
//! over [`StoreReads`], so `MemoryReducerCaller` calls the same functions.

use super::*;

pub const LOG_STARTED_TASK: &str = "started_task";
pub const LOG_CLOSED_TASK: &str = "closed_task";
pub const LOG_ANSWERED: &str = "answered";
pub const LOG_PASSED_ON: &str = "passed_on";
pub const LOG_ACTED_ON_TROUBLE: &str = "acted_on_trouble";
pub const LOG_SESSION: &str = "session";
pub const LOG_SUMMARY: &str = "summary";
pub const LOG_REVIEW: &str = "review";

/// `TaskEnteringReviewIsLogged`'s text.
pub const REVIEW_ENTERED: &str = "entered review";

pub const TROUBLE_STALE: &str = "stale";
pub const TROUBLE_CRASHED: &str = "crashed";
pub const TROUBLE_START_FAILED: &str = "start_failed";
pub const TROUBLE_CONFLICT: &str = "conflict";
pub const TROUBLES: [&str; 4] = [TROUBLE_STALE, TROUBLE_CRASHED, TROUBLE_START_FAILED, TROUBLE_CONFLICT];

/// Who answered a waiting item (`core.allium: AnsweredBy`).
pub const ANSWERED_BY_OPERATOR: &str = "operator";
pub const ANSWERED_BY_BOARD_ORCHESTRATOR: &str = "board_orchestrator";
pub const ANSWERED_BY_OPERATOR_IN_BOARD_CHAT: &str = "operator_in_board_chat";
/// The option a rule proposal's yes carries (`core.allium:
/// WaitingItem.is_rule_proposal`).
pub const WRITE_IT: &str = "Write it";
pub const ANSWERERS: [&str; 3] = [
    ANSWERED_BY_OPERATOR,
    ANSWERED_BY_BOARD_ORCHESTRATOR,
    ANSWERED_BY_OPERATOR_IN_BOARD_CHAT,
];

/// The files a board orchestrator's answer may cite
/// (`orchestrator-rules.allium: RulesAreCitedByFileAndLine`).
const RULE_FILES: [&str; 2] = ["general.md", "board.md"];

pub const SESSION_STARTED: &str = "session started";
pub const SESSION_RESUMED: &str = "session resumed";
pub const SESSION_ENDED: &str = "session ended";
pub const SESSION_DIED: &str = "session died";

/// `OrchestratorThatKeepsDyingWaitsForTheOperator`'s item.
pub const DOWN_ABOUT: &str = "the orchestrator's session died twice in a row";
pub const DOWN_TRIED: &str = "restarted it once";
pub const DOWN_RECOMMENDATION: &str = "open its window, or start it again from the epic view";
pub const NEXT_STEP_TRIED: &str = "its tasks are all done";

/// What the next-step item of `OngoingEpicAsksForTheNextStep` is about.
pub fn next_step_about(epic: &Epic) -> String {
    format!(
        "epic {} ({}) is ongoing and has no open task: what is the next step?",
        epic.id, epic.title
    )
}

/// `core.allium: config.waiting_item_max_options`.
pub const MAX_ITEM_OPTIONS: usize = 4;

pub(crate) fn required(what: &str, value: &str) -> Result<String, String> {
    let value = value.trim();
    if value.is_empty() {
        return Err(format!("{what} must not be empty"));
    }
    Ok(value.to_string())
}

/// The orchestrator named `name`, whose write this is.
pub fn orchestrator_writing(r: &impl StoreReads, name: &str) -> Result<Orchestrator, String> {
    r.orchestrator_named(name)
        .ok_or_else(|| format!("no orchestrator is named {name}"))
}

/// A log entry of `o`'s epic, its `at` left for the caller.
pub fn log_entry(o: &Orchestrator, kind: &str, task_id: i64, text: &str) -> OrchestratorLogEntry {
    entry_of(o.epic_id, kind, task_id, text)
}

fn entry_of(epic_id: i64, kind: &str, task_id: i64, text: &str) -> OrchestratorLogEntry {
    OrchestratorLogEntry {
        id: 0,
        epic_id,
        host: String::new(),
        at: String::new(),
        kind: kind.to_string(),
        task_id,
        text: text.to_string(),
        question: String::new(),
        trouble: String::new(),
    }
}

/// The session entry `StartOrchestratorSession`, `EndOrchestratorSession`
/// and `OrchestratorWindowGone` write.
pub fn session_entry(o: &Orchestrator, text: &str) -> OrchestratorLogEntry {
    log_entry(o, LOG_SESSION, 0, text)
}

/// A task the orchestrator's epic covers, or the refusal naming it.
fn covered_task(r: &impl StoreReads, o: &Orchestrator, task_id: i64) -> Result<Task, String> {
    let task = r
        .task(task_id)
        .ok_or_else(|| format!("task {task_id} not found"))?;
    match covering_orchestration(r, task.epic_id)? {
        Some(on) if on.epic_id == o.epic_id => Ok(task),
        _ => Err(format!(
            "task {task_id} is not in epic {}, which {} orchestrates",
            o.epic_id, o.name
        )),
    }
}

/// The checks an orchestrator's act on a task (`verb`: start or close) of
/// its epic passes, and its `kind` entry with the reason.
fn check_orchestrator_task_act(
    r: &impl StoreReads,
    name: &str,
    task_id: i64,
    reason: &str,
    kind: &str,
) -> Result<(OrchestratorLogEntry, Task), String> {
    let o = orchestrator_writing(r, name)?;
    let task = covered_task(r, &o, task_id)?;
    let reason = required("the reason", reason)?;
    Ok((log_entry(&o, kind, task_id, &reason), task))
}

/// `OrchestratorStartsATask`'s entry: a start of `task_id` asked for by
/// `name`, with its reason.
pub fn check_orchestrator_start(
    r: &impl StoreReads,
    name: &str,
    task_id: i64,
    reason: &str,
) -> Result<OrchestratorLogEntry, String> {
    check_orchestrator_task_act(r, name, task_id, reason, LOG_STARTED_TASK).map(|(entry, _)| entry)
}

/// `OrchestratorClosesATask`'s entry: a close of `task_id` asked for by
/// `name`, with its reason.
pub fn check_orchestrator_close(
    r: &impl StoreReads,
    name: &str,
    task_id: i64,
    reason: &str,
) -> Result<OrchestratorLogEntry, String> {
    let (entry, task) = check_orchestrator_task_act(r, name, task_id, reason, LOG_CLOSED_TASK)?;
    let instead = "raise a waiting item for the operator instead of closing it";
    check_live_agent(r, &task, instead)?;
    if has_pr_to_close(&task) {
        return Err(format!("task {task_id} has a PR ({}): {instead}", task.url));
    }
    Ok(entry)
}

/// D6's check on an orchestrator acting on `task`: no live agent window.
/// `instead` says what to do.
fn check_live_agent(r: &impl StoreReads, task: &Task, instead: &str) -> Result<(), String> {
    let window = current_window(r, task.id);
    if !window.is_empty() {
        return Err(format!(
            "task {} has a live agent in window {window}: {instead}",
            task.id
        ));
    }
    Ok(())
}

/// `tasks.allium: OrchestratorMoveKeepsAWorkingAgent`: a status write by an
/// orchestrator `actor` that moves `task` to `status` and so gives up its
/// launch is held to the close's checks. Any other write passes.
pub fn check_orchestrator_move(
    r: &impl StoreReads,
    actor: &str,
    task: &Task,
    status: Option<&str>,
) -> Result<(), String> {
    let Some(name) = orchestrator_name_of(actor) else {
        return Ok(());
    };
    let Some(to) = status.filter(|to| launch_given_up_by(&task.status, to).is_some()) else {
        return Ok(());
    };
    orchestrator_writing(r, name)?;
    check_live_agent(
        r,
        task,
        &format!("raise a waiting item for the operator instead of moving it to {to}"),
    )
}

/// `OrchestratorAnswersAnAgent`'s entry.
pub fn check_orchestrator_answer(
    r: &impl StoreReads,
    name: &str,
    task_id: i64,
    question: &str,
    answer: &str,
    reason: &str,
) -> Result<OrchestratorLogEntry, String> {
    let o = orchestrator_writing(r, name)?;
    covered_task(r, &o, task_id)?;
    let question = required("the question", question)?;
    let answer = required("the answer", answer)?;
    let reason = required("the reason", reason)?;
    Ok(OrchestratorLogEntry {
        question,
        ..log_entry(&o, LOG_ANSWERED, task_id, &format!("{answer} — {reason}"))
    })
}

/// `OrchestratorRecordsItsSummary`'s entry.
pub fn check_orchestrator_summary(
    r: &impl StoreReads,
    name: &str,
    text: &str,
) -> Result<OrchestratorLogEntry, String> {
    let o = orchestrator_writing(r, name)?;
    let epic = r
        .epic(o.epic_id)
        .ok_or_else(|| format!("epic {} does not exist", o.epic_id))?;
    if epic.status != DONE {
        return Err(format!(
            "epic {} is not done, so it has no closing summary yet",
            o.epic_id
        ));
    }
    let text = required("the summary", text)?;
    Ok(log_entry(&o, LOG_SUMMARY, 0, &text))
}

/// `already_retried(task, trouble)`, as built: an `acted_on_trouble` entry
/// for the pair newer than every resolved item of the task and, but for
/// `start_failed`, newer than the task's newest `started_task` entry.
pub fn already_retried(r: &impl StoreReads, epic_id: i64, task_id: i64, trouble: &str) -> bool {
    let log = r.log_of_epic(epic_id);
    let of_task = || log.iter().filter(|e| e.task_id == task_id);
    let Some(retry) = of_task()
        .filter(|e| e.kind == LOG_ACTED_ON_TROUBLE && e.trouble == trouble)
        .map(|e| e.at.as_str())
        .max()
    else {
        return false;
    };
    let resolved = r
        .items_of_task(task_id)
        .into_iter()
        .map(|i| i.resolved_at)
        .filter(|at| !at.is_empty())
        .max()
        .unwrap_or_default();
    let started = if trouble == TROUBLE_START_FAILED {
        None
    } else {
        of_task()
            .filter(|e| e.kind == LOG_STARTED_TASK)
            .map(|e| e.at.as_str())
            .max()
    };
    retry > resolved.as_str() && started.is_none_or(|s| retry > s)
}

/// `OrchestratorRecordsATroubleAction`'s entry.
pub fn check_orchestrator_trouble(
    r: &impl StoreReads,
    name: &str,
    task_id: i64,
    trouble: &str,
    text: &str,
) -> Result<OrchestratorLogEntry, String> {
    let o = orchestrator_writing(r, name)?;
    covered_task(r, &o, task_id)?;
    if !TROUBLES.contains(&trouble) {
        return Err(format!(
            "unknown trouble {trouble:?}: expected one of {}",
            TROUBLES.join(", ")
        ));
    }
    let text = required("what was done", text)?;
    if already_retried(r, o.epic_id, task_id, trouble) {
        return Err(format!(
            "task {task_id} already had its one retry for {trouble}: raise a waiting item with \
             waiting-item_create instead"
        ));
    }
    Ok(OrchestratorLogEntry {
        trouble: trouble.to_string(),
        ..log_entry(&o, LOG_ACTED_ON_TROUBLE, task_id, &text)
    })
}

/// `TaskEnteringReviewIsLogged`: an entry for a write from `prior` to `next`
/// in the log of the switch that covers the task, none when it is no move
/// into review or no switch covers it.
pub fn review_entries(
    r: &impl StoreReads,
    prior: &Task,
    next: &Task,
) -> Result<Vec<OrchestratorLogEntry>, String> {
    if prior.status == REVIEW || next.status != REVIEW {
        return Ok(Vec::new());
    }
    Ok(covering_orchestration(r, next.epic_id)?
        .into_iter()
        .map(|on| entry_of(on.epic_id, LOG_REVIEW, next.id, REVIEW_ENTERED))
        .collect())
}

/// `OrchestratorPassesOnToTheOperator`: the item and its `passed_on` entry,
/// their stamps left for the caller. `task_id` `0` is the epic as a whole.
pub fn check_raise_waiting_item(
    r: &impl StoreReads,
    name: &str,
    task_id: i64,
    about: &str,
    tried: &str,
    options: &[WaitingItemOption],
) -> Result<(WaitingItem, OrchestratorLogEntry), String> {
    let o = orchestrator_writing(r, name)?;
    if task_id != 0 {
        covered_task(r, &o, task_id)?;
    }
    let about = required("what the item is about", about)?;
    let tried = required("what was tried", tried)?;
    let options = checked_options(options)?;
    let pick = options
        .iter()
        .find(|o| o.recommended)
        .map(|o| o.label.clone())
        .unwrap_or_default();
    Ok(raised(&o, task_id, &about, &tried, Some(options), "", &pick))
}

/// `core.allium: WaitingItemOptionsAreAChoice`: the options, trimmed.
pub(crate) fn checked_options(options: &[WaitingItemOption]) -> Result<Vec<WaitingItemOption>, String> {
    if !(2..=MAX_ITEM_OPTIONS).contains(&options.len()) {
        return Err(format!(
            "a waiting item needs 2 to {MAX_ITEM_OPTIONS} options, not {}",
            options.len()
        ));
    }
    let recommended = options.iter().filter(|o| o.recommended).count();
    if recommended != 1 {
        return Err(format!(
            "a waiting item needs exactly one recommended option, not {recommended}"
        ));
    }
    options
        .iter()
        .enumerate()
        .map(|(i, o)| {
            let n = i + 1;
            Ok(WaitingItemOption {
                label: required(&format!("option {n}'s label"), &o.label)?,
                leads_to: required(&format!("what option {n} leads to"), &o.leads_to)?,
                recommended: o.recommended,
            })
        })
        .collect()
}

fn raised(
    o: &Orchestrator,
    task_id: i64,
    about: &str,
    tried: &str,
    options: Option<Vec<WaitingItemOption>>,
    recommendation: &str,
    log_text: &str,
) -> (WaitingItem, OrchestratorLogEntry) {
    let item = WaitingItem {
        id: 0,
        epic_id: o.epic_id,
        host: String::new(),
        task_id,
        about: about.to_string(),
        tried: tried.to_string(),
        recommendation: recommendation.to_string(),
        raised_at: String::new(),
        resolved_at: String::new(),
        options,
        answered_at: String::new(),
        answer_option: 0,
        answer_text: String::new(),
        answered_by: String::new(),
        answer_rule: String::new(),
        notified_at: String::new(),
    };
    let entry = OrchestratorLogEntry {
        question: about.to_string(),
        ..log_entry(o, LOG_PASSED_ON, task_id, log_text)
    };
    (item, entry)
}

/// `OrchestratorThatKeepsDyingWaitsForTheOperator`: the item to raise for
/// orchestrator `id`, or `None` when it is not down after a second death
/// or such an item is already open.
pub fn check_orchestrator_down_item(
    r: &impl StoreReads,
    id: i64,
) -> Result<Option<(WaitingItem, OrchestratorLogEntry)>, String> {
    let o = r
        .orchestrator(id)
        .ok_or_else(|| format!("orchestrator {id} does not exist"))?;
    let down = o.tmux_window.is_empty() && o.restarted_once && o.session_died;
    let open = r
        .items_of_epic(o.epic_id)
        .iter()
        .any(|i| i.task_id == 0 && i.resolved_at.is_empty());
    if !down || open {
        return Ok(None);
    }
    Ok(Some(raised(
        &o,
        0,
        DOWN_ABOUT,
        DOWN_TRIED,
        None,
        DOWN_RECOMMENDATION,
        DOWN_RECOMMENDATION,
    )))
}

/// What a write that recalculates an ongoing epic does about its ask
/// (`orchestrators.allium: OngoingEpicAsksForTheNextStep`, `NextStepAskEnds`).
#[derive(Debug)]
pub enum NextStep {
    Raise(WaitingItem, OrchestratorLogEntry),
    /// Clear the latch, resolving the item when it is still open.
    End(Option<WaitingItem>),
    Nothing,
}

fn next_step_options() -> Vec<WaitingItemOption> {
    [
        (
            "Name the next tasks",
            "the orchestrator creates the tasks your answer names in this epic, and starts them when you say so; the epic's purpose is ongoing work",
            true,
        ),
        (
            "Nothing for now",
            "the epic stays open and its orchestrator rests until a task is added",
            false,
        ),
        (
            "Finish the epic",
            "clear ongoing in the epic's edit form; the epic then finishes and its orchestrator curates it and records its summary",
            false,
        ),
    ]
    .into_iter()
    .map(|(label, leads_to, recommended)| WaitingItemOption {
        label: label.to_string(),
        leads_to: leads_to.to_string(),
        recommended,
    })
    .collect()
}

/// The label of the next-step item's recommended option.
pub const NEXT_STEP_RECOMMENDED: &str = "Name the next tasks";

/// `epic`'s ask, given its children's statuses. A covering chain that
/// cannot be read raises nothing; the next recalculation tries again.
pub fn settle_next_step(r: &impl StoreReads, epic: &Epic, children: &[String]) -> NextStep {
    let ran_out = epic.ongoing
        && epic.status != DONE
        && !children.is_empty()
        && children.iter().all(|s| s == DONE);
    if !ran_out {
        if epic.next_step_item_id == 0 {
            return NextStep::Nothing;
        }
        let open = r
            .waiting_item(epic.next_step_item_id)
            .filter(|i| i.resolved_at.is_empty());
        return NextStep::End(open);
    }
    if epic.next_step_item_id != 0 {
        return NextStep::Nothing;
    }
    let Ok(Some(covering)) = crate::orchestration::covering_orchestration(r, epic.id) else {
        return NextStep::Nothing;
    };
    let about = next_step_about(epic);
    let item = WaitingItem {
        id: 0,
        epic_id: covering.epic_id,
        host: String::new(),
        task_id: 0,
        about: about.clone(),
        tried: NEXT_STEP_TRIED.to_string(),
        recommendation: String::new(),
        raised_at: String::new(),
        resolved_at: String::new(),
        options: Some(next_step_options()),
        answered_at: String::new(),
        answer_option: 0,
        answer_text: String::new(),
        answered_by: String::new(),
        answer_rule: String::new(),
        notified_at: String::new(),
    };
    let entry = OrchestratorLogEntry {
        question: about,
        ..entry_of(covering.epic_id, LOG_PASSED_ON, 0, NEXT_STEP_RECOMMENDED)
    };
    NextStep::Raise(item, entry)
}

/// `WaitingItemResolved`: the open item to resolve. `resolved_at` is left
/// for the caller.
pub fn check_resolve_waiting_item(r: &impl StoreReads, id: i64) -> Result<WaitingItem, String> {
    let item = r
        .waiting_item(id)
        .ok_or_else(|| format!("waiting item {id} does not exist"))?;
    if !item.resolved_at.is_empty() {
        return Err(format!("waiting item {id} is already resolved"));
    }
    Ok(item)
}

/// `OperatorAnswersAWaitingItem`: the item with its answer, `answered_at`
/// left for the caller. `option` counts from 1; `0` is none. `by` is one
/// of [`ANSWERERS`].
pub fn check_answer_waiting_item(
    r: &impl StoreReads,
    id: i64,
    option: i64,
    text: &str,
    by: &str,
    rule: &str,
) -> Result<WaitingItem, String> {
    let item = check_resolve_waiting_item(r, id)?;
    if !item.answered_at.is_empty() {
        return Err(format!("waiting item {id} is already answered"));
    }
    let text = text.trim();
    if option == 0 && text.is_empty() {
        return Err("an answer needs an option or a text".into());
    }
    let count = item.options.as_ref().map_or(0, Vec::len);
    if option != 0 && !(1..=count as i64).contains(&option) {
        return Err(format!(
            "waiting item {id} has {count} options; there is no option {option}"
        ));
    }
    if !ANSWERERS.contains(&by) {
        return Err(format!(
            "{by:?} is not who answers an item: operator, board_orchestrator or operator_in_board_chat"
        ));
    }
    let rule = rule.trim();
    if by == ANSWERED_BY_BOARD_ORCHESTRATOR {
        if !cites_a_rule(rule) {
            return Err(
                "an answer by the board orchestrator cites a rule as <file>:<line> with its text quoted"
                    .into(),
            );
        }
    } else if !rule.is_empty() {
        return Err("only the board orchestrator's answer cites a rule".into());
    }
    if by == ANSWERED_BY_BOARD_ORCHESTRATOR && item.epic_id == 0 {
        return Err(format!(
            "waiting item {id} is the board orchestrator's own: the operator answers it"
        ));
    }
    if by == ANSWERED_BY_OPERATOR_IN_BOARD_CHAT && is_rule_proposal(&item) {
        return Err(format!(
            "waiting item {id} is a rule proposal: the operator answers it on the board"
        ));
    }
    Ok(WaitingItem {
        answer_option: option,
        answer_text: text.to_string(),
        answered_by: by.to_string(),
        answer_rule: rule.to_string(),
        ..item
    })
}

/// `core.allium: WaitingItem.is_rule_proposal`.
pub fn is_rule_proposal(item: &WaitingItem) -> bool {
    item.options.iter().flatten().any(|o| o.label == WRITE_IT)
}

/// `cites_a_rule`: `<file>:<line> "<text>"`, the file a rules file, the
/// line counted from 1 and the quoted text not empty.
fn cites_a_rule(rule: &str) -> bool {
    let Some((file, rest)) = rule.split_once(':') else {
        return false;
    };
    let Some((line, quoted)) = rest.split_once(' ') else {
        return false;
    };
    let quoted = quoted.trim_start();
    let text = quoted
        .strip_prefix('"')
        .and_then(|q| q.strip_suffix('"'))
        .unwrap_or_default();
    RULE_FILES.contains(&file)
        && !line.is_empty()
        && line.bytes().all(|b| b.is_ascii_digit())
        && line.bytes().any(|b| b != b'0')
        && !text.trim().is_empty()
}

/// `WriteEpicNote`: the note to insert, `written_at` left for the caller.
pub fn check_write_epic_note(r: &impl StoreReads, name: &str, text: &str) -> Result<EpicNote, String> {
    let o = orchestrator_writing(r, name)?;
    let text = required("the note", text)?;
    Ok(EpicNote {
        id: 0,
        epic_id: o.epic_id,
        text,
        done: false,
        written_at: String::new(),
        host: String::new(),
    })
}

fn own_note(r: &impl StoreReads, name: &str, id: i64) -> Result<EpicNote, String> {
    let o = orchestrator_writing(r, name)?;
    let note = r.note(id).ok_or_else(|| format!("note {id} does not exist"))?;
    if note.epic_id != o.epic_id {
        return Err(format!(
            "note {id} belongs to epic {}, not to epic {}, which {name} orchestrates",
            note.epic_id, o.epic_id
        ));
    }
    Ok(note)
}

/// `ChangeEpicNote`: the note as it will be stored.
pub fn check_change_epic_note(
    r: &impl StoreReads,
    name: &str,
    id: i64,
    text: Option<&str>,
    done: Option<bool>,
) -> Result<EpicNote, String> {
    let mut note = own_note(r, name, id)?;
    if text.is_none() && done.is_none() {
        return Err("a note change needs its text, its done tick, or both".into());
    }
    if let Some(text) = text {
        note.text = required("the note", text)?;
    }
    if let Some(done) = done {
        note.done = done;
    }
    Ok(note)
}

/// `RemoveEpicNote`'s refusal.
pub fn check_remove_epic_note(r: &impl StoreReads, name: &str, id: i64) -> Result<(), String> {
    own_note(r, name, id).map(|_| ())
}

/// The open items of `task_id` (`FinishedTaskResolvesItsItems`,
/// `DeletedTaskResolvesItsItems`).
pub fn open_items_of_task(r: &impl StoreReads, task_id: i64) -> Vec<WaitingItem> {
    r.items_of_task(task_id)
        .into_iter()
        .filter(|i| i.resolved_at.is_empty())
        .collect()
}

/// The open items of `epic_id` (`SwitchOrchestratorOff`).
pub fn open_items_of_epic(r: &impl StoreReads, epic_id: i64) -> Vec<WaitingItem> {
    r.items_of_epic(epic_id)
        .into_iter()
        .filter(|i| i.resolved_at.is_empty())
        .collect()
}

/// `FinishedTaskResolvesItsItems`'s trigger.
pub fn finishes(prior_status: &str, status: &str) -> bool {
    prior_status != DONE && status == DONE
}

pub(crate) fn insert_log_entry(ctx: &ReducerContext, entry: OrchestratorLogEntry) {
    ctx.db.orchestrator_log().insert(OrchestratorLogEntry {
        at: now(ctx),
        ..entry
    });
}

pub(crate) fn insert_raised(
    ctx: &ReducerContext,
    (item, entry): (WaitingItem, OrchestratorLogEntry),
) -> i64 {
    let stamp = now(ctx);
    let notified_at = raise_notified_at(ctx, &stamp);
    let row = ctx.db.waiting_items().insert(WaitingItem {
        raised_at: stamp,
        notified_at,
        ..item
    });
    insert_log_entry(ctx, entry);
    row.id
}

/// Apply [`settle_next_step`] to epic `id` in this transaction.
pub(crate) fn settle_next_step_of(ctx: &ReducerContext, id: i64) {
    let Some(epic) = ctx.db.epics().id().find(id) else {
        return;
    };
    let children = crate::tasks_epics::child_statuses(ctx, id);
    let latch = match settle_next_step(ctx, &epic, &children) {
        NextStep::Nothing => return,
        NextStep::Raise(item, entry) => insert_raised(ctx, (item, entry)),
        NextStep::End(open) => {
            resolve_all(ctx, open.into_iter().collect());
            0
        }
    };
    ctx.db.epics().id().update(Epic {
        next_step_item_id: latch,
        ..epic
    });
}

fn resolve_all(ctx: &ReducerContext, items: Vec<WaitingItem>) {
    let stamp = now(ctx);
    for item in items {
        ctx.db.waiting_items().id().update(WaitingItem {
            resolved_at: stamp.clone(),
            ..item
        });
    }
}

/// Called by every task write that can move a status.
pub(crate) fn resolve_items_on_finish(ctx: &ReducerContext, prior: &Task, next: &Task) {
    if finishes(&prior.status, &next.status) {
        resolve_all(ctx, open_items_of_task(ctx, next.id));
    }
}

/// Called by every task write that can move a status.
pub(crate) fn log_entering_review(
    ctx: &ReducerContext,
    prior: &Task,
    next: &Task,
) -> Result<(), String> {
    for entry in review_entries(ctx, prior, next)? {
        insert_log_entry(ctx, entry);
    }
    Ok(())
}

/// Called with every delete of a task row.
pub(crate) fn resolve_items_of_deleted_task(ctx: &ReducerContext, task_id: i64) {
    resolve_all(ctx, open_items_of_task(ctx, task_id));
}

/// Called with the switch's delete.
pub(crate) fn resolve_items_of_epic(ctx: &ReducerContext, epic_id: i64) {
    resolve_all(ctx, open_items_of_epic(ctx, epic_id));
}

/// `DeletingAnEpicRemovesItsOrchestratorMemory`.
pub(crate) fn delete_orchestrator_memory(ctx: &ReducerContext, epic_id: i64) {
    ctx.db.orchestrator_log().epic_id().delete(epic_id);
    ctx.db.epic_notes().epic_id().delete(epic_id);
    ctx.db.waiting_items().epic_id().delete(epic_id);
}

/// `OrchestratorStartsATask`: `RequestDispatch` for an orchestrator, with
/// its `started_task` entry in the same transaction.
#[spacetimedb::reducer]
pub fn orchestrator_request_dispatch(
    ctx: &ReducerContext,
    task_id: i64,
    name: String,
    reason: String,
) -> Result<(), String> {
    let entry = check_orchestrator_start(ctx, &name, task_id, &reason)?;
    let actor = orchestrator_actor(&name);
    request_dispatch(
        ctx,
        task_id,
        "mcp".to_string(),
        String::new(),
        actor,
    )?;
    insert_log_entry(ctx, entry);
    Ok(())
}

/// `OrchestratorClosesATask`: `RequestCloseTask` for an orchestrator, with
/// its `closed_task` entry in the same transaction.
#[spacetimedb::reducer]
pub fn orchestrator_close_task(
    ctx: &ReducerContext,
    task_id: i64,
    name: String,
    reason: String,
) -> Result<(), String> {
    let entry = check_orchestrator_close(ctx, &name, task_id, &reason)?;
    close_task(ctx, task_id, orchestrator_actor(&name))?;
    insert_log_entry(ctx, entry);
    Ok(())
}

#[spacetimedb::reducer]
pub fn record_orchestrator_answer(
    ctx: &ReducerContext,
    name: String,
    task_id: i64,
    question: String,
    answer: String,
    reason: String,
) -> Result<(), String> {
    let entry = check_orchestrator_answer(ctx, &name, task_id, &question, &answer, &reason)?;
    insert_log_entry(ctx, entry);
    Ok(())
}

#[spacetimedb::reducer]
pub fn record_orchestrator_trouble(
    ctx: &ReducerContext,
    name: String,
    task_id: i64,
    trouble: String,
    text: String,
) -> Result<(), String> {
    let entry = check_orchestrator_trouble(ctx, &name, task_id, &trouble, &text)?;
    insert_log_entry(ctx, entry);
    Ok(())
}

#[spacetimedb::reducer]
pub fn record_orchestrator_summary(ctx: &ReducerContext, name: String, text: String) -> Result<(), String> {
    let entry = check_orchestrator_summary(ctx, &name, &text)?;
    insert_log_entry(ctx, entry);
    Ok(())
}

#[spacetimedb::reducer]
pub fn raise_waiting_item(
    ctx: &ReducerContext,
    name: String,
    task_id: i64,
    about: String,
    tried: String,
    options: Vec<WaitingItemOption>,
) -> Result<(), String> {
    let raised = check_raise_waiting_item(ctx, &name, task_id, &about, &tried, &options)?;
    insert_raised(ctx, raised);
    Ok(())
}

#[spacetimedb::reducer]
pub fn raise_orchestrator_down_item(ctx: &ReducerContext, id: i64) -> Result<(), String> {
    if let Some(raised) = check_orchestrator_down_item(ctx, id)? {
        insert_raised(ctx, raised);
    }
    Ok(())
}

#[spacetimedb::reducer]
pub fn resolve_waiting_item(ctx: &ReducerContext, id: i64) -> Result<(), String> {
    let item = check_resolve_waiting_item(ctx, id)?;
    resolve_all(ctx, vec![item]);
    Ok(())
}

#[spacetimedb::reducer]
pub fn answer_waiting_item(
    ctx: &ReducerContext,
    id: i64,
    option: i64,
    text: String,
    answered_by: String,
    answer_rule: String,
) -> Result<(), String> {
    let item = check_answer_waiting_item(ctx, id, option, &text, &answered_by, &answer_rule)?;
    if let Some(entry) = board_answer_entry(&item) {
        insert_board_log(ctx, entry);
    }
    ctx.db.waiting_items().id().update(WaitingItem {
        answered_at: now(ctx),
        ..item
    });
    Ok(())
}

#[spacetimedb::reducer]
pub fn write_epic_note(ctx: &ReducerContext, name: String, text: String) -> Result<(), String> {
    let note = check_write_epic_note(ctx, &name, &text)?;
    ctx.db.epic_notes().insert(EpicNote {
        written_at: now(ctx),
        ..note
    });
    Ok(())
}

#[spacetimedb::reducer]
pub fn change_epic_note(
    ctx: &ReducerContext,
    name: String,
    id: i64,
    text: Option<String>,
    done: Option<bool>,
) -> Result<(), String> {
    let note = check_change_epic_note(ctx, &name, id, text.as_deref(), done)?;
    ctx.db.epic_notes().id().update(note);
    Ok(())
}

#[spacetimedb::reducer]
pub fn remove_epic_note(ctx: &ReducerContext, name: String, id: i64) -> Result<(), String> {
    check_remove_epic_note(ctx, &name, id)?;
    ctx.db.epic_notes().id().delete(id);
    Ok(())
}

pub fn orchestrator_log_of_held(r: &impl StoreReads, who: &str) -> Vec<OrchestratorLogEntry> {
    held_epics_of(r, who)
        .into_iter()
        .flat_map(|e| r.log_of_epic(e.id))
        .collect()
}

pub fn epic_notes_of_held(r: &impl StoreReads, who: &str) -> Vec<EpicNote> {
    held_epics_of(r, who)
        .into_iter()
        .flat_map(|e| r.notes_of_epic(e.id))
        .collect()
}

/// The items of the held epics, and the board orchestrator's own items (no
/// epic).
pub fn waiting_items_of_held(r: &impl StoreReads, who: &str) -> Vec<WaitingItem> {
    held_epics_of(r, who)
        .into_iter()
        .flat_map(|e| r.items_of_epic(e.id))
        .chain(r.items_of_epic(0))
        .collect()
}

/// `orchestrators.allium: AnswersAndNotificationsBackfilled`, once on the
/// first connection after the upgrade that brought who answered and when an
/// item notified. Idempotent.
pub fn backfill_answers_and_notifications(ctx: &ReducerContext) {
    for item in ctx.db.waiting_items().iter().collect::<Vec<_>>() {
        let mut filled = item.clone();
        if !filled.answered_at.is_empty() && filled.answered_by.is_empty() {
            filled.answered_by = ANSWERED_BY_OPERATOR.to_string();
        }
        if filled.notified_at.is_empty() {
            filled.notified_at = filled.raised_at.clone();
        }
        if filled != item {
            ctx.db.waiting_items().id().update(filled);
        }
    }
}
