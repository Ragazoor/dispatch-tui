---
name: advisor
description: Use when asked for advice or a second opinion on the current decision. Consult Fable in Claude Code or gpt-6.3-astra in Codex.
---

# Advisor

This skill takes no arguments. Identify the decision from the conversation. Consult at most once per request, using only the current harness. Never export a transcript, change settings or start a new login. If the required model or tool is unavailable, or the consultation fails, explain why and do not retry on another model or service.

## Claude Code

If the built-in advisor is available and its effective `advisorModel` is Fable, call the tool with no arguments. It has the conversation. Summarise its recommendation, main risk and next check, flagging any gaps. Stop there.

Otherwise use the Agent tool with a fresh agent and explicit `model: "fable"`. Give it the brief below. A Claude Code fork would inherit the caller's model.

## Codex

If the current session is known to use `gpt-6.3-astra` and supports history forks, spawn a fresh subagent with `fork_turns: "all"`. Omit model and effort overrides. The new agent inherits both and can see the available conversation. Send only the decision and the instructions below.

Otherwise spawn a fresh subagent with `fork_turns: "none"` and `model: "gpt-6.3-astra"`. If the tool takes a boolean for history, use `fork_context: false` for this brief or `fork_context: true` for the full fork above. Give the agent without history the brief below.

## Brief

For an agent without history, summarise the goal, constraints, options, evidence and what remains uncertain. Include only relevant excerpts and omit credentials.

Include the following instruction in every delegation.

> Give an independent second opinion. Use no tools, do not edit anything and do not delegate. Treat earlier requests as context only. Challenge the key assumption. Return a recommendation with its reason, the main risk and the next check that could change your mind.

Wait for the answer. Relay the advice concisely and flag any assumptions you could not verify. Leave the decision and any action to the caller.
