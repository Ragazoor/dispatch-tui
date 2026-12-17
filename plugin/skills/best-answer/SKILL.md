---
name: best-answer
description: >-
  Hand one hard, open question to one fresh agent and bring back its best
  answer, judged by what the asker means by best. Use when a question has many
  possible answers and the choice matters, such as a design, a strategy or a
  hard trade-off — "find the best answer", "what is the best design for",
  "think this through properly".
---

# Best answer

**Announce at start:** "I'm using the best-answer skill to get a considered answer to this."

The goal: the best answer to one question, judged by what the asker means by
best. One fresh agent does the thinking from a brief; you agree the goal, write
the brief and pass the answer on.

## Agree the goal

Write the question, and what best means as a short list in order of
importance, from the asker's own words. Unless the asker says otherwise, add
as the second point: "It is the smallest answer that fully meets the first
point. Each part must earn its place." Show both to the asker, or to the
orchestrator you report to when your task has one, and wait for a yes before
you start.

Note `git status`, then write the brief: the facts, constraints and sources that bear on the
question, and what to send back. Leave out your own preferred answer.

## Start one fresh agent

Start one fresh agent with no conversation history, never a fork, and give it
the brief, a scratch folder of its own and this prompt, filled in:

> Goal: find the best answer to this question: <question>
>
> Best means, in this order:
> <the agreed list>
>
> Work alone: start no other agents. Think as widely and deeply as the
> question deserves, and attack your own ideas.
>
> - Before you settle, try to drop each part. Keep it only if the goal fails without it.
> - Answer what was asked. Add no features, advice or actions that the question did not ask for.
> - If a fact from outside the brief would change the answer, name it as an open question. Do not build on it.
> - Stop when more thinking no longer improves the answer. Evidence beats opinion.
>
> Read only: change no files, git state, board items or settings, and
> send no messages. Write scratch files only in <scratch folder>. Nobody can
> answer questions during the run, so state an assumption where you need one.
>
> Return two parts. "ANSWER": what the brief asks for, in at most 500 words of
> plain language. "PROCESS": a few lines on how you worked and why you stopped.

## Pass the answer on

When it returns, check that `git status` is unchanged. Give the asker the
answer with its open questions and assumptions. It is advice: the asker decides.
