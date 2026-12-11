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
//! orchestrator, and the epic and host come from its row. The checks are pure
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

/// `core.allium: config.waiting_item_max_options`.
pub const MAX_ITEM_OPTIONS: usize = 4;

fn required(what: &str, value: &str) -> Result<String, String> {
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

/// A log entry of `o`'s epic and host, its `at` left for the caller.
pub fn log_entry(o: &Orchestrator, kind: &str, task_id: i64, text: &str) -> OrchestratorLogEntry {
    entry_of(o.epic_id, &o.host, kind, task_id, text)
}

fn entry_of(epic_id: i64, host: &str, kind: &str, task_id: i64, text: &str) -> OrchestratorLogEntry {
    OrchestratorLogEntry {
        id: 0,
        epic_id,
        host: host.to_string(),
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
    match covering_orchestration(r, task.epic_id, &o.host)? {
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
    host: &str,
    task_id: i64,
    reason: &str,
    verb: &str,
    kind: &str,
) -> Result<(OrchestratorLogEntry, Task), String> {
    let o = orchestrator_writing(r, name)?;
    if o.host != host {
        return Err(format!(
            "{name} runs on {}, so it cannot {verb} a task on {host}",
            o.host
        ));
    }
    let task = covered_task(r, &o, task_id)?;
    let reason = required("the reason", reason)?;
    Ok((log_entry(&o, kind, task_id, &reason), task))
}

/// `OrchestratorStartsATask`'s entry: a start of `task_id` asked for by
/// `name` on `requester`, with its reason.
pub fn check_orchestrator_start(
    r: &impl StoreReads,
    name: &str,
    requester: &str,
    task_id: i64,
    reason: &str,
) -> Result<OrchestratorLogEntry, String> {
    check_orchestrator_task_act(r, name, requester, task_id, reason, "start", LOG_STARTED_TASK)
        .map(|(entry, _)| entry)
}

/// `OrchestratorClosesATask`'s entry: a close of `task_id` asked for by
/// `name` on `host`, with its reason.
pub fn check_orchestrator_close(
    r: &impl StoreReads,
    name: &str,
    host: &str,
    task_id: i64,
    reason: &str,
) -> Result<OrchestratorLogEntry, String> {
    let (entry, task) =
        check_orchestrator_task_act(r, name, host, task_id, reason, "close", LOG_CLOSED_TASK)?;
    let instead = "raise a waiting item for the operator instead of closing it";
    check_live_agent(r, &task, &entry.host, instead)?;
    if has_pr_to_close(&task) {
        return Err(format!("task {task_id} has a PR ({}): {instead}", task.url));
    }
    Ok(entry)
}

/// D6's checks on an orchestrator on `host` acting on `task`: no live agent
/// window, and no task on another machine. `instead` says what to do.
fn check_live_agent(r: &impl StoreReads, task: &Task, host: &str, instead: &str) -> Result<(), String> {
    let window = current_window(r, task.id);
    if !window.is_empty() {
        return Err(format!(
            "task {} has a live agent in window {window}: {instead}",
            task.id
        ));
    }
    if !task.host.is_empty() && task.host != host {
        return Err(format!(
            "task {} runs on {}, not on {host}: {instead}",
            task.id, task.host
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
    let o = orchestrator_writing(r, name)?;
    check_live_agent(
        r,
        task,
        &o.host,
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

/// `already_retried(task, trouble, host)`, as built: an `acted_on_trouble`
/// entry of `host` for the pair newer than every resolved item of the task
/// raised on `host` and, but for `start_failed`, newer than the task's newest
/// `started_task` entry of `host`.
pub fn already_retried(
    r: &impl StoreReads,
    epic_id: i64,
    host: &str,
    task_id: i64,
    trouble: &str,
) -> bool {
    let log = r.log_of_epic(epic_id);
    let of_task = || log.iter().filter(|e| e.task_id == task_id && e.host == host);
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
        .filter(|i| i.host == host)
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
    if already_retried(r, o.epic_id, &o.host, task_id, trouble) {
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
/// in the log of each machine whose switch covers the task and that may
/// handle it, none when it is no move into review.
pub fn review_entries(
    r: &impl StoreReads,
    prior: &Task,
    next: &Task,
) -> Result<Vec<OrchestratorLogEntry>, String> {
    if prior.status == REVIEW || next.status != REVIEW {
        return Ok(Vec::new());
    }
    let covering: Vec<HostOrchestration> = if next.host.is_empty() {
        covering_by_host(r, next.epic_id)?.into_values().collect()
    } else {
        covering_orchestration(r, next.epic_id, &next.host)?
            .into_iter()
            .collect()
    };
    Ok(covering
        .into_iter()
        .map(|on| entry_of(on.epic_id, &on.host, LOG_REVIEW, next.id, REVIEW_ENTERED))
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
fn checked_options(options: &[WaitingItemOption]) -> Result<Vec<WaitingItemOption>, String> {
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
        host: o.host.clone(),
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
/// orchestrator `id` on `host`, or `None` when it is not down after a
/// second death or such an item is already open.
pub fn check_orchestrator_down_item(
    r: &impl StoreReads,
    id: i64,
    host: &str,
) -> Result<Option<(WaitingItem, OrchestratorLogEntry)>, String> {
    let o = r
        .orchestrator(id)
        .ok_or_else(|| format!("orchestrator {id} does not exist"))?;
    if o.host != host {
        return Err(format!(
            "the orchestrator of epic {} runs on {}, not {host}",
            o.epic_id, o.host
        ));
    }
    let down = o.tmux_window.is_empty() && o.restarted_once && o.session_died;
    let open = r
        .items_of_epic(o.epic_id)
        .iter()
        .any(|i| i.host == host && i.task_id == 0 && i.resolved_at.is_empty());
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
/// of [`ANSWERERS`]. `host` is the answering machine: an answer by anyone
/// but the operator is taken only for an item of that machine, and only from
/// a caller acting for it ([`answer_needs_host_check`]); the operator's
/// answer leaves it blank.
pub fn check_answer_waiting_item(
    r: &impl StoreReads,
    id: i64,
    option: i64,
    text: &str,
    by: &str,
    rule: &str,
    host: &str,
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
    if by != ANSWERED_BY_OPERATOR && item.epic_id == 0 {
        return Err(format!(
            "waiting item {id} is the board orchestrator's own: the operator answers it"
        ));
    }
    if answer_needs_host_check(by) && item.host != host {
        return Err(format!("waiting item {id} is of another machine"));
    }
    Ok(WaitingItem {
        answer_option: option,
        answer_text: text.to_string(),
        answered_by: by.to_string(),
        answer_rule: rule.to_string(),
        ..item
    })
}

/// Whether an answer by `by` is taken only for an item of the answering
/// machine and from a caller acting for it: every answer but the
/// operator's (D11).
pub fn answer_needs_host_check(by: &str) -> bool {
    by != ANSWERED_BY_OPERATOR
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
        && line.parse::<u32>().is_ok_and(|n| n > 0)
        && line.bytes().all(|b| b.is_ascii_digit())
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
        host: o.host,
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
    if note.host != o.host {
        return Err(format!(
            "note {id} is kept on {}, not on {}, where {name} runs",
            note.host, o.host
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

/// The open items of `epic_id` raised on `host` (`SwitchOrchestratorOff`).
pub fn open_items_of_epic_on(r: &impl StoreReads, epic_id: i64, host: &str) -> Vec<WaitingItem> {
    r.items_of_epic(epic_id)
        .into_iter()
        .filter(|i| i.host == host && i.resolved_at.is_empty())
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

fn insert_raised(ctx: &ReducerContext, (item, entry): (WaitingItem, OrchestratorLogEntry)) {
    let stamp = now(ctx);
    ctx.db.waiting_items().insert(WaitingItem {
        raised_at: stamp.clone(),
        notified_at: stamp,
        ..item
    });
    insert_log_entry(ctx, entry);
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
pub(crate) fn resolve_items_of_epic_on(ctx: &ReducerContext, epic_id: i64, host: &str) {
    resolve_all(ctx, open_items_of_epic_on(ctx, epic_id, host));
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
    requester: String,
    name: String,
    reason: String,
) -> Result<(), String> {
    let entry = check_orchestrator_start(ctx, &name, &requester, task_id, &reason)?;
    let actor = orchestrator_actor(&name);
    request_dispatch(
        ctx,
        task_id,
        requester,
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
    host: String,
    name: String,
    reason: String,
) -> Result<(), String> {
    let entry = check_orchestrator_close(ctx, &name, &host, task_id, &reason)?;
    require_acting_for(ctx, &entry.host)?;
    close_task(ctx, task_id, host, orchestrator_actor(&name))?;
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
    require_acting_for(ctx, &entry.host)?;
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
    require_acting_for(ctx, &entry.host)?;
    insert_log_entry(ctx, entry);
    Ok(())
}

#[spacetimedb::reducer]
pub fn record_orchestrator_summary(ctx: &ReducerContext, name: String, text: String) -> Result<(), String> {
    let entry = check_orchestrator_summary(ctx, &name, &text)?;
    require_acting_for(ctx, &entry.host)?;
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
    require_acting_for(ctx, &raised.0.host)?;
    insert_raised(ctx, raised);
    Ok(())
}

#[spacetimedb::reducer]
pub fn raise_orchestrator_down_item(ctx: &ReducerContext, id: i64, host: String) -> Result<(), String> {
    require_acting_for(ctx, &host)?;
    if let Some(raised) = check_orchestrator_down_item(ctx, id, &host)? {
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
    host: String,
) -> Result<(), String> {
    let item =
        check_answer_waiting_item(ctx, id, option, &text, &answered_by, &answer_rule, &host)?;
    if answer_needs_host_check(&answered_by) {
        require_acting_for(ctx, &host)?;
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
    require_acting_for_orchestrator(ctx, &name)?;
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
    require_acting_for_orchestrator(ctx, &name)?;
    ctx.db.epic_notes().id().update(note);
    Ok(())
}

#[spacetimedb::reducer]
pub fn remove_epic_note(ctx: &ReducerContext, name: String, id: i64) -> Result<(), String> {
    check_remove_epic_note(ctx, &name, id)?;
    require_acting_for_orchestrator(ctx, &name)?;
    ctx.db.epic_notes().id().delete(id);
    Ok(())
}

/// The caller acts for the host the orchestrator named `name` runs on.
fn require_acting_for_orchestrator(ctx: &ReducerContext, name: &str) -> Result<(), String> {
    let o = orchestrator_writing(ctx, name)?;
    require_acting_for(ctx, &o.host)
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

/// The items of the held epics, and the board orchestrators' own items
/// (no epic) of the machines `who` owns.
pub fn waiting_items_of_held(r: &impl StoreReads, who: &str) -> Vec<WaitingItem> {
    let hosts: Vec<String> = r.hosts_owned_by(who).into_iter().map(|h| h.id).collect();
    held_epics_of(r, who)
        .into_iter()
        .flat_map(|e| r.items_of_epic(e.id))
        .chain(r.items_of_epic(0).into_iter().filter(|i| hosts.contains(&i.host)))
        .collect()
}

/// `orchestrators.allium: AnswersAndNotificationsBackfilled`, once on the
/// first connection after the upgrade that brought who answered and when an
/// item notified. Idempotent.
pub fn backfill_answers_and_notifications(ctx: &ReducerContext) {
    let stale: Vec<WaitingItem> = ctx
        .db
        .waiting_items()
        .iter()
        .filter(|i| (!i.answered_at.is_empty() && i.answered_by.is_empty()) || i.notified_at.is_empty())
        .collect();
    for item in stale {
        let answered_by = if !item.answered_at.is_empty() && item.answered_by.is_empty() {
            ANSWERED_BY_OPERATOR.to_string()
        } else {
            item.answered_by.clone()
        };
        let notified_at = if item.notified_at.is_empty() {
            item.raised_at.clone()
        } else {
            item.notified_at.clone()
        };
        ctx.db.waiting_items().id().update(WaitingItem {
            answered_by,
            notified_at,
            ..item
        });
    }
}
