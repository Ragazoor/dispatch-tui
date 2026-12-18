//! Waking a live orchestrator (`agent-health.allium: WakeTheOrchestrator`,
//! `OrchestratorWakeEvents`; `orchestrators.allium: AgentPingExpired`,
//! `ReviewReminderDue`, `BoardWaitsForTheSummary`).
//!
//! The board compares an orchestrated epic's subtree with what it saw at its
//! last tick and turns what changed, and the timers that came due, into one
//! line sent to the orchestrator's inbox. Everything here is pure; the
//! runner in `orchestrator_runner` reads the store and sends the line.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Duration, Utc};

use crate::models::{
    ChangeField, DispatchRequest, DispatchRequestState, EpicId, LogEntryKind, OrchestratorLogEntry,
    SubStatus, Task, TaskChange, TaskId, TaskStatus, WaitingItem,
};

/// `agent-health.allium: config.held_wake_retry_wait`.
pub(super) fn held_wake_retry_wait() -> Duration {
    Duration::minutes(5)
}

/// `config.orchestrator_ping_wait`.
pub(super) fn ping_wait() -> Duration {
    Duration::minutes(10)
}

/// `config.orchestrator_review_reminder_after`.
pub(super) fn review_reminder_after() -> Duration {
    Duration::hours(24)
}

/// What the board read of one orchestrated epic this tick.
pub(super) struct EpicReads<'a> {
    /// The tasks of the epic's subtree.
    pub tasks: Vec<&'a Task>,
    /// The subtree's tasks that carry a ready mark.
    pub ready: BTreeSet<TaskId>,
    /// The epic's waiting items.
    pub items: Vec<&'a WaitingItem>,
    /// The epic's log.
    pub log: &'a [OrchestratorLogEntry],
    /// Every dispatch request the board holds.
    pub requests: &'a [DispatchRequest],
    /// The recorded changes of the subtree's tasks.
    pub changes: &'a [TaskChange],
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SeenTask {
    status: TaskStatus,
    sub_status: SubStatus,
    ready: bool,
}

/// What a tick saw of one epic's subtree.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Subtree {
    tasks: BTreeMap<TaskId, SeenTask>,
    resolved_items: BTreeSet<i64>,
    answered_items: BTreeSet<i64>,
    failed_starts: BTreeSet<i64>,
    /// The newest change id of the subtree's tasks, `0` for none: an event
    /// names only an actor recorded after the tick before it.
    newest_change: i64,
}

/// The timers already woken for, so each wakes once per entry, and the
/// restart ask already woken for, so each ask wakes once.
#[derive(Debug, Clone, Default)]
pub(super) struct Woken {
    timers: BTreeSet<i64>,
    restart_ask: Option<DateTime<Utc>>,
}

/// `started_by_orchestrator(request)`: a `started_task` entry for the task
/// written in the request's own transaction.
fn started_by_orchestrator(request: &DispatchRequest, log: &[OrchestratorLogEntry]) -> bool {
    log.iter().any(|e| {
        e.kind == LogEntryKind::StartedTask
            && e.task_id == Some(request.task_id)
            && e.at == request.requested_at
    })
}

pub(super) fn subtree(reads: &EpicReads) -> Subtree {
    let tasks: BTreeMap<TaskId, SeenTask> = reads
        .tasks
        .iter()
        .map(|t| {
            (
                t.id,
                SeenTask {
                    status: t.status,
                    sub_status: t.sub_status,
                    ready: reads.ready.contains(&t.id),
                },
            )
        })
        .collect();
    let failed_starts = reads
        .requests
        .iter()
        .filter(|r| {
            r.state == DispatchRequestState::Failed
                && tasks.contains_key(&r.task_id)
                && started_by_orchestrator(r, reads.log)
        })
        .map(|r| r.id.0)
        .collect();
    let resolved_items = reads
        .items
        .iter()
        .filter(|i| !i.is_open())
        .map(|i| i.id)
        .collect();
    let answered_items = reads
        .items
        .iter()
        .filter(|i| i.answer.is_some())
        .map(|i| i.id)
        .collect();
    Subtree {
        tasks,
        resolved_items,
        answered_items,
        failed_starts,
        newest_change: reads.changes.iter().map(|c| c.id).max().unwrap_or(0),
    }
}

/// A failed start's reason in the wake line: control characters gone, one
/// line, cut short, quoted, so it cannot pass for the board's own words.
fn quoted_reason(s: &str) -> String {
    let clean: String = s
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let line = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    let cut: String = line.chars().take(120).collect();
    format!("{:?}", cut)
}

const RECORD: &str = "record your one retry with orchestrator-trouble_record";

/// A trouble event as what happened and what to do about it.
fn trouble_event(id: TaskId, sub: SubStatus) -> Option<(String, String)> {
    Some(match sub {
        SubStatus::NeedsInput => (
            format!("task #{id}'s agent needs input"),
            "read what it asks, then answer it or pass it on".to_string(),
        ),
        SubStatus::Stale => (
            format!("task #{id}'s agent is stale"),
            format!(
                "if it waits for your answer or for an open item, answer it or leave it; \
                 otherwise {RECORD} and ask it for status"
            ),
        ),
        SubStatus::Crashed => (
            format!("task #{id}'s agent crashed"),
            format!("{RECORD} and resume it with task_resume"),
        ),
        SubStatus::Conflict => (
            format!("task #{id}'s wrap-up hit a conflict"),
            format!("{RECORD} and tell its agent to resolve it and wrap up again"),
        ),
        _ => return None,
    })
}

/// `event` with who made the change, from the newest of `task`'s changes
/// that `matches`; `event` as it is when none does.
fn by_actor(
    event: String,
    since: i64,
    reads: &EpicReads,
    task: TaskId,
    matches: &dyn Fn(&TaskChange) -> bool,
) -> String {
    let newest = reads
        .changes
        .iter()
        .filter(|c| c.id > since && c.task_id == task && matches(c))
        .max_by_key(|c| c.id);
    match newest {
        Some(change) => format!("{event} (by {})", change.actor.label()),
        None => event,
    }
}

fn changed_to(field: ChangeField, to: Option<&str>) -> impl Fn(&TaskChange) -> bool + '_ {
    move |c| c.field == field && c.to.as_deref() == to
}

/// What changed between two ticks' subtrees, in the scope
/// `WokenByItsSubtreeOnly` gives.
pub(super) fn changes(prev: &Subtree, cur: &Subtree, reads: &EpicReads) -> Vec<String> {
    let mut events = Vec::new();
    for (id, now) in &cur.tasks {
        let by = |event: String, matches: &dyn Fn(&TaskChange) -> bool| {
            by_actor(event, prev.newest_change, reads, *id, matches)
        };
        let Some(was) = prev.tasks.get(id) else {
            events.push(by(format!("task #{} is new in the epic", id), &|c| {
                matches!(c.field, ChangeField::Created | ChangeField::Epic)
            }));
            continue;
        };
        if was.ready != now.ready && now.status == TaskStatus::Backlog {
            let (event, to) = if now.ready {
                (format!("task #{} was marked ready", id), Some("ready"))
            } else {
                (format!("task #{} is no longer marked ready", id), None)
            };
            events.push(by(event, &changed_to(ChangeField::Ready, to)));
        }
        if was.status != now.status {
            let moved = by(
                format!(
                    "task #{} moved from {} to {}",
                    id,
                    was.status.as_str(),
                    now.status.as_str()
                ),
                &changed_to(ChangeField::Status, Some(now.status.as_str())),
            );
            let open = (now.status == TaskStatus::Done)
                .then(|| open_items_line(reads, *id))
                .flatten();
            match open {
                Some(open) => events.push(format!("{moved}: {open}")),
                None => events.push(moved),
            }
        }
        if was.sub_status != now.sub_status {
            if let Some((what, advice)) = trouble_event(*id, now.sub_status) {
                let what = by(
                    what,
                    &changed_to(ChangeField::SubStatus, Some(now.sub_status.as_str())),
                );
                events.push(format!("{what}: {advice}"));
            }
        }
    }
    for id in prev.tasks.keys().filter(|id| !cur.tasks.contains_key(id)) {
        if let Some(open) = open_items_line(reads, *id) {
            events.push(format!("task #{} left the epic: {open}", id));
        }
    }
    for request in reads
        .requests
        .iter()
        .filter(|r| cur.failed_starts.contains(&r.id.0) && !prev.failed_starts.contains(&r.id.0))
    {
        events.push(format!(
            "the start of task #{} failed (reason {}): under marked_only wait for a fresh ready mark. Under may_mark_ready you may set it. Then {RECORD} and retry",
            request.task_id,
            quoted_reason(request.reason.as_deref().unwrap_or("none given"))
        ));
    }
    for item in reads.items.iter().filter(|i| {
        i.is_open() && cur.answered_items.contains(&i.id) && !prev.answered_items.contains(&i.id)
    }) {
        events.push(answered_event(item, cur));
    }
    for item in reads
        .items
        .iter()
        .filter(|i| cur.resolved_items.contains(&i.id) && !prev.resolved_items.contains(&i.id))
    {
        events.push(format!("waiting item #{} was resolved", item.id));
    }
    events
}

/// agent-health.allium: AnswerShownInFullOrReadFirst. A condition in the
/// text can qualify the selection, so show both fields or neither.
fn wake_answer(item: &WaitingItem, answer: &crate::models::ItemAnswer) -> String {
    const WAKE_ANSWER_MAX_CHARS: usize = 120;
    let label = answer
        .option
        .and_then(|n| item.option(n))
        .map(|o| o.label.as_str());
    let text = answer.text.as_deref();
    if [label, text]
        .into_iter()
        .flatten()
        .any(|s| s.chars().nth(WAKE_ANSWER_MAX_CHARS).is_some())
    {
        let read = match item.epic_id {
            Some(epic) => format!(r#"epic_search(epic_id="{epic}")"#),
            None => "board-orchestrator_read".to_string(),
        };
        return format!(
            "the answer was too long to show. You must read the full answer to item #{} \
             with {read} before acting or relaying it",
            item.id
        );
    }

    let option = answer.option.map(|n| match label {
        Some(label) => format!("option {n} {label:?}"),
        None => format!("option {n}"),
    });
    let text = text.map(|t| format!("text {t:?}"));
    [option, text]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(", ")
}

/// `orchestrators.allium: ActsOnTheOperatorsAnswer`: the answer, and what to
/// do with it.
fn answered_event(item: &WaitingItem, cur: &Subtree) -> String {
    let Some(answer) = &item.answer else {
        return format!("waiting item #{} was answered", item.id);
    };
    let given = wake_answer(item, answer);
    let Some(task) = item.task_id else {
        return format!(
            "waiting item #{} of the epic was answered: {given}: act on it, then resolve the item",
            item.id
        );
    };
    let ended = match cur.tasks.get(&task) {
        None => Some("gone"),
        Some(t) if t.status == TaskStatus::Done => Some("done"),
        Some(_) => None,
    };
    match ended {
        Some(state) => format!(
            "waiting item #{} of task #{}, which is {state}, was answered: {given}: act on it \
             yourself with a follow-up task or a running sibling, record it with \
             orchestrator-answer_record, then resolve the item",
            item.id, task
        ),
        None => format!(
            "waiting item #{} of task #{} was answered: {given}: relay it to the task's agent, \
             record it with orchestrator-answer_record, then resolve the item",
            item.id, task
        ),
    }
}

/// `ATasksEndNamesItsOpenItems`: the open items of `task` and what to do
/// with them, or `None` when it has none.
fn open_items_line(reads: &EpicReads, task: TaskId) -> Option<String> {
    let open: Vec<String> = open_items_of(reads, task)
        .map(|i| format!("#{}", i.id))
        .collect();
    (!open.is_empty()).then(|| {
        format!(
            "its open items {}: resolve those that no longer apply and keep its questions open",
            open.join(", ")
        )
    })
}

fn open_items_of<'a>(reads: &'a EpicReads, task: TaskId) -> impl Iterator<Item = &'a WaitingItem> {
    reads
        .items
        .iter()
        .copied()
        .filter(move |i| i.task_id == Some(task) && i.is_open())
}

fn has_open_item(reads: &EpicReads, task: TaskId) -> bool {
    open_items_of(reads, task).next().is_some()
}

/// The newest entry of `kind` (and `trouble`, when given) per task.
fn newest_per_task<'a>(
    log: &'a [OrchestratorLogEntry],
    kind: LogEntryKind,
    trouble: Option<&str>,
) -> BTreeMap<TaskId, &'a OrchestratorLogEntry> {
    let mut newest: BTreeMap<TaskId, &OrchestratorLogEntry> = BTreeMap::new();
    for e in log
        .iter()
        .filter(|e| e.kind == kind && (trouble.is_none() || e.trouble.as_deref() == trouble))
    {
        if let Some(task) = e.task_id {
            let slot = newest.entry(task).or_insert(e);
            if e.at > slot.at {
                *slot = e;
            }
        }
    }
    newest
}

/// The pings and review reminders that came due at `now` and were not woken
/// for yet (`AgentPingExpired`, `ReviewReminderDue`).
pub(super) fn due(reads: &EpicReads, now: DateTime<Utc>, woken: &mut Woken) -> Vec<String> {
    let mut events = Vec::new();
    let task = |id: TaskId| reads.tasks.iter().find(|t| t.id == id);
    for (id, entry) in newest_per_task(
        reads.log,
        LogEntryKind::ActedOnTrouble,
        Some(SubStatus::Stale.as_str()),
    ) {
        let Some(t) = task(id) else { continue };
        if t.sub_status != SubStatus::Stale
            || entry.at + ping_wait() > now
            || has_open_item(reads, id)
            || !woken.timers.insert(entry.id)
        {
            continue;
        }
        events.push(format!(
            "task #{}'s agent did not answer your status ping: raise a waiting item",
            id
        ));
    }
    for (id, entry) in newest_per_task(reads.log, LogEntryKind::Review, None) {
        let Some(t) = task(id) else { continue };
        let raised_since = reads
            .items
            .iter()
            .any(|i| i.task_id == Some(id) && i.raised_at > entry.at);
        if t.status != TaskStatus::Review
            || entry.at + review_reminder_after() > now
            || raised_since
            || has_open_item(reads, id)
            || !woken.timers.insert(entry.id)
        {
            continue;
        }
        events.push(format!(
            "task #{} has waited in review for {} hours (sub-status {}): raise a waiting item for \
             the operator, unless that sub-status shows the operator has given their review and \
             it waits on the other author",
            id,
            review_reminder_after().num_hours(),
            t.sub_status.as_str()
        ));
    }
    events
}

/// The board restarted and adopted a live window.
pub(super) fn restart_event() -> String {
    "the board restarted: check the board for what changed while it was away. Tools the new \
     board added reach you only after you restart yourself with orchestrator_restart on your \
     own epic"
        .to_string()
}

pub(super) const RESTART_REQUEST: &str =
    "a restart of your session was asked: end your turn now; the board restarts the session \
         when the turn ends and resumes this conversation";

/// `WokenByItsSubtreeOnly`: a restart of the session was asked
/// (`orchestrators.allium: AskToRestartARunningOrchestrator`), once per ask.
pub(super) fn restart_asked(asked: Option<DateTime<Utc>>, woken: &mut Woken) -> Option<String> {
    let asked = asked?;
    if woken.restart_ask == Some(asked) {
        return None;
    }
    woken.restart_ask = Some(asked);
    Some(RESTART_REQUEST.to_string())
}

/// `BoardWaitsForTheSummary`'s ask.
pub(super) fn summary_event(epic: EpicId) -> String {
    format!(
        "epic #{} is done: curate its knowledge, then record your closing summary with orchestrator-summary_record",
        epic
    )
}

/// The one line sent to the orchestrator's inbox.
pub(super) fn wake_line(epic: EpicId, events: &[String]) -> String {
    let mut line = format!("[dispatch] Epic #{}: {}.", epic, events.join("; "));
    if events.iter().any(|e| e.contains(RECORD)) {
        line.push_str(" If a retry record is refused, raise a waiting item instead.");
    }
    line
}

/// What the board does about a finished epic's live session this tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SummaryStep {
    /// Ask for the closing summary and keep the window.
    Ask,
    /// Asked; keep the window until a turn completes or the wait passes.
    Wait,
    /// End the session.
    End,
}

/// When the board asked, by its own clock, and the newest log entry id of
/// the epic then.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct SummaryAsk {
    pub at: DateTime<Utc>,
    pub log_then: i64,
}

impl SummaryAsk {
    pub(super) fn answered(self, log: &[OrchestratorLogEntry]) -> bool {
        log.iter()
            .any(|e| e.kind == LogEntryKind::Summary && e.id > self.log_then)
    }
}

/// The newest entry id of `log`, `0` when it is empty.
pub(super) fn newest_entry(log: &[OrchestratorLogEntry]) -> i64 {
    log.iter().map(|e| e.id).max().unwrap_or(0)
}

/// The session ends once a summary entry newer than the ask is in the log,
/// or the wait has passed. A turn that ends without one, such as a turn
/// already running when the ask was typed, does not end it.
pub(super) fn summary_step(
    ask: Option<SummaryAsk>,
    log: &[OrchestratorLogEntry],
    now: DateTime<Utc>,
) -> SummaryStep {
    let Some(ask) = ask else {
        return SummaryStep::Ask;
    };
    if ask.answered(log) || now >= ask.at + crate::models::orchestrator_summary_wait() {
        SummaryStep::End
    } else {
        SummaryStep::Wait
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{DispatchMode, DispatchOrigin, DispatchRequestId, TaskBuilder};

    const HOST: &str = "host-a";

    fn at(min: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_800_000_000, 0).unwrap() + Duration::minutes(min)
    }

    fn task(id: u128, status: TaskStatus, sub: SubStatus, host: Option<&str>) -> Task {
        let mut t = TaskBuilder::new(id)
            .title(format!("t{id}"))
            .epic(Some(1))
            .status(status)
            .sub_status(sub)
            .build();
        t.host = host.map(String::from);
        t
    }

    fn entry(
        id: i64,
        kind: LogEntryKind,
        task: u128,
        trouble: Option<&str>,
        when: DateTime<Utc>,
    ) -> OrchestratorLogEntry {
        OrchestratorLogEntry {
            id,
            epic_id: EpicId(1),
            host: HOST.into(),
            at: when,
            kind,
            task_id: Some(TaskId(task)),
            text: "x".into(),
            question: None,
            trouble: trouble.map(String::from),
        }
    }

    fn item(
        id: i64,
        task: u128,
        raised: DateTime<Utc>,
        resolved: Option<DateTime<Utc>>,
    ) -> WaitingItem {
        WaitingItem {
            id,
            epic_id: Some(EpicId(1)),
            host: HOST.into(),
            task_id: Some(TaskId(task)),
            about: "may I?".into(),
            tried: "t".into(),
            recommendation: "r".into(),
            options: vec![],
            answer: None,
            raised_at: raised,
            notified_at: None,
            resolved_at: resolved,
        }
    }

    fn failed_request(id: i64, task: u128, requested: DateTime<Utc>) -> DispatchRequest {
        DispatchRequest {
            id: DispatchRequestId(id),
            task_id: TaskId(task),
            host: HOST.into(),
            requested_by: "me".into(),
            mode: DispatchMode::Dispatch,
            origin: DispatchOrigin::Mcp,
            state: DispatchRequestState::Failed,
            requested_at: requested,
            claimed_at: None,
            finished_at: None,
            reason: Some("worktree exists".into()),
            worktree: None,
            tmux_window: None,
            reused_worktree: false,
            deadline: requested,
        }
    }

    fn reads<'a>(
        tasks: &'a [Task],
        items: &'a [WaitingItem],
        log: &'a [OrchestratorLogEntry],
        requests: &'a [DispatchRequest],
        ready: &[u128],
    ) -> EpicReads<'a> {
        EpicReads {
            tasks: tasks.iter().collect(),
            ready: ready.iter().map(|i| TaskId(*i)).collect(),
            items: items.iter().collect(),
            log,
            requests,
            changes: &[],
        }
    }

    fn diff(before: &EpicReads, after: &EpicReads) -> Vec<String> {
        changes(&subtree(before), &subtree(after), after)
    }

    fn change(
        id: i64,
        task: u128,
        field: ChangeField,
        to: Option<&str>,
        actor: crate::models::ChangeActor,
    ) -> TaskChange {
        TaskChange {
            id,
            task_id: TaskId(task),
            at: at(id),
            field,
            from: None,
            to: to.map(str::to_string),
            actor,
        }
    }

    /// `agent-health.allium: WakeTheOrchestrator`: an event about a task
    /// change names who made it, from the newest matching change.
    #[test]
    fn a_change_event_names_who_made_it() {
        use crate::models::{ChangeActor, SystemComponent};
        let before = [
            task(10, TaskStatus::Running, SubStatus::Active, Some(HOST)),
            task(12, TaskStatus::Backlog, SubStatus::None, None),
        ];
        let after = [
            task(10, TaskStatus::Backlog, SubStatus::None, Some(HOST)),
            task(12, TaskStatus::Backlog, SubStatus::None, None),
            task(13, TaskStatus::Backlog, SubStatus::None, None),
        ];
        let recorded = [
            change(
                1,
                10,
                ChangeField::Status,
                Some("backlog"),
                ChangeActor::Operator,
            ),
            change(
                2,
                10,
                ChangeField::Status,
                Some("running"),
                ChangeActor::Operator,
            ),
            change(
                3,
                10,
                ChangeField::Status,
                Some("backlog"),
                ChangeActor::Agent("ismail4".into()),
            ),
            change(
                4,
                12,
                ChangeField::Ready,
                Some("ready"),
                ChangeActor::Orchestrator("maja2".into()),
            ),
            change(
                5,
                13,
                ChangeField::Created,
                Some("backlog"),
                ChangeActor::System(SystemComponent::Feed),
            ),
        ];
        let before_reads = reads(&before, &[], &[], &[], &[]);
        let after_reads = EpicReads {
            changes: &recorded,
            ..reads(&after, &[], &[], &[], &[12])
        };
        assert_eq!(
            diff(&before_reads, &after_reads),
            vec![
                "task #00000000-0000-0000-0000-00000000000a moved from running to backlog (by ismail4)",
                "task #00000000-0000-0000-0000-00000000000c was marked ready (by orchestrator maja2)",
                "task #00000000-0000-0000-0000-00000000000d is new in the epic (by the feed)",
            ]
        );
    }

    /// An event names only a change recorded since the tick before it: an
    /// older matching record does not stand in for one that was not made.
    #[test]
    fn a_change_recorded_before_the_last_tick_names_no_one() {
        use crate::models::ChangeActor;
        let tasks = [task(12, TaskStatus::Backlog, SubStatus::None, None)];
        let old = [change(
            1,
            12,
            ChangeField::Ready,
            None,
            ChangeActor::Operator,
        )];
        let before_reads = EpicReads {
            changes: &old,
            ..reads(&tasks, &[], &[], &[], &[12])
        };
        let after_reads = EpicReads {
            changes: &old,
            ..reads(&tasks, &[], &[], &[], &[])
        };
        assert_eq!(
            diff(&before_reads, &after_reads),
            vec!["task #00000000-0000-0000-0000-00000000000c is no longer marked ready"]
        );
    }

    /// A trouble event names its actor after what happened, before what to
    /// do about it.
    #[test]
    fn a_trouble_event_names_its_actor_before_the_advice() {
        use crate::models::{ChangeActor, SystemComponent};
        let before = [task(10, TaskStatus::Running, SubStatus::Active, Some(HOST))];
        let after = [task(
            10,
            TaskStatus::Running,
            SubStatus::Crashed,
            Some(HOST),
        )];
        let recorded = [change(
            1,
            10,
            ChangeField::SubStatus,
            Some("crashed"),
            ChangeActor::System(SystemComponent::Health),
        )];
        let after_reads = EpicReads {
            changes: &recorded,
            ..reads(&after, &[], &[], &[], &[])
        };
        let events = diff(&reads(&before, &[], &[], &[], &[]), &after_reads);
        assert!(
            events[0].starts_with("task #00000000-0000-0000-0000-00000000000a's agent crashed (by the health check): "),
            "{events:?}"
        );
    }

    /// A change with no record, such as one made before changes were
    /// recorded, says nothing about who made it.
    #[test]
    fn a_change_with_no_record_names_no_one() {
        let before = [task(10, TaskStatus::Running, SubStatus::Active, Some(HOST))];
        let after = [task(10, TaskStatus::Backlog, SubStatus::None, Some(HOST))];
        assert_eq!(
            diff(
                &reads(&before, &[], &[], &[], &[]),
                &reads(&after, &[], &[], &[], &[])
            ),
            vec!["task #00000000-0000-0000-0000-00000000000a moved from running to backlog"]
        );
    }

    #[test]
    fn nothing_changed_wakes_nothing() {
        let tasks = [task(10, TaskStatus::Running, SubStatus::Active, Some(HOST))];
        let r = reads(&tasks, &[], &[], &[], &[]);
        assert!(diff(&r, &r).is_empty());
    }

    #[test]
    fn a_new_task_and_a_ready_mark_wake_it_for_the_whole_subtree() {
        let before = [task(
            10,
            TaskStatus::Backlog,
            SubStatus::None,
            Some("host-b"),
        )];
        let after = [
            before[0].clone(),
            task(11, TaskStatus::Backlog, SubStatus::None, None),
        ];
        let events = diff(
            &reads(&before, &[], &[], &[], &[]),
            &reads(&after, &[], &[], &[], &[10]),
        );
        assert_eq!(
            events,
            vec![
                "task #00000000-0000-0000-0000-00000000000a was marked ready",
                "task #00000000-0000-0000-0000-00000000000b is new in the epic"
            ]
        );
    }

    #[test]
    fn status_and_trouble_wake_it_whatever_host_a_task_names() {
        let before = [
            task(10, TaskStatus::Running, SubStatus::Active, Some(HOST)),
            task(11, TaskStatus::Running, SubStatus::Active, Some("host-b")),
            task(12, TaskStatus::Running, SubStatus::Active, Some(HOST)),
        ];
        let after = [
            task(10, TaskStatus::Running, SubStatus::Crashed, Some(HOST)),
            task(
                11,
                TaskStatus::Review,
                SubStatus::AwaitingReview,
                Some("host-b"),
            ),
            task(
                12,
                TaskStatus::Review,
                SubStatus::AwaitingReview,
                Some(HOST),
            ),
        ];
        let events = diff(
            &reads(&before, &[], &[], &[], &[]),
            &reads(&after, &[], &[], &[], &[]),
        );
        assert_eq!(events.len(), 3, "{events:?}");
        assert!(
            events[0].starts_with("task #00000000-0000-0000-0000-00000000000a's agent crashed"),
            "{events:?}"
        );
        assert!(
            events[0].contains("orchestrator-trouble_record"),
            "{events:?}"
        );
        assert_eq!(
            events[1],
            "task #00000000-0000-0000-0000-00000000000b moved from running to review"
        );
        assert_eq!(
            events[2],
            "task #00000000-0000-0000-0000-00000000000c moved from running to review"
        );
    }

    // obligation: rule-success.WakeTheOrchestrator
    #[test]
    fn a_failed_start_the_orchestrator_asked_for_wakes_it_once() {
        let tasks = [task(10, TaskStatus::Backlog, SubStatus::None, None)];
        let log = [entry(1, LogEntryKind::StartedTask, 10, None, at(0))];
        let mine = [failed_request(7, 10, at(0))];
        let someone_elses = [failed_request(8, 10, at(5))];

        let woke = diff(
            &reads(&tasks, &[], &log, &[], &[]),
            &reads(&tasks, &[], &log, &mine, &[]),
        );
        assert_eq!(woke.len(), 1, "{woke:?}");
        assert!(
            woke[0].contains("marked_only") && woke[0].contains("may_mark_ready"),
            "{woke:?}"
        );
        assert!(
            woke[0].contains("the start of task #00000000-0000-0000-0000-00000000000a failed (reason \"worktree exists\")"),
            "{woke:?}"
        );
        assert!(diff(
            &reads(&tasks, &[], &log, &mine, &[]),
            &reads(&tasks, &[], &log, &mine, &[])
        )
        .is_empty());
        assert!(diff(
            &reads(&tasks, &[], &log, &[], &[]),
            &reads(&tasks, &[], &log, &someone_elses, &[])
        )
        .is_empty());
    }

    /// agent-health.allium: OrchestratorWakeEvents; orchestrators.allium:
    /// ActsOnTheOperatorsAnswer. The wake names the item, its task and the
    /// answer, and says what to do with it.
    #[test]
    fn an_answered_item_wakes_it_with_the_answer() {
        let tasks = [task(10, TaskStatus::Running, SubStatus::Active, Some(HOST))];
        let mut open = item(3, 10, at(0), None);
        open.options = vec![
            crate::models::ItemOption {
                label: "keep it".into(),
                leads_to: "x".into(),
                recommended: true,
            },
            crate::models::ItemOption {
                label: "drop it".into(),
                leads_to: "y".into(),
                recommended: false,
            },
        ];
        let mut answered = open.clone();
        answered.answer = Some(crate::models::ItemAnswer {
            at: at(1),
            option: Some(1),
            text: Some("tell the team".into()),
            by: crate::models::AnsweredBy::Operator,
            rule: None,
        });
        let (before, after) = ([open], [answered]);

        let events = diff(
            &reads(&tasks, &before, &[], &[], &[]),
            &reads(&tasks, &after, &[], &[], &[]),
        );

        assert_eq!(
            events,
            vec![
                "waiting item #3 of task #00000000-0000-0000-0000-00000000000a was answered: option 1 \"keep it\", text \"tell the team\": \
                 relay it to the task's agent, record it with orchestrator-answer_record, then resolve the item"
            ]
        );
    }

    fn answer_wake(task_id: Option<TaskId>, label: &str, text: &str) -> String {
        let tasks = [task(10, TaskStatus::Running, SubStatus::Active, Some(HOST))];
        let mut open = item(304, 10, at(0), None);
        open.epic_id = Some(EpicId(42));
        open.task_id = task_id;
        open.options.push(crate::models::ItemOption {
            label: label.into(),
            leads_to: "start work".into(),
            recommended: true,
        });
        let mut answered = open.clone();
        answered.answer = Some(crate::models::ItemAnswer {
            at: at(1),
            option: Some(1),
            text: Some(text.into()),
            by: crate::models::AnsweredBy::BoardOrchestrator,
            rule: Some("board.md:3 \"decide while I am away\"".into()),
        });
        let events = diff(
            &reads(&tasks, &[open], &[], &[], &[]),
            &reads(&tasks, &[answered], &[], &[], &[]),
        );
        wake_line(EpicId(42), &events)
    }

    // obligation: rule-success.WakeTheOrchestrator
    #[test]
    fn a_multi_paragraph_answer_requires_reading_the_whole_item_before_relay() {
        let line = answer_wake(
            Some(TaskId(10)),
            "Start now",
            "Go ahead with the fix. Confirm the cause, add a regression test and verify the \
             change on your branch. Report the commit when ready.\n\n\
             Nothing lands on main until the operator is back.",
        );
        assert!(line.contains("waiting item #304 of task #"), "{line}");
        assert!(line.contains("answer was too long to show"), "{line}");
        assert!(line.contains(
            r#"read the full answer to item #304 with epic_search(epic_id="00000000-0000-0000-0000-00000000002a") before acting or relaying"#
        ), "{line}");
        assert!(
            !line.contains("option 1") && !line.contains("Start now") && !line.contains("Go ahead"),
            "{line}"
        );
        assert!(line.contains("relay it to the task's agent"), "{line}");
    }

    // obligation: config-default.wake_answer_max_chars
    #[test]
    fn each_field_fits_at_120_characters_and_hides_the_entire_answer_at_121() {
        let label = "é".repeat(120);
        let text = "界".repeat(120);
        let line = answer_wake(None, &label, &text);
        assert!(
            line.contains(&format!(r#"option 1 "{label}", text "{text}""#)),
            "{line}"
        );

        for line in [
            answer_wake(None, &format!("{label}!"), &text),
            answer_wake(None, &label, &format!("{text}!")),
        ] {
            assert!(
                line.contains("waiting item #304 of the epic was answered"),
                "{line}"
            );
            assert!(
                line.contains("too long to show") && line.contains("epic_search("),
                "{line}"
            );
            assert!(
                !line.contains("option 1") && !line.contains(['é', '界']),
                "{line}"
            );
            assert!(line.contains("act on it, then resolve the item"), "{line}");
        }
    }

    // obligation: rule-success.WakeTheOrchestrator
    #[test]
    fn a_short_multiline_answer_keeps_its_spacing_on_one_line() {
        let line = answer_wake(None, "Go\nslow", "Yes  but\n\nwait for \"OK\".\tA\\B");
        assert!(
            line.contains(r#"option 1 "Go\nslow", text "Yes  but\n\nwait for \"OK\".\tA\\B""#),
            "{line}"
        );
        assert!(!line.chars().any(char::is_control), "{line}");
    }

    /// agent-health.allium: ATasksEndNamesItsOpenItems. An answer to an item
    /// of a task that is done, or gone from the subtree, says to act on it
    /// itself: there is no agent to relay it to.
    #[test]
    fn an_answer_to_an_item_of_a_finished_task_says_to_act_on_it() {
        let open = item(3, 10, at(0), None);
        let mut answered = open.clone();
        answered.answer = Some(crate::models::ItemAnswer {
            at: at(1),
            option: None,
            text: Some("hex grid".into()),
            by: crate::models::AnsweredBy::Operator,
            rule: None,
        });
        let (before, after) = ([open], [answered]);
        let done = [task(10, TaskStatus::Done, SubStatus::None, None)];

        for (tasks, state) in [(&done[..], "done"), (&[][..], "gone")] {
            let events = diff(
                &reads(tasks, &before, &[], &[], &[]),
                &reads(tasks, &after, &[], &[], &[]),
            );
            assert_eq!(
                events,
                vec![format!(
                    "waiting item #3 of task #00000000-0000-0000-0000-00000000000a, which is {state}, was answered: text \"hex grid\": \
                     act on it yourself with a follow-up task or a running sibling, record it with \
                     orchestrator-answer_record, then resolve the item"
                )]
            );
        }
    }

    /// agent-health.allium: ATasksEndNamesItsOpenItems. A task that finishes
    /// or leaves the subtree with open items names them; one with none wakes
    /// as before, or not at all.
    #[test]
    fn a_task_that_ends_with_open_items_names_them() {
        let running = [
            task(10, TaskStatus::Running, SubStatus::Active, None),
            task(11, TaskStatus::Running, SubStatus::Active, None),
            task(12, TaskStatus::Done, SubStatus::None, None),
        ];
        let after = [task(10, TaskStatus::Done, SubStatus::None, None)];
        let items = [
            item(3, 10, at(0), None),
            item(4, 10, at(0), Some(at(1))),
            item(5, 11, at(0), None),
            item(6, 10, at(0), None),
        ];

        let events = diff(
            &reads(&running, &items, &[], &[], &[]),
            &reads(&after, &items, &[], &[], &[]),
        );

        let keep = "resolve those that no longer apply and keep its questions open";
        assert_eq!(
            events,
            vec![
                format!("task #00000000-0000-0000-0000-00000000000a moved from running to done: its open items #3, #6: {keep}"),
                format!("task #00000000-0000-0000-0000-00000000000b left the epic: its open items #5: {keep}"),
            ]
        );
    }

    /// epic-pane.allium: ItemsAreTheEpicsUnresolvedItems. An answered item
    /// wakes the epic's orchestrator, whatever host it names.
    #[test]
    fn an_answered_item_wakes_it_whatever_host_it_names() {
        let tasks = [task(10, TaskStatus::Running, SubStatus::Active, Some(HOST))];
        let open = WaitingItem {
            host: "host-b".into(),
            ..item(3, 10, at(0), None)
        };
        let answered = WaitingItem {
            answer: Some(crate::models::ItemAnswer {
                at: at(1),
                option: None,
                text: Some("go".into()),
                by: crate::models::AnsweredBy::Operator,
                rule: None,
            }),
            ..open.clone()
        };
        let (before, after) = ([open], [answered]);

        let events = diff(
            &reads(&tasks, &before, &[], &[], &[]),
            &reads(&tasks, &after, &[], &[], &[]),
        );

        assert_eq!(events.len(), 1, "{events:?}");
    }

    #[test]
    fn a_resolved_item_wakes_it() {
        let tasks = [task(10, TaskStatus::Running, SubStatus::Active, Some(HOST))];
        let open = [item(3, 10, at(0), None)];
        let resolved = [item(3, 10, at(0), Some(at(1)))];
        let events = diff(
            &reads(&tasks, &open, &[], &[], &[]),
            &reads(&tasks, &resolved, &[], &[], &[]),
        );
        assert_eq!(events, vec!["waiting item #3 was resolved"]);
    }

    #[test]
    fn an_unanswered_ping_comes_due_once_after_the_wait() {
        let tasks = [task(10, TaskStatus::Running, SubStatus::Stale, Some(HOST))];
        let log = [entry(
            1,
            LogEntryKind::ActedOnTrouble,
            10,
            Some("stale"),
            at(0),
        )];
        let r = reads(&tasks, &[], &log, &[], &[]);
        let mut woken = Woken::default();

        assert!(due(&r, at(9), &mut woken).is_empty());
        let events = due(&r, at(10), &mut woken);
        assert_eq!(events.len(), 1, "{events:?}");
        assert!(events[0].contains("did not answer your status ping"));
        assert!(due(&r, at(11), &mut woken).is_empty(), "once per entry");
    }

    #[test]
    fn a_ping_skips_a_task_with_an_open_item_or_that_works_again() {
        let stale = [task(10, TaskStatus::Running, SubStatus::Stale, Some(HOST))];
        let working = [task(10, TaskStatus::Running, SubStatus::Active, Some(HOST))];
        let log = [entry(
            1,
            LogEntryKind::ActedOnTrouble,
            10,
            Some("stale"),
            at(0),
        )];
        let open = [item(3, 10, at(1), None)];

        assert!(due(
            &reads(&stale, &open, &log, &[], &[]),
            at(20),
            &mut Woken::default()
        )
        .is_empty());
        assert!(due(
            &reads(&working, &[], &log, &[], &[]),
            at(20),
            &mut Woken::default()
        )
        .is_empty());
    }

    #[test]
    fn a_review_reminder_comes_due_once_per_stay() {
        let tasks = [task(
            10,
            TaskStatus::Review,
            SubStatus::AwaitingReview,
            Some(HOST),
        )];
        let log = [entry(1, LogEntryKind::Review, 10, None, at(0))];
        let day = 24 * 60;

        let r = reads(&tasks, &[], &log, &[], &[]);
        assert!(due(&r, at(day - 1), &mut Woken::default()).is_empty());
        let events = due(&r, at(day), &mut Woken::default());
        assert_eq!(events.len(), 1, "{events:?}");
        assert!(
            events[0].contains("has waited in review for 24 hours (sub-status awaiting_review)"),
            "{events:?}"
        );

        // An item raised during this stay, even one already resolved, is the
        // stay's reminder: a restarted board does not remind again.
        let raised = [item(3, 10, at(day), Some(at(day + 5)))];
        let r = reads(&tasks, &raised, &log, &[], &[]);
        assert!(due(&r, at(2 * day), &mut Woken::default()).is_empty());
    }

    #[test]
    fn a_reason_is_quoted_cleaned_and_cut() {
        let typed = quoted_reason("bad\u{1b}[2J\nreason \"x\"");
        assert_eq!(typed, "\"bad [2J reason \\\"x\\\"\"");
        assert!(quoted_reason(&"y".repeat(500)).len() < 130);
    }

    #[test]
    fn the_wake_line_is_one_line_and_says_what_a_refused_record_means() {
        let line = wake_line(
            EpicId(4),
            &[{
                let (what, advice) = trouble_event(TaskId(9), SubStatus::Crashed).unwrap();
                format!("{what}: {advice}")
            }],
        );
        assert!(
            line.starts_with("[dispatch] Epic #00000000-0000-0000-0000-000000000004: task #00000000-0000-0000-0000-000000000009's agent crashed"),
            "{line}"
        );
        assert!(
            line.ends_with("If a retry record is refused, raise a waiting item instead."),
            "{line}"
        );
        assert!(!line.contains('\n'));
        let plain = wake_line(
            EpicId(4),
            &["task #00000000-0000-0000-0000-000000000009 was marked ready".into()],
        );
        assert_eq!(plain, "[dispatch] Epic #00000000-0000-0000-0000-000000000004: task #00000000-0000-0000-0000-000000000009 was marked ready.");
    }

    #[test]
    fn the_summary_ask_waits_for_the_summary_or_the_summary_wait() {
        let earlier = [entry(4, LogEntryKind::Summary, 0, None, at(-60))];
        let recorded = [
            entry(4, LogEntryKind::Summary, 0, None, at(-60)),
            entry(9, LogEntryKind::Summary, 0, None, at(2)),
        ];
        let asked = Some(SummaryAsk {
            at: at(0),
            log_then: 4,
        });
        assert_eq!(summary_step(None, &[], at(0)), SummaryStep::Ask);
        assert_eq!(summary_step(asked, &earlier, at(5)), SummaryStep::Wait);
        assert_eq!(summary_step(asked, &recorded, at(5)), SummaryStep::End);
        assert_eq!(summary_step(asked, &earlier, at(29)), SummaryStep::Wait);
        assert_eq!(summary_step(asked, &earlier, at(30)), SummaryStep::End);
    }

    /// orchestrators.allium: BoardWaitsForTheSummary, the ask.
    #[test]
    fn the_summary_ask_says_to_curate_first() {
        assert_eq!(
            summary_event(EpicId(4)),
            "epic #00000000-0000-0000-0000-000000000004 is done: curate its knowledge, then record your closing summary with orchestrator-summary_record"
        );
    }

    #[test]
    fn a_restart_ask_wakes_once_and_a_new_ask_wakes_again() {
        let mut woken = Woken::default();
        let first = Utc::now();

        assert_eq!(restart_asked(None, &mut woken), None);
        let line = restart_asked(Some(first), &mut woken).expect("the ask wakes");
        assert!(line.contains("end your turn now"), "{line}");
        assert_eq!(restart_asked(Some(first), &mut woken), None);
        assert!(restart_asked(Some(first + Duration::minutes(1)), &mut woken).is_some());
    }
}
