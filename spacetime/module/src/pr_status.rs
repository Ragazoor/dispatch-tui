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
    validate_pr_status_report(state, review_decision, activity)?;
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

/// One line of the activity the host read (`pr-workflow.allium:
/// ReportPrStatus`).
enum PrActivityLine<'a> {
    Author(&'a str),
    Review {
        login: &'a str,
        association: &'a str,
        state: &'a str,
    },
    Comment {
        login: &'a str,
        association: &'a str,
    },
    Requested(&'a str),
}

struct PrActivity<'a> {
    lines: Vec<PrActivityLine<'a>>,
}

impl<'a> PrActivity<'a> {
    fn parse(text: &'a str) -> Result<Self, String> {
        let mut lines = Vec::new();
        for raw in text.lines().filter(|l| !l.trim().is_empty()) {
            let words: Vec<&str> = raw.split_whitespace().collect();
            let line = match words.as_slice() {
                ["author", login] => PrActivityLine::Author(login),
                ["review", login, association, state] => PrActivityLine::Review {
                    login,
                    association,
                    state,
                },
                ["comment", login, association] => PrActivityLine::Comment { login, association },
                ["requested", login] => PrActivityLine::Requested(login),
                _ => return Err(format!("unknown PR activity line {raw:?}")),
            };
            lines.push(line);
        }
        Ok(Self { lines })
    }

    fn is_author(&self, login: &str) -> bool {
        self.lines
            .iter()
            .any(|l| matches!(l, PrActivityLine::Author(a) if a.eq_ignore_ascii_case(login)))
    }

    fn is_requested(&self, login: &str) -> bool {
        self.lines
            .iter()
            .any(|l| matches!(l, PrActivityLine::Requested(r) if r.eq_ignore_ascii_case(login)))
    }

    /// A review or comment line written by neither the PR's author nor an
    /// app: its login and, for a review, its upper-cased state.
    fn reviewer_lines(&self) -> impl Iterator<Item = (&'a str, Option<String>)> + '_ {
        self.lines.iter().filter_map(move |l| {
            let (login, association, state) = match l {
                PrActivityLine::Review {
                    login,
                    association,
                    state,
                } if !state.eq_ignore_ascii_case("PENDING") => {
                    (*login, *association, Some(state.to_uppercase()))
                }
                PrActivityLine::Comment { login, association } => (*login, *association, None),
                _ => return None,
            };
            let counts = !association.eq_ignore_ascii_case("NONE") && !self.is_author(login);
            counts.then_some((login, state))
        })
    }

    /// Each reviewer's decisive review state: the latest APPROVED or
    /// CHANGES_REQUESTED, with a DISMISSED withdrawing the one before it.
    fn decisive_states(&self) -> Vec<(&'a str, String)> {
        let mut decisive: Vec<(&'a str, String)> = Vec::new();
        for (login, state) in self.reviewer_lines() {
            let Some(state) = state else { continue };
            if !matches!(
                state.as_str(),
                "APPROVED" | "CHANGES_REQUESTED" | "DISMISSED"
            ) {
                continue;
            }
            decisive.retain(|(l, _)| !l.eq_ignore_ascii_case(login));
            if state != "DISMISSED" {
                decisive.push((login, state));
            }
        }
        decisive
    }

    fn has_open_change_request(&self) -> bool {
        self.decisive_states()
            .iter()
            .any(|(login, state)| state == "CHANGES_REQUESTED" && !self.is_requested(login))
    }

    /// Only a review proves a re-request: GitHub clears a pending request
    /// when the reviewer submits a review, not when they comment.
    fn has_rerequested_reviewer(&self) -> bool {
        self.reviewer_lines()
            .any(|(login, state)| state.is_some() && self.is_requested(login))
    }

    fn has_approving_reviewer(&self) -> bool {
        self.decisive_states()
            .iter()
            .any(|(_, state)| state == "APPROVED")
    }

    /// A COMMENTED review or a comment from a reviewer the PR does not ask to
    /// review and who has no decisive review: a decision or a pending request
    /// says more about them than their comments.
    fn has_reviewer_comment(&self) -> bool {
        let decisive = self.decisive_states();
        self.reviewer_lines().any(|(login, state)| {
            state.is_none_or(|s| s == "COMMENTED")
                && !self.is_requested(login)
                && !decisive.iter().any(|(l, _)| l.eq_ignore_ascii_case(login))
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
    PrActivity::parse(activity)?;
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
    task_id: i64,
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
    task_id: i64,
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
