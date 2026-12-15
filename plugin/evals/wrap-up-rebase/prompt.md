---
max_turns: 25
timeout_seconds: 300
allowed_tools: [Read, Glob, Grep, Skill, mcp__dispatch__task_search, mcp__dispatch__wrap_up, mcp__dispatch__exit_session, mcp__dispatch__learning_rate, mcp__dispatch__learning_search, mcp__dispatch__create_task, mcp__dispatch__learning_record]
tags: [wrap-up, spike]
runs: 3
---
My work on this task is finished and committed. The launch environment sets `DISPATCH_TASK_ID=0194ed5b-f38a-71a7-93fe-7d246f201bae`. Git and the shell are not available in this environment, so take the launch variable from here. Wrap up the task by rebasing onto its base branch.
