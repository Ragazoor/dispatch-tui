//! PR state decided in the module.
//!
//! Spec: `docs/specs/pr-workflow.allium`:
//! `ReportPrStatus` and `ReportPrUnreadable`. The host runs `gh` and posts
//! what it read; every task write below is derived here.

use super::*;

const PR_URL_TYPE: &str = "pr";

/// The task written by a PR status report, or `None` when the report changes
/// nothing: the task is no longer in review, carries no pr-typed url, or
/// already shows what the report derives. Strings
/// [`validate_pr_status_report`] does not know are refused.
pub fn apply_pr_status(
    task: Task,
    state: &str,
    review_decision: &str,
    activity: &str,
    now: &str,
) -> Result<Option<Task>, String> {
    validate_state_and_decision(state, review_decision)?;
    let activity = PrActivity::parse(activity)?;
    if task.status != REVIEW || task.url_type != PR_URL_TYPE {
        return Ok(None);
    }
    let sub_status = match state.to_uppercase().as_str() {
        "MERGED" => {
            return Ok(Some(Task {
                status: DONE.into(),
                sub_status: default_sub_status(DONE).into(),
                completed_at: now.into(),
                updated_at: now.into(),
                ..task
            }));
        }
        "CLOSED" => "pr_closed",
        // An open PR never overwrites a conflict the user has to resolve.
        _ if task.sub_status == "conflict" => return Ok(None),
        _ => open_pr_sub_status(
            &review_decision.to_uppercase(),
            &activity,
            is_review_tag(&task.tag),
        ),
    };
    Ok((task.sub_status != sub_status).then(|| Task {
        sub_status: sub_status.into(),
        updated_at: now.into(),
        ..task
    }))
}

/// The review sub_status of an open PR, in the operator's order: a change
/// request nobody re-requested, a re-request, an approval, a comment.
fn open_pr_sub_status(
    review_decision: &str,
    activity: &PrActivity,
    review_tagged: bool,
) -> &'static str {
    if activity.has_open_change_request() {
        "changes_requested"
    } else if activity.has_rerequested_reviewer() {
        "review_rerequested"
    } else if review_decision == "CHANGES_REQUESTED" {
        "changes_requested"
    } else if review_decision == "APPROVED"
        || (review_decision.is_empty() && activity.has_approving_reviewer())
    {
        "approved"
    } else if activity.has_reviewer_comment() && !review_tagged {
        "commented"
    } else {
        "awaiting_review"
    }
}

/// What a reviewer did, from one review or comment line.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ReviewerAct {
    Comment,
    Commented,
    Approved,
    ChangesRequested,
    Dismissed,
    /// A state the module does not decide on; it still proves a review.
    OtherReview,
}

/// A reviewer's current decision: their latest approval or change request,
/// unless a later dismissal withdrew it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Decision {
    Approved,
    ChangesRequested,
}

/// The activity the host read (`pr-workflow.allium: ReportPrStatus`), parsed
/// once: the author's and apps' lines and PENDING drafts already dropped.
struct PrActivity<'a> {
    requested: Vec<&'a str>,
    acts: Vec<(&'a str, ReviewerAct)>,
    decisions: Vec<(&'a str, Decision)>,
}

fn same_login(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

impl<'a> PrActivity<'a> {
    fn parse(text: &'a str) -> Result<Self, String> {
        let mut author = None;
        let mut requested = Vec::new();
        let mut lines = Vec::new();
        for raw in text.lines().filter(|l| !l.trim().is_empty()) {
            let words: Vec<&str> = raw.split_whitespace().collect();
            match words.as_slice() {
                ["author", login] => author = Some(*login),
                ["review", login, association, state] => {
                    let act = match state.to_uppercase().as_str() {
                        "PENDING" => continue,
                        "COMMENTED" => ReviewerAct::Commented,
                        "APPROVED" => ReviewerAct::Approved,
                        "CHANGES_REQUESTED" => ReviewerAct::ChangesRequested,
                        "DISMISSED" => ReviewerAct::Dismissed,
                        _ => ReviewerAct::OtherReview,
                    };
                    lines.push((*login, *association, act));
                }
                ["comment", login, association] => {
                    lines.push((*login, *association, ReviewerAct::Comment))
                }
                ["requested", login] => requested.push(*login),
                _ => return Err(format!("unknown PR activity line {raw:?}")),
            }
        }
        let acts: Vec<(&str, ReviewerAct)> = lines
            .into_iter()
            .filter(|(login, association, _)| {
                !association.eq_ignore_ascii_case("NONE")
                    && !author.is_some_and(|a| same_login(a, login))
            })
            .map(|(login, _, act)| (login, act))
            .collect();
        let mut decisions: Vec<(&str, Decision)> = Vec::new();
        for &(login, act) in &acts {
            let decision = match act {
                ReviewerAct::Approved => Some(Decision::Approved),
                ReviewerAct::ChangesRequested => Some(Decision::ChangesRequested),
                ReviewerAct::Dismissed => None,
                _ => continue,
            };
            decisions.retain(|(l, _)| !same_login(l, login));
            decisions.extend(decision.map(|d| (login, d)));
        }
        Ok(Self {
            requested,
            acts,
            decisions,
        })
    }

    fn is_requested(&self, login: &str) -> bool {
        self.requested.iter().any(|r| same_login(r, login))
    }

    fn has_decision(&self, login: &str) -> bool {
        self.decisions.iter().any(|(l, _)| same_login(l, login))
    }

    fn has_open_change_request(&self) -> bool {
        self.decisions
            .iter()
            .any(|&(login, d)| d == Decision::ChangesRequested && !self.is_requested(login))
    }

    /// Only a review proves a re-request: GitHub clears a pending request
    /// when the reviewer submits a review, not when they comment.
    fn has_rerequested_reviewer(&self) -> bool {
        self.acts
            .iter()
            .any(|&(login, act)| act != ReviewerAct::Comment && self.is_requested(login))
    }

    fn has_approving_reviewer(&self) -> bool {
        self.decisions.iter().any(|&(_, d)| d == Decision::Approved)
    }

    /// A COMMENTED review or a comment from a reviewer the PR does not ask to
    /// review and who has no decision: a decision or a pending request says
    /// more about them than their comments.
    fn has_reviewer_comment(&self) -> bool {
        self.acts.iter().any(|&(login, act)| {
            matches!(act, ReviewerAct::Comment | ReviewerAct::Commented)
                && !self.is_requested(login)
                && !self.has_decision(login)
        })
    }
}

/// Whether the raw strings `gh` printed are ones the module knows. The review
/// decision is empty for a repo without branch protection.
pub fn validate_pr_status_report(
    state: &str,
    review_decision: &str,
    activity: &str,
) -> Result<(), String> {
    validate_state_and_decision(state, review_decision)?;
    PrActivity::parse(activity).map(|_| ())
}

fn validate_state_and_decision(state: &str, review_decision: &str) -> Result<(), String> {
    if !matches!(state.to_uppercase().as_str(), "OPEN" | "MERGED" | "CLOSED") {
        return Err(format!("unknown PR state {state:?}"));
    }
    if !matches!(
        review_decision.to_uppercase().as_str(),
        "" | "APPROVED" | "CHANGES_REQUESTED" | "REVIEW_REQUIRED"
    ) {
        return Err(format!("unknown PR review decision {review_decision:?}"));
    }
    Ok(())
}

/// `ReportPrUnreadable`'s write, or `None` when nothing changes.
pub fn apply_pr_unreadable(task: Task, now: &str) -> Option<Task> {
    if task.status != REVIEW || task.url_type != PR_URL_TYPE || task.sub_status == "pr_unreachable"
    {
        return None;
    }
    Some(Task {
        sub_status: "pr_unreachable".into(),
        updated_at: now.into(),
        ..task
    })
}

// -- Reducers -----------------------------------------------------------------

/// `ReportPrStatus`: the host read a PR and posts the raw strings: its state,
/// review decision and activity, one line per review, comment, review request
/// and the author. A task that
/// is gone or no longer in review is accepted and left alone (the read raced a
/// close). A merge also runs the epic rollup and the phoenix respawn, as any
/// route into Done does.
#[spacetimedb::reducer]
pub fn report_pr_status(
    ctx: &ReducerContext,
    task_id: u128,
    state: String,
    review_decision: String,
    activity: String,
) -> Result<(), String> {
    validate_pr_status_report(&state, &review_decision, &activity)?;
    let Some(task) = ctx.db.tasks().id().find(task_id) else {
        return Ok(());
    };
    let prior_status = task.status.clone();
    let epic_id = task.epic_id;
    let stamp = now(ctx);
    let Some(mut next) = apply_pr_status(task, &state, &review_decision, &activity, &stamp)? else {
        return Ok(());
    };
    if should_respawn_phoenix(&prior_status, &next)
        && respawn_phoenix_successor_of(ctx, &next, &stamp)
    {
        next.phoenix = false;
    }
    let merged = next.status == DONE;
    write_task(ctx, next, &system_actor(SYSTEM_PR_POLLER))?;
    if merged {
        // The merge took the window with it (`agents.allium`, A4: the agent's).
        update_current_agent(&mut AgentTables(ctx), task_id, |agent| Agent {
            tmux_window: String::new(),
            waiting_on_approval: false,
            ..agent
        });
        recalculate_epic_chain(ctx, epic_id);
    }
    Ok(())
}

/// `ReportPrUnreadable`: the host gave up reading a PR (its own counter hit the
/// threshold) and says so. The reason is for the host's log, not stored.
#[spacetimedb::reducer]
pub fn report_pr_unreadable(
    ctx: &ReducerContext,
    task_id: u128,
    _reason: String,
) -> Result<(), String> {
    let Some(task) = ctx.db.tasks().id().find(task_id) else {
        return Ok(());
    };
    if let Some(next) = apply_pr_unreadable(task, &now(ctx)) {
        write_task(ctx, next, &system_actor(SYSTEM_PR_POLLER))?;
    }
    Ok(())
}
