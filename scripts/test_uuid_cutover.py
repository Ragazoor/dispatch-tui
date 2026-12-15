"""Disposable tests for the one-time offline upgrade."""
import copy
import unittest
import uuid
from uuid_cutover import convert, verify


class Cutover(unittest.TestCase):
    def setUp(self):
        self.old = dict(
            tasks=[dict(id=4, epic_id=2, sort_order=[1, []], worktree="/repo/.worktrees/4-old")],
            epics=[dict(id=2, parent_epic_id=0, sort_order=[0, 8])],
            work_packages=[dict(id=6, sort_order=[1, []])],
            agents=[dict(task_id=4, tmux_window="")],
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

    def test_refusals(self):
        for table, field, value in [
            ("agents", "tmux_window", "live"), ("tasks", "epic_id", 12),
            ("dispatch_requests", "state", "provisioning"),
            ("session_requests", "state", "requested"),
            ("work_package_links", "item_id", 52),
            ("work_package_links", "item_id", 3),
        ]:
            rows = copy.deepcopy(self.old)
            rows[table][0][field] = value
            with self.assertRaises(ValueError, msg=table):
                convert(rows)


if __name__ == "__main__":
    unittest.main()
