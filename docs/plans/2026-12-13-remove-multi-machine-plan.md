# Remove multi-machine and multi-user modelling: the plan

Task: akosua (#99998), epic 69750. Date: 2026-12-13. Research only; nothing here
changes behaviour.

The operator decided on 2026-12-13 that dispatch assumes one database, one user and
one machine. This plan lists what models more than one machine or user, says
for each piece whether it goes or stays as a harmless constant, and orders the
build tasks so the board works after each one. The tables and views come from
nisha's (#99980) audit, `docs/plans/2026-12-13-per-machine-audit.md`.

Precedent: `docs/plans/2026-11-23-remove-workspaces.md` (cda08f15) removed the
multi-person access model. It kept Host, Host.owner, the host-scoped write
checks (store-split D11) and the follows, under R3: "one person may still use
several machines against one store". This plan removes what R3 kept.

## The live store, checked 2026-12-13

The live store stamps rules version 95. This worktree's module is at 96, the
board orchestrator tables. Read-only `spacetime sql` on `127.0.0.1:3000`:

| What | Found |
|---|---|
| hosts | 2: `1962acc0…` "ragge" (owner `c2003cb4…`), `e0adaa21…` "ragge-lenovo" (owner `c200a634…`, a second identity) |
| user_profiles | 3 identities: `c2003cb4…` (the board's), `c200a634…` (the lenovo host's), `c200364d…` (unknown) |
| tasks.host | 760 this host, 414 `""`, none on lenovo |
| agents.host, waiting_items, orchestrator_log, orchestrators, host_orchestrations, dispatch_requests, settings | this host only (or `""`) |
| epic_notes | 108 this host, **42 lenovo: all exact copies** written by `SwitchesMoveToTheirMachines` |
| poll_owners | 10; **one held by lenovo, for epic 12318, which no longer exists** |
| repo_paths | 38 this host, 37 `""`; no path twice |
| unseen_tasks | **24, all for the two other identities** (the fan-out writes one per profile) |
| tasks.created_by, epics.created_by, dispatch_requests.requested_by | all `c2003cb4…` |
| subscriptions (follows) | none |

So: a second machine once connected, and left copies, one dead claim and a
second identity. Nothing on it holds work. Once that is cleaned up, every
host and person column holds one value or `""`.

## Decisions (questions for the operator)

The operator answered on 2026-12-13: every recommendation below is taken
(Q1 machines and users, Q2 (b), Q3 yes, Q4 remove, Q5 remove). The visible
changes listed after them still wait for the operator's yes.

Q1. **"One user" is in scope.** The acting-for checks (D11) compare a host's
    owner with the caller, which is a person rule. Per-caller views, follows,
    the feed-setter rule and the subscriber keys are the rest. Recommend:
    remove them in this epic, as the task says.

Q2. **What a kept host column holds.** SpacetimeDB cannot drop a column, so
    every `host` column stays.
    - (a) Keep stamping this install's `host.json` id. The host arguments
      stay on about twenty reducers that write a host column.
    - (b) **Recommended.** Drop every host argument. New rows write `""`, old
      rows keep the id, and nothing compares the column. `host.json` keeps
      only the user identity and its credential. Settings are found by key
      (step 9), so a new `host.json` loses nothing. Today a new data
      directory mints a new host and orphans every setting.

Q3. **Clean up the second machine's leftovers once (step 2).** Delete the
    lenovo host row, its 42 copied notes and the dead claim on epic 12318.
    Delete the profiles of the two other identities and their 24 unseen
    marks. Recommend yes. Nothing that holds work is lost.

Q4. **Feed and PR poll claims.** `poll_owners` decides which machine polls a
    feed epic or a hostless PR. Recommend removing the claims: the one board
    polls everything. Keeping them would only guard against two boards on one
    store, which startup already prevents (`startup.allium`: an existing
    board is restarted).

Q5. **Follows (`Subscription`).** With one person every epic is their own,
    so a follow changes nothing. Recommend removing the follow toggle and
    the `covered_*` views.

Changes the operator will see (they need a yes, per their rule):

- Startup no longer asks "Name for this machine" (step 10).
- The feed take-over prompt ("owned by host X — take over?") goes (step 4).
- The "another machine holds this task's worktree" refusal and its key
  context go (step 4). It cannot happen today.
- The follow toggle goes, if Q5 is yes (step 11).
- Host labels leave MCP text ("orchestrator X on <host>", "this machine's
  slots").
- With step 2 done first, no hidden row appears when the filters go.

## What stays, and what "harmless constant" means

A column is a harmless constant when it is written but never compared.
Every kept column below gets a doc line saying so, as `tables.rs` does for
the workspace columns.

| Kept | Why |
|---|---|
| Every `host` column (tasks, agents, repo_paths, settings, poll_owners, the three request tables, host_orchestrations, orchestrators, orchestrator_log, epic_notes, waiting_items, board_orchestrators, board_log) | Automigration cannot drop a column. Old rows keep the id, new rows write `""` (Q2 b) |
| `hosts` table | Public and not empty. Step 2 leaves one row; step 10 stops writing it |
| `epic_orchestrations` (pre-O20) | Dead, holds rows; a table can be dropped only when empty |
| `board_orchestrators.host` `#[unique]` | With every new row writing `""`, the unique index enforces "exactly one board orchestrator" for free. Leave it. Nobody has tested removing a unique index in place |
| `created_by`, `owner`, `requested_by`, `author`, `actor`, `archived_by`, `marked_by`, `recorded_by`, `feed_command_set_by` | History stamps; they hold the one identity. `Task.owner` still places a task on the user board |
| `subscriptions`, `unseen_tasks`, `bookmarks` keys (`"<subscriber>/<id>"`) | The primary key embeds the identity; it is the one identity now |
| `settings.id` (`"{host}/{key}"`) | The primary key; old ids keep the prefix. Lookups go by `key` (step 9) |
| `caller_identity`, `UserProfile`, `display-name_set`, `StoreOwner`, `require_restore_authority`, the client identity settle, `host.json` credential | A connection still has an identity; restore authority guards the CLI, whose identity differs from the board's |
| The request-row seams (dispatch, session, feed, close) | Not multi-machine: the module drives host work through them. Only their host column, claim check and routing go |
| `spacetime-seed.allium: ImportOldStore`, snapshot host tables | Old dumps must still restore |

## Inventory and decision

R = remove. C = keep as a harmless constant. S = the step that does it.

### Store module (`spacetime/module/src/`), mirrored in `src/sync/memory_caller/`

| Item | What it models | Decision | S |
|---|---|---|---|
| `dispatch_request.rs::require_acting_for`, `::validate_host_acting_for`; about 60 call sites in every reducer that takes a host | D11: only a host's owner acts for it | R | 3 |
| `agent_state.rs::require_acting_for_task_host`, `::validate_task_host_acting_for`, `::hook_task`; `agent.rs::check_window_release` | Only the task host's owner writes hooks, detaches or releases a window | R | 3 |
| `orchestrator_memory.rs::require_acting_for_orchestrator` | Same, via the orchestrator's host | R | 3 |
| `rules.rs::check_task_aim`, `::check_new_task_aim` | No task aimed at another person's host | R | 3 |
| `agent_state.rs::check_feed_claim_by`, `::feed_setter`; `config.rs::release_poll_claims`, `::release_claims_of_non_setter_hosts` | A feed runs only on its setter's host | R | 3 |
| `feed_request.rs::decide_feed_refresh` (owner arm), `::write_teardown_request_if_owed` (owner lookup) | Refresh or teardown on another person's host | R | 3 |
| `identity.rs::require_own_identity`; bookmark owner check (`bookmark.rs`) | A subscriber must be the caller | R | 3 |
| `dispatch_request.rs::register_host` owner rules (`validate_host_registration`) | Machine registered to a person | R with the registry | 10 |
| `tasks_epics.rs::claimable_by`, `::validate_claim_acceptance` | Task claimable only by its host | R | 4 |
| `session_request.rs::validate_wrap_up_request` (`task.host != host`) | Wrap-up only from the task's machine | R | 4 |
| Claim and report checks: `validate_dispatch_request_claim`, `validate_dispatch_report`, `validate_session_request_claim`, `validate_session_report`, `validate_feed_request_claim`, `validate_feed_request_report` (`row.host == caller`) | Only the row's machine serves it | R | 4 |
| `orchestrator_memory.rs::check_live_agent`, `::answer_needs_host_check` | "item of another machine" | R | 4 |
| `feed_request.rs::teardown_request_owed`, `::new_teardown_request`; `feed.rs` `ingest_host` argument | Teardown asked of the holding machine | R: tear down here | 4 |
| `views.rs::rows_on_owned_hosts`, `::hosted_tasks_of`, `::agents_of_held`, `::*_requests_of_held`, `::feed_requests_of_owner`, `::settings_visible_to`, `::hosts_owned_by` | Rows of the hosts the caller owns | R: all rows | 5 |
| `orchestration.rs`: `HostOrchestration` keyed by (epic, host), `::covering_by_host`, `::running_here_count`, `::check_host`, `::require_switch_host`, `SwitchChange.host`, `::switches_off_on_reparent` per host | O20: the switch is per machine | R: one switch per epic; column C | 6 |
| `orchestrator.rs`: one `Orchestrator` per (epic, host), `::own_orchestrator` | One orchestrator per epic per machine | R: one per epic; column C | 6 |
| `orchestrator_memory.rs`: log, notes, items per host, `::open_items_of_epic_on`, `::resolve_items_of_epic_on`, `::review_entries` fan-out | Memory per machine | R; columns C | 6 |
| `orchestration.rs::move_switches_to_machines`, `PER_MACHINE_SWITCH_RULES_VERSION` | The O20 one-time migration | R (the live store is past 94) | 6 |
| `board_orchestrator.rs`: one per host, `::board_of`, `::board_orchestrators_of_owned`, `::board_log_of_owned`, items with epic 0 filtered by host | B1: one per machine | R: exactly one; columns C | 7 |
| Host arguments on every reducer (`update_task`, `request_dispatch`, `request_wrap_up`, `close_task`, `ingest_feed`, `save_setting`, the orchestrator and board-orchestrator reducers, `report_pr_*`, `fail_interrupted_*`, …) | The caller's machine | R (Q2 b) | 8 |
| `agent.rs::Agent.host`, `::backfill_agents_into` | The machine a session runs on | C | 8 |
| `config.rs::host_scoped_id`, `::save_setting` / `::clear_setting` by host | Settings per machine | R: by key; column and id C | 9 |
| `config.rs::save_repo_path` / `::adopt_repo_path` / `::delete_repo_path` ("owned by host X"), `::set_verify_command`, `::set_default_wrap_up_mode` per host | A path belongs to one machine's disk | R: one row per path; column C | 9 |
| `agent_state.rs::claim_poll_owner`, `::override_poll_owner`; `PollOwner` | One machine polls a scope | R if Q4 yes; table C | 9 |
| Per-caller views: `own_*`, `covered_*`, `held_*`, `sender(ctx)` narrowing | Rows per person | R: all rows | 11 |
| `config.rs::subscribe_to_epic` / `::unsubscribe_from_epic` | Follows | R if Q5 yes; table C | 11 |
| `unseen.rs::mark_task_unseen_for_everyone` | One mark per profile | C: one profile after step 2 | 2 |
| `identity.rs::caller_stamp`, `StoreOwner`, restore authority | Stamps and the CLI restore | C | — |

The module tests (`spacetime/module/src/tests/`), the reducer tests
(`spacetime/module-tests/`), `tests/memory_caller_conformance/` and
`tests/spacetime_module/` lose their second-host and second-person cases in
the step that removes the rule they cover.

### Board and MCP (`src/`)

| Item | What it models | Decision | S |
|---|---|---|---|
| `runtime/dispatch_host.rs`, `runtime/session_host.rs`, `feed/requests.rs`: `requested_by == own identity` | Serve only this person's requests | R | 3 |
| `models/tasks.rs::Task::is_locally_owned`, `::detachable_here`; `tui/mod.rs::foreign_worktree_refusal`; `keybindings.rs::KeyContext::TaskOnOtherMachine` | The worktree is on another machine | R | 4 |
| MCP "another machine" branches: `mcp/handlers/tasks/resume.rs`, `mcp/handlers/hooks.rs`, `mcp/handlers/dispatch.rs`, `mcp/handlers/tasks/dispatch.rs`; `dispatch/orchestrator.rs` close-refusal text; `runtime/pr.rs` "does not own the task's host" | Same | R | 4 |
| Feed take-over: `runtime/editor.rs`, `tui/update/epic_input.rs::feed_owner_takeover_offered`, `tui/input/confirm.rs::handle_key_confirm_override_feed_owner`, `tui/update/feeds.rs` host messages | A feed owned by another machine | R | 4 |
| `feed/mod.rs::split_removed_by_host`, `feed/cycle.rs::foreign_teardown` | Teardown on another machine | R | 4 |
| `sync/sdk_connector/queries.rs::subscription_queries` (`WHERE host = …`) | Subscribe to this machine's rows | R | 5 |
| `dispatch/request_host.rs` observers (`r.host == self.host`) | Serve this machine's rows | R | 5 |
| `store/queries/orchestrators.rs`, `store/queries/board.rs::orchestration_board`, `store/queries/epics.rs`, `store/mod.rs::covering_orchestrator_on`, `sync/rows.rs` per-host slices | Read this machine's switches, log, notes, items | R | 5–6 |
| `runtime/orchestrator_host.rs::plan_orchestrators` (`mine`, `here`), `runtime/orchestrator_wake.rs::is_mine`, `models/orchestration.rs`, `models/epic_pane.rs`, `tui/update/orchestrators.rs`, `tui/update/board_filter.rs`, `tui/update/agent.rs` host skips | Run and show this machine's orchestrators and tasks | R | 5–6 |
| `runtime/orchestrator_host/board.rs`, `board/wake.rs`, `models/board_orchestrator.rs`, `mcp/handlers/board_orchestrator.rs`, `tui/inbox.rs`, status bar segment | The board orchestrator's machine | R filters; fields C | 7 |
| `sync/writes.rs::ReducerCaller` host arguments, `store/queries/*.rs` `self.host.clone()`, `store/mod.rs::Store.host` | Pass the machine to every reducer | R | 8 |
| `store/queries/settings.rs` (per-host settings), `sync/rows.rs::repo_paths_saved_by*`, `cli/commands.rs::prune_repo_paths` (`saved_elsewhere`), `verify_command(path, host)` | Settings and repo paths per machine | R | 9 |
| `models/poll_action.rs`, `models/poll_owner.rs`, `feed/mod.rs::claim_epic_poll` / `::host_may_run_feed`, `runtime/pr.rs::exec_check_status_if_owned`, `runtime/epics.rs::exec_override_feed_owner` | Poll claims | R if Q4 yes | 9 |
| `startup/host.rs::resolve_host_label*`, `runtime/mod.rs::name_the_host`, `StartupAbort::HostUnnamed` | Ask for a machine name | R | 10 |
| `sync/writes.rs::push_host_registration`, `register_host`, `sync/rows.rs::HostRow` / `::host_owner` | Push this machine into the registry | R | 10 |
| `host_file/mod.rs` `host_id`, `label`, `rename_host` | The machine's identity | R; keep `user_identity` and `credential` | 10 |
| `sync/sdk_connector/queries.rs` per-caller views, follow toggle (`EpicSubscriptionToggle`) | Per-person delivery | R | 11 |
| `mcp/middleware.rs` `Host` header, `tmux::WindowOwner`, `managed_store::claim_store_owner` | Not multi-machine (HTTP header, pane tags, database owner) | Keep | — |

### Specs, ADRs and docs

| File | Items | S |
|---|---|---|
| `docs/adr/0005-orchestration-is-per-machine.md` | Superseded by the new ADR | 1 |
| `docs/adr/0006-board-orchestrator-is-its-own-kind-of-agent.md` | "one per machine" and the O20 consequence: amend to "exactly one" | 1, 7 |
| `people.allium` P1 "one person, several machines"; `host.allium` header | Restate as one machine | 1, 10 |
| `store-split.allium` D11 / W11, `LocalHostOwnerIsWrittenOnce`, `SaveSettingForHost` family | R | 3, 9 |
| `tasks.allium` `PatchTaskNeverAimsAnotherHostsTeardown`, `CreateTaskNeverAimsAnotherHostsTeardown` | R | 3 |
| `feeds.allium` `FeedCommandAuthority`, `FeedCommandRunsOnSettersHost` | R | 3 |
| `agent-health.allium` hook guards (`task.host.owner = caller()`); `split-pane.allium` `DetachTmux` / `BatchDetachTmux` guards | R | 3 |
| `store-split.allium` `RequestDispatch` (worktree on another machine), `HostClaims*`, `HostReports*`, `RequestWrapUp`, `RequestCloseTask`, `StaleDeleteRequestsTeardownOnTheHoldingHost`, `OneRequestedRefreshRequestPerEpic` host term | Rows stay, host checks and routing go | 4, 8 |
| `dispatch.allium` `ResumeTask` / `RetryResume` / `RetryFresh` host gate; `mcp-task-tools.allium` another-machine branches; `split-pane.allium` `ActivateTask` priority 0; `keybindings.allium` `task_on_other_machine`; `feeds.allium` take-over surfaces and "Scope across hosts"; `pr-workflow.allium` "Host scoping" | R | 4 |
| `sync.allium` `SubscribeToThisHosts*`; `board-layout.allium`, `epic-pane.allium` `ItemsAreThisMachinesUnresolvedItems`, `agent-tree.allium` `OrchestratorsAreThisMachinesLiveOnes`; `agent-health.allium` wake filters | R filters | 5 |
| `orchestrators.allium` O20, O11, O4's per-machine clause, `SwitchesMoveToTheirMachines`, the host parameter of every black box, `EachOnItsOwnMachine`; `core.allium` `OneOrchestrationPerEpicAndHost`, `OneOrchestratorPerEpicAndHost`, `RunsItsOwnMachinesSwitch`, `OneOrchestratorOnAPath` host term; `epics.allium` per-machine switch wording | R / restate per epic | 6 |
| `board-orchestrator.allium` B1, B2, B8, B18, `board.host = local_host()` guards, `context host`; `core.allium` `OneBoardOrchestratorPerHost` | Restate as exactly one | 7 |
| `core.allium` `Host`, `ExactlyOneLocalHost`, `Task.host` + `HostTracksWorktree`, `Task.is_locally_owned`, `Agent.host`, `*.host` fields, actor `identified_by` | Columns C; invariants R | 4, 8, 10 |
| `settings.allium` `SettingsAreStoredPerHost`; `core.allium` `SavedRepoPath`, `SettingIsUniquePerHostAndKey`; `dispatch.allium` `RecordRepoPath`, `RepoPathPicker`; `cli.allium` "this host saved" rules; `feeds.allium` poll claims; `pr-workflow.allium` `PollPrStatus` owner | By key / by path; claims R | 9 |
| `startup.allium` host-label gate rules and `HostLabelPrompt`; `host.allium` `RenameHost`, `MintHostIdentity`; `sync.allium` `RegisterHostOnConnect` / `RegisterHostOnRename` | R; keep the identity rules | 10 |
| `sync.allium` `SubscribeToEpic`, `covered_*`; `core.allium` `Subscription`; `docs/architecture.md` view notes | R if Q5 yes | 11 |
| `docs/conventions.md` "a reducer that takes a host checks that the caller acts for it"; `docs/reference.md` feed host text, CLI notes; `docs/module-map.md` per-host tables | Reword in the step that removes the rule | 3–10 |
| `docs/plans/2026-12-13-per-machine-audit.md` and this plan | Delete when done | 11 |

## Build order

Each step is one vertical slice: spec, then tests, then module, mirror,
conformance test, `module.wasm`, bindings, and both rules-version constants
(`RULES_VERSION` and `BOARD_RULES_VERSION`). The board works after each one.
Each touches `rules.rs` and `src/sync/memory_caller/`, so they run one at a
time, not in parallel.

1. **ADR 0007 and the decision record.** Docs only. Land the ADR below, mark
   0005 superseded and amend 0006. Add a pointer from `people.allium` P1 and
   the `host.allium` header. No rule changes yet.
2. **Clean up the second machine's leftovers.** A one-time migration on the
   first connection after the upgrade (the `stamp_rules_version_on_connect`
   pattern). It keeps the host that owns the most tasks. It deletes every
   other host's rows in `hosts`, `epic_notes`, `host_orchestrations`,
   `orchestrators`, `waiting_items` and `board_orchestrators`, after
   checking that each is a copy or holds no open work. It deletes poll claims
   that name another host or a missing scope, and the profiles and unseen
   marks of identities that own no host. The 42 notes, the dead claim on
   12318 and the 24 marks go. It must run before any filter goes (steps 5,
   7, 11).
3. **Drop the ownership refusals (one user).** D11 acting-for at every call
   site, task aim, window-release owner, feed-setter authority and its claim
   release, refresh and teardown owner arms, `require_own_identity`, the
   bookmark owner check, and the board's `requested_by` filters. No reducer
   signature changes. Nothing visible: the one user was always allowed.
4. **Drop the "another machine" refusals.** The module's host claim and
   report checks, `claimable_by`, the wrap-up host check, cross-host
   teardown. On the board: `is_locally_owned`, `foreign_worktree_refusal`,
   `TaskOnOtherMachine`, the MCP branches and the feed take-over prompt.
   Where a comparison stays for now, `""` and this host count the same.
   Visible: the take-over prompt and the refusal go.
5. **Drop the read filters.** Subscriptions without `WHERE host`, the
   request observers, the orchestrator queries, the planner, the wake and
   the views' `rows_on_owned_hosts`. It leaves the board orchestrator's own
   code to step 7. It needs step 2.
6. **One orchestrator switch per epic (reverses O20).** One switch and one
   orchestrator per epic. O4 loses its per-machine clause, and the host
   parameter leaves every switch fact. The O20 migration code goes. Columns
   stay.
7. **Exactly one board orchestrator.** Only after epic 69751 lands (rikard
   #99986, olu #99987, anjali #99988). They keep their host fields; this
   step makes them constants and drops the `b.host` filters.
8. **Drop the host arguments (Q2 b).** `ReducerCaller`, the SDK callers, the
   memory mirror and every reducer. New rows write `""` and
   `HostTracksWorktree` goes. The bindings change, so regenerate them.
   This is the largest step, but it is mechanical once steps 3–7 have
   removed every reader.
9. **Settings, repo paths and poll claims by key.** Settings are found by
   `key`, and a write updates the row with that key whatever its id. One
   repo-path row per path, and no "this host saved" CLI rules. Poll claims
   go (Q4).
10. **No machine identity.** Drop the startup label gate, `RenameHost`, host
    registration and the host id in `host.json`. Keep the user identity
    and credential. Visible: no machine-name prompt.
11. **One user's views, and the sweep.** Views serve all rows, follows go
    (Q5), and the leftover docs are reworded. Run `allium weed`, then delete
    the audit doc and this plan.

Dependencies: 2 before 5, 7 and 11. 3 and 4 can follow 1 directly. 6 after
5. 7 after 6 and after epic 69751. 8 after 3–7. 9 and 10 after 8.

Merge conflicts: rikard (#99986) is working in
`src/runtime/orchestrator_host/board.rs`, `board_orchestrator.rs` and
`orchestrator_memory.rs`. Steps 3–6 touch `orchestrator_memory.rs`, so
they merge `main` before they start and stay out of the board
orchestrator's files.

Open spike for step 2 or 6: removing an index or a view in place. This plan
removes no index, unique or table, so nothing depends on it. Removing a view
(step 11) needs a check with a local store first.

## Draft: ADR 0007

```markdown
# 0007. One database, one user, one machine

## Status

Accepted, 2026-12-13 (task 99998, akosua). Supersedes 0005. Amends 0006 and
the workspace removal's R3 (docs/plans/2026-11-23-remove-workspaces.md).

## Context

Dispatch models a store shared by several machines and, through Host.owner,
by several people. Every reducer that takes a host checks that the caller
owns it (store-split D11). Orchestration is per machine (O20, ADR 0005).
Settings and repo paths are kept per machine. The board filters out rows of
other machines, and startup asks for a machine name. The operator runs one
board on one machine. A second machine connected once, held no work, and
left 42 copied notes, a dead feed claim and unseen marks for two identities
nobody uses.

## Decision

Dispatch assumes one database, one user and one machine. Nothing in the
store or on the board compares machines or people. The request rows stay:
they are how the store drives the board's host work, not a machine model.
Columns that SpacetimeDB cannot drop stay as constants that are written and
never compared. New rows write "" in a host column. The board orchestrator
is exactly one, and every epic has at most one switch and one orchestrator.

## Rejected

- Keep the model and only hide other machines' rows. Every rule still carries
  a host argument and a check that never refuses, and each new feature must
  decide what is per machine (the per-machine follow-ups #99994–#99997 were
  closed for that reason).
- Keep stamping each install's host id. A new data directory would orphan
  every setting, and the argument stays on about twenty reducers for a
  column nobody reads.

## Consequences

- A one-time migration removes the second machine's leftovers.
- The host columns, the hosts and epic_orchestrations tables and the
  identity keys stay as dead or constant schema, like the workspace columns.
- Running dispatch from two machines against one store is unsupported. Two
  boards would serve the same request rows.
```
