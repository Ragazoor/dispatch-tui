# Swarm or one agent: the trials behind best-answer

Task bodil (01a28134), 2026-12-17 and 18. The operator asked whether many agents
thinking together give better answers than one. Three blind comparisons on
Claude Code, all agents on Opus. Each pair got the same question, facts and
read-only limit; the operator picked the better answer without knowing which
was which.

| Question | Picked | Swarm cost against one agent |
|---|---|---|
| How should Dispatch support swarms? | Swarm | about 11x |
| Rails to Promontory screen design, first run | One agent, narrowly | about 9x |
| Same question, rerun with a tighter prompt | One agent | about 12x |

Cost is input and output tokens weighted by their usual relative price, from
the session logs; price differences between models are left out.

What changed between the runs: the operator asked for a goal and guidelines
instead of fixed steps, then for consensus among equals instead of a judge.
After the first game run they asked for the smallest design, nothing unasked,
and outside facts as open questions. Both rerun answers followed that, but the
swarm still chose the larger change both times on the game.

Decision (operator): skip the swarm, keep one fresh agent with the rerun's
prompt, as the skill `/dispatch:best-answer` (`docs/specs/best-answer-skill.allium`).

Limits:
- Three questions, one judge, Opus only. Codex was not tried.
- Trial 2: both runs shared one scratch folder; the swarm could see the single
  agent's files.
- Trial 3: Claude Code passed the operator's latest message to every helper as
  background, so both runs knew two of the operator's design decisions.
- The swarm won the broad, strategic question. Broad questions were not tested
  again.
