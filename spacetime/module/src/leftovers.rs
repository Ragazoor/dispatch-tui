//! `orchestrators.allium: SecondMachinesLeftoversGo` (ADR 0007): the rows a
//! second machine left in the store go, once.

use super::*;
use std::collections::{HashMap, HashSet};

/// Run once by `stamp_rules_version_on_connect`
/// (`SECOND_MACHINE_CLEANUP_RULES_VERSION`). Deletes only copies and rows
/// that hold no work; every other row of another host stays, and so does
/// its host row.
pub fn remove_second_machines_leftovers(ctx: &ReducerContext) {
    let Some(kept) = kept_host(ctx) else {
        return;
    };
    let other = |host: &str| host != kept.id;

    let copied_notes: Vec<i64> = ctx
        .db
        .epic_notes()
        .iter()
        .filter(|n| other(&n.host))
        .filter(|n| {
            ctx.notes_of_epic(n.epic_id).iter().any(|k| {
                k.host == kept.id && k.text == n.text && k.done == n.done && k.written_at == n.written_at
            })
        })
        .map(|n| n.id)
        .collect();
    for id in copied_notes {
        ctx.db.epic_notes().id().delete(id);
    }

    let copied_switches: Vec<i64> = ctx
        .db
        .host_orchestrations()
        .iter()
        .filter(|s| other(&s.host))
        .filter(|s| {
            ctx.orchestrations_of_epic(s.epic_id)
                .into_iter()
                .find(|k| k.host == kept.id)
                .is_some_and(|k| k.start_rule == s.start_rule && k.max_parallel == s.max_parallel)
        })
        .map(|s| s.id)
        .collect();
    for id in copied_switches {
        ctx.db.host_orchestrations().id().delete(id);
    }

    let switchless: Vec<i64> = ctx
        .db
        .orchestrators()
        .iter()
        .filter(|o| other(&o.host))
        .filter(|o| {
            !ctx.orchestrations_of_epic(o.epic_id)
                .iter()
                .any(|s| s.host == o.host)
        })
        .map(|o| o.id)
        .collect();
    for id in switchless {
        ctx.db.orchestrators().id().delete(id);
    }

    let other_boards: Vec<i64> = ctx
        .db
        .board_orchestrators()
        .iter()
        .filter(|b| other(&b.host))
        .map(|b| b.id)
        .collect();
    for id in other_boards {
        ctx.db.board_orchestrators().id().delete(id);
    }

    let dead_claims: Vec<i64> = ctx
        .db
        .poll_owners()
        .iter()
        .filter(|c| other(&c.host) || !scope_exists(ctx, c))
        .map(|c| c.id)
        .collect();
    for id in dead_claims {
        ctx.db.poll_owners().id().delete(id);
    }

    let named = named_hosts(ctx);
    let unnamed: Vec<String> = ctx
        .db
        .hosts()
        .iter()
        .filter(|h| other(&h.id) && !named.contains(&h.id))
        .map(|h| h.id)
        .collect();
    for id in unnamed {
        ctx.db.hosts().id().delete(id);
    }

    if kept.owner.is_empty() {
        return;
    }
    let owners: Vec<String> = ctx.db.hosts().iter().map(|h| h.owner).collect();
    let owns_a_host = |identity: &str| owners.iter().any(|o| o == identity);
    let hostless: Vec<String> = ctx
        .db
        .user_profiles()
        .iter()
        .filter(|p| !owns_a_host(&p.identity))
        .map(|p| p.identity)
        .collect();
    for identity in hostless {
        ctx.db.user_profiles().identity().delete(identity);
    }
    let marks: Vec<String> = ctx
        .db
        .unseen_tasks()
        .iter()
        .filter(|u| !owns_a_host(&u.subscriber))
        .map(|u| u.id)
        .collect();
    for id in marks {
        ctx.db.unseen_tasks().id().delete(id);
    }
}

/// The host named by the most tasks; on a tie one with an owner, then the
/// lowest id.
fn kept_host(ctx: &ReducerContext) -> Option<Host> {
    let mut tasks_on: HashMap<String, usize> = HashMap::new();
    for task in ctx.db.tasks().iter() {
        *tasks_on.entry(task.host).or_default() += 1;
    }
    ctx.db
        .hosts()
        .iter()
        .map(|h| (tasks_on.get(&h.id).copied().unwrap_or(0), h))
        .min_by(|(a_tasks, a), (b_tasks, b)| {
            b_tasks
                .cmp(a_tasks)
                .then(a.owner.is_empty().cmp(&b.owner.is_empty()))
                .then(a.id.cmp(&b.id))
        })
        .map(|(_, h)| h)
}

fn scope_exists(ctx: &ReducerContext, claim: &PollOwner) -> bool {
    match claim.scope.as_str() {
        POLL_SCOPE_TASK => ctx.task(claim.scope_id).is_some(),
        POLL_SCOPE_EPIC => ctx.epic(claim.scope_id).is_some(),
        _ => false,
    }
}

/// Every host a row this rule keeps names (`is_named` in the spec).
fn named_hosts(ctx: &ReducerContext) -> HashSet<String> {
    let db = &ctx.db;
    db.tasks()
        .iter()
        .map(|r| r.host)
        .chain(db.agents().iter().map(|r| r.host))
        .chain(db.repo_paths().iter().map(|r| r.host))
        .chain(db.settings().iter().map(|r| r.host))
        .chain(db.poll_owners().iter().map(|r| r.host))
        .chain(db.dispatch_requests().iter().map(|r| r.host))
        .chain(db.session_requests().iter().map(|r| r.host))
        .chain(db.feed_requests().iter().map(|r| r.host))
        .chain(db.host_orchestrations().iter().map(|r| r.host))
        .chain(db.orchestrators().iter().map(|r| r.host))
        .chain(db.orchestrator_log().iter().map(|r| r.host))
        .chain(db.board_orchestrators().iter().map(|r| r.host))
        .chain(db.board_log().iter().map(|r| r.host))
        .chain(db.epic_notes().iter().map(|r| r.host))
        .chain(db.waiting_items().iter().map(|r| r.host))
        .collect()
}
