import json
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import repair as m


class RepairTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.out = Path(tmp.name)
        cfg = self.out / "config.json"
        m.r.save(cfg, {"subscription": "test", "workspace": "test"})
        ctx = patch.multiple(
            m, CONFIG=cfg, QUEUE=self.out / "queue.json", ROOT=self.out
        )
        ctx.start()
        self.addCleanup(ctx.stop)
        self.row = {
            "signature": "a" * 24,
            "category": "http5xx",
            "service": m.GATEWAY,
            "route": "/about",
            "lastSeen": "2026-01-01T00:00:00Z",
            "occurrences": 2,
        }
        for side in ("before", "after"):
            m.r.save(
                self.out / (side + ".json"), {"passed": 4, "checks": list(range(20))}
            )
            m.r.save(
                self.out / (side + "-probe.json"),
                {
                    "guarded": side == "after",
                    "status": 404,
                    "errorsLogged": int(side == "before"),
                },
            )

    def scan(self, row):
        with patch.object(m.r, "cmd", return_value=json.dumps([row]).encode()):
            return m.scan()

    def test_new_page_failure_is_queued_and_deduped(self):
        state = self.scan(self.row)
        self.assertEqual(state["a" * 24]["status"], "queued")
        state["a" * 24]["status"] = "draft"
        m.r.save(m.QUEUE, state)
        self.assertEqual(self.scan(self.row), state)

    def test_context_joins_anonymous_traces_without_promoting_them_to_edits(self):
        key = self.row["signature"]
        row = self.row | {"category": "behavior", "reason": "NoOutput"}
        event = {
            "category": "timeline",
            "bucket": "2026-01-01T00:00:00Z",
            "service": m.GATEWAY,
            "component": "web",
            "occurrences": "5",
            "traces": json.dumps(["a" * 24]),
            "Log_s": "do not persist",
        }
        data = [
            row,
            event,
            event | {"service": "db"},
            event | {"service": "unrelated", "traces": []},
            event | {"bucket": "2026-01-01T00:30:00Z"},
        ]
        with patch.object(m.r, "cmd", return_value=json.dumps(data).encode()):
            state = m.scan()
        self.assertEqual(state[key]["status"], "needs reproducer")
        self.assertEqual(state[key]["signal"], "NoOutput")
        self.assertNotIn("do not persist", (self.out / "timeline.json").read_text())
        self.assertEqual(m.read(self.out / "scan.json")["scanned"], 20)
        result = m.context(key)
        self.assertEqual(
            [r["link"] for r in result], ["same workload", "shared correlation"]
        )
        self.assertNotIn("traces", result[1])

    def test_platform_warning_is_visible_but_never_an_edit(self):
        state = self.scan(
            self.row
            | {"category": "platform", "reason": "KEDAScalerFailed", "occurrences": 3}
        )
        self.assertEqual(state["a" * 24]["signal"], "KEDAScalerFailed")
        self.assertEqual(state["a" * 24]["status"], "needs reproducer")
        self.assertEqual(m.read(self.out / "scan.json")["platform"], 3)

    def test_nonactionable_and_untrusted(self):
        row = self.row | {"service": "another-app", "message": "secret"}
        state = self.scan(row)
        self.assertEqual(state["a" * 24]["status"], "needs reproducer")
        self.assertNotIn("secret", str(state))
        self.assertEqual(
            self.scan(self.row | {"route": "/../../foo", "signature": "b" * 24}), state
        )
        with self.assertRaises(ValueError):
            self.scan(self.row | {"signature": "../../bad"})

    def test_regression(self):
        m.r.save(self.out / "after.json", {"passed": 4, "checks": list(range(21))})
        with self.assertRaisesRegex(ValueError, "contract drift"):
            m.verify(self.out, "action")

    def test_must_reproduce(self):
        m.r.save(
            self.out / "before-probe.json",
            {"guarded": False, "status": 404, "errorsLogged": 0},
        )
        with self.assertRaisesRegex(ValueError, "did not reproduce"):
            m.verify(self.out, "action")

    def test_must_resolve(self):
        m.r.save(
            self.out / "after-probe.json",
            {"guarded": True, "status": 404, "errorsLogged": 1},
        )
        with self.assertRaisesRegex(ValueError, "fault remains"):
            m.verify(self.out, "action")

    def test_page_recovery(self):
        for side, code in [("before", 503), ("after", 200)]:
            m.r.save(
                self.out / (side + "-probe.json"),
                {
                    "guarded": side == "after",
                    "status": code,
                    "errorsLogged": int(side == "before"),
                },
            )
        with patch.object(m.r, "cmd", return_value=b"22"):
            self.assertEqual(m.verify(self.out, "http5xx")["regressions"], 0)

    def test_stale_and_scope(self):
        item = {
            "base": "old",
            "run": str(self.out),
            "category": "action",
            "service": m.GATEWAY,
            "files": [m.MIDDLEWARE, m.TOUR],
        }
        with (
            patch.object(m.r, "cmd", return_value=b"22"),
            patch.object(m.r, "current", return_value="new"),
            patch.object(m.r, "api") as api,
        ):
            with self.assertRaisesRegex(ValueError, "stale main"):
                m.publish("a" * 24, item)
            with self.assertRaisesRegex(ValueError, "patch scope"):
                m.publish("a" * 24, item | {"files": ["bad"]})
            api.assert_not_called()

    def test_page_only(self):
        with (
            patch.object(
                m.r,
                "api",
                side_effect=[
                    [{"sha": "a"}],
                    {"parents": [{"sha": "b"}], "files": [{}, {}]},
                ],
            ),
            self.assertRaisesRegex(ValueError, "isolated page"),
        ):
            m.page_patch(self.out, None, "a", self.row)

    def publish_fails(self, exc, **extra):
        item = {"status": "measured", "run": str(self.out)} | extra
        m.r.save(m.QUEUE, {"a": item})
        with patch.object(m, "publish", side_effect=exc):
            m.dispatch()
        return m.read(m.QUEUE)["a"]

    def test_network_failure_is_retried_then_held(self):
        gone = ValueError("gh exited 1")
        self.assertEqual(self.publish_fails(gone)["status"], "measured")
        with self.assertRaises(ValueError):
            self.publish_fails(gone, publish_tries=m.PUBLISH_TRIES - 1)
        self.assertEqual(m.read(m.QUEUE)["a"]["status"], "held")

    def test_moved_main_is_measured_again(self):
        stale = ValueError("stale main")
        self.assertEqual(self.publish_fails(stale)["status"], "queued")
        # A pushed branch needs a person, or the next run would call it proposed.
        (self.out / "patch.sha").write_text("a")
        with self.assertRaises(ValueError):
            self.publish_fails(stale)

    def test_failed_evidence_is_still_held(self):
        with self.assertRaises(ValueError):
            self.publish_fails(ValueError("did not reproduce"))
        self.assertEqual(m.read(m.QUEUE)["a"]["status"], "held")


if __name__ == "__main__":
    unittest.main()
