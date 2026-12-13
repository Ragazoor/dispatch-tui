//! `orchestrators.allium: SecondMachinesLeftoversGo` (ADR 0007): the rows a
//! second machine left in the store go, once.

use super::*;

/// Run once by `stamp_rules_version_on_connect`
/// (`SECOND_MACHINE_CLEANUP_RULES_VERSION`). Deletes only copies and rows
/// that hold no work; every other row of another host stays, and so does
/// its host row.
pub fn remove_second_machines_leftovers(ctx: &ReducerContext) {
    let Some(kept) = kept_host(ctx) else {
        return;
    };
    let other = |host: &str| host != kept.id;

    let kept_notes: Vec<EpicNote> = ctx.db.epic_notes().iter().filter(|n| n.host == kept.id).collect();
    let copied_notes: Vec<i64> = ctx
        .db
        .epic_notes()
        .iter()
        .filter(|n| other(&n.host))
        .filter(|n| {
            kept_notes.iter().any(|k| {
                k.epic_id == n.epic_id && k.text == n.text && k.done == n.done && k.written_at == n.written_at
            })
        })
        .map(|n| n.id)
        .collect();
    for id in copied_notes {
        ctx.db.epic_notes().id().delete(id);
    }

    let kept_switches: Vec<HostOrchestration> =
        ctx.db.host_orchestrations().iter().filter(|s| s.host == kept.id).collect();
    let copied_switches: Vec<i64> = ctx
        .db
        .host_orchestrations()
        .iter()
        .filter(|s| other(&s.host))
        .filter(|s| {
            kept_switches.iter().any(|k| {
                k.epic_id == s.epic_id && k.start_rule == s.start_rule && k.max_parallel == s.max_parallel
            })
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
            !ctx.db
                .host_orchestrations()
                .epic_id()
                .filter(o.epic_id)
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

    let unnamed: Vec<String> = ctx
        .db
        .hosts()
        .iter()
        .filter(|h| other(&h.id) && !is_named(ctx, &h.id))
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
    let tasks_on = |h: &Host| ctx.db.tasks().iter().filter(|t| t.host == h.id).count();
    ctx.db
        .hosts()
        .iter()
        .map(|h| (tasks_on(&h), h))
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
        POLL_SCOPE_TASK => ctx.db.tasks().id().find(claim.scope_id).is_some(),
        POLL_SCOPE_EPIC => ctx.db.epics().id().find(claim.scope_id).is_some(),
        _ => false,
    }
}

fn is_named(ctx: &ReducerContext, host: &str) -> bool {
    let db = &ctx.db;
    db.tasks().iter().any(|r| r.host == host)
        || db.agents().iter().any(|r| r.host == host)
        || db.repo_paths().iter().any(|r| r.host == host)
        || db.settings().iter().any(|r| r.host == host)
        || db.poll_owners().iter().any(|r| r.host == host)
        || db.dispatch_requests().iter().any(|r| r.host == host)
        || db.session_requests().iter().any(|r| r.host == host)
        || db.feed_requests().iter().any(|r| r.host == host)
        || db.host_orchestrations().iter().any(|r| r.host == host)
        || db.orchestrators().iter().any(|r| r.host == host)
        || db.orchestrator_log().iter().any(|r| r.host == host)
        || db.board_orchestrators().iter().any(|r| r.host == host)
        || db.board_log().iter().any(|r| r.host == host)
        || db.epic_notes().iter().any(|r| r.host == host)
        || db.waiting_items().iter().any(|r| r.host == host)
}
