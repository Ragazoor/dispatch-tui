"""Upgrade a disposable numeric database and verify the original for rollback."""
import argparse
import json
from pathlib import Path
import sys
import uuid

from uuid_cutover import (CutoverError, Server, Store, build_loader, cutover, free_port,
                          require_module, require_on_disk, verify)


def seed(source):
    def blank(table):
        schema = json.loads(source.cli("sql", "--format", "json", source.name,
                                       "SELECT * FROM " + table))[0]["schema"]["elements"]
        defaults = dict(I64=0, String="", Bool=False, Sum=None, U64=0)
        return {col["name"]["some"]: defaults[next(iter(col["algebraic_type"]))] for col in schema}

    rows = {
        "epics": [dict(blank("epics"), id=7, title="Project", status="running", origin="repo-group"),
                  dict(blank("epics"), id=8, title="Ongoing", status="running", ongoing=True)],
        "settings": [dict(blank("settings"), id="collapsed_epics", key="collapsed_epics",
                          value="running/active/7,review/7,review/11")],
        "tasks": [dict(blank("tasks"), id=9, epic_id=7, title="Rehearsal",
                       worktree="/repo/.worktrees/9-rehearsal", status="running", sub_status="none")],
        "agents": [dict(blank("agents"), id=2, task_id=9, name="rehearsal", tmux_window="rehearsal",
                        state="current", start_mode="dispatch", started_at="2026-01-01 00:00:00.000")],
        "archived_tasks": [dict(blank("archived_tasks"), id=n, epic_id=11,
                                epic_title="Deleted epic") for n in (3, 5)],
    }
    for table, records in rows.items():
        source.cli("call", source.name, "seed_" + table, json.dumps(records))

    # Creating a completed child makes the numeric module ask for the next step.
    source.cli("call", source.name, "switch_orchestrator_on", "8", "null", "null")
    child = dict(blank("epics"), parent_epic_id=8, title="Finished", status="done")
    source.cli("call", source.name, "create_epic", json.dumps(child))


def rehearse(folder, old_module):
    require_module(old_module, "numeric module")
    require_on_disk(folder, "rehearsal work directory")
    if folder.exists():
        raise CutoverError(f"rehearsal work directory {folder} already exists; use a new path")
    folder.mkdir(mode=0o700, parents=True)
    config = folder / "config.toml"
    loader = build_loader(folder)
    with Server(config, folder / "db", free_port(), folder / "log", keys=folder / "keys") as server:
        source = Store(config, server.url, "oldtest")
        destination = Store(config, server.url, "newtest")
        source.publish(old_module)
        seed(source)
        backup = folder / "original.json"
        cutover(source, destination, backup, folder, loader)
        upgraded = destination.read()
        original = json.loads(backup.read_text())
        old_item, = original["waiting_items"]
        if old_item["resolved_at"] or not any(e["next_step_item_id"] == old_item["id"]
                                              for e in original["epics"]):
            raise ValueError("the numeric fixture lacks an open next-step question")
        item, = upgraded["waiting_items"]
        if not item["resolved_at"] or any(e["next_step_item_id"] for e in upgraded["epics"]):
            raise ValueError("the next-step question was not retired")
        group, = (e for e in upgraded["epics"] if e["ephemeral"])
        if group["origin"] != "repo-group":
            raise ValueError("wrong repository group lifetime")
        live = uuid.UUID(int=group["id"])
        gone = uuid.UUID(int=upgraded["archived_tasks"][0]["epic_id"])
        folds, = (s for s in upgraded["settings"] if s["key"] == "collapsed_epics")
        if folds["value"] != f"running/active/{live},review/{live},review/{gone}":
            raise ValueError("saved folds lost their epic references")
        if upgraded["tasks"][0]["epic_id"] != group["id"]:
            raise ValueError("the converted task lost its epic")
        if upgraded["agents"][0]["tmux_window"] != "rehearsal":
            raise ValueError("the stopped window name was not kept")
        if len({r["epic_id"] for r in upgraded["archived_tasks"]}) != 1:
            raise ValueError("deleted epic references split")
        if len(list((folder / ".local/state/dispatch/first-resume").iterdir())) != 1:
            raise ValueError("missing first-resume notice")
        verify(original, source.read())
        print("Rollback verified")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("numeric_module", type=Path,
                        help="src/spacetime/module.wasm from commit 1a8abf7d")
    parser.add_argument("--work-dir", type=Path, required=True,
                        help="a new directory on disk, not under /tmp")
    args = parser.parse_args()
    try:
        rehearse(args.work_dir, args.numeric_module)
    except (CutoverError, ValueError) as exc:
        print(f"error: {exc}", file=sys.stderr)
        sys.exit(2)
