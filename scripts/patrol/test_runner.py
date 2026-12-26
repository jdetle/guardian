import tempfile
import unittest
from unittest.mock import patch
from pathlib import Path
import runner as worker


class PatrolTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = root = Path(temp.name)
        self.patch = patch.object(worker, "ROOT", root)
        self.patch.start()
        self.addCleanup(self.patch.stop)
        self.plan = dict(
            repo="guardian",
            package="next",
            base="a" * 40,
            updates=[["next", "16.2.6", "16.5.3"]],
            old=["next 1"],
            new=[],
            changes=[],
        )
        worker.save(root / "plan.json", self.plan)
        self.result = dict(passed=1, checks=["visible"], tests=1, build=2, browser=3)
        for side in ("before", "after"):
            worker.save(root / (side + ".json"), self.result)
            (root / (side + ".webm")).write_bytes(b"X" * 1001)
            log = root / (side + "-logs")
            log.mkdir()
            (log / "tests").write_text("(pass) checkout [9.0ms]\n")

    def test_match(self):
        worker.compare(self.root)
        self.assertIn("-1 |", (self.root / "body.md").read_text())

    def test_missing_capture(self):
        (self.root / "after.webm").unlink()
        with self.assertRaises(OSError):
            worker.verify(self.root)

    def test_same_count_different_test(self):
        (self.root / "after-logs/tests").write_text("(pass) unrelated [8.0ms]\n")
        with self.assertRaises(ValueError):
            worker.verify(self.root)

    def test_new_advisory_with_equal_total(self):
        worker.save(self.root / "plan.json", dict(self.plan, new=["next 2"]))
        with self.assertRaises(ValueError):
            worker.verify(self.root)

    def test_changed_behavior(self):
        worker.save(self.root / "after.json", dict(self.result, checks=["invisible"]))
        with self.assertRaises(ValueError):
            worker.verify(self.root)

    def test_stale(self):
        with (
            patch.object(worker, "current", return_value="b" * 40),
            patch.object(worker, "api") as api,
        ):
            with self.assertRaises(ValueError):
                worker.publish(self.root)
            api.assert_not_called()

    def test_open_pr_blocks_publish(self):
        with (
            patch.object(worker, "current", return_value=self.plan["base"]),
            patch.object(worker, "pending", return_value=[1]),
            patch.object(worker, "api") as api,
        ):
            with self.assertRaises(ValueError):
                worker.publish(self.root)
            api.assert_not_called()

    def test_pause(self):
        (self.root / "paused").touch()
        with self.assertRaises(ValueError):
            worker.publish(self.root)

    def test_review_closed_advances_before_daily_scan(self):
        status = self.root / "guardian.json"
        worker.save(status, dict(status="waiting for review", next=10**12))
        with (
            patch.object(worker, "idle", return_value=True),
            patch.object(worker, "pending", return_value=[]),
            patch.object(worker, "checkout_main", return_value="a" * 40),
            patch.object(worker, "scan", return_value=[]) as scan,
        ):
            worker.tick("guardian")
            scan.assert_called_once()

    def test_open_review_does_not_repeat_registry_scan(self):
        worker.save(
            self.root / "guardian.json", dict(status="waiting for review", next=10**12)
        )
        with (
            patch.object(worker, "idle", return_value=True),
            patch.object(worker, "pending", return_value=[1]),
            patch.object(worker, "checkout_main") as checkout,
        ):
            worker.tick("guardian")
            checkout.assert_not_called()

    def test_busy_defers(self):
        with (
            patch.object(worker, "idle", return_value=False),
            patch.object(worker, "checkout_main") as checkout,
        ):
            worker.tick("guardian")
            checkout.assert_not_called()


if __name__ == "__main__":
    unittest.main()
