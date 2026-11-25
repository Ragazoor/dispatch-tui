# Running agents in the background (task 99457)

Research for arturo2 (#99457): do agent windows need to be open all the time,
or can they open only when the operator looks at an agent? Measured on
2026-11-25, tmux 3.8, Claude Code 2.1.332.

## Summary

- The window is not what costs. Each agent's `claude` process uses 360-550 MB
  of memory whether its window is open or not. A tmux window and its extra
  shell pane cost a few MB.
- An agent cannot run with no terminal at all in the form dispatch uses
  (interactive `claude`). It needs a pty. The choice is only *where* that pty
  lives and whether the operator sees it in the status bar.
- Closing an agent and resuming it on view does not work. A closed agent does
  no work, cannot raise a question and cannot take a peer message.
- Moving windows out of the operator's view is cheap and fast. A pane move
  between tmux sessions takes 7-16 ms with a live claude pane.

## What dispatch does now

- `dispatch::worktree::provision_worktree` opens one window per task with
  `tmux::new_window` (`new-window -d`, no `-t`), so it lands in the
  board's own session.
- Each task window has 2 panes: the agent and a companion shell.
- Orchestrators get their own `orch-*` window (`dispatch::orchestrator`
  via `tmux::new_window_running`), and epics an `epic-*` window.
- On the day measured: 8 windows in the `dispatch` session. 3 were task
  windows, 2 orchestrator, 1 epic, the TUI and btop.

## Measurements

| What | Time |
|---|---|
| Fresh `claude --model haiku` to a rendered prompt (private tmux socket) | ~1.1 s |
| `claude attach <id>` to a background session, to a rendered prompt | ~0.23 s |
| tmux `join-pane` + `break-pane` pair, live claude pane | 7-16 ms |
| One tmux command (idle bash panes) | ~2 ms |

The 1.1 s is a lower bound. Dispatch launches with `--plugin-dir`, an MCP
config and settings, and a resume also loads the whole transcript. Those
were not measured, because the dispatch status hooks would write to the live
board.

## Options

### A. Keep agents alive, hide their windows (recommended)

Two ways, smallest first:

1. **Hide them from the status bar only.** Set the per-window options
   `window-status-format` and `window-status-current-format` to `""` on
   agent windows. Nothing else changes: names, lookups, Space go-to and split
   mode all work as now. Cost: one `set-option -w` at provisioning. Prefix-n/p
   still cycles through the hidden windows.
2. **Put agent windows in a second, detached tmux session** (for example
   `dispatch-agents`). The board session then holds only the TUI and what the
   operator opens. Viewing is a `join-pane` into the board (split mode does
   this already) or a `switch-client`. Delay: milliseconds.

   Code that assumes the board's session and must change:
   - `tmux::new_window` passes no `-t`.
   - `tmux::ensure_split_hook` sets `after-split-window` without `-g`, so it
     is per session.
   - `tmux::pane_id_of_window_in_session` uses `list-panes -s`.
   - `tmux::break_pane_to_window` names no destination session.
   - Go-to-task uses `tmux::select_window`; `src` has no `switch-client`.
     `select-window` in another session does not move the operator's client.
   - Board restart (`startup.allium`) must find agent windows in the other
     session.

   Name lookup (`tmux::window_target`, `list-panes -a`) and window liveness
   are server-wide already, so they keep working.

### B. Claude Code's own background sessions (`claude --bg`)

Claude Code now has `--bg`, `claude attach`, `logs`, `stop`, `respawn`
and `claude agents --json`. A background session runs under a Claude daemon
in its own pty, with no tmux window. `claude attach` opens it in ~0.23 s, and
the session keeps running after you leave it.

Against it for dispatch:
- No saving in memory. The probe added a daemon (~135 MB), a pty host per
  session (~75 MB) and a pre-warmed spare (~115 MB + ~75 MB).
- It replaces tmux as the agent host. Window liveness (`WindowGone`),
  `send-keys` launch and messaging, split mode, the companion pane and the
  window-name rules all assume tmux. That is a rewrite of the dispatch and
  agent-health seams, not a tweak.
- Agent-view notification kinds (`agent_needs_input`, `agent_completed`)
  would start to arrive; `NotificationKind` excludes them today.
- Old `task-*` background sessions from earlier experiments still sit in
  `claude agents --json` as `blocked`. They are not dispatch's.

Worth a separate spike only if the goal is to drop tmux entirely.

### C. Close the agent and resume it on view (rejected)

- A closed agent does nothing. Agents work while the operator is away; that is
  the point of dispatch.
- It cannot show a permission prompt or a question, or receive a
  `SendMessage` from a peer or an orchestrator.
- Each view pays at least ~1.1 s plus the transcript load.

### D. Headless `claude -p` with stream-json (rejected)

No interactive prompts, plan mode or questions. Viewing would mean stopping
the headless run and resuming interactively, with the cost of C.

## Open question for the operator

Which pain is it: status-bar clutter, cycling past agent windows with
prefix-n/p, or memory? Clutter alone: A1. Clutter and cycling: A2. Memory:
neither helps; only fewer live agents does (for example the per-epic cap
orchestrators already have).
