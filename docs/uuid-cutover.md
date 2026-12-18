# Moving this machine's Dispatch store to UUIDs

This is the operator's runbook for the one-time switch from the numeric store to
the UUID store, written for this machine. Every command is for fish and uses
this machine's real paths. Run the blocks in order, one line at a time, and
read each result before the next line.

What happens: you stop the board and every agent, back everything up, and run a
converter. The converter copies the stopped store, starts the copy and an empty
store on two private ports, converts every row, checks every table, and stops
both. Only then do you move the converted store into place and start the new
board. Until that move nothing you use has changed, and the original store
stays untouched for rollback.

Plan about 20 minutes of downtime for all boards and agents on this store.
Writes made after the switch are not carried back by a rollback.

## Supported upgrade

The converter takes the numeric module at `1a8abf7d` (rules 113) directly to
the current module in this checkout. The temporary loader starts with current
rules, so the converter supplies the new fields and applies the intervening
upgrades. Repository groups start ephemeral. Open automatic next-step questions
are resolved and their references cleared. Other questions keep their state.
The loader checks every row against the destination columns before insertion.
The rollback file `backup.json` keeps the original numeric SQL rows. Absent
references stay explicit as zero or tagged None in SQL and as `null` in
snapshots exported from the new store.

Feed teardowns and retained questions about the same removed task share a UUID.
Missing live links stop conversion. Both column-wide and per-section folds
follow the epic's new UUID. Folds and hides for deleted epics share the UUID
used by history and remain inert. The board also reads folds already saved
as decimal UUID bits and writes full UUIDs on the next save.

## The paths

- Checkout: `/home/ragge/Code/work/experiments/dispatch` (on `main`)
- Data directory: `/home/ragge/.local/share/dispatch`
- Managed store directory: `/home/ragge/.local/share/dispatch/spacetime` (listens on `127.0.0.1:3000`, database `dispatch`)
- Publisher config (the store owner's CLI login): `/home/ragge/.config/spacetime/cli.toml`
- Board port: `3142`
- Converter work directory, created by the converter: `/home/ragge/.local/share/dispatch-cutover`
- Rollback directory, for the old binary, the cold backup and the original store: `/home/ragge/.local/share/dispatch-rollback`
- Private ports for the converter's two stores: `3098` (the copy of the old store) and `3099` (the new one)

The converter hands the spacetime CLI only a private copy of the publisher
config, made inside the work directory with mode 0600 and deleted when it ends.
It never writes the original.

## 0. Before the downtime

The board and agents keep running during this step.

```fish
cd /home/ragge/Code/work/experiments/dispatch
git status --short
git log --oneline -3
cargo build --release --locked
mkdir -p -m 700 /home/ragge/.local/share/dispatch-rollback
cp /home/ragge/.cargo/bin/dispatch /home/ragge/.local/share/dispatch-rollback/dispatch-numeric
git show 1a8abf7d:src/spacetime/module.wasm > /home/ragge/.local/share/dispatch-rollback/numeric-module.wasm
uv run --no-project --python 3.14 python -B scripts/test_uuid_cutover.py
uv run --no-project --python 3.14 python -B scripts/rehearse_uuid_cutover.py --work-dir /home/ragge/.local/share/dispatch-rollback/rehearsal /home/ragge/.local/share/dispatch-rollback/numeric-module.wasm
```

- `git status --short` prints nothing, and `git log` shows the commit that fixed the cutover scripts.
- `dispatch-numeric` is the build the board runs now. Rollback puts it back.
- `numeric-module.wasm` is the numeric module (`src/spacetime/module.wasm` at commit `1a8abf7d`). Only the rehearsal uses it.
- The tests end with `OK`. The rehearsal ends with `Rollback verified`. It runs its own throwaway store and touches nothing of yours. It refuses a work directory that exists, so before running it a second time delete `/home/ragge/.local/share/dispatch-rollback/rehearsal`.

## 1. Stop every writer

Stop dispatching new tasks and wait until no card shows a dispatch or wrap-up
in progress. Open a terminal that is **not** inside tmux, because the last
command ends the `dispatch` tmux session and every shell in it. While the
board still runs, check that no dispatch or session request is unfinished.
Both queries must print only their header:

```fish
spacetime sql -s http://127.0.0.1:3000 dispatch "SELECT id, task_id, state FROM dispatch_requests WHERE state != 'dispatched' AND state != 'failed'"
spacetime sql -s http://127.0.0.1:3000 dispatch "SELECT id, task_id, state FROM session_requests WHERE state != 'done' AND state != 'failed'"
# In the board press q, then y. The board stops the store on 127.0.0.1:3000 as it exits.
tmux kill-session -t dispatch
```

If a query prints a row, wait a minute and run it again; the converter refuses
unfinished requests.

Killing the session closes every agent and orchestrator window. Their
conversations stay in Claude Code's and Codex's own files and are resumed later.

## 2. Preflight

```fish
cd /home/ragge/Code/work/experiments/dispatch
uv run --no-project --python 3.14 python -B scripts/uuid_cutover.py preflight \
    --data-dir /home/ragge/.local/share/dispatch \
    --server-dir /home/ragge/.local/share/dispatch/spacetime \
    --work-dir /home/ragge/.local/share/dispatch-cutover \
    --config /home/ragge/.config/spacetime/cli.toml --home /home/ragge \
    --source-port 3098 --destination-port 3099 --store-port 3000 --board-port 3142
```

It changes nothing. It prints `Preflight passed.` or lists every problem. It
checks Python, the spacetime CLI version, cargo and the wasm target for the
pinned toolchain, the publisher config, that the store runs the numeric module
of `1a8abf7d`, disk space, that the work directory is new, on disk and on the
same filesystem, that no first-resume notices are waiting, that the four ports
are free, and that no process of this installation still runs: the board, its
panes, its store, and every agent or orchestrator it launched. Fix what it
names and run it again. Do not go on until it passes.

Each running process it names comes with its pid. A leftover can outlive the
tmux session: a store still on port 3000, or an agent that was started outside
the `dispatch` session. Stop each one it names with `kill` and that pid, for
example `kill 1541970`, then run the preflight again. It ignores processes
that cannot write to the store, such as tool servers an agent left behind.

## 3. Cold backup

```fish
mkdir -m 700 /home/ragge/.local/share/dispatch-rollback/cold-backup
cp -a --reflink=auto /home/ragge/.local/share/dispatch /home/ragge/.local/share/dispatch-rollback/cold-backup/dispatch
cp -a /home/ragge/.config/spacetime /home/ragge/.local/share/dispatch-rollback/cold-backup/spacetime-config
cp -a /home/ragge/.claude/plugins/local/dispatch /home/ragge/.local/share/dispatch-rollback/cold-backup/claude-plugin
cp -a /home/ragge/.claude.json /home/ragge/.local/share/dispatch-rollback/cold-backup/claude.json
```

The backup holds credentials. The directory is private (mode 0700). Keep it until you are sure of the new store.

## 4. Convert

```fish
cd /home/ragge/Code/work/experiments/dispatch
uv run --no-project --python 3.14 python -B scripts/uuid_cutover.py run \
    --data-dir /home/ragge/.local/share/dispatch \
    --server-dir /home/ragge/.local/share/dispatch/spacetime \
    --work-dir /home/ragge/.local/share/dispatch-cutover \
    --config /home/ragge/.config/spacetime/cli.toml --home /home/ragge \
    --source-port 3098 --destination-port 3099 --store-port 3000 --board-port 3142
```

After repeating preflight, the converter runs these steps in order.

1. Build the temporary loader in `dispatch-cutover/loader` on disk.
2. Copy the store directory to `dispatch-cutover/source-server` and start it on port 3098. Start an empty store in `dispatch-cutover/new-server` on port 3099.
3. Check that the publisher config belongs to the store owner.
4. Save every row to `dispatch-cutover/backup.json`, convert the rows, load them into the empty store and publish the production module there.
5. Compare every table with the expected rows and read the copy of the old store again.
6. Write one first-resume notice per conversation under `/home/ragge/.local/state/dispatch/first-resume`.
7. Stop both stores.

It takes about a minute. Success ends with `Verified. Switch manually.` and
`Converted server directory: /home/ragge/.local/share/dispatch-cutover/new-server`.
Note the `tasks: N verified` line for step 6.

Any error stops it with a message that names the command, path, table or row.
Nothing you use has changed then: the original store directory was never opened.
To go back to work, start the old board as usual
(`tmux new-session -A -s dispatch -n TUI -- /home/ragge/.cargo/bin/dispatch tui`).
To try again after a fix, delete the work directory (it holds a copy of all
your data) and the notices, then run this step again:

```fish
rm -r /home/ragge/.local/share/dispatch-cutover
rm -r /home/ragge/.local/state/dispatch/first-resume
```

The second line fails harmlessly when the run stopped before writing notices.

## 5. Switch

```fish
mv /home/ragge/.local/share/dispatch/spacetime /home/ragge/.local/share/dispatch-rollback/numeric-server
mv /home/ragge/.local/share/dispatch-cutover/new-server /home/ragge/.local/share/dispatch/spacetime
cp /home/ragge/Code/work/experiments/dispatch/target/release/dispatch /home/ragge/.cargo/bin/dispatch
tmux new-session -A -s dispatch -n TUI -- /home/ragge/.cargo/bin/dispatch tui --accept-store-switch
```

Both moves are renames on the same filesystem. `--accept-store-switch` is
needed once: the data directory remembers the old database's identity, and
without the flag the board stops with "holds a different database".

What you will see on the first start:

- "Dispatch configuration is out of date … Update it now? [Y/n]". Answer `y`. The new build installs its own plugin hooks.
- The cards show agent names and titles, with no numbers or UUIDs. The task detail popup shows the full UUID.
- Every task whose agent was running shows **crashed** and **○ detached**. This is expected: its window was closed in step 1, as after a reboot. Select the card, press Space, then `r` (Resume). The agent continues its conversation, and its first resumed turn starts with the notice of its new task and session UUIDs.
- The orchestrators that were running start again by themselves in their own directories. The board orchestrator continues its conversation, with the same notice, if it had finished a turn since it last started. An epic orchestrator whose window died always starts a fresh conversation (`orchestrators.allium`, O13); its new prompt already names the epic by its UUID.

## 6. Check

- Board order, the Done column, archives, epics and links look as before.
- The number of tasks matches the converter's `tasks: N verified` line:

```fish
spacetime sql -s http://127.0.0.1:3000 dispatch "SELECT COUNT(*) AS n FROM tasks"
```

Then resume the agents you need. After a few days of normal work, delete
`/home/ragge/.local/share/dispatch-cutover` (it holds `backup.json`, a full
copy of your data) and, once you no longer want a rollback,
`/home/ragge/.local/share/dispatch-rollback`.

## Rollback

Use this after step 5 if the new board is not right. It brings back the
original numeric store, untouched since step 1, with the old binary.

```fish
# In the board press q, then y. The board stops the store on 127.0.0.1:3000 as it exits.
tmux kill-session -t dispatch
mv /home/ragge/.local/share/dispatch/spacetime /home/ragge/.local/share/dispatch-rollback/uuid-server
mv /home/ragge/.local/share/dispatch-rollback/numeric-server /home/ragge/.local/share/dispatch/spacetime
cp /home/ragge/.local/share/dispatch-rollback/dispatch-numeric /home/ragge/.cargo/bin/dispatch
rm -r /home/ragge/.local/state/dispatch/first-resume
tmux new-session -A -s dispatch -n TUI -- /home/ragge/.cargo/bin/dispatch tui --accept-store-switch
```

Answer `y` to the configuration update: the old build puts back its own
plugin hooks. Tasks, epics and messages created after the switch exist only in
`dispatch-rollback/uuid-server`. Reconcile them by hand.

## Rehearsal only

The rehearsal in step 0 can run on its own at any time. It needs a new work
directory on disk each time:

```fish
cd /home/ragge/Code/work/experiments/dispatch
git show 1a8abf7d:src/spacetime/module.wasm > /home/ragge/.local/share/numeric-module.wasm
uv run --no-project --python 3.14 python -B scripts/rehearse_uuid_cutover.py --work-dir /home/ragge/.local/share/uuid-rehearsal /home/ragge/.local/share/numeric-module.wasm
```

A missing or wrong module path stops it before anything starts, naming the path.
The rehearsal creates a repository group, saved folds and an open next-step
question in a disposable numeric store. It checks them after publishing the
current module and re-reads the numeric store to verify rollback.
