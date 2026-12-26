import json
import os
import subprocess
import tempfile
import unittest
from unittest.mock import patch
from pathlib import Path
import fixes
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

    def offers(self):
        return [
            dict(package="semiotic", updates=[["semiotic", "3.7.1", "3.15.3"]]),
            dict(package="react", updates=[["react", "19.2.6", "19.3.1"]]),
        ]

    def test_failed_update_lets_the_next_one_run(self):
        first, second = self.offers()
        worker.record_failure("guardian", first, "tree", "failed")
        queue = worker.choose("guardian", [first, second], "tree")
        self.assertEqual(queue, [second, first])
        worker.record_failure("guardian", first, "tree", "failed")
        self.assertEqual(worker.choose("guardian", [first, second], "tree"), [second])
        # A code change may have fixed it.
        self.assertEqual(
            worker.choose("guardian", [first, second], "new tree"), [first, second]
        )

    def trial(self, rows):
        dest = self.root / "run"

        def fake(tasks, directory):
            (directory / "queue").mkdir()
            worker.save(directory / "queue/status.json", {"tasks": rows})
            raise subprocess.CalledProcessError(1, "guardian")

        with patch.object(worker, "batch", fake):
            worker.attempt(self.root, dest, [])

    def test_only_the_candidate_is_blamed(self):
        ok = dict(id="guardian-before", status="passed")
        with self.assertRaises(worker.UpdateFailed):
            self.trial([ok, dict(id="guardian-after", status="failed", exit=1)])

    def test_broken_main_is_not_the_updates_fault(self):
        with self.assertRaises(subprocess.CalledProcessError):
            self.trial(
                [
                    dict(id="guardian-before", status="failed", exit=1),
                    dict(id="guardian-after", status="blocked"),
                ]
            )

    def test_busy_mac_is_not_a_failure(self):
        with self.assertRaises(worker.Deferred):
            self.trial([dict(id="guardian-after", status="failed", exit=75)])

    def test_excerpt_shows_why_a_test_failed(self):
        lines = ["quiet"] * 200 + ["expected blue"] + ["(fail) theme"] + ["later"] * 200
        (self.root / "after-logs/tests").write_text("\n".join(lines))
        self.assertIn("expected blue", worker.excerpt(self.root))

    def test_published_body_names_changed_files(self):
        path = self.root / "fix/s10/services/s10-console/lib/theme.generated.ts"
        path.parent.mkdir(parents=True)
        path.write_text("export {}")
        worker.compare(self.root)
        self.assertIn("theme.generated.ts", (self.root / "body.md").read_text())


class FixTest(unittest.TestCase):
    """Claude is replaced by a script that makes one edit."""

    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.source = self.root / "source"
        for name, text in {
            "web/lib/chart.ts": "export const size = 1;\n",
            "web/lib/chart.test.ts": "test\n",
            "web/lib/session.ts": "secret\n",
            "web/package.json": "{}\n",
        }.items():
            (self.source / name).parent.mkdir(parents=True, exist_ok=True)
            (self.source / name).write_text(text)
        self.outside = self.root / "private.txt"
        self.outside.write_text("private")
        modules = self.root / "after/web/node_modules"
        modules.mkdir(parents=True)
        (modules / "types.d.ts").write_text("types")
        (modules / "planted").symlink_to(self.outside)

    def run_with(self, script, ok=True):
        tools = self.root / "bin"
        tools.mkdir()
        (tools / "claude").write_text(
            "#!/bin/sh\ncat > /dev/null\n"
            + script
            + "\necho '"
            + json.dumps({"is_error": not ok, "result": "signed out"})
            + "'\n"
        )
        (tools / "claude").chmod(0o755)
        path = str(tools) + ":" + os.environ["PATH"]
        with patch.dict(os.environ, PATH=path):
            fixes.ask_claude(
                self.source, self.root, "web", [["three", "1", "2"]], "failed", "log"
            )

    def test_small_source_edit_is_kept(self):
        self.run_with("echo 'export const size = 2;' > lib/chart.ts")
        self.assertEqual(fixes.listed(self.root / "fix"), ["web/lib/chart.ts"])
        self.assertTrue((self.root / "ai-fix").exists())

    def test_planted_link_is_removed_and_types_stay(self):
        self.run_with("test ! -e node_modules/planted && cp node_modules/types.d.ts lib/new.ts")
        self.assertEqual(fixes.listed(self.root / "fix"), ["web/lib/new.ts"])
        self.assertEqual(self.outside.read_text(), "private")

    def refuse(self, script, why, ok=True):
        with self.assertRaisesRegex(ValueError, why):
            self.run_with(script, ok)
        self.assertEqual(fixes.listed(self.root / "fix"), [])

    def test_tests_cannot_be_edited(self):
        self.refuse("echo skip > lib/chart.test.ts", "protected file")

    def test_session_code_cannot_be_edited(self):
        self.refuse("echo open > lib/session.ts", "protected file")

    def test_package_file_cannot_be_edited(self):
        self.refuse("echo '{ }' > package.json", "protected file")

    def test_file_cannot_be_deleted(self):
        self.refuse("rm lib/chart.ts", "removes or renames")

    def test_link_cannot_be_added(self):
        self.refuse("ln -s ../../../private.txt lib/x.ts", "unusable edit")

    def test_silenced_error_is_refused(self):
        self.refuse("echo '// @ts-ignore' >> lib/chart.ts", "hides a problem")

    def test_rewrite_is_refused(self):
        self.refuse("seq 1 400 > lib/chart.ts", "too large")

    def test_no_change_is_reported(self):
        self.refuse("true", "no safe fix")

    def test_signed_out_claude_is_reported(self):
        self.refuse("true", "signed out", ok=False)

    def test_off_until_the_owner_turns_it_on(self):
        self.assertFalse(fixes.enabled(self.root))


if __name__ == "__main__":
    unittest.main()
