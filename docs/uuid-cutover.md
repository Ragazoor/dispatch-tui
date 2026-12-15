# Moving a numeric Dispatch store to UUIDs

This procedure belongs to the operator. Plan downtime for all boards and agents sharing the store. A numeric database cannot be upgraded by publishing the new module over it. Keep the matching old Dispatch binary and the original data directory for rollback.

## Rehearsal

Use Python 3.14 or newer, the pinned Rust toolchain with the wasm target and the SpacetimeDB CLI. Run from the checkout root. Supply the numeric build's committed module as the fixture.

```sh
python3 -B scripts/test_uuid_cutover.py
python3 -B scripts/rehearse_uuid_cutover.py path/to/numeric-module.wasm
```

The rehearsal owns its own temporary server, client identity, ports, rows and home directory. It verifies the converted data and reads the old database again for rollback.

## Offline switch

1. Stop new dispatches and wait for every dispatch and session request to finish. Stop all agent and orchestrator windows while keeping their conversations. Stop all writers, including boards and feed processes. Take a cold backup of the managed server directory and the Dispatch data directory, including credentials. Protect them as private data.
2. Start the old server in isolation on a loopback port. Start a separate empty server on another loopback port with a fresh data directory. Use the same CLI publisher identity on both servers. Keep both databases named `dispatch` so switching the server keeps the board configuration intact. Keep the existing worktrees and orchestrator directories in place.
3. Run the converter with explicit paths. The example uses two isolated ports. Set the three path variables for this installation. The backup file must be new.

```sh
python3 -B scripts/uuid_cutover.py --writers-stopped \
  --source http://127.0.0.1:3098 --database dispatch \
  --destination http://127.0.0.1:3099 --new-database dispatch \
  --config "$PUBLISHER_CONFIG" --backup "$BACKUP_FILE" --home "$DISPATCH_USER_HOME"
```

The converter saves a JSON backup, checks references, then publishes a temporary loader only to the empty destination. It restores the production module, compares every table with its expected rows and checks the original again. It writes one-time resume notices under `~/.local/state/dispatch/first-resume` in the supplied home. Any error blocks the switch. Keep the source, diagnose the error and retry with a fresh destination and backup path.

4. Only after the success message, stop the original server and point the new board at the verified destination using `--spacetime-server`. For a managed installation, stop both servers and put the verified server directory in the managed location, retaining the original separately. Use the new binary and hooks together. Check the board order, archives, links and session identities before admitting writers. Resumed agents receive their new IDs on first resume.
5. For rollback, stop the new board and server, restore the original directory and matching binary, hooks and configuration, and start the original server. Check against the backup before restarting writers. Writes accepted after the switch will need separate reconciliation. No numeric alias table is retained.
