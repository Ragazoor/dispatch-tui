"""One-time, offline Dispatch UUID cutover. Requires Python 3.14 and spacetime.

`preflight` checks everything and changes nothing. `run` repeats the checks,
copies the numeric server directory into the work directory, starts that copy
and an empty server on loopback ports, converts, verifies and stops both.
"""
import argparse
import copy
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import socket
import subprocess
import sys
import time
import tomllib
import uuid
from urllib.request import urlopen
from urllib.error import HTTPError

ROOT = Path(__file__).resolve().parent.parent
MODULE = ROOT / "spacetime/module"
PRODUCTION_WASM = ROOT / "src/spacetime/module.wasm"
NUMERIC_COMMIT = "1a8abf7d"
SPACETIME_VERSION = "2.19."
CLI_TIMEOUT = 300
BUILD_TIMEOUT = 3600
START_TIMEOUT = 120
STOP_TIMEOUT = 60
METADATA = {"rules_version", "schema_version", "store_owner"}


class CutoverError(Exception):
    """A refusal or failure the operator reads; printed without a traceback."""


def shown(argv):
    return shlex.join(a if len(a) <= 120 else a[:60] + "…" for a in argv)


def run_tool(argv, *, timeout, **kwargs):
    try:
        result = subprocess.run(argv, stdin=subprocess.DEVNULL, capture_output=True,
                                text=True, timeout=timeout, **kwargs)
    except FileNotFoundError:
        raise CutoverError(f"{argv[0]} is not on PATH: {shown(argv)}") from None
    except subprocess.TimeoutExpired:
        raise CutoverError(f"timed out after {timeout}s: {shown(argv)}") from None
    if result.returncode:
        detail = (result.stderr.strip() + "\n" + result.stdout.strip()).strip()
        raise CutoverError(f"exit {result.returncode}: {shown(argv)}\n{detail[-4000:]}")
    return result.stdout


def mount_type(path):
    """Filesystem type of the mount holding path (or its nearest existing parent)."""
    path = existing_parent(path)
    best, kind = "", ""
    for line in Path("/proc/self/mounts").read_text().splitlines():
        _, point, fstype, *_ = line.split()
        point = point.replace("\\040", " ")
        if (path == Path(point) or Path(point) in path.parents) and len(point) > len(best):
            best, kind = point, fstype
    return kind


def existing_parent(path):
    path = Path(path).absolute()
    while not path.exists():
        path = path.parent
    return path.resolve()


def require_on_disk(path, what):
    if mount_type(path) in ("tmpfs", "ramfs"):
        raise CutoverError(f"{what} {path} is on a RAM-backed filesystem; use a directory on disk")


def require_module(path, what):
    path = Path(path)
    if not path.is_file():
        raise CutoverError(f"{what} {path} does not exist or is not a file")
    with path.open("rb") as wasm:
        if wasm.read(4) != b"\0asm":
            raise CutoverError(f"{what} {path} is not a wasm module")


def numeric_module_bytes():
    try:
        return subprocess.run(["git", "show", f"{NUMERIC_COMMIT}:src/spacetime/module.wasm"],
                              cwd=ROOT, stdin=subprocess.DEVNULL, capture_output=True,
                              check=True, timeout=60).stdout
    except (subprocess.CalledProcessError, FileNotFoundError, subprocess.TimeoutExpired) as exc:
        raise CutoverError(f"cannot read the numeric module from git commit {NUMERIC_COMMIT} "
                           f"in {ROOT}: {exc}") from None


def private_config(config, work):
    """Copy the publisher's CLI config into the work directory, mode 0600.

    The CLI rewrites the file it is given, and with no token it logs in afresh
    with a new identity per server. Only the copy is ever handed to it.
    """
    config = Path(config)
    config_ok(config)
    target = Path(work) / "cli.toml"
    fd = os.open(target, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    with os.fdopen(fd, "w") as out:
        out.write(config.read_text())
    return target


def config_identity(config):
    out = run_tool(["spacetime", f"--config-path={config}", "login", "show"], timeout=60)
    found = re.search(r"logged in as ([0-9a-f]{64})", out)
    if not found:
        raise CutoverError(f"publisher config {config} has no login: {out.strip()}")
    return found.group(1)


HISTORY = {"archived_tasks", "learnings", "learning_retrievals", "learning_verdicts",
           "orchestrator_log", "board_log", "task_changes"}


def upgrade_rows(rows):
    """Apply changes since numeric rules 113. The fresh loader already stamped current rules."""
    for task in rows.get("tasks", []):
        task["code_mode_off"] = False
    for agent in rows.get("agents", []):
        agent["waiting_on_approval"] = False
    for switch in rows.get("host_orchestrations", []):
        switch.update(last_closed_at="", closing_pending=False)
    for table in ("orchestrators", "board_orchestrators"):
        for session in rows.get(table, []):
            session["restart_asked_at"] = ""

    # Mirror retire_next_step_items: only open referenced items are resolved.
    next_steps = set()
    for epic in rows.get("epics", []):
        if epic["next_step_item_id"]:
            next_steps.add(epic["next_step_item_id"])
        epic.update(default_task_model="", ephemeral=epic["origin"] == "repo-group",
                    next_step_item_id=0)
    stamp = datetime.now(timezone.utc).replace(tzinfo=None).isoformat(" ", "milliseconds")
    for item in rows.get("waiting_items", []):
        if item["id"] in next_steps and not item["resolved_at"]:
            item["resolved_at"] = stamp


def convert_folds(value, epic_key):
    """Keep column-wide and per-section folds distinct. Leave unreadable entries inert."""
    def fold(entry):
        prefix, sep, key = entry.strip().rpartition("/")
        if sep and prefix.count("/") <= 1 and re.fullmatch(r"[0-9]+", key):
            return f"{prefix}/{epic_key(int(key))}"
        return entry
    return ",".join(fold(entry) for entry in value.split(","))


def convert(source):
    """SQL JSON rows, with optional values in their [tag,payload] representation."""
    target = copy.deepcopy(source)
    upgrade_rows(target)
    for table, terminal in (("dispatch_requests", ("dispatched", "failed")),
                            ("session_requests", ("done", "failed"))):
        if any(row["state"] not in terminal for row in source.get(table, [])):
            raise ValueError(f"drain {table} before converting")
    sessions = {"agents", "orchestrators", "board_orchestrators"}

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
    gone = {}

    for table, rows in target.items():
        def ref(kind, key, *, optional=False, historical=False):
            if key == 0 and (optional or table in HISTORY):
                return 0
            mapping = {"task": tasks, "epic": epics}.get(kind, {})
            if key not in mapping and (table in HISTORY or historical) and kind in ("task", "epic"):
                return gone.setdefault((kind, key), uuid.uuid7().int)
            live_only = table in ("work_package_links", "poll_owners", "task_watchers",
                                  "bookmarks", "unseen_tasks", "ready_marks")
            if key not in mapping or (kind == "task" and live_only and key not in live_tasks):
                raise ValueError(f"{table}: broken {kind} link {key}")
            return mapping[key]

        def saved_epic(key):
            return str(uuid.UUID(int=ref("epic", key, historical=True)))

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
                                ("tasks", "todos", "feed_requests", "waiting_items"))
                    removed_task = field == "task_id" and (
                        table == "waiting_items" or
                        (table == "feed_requests" and row["kind"] == "teardown"))
                    row[field] = ref(kind, row[field], optional=optional, historical=removed_task)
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
                        row[field] = str(uuid.UUID(int=ref("epic", int(row[field]))))
            if table == "settings" and row["key"] == "hidden_epics":
                row["value"] = json.dumps([saved_epic(n) for n in json.loads(row["value"])])
            if table == "settings" and row["key"] == "collapsed_epics":
                row["value"] = convert_folds(row["value"], saved_epic)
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



def tables():
    """Discover every persisted table, including private and scheduled tables."""
    result = {}
    pattern = r"#\[spacetimedb::table\(\s*accessor = (\w+).*?pub struct (\w+) \{(.*?)\n\}"
    for path in sorted((MODULE / "src").glob("*.rs")):
        for name, typ, body in re.findall(pattern, path.read_text(), re.S):
            result[name] = (typ, "#[auto_inc]" in body)
    return result


def toolchain():
    return tomllib.loads((ROOT / "rust-toolchain.toml").read_text())["toolchain"]["channel"]


def build_loader(directory):
    """Compile temporary publisher-only inserts. Never ship these in the board."""
    require_on_disk(directory, "loader build directory")
    root = Path(directory) / "loader"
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
    env = {k: v for k, v in os.environ.items() if k != "CARGO_TARGET_DIR"}
    env["RUSTUP_TOOLCHAIN"] = toolchain()
    run_tool(["cargo", "build", "--locked", "--release", "--manifest-path",
              str(root / "Cargo.toml"), "--target", "wasm32-unknown-unknown"],
             timeout=BUILD_TIMEOUT, env=env, cwd=root)
    return root / "target/wasm32-unknown-unknown/release/dispatch_spacetime_module.wasm"


class Store:
    def __init__(self, config, server, database):
        if not re.fullmatch(r"http://127\.0\.0\.1:[1-9][0-9]{0,4}", server):
            raise ValueError("use an explicit isolated loopback server and port")
        if not re.fullmatch(r"[a-z0-9][a-z0-9-]*", database):
            raise ValueError("invalid database name")
        self.config, self.server, self.name = config, server, database
        self.columns = {}

    def cli(self, command, *args):
        return run_tool(["spacetime", f"--config-path={self.config}", command,
                         "-s", self.server, "-y", *args], timeout=CLI_TIMEOUT)

    def require_fresh(self):
        try:
            with urlopen(f"{self.server}/v1/database/{self.name}/identity", timeout=10):
                raise CutoverError("destination database already exists")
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
            self.columns[name] = set(fields)
            data[name] = [dict(zip(fields, row, strict=True)) for row in result["rows"]]
        return data

    def load(self, rows):
        # Check against the empty destination's schema before the first insert.
        for name, records in rows.items():
            for index, row in enumerate(records, 1):
                difference = self.columns[name] ^ row.keys()
                if difference:
                    raise ValueError(f"{name} row {index}: loader column mismatch {sorted(difference)}")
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
    # This idempotent upgrade also runs on every rules change. A valid numeric
    # store already has its agents, so the exact row comparison must still hold.
    destination.cli("call", destination.name, "backfill_agents")
    destination.publish(PRODUCTION_WASM)
    verify(converted, destination.read())
    verify(original, source.read())
    notices(converted, home)
    for name, rows in converted.items():
        print(f"{name}: {len(rows)} verified")
    print("Verified. Switch manually. Keep the stopped original store for rollback.")


class Server:
    """A spacetime server this script starts on a loopback port, and stops."""

    def __init__(self, config, data_dir, port, log, keys=None):
        self.port, self.log = port, Path(log)
        self.pid_file = Path(data_dir) / "spacetime.pid"
        self.url = f"http://127.0.0.1:{port}"
        self.argv = ["spacetime", f"--config-path={config}", "start",
                     f"--listen-addr=127.0.0.1:{port}", f"--data-dir={data_dir}"]
        if keys:
            self.argv += [f"--jwt-priv-key-path={keys}/id_ecdsa",
                          f"--jwt-pub-key-path={keys}/id_ecdsa.pub"]
        self.argv.append("--non-interactive")
        self.process = None

    def __enter__(self):
        if port_in_use(self.port):
            raise CutoverError(f"port {self.port} is already in use")
        self.pid_file.unlink(missing_ok=True)
        out = self.log.open("a")
        try:
            self.process = subprocess.Popen(self.argv, stdin=subprocess.DEVNULL, stdout=out,
                                            stderr=out, start_new_session=True)
        except FileNotFoundError:
            raise CutoverError("spacetime is not on PATH") from None
        finally:
            out.close()
        deadline = time.monotonic() + START_TIMEOUT
        while not port_in_use(self.port):
            if self.process.poll() is not None:
                raise CutoverError(f"server exited ({self.process.returncode}): {shown(self.argv)}\n"
                                   f"{self.log.read_text()[-2000:]}")
            if time.monotonic() > deadline:
                self.stop()
                raise CutoverError(f"server did not listen within {START_TIMEOUT}s: "
                                   f"{shown(self.argv)}; log {self.log}")
            time.sleep(0.2)
        return self

    def stop(self):
        if self.process and self.process.poll() is None:
            self.process.terminate()
            try:
                self.process.wait(timeout=STOP_TIMEOUT)
            except subprocess.TimeoutExpired:
                self.process.kill()
                self.process.wait(timeout=STOP_TIMEOUT)

    def __exit__(self, *exc):
        self.stop()
        self.pid_file.unlink(missing_ok=True)


def free_port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


def port_in_use(port):
    with socket.socket() as sock:
        sock.settimeout(1)
        return sock.connect_ex(("127.0.0.1", port)) == 0


def processes():
    """(pid, argv, environ) for every readable process but this one and its parents."""
    skip, pid = set(), os.getpid()
    while pid > 1:
        skip.add(pid)
        try:
            pid = int(Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()[1])
        except (OSError, IndexError, ValueError):
            break
    found = []
    for entry in Path("/proc").iterdir():
        if not entry.name.isdigit() or int(entry.name) in skip:
            continue
        try:
            argv = (entry / "cmdline").read_bytes().decode(errors="replace").split("\0")
            raw = (entry / "environ").read_bytes().decode(errors="replace").split("\0")
        except OSError:
            continue
        if argv and argv[-1] == "":
            argv.pop()
        if argv:
            env = dict(item.split("=", 1) for item in raw if "=" in item)
            found.append((int(entry.name), argv, env))
    return found


def flag_values(argv, flag):
    values = []
    for i, arg in enumerate(argv):
        if arg.startswith(flag + "="):
            values.append(arg.split("=", 1)[1])
        elif arg == flag and i + 1 < len(argv):
            values.append(argv[i + 1])
    return values


AGENTS = {"claude", "codex"}


def writers(data_dir, server_dir, procs):
    """Processes that can write to this installation's store, with the reason."""
    data_dir, server_dir = Path(data_dir).resolve(), Path(server_dir).resolve()
    found = []
    for pid, argv, env in procs:
        line = f"pid {pid}: {shown(argv)[:200]}"
        names = {Path(a).name for a in argv[:2]}
        if names & AGENTS and env.get("DISPATCH_BOARD_DATA_DIR") \
                and Path(env["DISPATCH_BOARD_DATA_DIR"]).resolve() == data_dir:
            found.append(f"{line} (launched by the board)")
            continue
        if Path(argv[0]).name == "dispatch":
            own = next(iter(flag_values(argv, "--data-dir")), None) or env.get("DISPATCH_DATA_DIR")
            if not own:
                base = env.get("XDG_DATA_HOME") or os.path.join(env.get("HOME", "~"), ".local/share")
                own = os.path.join(base, "dispatch")
            if Path(own).expanduser().resolve() == data_dir:
                found.append(f"{line} (a dispatch process on this data directory)")
                continue
        if any(Path(d).resolve() == server_dir for d in flag_values(argv, "--data-dir")):
            found.append(f"{line} (a server on the server directory)")
    return found


def size_of(path):
    total = 0
    for folder, _, files in os.walk(path):
        for name in files:
            try:
                total += os.lstat(os.path.join(folder, name)).st_blocks * 512
            except OSError:
                pass
    return total


def preflight(opts):
    """Every reason the run must not start. Changes nothing."""
    problems = []

    def check(fn):
        try:
            fn()
        except CutoverError as exc:
            problems.append(str(exc))

    if sys.version_info < (3, 14):
        problems.append(f"Python 3.14 or newer is required; this is {sys.version.split()[0]}")
    work, server_dir, data_dir = Path(opts.work_dir), Path(opts.server_dir), Path(opts.data_dir)
    home = Path(opts.home)

    def tools():
        version = run_tool(["spacetime", "--version"], timeout=60)
        if f"tool version {SPACETIME_VERSION}" not in version:
            raise CutoverError(f"spacetime CLI {SPACETIME_VERSION}x is required; found: {version.strip()}")
    check(tools)

    channel = toolchain()

    def rust():
        env = dict(os.environ, RUSTUP_TOOLCHAIN=channel)
        run_tool(["cargo", "--version"], timeout=120, env=env)
        libdir = run_tool(["rustc", "--print", "target-libdir", "--target", "wasm32-unknown-unknown"],
                          timeout=120, env=env).strip()
        if not Path(libdir).is_dir():
            raise CutoverError(f"the wasm32-unknown-unknown target is not installed for "
                               f"toolchain {channel}: rustup target add wasm32-unknown-unknown "
                               f"--toolchain {channel}")
    check(rust)
    check(lambda: require_module(PRODUCTION_WASM, "production module"))
    if not (MODULE / "Cargo.lock").is_file():
        problems.append(f"module source {MODULE} is missing")
    check(lambda: config_ok(opts.config))

    parent = existing_parent(work)
    if work.exists():
        problems.append(f"work directory {work} already exists; use a new path")
    elif not os.access(parent, os.W_OK):
        problems.append(f"cannot create work directory {work}: {parent} is not writable")
    check(lambda: require_on_disk(work, "work directory"))
    if ROOT in work.absolute().parents:
        problems.append(f"work directory {work} is inside the checkout {ROOT}; put it outside")

    if not (server_dir / "control-db").is_dir():
        problems.append(f"{server_dir} is not a spacetime server directory (no control-db)")
    else:
        recorded = server_dir / "managed-module.sha256"
        expected = "sha256:" + hashlib.sha256(numeric_module_bytes()).hexdigest()
        found = recorded.read_text().strip() if recorded.is_file() else None
        if found is None:
            problems.append(f"{recorded} is missing; cannot tell which module the store runs")
        elif found != expected:
            problems.append(f"{recorded} records {found}, not the numeric "
                            f"module of {NUMERIC_COMMIT} ({expected}); this store is not the expected numeric store")
        if parent.stat().st_dev == server_dir.stat().st_dev:
            need = size_of(server_dir) * 2 + 4 * 2**30
            free = shutil.disk_usage(parent).free
            if free < need:
                problems.append(f"{parent} has {free >> 20} MiB free; need {need >> 20} MiB")
        else:
            problems.append(f"work directory {work} must be on the same filesystem as {server_dir} "
                            "so the switch is a rename")
    if not data_dir.is_dir():
        problems.append(f"data directory {data_dir} does not exist")

    notices_dir = home / ".local/state/dispatch/first-resume"
    if notices_dir.exists() and any(notices_dir.iterdir()):
        problems.append(f"{notices_dir} already holds notices; a fresh cutover needs it empty")
    elif not os.access(existing_parent(notices_dir), os.W_OK):
        problems.append(f"{existing_parent(notices_dir)} is not writable (first-resume notices)")

    for port, what in ((opts.source_port, "source"), (opts.destination_port, "destination"),
                       (opts.store_port, "the board's store"), (opts.board_port, "the board")):
        if port_in_use(port):
            problems.append(f"port {port} ({what}) is in use; stop what listens there "
                            f"(ss -ltnp 'sport = :{port}')")
    if len({opts.source_port, opts.destination_port, opts.store_port, opts.board_port}) != 4:
        problems.append("the source, destination, store and board ports must all differ")
    problems += [f"writer still running: {w}" for w in
                 writers(data_dir, server_dir, processes())]
    return problems


def config_ok(config):
    config = Path(config)
    if not config.is_file():
        raise CutoverError(f"publisher config {config} does not exist")
    try:
        token = tomllib.loads(config.read_text()).get("spacetimedb_token")
    except tomllib.TOMLDecodeError as exc:
        raise CutoverError(f"publisher config {config} is not valid TOML: {exc}") from None
    if not isinstance(token, str) or not token:
        raise CutoverError(f"publisher config {config} holds no spacetimedb_token; "
                           "pass the config of the identity that published the store")


def require_preflight(opts):
    problems = preflight(opts)
    if problems:
        raise CutoverError("preflight failed, nothing was changed:\n- " + "\n- ".join(problems))


def run(opts):
    require_preflight(opts)
    work = Path(opts.work_dir)
    work.mkdir(mode=0o700, parents=True)
    config = work / "cli.toml"
    try:
        private_config(opts.config, work)
        loader = build_loader(work)
        source_dir, new_dir = work / "source-server", work / "new-server"
        run_tool(["cp", "-a", "--reflink=auto", str(opts.server_dir), str(source_dir)], timeout=3600)
        identity = config_identity(config)
        with Server(config, source_dir, opts.source_port, work / "source-server.log") as old, \
             Server(config, new_dir, opts.destination_port, work / "new-server.log") as new:
            source = Store(config, old.url, "dispatch")
            owner = json.loads(source.cli("sql", "--format", "json", "dispatch",
                                          "SELECT * FROM store_owner"))[0]["rows"]
            if [re.findall(r"[0-9a-f]{64}", json.dumps(row)) for row in owner] != [[identity]]:
                raise CutoverError(f"publisher config {opts.config} is identity {identity}, but the "
                                   f"store's owner is {owner}; pass the owner's config")
            cutover(source, Store(config, new.url, "dispatch"), work / "backup.json",
                    Path(opts.home), loader)
        print(f"Converted server directory: {new_dir}")
    finally:
        config.unlink(missing_ok=True)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("action", choices=("preflight", "run"))
    for arg in ("data-dir", "server-dir", "work-dir", "config", "home"):
        parser.add_argument("--" + arg, required=True)
    for arg in ("source-port", "destination-port", "store-port", "board-port"):
        parser.add_argument("--" + arg, required=True, type=int)
    opts = parser.parse_args(argv)
    os.umask(0o077)
    try:
        if opts.action == "preflight":
            require_preflight(opts)
            print("Preflight passed.")
        else:
            run(opts)
    except (CutoverError, ValueError) as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main())
