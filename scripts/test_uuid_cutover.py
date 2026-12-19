"""Disposable tests for the one-time offline upgrade."""
import argparse
import copy
import hashlib
import json
import os
from pathlib import Path
import socket
import stat
import subprocess
import tempfile
import unittest
from unittest import mock
import uuid

import rehearse_uuid_cutover
import uuid_cutover
from uuid_cutover import CutoverError, Store, convert, free_port, verify


class Cutover(unittest.TestCase):
    def setUp(self):
        self.old = dict(
            tasks=[dict(id=4, epic_id=2, sort_order=[1, []], worktree="/repo/.worktrees/4-old")],
            epics=[dict(id=2, parent_epic_id=0, sort_order=[0, 8], origin="", next_step_item_id=0)],
            work_packages=[dict(id=6, sort_order=[1, []])],
            agents=[dict(task_id=4, tmux_window="old-window")],
            orchestrators=[dict(epic_id=2, tmux_window="")],
            archived_tasks=[dict(id=i, epic_id=12, epic_title="Deleted") for i in [3, 5]],
            session_requests=[dict(task_id=4, state="done")],
            dispatch_requests=[dict(task_id=4, state="dispatched")],
            subscriptions=[dict(id="owner/2", subscriber="owner", epic_id=2)],
            work_package_links=[dict(id="6/task/4", work_package_id=6, kind="task", item_id=4)],
        )

    def test_convert(self):
        before = copy.deepcopy(self.old)
        rows = convert(self.old)
        self.assertEqual(self.old, before)
        task = rows["tasks"][0]
        self.assertEqual(task["migrated_worktree"], task["worktree"])
        self.assertEqual(rows["orchestrators"][0]["migrated_directory"], "epic-2")
        self.assertEqual(rows["agents"][0]["tmux_window"], "old-window")
        self.assertIs(rows["agents"][0]["waiting_on_approval"], False)
        self.assertEqual(rows["session_requests"][0]["task_id"], task["id"])
        self.assertEqual(rows["dispatch_requests"][0]["task_id"], task["id"])
        self.assertEqual(rows["work_package_links"][0]["id"], f'6/task/{task["id"]}')
        self.assertEqual(task["epic_id"], rows["epics"][0]["id"])
        self.assertEqual(rows["subscriptions"][0]["id"], f'owner/{task["epic_id"]}')
        self.assertEqual(rows["archived_tasks"][0]["epic_id"], rows["archived_tasks"][1]["epic_id"])
        self.assertEqual(rows["archived_tasks"][1]["epic_title"], "Deleted")
        self.assertEqual(len(rows["epics"]), 1)
        ids = [task["id"], task["epic_id"], rows["archived_tasks"][0]["epic_id"],
               rows["agents"][0]["dispatch_session_id"][1], rows["orchestrators"][0]["dispatch_session_id"][1]]
        self.assertEqual(len(set(ids)), len(ids))
        self.assertTrue(all(uuid.UUID(int=i).version == 7 for i in ids))
        self.assertEqual([rows[k][0]["sort_order"] for k in ("tasks", "work_packages", "epics")],
                         [[0, 4], [0, 6], [0, 8]])
        verify(rows, copy.deepcopy(rows))
        for table in rows:
            broken = copy.deepcopy(rows)
            broken[table].clear()
            with self.assertRaises(ValueError):
                verify(rows, broken)
        broken = copy.deepcopy(rows)
        broken["tasks"][0]["epic_id"] = 0
        with self.assertRaises(ValueError):
            verify(rows, broken)

    def test_history_keeps_links_to_deleted_records(self):
        old = copy.deepcopy(self.old)
        old.update(
            learnings=[dict(source_task_id=[0, 40], scope="epic", scope_ref=[0, "13"])],
            learning_retrievals=[dict(task_id=40), dict(task_id=40), dict(task_id=4)],
            orchestrator_log=[dict(epic_id=2, task_id=41)],
            learning_verdicts=[dict(task_id=0)],
            task_changes=[dict(task_id=41, field="epic", from_value="13", to_value="2")],
        )
        rows = convert(old)
        deleted_task = rows["learning_retrievals"][0]["task_id"]
        self.assertEqual(rows["learning_retrievals"][1]["task_id"], deleted_task)
        self.assertEqual(rows["learnings"][0]["source_task_id"][1], deleted_task)
        self.assertEqual(rows["learning_retrievals"][2]["task_id"], rows["tasks"][0]["id"])
        deleted_epic = str(uuid.UUID(int=rows["archived_tasks"][0]["epic_id"]))
        self.assertNotEqual(rows["learnings"][0]["scope_ref"][1], deleted_epic)
        self.assertEqual(rows["task_changes"][0]["from_value"], rows["learnings"][0]["scope_ref"][1])
        self.assertEqual(rows["task_changes"][0]["task_id"], rows["orchestrator_log"][0]["task_id"])
        self.assertEqual(uuid.UUID(int=deleted_task).version, 7)
        self.assertEqual(rows["learning_verdicts"][0]["task_id"], 0)

    def test_current_fields_and_next_step_upgrade(self):
        old = self.old
        old["epics"].extend(dict(old["epics"][0], id=i, origin="repo-group", next_step_item_id=i)
                            for i in (6, 7, 8))
        old["host_orchestrations"] = [dict(epic_id=2)]
        old["board_orchestrators"] = [dict(id=1)]
        old["waiting_items"] = [dict(id=i, epic_id=2, task_id=0, resolved_at=stamp)
                                for i, stamp in [(6, ""), (7, "already"), (9, "")]]
        rows = convert(old)
        self.assertFalse(rows["tasks"][0]["code_mode_off"])
        self.assertEqual([e["ephemeral"] for e in rows["epics"]], [False, True, True, True])
        for epic in rows["epics"]:
            self.assertEqual(epic["default_task_model"], "")
            self.assertEqual(epic["next_step_item_id"], 0)
            self.assertEqual(epic["parent_epic_id"], 0)
        switch, = rows["host_orchestrations"]
        self.assertFalse(switch["closing_pending"])
        self.assertEqual(switch["last_closed_at"], "")
        for table in ("orchestrators", "board_orchestrators"):
            self.assertEqual(rows[table][0]["restart_asked_at"], "")
        resolved, prior, unrelated = rows["waiting_items"]
        self.assertRegex(resolved["resolved_at"], r"^\d{4}-\d\d-\d\d \d\d:\d\d:\d\d\.\d{3}$")
        self.assertEqual(prior["resolved_at"], "already")
        self.assertEqual(unrelated["resolved_at"], "")
        self.assertEqual(resolved["task_id"], 0)

    def test_removed_task_is_history_only_for_teardowns_and_retained_questions(self):
        self.old.update(
            feed_requests=[dict(kind="teardown", state="done", task_id=42, epic_id=0)],
            waiting_items=[dict(id=1, task_id=42, epic_id=2, resolved_at="")],
            learnings=[dict(source_task_id=[0, 42], scope="global"),
                       dict(source_task_id=[1, []], scope="global")])
        rows = convert(self.old)
        gone = rows["feed_requests"][0]["task_id"]
        self.assertEqual(uuid.UUID(int=gone).version, 7)
        self.assertEqual(rows["waiting_items"][0]["task_id"], gone)
        self.assertEqual(rows["waiting_items"][0]["resolved_at"], "")
        self.assertEqual(rows["learnings"][0]["source_task_id"], [0, gone])
        self.assertEqual(rows["learnings"][1]["source_task_id"], [1, []])
        self.assertEqual(len(rows["tasks"]), 1)
        for table in ("waiting_items", "feed_requests"):
            with self.subTest(table=table):
                source = copy.deepcopy(self.old)
                source[table][0]["epic_id"] = 42
                with self.assertRaisesRegex(ValueError, f"{table}: broken epic link 42"):
                    convert(source)
        self.old["bookmarks"] = [dict(subscriber="owner", task_id=42)]
        with self.assertRaisesRegex(ValueError, "bookmarks: broken task link 42"):
            convert(self.old)

    def test_saved_folds_and_hidden_epics_share_live_and_deleted_keys(self):
        self.old["settings"] = [
            dict(key="collapsed_epics", value="running/active/2,review/2,review/12,invalid"),
            dict(key="hidden_epics", value="[2,12]"),
        ]
        rows = convert(self.old)
        live = str(uuid.UUID(int=rows["epics"][0]["id"]))
        gone = str(uuid.UUID(int=rows["archived_tasks"][0]["epic_id"]))
        folds, hides = rows["settings"]
        self.assertEqual(folds["value"], f"running/active/{live},review/{live},review/{gone},invalid")
        self.assertEqual(json.loads(hides["value"]), [live, gone])

    def test_refusals(self):
        for table, field, value in [
            ("tasks", "epic_id", 12),
            ("dispatch_requests", "state", "provisioning"),
            ("session_requests", "state", "requested"),
            ("work_package_links", "item_id", 52),
            ("work_package_links", "item_id", 3),
        ]:
            rows = copy.deepcopy(self.old)
            rows[table][0][field] = value
            with self.assertRaises(ValueError, msg=table):
                convert(rows)



def no_processes(*args, **kwargs):
    raise AssertionError(f"no process may start: {args}")


class ModulePath(unittest.TestCase):
    def test_missing_module_fails_before_any_process(self):
        with tempfile.TemporaryDirectory() as tmp, \
                mock.patch.object(subprocess, "run", no_processes), \
                mock.patch.object(subprocess, "Popen", no_processes):
            for path in ("path/to/numeric-module.wasm", tmp):
                with self.assertRaisesRegex(CutoverError, path):
                    rehearse_uuid_cutover.rehearse(Path(tmp) / "work", Path(path))
            self.assertFalse((Path(tmp) / "work").exists())

    def test_a_file_that_is_not_wasm_is_refused(self):
        with tempfile.TemporaryDirectory() as tmp, \
                mock.patch.object(subprocess, "run", no_processes):
            fake = Path(tmp) / "module.wasm"
            fake.write_text("not a module")
            with self.assertRaisesRegex(CutoverError, "not a wasm module"):
                rehearse_uuid_cutover.rehearse(Path(tmp) / "work", fake)


class LoaderBuild(unittest.TestCase):
    def test_a_ram_backed_directory_is_refused(self):
        with tempfile.TemporaryDirectory() as tmp, \
                mock.patch.object(uuid_cutover, "mount_type", return_value="tmpfs"), \
                mock.patch.object(subprocess, "run", no_processes):
            with self.assertRaisesRegex(CutoverError, "RAM-backed"):
                uuid_cutover.build_loader(Path(tmp))

    def test_mount_type_reads_the_mount_table(self):
        self.assertEqual(uuid_cutover.mount_type(Path("/proc/self")), "proc")

    def test_it_builds_inside_the_given_directory_with_the_pinned_toolchain(self):
        calls = []
        with tempfile.TemporaryDirectory() as tmp, \
                mock.patch.object(uuid_cutover, "mount_type", return_value="btrfs"), \
                mock.patch.object(uuid_cutover, "run_tool",
                                  lambda argv, **kw: calls.append((argv, kw))), \
                mock.patch.dict(os.environ, CARGO_TARGET_DIR="/tmp/elsewhere"):
            wasm = uuid_cutover.build_loader(Path(tmp))
            self.assertTrue(wasm.is_relative_to(Path(tmp)))
            (argv, kw), = calls
            self.assertIn(str(Path(tmp) / "loader/Cargo.toml"), argv)
            self.assertNotIn("CARGO_TARGET_DIR", kw["env"])
            self.assertEqual(kw["env"]["RUSTUP_TOOLCHAIN"], uuid_cutover.toolchain())
            self.assertIn("pub fn load_tasks", (Path(tmp) / "loader/src/lib.rs").read_text())


class Cli(unittest.TestCase):
    def fake_spacetime(self, tmp, body):
        tool = Path(tmp) / "spacetime"
        tool.write_text("#!/bin/sh\n" + body + "\n")
        tool.chmod(0o755)
        return mock.patch.dict(os.environ, PATH=f"{tmp}:{os.environ['PATH']}")

    def test_loader_refuses_sparse_rows_before_inserting_any_table(self):
        store = Store("unused", "http://127.0.0.1:3099", "test")
        schema = {"elements": [{"name": {"some": field}} for field in ("id", "epic_id")]}
        with mock.patch.object(uuid_cutover, "tables", return_value={"tasks": ("Task", False)}), \
                mock.patch.object(store, "cli", return_value=json.dumps([dict(schema=schema, rows=[])])) as cli:
            store.read()
            with self.assertRaisesRegex(ValueError, "tasks.*epic_id"):
                store.load({"tasks": [dict(id=1, epic_id=0), dict(id=2)]})
            self.assertEqual(cli.call_count, 1)

    def test_a_hanging_call_times_out_with_the_command(self):
        with tempfile.TemporaryDirectory() as tmp, self.fake_spacetime(tmp, "read line; exec sleep 30"), \
                mock.patch.object(uuid_cutover, "CLI_TIMEOUT", 1):
            store = Store(Path(tmp) / "cli.toml", "http://127.0.0.1:3099", "dispatch")
            with self.assertRaisesRegex(CutoverError, r"timed out after 1s: spacetime .*sql"):
                store.cli("sql", "dispatch", "SELECT 1")

    def test_a_failed_call_reports_its_output(self):
        with tempfile.TemporaryDirectory() as tmp, \
                self.fake_spacetime(tmp, "echo 'Could not save config file' >&2; exit 1"):
            store = Store(Path(tmp) / "cli.toml", "http://127.0.0.1:3099", "dispatch")
            with self.assertRaisesRegex(CutoverError, "(?s)exit 1: spacetime.*Could not save"):
                store.cli("publish", "dispatch")


class PublisherConfig(unittest.TestCase):
    def test_the_copy_is_private_and_the_original_untouched(self):
        with tempfile.TemporaryDirectory() as tmp:
            original = Path(tmp) / "cli.toml"
            original.write_text('spacetimedb_token = "abc"\n')
            original.chmod(0o644)
            work = Path(tmp) / "work"
            work.mkdir()
            copy_path = uuid_cutover.private_config(original, work)
            self.assertEqual(copy_path, work / "cli.toml")
            self.assertEqual(stat.S_IMODE(copy_path.stat().st_mode), 0o600)
            self.assertEqual(copy_path.read_text(), original.read_text())
            with self.assertRaises(FileExistsError):
                uuid_cutover.private_config(original, work)

    def test_missing_or_tokenless_configs_are_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            config = Path(tmp) / "cli.toml"
            with self.assertRaisesRegex(CutoverError, "does not exist"):
                uuid_cutover.private_config(config, Path(tmp))
            config.write_text('default_server = "local"\n')
            with self.assertRaisesRegex(CutoverError, "no spacetimedb_token"):
                uuid_cutover.private_config(config, Path(tmp))


class Writers(unittest.TestCase):
    def test_only_processes_on_this_installation_count(self):
        home = "/home/op"
        data, server = f"{home}/.local/share/dispatch", f"{home}/.local/share/dispatch/spacetime"
        procs = [
            (1, ["/home/op/.local/bin/claude", "--chrome-native-host"], {"HOME": home}),
            (2, ["claude", "--name", "kojo"], {"DISPATCH_BOARD_DATA_DIR": data}),
            (8, ["/usr/lib/jvm/java-25-openjdk/bin/java", "-jar", "x"], {"DISPATCH_BOARD_DATA_DIR": data}),
            (9, ["codex", "resume", "abc"], {"DISPATCH_BOARD_DATA_DIR": data}),
            (3, ["/home/op/.cargo/bin/dispatch", "tui"], {"HOME": home}),
            (4, ["dispatch", "--data-dir", "/lab/data", "tui"], {"HOME": home}),
            (5, ["spacetimedb-standalone", "start", "--data-dir", "/x", f"--data-dir={server}"], {}),
            (6, ["spacetimedb-standalone", "start", "--data-dir=/lab/data/spacetime"], {}),
            (7, ["dispatch", "board-pane"], {"HOME": home, "DISPATCH_DATA_DIR": data}),
        ]
        found = uuid_cutover.writers(data, server, procs)
        self.assertEqual([w.split(":")[0] for w in found], ["pid 2", "pid 9", "pid 3", "pid 5", "pid 7"])

    def test_this_machine_today_is_read(self):
        with subprocess.Popen(["sleep", "30"], env={"DISPATCH_BOARD_DATA_DIR": "/x"}) as child:
            try:
                found = {pid: (argv, env) for pid, argv, env in uuid_cutover.processes()}
            finally:
                child.kill()
        self.assertNotIn(os.getpid(), found)
        self.assertNotIn(os.getppid(), found)
        self.assertEqual(found[child.pid], (["sleep", "30"], {"DISPATCH_BOARD_DATA_DIR": "/x"}))


class Preflight(unittest.TestCase):
    def setUp(self):
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.root = root
        self.server = root / "data/spacetime"
        (self.server / "control-db").mkdir(parents=True)
        self.numeric = b"\0asm numeric"
        (self.server / "managed-module.sha256").write_text(
            "sha256:" + hashlib.sha256(self.numeric).hexdigest() + "\n")
        (root / "cli.toml").write_text('spacetimedb_token = "abc"\n')
        (root / "home").mkdir()
        self.opts = argparse.Namespace(
            data_dir=str(root / "data"), server_dir=str(self.server), work_dir=str(root / "work"),
            config=str(root / "cli.toml"), home=str(root / "home"),
            source_port=free_port(), destination_port=free_port(), store_port=free_port(),
            board_port=free_port())
        tools = {"spacetime": "spacetimedb tool version 2.19.0;", "cargo": "cargo 1",
                 "rustc": str(root)}
        self.procs = []
        for patch in (
            mock.patch.object(uuid_cutover, "run_tool", lambda argv, **kw: tools[argv[0]]),
            mock.patch.object(uuid_cutover, "numeric_module_bytes", lambda: self.numeric),
            mock.patch.object(uuid_cutover, "mount_type", return_value="btrfs"),
            mock.patch.object(uuid_cutover, "processes", lambda: self.procs),
        ):
            self.enterContext(patch)

    def test_a_ready_installation_passes(self):
        self.assertEqual(uuid_cutover.preflight(self.opts), [])

    def test_each_problem_is_named(self):
        root = self.root
        Path(self.opts.work_dir).mkdir()
        notices = root / "home/.local/state/dispatch/first-resume"
        notices.mkdir(parents=True)
        (notices / "old").write_text("x")
        (self.server / "managed-module.sha256").write_text("sha256:other\n")
        Path(self.opts.config).write_text("")
        with socket.socket() as busy:
            busy.bind(("127.0.0.1", self.opts.store_port))
            busy.listen()
            self.procs = [(9, ["dispatch", "tui"], {"DISPATCH_DATA_DIR": self.opts.data_dir})]
            problems = uuid_cutover.preflight(self.opts)
        text = "\n".join(problems)
        for expected in ("already exists", "first-resume", "not the numeric module",
                         "no spacetimedb_token", f"port {self.opts.store_port}",
                         "writer still running: pid 9"):
            self.assertIn(expected, text)

    def test_a_ram_backed_work_directory_is_refused(self):
        with mock.patch.object(uuid_cutover, "mount_type", return_value="tmpfs"):
            self.assertIn("RAM-backed", "\n".join(uuid_cutover.preflight(self.opts)))

    def test_missing_tools_are_named(self):
        def missing(argv, **kw):
            raise CutoverError(f"{argv[0]} is not on PATH")
        with mock.patch.object(uuid_cutover, "run_tool", missing):
            text = "\n".join(uuid_cutover.preflight(self.opts))
        self.assertIn("spacetime is not on PATH", text)
        self.assertIn("cargo is not on PATH", text)


if __name__ == "__main__":
    unittest.main()
