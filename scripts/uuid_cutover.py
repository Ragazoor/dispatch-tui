"""One-time, offline Dispatch UUID cutover. Requires Python 3.14 and spacetime."""
import argparse
import copy
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import uuid
from urllib.request import urlopen
from urllib.error import HTTPError


def convert(source):
    """SQL JSON rows, with optional values in their [tag,payload] representation."""
    target = copy.deepcopy(source)
    for table, terminal in (("dispatch_requests", ("dispatched", "failed")),
                            ("session_requests", ("done", "failed"))):
        if any(row["state"] not in terminal for row in source.get(table, [])):
            raise ValueError(f"drain {table} before converting")
    sessions = {"agents", "orchestrators", "board_orchestrators"}
    for table in sessions:
        if any(row["tmux_window"] for row in source.get(table, [])):
            raise ValueError(f"stop live {table} before converting")

    def index(*tables):
        keys = {}
        for table in tables:
            for row in source.get(table, []):
                key = row["id"]
                if type(key) is not int or not 0 < key < 2**63 or key in keys:
                    raise ValueError(f"invalid or duplicate {table} id {key}")
                keys[key] = uuid.uuid7().int
        return keys

    tasks = index("tasks", "archived_tasks")
    live_tasks = {r["id"] for r in source.get("tasks", [])}
    epics = index("epics")
    packages = {r["id"] for r in source.get("work_packages", [])}
    deleted = {}
    for archived in source.get("archived_tasks", []):
        key = archived["epic_id"]
        if key and key not in epics and key not in deleted:
            deleted[key] = uuid.uuid7().int

    for table, rows in target.items():
        def ref(kind, key, *, optional=False, history=False):
            if optional and key == 0:
                return 0
            if history and kind == "epic" and key in deleted:
                return deleted[key]
            mapping = {"task": tasks, "epic": epics}.get(kind, {})
            # History can refer to an archived task. Active board relations cannot.
            live_only = table in ("work_package_links", "poll_owners", "task_watchers",
                                  "bookmarks", "unseen_tasks", "ready_marks")
            if key not in mapping or (kind == "task" and live_only and key not in live_tasks):
                raise ValueError(f"{table}: broken {kind} link {key}")
            return mapping[key]

        for row in rows:
            if table in ("tasks", "epics", "work_packages"):
                if row["sort_order"][0] == 1:
                    row["sort_order"] = [0, row["id"]]
            if table == "tasks":
                path = row["worktree"]
                if path and not Path(path).name.startswith(f'{row["id"]}-'):
                    raise ValueError(f"worktree mismatch for {row['id']}")
                row["migrated_worktree"] = path
            if table in ("tasks", "archived_tasks", "epics"):
                row["id"] = ref("epic" if table == "epics" else "task", row["id"])
            if table in sessions:
                row["dispatch_session_id"] = [0, uuid.uuid7().int]
            if table == "orchestrators":
                row["migrated_directory"] = f'epic-{row["epic_id"]}'
            for field in ("task_id", "watcher_task_id", "target_task_id", "epic_id",
                          "feed_epic_id", "parent_epic_id"):
                if field in row:
                    kind = "task" if "task" in field else "epic"
                    optional = (field == "parent_epic_id" or table in
                                ("tasks", "todos", "archived_tasks", "feed_requests",
                                 "orchestrator_log", "board_log", "waiting_items"))
                    row[field] = ref(kind, row[field], optional=optional, history=table == "archived_tasks")
            if table == "work_package_links":
                if row["work_package_id"] not in packages:
                    raise ValueError("broken work package link")
                row["item_id"] = ref(row["kind"], row["item_id"])
                row["id"] = f'{row["work_package_id"]}/{row["kind"]}/{row["item_id"]}'
            if table in ("subscriptions", "bookmarks", "unseen_tasks"):
                row["id"] = f'{row["subscriber"]}/{row["epic_id" if table == "subscriptions" else "task_id"]}'
            if table == "poll_owners":
                row["scope_id"] = ref(row["scope"], row["scope_id"])
            if table == "learnings":
                if row["source_task_id"][0] == 0:
                    row["source_task_id"][1] = ref("task", row["source_task_id"][1])
                if row["scope"] == "epic":
                    row["scope_ref"] = [0, str(uuid.UUID(int=ref("epic", int(row["scope_ref"][1]))))]
            if table == "task_changes" and row["field"] == "epic":
                for field in ("from_value", "to_value"):
                    if row[field]:
                        row[field] = str(uuid.UUID(int=ref("epic", int(row[field]), history=True)))
            if table == "settings" and row["key"] == "hidden_epics":
                row["value"] = json.dumps([str(uuid.UUID(int=ref("epic", n)))
                                           for n in json.loads(row["value"])])
    return target


def verify(expected, actual):
    if expected.keys() != actual.keys():
        raise ValueError("table set changed")
    for table, rows in expected.items():
        if len(rows) != len(actual[table]):
            raise ValueError(f"count mismatch for {table}")
        def canonical(records):
            return sorted(json.dumps(r, sort_keys=True) for r in records)
        if canonical(rows) != canonical(actual[table]):
            raise ValueError(f"row or reference mismatch for {table}")


MODULE = Path("spacetime/module")
METADATA = {"rules_version", "schema_version", "store_owner"}


def tables():
    """Discover every persisted table, including private and scheduled tables."""
    result = {}
    pattern = r"#\[spacetimedb::table\(\s*accessor = (\w+).*?pub struct (\w+) \{(.*?)\n\}"
    for path in sorted((MODULE / "src").glob("*.rs")):
        for name, typ, body in re.findall(pattern, path.read_text(), re.S):
            result[name] = (typ, "#[auto_inc]" in body)
    return result


def build_loader(directory):
    """Compile temporary publisher-only inserts. Never ship these in the board."""
    root = directory / "loader"
    shutil.copytree(MODULE, root, ignore=shutil.ignore_patterns("target"))
    with (root / "src/lib.rs").open("a") as out:
        for name, (typ, generated) in tables().items():
            if name in METADATA:
                continue
            burn = ""
            if generated:
                key = "scheduled_id" if name.endswith("_timeouts") else "id"
                burn = f"""
                if ceiling > 0 {{
                    if table.count() != 0 {{return Err("sequence burn requires empty table".into())}}
                    let mut sample = rows.first().ok_or("missing burn sample")?.clone();
                    sample.{key} = 0;
                    loop {{
                        let key = table.insert(sample.clone()).{key};
                        table.{key}().delete(key);
                        if key >= ceiling as _ {{ break; }}
                    }}
                }}"""
            out.write(f"""
            #[spacetimedb::reducer]
            pub fn load_{name}(ctx: &ReducerContext, rows: Vec<{typ}>, ceiling: i64) -> Result<(),String> {{
                if !is_publisher(ctx) {{return Err("publisher required".into())}}
                let table = ctx.db.{name}();
                {burn}
                for row in rows {{table.try_insert(row).map_err(|e|e.to_string())?;}}
                Ok(())
            }}
            """)
    subprocess.run(["cargo", "build", "--locked", "--release", "--manifest-path",
                    str(root / "Cargo.toml"), "--target", "wasm32-unknown-unknown"], check=True)
    return root / "target/wasm32-unknown-unknown/release/dispatch_spacetime_module.wasm"


class Store:
    def __init__(self, config, server, database):
        if not re.fullmatch(r"http://127\.0\.0\.1:[1-9][0-9]{0,4}", server):
            raise ValueError("use an explicit isolated loopback server and port")
        if not re.fullmatch(r"[a-z0-9][a-z0-9-]*", database):
            raise ValueError("invalid database name")
        self.config, self.server, self.name = config, server, database

    def cli(self, command, *args):
        return subprocess.run(["spacetime", f"--config-path={self.config}", command,
                               "-s", self.server, "-y", *args],
                              stdout=subprocess.PIPE, text=True, check=True, timeout=300).stdout

    def require_fresh(self):
        try:
            with urlopen(f"{self.server}/v1/database/{self.name}/identity", timeout=10):
                raise ValueError("destination database already exists")
        except HTTPError as exc:
            if exc.code != 404:
                raise

    def publish(self, wasm):
        self.cli("publish", "--delete-data=never", "-b", str(wasm), self.name)

    def read(self):
        data = {}
        for name in tables():
            result, = json.loads(self.cli("sql", "--format", "json", self.name,
                                          "SELECT * FROM " + name))
            fields = [e["name"]["some"] for e in result["schema"]["elements"]]
            data[name] = [dict(zip(fields, row, strict=True)) for row in result["rows"]]
        return data

    def load(self, rows):
        for name, (_, generated) in tables().items():
            if name in METADATA or not rows[name]:
                continue
            if name == "user_profiles":
                self.cli("call", self.name, "seed_user_profiles", json.dumps(rows[name]))
                continue
            key = "scheduled_id" if name.endswith("_timeouts") else "id"
            ceiling = max(row[key] for row in rows[name]) if generated else 0
            batch = []
            size = 0
            for row in rows[name]:
                encoded = json.dumps(row, separators=(",", ":"))
                if batch and size + len(encoded) > 96000:
                    self.cli("call", self.name, "load_" + name, "[" + ",".join(batch) + "]", str(ceiling))
                    batch, size, ceiling = [], 0, 0
                batch.append(encoded)
                size += len(encoded) + 1
            self.cli("call", self.name, "load_" + name, "[" + ",".join(batch) + "]", str(ceiling))


def notices(rows, home):
    folder = home / ".local/state/dispatch/first-resume"
    folder.mkdir(mode=0o700, parents=True, exist_ok=True)
    for table in ("agents", "orchestrators", "board_orchestrators"):
        for row in rows[table]:
            session = uuid.UUID(int=row["dispatch_session_id"][1])
            entity = ""
            for field in ("task_id", "epic_id"):
                if field in row:
                    entity += f" Your {field} is {uuid.UUID(int=row[field])}."
            with (folder / str(session)).open("x") as notice:
                notice.write(f"Dispatch has upgraded. Your session UUID is {session}.{entity} "
                             "Use full task and epic UUIDs for operations. Look up current session "
                             "UUIDs for message_send. Names are labels only. Ignore old numeric "
                             "IDs and name-based routing instructions.")


def cutover(source, destination, backup, home, loader):
    if (source.server, source.name) == (destination.server, destination.name):
        raise ValueError("source and destination must differ")
    destination.require_fresh()
    original = source.read()
    with backup.open("x") as out:
        json.dump(original, out)
        out.flush()
        os.fsync(out.fileno())
    verify(original, json.loads(backup.read_text()))
    converted = convert(original)
    destination.publish(loader)
    empty = destination.read()
    for name in empty:
        if name in METADATA:
            if len(empty[name]) != len(original[name]):
                raise ValueError(f"metadata count mismatch for {name}")
            if name == "store_owner" and original[name] != empty[name]:
                raise ValueError("publisher changed")
            converted[name] = empty[name]
        elif name == "user_profiles":
            # The first connection registers the publisher automatically.
            if not all(r["identity"] in {p["identity"] for p in original[name]} for r in empty[name]):
                raise ValueError("unexpected publisher profile")
        elif empty[name]:
            raise ValueError(f"destination {name} is not empty")
    destination.load(converted)
    destination.publish(Path("src/spacetime/module.wasm"))
    verify(converted, destination.read())
    verify(original, source.read())
    notices(converted, home)
    for name, rows in converted.items():
        print(f"{name}: {len(rows)} verified")
    print("Verified. Switch manually. Keep the stopped original store for rollback.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for arg in ("source", "destination", "database", "new-database", "config", "backup", "home"):
        parser.add_argument("--" + arg, required=True)
    parser.add_argument("--writers-stopped", action="store_true", required=True)
    args = parser.parse_args()
    os.umask(0o077)
    with tempfile.TemporaryDirectory() as tmp:
        cutover(Store(args.config, args.source, args.database),
                Store(args.config, args.destination, args.new_database),
                Path(args.backup), Path(args.home), build_loader(Path(tmp)))
