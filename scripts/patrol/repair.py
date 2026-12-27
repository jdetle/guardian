"""Turn S10 fingerprints into bounded, local Guardian repair trials."""

import datetime
import fcntl
import hashlib
import json
import re
import shutil
import sys
import tempfile
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import runner as r

ROOT = r.HOME / ".guardian/repairs"
CONFIG = ROOT / "config.json"
QUEUE = ROOT / "queue.json"
REPO = "jacquard"
GATEWAY = "ca-lovelace-gateway"
# One wake is 15 minutes, so this rides out an outage of about two hours.
PUBLISH_TRIES = 8
PAUSE = ROOT / "paused"
MIDDLEWARE = "web/middleware.ts"
TOUR = "web/tour/prevent.mjs"
GUARD = """  // Jacquard uses HTTP routes and has no Server Actions. Keep stale clients
  // out of the action decoder. Revisit when adopting a "use server" module.
  if (request.method === "POST" && request.headers.has("next-action") && !request.nextUrl.pathname.startsWith("/api/")) {
    return new NextResponse("Unknown action. Reload the page and try again.", {
      status: 404,
      headers: { "Cache-Control": "no-store", "x-nextjs-action-not-found": "1" },
    });
  }

"""
PROBE = """  // Exercise the deployed Next server, including its middleware.
  const response = await page.request.post(base + "/", {
    headers: { "Next-Action": "unsupported-release-check", "Content-Type": "text/plain" },
    data: "[]",
    maxRedirects: 0,
  });
  assert.equal(response.status(), 404);
  assert.equal(response.headers()["cache-control"], "no-store");
  assert.equal(response.headers()["x-nextjs-action-not-found"], "1");
"""
OBSERVE = """  await page.waitForTimeout(250);
  const guarded = response.status() === 404 && response.headers()["cache-control"] === "no-store"
    && response.headers()["x-nextjs-action-not-found"] === "1";
  const errorsLogged = (readFileSync(out + "/" + side + "-servers.log", "utf8")
    .match(/Failed to find Server Action|Server Reference ID did not match the expected format/g) || []).length;
  const observed = {status: response.status(), guarded, errorsLogged};
  writeFileSync(out + "/probe.json", JSON.stringify(observed));
  await page.setContent('<main style="background:#10262b;color:white;padding:70px;font:28px system-ui"><h1>Jacquard · ' + side + '</h1><p>POST / · unsupported action</p><p>HTTP ' + response.status() + ' · decoder errors: ' + errorsLogged + '</p><p>Early rejection with no-store: ' + guarded + '</p></main>');
  await page.waitForTimeout(2100);
"""


def read(path):
    return json.loads(path.read_text())


def replace(src, anchor, extra):
    r.check(src.count(anchor) == 1, "source changed; review patch")
    return src.replace(anchor, extra + anchor)


def action_patch(root):
    app = root / "after"
    for path in (app / "web").rglob("*"):
        if path.suffix in (".tsx", ".ts", ".jsx", ".js", ".mjs"):
            r.check(
                not re.search(r"""(?m)^\s*['"]use server['"]""", path.read_text()),
                "server actions in use",
            )
    guard = app / MIDDLEWARE
    guard.write_text(
        replace(
            guard.read_text(), "  const { pathname, search } = request.nextUrl;", GUARD
        )
    )
    anchor = "  const button = (name) =>"
    tour = app / TOUR
    # Publish the regression assertion, never the local environment adjustments.
    src = (root / "original.mjs").read_text()
    (root / "test.mjs").write_text(replace(src, anchor, PROBE))
    for side in ("before", "after"):
        tour = root / side / TOUR
        tour.write_text(
            replace(
                tour.read_text(), anchor, PROBE.split("  assert.equal")[0] + OBSERVE
            )
        )
    return {MIDDLEWARE: guard, TOUR: root / "test.mjs"}


def trial(root, checkout, sha, incident, output):
    root.mkdir()
    r.save(root / "plan.json", {"updates": []})
    for side in ("before", "after"):
        r.extract(REPO, checkout, sha, root / side)
    (root / "original.mjs").write_bytes(
        r.cmd(["git", "show", sha + ":" + TOUR], checkout)
    )
    files = (
        action_patch(root)
        if incident["category"] == "action"
        else page_patch(root, checkout, sha, incident)
    )
    for file, path in files.items():
        dst = output / file
        dst.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(path, dst)
    r.services(checkout, sha, root)
    jobs = []
    for side in ("before", "after"):
        task = r.job(REPO, root, side)
        task["argv"] = [
            sys.executable,
            "-I",
            str(HERE / "repair.py"),
            "measure",
            str(root),
            side,
        ]
        if jobs:
            task["needs"] = [jobs[0]["id"]]
        jobs.append(task)
    try:
        r.batch(jobs, output)
    finally:
        for side in ("before", "after"):
            for file in (root / (side + "-logs")).glob("*"):
                if file.is_file() and not file.is_symlink():
                    (output / (side + "-" + file.name)).write_bytes(
                        file.read_bytes()[-16000:]
                    )
            for key in (side + ".json", side + ".webm"):
                if (root / key).is_file():
                    shutil.copyfile(root / key, output / key)
            for key in ("probe.json", side + "-servers.log"):
                src = root / side / "results" / key
                if src.exists():
                    shutil.copyfile(src, output / (side + "-" + key))
    return {k: output / k for k in files}


def query():
    # One snapshot for both incident detectors and context, with no raw payloads.
    def script(name):
        return (HERE / (name + ".kql")).read_text()

    setup, result = script("behavior").rsplit("union history,", 1)
    return (
        script("stream")
        + setup
        + "union (union history,"
        + result
        + "),("
        + script("discovery")
        + "),("
        + script("timeline")
        + ")"
    )


def context(key):
    item = read(QUEUE)[key]
    anchor = datetime.datetime.fromisoformat(item["last"]).timestamp()

    def nearby(row):
        # Include five-minute buckets overlapping ten minutes either side.
        delta = datetime.datetime.fromisoformat(row["bucket"]).timestamp() - anchor
        return -900 < delta <= 600

    def same(row):
        return item["service"] in (row["service"], row["component"])

    timeline = [row for row in read(ROOT / "timeline.json") if nearby(row)]
    traces = {trace for row in timeline if same(row) for trace in row["traces"]}
    result = []
    for row in timeline:
        shared = len(traces.intersection(row.pop("traces")))
        if same(row) or shared:
            row["link"] = "same workload" if same(row) else "shared correlation"
            row["shared"] = shared
            result.append(row)
    return sorted(result, key=lambda row: row["bucket"])


def scan():
    cfg = read(CONFIG)
    rows = json.loads(
        r.cmd(
            [
                "az",
                "monitor",
                "log-analytics",
                "query",
                "--subscription",
                cfg["subscription"],
                "-w",
                cfg["workspace"],
                "--analytics-query",
                query(),
                "--timespan",
                "PT24H",
                "-o",
                "json",
            ]
        )
    )
    timeline = [
        {
            field: row.get(field)
            for field in (
                "bucket",
                "service",
                "component",
                "occurrences",
                "starts",
                "stops",
                "limitedRows",
                "emptyRows",
                "measuredRows",
                "traces",
                "produced",
                "retries",
                "maxMs",
                "patterns",
            )
        }
        for row in rows
        if row["category"] == "timeline"
    ]
    for row in timeline:
        for field in ("patterns", "traces"):
            values = row[field] or []
            if isinstance(values, str):
                values = json.loads(values)
            row[field] = [
                value for value in values if re.fullmatch("[0-9a-f]{20,24}", value)
            ]
    rows = [row for row in rows if row["category"] != "timeline"]
    r.save(ROOT / "timeline.json", timeline)
    state = read(QUEUE) if QUEUE.exists() else {}
    # Only the lock owner can scan. A previous interrupted batch cannot be trusted.
    for entry in state.values():
        if entry["status"] == "testing":
            entry.update(status="held", reason="interrupted")

    for row in rows:
        key = row["signature"]
        r.check(re.fullmatch("[0-9a-f]{24}", key), "invalid signature")
        service = row["service"]
        if not re.fullmatch("[a-z0-9-]{1,64}", service):
            continue
        category = row["category"]
        if category not in (
            "action",
            "growth",
            "migration",
            "failed",
            "http5xx",
            "structured",
            "exception",
            "platform",
            "behavior",
        ):
            continue
        if row.get("route") not in ("", *PAGES):
            continue
        supported = service == GATEWAY and (
            category == "action"
            or (category == "http5xx" and row.get("route") in PAGES)
        )
        item = state.setdefault(
            key,
            {
                "service": service,
                "category": category,
                "route": row.get("route", ""),
                "status": "queued" if supported else "needs reproducer",
            },
        )
        if category in ("platform", "behavior") and re.fullmatch(
            r"[A-Za-z0-9_-]{1,80}", row.get("reason", "")
        ):
            item["signal"] = row["reason"]
        item.update(last=row["lastSeen"], count=int(row["occurrences"]))
    r.save(QUEUE, state)
    r.save(
        ROOT / "scan.json",
        {
            "checked": time.time(),
            "groups": len(rows),
            "scanned": sum(int(row["occurrences"]) for row in timeline),
            "behavior": sum(row["category"] == "behavior" for row in rows),
            "matches": sum(
                int(row["occurrences"]) for row in rows if row["category"] != "behavior"
            ),
            "platform": sum(
                int(row["occurrences"]) for row in rows if row["category"] == "platform"
            ),
        },
    )
    return state


PAGES = {
    "/about": "web/app/about/page.tsx",
    "/privacy": "web/app/privacy/page.tsx",
    "/goals": "web/app/goals/page.tsx",
}

if __name__ == "__main__" and sys.argv[1] == "measure":
    r.measure(REPO, Path(sys.argv[2]), sys.argv[3])
    sys.exit()


def process(foreground=False):
    with (r.ROOT / "schedule.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        if PAUSE.exists() or (r.ROOT / "paused").exists():
            return
        state = read(QUEUE)
        for key, item in state.items():
            if item["status"] != "queued":
                continue
            if (
                time.time() - datetime.datetime.fromisoformat(item["last"]).timestamp()
                > 86400
            ):
                continue
            if not foreground and not r.idle():
                return
            # The paired web trial used ~3.2 GB here. Keep extra room for swap.
            if shutil.disk_usage("/private/tmp").free < 7_000_000_000:
                return
            with tempfile.TemporaryDirectory(
                dir="/private/tmp", prefix="s10-repair-"
            ) as tmp:
                cwd = Path(tmp)
                checkout = cwd / "checkout"
                sha = r.checkout_main(REPO, checkout)
                # A merged or declined repair should not be recreated on a new base.
                if r.api(REPO, "git/matching-refs/heads/codex/s10-" + key + "-"):
                    item.update(status="already proposed")
                    r.save(QUEUE, state)
                    continue
                target = ROOT / "runs" / key / str(time.time_ns())
                target.mkdir(parents=True)
                item.update(status="testing", base=sha, run=str(target))
                r.save(QUEUE, state)
                try:
                    files = trial(cwd / "trial", checkout, sha, item, target)
                    item["status"] = "measured"
                    item["files"] = list(files)
                except Exception as exc:
                    report = target / "queue/status.json"
                    # Another foreground batch leaves no report. Neither tested it.
                    crowded = isinstance(exc, r.subprocess.CalledProcessError) and (
                        (target / "jobs.json").exists() and not report.exists()
                    )
                    if crowded or (
                        report.exists()
                        and any(
                            task["status"] == "deferred"
                            for task in read(report)["tasks"]
                        )
                    ):
                        item.update(status="queued", reason="waiting for capacity")
                        return
                    item.update(
                        status="held",
                        reason=str(exc)[:150]
                        if isinstance(exc, ValueError)
                        else type(exc).__name__,
                    )
                    raise
                finally:
                    r.save(QUEUE, state)
                return


def page_patch(root, checkout, sha, item):
    """Only a recent, isolated page change can be a rollback candidate."""
    route = item["route"]
    path = PAGES[route]
    commits = r.api(REPO, f"commits?sha={sha}&path={path}&per_page=1")
    recent = r.api(REPO, "commits/" + commits[0]["sha"])
    r.check(
        len(recent["parents"]) == 1 and len(recent["files"]) == 1,
        "not an isolated page edit",
    )
    edit = recent["files"][0]
    r.check(
        edit["filename"] == path
        and edit["status"] == "modified"
        and edit["changes"] <= 60,
        "needs review",
    )
    age = datetime.datetime.now(datetime.UTC) - datetime.datetime.fromisoformat(
        recent["commit"]["committer"]["date"]
    )
    r.check(
        datetime.timedelta(0) <= age < datetime.timedelta(days=7),
        "page change not recent",
    )
    r.check(
        not re.search(
            r"auth|permission|session|consent|token|access|security|cookie",
            edit.get("patch", ""),
            re.IGNORECASE,
        ),
        "sensitive edit",
    )
    current = (root / "before" / path).read_bytes()
    r.check(
        hashlib.sha1(
            b"blob " + str(len(current)).encode() + b"\0" + current
        ).hexdigest()
        == edit["sha"],
        "page moved",
    )
    parent = recent["parents"][0]["sha"]
    import base64

    old = base64.b64decode(r.api(REPO, f"contents/{path}?ref={parent}")["content"])
    r.check(0 < len(old) < 50000 and old != current, "bad candidate")
    dst = root / "after" / path
    dst.write_bytes(old)
    snippet = f'''  const publicResponse = await page.goto(base + "{route}");
  const status = publicResponse.status();
  const visible = await page.locator("body").innerText();
  const guarded = status === 200 && visible.trim().length > 50 && new URL(page.url()).pathname === "{route}";
  await page.waitForTimeout(1800);
'''
    anchor = '  page.on("pageerror",'
    proof = '  writeFileSync(out + "/probe.json", JSON.stringify({status,guarded,errorsLogged:Number(status >= 500)}));\n'
    for side in ("before", "after"):
        tour = root / side / TOUR
        tour.write_text(replace(tour.read_text(), anchor, snippet + proof))
    assertion = "  assert.ok(guarded, 'public page must render');\n"
    test = root / "test.mjs"
    test.write_text(
        replace((root / "original.mjs").read_text(), anchor, snippet + assertion)
    )
    return {path: dst, TOUR: test}


def verify(target, category):
    before, after = [read(target / (s + ".json")) for s in ("before", "after")]
    probes = [read(target / (s + "-probe.json")) for s in ("before", "after")]
    a, b = probes
    r.check(not a["guarded"] and a["errorsLogged"] > 0, "did not reproduce")
    r.check(b["guarded"] and b["errorsLogged"] == 0, "fault remains")
    r.check(
        (a["status"] == b["status"] == 404)
        if category == "action"
        else (a["status"] >= 500 and b["status"] == 200),
        "unexpected response",
    )
    r.check(before["passed"] == after["passed"] > 0, "unit count changed")
    r.check(
        before["checks"] == after["checks"] and len(before["checks"]) >= 20,
        "contract drift",
    )
    metrics = {"before": before, "after": after, "probes": probes, "regressions": 0}
    for side in ("before", "after"):
        clip = target / (side + ".webm")
        duration = float(
            r.cmd(
                [
                    "ffprobe",
                    "-v",
                    "error",
                    "-show_entries",
                    "format=duration",
                    "-of",
                    "csv=p=0",
                    str(clip),
                ]
            )
        )
        r.check(2 < duration < 600, "invalid recording")
        metrics[side]["videoSeconds"] = duration
    return metrics


def publish(key, item):
    base = item["base"]
    out = Path(item["run"])
    metrics = verify(out, item["category"])
    metrics["base"] = base
    metrics["signature"] = key
    r.save(out / "metrics.json", metrics)
    ref = f"codex/s10-{key}-{base[:10]}"
    allowed = {
        TOUR,
        MIDDLEWARE if item["category"] == "action" else PAGES[item["route"]],
    }
    r.check(
        set(item["files"]) == allowed and item["service"] == GATEWAY,
        "invalid patch scope",
    )
    source = {path: out / path for path in item["files"]}
    title = (
        "fix(web): reject unsupported action posts before dispatch"
        if item["category"] == "action"
        else "fix(web): restore the last working version of " + item["route"]
    )

    def ready():
        r.check(not PAUSE.exists() and not (r.ROOT / "paused").exists(), "paused")
        r.check(r.current(REPO) == base, "stale main")

    ready()
    prior = r.api(REPO, "pulls?state=all&head=jdetle:" + ref)
    if prior:
        return prior[0]["html_url"]

    def push(branch, files, parent=None):
        saved = out / ("patch.sha" if parent else "evidence.sha")
        if not saved.exists():
            saved.write_text(r.commit_files(REPO, files, title, parent))
        commit = saved.read_text()
        ready()
        refs = r.api(REPO, "git/matching-refs/heads/" + branch)
        if not refs:
            r.api(REPO, "git/refs", {"ref": "refs/heads/" + branch, "sha": commit})
        r.check(
            r.api(REPO, "git/ref/heads/" + branch)["object"]["sha"] == commit,
            "branch conflict",
        )
        return commit

    evidence = push(
        "evidence/" + ref,
        {n: out / n for n in ("before.webm", "after.webm", "metrics.json")},
    )
    push(ref, source, base)
    link = f"https://github.com/jdetle/{REPO}/blob/{evidence}/"
    a, b = metrics["probes"]
    u, v = metrics["before"], metrics["after"]
    why = (
        "The unsupported POST already returned 404. Next logged a decoder error. Rejecting the request in middleware keeps 404 and adds no-store without entering dispatch. Review this guard before adopting Server Actions."
        if item["category"] == "action"
        else "Review the previous page version for lost functionality. The isolated regression probe failed on main and rendered on the candidate."
    )
    body = f"""Guardian reproduced an S10 incident against `{base}` using isolated local services.

{why}

| Check | Before | After |
|---|---:|---:|
| HTTP status | {a["status"]} | {b["status"]} |
| Target errors | {a["errorsLogged"]} | {b["errorsLogged"]} |
| Unit checks passed | {u["passed"]} | {v["passed"]} |
| Matched browser and HTTP checks | {len(u["checks"])} | {len(v["checks"])} |
| Build seconds | {u["build"]} | {v["build"]} |
| Playwright seconds | {u["browser"]} | {v["browser"]} |

[Before video]({link}before.webm) · [After video]({link}after.webm) · [Metrics and contracts]({link}metrics.json)

No changed outcomes in the matched checks. Single timing samples. Both runs use disposable PostgreSQL and a local GitHub fixture. The isolated probe records failures on the baseline and asserts recovery in the proposed tour. Human review required."""
    ready()
    return r.api(
        REPO,
        "pulls",
        {"title": title, "body": body, "head": ref, "base": "main", "draft": True},
    )["html_url"]


def dispatch():
    state = read(QUEUE)
    for key, item in state.items():
        if item["status"] != "measured":
            continue
        try:
            item.update(url=publish(key, item), status="draft")
        except Exception as exc:
            item.update(after_publish_error(item, exc))
            if item["status"] == "held":
                raise
            print(key, item["reason"], file=sys.stderr)
        finally:
            r.save(QUEUE, state)


def after_publish_error(item, exc):
    """Hold only what a person must look at. The rest resolves on a later wake."""
    reason = str(exc)[:150] if isinstance(exc, ValueError) else type(exc).__name__
    if reason == "paused":
        return dict(status="measured", reason=reason)
    if reason == "stale main" and not (Path(item["run"]) / "patch.sha").exists():
        # Nothing was proposed yet, so measure again on the new base.
        return dict(status="queued", reason=reason, publish_tries=0)
    tries = item.get("publish_tries", 0) + 1
    network = reason.startswith("gh exited") or isinstance(
        exc, r.subprocess.TimeoutExpired
    )
    waiting = network and tries < PUBLISH_TRIES
    return dict(
        status="measured" if waiting else "held", reason=reason, publish_tries=tries
    )


def main():
    ROOT.mkdir(mode=0o700, parents=True, exist_ok=True)
    op = sys.argv[1]
    if op == "context":
        print(json.dumps(context(sys.argv[2]), indent=2))
        return
    if op == "status":
        meta = read(ROOT / "scan.json")
        stamp = datetime.datetime.fromtimestamp(
            meta["checked"], datetime.UTC
        ).isoformat()
        print(
            "Last successful scan",
            stamp,
            "· 24h groups",
            meta["groups"],
            "· log lines scanned",
            meta.get("scanned", "?"),
            "· behavioral groups",
            meta.get("behavior", "?"),
            "· matched lines",
            meta.get("matches", "?"),
            "· Azure system lines",
            meta.get("platform", "?"),
        )
        for key, item in sorted(
            read(QUEUE).items(), key=lambda x: x[1]["last"], reverse=True
        ):
            print(
                key,
                item["service"],
                item.get("signal", item["category"]),
                item["last"],
                item["count"],
                item["status"],
                item.get("url", ""),
            )
        return
    r.check(
        op in ("scan", "tick", "run", "publish"), "scan, tick, run, publish or status"
    )
    with (ROOT / "worker.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        if PAUSE.exists() or (r.ROOT / "paused").exists():
            return
        if op != "publish":
            scan()
        if op in ("tick", "run"):
            try:
                process(op == "run")
            except BlockingIOError:
                # A dependency trial owns the shared batch slot.
                return
        if op != "scan":
            dispatch()


if __name__ == "__main__":
    main()
