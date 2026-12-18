# Dispatch prompt audit, 18 December 2026

The shared repo guide is the largest fixed input I found for ordinary work in
this checkout. Move setup and verification mechanics to the point of use.
Keep the rules that prevent work on the wrong checkout, store, socket or
branch visible at launch. For larger epics, the task list can outweigh the
guide. Measure that separately before changing what an orchestrator sees.

I compared the [November audit](2026-11-18-context-engineering-audit.md)
at `bd6f2fb4` with `7c560c9b`, applying
[Thariq Shihipar’s guidance on context engineering](https://claude.dev/blog/the-new-rules-of-context-engineering-for-claude-5-generation-models/).
The useful distinction here is when the reader needs each fact. Give the
agent discretion on routine choices, let schemas carry valid inputs, load
procedures on demand and keep the evidence for exceptional rules close to
the decision. Dispatch already uses specs, tests and retrieved knowledge for
durable context.

## What changed

UTF-8 bytes at each commit, before editing the guide. The rows have different
audiences and overlap. Adding them would overstate the size of a session.

| Surface | November | December | When it matters |
| --- | ---: | ---: | --- |
| Shared guide | 17,398 | 19,124 | Both harnesses in this repo |
| Plugin skill files | 42,704 (9) | 84,562 (15) | Bodies on invocation |
| Local skill files | 21,200 (3) | 23,503 (3) | Bodies on invocation in this repo |
| Task runbook fragments | 10,273 (17) | 14,211 (16) | Selected branches only |
| Claude auto mode policy fragments | 0 | 4,924 (5) | Review settings |
| MCP top-level descriptions | 17,545 (36) | 26,406 (53) | When the client exposes each tool |

Use `git ls-tree -r -l <rev>` for file bytes. Count the regular guide once
(the old symlink pointed to `CLAUDE.md`, now that file imports `AGENTS.md`),
only `SKILL.md` under `plugin/skills/` and `.claude/skills/`, and all Markdown
under `src/dispatch/prompts/` and `src/setup/auto_mode/`. For MCP, take the
first string literal after each handler in the `mcp_tools!` invocation in
`src/mcp/handlers/dispatch.rs`, join Rust continuation lines, decode escapes
and sum byte lengths. This excludes parameter help, schemas and client
wrappers. The separate `SERVER_INSTRUCTIONS` is 187 bytes today.

### Rendered examples

These are the committed `src/dispatch/snapshots/` bodies after the closing
Insta header delimiter, including the final newline. The fixtures in
`src/dispatch/prompts_snapshots.rs` use Claude defaults. Inputs and features
changed between commits. These are sample sizes, not estimates of tokens,
latency or the average cost of a launch.

| Fixture | November | December |
| --- | ---: | ---: |
| No plan / with epic | 1,239 / 1,389 | 2,671 / 2,891 |
| Plan / with epic / auto-run | 1,215 / 1,365 / 1,225 | 2,512 / 2,732 / 2,522 |
| Quick / research | 1,494 / 605 | 2,926 / 2,087 |
| CVE patch / linked fix PR | 1,856 / 2,484 | 3,223 / 4,895 |
| PR review / Dependabot / release | 524 / 2,806 / 3,018 | 5,249 / 7,232 / 6,889 |
| Board orchestrator | — | 6,572 |

## Where context enters

* **Task launch.** `src/dispatch/agents.rs` wraps the builder output in
  worktree and branch guidance, any fetch warning and the session UUID.
  `src/dispatch/prompts.rs` combines the title and description (including
  feed data), agent, epic and covering orchestrator, messaging and approval
  instructions. Codex adds the turn boundary, skill discovery and Allium
  lookup. The snapshots above omit the launch wrapper and that Codex branch.
  The plan path selects confirmation or immediate work. Without a plan the
  spec probe chooses the design step. Quick dispatch asks for the goal.
  Research and review have their own learning and stopping instructions.
* **Conditional runbooks.** CVE ancestry and the fix label select the fix
  path. A bump classification selects Dependabot steps. The PR URL, configured
  bot identities, review command, required checks and relayed decisions enter
  the applicable templates. PR review grew most from its small baseline.
  Its current template alone is 1,621 bytes. It now distinguishes untrusted
  PR text, authorized bots and missing checks. Keep those conditions and the
  separate permissions in `src/setup/statusline.rs`. Permission to run a
  command and evidence that a merge is warranted answer different questions.
* **Orchestrators.** `src/runtime/orchestrator_runner.rs` supplies subtree
  tasks, readiness, hidden flags and memory to
  `src/dispatch/orchestrator.rs::build_orchestrator_prompt`. The latter
  includes the epic description, plan path, operator rules, start policy,
  notes, waiting items and latest ten log entries. The board counterpart in
  `src/dispatch/board_orchestrator_prompt.rs` includes rules, open items,
  orchestrators, candidates, slots and up to ten log entries. Both receive
  fresh state through tools. Keep the board's explicit treatment of item
  text as data and its rule to re-read policy before deciding.
* **Later turns.** `src/models/message.rs::resume_prompt` can prepend a
  one-time UUID migration notice from `scripts/uuid_cutover.py` to a resume
  message. Peer messages use `src/mcp/handlers/message.rs`. Epic and board
  wakes come from `src/runtime/orchestrator_wake.rs` and
  `src/runtime/orchestrator_runner/board/wake.rs`. Under
  `plugin/hooks/scripts/`, a failed native Claude send can add recovery
  context through `task-status-hook`. The PR gate can return a reminder on
  both harnesses and checks the editor run on Claude. Activity reports in
  `plugin/hooks/session-state.ts` go to the board.
* **Tool results and memory.** Commit `f6df1ee5` removed the launch knowledge
  block. See `TheKnowledgeBaseIsPulledNotPushed` in
  `docs/specs/dispatch-prompt.allium`. Agents can request knowledge through
  `learning_search`, or read known resources via `context_read`. The full
  task read supplies the verify command. `src/mcp/handlers/tasks/` also
  supplies a conditional reflection prompt on update and the next action
  with the wrap-up token. Preserve the exit reminder at the decision point.
* **Skills and subagents.** Discovery exposes names and descriptions.
  Invoked skills can load separate references, review preferences by repo
  and language, or delegate a brief. Codex links to the same three local
  skills. The Allium iteration prompt (8,003 bytes) and PR body editor
  (2,016 bytes) each have a linked reference to one source. Count them once
  on their respective paths. `plugin/evals/` contains test inputs and graders.

## Priorities after the guide

1. **Test a shorter orchestrator address.** In `EpicContext::prompt_section`
   the formatted name appears five times. For a live session each carries
   a 52-byte suffix including the UUID. Keeping the full address once would
   save 208 bytes per covered task. First test correct routing, including
   failed delivery, plan confirmation and ending the Codex turn. The ordinary
   epic fixture has no covering orchestrator. Keep the address unambiguous.
2. **Measure large starts.** The epic builder renders every subtree task,
   including completed ones. At 100 rows even the 36-byte UUIDs alone add
   3,600 bytes. Compare a summary of completed work plus recursive task
   lookup against full lists. Test that fresh starts recover outstanding
   answers, hidden work, retries and ready tasks before changing the spec.
3. **Resolve a conflict before trimming tool help.** The enabled
   `reflection_nudge` sends discoveries straight to `learning_record`,
   while the learnings skill checks for a test or repo home first. Compare
   traces for a lintable rule, a local convention and an external fact.
   The catalogue's longest descriptions are `task_search` (1,083 bytes)
   and `task_dispatch` (1,082). Check repeated filter details against the
   schema. Keep truncation, authority and refusal semantics. A scan for
   `e.g.` and `example` found sample tags on `learning_record` and branch
   names on create, search and update. Try removing these hints before
   losing useful cron or timestamp syntax. Keep the `task_update` field
   list required by `docs/specs/mcp-task-tools.allium`.
4. **Evaluate two skills separately.** No dedicated cases for
   `preference-review` (8,760 bytes) or `allium-loop` (6,862) were present.
   Add baseline and candidate runs with `focus: trace` for tool use.
   Try moving extension examples and loop kickoff fallbacks into references.
   Check nonstandard extensions, missing preference folders, scratch
   isolation, reading the exact PR head and merge base, and no publication.
   For the loop check resume, abandon, cancel, fresh agents without forks,
   retained state, retry and convergence. Keep the lifecycle steps in
   wrap-up and the spec-first stop conditions pending evidence.

`claude doctor` (2.1.352) reported no installation issues and directed
full checks to interactive `/doctor`. It supplied no review of instruction
conflicts. This audit used source and fixtures. No model comparison ran.

## What landed in the shared guide

`AGENTS.md` went from 19,124 to 12,815 bytes, down 6,309 (33.0%).
`CLAUDE.md` remains an 11-byte import. [Testing](../testing.md) grew from
97,276 to 99,222 bytes. Existing topic pages already covered much of the
material. The figures below count each heading through the next heading,
including blank lines, so the setup and CI subsections count separately.

| Guide block | Before | After | Where the details live |
| --- | ---: | ---: | --- |
| Build & Test | 3,146 | 2,237 | Build command, suite timing, exit status, missing tools and connection retries in [Running tests](../testing.md#running-tests). Module prerequisites in [SpacetimeDB module and CI details](../testing.md#spacetimedb-module-and-ci-details). Sandbox warning moved to local debugging in the guide. |
| First-time setup | 4,176 | 783 | Rustup, hook installation, wasm target, Allium and sccache in [First-time setup](../testing.md#first-time-setup). Diff classification in [Verification levels](../testing.md#verification-levels). Pin enforcement, hook steps, module skips and slots in [Toolchain and pre-push hook](../testing.md#toolchain-and-pre-push-hook). Citation rules moved to Documentation in the guide. |
| CI | 179 | 120 | [Coverage](../testing.md#coverage) and the module and CI section above. |
| Running & Debugging Locally | 2,065 | 2,087 | Log command, ports, store setup and environment in [Running & Debugging Locally](../reference.md#running--debugging-locally). Manual sandbox cases in [Sandbox (historical)](../reference.md#sandbox-historical). |
| Documentation | 4,491 | 2,521 | The topic links now sit beside the relevant rules. The [module map](../module-map.md) covers the feed, CLI, trajectory and sync entry points. The guide keeps the seam checklist, citation exemptions and policy on committing plans. |

The other sections are unchanged. The command source, failure escalation,
once-only verification, local branch comparison, commit and formatting rules,
and warnings about production data, configuration and tmux remain inline.
