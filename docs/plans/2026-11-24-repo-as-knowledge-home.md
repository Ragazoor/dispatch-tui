# The repo as the home of lasting agent knowledge

Task #99400, epic #69708. Research only: no code, spec or store entry was changed. Follows #99395 (docs/plans/2026-11-24-learning-system-review.md in that worktree). Store data read from 127.0.0.1:3000 on 2026-11-24.

## Answer in brief

- **Most sampled entries have a home in a repo.** Of 100 sampled entries, 62 belong in a repo doc, spec, skill or check. 11 of those are already in the dispatch repo, and 17 belong in a repo other than dispatch. Only 9 belong in the store, and 4 more are operator preferences with no repo home. (The samples are two top-50 lists, not a random sample.)
- **22 are true only for one project** (the Postgres migration, epic #313's experiments). They should end with their project.
- **Push still carried real value.** 401 of 585 helped verdicts since 2026-10-15 came from injection alone. The 11 entries the repo already holds got 93 helped verdicts, and at least 64 of those came after the repo text had landed. Agents had not found it in the repo. So the doc a finding moves to must be one the agent loads at the right moment.
- **Recommendation:** make the repo the home, and pick the home by how it reaches the agent. Move the Allium-writing rules (the top entries) into a path-scoped Claude Code rule for `docs/specs/`. Add a curator: the orchestrator at its epic's end, and a recurring gardener task for the rest. Then test injection off against on, by task, before removing it.

## 1. Where the sampled entries belong

Two samples of 50 approved entries (see the appendix for each entry and how it was sorted):

- **H**: the 50 with the most helped verdicts.
- **I**: the 50 most injected that are not in H.

Labels:

- **doc**: belongs in a doc, spec or skill. The home is named in the appendix.
- **already in repo**: the repo already says it, or a gate enforces it. Delete the entry.
- **check**: a test, lint or small code fix would make the entry needless.
- **one project**: true only for one epic or project.
- **store**: a fact about an outside system with no repo home.
- **operator**: an operator preference with no repo home.
- **stale**: describes something that is gone.

| Label | H | I | All | Helped verdicts (all) | dispatch | other repo | user scope | epic scope |
|---|---|---|---|---|---|---|---|---|
| doc, dispatch repo | 16 | 12 | 28 | 181 | 25 | 0 | 3 | 0 |
| doc, another repo | 7 | 10 | 17 | 38 | 0 | 15 | 0 | 2 |
| already in repo | 10 | 1 | 11 | 93 | 9 | 0 | 2 | 0 |
| check | 3 | 3 | 6 | 22 | 6 | 0 | 0 | 0 |
| one project | 8 | 14 | 22 | 44 | 0 | 7 | 4 | 11 |
| store | 4 | 5 | 9 | 25 | 4 | 0 | 5 | 0 |
| operator | 2 | 2 | 4 | 11 | 1 | 0 | 3 | 0 |
| stale | 0 | 3 | 3 | 0 | 2 | 0 | 1 | 0 |
| **Total** | 50 | 50 | 100 | 414 | 47 | 22 | 18 | 13 |

Five doc entries are also partly checkable (#90347, #90349, #90416, #493, #552). For example, "no task numbers in a spec" is a grep.

What the counts say:

- **The helped value sits in the repo-bound entries.** doc, already in repo and check together hold 334 of 414 helped verdicts. The store-only entries hold 25.
- **The top entries are Allium-writing rules**: #90347, #653, #90345, #90349, #90384 and #90416. Together they have 133 helped verdicts. The dispatch repo has no Allium-writing page at all: `docs/conventions.md` never mentions it, and the `allium:*` skills come from an outside plugin.
- **Set I is mostly noise.** Its 50 entries hold 26 helped verdicts against hundreds of injections. 14 are one-project entries, 9 of them from epic #313 (a predictive-coding experiment). They are injected into that epic's tasks 16 to 86 times each and almost never rated.
- **"The repo is the home" splits by repo.** 22 of the 100 belong to repos other than dispatch, or to a project in one. Under the write-scope rule, a dispatch agent cannot move them. It must file a task in that repo.
- **User scope is a mix.** Of its 18 entries: 5 are outside-system facts; 4 are one-project runbooks recorded too wide (#734, #12308); 3 are operator preferences; 3 belong in a dispatch doc or skill; 2 are already in dispatch's pull-request skill; 1 is stale.
- **How "already in repo" was checked.** Each was confirmed by reading the passage. Three first labelled so were moved to doc because the passage covers only part of the entry (#90181, #497, #726). The "after the repo text landed" count uses the first commit containing the passage (`git log -S`), so it is a lower bound.

## 2. Push against pull: how to measure it

Facts first:

- **There is no switch today.** The injection cap of 5 is fixed by design (`learnings.allium`, Ranking). Turning injection off for one repo needs a code task.
- **Where helped verdicts come from.** Since 2026-10-15, on approved entries: 401 from injection only, 104 from search only, 80 from both. Since 2026-10-15, about 1 entry in 3 that an agent is shown and rates helps (#99395). Of entries it searched for, 97 helped against 25 n/a.
- **Agents seldom search.** In November, 80 tasks searched, against 420 that got injections. Note that a `learning_search` with no query ranks on the task's title, so not every search row is an agent's own question. From May to August, tasks that searched nearly equal tasks injected, which suggests older rows of this kind. The test should count only searches with a query (the trajectories have the arguments).
- **What cost data exists.** The Claude Code session files under `~/.claude/projects/<worktree>/*.jsonl` carry the token counts per message. The MCP trajectories (`~/.local/share/dispatch/trajectories/<task>.jsonl`, 1,342 files) record every `learning_search` and `learning_rate` call. `usage_events` holds board telemetry, not agent cost.

Proposal (do not start without the operator's yes):

1. **Move the dispatch entries into the repo first** (tasks K1 and K2 below). Otherwise the test measures "losing #90347", not "push against a repo home".
2. **Add a per-repo switch** for the prompt's knowledge block (task K6).
3. **Split by task, not by week.** For two weeks in the dispatch repo, tasks with an even id get no block and odd ids keep it. One repo for one week has no control: the task mix changes from week to week. Also compare against the four weeks before as a baseline. At an estimated 45 dispatch tasks a week (from #99395: 467 injected tasks in about six weeks, 58% of pairs in dispatch), each arm gets about 45 tasks. That is enough to see a large effect only.
4. **Compare per task:**
   - `learning_search` calls, from the trajectories;
   - helped verdicts, by path;
   - tokens (input, cache write, output) and turns, from the session files;
   - two error rates the top entries guard against: new task numbers or history tense in `docs/specs/` diffs, and verify or gate failures on the first push;
   - operator corrections, in a sample of retro reports.
5. **Attribution.** A helped verdict on an entry that was both injected and searched counts as push, since the injection may have prompted the search.

## 3. The approach: from inbox to repo

### What other agent systems do

| System | Agent writes to | Review | Stale handling | Reaches later sessions |
|---|---|---|---|---|
| Cursor | Memories (product store), **removed in 2.1** (Nov 2025, per a forum reply whose author is not marked as staff; the changelog is silent); users told to export them to project rules | rules: git review | none | rules by type: always, by description, by file glob, manual |
| Devin | Knowledge (product store), **deprecated**; being migrated to Skills, which stay in Devin-managed plugins, not the repo | user accepts each suggestion | none | retrieved by trigger; pinned always |
| GitHub Copilot Memory | product store, with citations to code | none for the cloud agent | checks citations against the branch before use; expires 90 days after creation or last upvote | some memories in the prompt; the rest retrieved |
| Claude Code | `CLAUDE.md` and `.claude/rules/` (repo); auto memory (machine-local) | git for the repo files; none for memory | a reminder to merge or drop near the size limit | `CLAUDE.md` always; path-scoped rules when a matching file is touched |
| Anthropic Managed Agents | memory store | a human uses or discards the output of a "dream" | a dream consolidates the store and transcripts into a new store | read on demand |
| OpenHands, Cline, AGENTS.md | repo files | git | none | always loaded, or skills on trigger |

Sources (fetched 2026-11-24; claims not on a page are left out): cursor.com/changelog/1-0, /1-2, forum.cursor.com/t/are-my-memories-gone/144057; docs.devin.ai/product-guides/knowledge; docs.github.com/en/copilot/concepts/agents/copilot-memory and the GitHub blog post "Building an agentic memory system for GitHub Copilot"; code.claude.com/docs/en/memory; platform.claude.com/docs/en/managed-agents/dreams; docs.openhands.dev/overview/skills; docs.cline.bot/prompting/cline-memory-bank; agents.md.

What this shows:

- Two products that had agent-written stores (Cursor, Devin) have moved that knowledge into rules or skills. Only Cursor's rules live in the repo.
- The one store that stays (Copilot) survives by validating against the code and expiring entries. Dispatch has neither.
- Repo files have the reverse problem: nothing expires them. Git review and the doc gates are their only guard.

### The pieces

**Pick the home by how it reaches the agent.**

| Home | Reaches the agent | Fits |
|---|---|---|
| a check, test or lint | always, when broken | anything a machine can check (the learnings skill already says so) |
| root `CLAUDE.md` | every session | a few one-line rules only; it is meant to stay slim |
| path-scoped rule (`.claude/rules/*.md` with `paths:`) or a subdirectory `CLAUDE.md` | when the agent touches matching files | area rules, such as Allium writing for `docs/specs/**` |
| skill | when the skill runs | workflow rules (wrap-up, pull-request, decompose-review) |
| spec | when the agent reads that spec | what the system does |
| `docs/*.md` | only if the agent opens it | reference |
| the store | search; perhaps a small push | outside-system facts with no repo |

The path-scoped rule is the key piece. It keeps the push that made #90347 useful (60 helped from injection), but only for agents that touch specs.

**The store becomes an inbox.** `learning_record` stays the agent's way to drop a finding. The learnings skill gains one question before recording: "Is there a repo home, and is it small enough to edit now?" If yes, the agent edits that home in its own change, as the retro skill already allows for prose. Otherwise it records a candidate.

**Who moves a finding, and how it reaches main:**

- **The curator sorts each entry:** move to a home in its repo, keep in the store, or delete.
- **A move is a normal change.** It is made in a task worktree, gated (`check-doc-paths`, `check-doc-symbols`, `check-allium`), and reaches main by the operator's chosen wrap-up path. The entry is deleted after the change lands, not before.
- **A home in another repo means a task in that repo.** The curator files the task and lists the entry ids. That task's agent deletes the entries at wrap-up. This needs no new schema.
- **An operator preference with no repo home** goes to the operator as a proposed rule. The curator may not edit `~/.claude/`.

**The curator at epic end** (answers the open question in `orchestrators.allium`):

- Yes, the orchestrator curates, once, when it writes the closing summary of a done epic. It sorts three inputs:
  - the notes the summary names as worth keeping;
  - the epic's epic-scoped entries;
  - the entries recorded by the epic's tasks (`source_task_id` in the subtree).
- For each repo that has moves, it files one "fold learnings into the repo" task, not marked ready.
- It records only outside-system facts in the store, at repo or user scope, never epic scope.
- It deletes what was true only for the epic.
- A note becomes lasting knowledge in one of two ways: a repo change, or a store entry when it fits nowhere else. This keeps O17's line between a note and a learning.
- It needs the orchestrator caller for the learning tools (#99395, F and G).
- **Fit with the orchestrators spec.** The orchestrator can already create tasks (`CreateTaskViaMcp`'s caller identity). It must do the curating before it records the summary, so the summary can name what it moved, filed and deleted. The fold-in task must not go in the done epic: a new undone child reopens it. File it in the parent epic, or with no epic at the root. Deleting entries is new for the orchestrator: O2 says it never deletes, though O2 is about tasks. The spec should say so in a new decision.
- **This replaces #99395's step 2** (record the notes at repo or user scope). A note goes to the store only when it has no repo home.
- **Worked example:** the four lasting facts in the hand orchestrator's log (task #99396). All four have a repo home and none belongs in the store:
  - store rotation does not block, and a non-module branch can do it → `docs/testing.md` (startup smoke tests);
  - a gate the user names in a task text is not covered by a general delegation → the orchestrator prompt (`dispatch-prompt.allium`, OrchestratorSessionPrompt);
  - an agent that says "done" while still editing is normal → the orchestrator prompt, or `agent-health.allium`;
  - plans guess wrong about which steps touch the module → `docs/conventions.md`, for plan writers.

**The gardener, for everything else.**

- A recurring task in the dispatch repo, weekly, run by a plugin skill that the orchestrator also uses (one sorting rule, two callers).
- Each run sorts up to about 20 entries, oldest first. Entries with no epic come first, then entries whose epic is done or gone (68 of them, per #99395).
- It edits the dispatch repo homes itself and files tasks for other repos.

**What stays in the store:**

- Outside-system facts (Renovate bot identity, dbmate, the CVE fixed-set rule).
- Kept honest by #99395's task D: expiry when an entry has not helped in 90 days, as Copilot does.
- Expected size: unknown. In the samples, 9 of 100 belong here.

**The tools:**

- `learning_search`, `learning_record`, `learning_delete`: keep.
- `learning_rate`: keep, for searched entries. It matters less once nothing is pushed.

**The prompt block:**

- Keep it until the test in section 2 reports.
- If pull holds up, replace it with one line telling the agent to search when unsure.
- If push wins, keep a small block of store entries only (outside facts), with #99395's relative cut.
- Hold #99395's tasks A and B (injection tuning) until then, since the block may go away. Its task C (mute across repos, ratio rule) looks done: `learnings.allium` already describes it.

## 4. Recommendation and proposed tasks

Recommendation: adopt the direction, in this order. First move the high-value dispatch entries into homes that push (K1 to K4). Then build the curator (K5). Then measure push against pull (K6) before changing the prompt block.

Proposed tasks, in a new sub-epic "Knowledge: the repo first" under #69708. None is created; the operator decides.

| # | Task | Repo | Depends on |
|---|---|---|---|
| K1 | First confirm that a dispatched session loads a path-scoped rule (not tested here). Then: Allium-writing rules as a path-scoped rule for `docs/specs/**` (#90347, #653, #90345, #90349, #90384, #90416), plus a check for task numbers and history tense in specs; delete the entries once merged | dispatch | — |
| K2 | Move the other dispatch doc entries (about 22: testing.md, reference.md, conventions.md, architecture.md, mcp-tool-design.md, the wrap-up and decompose-review skills) and delete them | dispatch | — |
| K3 | The six checkable entries as checks or code fixes (#90342 test env, #569 README names, #8196 CLI read, #90297 conformance cleanup, #531 home-dir lint, #90386 old step ids) | dispatch | — |
| K4 | One-off delete of the 11 entries already in the repo and the 3 stale ones (list in the appendix), with #99395's task I (workspaces) | store | operator's yes |
| K5 | Spec, then code: the curator. Answer the open question in `orchestrators.allium` as in section 3; learnings.allium describes the store as an inbox; the sorting skill; the weekly gardener; the learnings and retro skills ask "repo home first" | dispatch | #99395 F/G |
| K6 | A per-repo switch for the prompt's knowledge block, and a script that reports the section 2 measures | dispatch | — |
| K7 | Run the two-week test in the dispatch repo and report | dispatch | K1, K2, K6, operator's yes |
| K8 | Tasks in other repos for their 17 entries (gcp, kognic-cd, user-scala, scala-common, kognic-mcp, staff_engineer, oratorie, predictive-coding, terraform-bootstrap); each agent deletes its entries at wrap-up | each repo | — (or done by the first gardener run) |

Open for the operator:

1. Should the Allium rules go in `.claude/rules/` (path-scoped) or in a `docs/specs/CLAUDE.md`? Both load when the agent touches a spec. The rule file can also match `.allium` files outside `docs/specs/`.
2. Does the gardener edit the dispatch repo homes itself, or only file tasks? Editing is cheaper. Filing keeps each change small and reviewable.
3. Should operator preferences with no repo home stay in the store (user scope)? Or should the curator propose them as lines for your global rules?

## Decisions (operator, 2026-11-24)

- K4 done: the 14 entries (11 already in the repo, 3 stale) were deleted.
- No two-week test. Move over now: remove the prompt's knowledge block once the dispatch entries are in the repo. K6 and K7 above are replaced by that removal.
- The Allium specs should explain themselves. So the Allium-writing rules live in the specs (a short "how these specs are written" passage in core.allium) and in checks, not in a separate rules file. #90347 and #90416 are the operator's style decisions; #653, #90345, #90349 and #90384 are how-tos for allium-cli 3.6.1 and belong beside check-allium in docs/testing.md.
- The tasks go in a sub-epic of #69708 with its own orchestrator, all marked ready.

## Appendix: the 100 entries

Set H: the 50 approved entries with the most helped verdicts (ties at 3 broken by upvote_count; 17 entries have exactly 3, 13 of them made the cut). Set I: the 50 most injected approved entries that are not in set H (18 of the top 50 by injection were already in H). Verdicts are helped/not_applicable/wrong; "inj" counts prompt_injection retrieval rows. Both undercount: deleting a task deletes its rows.

| Set | Entry | Owner | Verdicts | inj | Label | Home or reason | Summary |
|---|---|---|---|---|---|---|---|
| H | #90347 | dispatch | 60/1/0 | 65 | doc (dispatch) (+check) | new docs/conventions.md "Writing Allium specs" section (none exists today) | Allium specs here are written in the present tense: no migration logs, task numbers, "was X until #N" or remov… |
| H | #653 | dispatch | 49/16/0 | 80 | doc (dispatch) | same Allium-writing section; one line in CLAUDE.md "Working With the User" (push) | When rewriting an Allium guarantee, run allium weed on the changed area afterwards — compressing prose into an… |
| H | #61441 | user-scope | 26/7/0 | 25 | done | plugin/skills/pull-request/SKILL.md already says it (lines 29-41) | Shape each PR body to its change instead of filling a template: open with the situation and consequence in two… |
| H | #619 | dispatch | 16/0/0 | 22 | done | scripts/check-allium.sh runs the whole set and fails on error diagnostics | allium check reports real errors under "diagnostics", not "findings", and needs every spec passed in one invoc… |
| H | #311 | dispatch | 12/11/0 | 74 | store | Claude Code fork-agent behaviour (outside system); could also be a line in repo-health-review and wrap-up skills | When spawning fork subagents purely to report review findings (e.g. the simplify skill's 4-angle review), the … |
| H | #90346 | dispatch | 12/1/0 | 15 | done | scripts/check-allium.sh + docs/testing.md (whole-set check, baseline) | Run `allium check docs/specs/*.allium` over the whole set, never one spec file: a single-file check reports us… |
| H | #90511 | epic-scope | 11/0/0 | 13 | epic | epic #69708 only | In the epic orchestrators epic, while the operator is away, send design questions to the acting orchestrator a… |
| H | #90342 | dispatch | 10/0/0 | 9 | check | fix the setup::hooks tests to clear the env themselves; then delete | Run cargo test with DISPATCH_TASK_ID, DISPATCH_PORT and DISPATCH_BOARD_STORE unset: a dispatched agent session… |
| H | #90345 | dispatch | 10/26/0 | 38 | doc (dispatch) | Allium-writing section (allium-cli 3.6.1 quirk; the pin is in the repo) | To make a rule's trigger from another spec reachable, qualify it at the consumer (`use "./other.allium" as oth… |
| H | #90208 | other repo | 9/3/0 | 14 | epic | Postgres migration work (terraform-annotell-com) | In the annotell Terraform repo, the old annotell4 prod instance is only read through a data source, so pg-migr… |
| H | #90433 | dispatch | 9/18/0 | 31 | done | docs/reference.md "Agent-Facing Skill Copy" says it | A dispatch plugin skill gets its own Allium spec file (a surface whose guarantees the SKILL.md text holds, eac… |
| H | #671 | other repo | 7/0/0 | 3 | doc (other repo) | other repo: gcp CLAUDE.md, or the kognic-terraform skill | In a Kognic Terraform domain repo the agent's deliverable stops at fmt + validate and a draft PR — CI owns ter… |
| H | #90349 | dispatch | 7/18/0 | 28 | doc (dispatch) (+check) | core.allium header / Allium-writing section | In the Allium specs, timers come from core.allium's board clock surface and the board's start and exit from st… |
| H | #81922 | dispatch | 6/12/0 | 31 | doc (dispatch) | docs/reference.md learning store section (dispatch's own data) | Learning retrieval counts are not comparable over time: deleting a task deletes its retrieval rows. For trends… |
| H | #90253 | dispatch | 6/9/0 | 22 | done | .claude/skills/repo-health-review is that procedure | In dispatch's recurring codebase review, the generic whole-repo checklist (largest files, smells, top-3 change… |
| H | #90314 | dispatch | 6/2/0 | 15 | done | repo-health-review SKILL.md:139 and docs/testing.md:35 | In dispatch, a check script or guard test added to "graduate" a repeat review finding must be mutation-tested … |
| H | #599 | other repo | 5/0/0 | 3 | doc (other repo) | other repo: gcp CLAUDE.md / kognic-terraform skill | Keep Kognic Terraform domain config flat and literal — inline a value at its single use site rather than hoist… |
| H | #569 | dispatch | 5/17/0 | 41 | check | extend check-doc-symbols to README key names and MCP tool names | The README drifts silently: it describes keybindings, tag names and MCP tool names that no gate checks, so ren… |
| H | #510 | user-scope | 5/1/0 | 7 | operator | operator auto-memory already has it ("Lead with a recommendation") | When offering the user design options, lead with a recommendation and the reasoning for it — a bare menu of eq… |
| H | #69634 | other repo | 5/5/0 | 20 | epic | Postgres migration (terraform-annotell-com) | In terraform-annotell-com postgres-migration-prod/, old prod databases have no postgresql_addon; part 1 remove… |
| H | #90212 | user-scope | 5/7/0 | 24 | doc (dispatch) | plugin/skills/wrap-up/SKILL.md (research path) | For research or progress-check tasks, give the findings summary in chat before starting wrap-up. |
| H | #90233 | dispatch | 5/1/0 | 6 | doc (dispatch) | plugin/skills/decompose-review/SKILL.md | In decompose-review, give a long-open refactor carried across several reviews (e.g. the PaneId newtype) its ow… |
| H | #90234 | dispatch | 5/1/0 | 6 | store | anthropic-review-pr plugin tool set (outside system); also repo-health-review skill | The anthropic-review-pr:* reviewer agents have no Bash, so they cannot run `git show <sha>` on a commit range;… |
| H | #73735 | dispatch | 5/18/0 | 30 | done | board-layout.allium records what persists | Before telling the user a board view setting lasts only for the session, check what the board reads back at st… |
| H | #73736 | dispatch | 5/4/0 | 9 | doc (dispatch) | docs/testing.md keybinding gate paragraph | The keybinding gate test presses every key of every table row on a freshly set-up board and requires each pres… |
| H | #744 | other repo | 4/1/1 | 2 | doc (other repo) | other repo: kognic-cd chart docs / kognic-helm skill | A kognic-cd deployment cannot be scaled to zero replicas while its pod disruption budget is enabled — the char… |
| H | #4116 | other repo | 4/3/0 | 7 | doc (other repo) | other repo: kognic-cd (merge with #744, #90176) | Freezing a kognic-cd writer for a DB migration by editing values.yaml only works cleanly for a plain Deploymen… |
| H | #65539 | dispatch | 4/1/0 | 10 | doc (dispatch) | docs/reference.md (how to query the live store) | To analyse live learnings usage, dump the `learnings` and `learning_retrievals` tables with `spacetime sql --f… |
| H | #731 | user-scope | 4/3/0 | 3 | done | plugin/skills/pull-request/SKILL.md:33 says it | A PR body says what landed and why it is worth having — it is never a table of contents for the deliverable; i… |
| H | #90195 | user-scope | 4/0/0 | 0 | epic | Postgres migration | In a prod "remove old database (2/2)" task, ask the user to confirm the final backup exists, but do not write … |
| H | #90307 | epic-scope | 4/2/0 | 9 | doc (other repo) | other repo: kognic-mcp CLAUDE.md | Kognic MCP decisions that span every server behind the gateway (gateway choice, server layout, tool naming) be… |
| H | #90295 | other repo | 4/0/0 | 1 | doc (other repo) | other repo: user-scala CLAUDE.md | In user-scala, the auth-api tests run with `./gradlew :auth:auth-api:test` (the Gradle project :auth:auth-api … |
| H | #90176 | other repo | 4/0/0 | 0 | doc (other repo) | other repo: kognic-cd (duplicate of #4116) | In kognic-deployment 16.0.0 the Deployment template renders `replicas` only when neither `hpa` nor `keda` is e… |
| H | #90203 | dispatch | 4/0/0 | 5 | store | SpacetimeDB version fact; could be an ADR in docs/adr | SpacetimeDB 2.12's row-level security (client_visibility_filter) is behind the `unstable` feature and its own … |
| H | #90218 | dispatch | 4/1/0 | 6 | done | scripts/rotate-previous-store.sh rebuilds from scratch and says why | Every `spacetime publish` appends the whole module (~1.6 MB) to the store's commit log, so a committed store d… |
| H | #90490 | dispatch | 4/3/0 | 7 | doc (dispatch) | docs/testing.md (keybinding tests) | A remapped-keybinding test that only checks the recorded action id passes even when a handler still reads the … |
| H | #90416 | dispatch | 4/0/0 | 4 | doc (dispatch) (+check) | Allium-writing section (with #90347) | When a spec you are already editing still has history-tense passages ("used to", "superseded", "no longer"), r… |
| H | #629 | user-scope | 3/3/0 | 9 | store | dispatch worktrees in other repos never fetch main; cross-repo, no single home | In a dispatch worktree the local `master`/`main` branch can be stale — it is never fetched or fast-forwarded, … |
| H | #8194 | other repo | 3/5/0 | 15 | epic | Postgres migration runbooks | A "write staging migration runbook in kognic-cd" task delivers only a GitHub issue (copy of template kognic-cd… |
| H | #12308 | user-scope | 3/11/0 | 31 | epic | Postgres migration runbooks | In a pg_dump migration runbook, a BigQuery export or connection that reads the source must switch in the same … |
| H | #669 | user-scope | 3/1/0 | 10 | operator | operator global rules (no DB connections) | The user does not want agents opening database connections — read-only cloud-API inspection is fine, but runni… |
| H | #493 | dispatch | 3/11/0 | 60 | doc (dispatch) (+check) | docs/conventions.md (renames sweep the hint bar) | Renaming a workflow the dispatch prompt names must also sweep the TUI's user-facing labels — the kanban action… |
| H | #851 | dispatch | 3/6/0 | 15 | doc (dispatch) | docs/conventions.md (measure before removing a guardrail) | Before recommending removal of a task-lifecycle guardrail or skill step, measure its actual historical value f… |
| H | #90181 | dispatch | 3/0/0 | 5 | doc (dispatch) | host.allium / settings.allium on repo-path rows (settings.allium covers settings, not repo paths) | Repo paths are per host; boards are shared |
| H | #90384 | dispatch | 3/1/0 | 3 | doc (dispatch) | Allium-writing section | Allium: for a trigger raised from two spec files, let one spec own it (unqualified emission), have the other e… |
| H | #90180 | user-scope | 3/0/0 | 0 | epic | Postgres migration (pglogical teardown) | When tearing down pglogical, remove the provider's replication set by dropping it (there is no call that empti… |
| H | #90297 | dispatch | 3/16/0 | 23 | check | make the conformance scenario fail at the missing cleanup, or docs/testing.md | In the memory-caller conformance scenario, a task you add to an epic must also be finished and deleted in the … |
| H | #90223 | other repo | 3/1/0 | 5 | epic | Postgres migration runbooks | A migration runbook task with "Target instance: unknown" can be resolved without asking: the finished create-n… |
| H | #90216 | dispatch | 3/17/0 | 33 | done | feeds.allium UnseenTask rules (entry cites a rule name that no longer exists) | The new-task signal (UnseenTask) is a create-time flag, not a feed feature: a feed that wants it turns it on f… |
| H | #90136 | dispatch | 3/3/0 | 9 | doc (dispatch) | docs/reference.md troubleshooting (split pane) | A split-pane "Break pane failed … already exists" refusal means the pinned task's own window outlived the pin … |
| I | #525 | epic-scope | 1/0/0 | 86 | epic | epic #313 Brain attempt 2 (predictive-coding repo); its lab notes | Every experiment reports a top-1 accuracy against a named predecessor and gets a lab note, including the ones … |
| I | #122 | dispatch | 0/5/0 | 66 | store | Kognic Renovate bot identity (outside fact) | Kognic's Renovate bot is the GitHub App `kognic-renovate[bot]`; feed scripts filter it via `gh pr list --autho… |
| I | #542 | epic-scope | 1/0/0 | 62 | epic | epic #313 | An offline reference figure with no committed run behind it is worth about a thousandth here — exact agreement… |
| I | #529 | epic-scope | 0/0/0 | 52 | epic | epic #313 | Counting how often each variant appears in the whole corpus does not tell you what a predictor sees — it is tr… |
| I | #271 | user-scope | 1/3/0 | 42 | store | CVE fixed-set fact (general) | For a CVE, a higher dependency version number is NOT necessarily patched — verify the exact version is in the … |
| I | #596 | dispatch | 2/17/0 | 38 | done | feeds.allium append-only mode | A feed epic mirrors upstream state by default, so a source that emits one-off events must be marked append-onl… |
| I | #134 | user-scope | 0/3/0 | 37 | store | GitHub code search vs SHA pins (outside fact) | When searching GitHub for a GitHub Action version across an org, search the pinned commit SHA — version-tag se… |
| I | #541 | epic-scope | 0/0/0 | 35 | epic | epic #313 | A run-time feasibility check is a real run and prints every metric, so doing it before the hypothesis is writt… |
| I | #621 | other repo | 0/8/0 | 35 | doc (other repo) | other repo: terraform-bootstrap / kognic-terraform skill | The legacy annotell-com GCP project is owned by terraform-annotell-com, and the annotell domain's CI service a… |
| I | #8196 | dispatch | 1/18/0 | 32 | check | make the CLI wait for its rows (code fix), then delete | A CLI command that reads a task right after open_cli_store can see "not found": rows arrive after the connecti… |
| I | #263 | user-scope | 1/1/0 | 31 | operator | operator rule, or the dispatch fix/decompose skills | A map/coordinate task should only produce the map and create per-repo/per-team sub-tasks — leave the actual co… |
| I | #734 | user-scope | 1/11/0 | 30 | epic | Postgres migration (AnnotellDB), wrongly user-scoped | An operational runbook or migration procedure for the AnnotellDB work belongs in a GitHub issue, not a Markdow… |
| I | #565 | other repo | 0/8/0 | 30 | doc (other repo) | other repo: the shared bootstrapper workflow README / db-migration skill | A job calling Kognic's shared database-bootstrapper build workflow must grant contents:read, id-token:write an… |
| I | #552 | dispatch | 0/10/0 | 26 | stale (+check) | names get_task, which is gone; the point is a skill-text test | get_task returns prose with labelled lines, not JSON — skill copy that tells an agent to read a snake_case "fi… |
| I | #547 | epic-scope | 0/0/0 | 26 | epic | epic #313 | A quantity the reply normalises away can never be checked against a committed run — pin its closed form agains… |
| I | #521 | dispatch | 0/3/0 | 22 | doc (dispatch) | docs/reference.md troubleshooting (statusLine read once) | Rewriting the dispatch statusLine settings file does not fix a session that is already running — Claude Code r… |
| I | #555 | epic-scope | 0/0/0 | 22 | epic | epic #313 | A probe run off an exported sbt classpath reads the last compiled classes, not the working tree — revert a tem… |
| I | #431 | dispatch | 0/3/0 | 21 | stale | dispatch sessions no longer run sandboxed; reference.md "Sandbox (historical)" | Under Claude Code's sandbox the real-tmux integration targets FAIL (not skip) with "error connecting to /tmp/t… |
| I | #670 | other repo | 0/4/0 | 21 | doc (other repo) | other repo: gcp CLAUDE.md | Kognic terraform postgresql_extension resources omit the schema argument and let the extension land in public,… |
| I | #637 | other repo | 0/4/0 | 21 | epic | Postgres migration (pglogical) | The Cloud SQL flag cloudsql.enable_pglogical only permits the extension — pglogical must still be created per … |
| I | #538 | epic-scope | 0/0/0 | 20 | epic | epic #313 | Preregister the paired disagreement counts, not just the deltas — a significance claim reasoned from the size … |
| I | #477 | user-scope | 1/0/0 | 20 | doc (dispatch) | docs/mcp-tool-design.md (capability over CRUD) | Design agent tool surfaces by capability, not CRUD — if an operation is really an update over existing state, … |
| I | #586 | other repo | 2/6/0 | 20 | doc (other repo) | other repo: staff_engineer CLAUDE.md | Adding a meeting note to this vault touches three files, not one: the dated note under meetings/, a person not… |
| I | #494 | user-scope | 0/5/0 | 19 | store | annotell release-please setup (org-wide fact) | annotell repos using release-please set skip-changelog, so they have no CHANGELOG.md — conventional PR titles … |
| I | #249 | other repo | 0/0/0 | 19 | doc (other repo) | other repo: oratorie CLAUDE.md | To understand a music PDF's layout for OMR, render it to PNG with pdftoppm and Read the image rather than infe… |
| I | #53251 | other repo | 0/9/0 | 18 | epic | Postgres migration | In terraform-annotell-com, some old staging databases (e.g. workspace-staging-01 in annotell-com) have no post… |
| I | #642 | epic-scope | 0/0/0 | 18 | epic | epic #295 Postgres Major Upgrade | The staging source Cloud SQL instance carries two databases that are both being migrated, into two different t… |
| I | #497 | dispatch | 0/3/0 | 17 | doc (dispatch) | dispatch-prompt.allium states it for one fallback only; the general rule belongs in docs/conventions.md | When a dispatch prompt names a skill, name it and stop — the user wants the behaviour to come from the skill o… |
| I | #546 | epic-scope | 0/0/0 | 17 | epic | epic #313 | A quote-honouring TSV reader silently drops rows from a committed trace, and the wrong number it yields is a b… |
| I | #650 | dispatch | 0/2/0 | 17 | doc (dispatch) | docs/conventions.md (sample live data before trusting a prompt parser) | A prompt runbook that parses a format can silently never match production data, and every audit of the prose w… |
| I | #90250 | user-scope | 0/7/0 | 17 | doc (dispatch) | plugin/skills/wrap-up/SKILL.md (set the url of a published artifact) | When a dispatch task's deliverable is an artifact or other published link, set it as the task's url (update_ta… |
| I | #686 | dispatch | 0/5/0 | 17 | doc (dispatch) | docs/architecture.md (split-pane state lags the tmux work) | Split-pane state (which task is pinned, which pane holds it) is only updated when the blocking tmux work repor… |
| I | #551 | dispatch | 2/5/0 | 17 | doc (dispatch) | docs/conventions.md, or the retro skill (fix skill text before runtime machinery) | When a dispatched agent misbehaves — goes idle, skips a step, asks when it was told not to — fix the skill cop… |
| I | #558 | epic-scope | 0/0/0 | 16 | epic | epic #313 | When a register entry predicts a named variant will win, score it at that variant's own parameters — ask whoev… |
| I | #486 | user-scope | 0/0/0 | 14 | store | dbmate behaviour (outside tool); or the db-migration skill | dbmate reads its schema_migrations bookkeeping table before applying anything, so a NULL version there breaks … |
| I | #90220 | epic-scope | 1/2/0 | 14 | doc (other repo) | other repo: scala-common mcp-server docs | For Kognic MCP tools that read and change one collection, the user wants a read-only `<x>_get` tool plus one w… |
| I | #148 | other repo | 0/3/0 | 14 | doc (other repo) | other repo: kognic-slides skill | When publishing a kognic-slides deck to static-reports, base64-inline the relative images/*.svg wave assets fi… |
| I | #526 | other repo | 0/0/0 | 14 | doc (other repo) | other repo: predictive-coding CLAUDE.md | The in-repo record of experiments is called lab notes, never a knowledge base — that name belongs to dispatch |
| I | #654 | dispatch | 0/3/0 | 14 | doc (dispatch) | docs/conventions.md (enforce a prompt fact at the decode boundary) | When a dispatch prompt asserts a fact about how the task was created, prefer enforcing that fact at the feed d… |
| I | #531 | dispatch | 1/6/0 | 14 | check | lint: no home-dir lookup outside entry points | Never resolve a $HOME-derived path where you need it — resolve once at the outermost edge of the flow and pass… |
| I | #69640 | user-scope | 0/5/0 | 14 | stale | pre-orchestrator coordination; orchestrators.allium now covers it | When a stacked dispatch task starts before its base PR is ready, message the orchestrator session (task-<id>) … |
| I | #693 | dispatch | 1/7/0 | 14 | doc (dispatch) | docs/architecture.md (clear state on confirm, not on issue) | Clearing UI state when an async tmux command is issued, not when it confirms, wedges the mode if the command i… |
| I | #789 | other repo | 2/1/0 | 14 | doc (other repo) | other repo: scala-common CLAUDE.md | In scala-common, `./gradlew check` resyncs the plugin-managed `.scalafmt.conf` and `.scalafix.conf` templates … |
| I | #726 | dispatch | 2/10/0 | 14 | doc (dispatch) | feeds.allium InstallShippedFeedScripts says the scripts are kept up to date, not how a changed copy is treated | A fix to a shipped feed script now does reach a running deployment: the startup config check installs all five… |
| I | #12304 | other repo | 1/4/0 | 13 | doc (other repo) | other repo: gcp CLAUDE.md (instance naming) | A new PG18 Cloud SQL instance in a Kognic project is named after the domain alone, with no environment suffix … |
| I | #90386 | dispatch | 2/10/0 | 13 | check | check script: reject M2-M7 citations in docs | In dispatch, the store-split migration step ids (M2–M7) no longer exist: cite a rule, entity or decision id (s… |
| I | #511 | dispatch | 0/2/0 | 13 | doc (dispatch) | docs/testing.md (embedding stub) | A green `cargo test` proves nothing about the embedding model's real load-and-download path — every test, unit… |
| I | #835 | dispatch | 1/10/0 | 13 | doc (dispatch) | docs/architecture.md (agent-tree reads off the loop) | The agent-tree pane's render loop is synchronous and runs on the async runtime's calling thread, so any databa… |
| I | #45057 | dispatch | 2/9/0 | 13 | operator | dispatch skills that file follow-ups (decompose-review, retro filing) | When an architecture or design task in dispatch ends by splitting the work into follow-up tasks, the user want… |
| I | #45071 | other repo | 0/7/0 | 12 | epic | Postgres migration | A CDC (pglogical) prod migration runbook is a filled-in copy of the staging cutover issue (kognic-cd#2823), no… |
