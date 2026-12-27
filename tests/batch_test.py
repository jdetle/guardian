import datetime as dt
from pathlib import Path
import sys
import tempfile
import unittest
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "src/work"))
from batch import capacity, execute, plan_for, timings, fingerprint_for


def task(name, cmd="pass", **kw):
    return dict(id=name, argv=[sys.executable, "-c", cmd], memory_mb=64, **kw)


class QueueTest(unittest.TestCase):
    def run_tasks(self, jobs, sample=lambda: (3, 1024, 1, "room")):
        import json
        with tempfile.TemporaryDirectory() as folder:
            out = Path(folder) / "run"
            ok = execute(plan_for(jobs), out, 3, 0, sample)
            data = json.loads((out/"status.json").read_text())
            return ok, {r["id"]: r for r in data["tasks"]}, data["peak"]

    def test_fanout(self):
        plan = plan_for([task("unit", shards=2, items=["a","b","c"]), task("gate", needs=["unit"])])
        self.assertEqual(plan["unit-1"]["argv"][-2:], ["a","c"])
        self.assertEqual(plan["unit-2"]["argv"][-1], "b")
        self.assertEqual(plan["gate"]["needs"], ["unit-1","unit-2"])

    def test_invalid(self):
        for jobs in [[task("x", needs=["x"])], [task("x", needs=["y"])],
                     [task("x"), task("x")], [task("../escape")], [task("a", surprise=True)]]:
            with self.assertRaises(ValueError):
                plan_for(jobs)

    def test_backfill(self):
        sleep = "import time; time.sleep(.15)"
        ok, rows, peak = self.run_tasks([task("low", sleep, lock="port"),
            task("high", sleep, priority=10, lock="port"), task("fill", sleep),
            task("verify", needs=["low", "high"])])
        self.assertTrue(ok)
        self.assertEqual(peak, 2)
        self.assertGreaterEqual(rows["low"]["start"], rows["high"]["start"] + rows["high"]["seconds"])
        self.assertGreaterEqual(rows["verify"]["start"], rows["low"]["start"] + rows["low"]["seconds"])

    def test_failed_dependency(self):
        ok, rows, _ = self.run_tasks([task("child", needs=["fail"]), task("fail", "exit(1)"),
                                      task("grandchild", needs=["child"]), task("independent")])
        self.assertFalse(ok)
        self.assertEqual(rows["independent"]["status"], "passed")
        self.assertEqual(rows["grandchild"]["status"], "blocked")

    def test_history(self):
        jobs = plan_for([task("short"), task("long")])
        report = dict(queue_sha256=fingerprint_for(jobs), tasks=[
            dict(id="short", status="passed", seconds=1),
            dict(id="long", status="passed", seconds=10)])
        with tempfile.TemporaryDirectory() as temp:
            import json
            out = Path(temp)/"history"
            self.assertTrue(execute(jobs, out, 1, 0, lambda: (1, 256, 1, ""), timings(jobs, report)))
            short, long = json.loads((out/"status.json").read_text())["tasks"]
            self.assertLess(long["start"],short["start"])
        with self.assertRaises(ValueError):
            timings(plan_for([task("other")]), report)
        report["tasks"][0]["status"]="failed"
        with self.assertRaises(ValueError):
            timings(jobs, report)

    def test_timeout(self):
        ok, rows, _ = self.run_tasks([task("slow","import time;time.sleep(20)",timeout=1)])
        self.assertFalse(ok)
        self.assertEqual(rows["slow"]["status"], "timeout")

    def test_limits(self):
        ok, rows, _ = self.run_tasks([task("big", heavy=True), task("small")],
                                     lambda:(2, 64, 0, "busy"))
        self.assertFalse(ok)
        self.assertEqual(rows["big"]["status"], "deferred")
        self.assertEqual(rows["small"]["status"], "passed")

    def test_pressure(self):
        b = dict.fromkeys(["cpu","memory","thermal","paging","disk"],"comfortable")
        b.update(active=1, heavy_limit=2, recovering=False, legacy_deny=False)
        s = dict(sampled_at="2026-01-01T00:00:00Z", resource_budget=b, pressure="clear",
                 memory_available_gb=2, cpu_cores=8, cpu_percent=25)
        now = dt.datetime(2026,1,1,tzinfo=dt.timezone.utc).timestamp()
        self.assertEqual(capacity(s,8,now)[:3],(6,1280,1))
        self.assertEqual(capacity(s,8,now+31)[0],0)
        b["paging"]="critical"
        self.assertEqual(capacity(s,8,now)[0],0)


if __name__ == "__main__":
    unittest.main()
