"""Upgrade a disposable numeric database and verify the original for rollback."""
import argparse
import json
from pathlib import Path
import socket
import subprocess
import tempfile
import time

from uuid_cutover import Store, build_loader, cutover, verify


def seed(source):
    def blank(table):
        schema = json.loads(source.cli("sql", "--format", "json", source.name,
                                       "SELECT * FROM " + table))[0]["schema"]["elements"]
        defaults = dict(I64=0, String="", Bool=False, Sum=None, U64=0)
        return {col["name"]["some"]: defaults[next(iter(col["algebraic_type"]))] for col in schema}

    rows = {
        "epics": [dict(blank("epics"), id=7, title="Project", status="backlog")],
        "tasks": [dict(blank("tasks"), id=9, epic_id=7, title="Rehearsal",
                       worktree="/tmp/repo/.worktrees/9-rehearsal", status="backlog", sub_status="none")],
        "agents": [dict(blank("agents"), id=2, task_id=9, name="rehearsal",
                        state="current", start_mode="dispatch", started_at="2026-01-01 00:00:00.000")],
        "archived_tasks": [dict(blank("archived_tasks"), id=n, epic_id=11,
                                epic_title="Deleted epic") for n in (3, 5)],
    }
    for table, records in rows.items():
        source.cli("call", source.name, "seed_" + table, json.dumps(records))


def rehearse(folder, old_module):
    config = folder / "config.toml"
    loader = build_loader(folder)
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    url = f"http://127.0.0.1:{port}"
    args = ["spacetime", f"--config-path={config}", "start",
            f"--listen-addr=127.0.0.1:{port}", f"--data-dir={folder}/db",
            f"--jwt-priv-key-path={folder}/keys/id_ecdsa",
            f"--jwt-pub-key-path={folder}/keys/id_ecdsa.pub", "--non-interactive"]
    with (folder / "log").open("w") as log, subprocess.Popen(args, stdout=log, stderr=log) as server:
        try:
            for _ in range(100):
                if server.poll() is not None:
                    raise RuntimeError((folder / "log").read_text()[-500:])
                try:
                    with socket.create_connection(("127.0.0.1", port), timeout=.1):
                        break
                except OSError:
                    time.sleep(.1)
            else:
                raise TimeoutError("disposable server did not start")
            source = Store(config, url, "oldtest")
            destination = Store(config, url, "newtest")
            source.publish(old_module)
            seed(source)
            backup = folder / "original.json"
            cutover(source, destination, backup, folder, loader)
            upgraded = destination.read()
            if upgraded["tasks"][0]["epic_id"] != upgraded["epics"][0]["id"]:
                raise ValueError("the converted task lost its epic")
            if len({r["epic_id"] for r in upgraded["archived_tasks"]}) != 1:
                raise ValueError("deleted epic references split")
            if len(list((folder / ".local/state/dispatch/first-resume").iterdir())) != 1:
                raise ValueError("missing first-resume notice")
            verify(json.loads(backup.read_text()), source.read())
            print("Rollback verified")
        finally:
            server.terminate()
            server.wait(timeout=10)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("numeric_module", type=Path)
    with tempfile.TemporaryDirectory() as tmp:
        rehearse(Path(tmp), parser.parse_args().numeric_module)
