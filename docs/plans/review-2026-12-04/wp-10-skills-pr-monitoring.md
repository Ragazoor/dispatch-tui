# Skills: pr-monitoring, curation and the plan template

**Goal:** pr-monitoring acts only on trusted commenters and keeps its state honestly; curation and the plan template stop sending agents the wrong way.

## Context

This work package addresses findings from the codebase review `docs/plans/2026-12-04-codebase-review.md` (task #99544). Findings with ids E, I, O, X, Z, G come from `docs/plans/2026-11-25-codebase-review.md` and are still open in the tree at `315e86b2`; their status row from the 2026-12-04 report says which sites remain. Check each against the live tree before you change it: `main` moves.

## Findings

### 🟠 T1

**T1. Medium — pr-monitoring acts on any commenter's request and pushes as the operator.** `plugin/skills/pr-monitoring/SKILL.md` ("What needs an answer", "Resolving a comment"); `docs/specs/pr-monitoring-skill.allium: PrMonitoringSession` (`CommentsAreClaims`, `AsksBeforeADesignChange`). *Verified by the reviewer* (text); outcome *Plausible*. Nothing looks at who wrote a comment. Fix: act only on the operator, requested reviewers, `OWNER`/`MEMBER`/`COLLABORATOR` or named bots; send the rest to the operator; a guarantee in the spec and a word-pin test in `src/setup/plugins/tests/pr_monitoring_skill.rs`.

### 🟡 T2

**T2. Low — anyone can forge the "already answered" marker.** Same skill; `ReviewComment.followed_by_marked_reply`. *Plausible.* Fix: count a marked reply only when its author is the operator's login.

### 🟡 T3

**T3. Low — pr-monitoring and operator-voice disagree on praise-only comments.** `plugin/skills/operator-voice/SKILL.md` step 2 vs `pr-monitoring-skill.allium: AnswersEverythingNotMarked`. *Verified by the reviewer* (text). The comment is never marked handled and returns at every wake. Fix: a marker-only acknowledgement, or define praise-only as handled in both.

### 🟡 T4

**T4. Low — the pr-monitoring spec contradicts itself on commit SHAs.** `docs/specs/pr-monitoring-skill.allium: ResolveComment` guidance vs `ReplyNamesTheFixOrTheReason` (`73d40c8e`). *Verified by the reviewer.* Fix: "the reply then says what changed".

### 🟡 T5

**T5. Low — the pr-monitoring watch script can die silently and misses edited comments.** `plugin/skills/pr-monitoring/SKILL.md` ("Watching"). *Plausible.* Fix: a line after N failed polls; fold `updated_at` into the change key; drop `bc`.

### 🟠 T6

**T6. Low-Medium — the decompose-review plan template names a skill that may not be installed (sibling of `8cc3ab88`).** `plugin/skills/decompose-review/references/plan-template.md` ("REQUIRED SUB-SKILL: Use superpowers:executing-plans"). *Verified by the reviewer.* Fix: drop the line; a test that no shipped skill or reference names `superpowers:`.

### 🟡 U4

**U4. Low — the "non-owned repo is no home" rule skips question 1 of curation.** `plugin/skills/curate-knowledge/SKILL.md` Step 3, `docs/specs/learnings.allium: SortAnEntry`, `ANonOwnedRepoIsNoHome`. *Verified by the reviewer.* An entry about a shared team repo still sorts `file_task` at question 1, every gardener run. Fix: limit question 1 to owned repos; pin it in `src/setup/plugins/tests/curate_knowledge_skill.rs`.

## Decisions

### T3 — praise-only comments

**Options:** (a) pr-monitoring posts a marker-only acknowledgement (or a reaction) for praise; (b) define praise-only as handled in `ReviewComment.needs_answer` and say so in both skills.

Ask the user with `AskUserQuestion` before implementing this finding. Do not pick an option yourself. If the user does not answer, leave the finding unimplemented and say so at wrap-up.

## Changes

| File | Change |
|------|--------|
| `plugin/skills/pr-monitoring/SKILL.md, docs/specs/pr-monitoring-skill.allium` | trusted authors only (T1); marker counts only from the operator's login (T2); T3; fix the SHA guidance (T4); watch-script failure line, updated_at, no bc (T5) |
| `src/setup/plugins/tests/pr_monitoring_skill.rs` | word-pin tests |
| `plugin/skills/decompose-review/references/plan-template.md` | drop the superpowers line; test that no shipped skill names `superpowers:` (T6) |
| `plugin/skills/curate-knowledge/SKILL.md, docs/specs/learnings.allium, src/setup/plugins/tests/curate_knowledge_skill.rs` | question 1 only for owned repos (U4) |

Behaviour changes start in the spec (`docs/specs/*.allium`), then tests, then code. A module change is mirrored in `src/sync/memory_caller/` and covered in `tests/memory_caller_conformance/`.

## Verification

- [ ] Run `cargo fmt` at the repo root
- [ ] Run the task's verify command (from `task_search`) green
- [ ] `cargo test --no-fail-fast > /tmp/t.txt 2>&1; echo $?` exits 0
- [ ] Skill tests pass
- [ ] `allium check` passes
