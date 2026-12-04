# Restore the reverted commits

**Goal:** Bring back the four commits 558d96f2 silently undid and add a guard so a stale-tree commit cannot do it again.

## Context

This work package addresses findings from the codebase review `docs/plans/2026-12-04-codebase-review.md` (task #99544). Findings with ids E, I, O, X, Z, G come from `docs/plans/2026-11-25-codebase-review.md` and are still open in the tree at `315e86b2`; their status row from the 2026-12-04 report says which sites remain. Check each against the live tree before you change it: `main` moves.

## Findings

### 🔴 Y1

**Y1. High — `558d96f2` silently reverted four commits: the resume-during-dispatch guard and info-level setup refusals are gone.** `src/tui/update/agent.rs::handle_resume_task`, `src/tui/input/table.rs::activation_context`, `src/tui/ui/kanban/mod.rs::action_hints`, `src/dispatch/request_host.rs` (`SetupRefusal`, `is_setup_refusal` deleted), `src/service/tasks/dispatch.rs::report_failure`, `src/dispatch/worktree.rs`, `src/dispatch/agents.rs::dispatch_with_prompt`, `docs/specs/dispatch.allium` (`ResumeTask`'s `requires: not dispatching(task)`, `SetupRefusalsLogBelowWarn`), `docs/specs/keybindings.allium`, `docs/specs/split-pane.allium`. *Verified*: `git diff f0e87030~1 558d96f2` over the 16 files that `f0e87030`, `ecda4fd4`, `c9593322` and `254b59c6` touched is empty, and `558d96f2` alone removes 212 lines from them; `git grep SetupRefusal 315e86b2` finds nothing. Its message names none of this. Why it happened is not known: an agent that wrote files from a stale copy, or the wrap-up rebase path itself. Finding out is the package's first step, because it decides where Q2's guard goes. The three TUI tests and the setup-refusal test that pinned the behaviour went in the same commit, so the suite stayed green. Failure: a backlog task that kept its worktree is dispatched; while it provisions, Space shows "resume" and starts `claude --continue` in the old worktree; provisioning then fails on the duplicate window name. Setup refusals log at warn again and feed log-warning cards. Fix: cherry-pick the four commits on top of `main` (do not revert `558d96f2`, its module changes are wanted), resolve against `b0700a26`, `4ce34d1d`, `64b761bb`, `862536f0`, and run the suite. Graduate the class: Q2.

### 🟠 Q2

**Q2. Medium — nothing catches a commit that silently undoes recent commits (graduate Y1's class).** Process: `plugin/skills/wrap-up/SKILL.md`, `scripts/verify.sh`. *Verified* (Y1 passed verify and the suite). A wrap-up rebase lands commits on `main` without a push hook; a commit built on a stale tree restores old code and old tests together, so every gate stays green. Fix: a check in `verify.sh` (or the wrap-up rebase path) that fails when the branch deletes lines added on `main` after the branch's merge-base and the commit message names none of those commits; or at minimum, for each commit, warn on removed `rule`/`requires`/`@invariant` lines in `docs/specs/`. Self-test with `558d96f2`. A sweep of all 150 commits in range (a file whose blob after the commit equals its blob 2–10 commits back but not its parent's) found only `558d96f2` as an unexplained revert; the other hits are deliberate (`7996baf8` moves the hide into the helpers, `c63bba8f` drops the column `7a95245a` added, `29d20646` reverts one test line after `c17a9dc0`).

## Decisions

### Q2 — where the guard goes

**Options:** First find out why 558d96f2 reverted the files (the agent wrote from a stale copy, or the wrap-up rebase path itself). Then: (a) a check in `scripts/verify.sh` that fails when the branch deletes lines added on `main` after its merge-base and the message names none of those commits (catches every path, costs a git walk per verify); (b) a fix in the wrap-up rebase path only (cheaper, misses agents that write stale files by hand); (c) a warn-only check on removed `rule`/`requires`/`@invariant` lines in `docs/specs/` (cheapest, catches only spec loss).

Ask the user with `AskUserQuestion` before implementing this finding. Do not pick an option yourself. If the user does not answer, leave the finding unimplemented and say so at wrap-up.

## Changes

| File | Change |
|------|--------|
| `src/tui/update/agent.rs, src/tui/input/table.rs, src/tui/ui/kanban/mod.rs, src/tui/tests/dispatch/dispatch_lifecycle.rs` | cherry-pick f0e87030 |
| `src/dispatch/{request_host,worktree,agents,mod}.rs, src/service/tasks/dispatch.rs, src/dispatch/tests/*` | cherry-pick ecda4fd4, c9593322, 254b59c6; resolve against b0700a26, 4ce34d1d, 64b761bb, 862536f0 |
| `docs/specs/{dispatch,keybindings,split-pane}.allium` | restored by the cherry-picks; run allium check |
| `scripts/verify.sh or the wrap-up path` | the Q2 guard, with a self-test that 558d96f2 trips it |

Behaviour changes start in the spec (`docs/specs/*.allium`), then tests, then code. A module change is mirrored in `src/sync/memory_caller/` and covered in `tests/memory_caller_conformance/`.

## Verification

- [ ] Run `cargo fmt` at the repo root
- [ ] Run the task's verify command (from `task_search`) green
- [ ] `cargo test --no-fail-fast > /tmp/t.txt 2>&1; echo $?` exits 0
- [ ] `git grep -n SetupRefusal` and `git grep -n "not dispatching(task)"` find the restored code and rule
- [ ] The four restored tests pass: `resume_is_refused_while_this_board_has_a_dispatch_pending`, `resume_is_refused_while_an_open_request_row_names_the_task`, `space_on_a_claimed_task_that_kept_its_worktree_says_dispatch_in_progress`, `dispatch_agent_into_a_missing_directory_is_a_setup_refusal`
- [ ] The guard's self-test fails on a replay of 558d96f2
