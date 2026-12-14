# Codex launch: notes for the next Codex tasks

From fenna (#100094), 2026-12-14, Codex CLI 0.177.4. For nilda (#100095,
Codex hooks), adnan (#100096, Codex skills) and later tasks in epic #69760.
A dated snapshot, not maintained.

- Install: codex alone fails every tool call; it needs codex-code-mode-host beside it (docs/reference.md "External Dependencies"). A bare codex from the release binaries needs --no-daemon; any -c runs it embedded.
- Launch (src/dispatch/codex.rs): -m <model> --approve-for-me -c sandbox_workspace_write.network_access=true, trust via -c projects={"<main repo>"={trust_level="trusted"}} (a worktree inherits it), MCP via -c mcp_servers.dispatch.url / http_headers {"X-Caller-Task-Id"=<id>}. All checked live.
- workspace-write keeps the worktree's gitdir read-only: git commit needs escalation; the auto reviewer approved it with no prompt.
- codex resume --last matches the exact cwd and silently starts fresh when none; dispatch refuses the resume first (holds_a_session reads rollout-*.jsonl first line payload.cwd).
- CODEX_THREAD_ID is set in the agent's shell env (a session id for hooks/messaging). Hooks need trust; --dangerously-bypass-hook-trust exists. Codex reads AGENTS.md (our CLAUDE.md symlink), mind its size cap.
- Known limits: the card and stale tick read the task's current model, not the harness the live agent launched on, so a model edit mid-run misreports. Codex launch reuses .claude-prompt and reads the MCP url from ~/.claude.json.
- Cleanups left (simplify review): one prompt script shared by both harnesses; resume should take task.repo_path instead of main_repo_of; build the model picker from TaskModel::ALL; holds_a_session could walk newest-first.
Not yet checked (needs the branch landed): dispatch from the board, and session_wrap-up as itself.
