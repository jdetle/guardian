#!/usr/bin/env python3
"""guardian-cloud: prices, the hook's answers, the pull request diff and the rules over Azure data.

No network and no real ~/.guardian: every test uses a scratch directory and made-up answers.
"""
import datetime as dt
import importlib.util
import json
import os
import subprocess
import sys
import tempfile
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SCRATCH = tempfile.TemporaryDirectory()
os.environ["GUARDIAN_DIR"] = SCRATCH.name
os.environ["GUARDIAN_CLOUD_NO_REFRESH"] = "1"
# A cache file in hooks/ would fail the check that every hook file is in the binary.
sys.dont_write_bytecode = True
spec = importlib.util.spec_from_file_location("cloud", os.path.join(ROOT, "hooks", "guardian-cloud.py"))
cloud = importlib.util.module_from_spec(spec)
spec.loader.exec_module(cloud)
HELLO = "mcr.microsoft.com/azuredocs/containerapps-helloworld:latest"


def now():
    return dt.datetime.now(dt.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def ask(command, fmt="claude", **more):
    out = cloud.gate(fmt, dict({"tool_name": "Bash", "tool_input": {"command": command}}, **more))
    if out is None:
        return "silent", ""
    body = out["hookSpecificOutput"]
    return body.get("permissionDecision", "context"), body.get("permissionDecisionReason") or body["additionalContext"]


class Base(unittest.TestCase):
    def setUp(self):
        for f in os.listdir(SCRATCH.name):
            os.unlink(os.path.join(SCRATCH.name, f))

    def snapshot(self, rate=50, **more):
        cloud.save(cloud.POLICY, {"monthly_budget": 100})
        cloud.save(cloud.SNAPSHOT, dict({"at": now(), "runRate": rate, "findings": [], "resources": []}, **more))


class Prices(Base):
    def test_the_container_rate_matches_a_real_bill(self):
        got = cloud.price_app("a", 1, 2, 1, 1)
        self.assertAlmostEqual(got["ceiling"], 78.9, delta=0.5)

    def test_a_job_every_ten_minutes_that_hangs(self):
        got = cloud.price_job("pull", 0.5, 1, "*/10 * * * *", 600)
        self.assertAlmostEqual(got["ceiling"], 39.4, delta=0.5)

    def test_schedules(self):
        for cron, runs in (("*/5 * * * *", 8755), ("0 * * * *", 730), ("0 3 * * *", 30.4), ("0 0 1 1 *", 0.08), ("0 9 * * 1-5", 21.7)):
            self.assertAlmostEqual(cloud.runs_a_month(cron), runs, delta=max(runs * 0.01, 0.01), msg=cron)
        self.assertIsNone(cloud.runs_a_month("@daily"))

    def test_an_unknown_price_is_never_zero(self):
        self.assertIsNone(cloud.price_postgres("x", "Standard_Z9")["floor"])
        self.assertIsNone(cloud.price_command("az redisenterprise create -n c")[0]["floor"])
        self.assertIn("price unknown", cloud.price_text(cloud.price_command("az aks create -n c")[0]))


class Gate(Base):
    def test_costly_and_unknown_commands_ask(self):
        self.snapshot()
        for c in ("az containerapp create -n a --cpu 1 --memory 2Gi --min-replicas 1",
                  "az postgres flexible-server create -n db --sku-name Standard_B1ms",
                  "az deployment group create -g rg -f main.bicep",
                  "cd infra && terraform apply -auto-approve",
                  "FOO=1 sudo az acr create -n r --sku Premium",
                  "bash -lc 'az aks create -n big'",
                  "for i in 1 2; do az vm create -n v$i; done",
                  "az containerapp create -n a \\\n  --cpu 2 --memory 4Gi \\\n  --min-replicas 2"):
            self.assertEqual(ask(c)[0], "ask", c)

    def test_sample_images_always_ask(self):
        self.snapshot()
        kind, text = ask("az containerapp job create -n pull --image %s --cron-expression '*/10 * * * *' --cpu 0.25 --memory 0.5Gi" % HELLO)
        self.assertEqual(kind, "ask")
        self.assertIn("sample image", text)
        self.assertEqual(ask("az containerapp update -n a --image " + HELLO)[0], "ask")

    def test_cheap_changes_only_say_the_price(self):
        self.snapshot()
        kind, text = ask("az containerapp create -n a --cpu 0.25 --memory 0.5Gi --min-replicas 0")
        self.assertEqual(kind, "context")
        self.assertIn("scales to zero", text)

    def test_over_budget_any_added_cost_asks(self):
        self.snapshot(rate=400)
        self.assertEqual(ask("az containerapp create -n a --cpu 0.25 --memory 0.5Gi --min-replicas 1")[0], "ask")

    def test_silent_when_nothing_is_added(self):
        self.snapshot(rate=400, resources=[{"name": "a", "size": {"cpu": 1, "gib": 2, "min": 1, "max": 2}}])
        for c in ("az containerapp list", "az containerapp update -n a --min-replicas 0", "az containerapp update -n a --image mine:v2",
                  "az containerapp update -n a --cpu 0.5 --memory 1Gi", "az containerapp delete -n a", "terraform plan", "ls",
                  "git commit -m 'run az aks create later'", "echo az aks create", "grep -rn 'az vm create' docs",
                  "cat > notes.md <<'EOF'\naz aks create -n x\nEOF", "az aks create --help"):
            self.assertEqual(ask(c)[0], "silent", c)

    def test_a_line_it_cannot_read_still_asks(self):
        self.snapshot()
        self.assertEqual(ask("az vm create -n 'oops")[0], "ask")

    def test_it_never_allows_and_codex_gets_a_refusal(self):
        self.snapshot()
        self.assertEqual(ask("az aks create -n x", "codex")[0], "deny")
        self.assertEqual(ask("az aks create -n x", tool_name="Read")[0], "silent")
        with open(os.path.join(ROOT, "hooks", "guardian-cloud.py")) as f:
            self.assertNotIn('"allow"', f.read().split('"""', 2)[2])

    def test_no_reading_is_unknown(self):
        self.assertIn("unknown", ask("az aks create -n x")[1])


class Banner(Base):
    def test_over_budget_comes_first_and_names_the_worst(self):
        self.snapshot(rate=640, findings=[cloud.finding("sample", "critical", "job pull runs Microsoft's sample image", 22.4, "pull", "x")])
        text = cloud.banner()
        self.assertTrue(text.startswith("CLOUD BILL OVER BUDGET"))
        self.assertIn("$640", text)
        self.assertIn("job pull", text)

    def test_quiet_when_nobody_uses_it(self):
        self.assertEqual(cloud.banner(), "")

    def test_a_good_month_is_one_line(self):
        self.snapshot(rate=60)
        self.assertEqual(cloud.banner(), "CLOUD BILL: The bill runs at $60 a month, under its $100 ceiling.")

    def test_the_files_are_private(self):
        self.snapshot()
        self.assertEqual(os.stat(cloud.SNAPSHOT).st_mode & 0o077, 0)


BICEP = """param img string = '%s'
param cpu string = '0.5'
resource app 'Microsoft.App/containerApps@2024-03-01' = {
  properties: { template: {
    containers: [ { image: img
      resources: { cpu: json(cpu)
        memory: '1Gi' } } ]
    scale: { minReplicas: %d
      maxReplicas: 2 } } }
}
"""


class PullRequest(Base):
    def repo(self, before, after):
        d = tempfile.TemporaryDirectory()
        self.addCleanup(d.cleanup)

        def git(*a):
            subprocess.run(["git", "-C", d.name, "-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"] + list(a), check=True, capture_output=True)
        git("init", "-q", "-b", "main")
        os.makedirs(d.name + "/infra")
        for text, name in ((before, "one"), (after, "two")):
            for path, body in text.items():
                with open(os.path.join(d.name, path), "w") as f:
                    f.write(body)
            git("add", "-A")
            git("commit", "-qm", name)
            if name == "one":
                git("update-ref", "refs/remotes/origin/main", "HEAD")
        return d.name

    def test_it_prices_what_the_branch_changes(self):
        d = self.repo({"infra/a.bicep": BICEP % ("mine:1", 0)}, {"infra/a.bicep": BICEP % ("mine:1", 1)})
        kind, text = ask("gh pr create --fill", cwd=d)
        self.assertEqual(kind, "context")
        self.assertIn("at least $12 a month idle, up to $79 at its limit", text)
        self.assertIn("$0.00 a month before", text)

    def test_a_sample_image_default_asks(self):
        d = self.repo({"README.md": "x"}, {"infra/a.bicep": BICEP % (HELLO, 0)})
        self.assertEqual(ask("gh pr create", cwd=d)[0], "ask")

    def test_a_default_with_no_resource_line_is_still_found(self):
        got = cloud.price_file("infra/x.bicep", "param pull string = '%s'\n" % HELLO)
        self.assertTrue(got[0]["placeholder"])

    def test_terraform_and_workflows(self):
        tf = 'resource "azurerm_postgresql_flexible_server" "db" {\n  sku_name = "B_Standard_B1ms"\n}\n'
        self.assertAlmostEqual(cloud.price_file("infra/m.tf", tf)[0]["floor"], 16.08, delta=0.1)
        yml = "      run: |\n        az containerapp update -n web \\\n          --min-replicas 1 --cpu 1 --memory 2Gi\n"
        self.assertAlmostEqual(cloud.price_file(".github/workflows/d.yml", yml)[0]["floor"], 23.65, delta=0.1)

    def test_a_code_change_says_nothing(self):
        d = self.repo({"README.md": "x"}, {"main.py": "print(1)"})
        self.assertEqual(ask("gh pr create", cwd=d)[0], "silent")


class FakeAzure:
    """Answers by the end of the path, the way the real one shapes them."""

    def __init__(self, today, broken=()):
        self.today, self.broken = today, broken

    def call(self, path, body=None):
        if any(b in path for b in self.broken):
            raise RuntimeError("Azure answered 403")
        if "CostManagement" in path:
            cols = [{"name": n} for n in ("Cost", "UsageDate", "ResourceId", "Currency")]
            days = [(self.today - dt.timedelta(days=i)) for i in range(16)]
            rows = [[1.0, int(d.strftime("%Y%m%d")), "/s/x/r/g/p/m/t/" + n, "USD"] for d in days for n in ("web", "pull")]
            rows += [[2.0, int(d.strftime("%Y%m%d")), "/s/x/r/g/p/m/t/new", "USD"] for d in days[:6]]
            return {"properties": {"columns": cols, "rows": rows}}
        if "metrics" in path:
            return {"value": [{"timeseries": [{"data": [{"total": 0}]}]}]}
        if "executions" in path:
            return {"value": [{"properties": {"status": "Failed"}}] * 20}
        raise AssertionError(path)

    def all(self, path):
        if any(b in path for b in self.broken):
            raise RuntimeError("Azure answered 403")
        box = {"resources": {"cpu": 0.5, "memory": "1Gi"}, "image": "mine:1"}
        if path.split("?")[0].endswith("containerApps"):
            return [{"id": "/s/x/r/g/p/m/t/web", "name": "web", "properties": {"configuration": {"ingress": {"external": True}},
                     "template": {"containers": [box], "scale": {"minReplicas": 1, "maxReplicas": 1}}}}]
        if path.split("?")[0].endswith("jobs"):
            def job(n, image, cron):
                return {"id": "/s/x/r/g/p/m/t/" + n, "name": n, "properties": {"configuration": {"scheduleTriggerConfig": {"cronExpression": cron}},
                        "template": {"containers": [dict(box, image=image)]}}}
            return [job("pull", HELLO, "*/10 * * * *"), job("alarm", "mine:1", "*/5 * * * *"), job("parked", HELLO, "0 0 1 1 *")]
        if "revisions" in path:
            return [{"name": "a", "properties": {"active": True, "trafficWeight": 100}}, {"name": "b", "properties": {"active": True, "trafficWeight": 0}}]
        return []


class Reading(Base):
    def read(self, **more):
        today = dt.date(2026, 12, 25)
        return cloud.read_account(FakeAzure(today, **more), {"subscriptionId": "x", "label": "acct"}, today)

    def test_every_rule_fires_once(self):
        got = self.read()
        self.assertEqual(sorted(f["id"] for f in got["findings"]),
                         ["failing:alarm", "idle:web", "jump:new", "no-budget:acct", "revisions:web", "sample:pull"])
        self.assertAlmostEqual(got["runRate"], 4 * cloud.DAYS, places=1)
        self.assertEqual(got["problems"], [])

    def test_a_refused_cost_read_is_unknown_and_named(self):
        got = self.read(broken=("CostManagement",))
        self.assertIsNone(got["runRate"])
        self.assertIn("could not read costs", got["problems"][0])

    def test_a_refused_budget_read_is_not_a_missing_budget(self):
        self.assertNotIn("no-budget:acct", [f["id"] for f in self.read(broken=("budgets",))["findings"]])

    def test_the_event_for_s10_is_stable_and_holds_no_ids(self):
        got = self.read()
        snap = dict(got, at="2026-12-25T10:00:00Z", accounts=[], findings=got["findings"])
        one, two = cloud.envelope(snap), cloud.envelope(snap)
        self.assertEqual(one, two)
        self.assertRegex(one["signal_id"], r"^[0-7][0-9A-HJKMNP-TV-Z]{25}$")
        self.assertNotIn("/s/x/", json.dumps(one))


class Gaps(Base):
    """Ways round the gate that a review found."""

    def test_a_costly_command_is_stopped_however_it_is_written(self):
        big = "az containerapp create -n x --cpu 4 --memory 8Gi --min-replicas 10"
        for command in ("az -o json containerapp create -n x --cpu 4 --memory 8Gi --min-replicas 10", "timeout 600 " + big, "nice -n 5 " + big,
                        "sudo -E " + big, "env -i A=1 " + big, "xargs " + big, "eval '%s'" % big, "echo `%s`" % big, "echo $(%s)" % big,
                        "bash -euo pipefail -c '%s'" % big, "echo '%s' | bash" % big,
                        "az --subscription s vm create -n v", "az vm start -n v", "az vm resize -n v --size L",
                        "az postgres flexible-server start -n p", "az postgres flexible-server update -n p --sku-name Standard_D64s_v3",
                        "az cosmosdb cassandra table throughput update -n t --max-throughput 1000000", "az containerapp update -n x --yaml a.yaml",
                        "az containerapp create -n x --yaml a.yaml", "az containerapp create -n x --workload-profile-name D32",
                        "az containerapp revision copy -n x --cpu 4", "az aks nodepool add -n n", "az appservice plan update -n p --sku P3V3",
                        "az resource create -n r", "az rest --method put --url u", "az group deployment create -n d", "az webapp create -n w",
                        "az containerapp job create -n j --cron-expression '* * * * *' --cpu 4 --memory 8Gi",
                        "az containerapp create -n x --min-replicas 0 --max-replicas 1000", "terragrunt apply"):
            with self.subTest(command):
                self.assertEqual(ask(command)[0], "ask")

    def test_harmless_commands_stay_silent(self):
        for command in ("az -o json containerapp list", "az vm list", "az rest --method get --url u", "az vm run-command create -n r",
                        "az deployment group create -g g --what-if", "terraform apply -destroy", "az sql server firewall-rule create -n f",
                        "cat > deploy.sh <<'EOF'\naz vm create -n v\nEOF", "az cosmosdb show -n c", "timeout 5 az vm list"):
            with self.subTest(command):
                self.assertEqual(ask(command)[0], "silent")

    def test_a_watcher_that_stopped_says_so(self):
        self.assertEqual(cloud.banner(), "")
        cloud.save(cloud.POLICY, {"monthly_budget": 100})
        self.assertIn("NOT READ", cloud.banner())

    def test_a_broken_reading_does_not_open_the_gate(self):
        for snap in ({"runRate": "640"}, {"runRate": 1, "resources": 4, "findings": [{"severity": "critical"}]}, [1]):
            cloud.save(cloud.SNAPSHOT, snap)
            self.assertEqual(ask("az vm create -n v")[0], "ask")
            cloud.banner()


if __name__ == "__main__":
    unittest.main()
