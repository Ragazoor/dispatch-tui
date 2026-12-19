# Dispatch Reference

## Key Bindings

The keybinding table (`src/keybindings/table.rs::KEY_BINDINGS`) is the one place every key is declared with its
default keys, and the board, the agent-tree and diff panes, the `?` help overlay and the MCP tool all read
it. There is no key list in this document to drift out of date:

- **In the TUI**: press `?` for the overlay, generated from the table and grouped by mode.
- **From an agent**: call the `keybinding_search` MCP tool. With no arguments it returns an index of
  the namespaces (the whole table is about 44 KB); pass a `namespace`, or a `query` to search every
  namespace for a key, action or description
  (`board.normal`, `board.detail`, `board.search`, `board.picker`, `board.confirm`,
  `agent_tree.tree`, `agent_tree.commits`, `agent_tree.agents`, `agent_diff`, `tmux.global`, …). Each row
  carries its keys, the context it applies in, its action id and any warning (for
  example, that `G` jumps to the last row and does not enter an epic). A row the user rebound
  also carries its default keys.
- **Changing keys from an agent**: call `keybinding_set`. It writes the user's `keybindings.json` in
  the data directory with the loader's own checks, refuses a change the board would refuse, and an
  empty key list restores a row's default. The running board keeps its keys until it restarts.
- **From the board**: press `?`, then `e`, to open the key editor. It lists every row with its
  current, default and pending keys. `a` adds a key, `c` a chord, `Enter` replaces the picked
  key, `x` removes it and `r` restores the row's defaults; each takes the next key you press
  (`Esc` cancels). Edits are staged and checked as you make them, a clash shows under its row,
  and `w` saves them all through `keybinding_set`'s checks. They apply when the board next starts.
- **By hand**: edit the same file. See [Changing keys](#changing-keys).

**Orchestrator start rules.** Set `START_RULE` in the epic editor or pass `start_rule` to `epic_update`. Both epic and board orchestrators can start only backlog tasks marked ready. Use `R` on a backlog task to set or clear its mark. A mark ends when the task leaves backlog, so a failed start needs a fresh mark.

- `may_mark_ready` is the default when switching on. The epic's orchestrator and the board orchestrator can set `ready: true` through `task_create` or `task_update` anywhere in the covered subtree. Use it for work the operator requested or the epic plan calls for.
- `marked_only` makes both orchestrators wait for the operator or a task agent to mark the task ready.

An epic orchestrator cannot set its own start rule. The board orchestrator can no longer mark standalone tasks or tasks outside a covering switch. It can start them once marked. Existing `marked_only` switches keep that rule. Old `everything` switches read as `may_mark_ready` without adding marks. Changing the rule leaves existing marks in place. Operator and task-agent starts still work without a mark.

**Editing a task's fields.** `e` on a task opens its fields in `$EDITOR` in a separate tmux window, one `--- SECTION ---` per editable field (`src/editor.rs`), `MODEL` and `CODE_MODE_OFF` (start the agent without Claude Code's Code Mode) included. Check it before building a new way to set a task field: a request to "toggle the model in the edit view" was already met by it. The detail panel (`i` or `Enter` by default) is read-only and does not show the model.

A Ctrl or Alt press matches only a row that lists the modified form (`Ctrl+D`), never
the bare key's row. See `docs/specs/keybindings.allium`.

### Changing keys

Every key in the table is a default. To change a key, give its row new keys in
`keybindings.json` in the data directory (`~/.local/share/dispatch/keybindings.json`
by default; `--data-dir` moves it; `src/keybindings/overrides.rs::KEY_OVERRIDE_FILE_NAME`).
Dispatch never creates the file itself; only `keybinding_set` and the board's key editor write it. With no file,
every row keeps its default keys.

The file is a JSON list with one entry per row:

```json
[
  {"namespace": "board.normal", "action": "navigate_row_last", "keys": ["O"]},
  {"namespace": "board.normal", "action": "select_all", "context": "on_column_select_all", "keys": ["Enter"]},
  {"namespace": "tmux.global", "action": "toggle_agent_tree", "keys": ["Prefix+t"]}
]
```

- `namespace` is a namespace name such as `board.normal`, `agent_diff` or
  `tmux.global`. A family name such as `board.confirm` is not one.
- `action` is the row's action id. `keybinding_search` lists the namespaces and
  action ids.
- `context` names the row when the action has more than one row in the namespace.
  Without it, the entry names the action's row with no context, or its only row; when
  the action has several rows and none is without a context, the entry is refused. Write
  the context's id (`on_epic_card`), which `keybinding_search` shows next to its words.
- `keys` replaces the row's whole key list. It may not be empty. To get a row's
  default back, delete its entry.

A key name is spelled one way, and case matters:

- One printable character: `j`, `G`, `?`. A capital letter is the shifted key: write
  `G`, never `Shift+G`.
- A named key: `Space`, `Enter`, `Esc`, `Tab`, `BackTab`, `Backspace`, `Delete`,
  `Insert`, `Up`, `Down`, `Left`, `Right`, `Home`, `End`, `PageUp`, `PageDown`,
  `F1` to `F12`.
- A modified key: `Ctrl+`, `Alt+` or `Ctrl+Alt+` before a character or a named key,
  with a letter in capitals: `Ctrl+D`, `Alt+Left`. `ctrl+d` is refused.
  `Ctrl+I`, `Ctrl+M` and `Ctrl+[` are refused too: a terminal sends Tab, Enter
  and Esc for them.
- A chord: two characters pressed one after the other, such as `gg`. Its first
  character cannot also be a key of its own in that namespace.
- In `tmux.global` only: `Prefix+` and one key (`Prefix+e`, `Prefix+Ctrl+T`), one
  key per row. Nowhere else takes `Prefix+`.

The six namespaces where you type text (text fields, search, filter search and the
repo path, base branch and quick dispatch pickers) refuse characters, `Space` and
chords: there those are typed text. Use a named key or a `Ctrl`/`Alt` key. No entry
can change an "any other key" row, or list that key.

**A bad file never locks you out.** Each entry is checked on its own. A refused entry
leaves its row on its default keys, and the other entries still apply. A file that is
not a JSON list, or cannot be read, is refused whole. Two entries for one row are both
refused. An entry whose keys would make two rows answer one key at the same place is
refused; if the other row has an entry too, that one is refused as well. The check runs over the whole file, so
two entries that swap two rows' keys both apply.

When the board starts, it shows what it refused in an error popup. Any key closes it.
The popup lists the first three errors, and each says what to write instead.
`app.log` holds every error, from the board and from the panes.

**Changes apply at restart.** Nothing watches the file. The board reads it when it
starts, so run `dispatch tui` again to use new keys. The agent-tree and diff panes read
it each time they open, so a pane opened after the change already uses the new keys.
The board binds the `tmux.global` keys when it starts. If tmux refuses a key the file
gives, the board binds the row's default key instead and shows an error.

The `?` overlay and `keybinding_search` show your keys. `keybinding_search` also
shows a changed row's default keys, any change that waits for a restart, and the
errors of the board's last load.

### Agent-tree companion pane

Pressed inside the pane itself (no tmux prefix) while it has tmux focus. The pane is
its own process — its keys never reach the board TUI, and all of them act on the
pane's own view only. The keys are the `agent_tree.tree`, `agent_tree.commits` and
`agent_tree.agents` rows of the table. The pane has two views. The browse view shows the file tree above the
**Commits** section; Tab or Shift+Tab moves the keys between them. `s` flips to the **Agents**
list and back. Space opens a file's diff, and `v` opens the file in `$VISUAL`/`$EDITOR`, in a
pane across the bottom of the window. One file is open at a time: opening another file
replaces what that pane shows, the editor included (unsaved edits in it are lost), and
moves focus to it. Space on the file whose diff is open closes it.

By default the tree and the diff pane show your agent's **whole branch**: the working
tree against the fork point from the base branch, so committed, staged and unstaged
work together, plus untracked files (shown as added, without counts). The **Commits**
section lists two fixed rows, `whole branch` and `unstaged work`, and under them the
agent's own commits since that fork point (newest 50). Space or Enter on a row selects
it as what the tree and the diff pane show, and the selected row carries a `●` marker.
`unstaged work` is the working tree against the index; a selected commit is shown
against its first parent. The tree's title adds `unstaged` or the commit's short id. If
the branch drops the selected commit, the pane falls back to the whole branch. The
whole branch stays empty until the first commits read has found the fork point.

The tree's cursor is always on a row: it starts on the first one, and moves back there
when its row goes away.

The **Agents** section lists every task with an agent, grouped by epic, as
`<dot> <agent name> <title>`: `●` for an agent with a live window, `○` for a detached
one. Space jumps to an attached agent and resumes a detached one. The row of the
session you are in, a task's or an orchestrator's, is dimmed and Space does nothing on
it. Tab or Shift+Tab flips the list between every agent and the running (attached) ones alone; the border reads `Agents [running]` while it is narrowed.

Each row also carries `+N -M` line counts. A directory shows the sum over the changed
files beneath it, so a collapsed directory says how much is inside. A file git could
not count — one that is untracked, or binary — shows no counts rather than `+0 -0`,
which would read as "nothing changed in there".

### Agent-tree diff pane

Splits across the bottom of the window when you open a diff, and takes focus. It
closes when you close the diff, and the tree's global toggle takes it away too. Move
back to the tree with tmux's own pane navigation (`Prefix+↑`/`Prefix+↓`). Its keys are
the `agent_diff` rows of the table.

It shows the open file's diff. Lines wider than the pane are cut at its edge rather
than wrapped. Nothing here can open or close a file: the open set is
decided in the tree and only in the tree.

The diff pane follows the tree's selected source. An untracked file is shown whole, as
additions. Two things show a one-line stand-in instead of contents, and each is a fact
about the file: git reports it binary, or its diff is over 1 MB.

The cursor position, the manual expansions and the open diff all live in that
process, so none of them survives closing and reopening the pane. Use `Prefix+e` (by default) to
toggle it (the `tmux.global` rows of the table, which an override can move).

When something fails — tmux refuses the split, or git cannot answer — the reason
appears in the pane's bottom border until the next keypress, the whole border turns
red, and it is logged to `app.log`. Your open files are left alone by a failure: what
failed is showing them, and the next toggle retries.

## How Dispatch Works

Press `Space` on a Backlog task:

1. Creates a git worktree at `<repo>/.worktrees/<id>-<slug>`
2. Opens a new tmux window in your current session
3. Launches `claude` with the task description and completion instructions (the MCP server is already wired up via `~/.claude.json` by `dispatch tui`'s startup configuration check)

The agent reports progress via the MCP server running on `localhost:3142`. When it finishes, it moves the task to Review. Closing a tmux window does **not** delete the worktree — press `Space` again on a Running task to resume (or, if the window is still alive, `Space` jumps to it).

## Running & Debugging Locally

```bash
cargo run -- tui                                  # brings up (or adopts) the managed local store on 127.0.0.1:3000 — YOUR REAL ONE
cargo run -- --data-dir /tmp/scratch --spacetime-server http://127.0.0.1:3099 tui --port 8899
                                                  # throwaway store, DB and port — never point a dev run at your real ones
RUST_LOG=dispatch_tui=debug cargo run -- tui      # then tail the log file (see below)
```

- **A dev run must name a throwaway store.** With no `--spacetime-server` /
  `DISPATCH_SPACETIME_SERVER`, `dispatch tui` runs the *managed* store
  (`docs/specs/startup.allium`: `BringUpTheManagedStoreOnceTheHostFileIsRead`):
  it adopts whatever store already answers on `127.0.0.1:3000` — your real one
  — or starts one there, publishes this build's embedded module to it if the
  store's differs, and **stops it when the board exits, whoever started it**.
  A named store is never managed, so a dev run points at a throwaway one it
  stands up itself:
  `spacetime start --listen-addr 127.0.0.1:3099 &` then
  `spacetime publish -p spacetime/module -s http://127.0.0.1:3099 --yes dispatch`.
  The board aborts before drawing if the store cannot be reached.
- **The managed store's files.** Its data lives in `spacetime/` beside the
  default database (`$XDG_DATA_HOME/dispatch/spacetime`, fixed — a throwaway
  `--data-dir` does not move it), with the recorded hash of the published module
  (`managed-module.sha256`) in that same directory so every board on the store
  sees the same record. Its stdout and stderr go to `managed-store.log` next to
  `app.log`. It is started with `spacetime start --listen-addr=127.0.0.1:3000
  --non-interactive` in its own process group (so closing the pane does not
  signal it) and stopped with SIGTERM to the pid this board spawned, or to the
  listener on port 3000 (`ss`, then `lsof`) for one it adopted.
- **The embedded module.** `src/spacetime/module.wasm` is `spacetime/module`
  built and committed, and embedded with `include_bytes!`. After changing the
  module run `./scripts/build-managed-module.sh` and commit the result; the
  pre-push hook, CI and `cargo test` fail on a module whose source hash no
  longer matches `src/spacetime/module.wasm.source-hash` (a wasm build is not
  byte-reproducible across machines, so the stamp hashes the source, not the
  binary).

- **Never dispatch from a dev or demo board.** Its agents still report to the operator's real board: each agent's MCP config is copied from the `dispatch` entry in the user's Claude Code config, whatever store and port the dev board uses. The plugin hooks also post to the default board port. To stage agent state on a demo board, send the `dispatch hook` and `hook-subagent` events by hand with the demo board's `--port`. A task's worktree, tmux window and host can only be set by SQL against the demo store, and that SQL rejects `IN` lists, so use `OR`.
- **A tmux server must already be running.** `dispatch tui` drives tmux for every
  window/pane operation and does no preflight — start a session (or run the TUI
  from inside one) before launching it.
- **Where the live data is**: in the SpacetimeDB store. The board's tasks and epics are served by the store at `DISPATCH_SPACETIME_SERVER` (the managed store, which the operator's board runs, listens on `127.0.0.1:3000`, database `dispatch` — `ss -ltnp | grep spacetime` shows the real port; a board on a named store records its address in `<data_dir>/store-server`, and there is no such file with the managed store; the managed store's files are in `~/.local/share/dispatch/spacetime/`). A `tasks.db` left over from before the move is never opened, read or migrated (`storage.allium: NoSqlite`). Query the store through the MCP tools (`task_search`) or `spacetime sql`.
- **What SQLite still stores**: nothing. Dispatch links no SQLite since task #36865; the data directory's `tasks.db` is never opened. A handle with no store attached refuses every shared read and write with a "no shared store attached" error.
- **Data directory**: `$XDG_DATA_HOME/dispatch`, else `~/.local/share/dispatch/` (`default_data_dir()` in `src/lib.rs`). The default needs an absolute `$XDG_DATA_HOME` or `$HOME`; with neither, the commands that need it fail naming `$HOME` and the rest (`statusline`, hooks, `caller-headers`, `verify-feed`) never look. `--data-dir` / `DISPATCH_DATA_DIR` picks it; the old `--db` / `DISPATCH_DB` is gone. The directory holds `keybindings.json` when you have changed keys (see "Changing keys" under Key Bindings), `host.json` (this install's user identity and its credential; mode 0600, written whole by rename; a board launch drops the `host_id` and `label` an older install wrote there), `app.log`, `hooks.log` (one line each time a plugin hook found no task id, so an agent that stopped reporting leaves a trace; at 256 KiB it moves to `hooks.log.1`, replacing the older one; an agent window's hooks write it in the board's data directory, `DISPATCH_BOARD_DATA_DIR`), the `store-server` record and the `store-identity` pin. The pin holds the identity of the store database the last board connected to; a launch whose store holds a different database stops before connecting, naming both, and `dispatch tui --accept-store-switch` lets one launch through and re-pins (`startup.allium: AbortWhenTheStoreIsNotTheOneThisInstallUses`, task #28710). Both `http://` and `https://` stores are checked (TLS uses the bundled web roots); a store that cannot be asked, such as one behind a certificate only the OS trusts, connects unchecked with a warning in `app.log`. A board launch with no `host.json` is a first run and creates an empty one, which the first connection fills; one that exists but cannot be read or parsed is never overwritten, and the launch aborts naming it. One-shot commands (`repo`, `plan`, `prune-repo-paths`, the agent-tree panes) only read it and fail with "run `dispatch tui` once" when it is missing. To forget this install's identity, `dispatch uninstall --purge` (or delete `host.json`): the next launch creates a new one, and the store hands out a new user identity on its first connection.
- **Logs do not go to stderr.** `cmd_tui` installs a `tracing_subscriber` that appends to `app.log` **next to the database file** (`init_app_log_subscriber` in `src/main.rs`), because stderr belongs to the TUI. Watch it with `tail -f ~/.local/share/dispatch/app.log`. The floor is `INFO`; `RUST_LOG` (crate name `dispatch_tui`) raises it.
- **MCP port**: `DEFAULT_PORT = 3142` (`src/lib.rs`), override with `--port` on `tui`/`setup` or `DISPATCH_PORT`.
- **Exercising MCP by hand**: see `docs/mcp.md`. Identity comes from headers, and **exactly one** of the two must be set (`src/mcp/middleware.rs::extract_caller_identity`, applied by the `src/mcp/middleware.rs` middleware). A bare `curl` sends neither, so it resolves to `IdentityError::Missing` and any handler that requires authorization rejects it. Send `-H 'X-Caller-Session-Id: <session-uuid>'` from a dispatched agent or orchestrator, or `-H 'X-Caller-Kind: session'` to act as the human session; sending both is a `Conflict`.

## Task and session IDs

A task or epic has one permanent UUIDv7. A dispatched conversation has a separate session UUIDv7. Agent names label cards; cards show no UUID. Where the board shows a short suffix, it lengthens the final eight hex digits when suffixes collide. Copy the full lowercase hyphenated UUID from details for CLI and MCP operations. Names, numbers and abbreviations cannot address a task or session.

For numeric databases, follow the [offline upgrade and rollback procedure](uuid-cutover.md).

## CLI Usage

Every subcommand `dispatch` defines (`Commands` in `src/main.rs`). Most exist for
hooks and agents rather than for humans.

```bash
# Board
dispatch tui [--port <port>]                     # start the TUI (starts or attaches a `dispatch` tmux session, then offers to update stale config)
dispatch tui --accept-store-switch               # start once on a store whose database differs from the pinned one, and re-pin

# Tasks — the only task subcommand; creating, listing and updating are MCP-only
dispatch plan <id> <plan-path>                   # attach a plan file to an existing task

# Remove the Claude Code integration (installing it is part of `dispatch tui`)
dispatch uninstall [-y] [--purge]                # --purge also forgets host.json and deletes app.log (never touches tasks.db)

# Claude Code hook receivers (wired by `dispatch tui`'s config check; not meant to be run by hand).
# Each posts its event to the running board and opens no database of its own; with no board
# reachable on --port the event is dropped and the command fails. See `HookDelivery` in
# docs/specs/agent-health.allium.
dispatch hook <id> <kind> [--kind <notification-kind>] [--port <port>]
    [--shells N] [--workflows N] [--monitors N] [--mcp-tasks N]   # stop only: the payload's background work, which keeps the task running (HookStop)
dispatch hook-subagent <id> <start|stop|clear> [--agent-id <id>] [--session-id <id>] [--port <port>]
dispatch hook-peer-message <id> --target <session> --body <text> [--port <port>]
dispatch hook-orchestrator <name> stop [--port <port>]   # an epic orchestrator's Stop: its completed turn (OrchestratorHooks)
dispatch pr-gate <id> [--port <port>]            # PreToolUse gate on the first PR-creation attempt.
                                                 # Also posts to the board; unlike the three above it
                                                 # fails OPEN when no board answers — it never blocks
                                                 # the tool call because a board is down.
dispatch caller-headers                          # headersHelper: always emits X-Caller-Kind: session

# Agent-tree companion pane
dispatch agent-tree <task-id>                    # standalone file-tree renderer for one agent
dispatch agent-diff <task-id>                    # the diff pane below it; split by the tree, not by hand
dispatch epic-pane <epic-id>                     # the side pane in an orchestrator's window (Agents and Decisions)
dispatch board-pane                              # the side pane in the board orchestrator's window (the epic orchestrators and the inbox)
dispatch toggle-agent-tree-pane <window>         # bound to a tmux key; not for manual use

# statusLine decorator (wired into ~/.claude/dispatch-statusline.json by
# `dispatch tui`'s config check) — records rate-limit windows, then chains to the
# previous statusLine command
dispatch statusline --snapshot <path> [--chain <command>]

# Feeds
dispatch verify-feed '<command>'                 # run a feed command and validate its JSON

# Per-repo settings
dispatch repo set-verify <path> <command>        # set the repo's verify command
dispatch repo clear-verify <path>                # clear it; refuses a path that is not saved
dispatch repo set-wrap-up <path> <rebase|pr|done>   # default wrap-up mode for new tasks in the repo
dispatch repo clear-wrap-up <path>               # clear it; refuses a path that is not saved
dispatch repo list                               # known repo paths + their verify commands and wrap-up defaults
dispatch prune-repo-paths                        # forget every saved repo path that no longer exists on this disk
dispatch learning-reflection <on|off>            # the learning_record nudge on PR-finalising task_update

# Shared store (see "SpacetimeDB" below)
dispatch spacetime dump-server [--out <file>]    # snapshot a server's shared tables
dispatch spacetime restore <file>                # write a snapshot into a server
dispatch store import --from <store-or-folder>   # bring an old hand-started store's rows into the managed one
```

Tasks are created and mutated via the MCP tools (`task_create`,
`task_update`) — there is no CLI subcommand for creating, listing or
updating a task.

## Configuration

| Flag | Env Var | Default |
|------|---------|---------|
| `--data-dir` | `DISPATCH_DATA_DIR` | `~/.local/share/dispatch` — the data directory (`host.json`, `app.log`, store records, `keybindings.json`) |
| `--port` | `DISPATCH_PORT` | `3142` |
| `--spacetime-server` | `DISPATCH_SPACETIME_SERVER` | none — `dispatch tui` runs its own managed store on `127.0.0.1:3000` |

`DISPATCH_SPACETIME_SERVER` names the SpacetimeDB store the board lives in,
e.g. `http://team-store:3000`. Every task, epic, setting, learning and usage
event is a row in that store, and the local database holds only this install's
identity (task #4916). **Naming none is fine** (task #12296): `dispatch tui`
then runs dispatch's own store on `127.0.0.1:3000` — needs the `spacetime` CLI
on `PATH`, and aborts with an install hint without it. A named store is used
exactly as it is and never started, published to or stopped, even when it is
the managed address spelled out; that is how a team, or a dev run, opts out.
The other subcommands that read or write shared rows — `repo`,
`prune-repo-paths` and `plan` — never manage anything. They find the store in
this order: the flag, the environment variable, `DISPATCH_BOARD_STORE` (set inside the board's tmux session), the address a board on the same
`--data-dir` recorded in the `store-server` file beside it (written once a *named*
store answers, removed when the board exits), then `http://127.0.0.1:3000`,
where a running board keeps its managed store. The agent-tree and diff panes
open no store at all: they ask the running board on `--port` / `DISPATCH_PORT`
for the task and the live agents.

**The board waits for the store at startup.** It connects, settles the user
identity and receives its initial rows before drawing, and aborts with the
connection's reason if that first attempt fails
(`docs/specs/startup.allium: AbortWhenTheStoreCannotBeReached`). Once drawn, a
dropped connection is an ordinary outage: the board draws no cards, says why,
refuses changes, and reconnects with backoff — no fallback to disk, for the
reasons `docs/specs/sync.allium` gives.

**The board passes the address on.** At startup it sets
`DISPATCH_BOARD_STORE` (the store it is on, managed or named) and `DISPATCH_PORT` in its tmux
session's environment, so the agent windows and panes it opens — and any `dispatch` command an agent runs there —
reach the same store without being told. `DISPATCH_BOARD_STORE` is the board's
and `DISPATCH_SPACETIME_SERVER` is the operator's: subcommands read both,
`dispatch tui` reads only the operator's, so a restarted board never
inherits its predecessor's store (task #28729).

**Agent builds share one memory cap.** Every agent window gets
`CARGO_BUILD_JOBS=8`, or the board's own `CARGO_BUILD_JOBS` when it has one. On
a machine with a systemd user manager, each agent's `claude` also runs in its own
scope inside `dispatch-agents.slice`. That slice gets `MemoryHigh=80%`,
`MemoryMax=85%` and `MemorySwapMax=2G` when it has no `MemoryMax` yet. At the cap
the kernel kills the largest process in the slice (usually a linker), and the
agent sees one failed build. To pick another cap, set it yourself; dispatch keeps
any cap that is already set:
`systemctl --user set-property dispatch-agents.slice MemoryMax=40G`. Check usage
with `systemctl --user status dispatch-agents.slice`. Why, and what happens
without systemd: `docs/specs/dispatch.allium` (`AgentBuildsRunFewerParallelJobs`,
`AgentsShareOneMemoryCap`, `SccacheServerStartsOutsideTheCap`).

It is a flag or environment variable rather than a setting because which store
a board uses is a property of how it was launched: the address has to be known
before anything can be read from the store. It is read at the entry point and
threaded down like `--data-dir` and `--port`.

## Timing Constants

Codex approval polling allows up to 15 seconds from the first poll of each window launch for the harness record and thread to appear. The first successful status read ends this grace period. See `src/runtime/codex_approvals.rs::STARTUP_GRACE`.

- **Tick interval** (2s): `TICK_INTERVAL` in `src/runtime/mod.rs` — captures tmux output, checks staleness.
- **DB refresh** (event-driven + 10s fallback): `dirty_since_refresh` / `ticks_since_last_refresh` on `App` — `RefreshFromDb` emitted only when a `Persist`/`BatchPatchSubStatus` write has occurred since the last refresh, or every 5 ticks (10 s) as a fallback catch-all.
- **Status TTL** (5s): `STATUS_MESSAGE_TTL` in `src/tui/mod.rs` — transient status bar messages auto-clear.
- **PR poll** (30s): `PR_POLL_INTERVAL` in `src/tui/mod.rs` — polls PR status for tasks in review.
- **Message flash** (30s): `MESSAGE_FLASH_TTL` in `src/tui/mod.rs` — how long a task's card keeps flashing after it sends or receives a native cross-session message (task #4098; warm fill, plus a direction glyph — envelope for received, outgoing arrow for sent, both if it did both). The border is the resting neutral, never hued. Read by *both* `tick_message_flash` (the sweep, `src/tui/update/agent.rs`, which sweeps `AgentTracking::message_flash`/`message_flash_sent`) and the card renderer; they must share it or the map and the screen diverge. See "Message flash" in `docs/specs/board-visuals.allium`.
- **Default feed interval** (60s): `DEFAULT_FEED_INTERVAL` in `src/feed/mod.rs` — cadence for a feed epic with no explicit `feed_interval_secs`. Mirrors `config.default_feed_interval` in `docs/specs/core.allium`. Must never fall below the floor below; `the_default_interval_clears_the_floor` asserts it.
- **Minimum feed interval** (60s): `MIN_FEED_INTERVAL_SECS` in `src/models/interval.rs` — the floor under every feed cadence, enforced once in the service (`validate_feed_interval`) and again as a read-side refusal in `FeedRunner`. Mirrors `config.min_feed_interval`; see "Interval literals" in `docs/specs/core.allium` for why it is not in the interval grammar.
- **Schedule refire** (30s): `SCHEDULE_REFIRE_AFTER` in `src/tui/mod.rs` — how long the board waits after asking to dispatch a due scheduled task before it may ask again (`docs/specs/schedules.allium`: `FireDueTask`). Covers the round trip that moves the task out of backlog; a task still due after it (a refused request, a repo missing on this machine) is tried again.
- **gg-chord timeout** (150ms): `GG_CHORD_TIMEOUT` in `src/tui/mod.rs` — double-tap window for the `gg` jump-to-top keybinding.
- **Quit split-restore wait** (2s): `QUIT_RESTORE_TIMEOUT` in `src/runtime/mod.rs` — how long shutdown waits for the split-pane restore a quit issued before abandoning it and logging a warning. Mirrors `config.quit_restore_timeout` in `docs/specs/split-pane.allium`. The wait runs before `teardown_tmux_for_tui`, so the board's own tmux tidying cannot interleave with a break-pane moving a live agent.
- **Dispatch request timeout** (60s): `DISPATCH_REQUEST_TIMEOUT` in `src/models/dispatch_request.rs` mirrors the module's `config.dispatch_request_timeout` (`docs/specs/store-split.allium`). The deadline a host enforces is the one stored on the request row (`DeadlineRunner` bounds every provisioning subprocess by the time left to it); the module's backstop fails a row still open 10s later. The board's copy is read only by `UnprovisionedIndicator`'s claim-stamp fallback. There is no board-side timeout.
- **Session request timeouts** (120s rebase, 30s teardown): `WRAP_UP_REBASE_TIMEOUT` and `EXIT_SESSION_TEARDOWN_TIMEOUT` in `src/dispatch/request_observers.rs` mirror the module's `config.wrap_up_rebase_timeout` and `config.exit_session_teardown_timeout` (`docs/specs/store-split.allium`, W7). As for dispatch, the deadline a host enforces is the one stored on the request row (`DeadlineRunner` bounds every git or tmux subprocess of a rebase or teardown by the time left to it, and `TaskService::serve_session_request` reports `deadline passed`); the module's backstop fails a row still open 10s later (`timed out`). The `session_wrap-up` tool waits at most the two together: `WRAP_UP_WAIT_CAP` (130s) in `src/mcp/mod.rs`. The board's copies are read only by those two.
- **Orchestrator inbox write** (5s): `WRITE_TIMEOUT` in `src/claude_inbox.rs` — how long a wake's write to the orchestrator's inbox socket may block before it counts as failed (`WakeGoesToTheInbox` in `docs/specs/agent-health.allium`).
- **Orchestrator inbox answer wait** (1s): `ANSWER_WAIT` in `src/claude_inbox.rs` — how long a wake listens, after its line, for the session to answer that it held or dropped the message. Claude Code closes the connection at once for a message it delivers; a session that keeps it open past this wait gave no answer, and the board treats the wake as held (`WakeTheOrchestrator`).
- **Held wake retry wait** (5 min): `held_wake_retry_wait` in `src/runtime/orchestrator_wake.rs` mirrors `config.held_wake_retry_wait` in `docs/specs/agent-health.allium` — while the orchestrator's session holds a wake line and the line stays the same, the board sends it again only once this has passed since the held send (`WakeTheOrchestrator`).
- **Board triage wait** (10 min): `BOARD_TRIAGE_WAIT` in `src/models/board_orchestrator.rs` mirrors `config.board_triage_wait` in `docs/specs/board-orchestrator.allium`. An item of an epic that the board orchestrator has neither answered nor passed on this long after its raise notifies the operator (`TriageWaitRunsOut`); the board reads the raise time from the store, so a restart does not restart the wait.
- **Epic orchestrator visit** (5 min) starts with `O` or Space on the orchestrator card. The session stays awake while you are in its window or the epic has open work or waiting items. After you leave, five quiet minutes let it rest. Returning or completing a turn resets the timer. Rest leaves the epic’s switch on. The timer belongs to the running board (`src/runtime/orchestrator_runner.rs::VISIT_IDLE`, `config.orchestrator_visit_idle` in `docs/specs/orchestrators.allium`).
- **Orchestrator ping wait and review reminder** (10 min, 24 h): `ping_wait` and `review_reminder_after` in `src/runtime/orchestrator_wake.rs` mirror `config.orchestrator_ping_wait` and `config.orchestrator_review_reminder_after` in `docs/specs/orchestrators.allium`. Both run from the store's log entries (a `stale` trouble entry, a `review` entry), so a board restart does not restart them. The ping wait also bounds how long the board keeps a finished epic's orchestrator window open for its closing summary.

## Feeds

A **feed epic** is an epic with a `feed_command`: dispatch polls the command on
an interval, parses its stdout as a JSON array of feed items, and upserts each
as a task under the epic. The feed is the source of truth — a task whose
`external_id` is absent from the latest emission is removed while it is still in
Backlog. A task someone worked on (Running, Review or Done) is kept and moved to
Done instead, and goes back to Backlog if its item returns, such as a review
requested again (`KeepWorkedOnFeedTask` in `docs/specs/feeds.allium`). Manual
tasks, which have no `external_id`, are never touched. Moving a feed task to
Done never closes its PR. Per-epic poll cadence is
`feed_interval_secs`, falling back to the default feed interval (60s) when unset.

**The cadence has a floor of 60 seconds.** A feed command is a shell command on
a timer, so anything faster is a busy loop against your own machine. Every write
path enforces it — the MCP tools, epic creation, and the editor's
`FEED_INTERVAL_SECS` section — and a value below it is rejected with an error
naming the field. The runner also refuses to poll an epic whose stored cadence
is below the floor, warning on each tick rather than quietly clamping. See
"Interval literals" in `docs/specs/core.allium` for why the floor lives in the
service and not in the interval grammar.

The store records who last set a feed command (`feed_command_set_by`, stamped
with the caller, never client-named). Nothing compares it: dispatch assumes one
user (`docs/adr/0007-one-database-one-user-one-machine.md`). See
`FeedCommandAuthority` in `docs/specs/feeds.allium`.

Generic feeds come in two flavours, both upstream-agnostic: **flat** (one task
per item under the epic) and **group_by_repo** (items bucketed into per-repo
sub-epics). Author your own script, point an epic's `feed_command` at it, and
debug it with `dispatch verify-feed '<command>'` before wiring it on.

#### Append-only feeds

By default a feed **mirrors** its source: a task whose item is missing from the
latest emission is deleted, and its worktree torn down. That is right for open
PRs and open CVEs, which stay emitted until they close.

It is wrong for a source that emits **events** — a log scan, say. A log record
happens once and is never retracted, so absence from the next emission means
nothing, and a mirroring epic would delete the card on the very next poll after
creating it. Set `feed_append_only` on such an epic and the removal pass never
runs for it:

```
epic_update(epic_id: <id>, feed_append_only: true)
```

Close such a card by completing it and then **deleting** it (there is no
archived state to close it into instead). The delete writes a retired-feed-item
record keyed on this epic and external id, so a later poll matching that id
creates nothing — deletion is permanent suppression here, the same record a
mirroring feed's own removal pass would have written. Leaving the task in
Done instead of deleting it keeps the row and its external id: the next poll
still matches it and re-applies the item's fields, bumping `updated_at`, for as
long as the source keeps emitting the id.

The flag is not retroactive either way. Turning it off makes the next cycle a
mirroring one, which will remove every accumulated task the current emission
does not name. See `AppendOnlyFeed` in `docs/specs/feeds.allium`.

`scripts/fetch-log-warnings.sh` is the shipped example: it scans a
tracing-formatted log and emits one card per **distinct** WARN/ERROR record,
fingerprinted by module target plus the static head of the message. On a
210k-line log that is 37 cards rather than 106k. Each card defaults to
`wrap_up_mode: "rebase"`.

Like the other templates it ships **inert**, and the startup configuration update installs it
and its `log-warnings.conf` into `<data_dir>/scripts/` (see "Shipped feed
scripts" below). Edit the INSTALLED conf, never the tracked one — setting
`LOG_FILE` and `REPO_URL` in `scripts/log-warnings.conf` would leave a
permanent local diff on a tracked file. Point the epic's `feed_command` at the
installed script's absolute path. The script sources its conf from its own
directory, so the pair travels together.

**Triage when every card is done.** The signal is then which records still fire
after their card closed. Run the epic's feed command by hand: it prints JSON to
stdout and is safe to run. Each item's description starts `N occurrence(s),
first X, last Y.`; sort the items by that last timestamp. Then count the full
WARN and ERROR lines in `app.log` for the last few days, because a catch-all
message head can hide distinct causes behind one closed card (a GitHub search
rate limit once hid behind the generic feed stderr warning).

### Shipped feed scripts

When `dispatch tui` finds its configuration out of date and you accept the
update, the `feed scripts` artefact writes two classes of file into
`<data_dir>/scripts/`, with deliberately opposite rules
(`docs/specs/feeds.allium`, InstallShippedFeedScripts).

**Scripts** — `fetch-dependabot.sh`, `fetch-reviews.sh`, `fetch-cve.sh`,
`fetch-security.sh`, `fetch-log-warnings.sh` — are dispatch-owned. They ship
with empty placeholders, so a copy on disk is expected to stay byte-identical
to what dispatch shipped. Dispatch records a SHA-256 of each script it writes —
or finds already identical, which is how a deployment predating the manifest
heals itself — in `<data_dir>/scripts/.install-manifest.json`. On the next
update:

- A script that still matches its recorded digest is **updated silently** when a
  newer version ships. This is how a fix in this repo reaches a running
  deployment.
- A script that matches neither the shipped content nor its recorded digest has
  **unknown provenance** — you edited it, or it predates the manifest. Dispatch
  asks before overwriting, defaulting to **No**, and copies the current file to
  `<name>.bak` before it writes. A launch with nobody to answer never asks and
  never overwrites such a file.
- If you answer **No**, the refusal is recorded in
  `<data_dir>/scripts/.declined-overwrites.json` against the digests of your
  copy and of the shipped one. While both still match, the script is not
  reported as out of date and you are not asked again. A further edit, or a
  release that ships a different version, brings the question back.

**Config files** — `repos.conf`, `bots.conf`, `org.conf`, `teams.conf`,
`log-warnings.conf` — are yours. Dispatch creates them if they are missing and
never touches them again. There is no flag or prompt that overwrites one. They
are the entire edit surface: put your repos, orgs, teams, bot logins and log
paths here rather than in the scripts. `teams.conf` is the only source of Team
Reviews: it lists the `<org>/<team-slug>` teams whose review requests you want
there.

A missing or corrupt manifest (or refusal record) is treated as empty and
never fails the update. Only
scripts that DIFFER fall back to asking: a missing script is still installed and
an identical one is still adopted.

### Managed review & CVE feeds

Two feeds are **managed** by dispatch rather than hand-wired. Instead of
maintaining one epic per review bucket, you configure **two scripts** and
dispatch provisions and reconciles the epic tree for you:

- **Reviews script** (`reviews_feed_command`) — emits **one** deduped list of
  every open PR you're involved with (see the signal vocabulary below). The
  command lives on a managed **`PR Reviews`** parent epic. Dispatch routes that
  single emission into three sub-epics by each PR's signals:
  **My Reviews**, **Team Reviews**, and **Bots**. A PR that changes bucket
  (e.g. you start reviewing a team-requested PR) is **moved**, preserving its
  status, worktree and agent session — it is not deleted and recreated. A PR
  leaves the board only when it is **merged or closed**.
- **CVE script** (`cve_feed_command`) — emits security/CVE advisories onto a
  managed **`CVE`** epic. Advisories are not PRs, so the CVE feed stays a
  separate epic with the ordinary flat upsert. The shipped `fetch-cve.sh`
  links each alert to an open PR that already fixes it (Dependabot's own
  security update, or a known dependency bot's PR naming the advisory or
  package): the card gets
  a `fix-pr` label and a `Fix PR:` line, and its agent reviews and merges that
  PR instead of writing a fix. See `docs/specs/feed-scripts.allium`.

Each script has an optional interval (`reviews_feed_interval_secs`,
`cve_feed_interval_secs`); unset falls back to the default feed interval. Both
are bound by the same 60s floor — provisioning copies them onto the managed
epics' `feed_interval_secs`, so they are not a separate kind of cadence.
Both scripts are installed into `<data_dir>/scripts/` by the startup configuration update (see
"Shipped feed scripts" above). They ship with empty repo/org placeholders and
read their real configuration from the `.conf` files beside them — edit those,
not the scripts.

**Bot logins live in one file, `scripts/bots.conf`.** `fetch-reviews.sh`'s
bot-author pass, `fetch-dependabot.sh` and `fetch-cve.sh` (to pick a fix PR) all
read its `BOT_AUTHORS` array, so a deployment spells its bots once. Use `gh`'s app form (`app/<slug>`); the slug is
deployment-specific, and a repo mid-migration carries PRs from more than one bot
at a time, so list every bot you want on the board. `fetch-dependabot.sh` runs
one `gh pr list` pass per entry (at most 100 PRs each, with a stderr warning at
the limit) and falls back to `app/kognic-renovate` when the array is absent or
empty, unless `RELEASE_BOT_AUTHORS` names that bot.

**Release bots go in `RELEASE_BOT_AUTHORS`, in the same file** (shipped empty;
`app/kognic-gha-release-bot` is the documented example). `fetch-reviews.sh`'s
bot-author pass queries both lists, and a PR authored by a release bot gets tag
`release-please`, never derived from the `[bot]` suffix. The agent for that tag
reads the changelog, checks live CI and approves and merges only on green CI;
a major bump or breaking-change entry stops it for the user. A bot on both lists
is a fatal configuration error in every reader (every overlap named on stderr,
non-zero exit, nothing emitted); `fetch-dependabot.sh` and `fetch-cve.sh` read
`RELEASE_BOT_AUTHORS` for that check alone.

**The app form is enforced, and a bad entry stops the script.** Every reader
validates every `BOT_AUTHORS` entry (`fetch-reviews.sh` also `RELEASE_BOT_AUTHORS`) against `^app/[A-Za-z0-9._-]+$` right after
sourcing `bots.conf`; anything else — `dependabot[bot]` is the natural wrong
guess — names itself on stderr and exits non-zero, emitting nothing. Unchecked,
it would be misread silently, and the symptom would be indistinguishable from
"this bot has no open PRs". A bot running under a plain user account is deliberately not
expressible. See the BotsConf contract in `docs/specs/feed-scripts.allium`.

**PRs you authored never appear** in any of the three review sub-epics. The
runtime drops every emitted item carrying the `author-me` signal before routing
it, so an own-authored PR already on the board is removed on the next poll. This
is enforced in dispatch, not in the script, precisely so it holds for a
`scripts/local/` copy you edited months ago.

**CI status shows as a card label** — `[ci:pass]` green, `[ci:fail]` red,
`[ci:pending]` yellow, and no label at all when the PR has no checks. A check the
base branch requires that never reported (a path filter the PR misses) makes it
`[ci:pending]`, not `[ci:pass]`, as GitHub shows it. This one
*does* come from the script (`fetch-reviews.sh` resolves it in a batched
`gh api graphql` call after dedup, plus one branch-protection read per repo
and base branch of the passing PRs), so a `scripts/local/` copy predating the
feature keeps working but shows no CI labels until you re-copy the template.

Managed epics are identified by **role**, not title: rename `My Reviews` to
`My PRs` and the rename survives every reconcile. There is no archived state
for a managed root to opt out into: if you **delete** it (with its subtree all
done), dispatch re-provisions it on the next run for as long as its command is
still configured. To actually opt out, clear the command via
`feed-config_set` instead of deleting the epic — a re-provisioned epic
also starts with no retired-feed-item records, so any still-open item you had
deleted reappears. The three review sub-epics carry **no** `feed_command` of
their own — only the parent is polled, and the parent's single emission fans
out to them.

> **Configuring the scripts.** The four settings are read **at TUI startup** to
> provision the managed tree, and are configured **only over MCP** — there is no
> in-app editor. Use the `feed-config_read` tool to read the
> settings and `feed-config_set` to write them (each field is optional but at
> least one is required: omit to leave unchanged, pass `null` to clear). It
> replies with the result. A write re-provisions the managed tree immediately,
> so no restart is needed. The read is read-only and the write idempotent, so
> each tool's hints are true.

### Migration: remove old hand-wired review/dependabot epics

The managed reviews feed **folds in** what hand-wired review and Dependabot
feeds used to do (bot-authored PRs now flow into the `Bots` sub-epic). The
generic feed mechanism is untouched, so your old epics keep working — which
means that **until you delete them, the same PR appears twice**: once in your
old review/Dependabot epic and once in the managed sub-epics.

When you enable the managed reviews feed, **delete your old hand-wired review
and Dependabot feed epics.** Dispatch does not auto-delete them (no data-loss
risk), so this cleanup is a manual, one-time step.

### Reviews signal vocabulary (for custom scripts)

If you write your own reviews script, attach a `signals` array to each PR item.
Routing into the My/Team/Bots buckets is done by dispatch from these signals
(first match wins, top to bottom):

| Signal | Emitted when | Routes to |
|--------|-------------|-----------|
| `reviewed` / `commented` (and **not** `author-me`) | you reviewed or commented on a PR that isn't yours | **My Reviews** (engagement wins, even over `author-bot`) |
| `author-bot` | the PR author login ends in `[bot]` (Renovate/Dependabot) | **Bots** |
| `direct-request` | `user-review-requested:@me` — you were asked directly | **My Reviews** |
| `team-request` | `team-review-requested:<org>/<team>` — a team listed in `teams.conf` was asked | **Team Reviews** |
| *(none of the above / empty)* | fallback | **My Reviews** (logged as a warning) |

`author-me` (the PR is yours) suppresses the engagement rule, so your own
commented-on PRs don't count as engagement. A PR matched by several GitHub
searches must appear **once** with its signals **merged** (union), not picked
arbitrarily — group by URL and union the arrays. Unrecognised signal strings
are dropped with a warning rather than failing the whole feed.

> **Known limitation — GitHub search lag.** GitHub's search API is eventually
> consistent: a just-reviewed PR can still match a review-request search for a
> poll cycle or two. Routing is correct once the signals settle, so a bucket
> move may lag the real-world action briefly. This is expected, not a bug.

## External Dependencies

Required on `PATH` at runtime, with **no startup preflight** — nothing checks
binary availability, so a missing binary surfaces as a failed shell command
mid-operation:

- **tmux** (`src/tmux.rs`) — every window/pane operation. Also a **test** dependency: the `tmux_*` integration targets need it (see `docs/testing.md`).
- **git** (`src/git.rs`, `src/dispatch/worktree.rs`, `src/dispatch/finish.rs`) — worktrees, rebase, branch detection.
- **gh** (`src/dispatch/mod.rs`, and the `scripts/fetch-*.sh` feed commands) — PR status and feed data. Network calls.
- **spacetime**, **ps**, and **ss** or **lsof** (`src/spacetime/managed_store.rs`) — when no store is named, the board starts the managed store with the `spacetime` CLI, and a start counts only once `ss` (or, where there is none, `lsof`) names the listener and `ps` places it in the started process's group. Without them the start fails and names the tools it tried. `kill` stops the store.
- **claude** — spawned inside the tmux window by `src/dispatch/agents.rs` as `claude --plugin-dir ~/.claude/plugins/local/dispatch --settings ~/.claude/dispatch-statusline.json …` (a task tagged `dependabot`, `release-please` or `pr-review` gets its tag's copy, `~/.claude/dispatch-<tag>.json`, instead). Both flags are always present and both are load-bearing: the plugin dir is installed by `dispatch tui`'s startup configuration check, and a **missing settings file aborts `claude` outright**, which is why that same check reports an absent settings file as drift and offers to rewrite it (generated by `src/setup/statusline.rs`; it is never `~/.claude/settings.json`).

Tasks and epic orchestrators using `gpt-6.3-astra` or `gpt-6.2-astra` require the following tools.

- **codex** and **codex-code-mode-host**, both on `PATH` (`src/dispatch/codex.rs`;
  `dispatch.allium: CodexAgentLaunch`). Install them together: either OpenAI's
  npm package (`npm i -g @openai/codex`) or, from an `openai/codex` GitHub
  release, both `codex-x86_64-unknown-linux-musl` and
  `codex-code-mode-host-x86_64-unknown-linux-musl`, renamed to `codex` and
  `codex-code-mode-host` in the same directory. With `codex` alone, Codex
  starts but every tool call fails with "tool host executable is missing":
  its default model runs tools in Code Mode, which needs the host. The release
  binaries are not a complete package: a bare `codex` refuses to start
  without `--no-daemon`. Dispatch's launches give each session a server of
  its own (`plugin/hooks/scripts/codex-session`; `dispatch.allium:
  CodexSessionServer`), so they work either way. Log in once with
  `codex login`. Dispatch passes the dispatch MCP server, the caller
  header, the skills plugin, the repository's trust and the approval level on each launch, so
  `~/.codex/config.toml` needs nothing from dispatch.

Optional: **gnome-session-inhibit** or **systemd-inhibit** (`src/keep_awake.rs`)
for the board's keep-awake toggle, `W` (`docs/specs/keep-awake.allium`). On
GNOME the first is preferred when installed; otherwise the second is used. If
the chosen one is missing, `W` shows a "Keep-awake failed" error and stays off.

POSIX-only. Embeddings/RAG (`src/embeddings.rs`) run **locally** — `fastembed`
does inference in-process, no API key, no per-call network I/O. The only network
activity is a one-time model download on first init.

The agent launchers read `claude`/`dispatch` from `ProcessRunner::agent_binaries`
(`src/process.rs`) rather than hardcoding them — see "One quoting layer per
launch site" in `docs/conventions.md` before touching a launch site.

That same generated settings file also enables Claude Code's sandbox mode for
every dispatched agent (`sandbox.enabled: true` plus a credential-directory
read-deny list — see `SandboxedAgentExecution` in `docs/specs/dispatch.allium`).
On Linux/WSL2 this needs `bubblewrap` and `socat` on `PATH`
(`sudo dnf install bubblewrap socat` on Fedora); if either is missing, Claude
Code warns and falls back to running unsandboxed rather than failing to start.

## SpacetimeDB

The escape hatch for the shared store: dump a server, restore a snapshot onto
one. Spec: `docs/specs/spacetime-seed.allium`.
Nothing here is on the board's path — `spacetime` is a dependency of these
subcommands only, in the way `gh` is a dependency of PR polling.

```sh
dispatch spacetime dump-server --out server.json  # the server → a snapshot
dispatch spacetime restore server.json            # a snapshot → the server
```

`dispatch spacetime dump` and `dispatch spacetime seed` (a board's SQLite file
into a store) were removed with task #16755: no command opens a SQLite
database any more. A board that only ever ran on SQLite and was never seeded
cannot be moved in by this version; use an older release for that one-time
step.

`restore` takes `--database` (default `dispatch`, the same name
`sync::SHARED_DATABASE_NAME` fixes for the board's own connection) and
`--server` (default: whatever the `spacetime` CLI is configured for). It refuses before writing
anything if the snapshot's format version, column sets or table list does not
match, so a refusal means the server is untouched.

**The schema check compares columns, not a version number.** Each extract in the
snapshot carries the names of its columns, and a restore compares them, per
table and as sets, against the columns the server reports. Both sides derive the
answer instead of remembering it, so nothing can go stale — and a column added
or renamed within one version is caught, which an integer could not catch. Order
does not matter: a restore writes rows by column name. See
`docs/specs/spacetime-seed.allium`, `RefuseMismatchedSchema`.

A snapshot at format version 1 is refused as `format_unsupported`. It predates
the columns and so cannot be checked at all.

The module lives in `spacetime/module/`, outside the cargo workspace — see its
README. `SCHEMA_VERSION` there **no longer gates a restore**; it is a provenance
marker stamped into the database, kept only because dropping a SpacetimeDB table
is not automigratable. `MODULE_SCHEMA_VERSION` beside it is the module's own
shape, which parted company with the SQLite number in Phase 1.

### Moving an old store into the managed one

Before the managed local store, a board ran against a store the operator
started by hand (`spacetime start --data-dir ~/.local/share/spacetime/data`).
A bare `dispatch tui` now runs its own store over `~/.local/share/dispatch/spacetime`
and shows an empty board. `store import` brings the old rows across:

```sh
dispatch store import --from http://127.0.0.1:3001           # a running old store
dispatch store import --from ~/.local/share/spacetime/data   # or its folder, with no store running over it
```

With no `--spacetime-server`, it starts (or adopts) the managed store, publishes
the embedded module, writes, and stops the store again, so the next
`dispatch tui` starts it as usual. Naming a store with `--spacetime-server`
writes there and never stops it. Spec: `docs/specs/spacetime-seed.allium`
(`ImportOldStore`), `docs/specs/startup.allium` (`ImportBringsUpTheManagedStore`).

- **Read-only on the source.** A server is only read. A folder is copied to a
  scratch directory, a store is run over the copy on a free port, read, and
  stopped; the folder itself is never opened by a store. A folder a running
  store holds is refused, because copying a live commit log can capture it
  half-written. Name that store's address instead.
- **Add-only, so safe to re-run.** A row whose key is already in the target
  stays as the target has it; a repo, base branch, watch (a dead table, see `docs/specs/spacetime-seed.allium`) or setting is also
  "already there" by its natural key. Nothing is overwritten or deleted, ids are
  never remapped, and a second run reports `imported 0`.
- **Every shared table** crosses, not only tasks and epics. Ownership columns
  are written as read.
- **`archived` rows are dropped** (task #16386), with the rows that only
  describe them: subagent records and watches on a dropped task, subscriptions
  and old poll claims on a dropped epic. A live task inside an archived epic is
  kept with no epic and you as owner. The report lists those ids.
- **An id conflict is refused**, before anything is written: a task, epic or
  learning whose id the target gives to a different row (a different
  `created_at`). This happens when the managed store has already been used for
  new tasks. Import first, or decide which store's rows win.
- Afterwards the id counters sit past the imported rows, as with `restore`.

**Rows written to the wrong store.** When tasks seem missing from the live store, another store's data directory may hold them. A board restarted in the `dispatch` tmux session once inherited a stale `DISPATCH_SPACETIME_SERVER` and wrote two days of tasks into an old store on `:3001` (task #28710). To find which directory holds a row, run `strings` over its `replicas/*/clog/*.stdb.log` files and grep for a title; `curl http://<host>:<port>/v1/database/dispatch` shows each running database's identity. Back up the live store first (`dispatch spacetime dump-server --server http://127.0.0.1:3000 --out <file>`), then `store import --from <that folder> --spacetime-server http://127.0.0.1:3000`. Afterwards look for duplicate feed cards (the same `epic_id` and `external_id`): the feed re-created them under new ids while the rows were missing. Mark each duplicate done, then delete it with the store's `delete_task` reducer.

Measured on 2026-10-04 against the real old store: 85,351 rows imported in 7 s,
1,969 dropped (1,790 tasks, 165 epics, 14 subagent records), 26 tasks re-homed;
the re-run took 3 s and imported 0.

### Verified behaviour

Checked against SpacetimeDB 2.10.1 on 2026-09-17, on a local `spacetime start`
instance, with the real board (2041 tasks, highest id 4867). The `MemoryStore`
the unit tests run against models the first item below; the rest are why the
code is shaped the way it is. **Recheck these before trusting them against a
newer SpacetimeDB.**

- **An explicit id does not advance the counter.** Seeded tasks 3, 4 and 4096
  into an empty database, then created a task the ordinary way. It got **id 1**.
  This is the whole reason the burn exists.
- **The burn must run BEFORE the rows are loaded.** Burning a table that already
  holds low ids asks the store to generate an id a row already has; the insert
  violates the primary key and the reducer aborts — observed as a fatal 530,
  with the table left unchanged. There is no way to advance the counter past a
  row without generating that row's id.
- **Burn first, and it costs almost nothing.** Burning past 4096 on an empty
  table took 29 ms. It is one insert and one delete per id, inside one reducer
  transaction — the sequence's block pre-allocation does *not* shorten the loop,
  contrary to what the migration design assumed.
- **A second burn costs one id, not zero.** Nothing exposes the counter's value,
  so learning where it stands means generating one. The counter creeps by one
  per restore.
- **Reading and writing use different encodings for an optional.** A query
  returns `[0, value]` for present and `[1, []]` for absent; a reducer argument
  wants `{"some": value}` and `null`, and rejects the bare value outright. Which
  columns are optional is read from the server's own schema — see
  `src/spacetime/cli_store.rs::encode_row_for_reducer`.
- **SQLite booleans need converting.** SQLite stores 0 and 1, the module
  declares `bool`, and the reducer rejects the integer. The declared SQLite
  types are no guide: the same concept is `BOOLEAN` on `tasks.auto_run_plan` and
  `INTEGER` on `tasks.stop_pending`.
- **SpacetimeDB SQL has no `ORDER BY`.** `SELECT * FROM tasks ORDER BY id` is
  rejected as unsupported, so row ordering happens client-side.
- **An appended column still needs `#[default(CONSTANT)]`.** Appending is the
  only position SpacetimeDB will automigrate into, and appending alone is not
  enough: without the annotation the publish aborts with *"Adding a column X to
  table Y requires a default value annotation"*. Nothing in the Rust source
  hints at it. Found while publishing the Phase 1 module over the Phase 0 one.
- **`--delete-data=never` is what makes a publish an assertion.** Left off, a
  migration the store cannot perform is "resolved" by destroying the database,
  and the publish reports success. `tests/spacetime_module.rs` passes it on
  every publish for exactly that reason.
- **`--root-dir` is not a sandbox flag.** It relocates where the CLI looks for
  its *own binary*, not just the data, so pointing it at a fresh directory makes
  every later invocation fail with `exec failed for .../spacetimedb-cli`.
  Isolate a test instance with `--config-path` plus `start --data-dir` instead.
- **`--delete-data` needs `=`.** It takes an optional value, so `-c never` is
  parsed as the database name and the real name is rejected as an unexpected
  argument. Write `--delete-data=never`.
- **A reducer argument is one `argv` entry**, so Linux caps it at 128 KiB
  (`MAX_ARG_STRLEN`), not at the 2 MB `ARG_MAX`. Batches are chunked by bytes
  rather than by row count: on the real board the median task serialises to
  1.2 KB and the largest to 49 KB.

The end-to-end run: the real board dumped, restored into a fresh instance in
2.9 s with every row count matching, and a task created straight afterwards got
**4868** — one past the highest restored id. Re-dumping the server reproduced
the snapshot exactly.

### Checking a restore by hand

`probe_generated_task_id` is the module's verification reducer: it inserts a
task asking the store for an id, and leaves it there so you can read the id back
out. It is the only way to answer the question that matters — *does the next
task created collide with a restored one?* — because asserting that the burn
loop ran only proves the code calls itself.

```sh
spacetime call -s http://127.0.0.1:3099 -y dispatch-dev probe_generated_task_id
spacetime sql  -s http://127.0.0.1:3099    dispatch-dev "SELECT id, title FROM tasks"
```

The probe row is an ordinary task titled `probe`; delete it when you are done.

### Running an instance locally

```sh
spacetime start --listen-addr 127.0.0.1:3099 &
spacetime publish -p spacetime/module -s http://127.0.0.1:3099 --yes dispatch-dev
spacetime call -s http://127.0.0.1:3099 -y dispatch-dev set_schema_version 97
```

Note the flag placement: `-s` and `-y` belong to the **subcommand**, not to
`spacetime`, and putting them first makes the CLI reject the invocation.

Building the module needs the wasm target
(`sudo dnf install rust-std-static-wasm32-unknown-unknown` on Fedora).

To recapture the wire-format fixtures under `src/spacetime/tests/fixtures/`:

```sh
spacetime sql -s http://127.0.0.1:3099 --format json dispatch-dev \
  "SELECT id, title, worktree, epic_id, phoenix, host FROM tasks" | grep -v UNSTABLE
```

They must contain a row with a **present** optional and one with an absent one,
or the decoder's two arms are not both covered.

## Startup

`dispatch tui` is the only command needed to start dispatch. It does two things
before the board draws — see `docs/specs/startup.allium`.

**1. It obtains a tmux session, and makes sure the board in it is this one.**
Run outside tmux with no `dispatch` session yet, it replaces itself with the
same invocation running inside a session it creates (`tmux new-session -A`). If
that session is already there, it closes the board's window — the one named
`TUI` that the board marked as its own with the `@dispatch_board` window
option — starts a fresh board in a new window of that same session, and attaches
you to it. The agent, editor and shell windows beside the board are untouched.
The database path and port you passed are carried through either way.

There is no liveness check: a board that is still running is replaced exactly
like one that exited, because the usual reason to run the command again is a
binary you have since rebuilt. If the board's window was the session's only one,
tmux discards the session with it and the create path applies instead.

Run inside tmux already, it retires any `TUI` window in your current session and
then draws in the window you are in. Two exceptions. The board dispatch itself
just started is already in a window named `TUI` and retires nothing — otherwise
it would close its own window. And run from a pane *inside* the board's own
window, it refuses, because closing that window would close the shell you typed
into.

Five conditions abort before the board draws: no tmux on `PATH`; a tmux that
refuses; a board window that will not close; a window named `TUI` without the
board's mark; and a `--port` another process already holds. The unmarked
window is never closed for you, because it may be your own shell. The first
launch after upgrading from a dispatch without the mark meets it once: quit the
old board and run `dispatch tui` again. A session tmux will not name counts as the second. Everything
else at startup degrades and the board still draws.

**2. It checks Claude Code configuration, and offers to update it.** The check
reads only. When nothing is stale it prints nothing at all. When something is,
it names the stale artefacts and asks once for the whole set; a yes writes them,
a no writes nothing and the board starts anyway. When nothing can answer — a
script, a CI job, stdin redirected from nowhere — it reports the drift and
writes nothing. Nothing in dispatch writes to your configuration directory
except a yes to that prompt.

That check covers the four artefacts below:

1. **MCP server** — registers the dispatch server in `~/.claude.json` (user-global). Earlier dispatch versions wrote to `~/.claude/.mcp.json`, which Claude Code never read; setup now cleans that up.
2. **Plugin** — installs hooks, skills, and commands to `~/.claude/plugins/local/dispatch/`
3. **Status line** — writes `~/.claude/dispatch-statusline.json`, a `--settings` file loaded by every dispatch-spawned Claude session that wires the `dispatch statusline` decorator in as `statusLine.command`, chaining to whatever command was previously configured in `~/.claude/settings.json`. The decorator records the subscription rate-limit windows from the hook payload to `<data_dir>/rate-limits.json` (`~/.local/share/dispatch/rate-limits.json` by default), which the TUI polls to render the budget badge in the top row. It also writes one copy per review tag (`dispatch-dependabot.json`, `dispatch-release-please.json`, `dispatch-pr-review.json`): the same content plus an `autoMode.allow` list (`"$defaults"`, the tag's bot-PR merge rule and the relayed-decision rule) that lets those task agents approve and merge their own bot or release PR. Claude Code keeps only the last `--settings` file, so each copy is whole. A missing or hand-edited file is reported as drift on the next `dispatch tui`, which offers to rewrite it — see Troubleshooting below.
4. **Tmux** — enables `focus-events` globally (needed for split-view focus indicator)

`~/.claude/settings.json` is not modified — dispatch tool permissions are managed by the user or via Claude Code's interactive prompts.

The update is idempotent, so running `dispatch tui` after an upgrade is how you
stay current: it notices what the new build would write differently and asks.

### Where sandbox config belongs

Both `~/.claude/settings.json` and `~/.claude/dispatch-statusline.json` can carry a `sandbox` key, and it is not arbitrary which one a given setting should go in. `dispatch-statusline.json` is a generated artifact: `write_settings_file` (`src/setup/statusline.rs`) rebuilds its entire contents from a fixed literal every time the startup configuration check applies an update (see Troubleshooting below) — so any key added to it by hand, rather than by dispatch's own code, is silently lost on the next regeneration. `~/.claude/settings.json` is the durable file dispatch never touches. As of `SandboxDisabledForDockerAndUnixSockets` (`docs/specs/dispatch.allium`), `dispatch-statusline.json`'s `sandbox` key is just `{"enabled": false}` — the sandbox is off for every dispatch-spawned session, so there is nothing left dispatch needs to generate config for. Personal or environment-specific sandbox config for a session you run yourself outside of dispatch still belongs in `~/.claude/settings.json`.

### Plugin contents

| Component | Purpose |
|-----------|---------|
| `/wrap-up` skill | Commit, rebase, or author + create a draft PR when a task is complete (PR title and body are written by the agent based on the actual diff) |
| `task-status-hook` | Automatically transitions task status (running/review/needs_input) |

To verify the plugin is installed:
```bash
ls ~/.claude/plugins/local/dispatch/
```

To reinstall, start the board — the configuration check notices and offers:
```bash
dispatch tui
```

## Tmux Configuration

The startup configuration check enables `focus-events` for the running tmux server, and adds the line below to `~/.tmux.conf` so it survives a tmux server restart. If you would rather write it yourself:

```
set -g focus-events on
```

This allows the split-view focus indicator to work: a colored border shows which pane has focus (cyan = TUI, dim = agent pane). Without this setting, the border will not respond to pane switches.

## Troubleshooting

**`delivery unconfirmed (agent exited)`**

Codex queued a message behind a running turn. Dispatch stopped seeing the
recipient session as live before it saw the message as user input. Several
queued messages can trigger warnings together. A Codex task agent's own
`session_wrap-up` and `session_exit` now refuse while messages wait in its
queue. Closing from the board or losing the session can still interrupt
delivery.

Search `app.log` for the recipient session UUID in the warning. Compare
`message_send accepted` entries with `waiting=true` against the task's
status history in `task_search`. If it went to Done, check the outcome
against the sender's request before repeating any work. For a decision
that must reach a busy agent before wrap-up, arrange a checkpoint in
advance so the agent ends its turn and waits for the reply.

**`dispatch tui needs tmux, which is not on PATH`**
Install tmux (`sudo dnf install tmux`, `brew install tmux`) and run `dispatch tui` again. Dispatch starts the session itself; it cannot supply the binary.

**`dispatch: command not found`**
`~/.local/bin` is not in your PATH. Add to your shell profile:
```bash
export PATH="$HOME/.local/bin:$PATH"
```

**`claude: command not found`**
Install Claude Code from https://claude.ai/code

**Task status not updating automatically**
Verify the dispatch plugin is installed: `ls ~/.claude/plugins/local/dispatch/hooks/hooks.json`. If missing, restart `dispatch tui` — the configuration check reports it as stale and offers to reinstall.

**Skills not available (`/wrap-up`)**
The dispatch plugin may not be installed. Restart `dispatch tui` and accept the configuration update.

**Agents fail to start with `Settings file not found`**
`~/.claude/dispatch-statusline.json`, or a review tag's copy (`dispatch-dependabot.json`, `dispatch-release-please.json`, `dispatch-pr-review.json`), is missing — every dispatch-spawned Claude session is launched with `--settings` pointing at one of them (see Startup above). Restart `dispatch tui`: the configuration check reports any content differing from what the current build would write — absence included — and rewrites it once you agree.

**Budget badge not showing in the top row**
The status line isn't wired up, or no rate-limit payload has arrived yet. Restart `dispatch tui` and accept the configuration update to (re)write `~/.claude/dispatch-statusline.json`, then start (or restart) a dispatch-spawned Claude session — the badge appears once its statusLine hook has fired at least once. Chain drift (an out-of-band edit to `~/.claude/settings.json`'s `statusLine.command`) and schema drift (an unrecognised hook payload shape) are documented here rather than enforced by a `doctor` check; the next startup check re-discovers the current chain.

**Budget badge shows but is dimmed and never updates**
The badge is reading a snapshot nothing writes any more. Check where the decorator was told to publish — `grep snapshot ~/.claude/dispatch-statusline.json` — and compare it against the path the TUI reads (`<data_dir>/rate-limits.json`). If they differ, restart `dispatch tui` and accept the configuration update. Note that **already-running sessions keep publishing to the old location**: Claude Code reads `statusLine.command` once at session start, so a corrected settings file only takes effect for sessions started afterwards. Until the old sessions exit, the readout stays stale. To find a stray publisher, compare modification times: a snapshot file written recently outside the data directory belongs to a session that still publishes to an old path. Ask before you delete or copy anything under the real Claude configuration or data directory: those are live files. Older dispatch versions could get into this state on their own, by deriving the location from whichever database the process had open — see `docs/specs/observability.allium`: `SnapshotLocationIsFixedPerMachine`.

**A closed task is back in another status**
A close that reported success only proves its terminal write landed at that moment. Dispatch keeps no history of status changes, so it cannot tell a failed close from a human dragging the card back, or another agent moving it, afterwards. Ask whether someone changed it before you treat it as a race in the close.

**`Cleanup failed for …: <worktree> was left on disk`** (or `Retry failed for …`)
Check who owns the files under the named worktree path. A Docker compose stack an agent ran can leave a bind-mounted directory owned by root. Then `git worktree remove --force` fails with "Permission denied" and the fallback delete fails the same way. The error is the intended outcome, and there is nothing to fix in dispatch: the task keeps its worktree pointer so the teardown can be retried. The operator removes the files with `sudo`, then runs `git worktree prune` in the parent repo.

**Agent window disappeared but task is still Running**
Press `Space` on the Running task to reopen a tmux window in the existing worktree and resume the agent.

**Leaving split mode fails with "Break pane failed: … already exists"**
This is not a duplicate dispatch. The pinned task's own window (named after its agent, or `task-<id>` if it was opened before windows took agent names) outlived the pin and still holds the name the pane goes back to. A pin kills only the panes dispatch marked (`@dispatch_pane_role`); any other pane keeps the window alive. The pin tags such a leftover `@dispatch_awaits_pane`, and leaving split mode rejoins the pane into it (`src/dispatch/split_panes.rs::restore_pinned_pane`). So the refusal means the window carries no matching tag: the pin did not tag it, or something else took the name. Look at what is in that window before you close it. In `app.log` the WARN line names the pane (`pane_id=%N`); tmux pane ids only count up within a server, so a low number is a pane created soon after the server started. A later "agent resumed" line, rather than "resume found a live tmux window", shows that the window was gone by then.

**`Ctrl+←` / `Ctrl+→` don't jump words in text fields**
Some tmux configs don't forward the modifier on arrow keys unless `xterm-keys` is
on. Either add `set -g xterm-keys on` to your `~/.tmux.conf`, or use the
modifier-free fallbacks `Alt+←`/`Alt+→` or readline-style `Alt+B`/`Alt+F`.

### Sandbox (historical)

**Dispatch-spawned sessions no longer run under Claude Code's sandbox** (see
`SandboxDisabledForDockerAndUnixSockets` in `docs/specs/dispatch.allium`), so
none of this applies to a dispatched agent's normal `cargo test` run. It still
applies if you enable Claude Code's sandbox yourself outside of dispatch (e.g.
in your own `~/.claude/settings.json`), or if you're running against a stale
`~/.claude/dispatch-statusline.json` from before that change.

**Under the sandbox, `tmux_*` test targets fail rather than skip.** `tmux` *is*
on `PATH`, so the "tmux not available" skip never fires; the harness starts a
server, the sandbox blocks the unix socket, and every test in the target dies
with `error connecting to /tmp/tmux-<uid>/… (Operation not permitted)`. `cargo
test` then stops at that target — `tests/tmux_diff_pane.rs` is an early one —
leaving the six later targets unrun. That is the sandbox, not your change:
re-run with the sandbox disabled, and add `--no-fail-fast` so one blocked
target can't hide the rest.

**`apply-seccomp: unshare(CLONE_NEWUSER): Invalid argument` is the sandbox, not
your command.** A plain `grep`/`ls`/`cargo` can die with that string and no
output. It names neither the sandbox nor a path, and it fires intermittently
on commands that are otherwise perfectly sandbox-safe — retry, or re-run with
the sandbox disabled, but don't go hunting for what you touched. Redirect
targets need the same care: bare `/tmp` is not writable and `$TMPDIR` isn't
reliably expanded, so `mkdir -p /tmp/claude-1000/<something>` first.

**`git fetch`/`git push` over an SSH remote used to fail under the sandbox**
even with `github.com`/`api.github.com` in `sandbox.network.allowedDomains` —
that allowlist matches HTTP(S) domains, not SSH hosts, so an SSH remote (e.g. a
custom `~/.ssh/config` alias) was blocked regardless. Fixed at the time by
adding `git fetch *`/`git push *` to `sandbox.excludedCommands`; that exception
(along with the one below) is now moot since dispatch-spawned sessions don't
run under the sandbox at all. Still relevant if you enable Claude Code's
sandbox yourself outside of dispatch: a session running against a stale
`~/.claude/dispatch-statusline.json` from before that change still hits a
`socat`/gateway error on `git fetch origin main` and needs the sandbox
disabled to work around it.

**Gradle builds resolving from GCP Artifact Registry (e.g.
`europe-west1-maven.pkg.dev`) used to fail under the sandbox** even for repos
using the `artifactregistry-gradle-plugin` — `*.pkg.dev` wasn't in
`sandbox.network.allowedDomains`, and `~/.config/gcloud` (needed for the
plugin's `gcloud auth print-access-token` call) was in the credential
read-deny list. Fixed at the time by adding `*.pkg.dev` to `allowedDomains`
and removing `~/.config/gcloud` from the deny list; those exceptions are now
moot for the same reason as above. Same stale-`dispatch-statusline.json`
caveat applies if you enable the sandbox yourself outside of dispatch.

## Learning Store

Dispatch maintains a learning store — an inbox of findings with no home in a repo yet, recorded and searched through MCP tools. No prompt carries its entries; agents query it with `learning_search`.

### Scopes

Learnings are tagged with a scope that determines which tasks' searches can return them:

| Scope     | Covers                        | Example use |
|-----------|-------------------------------|-------------|
| `user`    | All tasks for this user       | How an outside system behaves |
| `repo`    | All tasks in a repository     | Build toolchain, test patterns |
| `epic`    | All tasks in an epic          | Shared design decisions for this feature |

### Ranking

`learning_search` returns only approved entries inside the task's scope union, ranked by embedding similarity to the query plus a scope boost (epic → repo → user) and an upvote boost; `kind` gives no precedence. It returns 10 entries by default and up to **50** with `limit`.

### Recording a Learning

Agents propose learnings via `learning_record`. The `scope_ref` is auto-derived from the task's context when omitted:

```
scope=user    → scope_ref: (none)
scope=repo    → scope_ref: task.repo_path
scope=epic    → scope_ref: task.epic_id  (error if task has no epic)
```

Recorded learnings are approved on creation and `learning_search` finds them immediately — there is no
human approval step. Curation happens after the fact: agents rate entries via `learning_rate`, entries
can be removed with `learning_delete`, and the background sweep archives approved-but-unhelpful entries
left untouched past the staleness threshold.

### Examples

**Outside-system fact** — holds in every repo:
```
scope=user, kind=pitfall
summary="spacetime sql rejects GROUP BY, so aggregate a JSON dump outside the store"
```

A preference the operator states is not recorded: it is sorted into a repo home or proposed for the operator's global rules (`docs/specs/preferences.allium`).

**Repo convention** — applies to all tasks in this repository:
```
scope=repo, kind=convention
summary="Integration tests use Store::open_in_memory() — never mock the DB layer"
```

**Epic decision** — applies only to tasks in this epic:
```
scope=epic, kind=procedural
summary="This epic adds the learning store; consult docs/specs/core.allium before changing domain types"
```

### Measuring usage

Retrieval and verdict rows are not a complete history, so counts taken at two times do not compare. Deleting a task from the board archives it and keeps its retrievals and verdicts (`ArchiveDeletedTask` in `docs/specs/tasks.allium`). But a feed's stale delete removes the task's rows, and `learning_delete` removes the entry's own. For trends in agent behaviour, read the MCP trajectory files (`<data_dir>/trajectories/<task_id>.jsonl`), which record each task's tool calls and are kept for 90 days (`OldTrajectoriesArePruned` in `docs/specs/observability.allium`).

Read trajectories one line at a time with `src/mcp/trajectory.rs::read_entry`. The `schema_version` applies to that line even in mixed files. Version `1.0.0` used integer task IDs before the cutover and UUID strings afterwards. Version `2.0.0` requires a canonical UUIDv7 string. A missing or unknown version or an invalid ID is an error. Numeric files stay under their original names until normal retention expires.

Store and trajectory timestamps are both UTC but written differently: a store `retrieved_at` is `2026-10-16 18:12:20` (a space) and a trajectory `timestamp` is `2026-10-16T18:12:20Z`. Compared as strings they cut wrongly, because a space sorts before `T`. Normalise the separator first, or slice by day only.

To analyse the live store, dump the `learnings` and `learning_retrievals` tables with `spacetime sql --format json` and aggregate outside the store. Its SQL (spacetime 2.12) rejects `GROUP BY`, and even a bare `COUNT(*)` needs a column alias. Select only the columns you need: leave out `learnings.embedding`, which is large. It also rejects `IS NULL`: an absent epic is stored as `epic_id = 0` and an absent owner as `""`. The managed store listens on `127.0.0.1:3000`; `ss -ltnp` shows what is listening.

**Rescoping a learning by hand.** No tool changes an entry's scope. Back up the `learnings` table, then call `spacetime call local dispatch seed_learnings '<rows>'` with a JSON array of the full rows, not wrapped in a second array, changing only `scope` and `scope_ref` (an `Option` that is set is written `[0, value]`). The reducer needs the publisher's identity (`spacetime/module/src/seed.rs`). Diff the table against the backup afterwards.

## Verify Command

A per-repo, single-line shell command that dispatched agents run before a rebase or pr wrap-up (a done wrap-up runs none). Stored on the `repo_paths` row for the task's `repo_path`, and shared by every row with the same GitHub path (one repository on several machines runs the same command); set via the `verify-command_set` MCP tool or `cargo run -- repo set-verify <path> <command>`. Newlines and carriage returns are rejected — chain steps with `&&` or `;`. It never appears in the dispatch prompt. It reaches the agent through `task_search`'s "Verify command" line, and the agent runs it itself in its worktree, guided by the wrap-up skill. The board never runs it and `session_wrap-up` does not check the result; `session_wrap-up` refuses only a worktree with uncommitted changes and never asks for a re-run, even after a rebase that moved the branch. The agent runs the command as printed, with no arguments added, so a command that should scale to the change decides that itself (this repo's `scripts/verify.sh` does). See `AgentsRunTheVerifyCommand` and `WrapUpRefusesUnfinishedWork` in `docs/specs/mcp-task-tools.allium`.

## Default Wrap-up Mode

A per-repo default `wrap_up_mode`. A task created in the repo with no mode of its own, other than a review-tagged one (`pr-review`, `dependabot`, `release-please`), starts with it, whichever way it was created (TUI form, `task_create`, quick dispatch, a feed, a phoenix respawn); the store stamps it in the same transaction as the insert. It applies only to tasks created after it is set: existing tasks keep their mode. Stored on the `repo_paths` rows of the repository, like the verify command, and set via the `default-wrap-up-mode_set` MCP tool or `dispatch repo set-wrap-up <path> <mode>`. The TUI form's wrap-up step starts on it, so Enter keeps it. There is no "ask me" value: to be asked at wrap-up, clear the task's mode after creating it. See `NewTaskTakesItsRepositoryWrapUpDefault` in `docs/specs/tasks.allium`.

The board orchestrator can set or clear this default with `default-wrap-up-mode_set`.
It cannot change the verify command that agents run.

## Releases

`.github/workflows/release-please.yml` does both halves. On every push to
`main`, release-please keeps a release PR open; merging it tags `vX.Y.Z` and
creates the GitHub release. The `build` job in the same file then builds
`dispatch` natively for `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`
and `aarch64-apple-darwin` and uploads `dispatch-<target>.tar.gz` plus a
`.sha256` to that release. It must stay in the same file: a release made with
`GITHUB_TOKEN` triggers no other workflow.

- **release-please needs a repo setting.** Settings → Actions → General →
  "Allow GitHub Actions to create and approve pull requests". Without it the
  job fails with "GitHub Actions is not permitted to create or approve pull
  requests".
- **The release PR gets no CI run**, for the same `GITHUB_TOKEN` reason. Its
  diff is only the version bump and the changelog.
- **Versions come from conventional-commit prefixes** (`feat:`, `fix:`,
  `feat!:`). Commits without one do not bump the version or reach the
  changelog.
- **Rebuild by hand** with `gh workflow run release-please.yml -f tag=vX.Y.Z`
  (re-uploads with `--clobber`); with no `tag` it only builds and keeps the
  archives as workflow artifacts. A dispatched agent's `gh` token cannot do
  this: `gh workflow run` gets HTTP 403 "Must have admin rights", and it cannot
  read the repo's Actions settings either. An agent hands the operator the exact
  `! gh …` command, or the settings page link.
- **Why native runners, not cross-compiling:** ort-sys downloads an ONNX
  Runtime for the build host and links it statically. Linux builds on
  `ubuntu-22.04` for a glibc 2.35 floor and links the system OpenSSL 3
  (`spacetimedb-sdk` → `native-tls`).

## Agent-Facing Skill Copy

In a Dispatch agent window, invoke a skill with `/dispatch:wrap-up` in Claude Code or `$dispatch:wrap-up` in Codex. In Codex, type `$dispatch` to browse or select **List skills** under `/skills`. The picker labels the entry **wrap-up (dispatch)**. Codex CLI 0.177.4 rejects the Claude slash spelling. Its initial model catalogue includes names and paths by default. Use the qualified name to distinguish a Dispatch skill from a personal skill.

Dispatch enables its plugin for task agents and orchestrators on launch and resume. A hand-started Codex session has no Dispatch skills, even in a task worktree. A manual resume can still see the conversation history. Open the task through Dispatch to use the plugin and the board's MCP tools.

For a second opinion, invoke `$dispatch:advisor` in Codex or `/dispatch:advisor` in Claude Code with no arguments. Each request uses the current harness's plan. Codex uses `gpt-6.3-astra` and shares the available conversation through a fork when already on that model. Claude Code uses its built-in advisor when configured for Fable. When that route is unavailable, the skill gives a fresh agent on the specified model a short brief. Leave Claude Code's advisor enabled to keep its full context.

Use `$dispatch:simplify` in Codex to review a change of any size. The agent checks reuse, clarity and efficiency itself and leaves fixes uncommitted. Wrap-up calls it at 100 changed source lines or more. In Claude Code, both wrap-up and `/dispatch:simplify` use the built-in `/simplify`.

**Install and update.** Edit `plugin/skills/*/SKILL.md` and the references beside it. Rebuild and install Dispatch, restart the board and accept the startup configuration update. A restart alone uses the skills embedded in the installed binary. The check compares both copies with the embedded files, including deleted files. Declining an update lets the board start. A missing or stale Codex plugin or launcher prevents a new Codex launch or resume until repaired.

- Claude Code loads `~/.claude/plugins/local/dispatch/` through `--plugin-dir`. This includes the hooks and `plugin/agents/*.md`. The pull-request skill starts the PR body editor before publishing (`PrBodyPublishGate` in `docs/specs/pr-workflow.allium`).
- With `codex` on PATH, Dispatch also installs a skills-only plugin at `$CODEX_HOME/plugins/cache/dispatch-local/dispatch/local/`. The default home is `~/.codex`. Linked references ship as regular files. Dispatch leaves worktrees, marketplaces and `config.toml` alone. `dispatch uninstall` removes both plugins and leaves unrelated Codex files alone. A conflicting directory without Dispatch's ownership marker requires manual inspection.

**Compatibility.** Dispatch passes `-c plugins.dispatch@dispatch-local.enabled=true` to the private Codex app server. Codex CLI 0.177.4 deprecates `-c`. Both this flag and the plugin cache layout can change across releases. Before opening the client, Dispatch checks the enabled skill names and locations returned by that server's `skills/list`. If this fails, inspect the reported skill or server error, check the installed CLI version and run the [live Codex check](testing.md#live-codex-check). The MCP skill resources remain available for other clients. Dispatch does not substitute them for a broken plugin.

A SKILL.md carries the flow every invocation walks; detail only one branch needs lives in a `references/` file beside it, and SKILL.md names that file where the branch is taken (`SkillCopyIsJustInTime` in `docs/specs/mcp-task-tools.allium`). Changes are asserted by the `contains` tests in `src/setup/plugins/tests.rs` (via its `skill_body` and `skill_text` helpers); see [testing.md](testing.md).

**A skill's behaviour is specified in its own Allium file**, not in a prose note: `docs/specs/preference-review.allium` is the model (a surface whose guarantees the skill text holds, one `contains` test naming each guarantee). Skills added before it are being brought in line by follow-up tasks. A new skill also has to name its slash command with the plugin namespace (`/dispatch:<name>`) wherever dispatch stores it, such as the `review_command` setting, because a bare name can be shadowed by a bundled or other plugin skill.

**Frontmatter is gated too, not just bodies** — and for both skill directories at once, in `tests/repo_skills.rs`. Every skill must declare a `name:` matching its directory and a description containing a sentence that starts `Use `, saying *when* to invoke it rather than only what it does; the trigger tells the operator when to pick the skill. A skill that does not fit that convention should gain the clause, not the check gain a branch. Body assertions stay in `src/setup/plugins/tests.rs`, which reads the embedded copy.

`.claude/skills/` is a separate, unrelated path: a plain tracked directory Claude Code auto-discovers for any session inside this repo, with no build or install step, held to the same frontmatter contract by the same code. **A skill in either must be a directory containing `SKILL.md`** — a bare `.md` file directly under the skills directory is never loaded, and nothing about it looks wrong.

## Review Command

The command a `pr_review` task's prompt tells its agent to run on the PR. It is the `review_command` setting, `/dispatch:preference-review` when unset or blank. That skill reads the operator's review preference files from `$DISPATCH_REVIEW_CONTEXT`, else `~/.local/share/dispatch/review-context` (general.md, languages/<language>.md, repos/<owner>__<repo>.md), and reviews without preferences when the folder is missing. Read it with the `review-command_read` MCP tool and set it with `review-command_set` (a blank command restores the default). It is read when a task launches, so a change reaches the next launch, not a running agent. See `RenderPrReviewRunbook` in `docs/specs/dispatch-prompt.allium` and `ReadReviewCommandViaMcp` and `SetReviewCommandViaMcp` in `docs/specs/mcp-task-tools.allium`.

The `/dispatch:operator-voice` skill drafts any text the operator posts or sends as their own (PR comments and review replies, PR reviews, issue comments, Slack, email) in their voice. It reads `rules.md`, `samples/*.md` and `observations.md` from `$DISPATCH_VOICE_CONTEXT`, else `~/.local/share/dispatch/voice-context` (often a symlink the operator creates). When the folder is missing or empty it offers to seed it from the operator's own GitHub comments (and Slack messages when a Slack tool is connected), and drafts without a voice if the operator declines. It shows the draft in chat only and, after the operator pastes the final text, proposes a sample, an observation and (after a repeat) a rule edit, written only on approval. `/dispatch:pr-monitoring` and `/dispatch:preference-review` borrow its loading and wording. See `docs/specs/operator-voice-skill.allium`.

## Board Orchestrator Epic Updates

The board orchestrator can use `epic_update` to move an epic between
`backlog` and `running`. It cannot move an epic into or out of `review`,
reopen a done epic, or set or clear `feed_command`. Closing an unwanted
idle epic still takes a separate call with `status: done` and a reason
for the board log.

It can manage notes on any epic, even one without an epic orchestrator.
Use `epic-note_create` with `epic_id` and `text`. The reply and the
single-epic view in `epic_search` give the note ID for `epic-note_update`
and `epic-note_delete`. An epic orchestrator still omits `epic_id` and
writes only its own epic's notes.

## Orchestrator Rules

The board reads `$DISPATCH_ORCHESTRATOR_CONTEXT` from its environment at
startup. The default is `~/.local/share/dispatch/orchestrator-context`,
independent of `--data-dir`. An epic orchestrator reads the following files
in order, skipping missing and blank files.

| File | Tool argument `file` | Who uses it |
| --- | --- | --- |
| `general.md` | `general` | All orchestrators |
| `epic.md` | `epic` | All epic orchestrators |
| `epics/<full epic UUID>.md` | `this_epic` | Only the orchestrator of that epic |
| `repos/<owner>__<repo>.md` | `repo` | Epic orchestrators whose subtree tasks use the repository, in saved GitHub path order |

The board orchestrator reads only `general.md` and `board.md` (`board`).
A parent and a sub-epic never inherit each other's rules, even if they
share a repository. Use `this_epic` for standing instructions limited to one
epic and `epic-note_create` for current facts and to-dos. Dispatch derives
the filename from the caller's epic. Omit both `epic_id` and `github_path`
for `this_epic`. No rules move automatically and the file stays when the
epic ends.

The start prompt numbers the lines in each file. Before each answer or
pass-on, the orchestrator calls `orchestrator-rules_read` for the latest
text and cites a rule as `<file>:<line>` with the text quoted. A missing
folder means no rules. No rule lifts what an orchestrator must pass on.

When corrected, the orchestrator calls `orchestrator-rule_propose`. The
waiting item's **Write it** option shows the exact path and change.
**Do not** leaves the file alone. Only an unqualified **Write it** from
the operator on the board allows `orchestrator-rule_write` with that item
and the same change. The write resolves the item, so one answer allows one
write. `waiting-item_answer` refuses an epic orchestrator or a task agent.
See `docs/specs/orchestrator-rules.allium` and ADR 0004.

The `/dispatch:curate-knowledge` skill sorts knowledge-base entries out of the store: a fold-in task per repo for each entry with a home there, a preferences task for the operator's personal preferences, a keep for an outside-system fact, and a delete for the rest. An epic's orchestrator runs it when its epic is done, and the weekly knowledge gardener task runs it over the entries no open epic with an orchestrator holds. It edits no file. See `CurationSkill` and `GardenerRun` in `docs/specs/learnings.allium`.
