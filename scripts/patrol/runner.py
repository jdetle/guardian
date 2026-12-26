"""Guardian's scheduled, opt-in dependency trials for two trusted default branches."""

import collections
import datetime
import fcntl
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

HOME = Path.home()
ROOT = HOME / ".guardian/dependency-trials"
HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
APPS = {"guardian": "s10/services/s10-console", "jacquard": "web"}
PACKAGES = {
    "guardian": ["next", "react", "semiotic"],
    "jacquard": ["pg", "react", "three"],
}
# A bad release is usually pulled within days. Wait that long before running one.
MIN_RELEASE_AGE = 3 * 86400
# One retry separates a flaky check from an update that needs a code change.
MAX_TRIES = 2
PATH = (
    f"{HOME}/.local/bin:{HOME}/.bun/bin:/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin"
)
os.environ.update(
    PATH=PATH, LC_ALL="C", GIT_TERMINAL_PROMPT="0", GH_PROMPT_DISABLED="1"
)
os.umask(0o077)


def check(cond, msg):
    if not cond:
        raise ValueError(msg)


def cmd(args, cwd=None, env=None, timeout=180, codes=(0,), data=None):
    p = subprocess.run(
        args, cwd=cwd, env=env, input=data, stdout=subprocess.PIPE, timeout=timeout
    )
    check(p.returncode in codes, f"{args[0]} exited {p.returncode}")
    return p.stdout


class Deferred(Exception):
    """The Mac had no room. Nothing was learned about the update."""


class UpdateFailed(ValueError):
    """The current version passed and the candidate did not."""


def save(path, data):
    tmp = path.with_suffix(".tmp")
    tmp.write_text(json.dumps(data, indent=2))
    tmp.replace(path)


def env_for(folder):
    home = folder / "home"
    tmp = folder / "tmp"
    home.mkdir(exist_ok=True)
    tmp.mkdir(exist_ok=True)
    return dict(
        PATH=PATH,
        HOME=str(home),
        TMPDIR=str(tmp),
        LC_ALL="C",
        CI="1",
        NEXT_TELEMETRY_DISABLED="1",
        NEXT_PUBLIC_JAC_EXPERIMENTAL="1",
        NEXT_PUBLIC_JAC_WALK="1",
        PLAYWRIGHT_BROWSERS_PATH=str(HOME / "Library/Caches/ms-playwright"),
        RAYON_NUM_THREADS="2",
        UV_THREADPOOL_SIZE="2",
    )


def sandbox(folder):
    # Separate write area per side. Never pass Git or provider credentials into a build.
    return [
        "/usr/bin/sandbox-exec",
        "-D",
        f"WORK={folder}",
        "-D",
        f"USERDIR={HOME}",
        "-f",
        str(HERE / "trial.sb"),
    ]


def run_logged(args, cwd, env, log, timeout=600):
    print("Running", log.name, flush=True)
    start = time.monotonic()
    with log.open("wb") as f:
        p = subprocess.run(
            args, cwd=cwd, env=env, stdout=f, stderr=subprocess.STDOUT, timeout=timeout
        )
    check(p.returncode == 0, f"failed {log.name}, see {log}")
    return round(time.monotonic() - start, 3)


def measure(repo, root, side):
    import fixes

    opts = json.loads((root / "plan.json").read_text())
    folder = root / side
    app = folder / APPS[repo]
    env = env_for(folder)
    log = root / (side + "-logs")
    log.mkdir(exist_ok=True)

    def step(name, args, wd=app, protected=True):
        return run_logged(
            (sandbox(folder) if protected else []) + args, wd, env, log / name
        )

    step(
        "install",
        ["bun", "install", "--ignore-scripts", "--frozen-lockfile"],
        protected=False,
    )
    for name, old, new in opts["updates"]:
        version = json.loads(
            (app / "node_modules" / name / "package.json").read_text()
        )["version"]
        check(
            version == (old if side == "before" else new),
            "unexpected installed version",
        )
    if side == "after" and "generate" in json.loads(
        (app / "package.json").read_text()
    ).get("scripts", {}):
        step("generate", ["bun", "run", "generate"])
        fixes.collect_generated(folder, root / "fix", APPS[repo])
    if repo == "guardian":
        env["NEXT_TELEMETRY_DISABLED"] = "1"
        build = step(
            "build", ["node", "node_modules/next/dist/bin/next", "build", "--webpack"]
        )
    else:
        build = step("build", ["bun", "--bun", "run", "build"])
        step("types", ["bun", "--bun", "run", "typecheck"])
    tests = step("tests", ["bun", "run", "test"])
    text = (log / "tests").read_text()
    count = int(re.search(r"(?m)^ *(\d+) pass\s+0 fail", text)[1])
    check(count > 0, "empty test suite")
    results = folder / "results"
    results.mkdir(exist_ok=True)
    if repo == "guardian":
        shutil.copyfile(HERE / "trial.config.ts", app / "trial.config.ts")
        elapsed = step(
            "browser",
            [
                "node",
                "node_modules/@playwright/test/cli.js",
                "test",
                "-c",
                "trial.config.ts",
                "machines.spec.ts",
                "guardian-feed.spec.ts",
                "login.spec.ts",
                "agent-handoff.spec.ts",
            ],
        )
        checks, film = playwright(app)
    else:
        shutil.copyfile(HERE / "postgres.cjs", app / "trial.cjs")
        step("postgres", ["node", "trial.cjs"])
        elapsed = step(
            "browser",
            ["bun", "web/tour/prevent.mjs", str(app), str(results), side],
            folder,
        )
        checks = json.loads((results / (side + ".json")).read_text())["results"]
        check(len(checks) >= 20, "missing browser contracts")
        film = results / (side + ".webm")
    check(
        film.is_file()
        and not film.is_symlink()
        and 1000 < film.stat().st_size < 25_000_000,
        "bad video",
    )
    probe = cmd(
        sandbox(folder)
        + [
            "ffprobe",
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=codec_name,width,height",
            "-of",
            "json",
            str(film),
        ],
        cwd=folder,
        env=env,
    )
    check(json.loads(probe)["streams"][0]["width"] >= 640, "invalid recording")
    shutil.copyfile(film, root / (side + ".webm"))
    if repo == "guardian":
        montage(folder, root / (side + ".webm"))
    save(
        root / (side + ".json"),
        dict(build=build, tests=tests, passed=count, browser=elapsed, checks=checks),
    )


def playwright(app):
    doc = json.loads((app / "trial-results.json").read_text())
    check(not doc["errors"], "Playwright errors")
    names, video = [], None

    def visit(suite):
        nonlocal video
        for child in suite.get("suites", []):
            visit(child)
        for spec in suite.get("specs", []):
            for test in spec["tests"]:
                (result,) = test["results"]
                check(
                    result["status"] == "passed" and not result["errors"],
                    "incomplete browser checks",
                )
                key = spec["file"] + " / " + spec["title"]
                names.append(key)
                if "machines.spec.ts" in key:
                    video = next(
                        Path(x["path"])
                        for x in result["attachments"]
                        if x["name"] == "video"
                    )

    visit(doc)
    for part in ["machines", "guardian-feed", "login", "agent-handoff"]:
        check(any(part + ".spec.ts" in name for name in names), "missing " + part)
    check(
        video and app.resolve() in video.resolve().parents, "missing machine recording"
    )
    return sorted(names), video


def extract(repo, checkout, sha, dest):
    dest.mkdir()
    paths = [APPS[repo]] if repo == "guardian" else []
    with subprocess.Popen(
        ["git", "archive", sha, *paths], cwd=checkout, stdout=subprocess.PIPE
    ) as p:
        subprocess.run(["tar", "-xf", "-", "-C", str(dest)], stdin=p.stdout, check=True)
        check(p.wait() == 0, "git archive failed")
    if repo == "jacquard":
        cmd(["git", "init", "-q"], dest)
        cmd(["git", "add", "-f", "."], dest)
        tour = dest / "web/tour/prevent.mjs"
        src = tour.read_text()
        check(src.count("HOME: process.env.HOME,") == 1, "review child environment")
        tour.write_text(
            src.replace(
                "HOME: process.env.HOME,",
                "HOME: process.env.HOME, TMPDIR: process.env.TMPDIR,",
            )
        )


def prepare(repo, checkout, sha, pkg, root):
    root.mkdir(mode=0o700, parents=True)
    before = root / "before"
    extract(repo, checkout, sha, before)
    a = before / APPS[repo]
    # Resolve in a manifest-only folder, without repository package-manager config.
    b = root / "resolution"
    b.mkdir()
    for f in ["bun.lock", "package.json"]:
        shutil.copyfile(a / f, b / f)
    if (a / "patches").is_dir():
        shutil.copytree(a / "patches", b / "patches")
    env = env_for(b)
    group = [pkg, "react-dom"] if pkg == "react" else [pkg]
    cmd(
        ["bun", "update", *group, "--ignore-scripts", "--lockfile-only"]
        + ["--minimum-release-age", str(MIN_RELEASE_AGE)],
        b,
        env,
    )
    plan = json.loads(
        cmd(["bun", str(HERE / "validate.mjs"), str(a), str(b), *group], b, env)
    )
    if not plan["updates"]:
        return False

    def audit(app):
        data = json.loads(cmd(["bun", "audit", "--json"], app, env, codes=(0, 1)))
        check(
            isinstance(data, dict) and all(isinstance(v, list) for v in data.values()),
            "audit unavailable",
        )
        return sorted({f"{k} {v['id']}" for k, issues in data.items() for v in issues})

    old, new = audit(a), audit(b)
    check(set(new) <= set(old), "new advisories")
    plan.update(repo=repo, base=sha, package=pkg, old=old, new=new)
    save(root / "plan.json", plan)
    candidate(repo, checkout, sha, root, root / "after")
    return True


def candidate(repo, checkout, sha, root, dest):
    """Main plus the new versions, plus any code fix this update needed."""
    import fixes

    extract(repo, checkout, sha, dest)
    for f in ["bun.lock", "package.json"]:
        shutil.copyfile(root / "resolution" / f, dest / APPS[repo] / f)
    for path in fixes.listed(root / "fix"):
        (dest / path).parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(root / "fix" / path, dest / path)


def job(repo, root, side):
    return dict(
        id=repo + "-" + side,
        argv=[
            sys.executable,
            "-I",
            str(HERE / "runner.py"),
            "measure",
            repo,
            str(root),
            side,
        ],
        memory_mb=512,
        heavy=True,
        timeout=1500,
        lock="browser-build",
    )


def verify(root):
    plan, a, b = [
        json.loads((root / (name + ".json")).read_text())
        for name in ("plan", "before", "after")
    ]
    check(a["passed"] == b["passed"] > 0, "test count changed")
    check(a["checks"] == b["checks"] and a["checks"], "browser outcomes changed")
    check(set(plan["new"]) <= set(plan["old"]), "new advisory")
    for side in ["before", "after"]:
        check((root / (side + ".webm")).stat().st_size > 1000, "recording missing")
        if plan["repo"] == "jacquard":
            check(
                "rollback passed" in (root / (side + "-logs/postgres")).read_text(),
                "Postgres check missing",
            )
            signals = json.loads((root / side / ".jacquard/signals.json").read_text())
            expected = {p for s in signals.values() for p in s.get("addresses", [])}
            check(
                expected and expected <= {c["path"] for c in a["checks"]},
                "missing API contract",
            )
        # A drop in coverage can hide behind an unchanged test count.
        text = (root / (side + "-logs/tests")).read_text()
        names = sorted(
            re.sub(r" \[[^\]]+\]$", "", line)
            for line in text.splitlines()
            if line.startswith("(pass) ")
        )
        check(len(names) == a["passed"], "missing test identities")
        if side == "before":
            baseline = names
        else:
            check(names == baseline, "test identities changed")
    return plan, a, b


def compare(root):
    import fixes

    plan, a, b = verify(root)
    repo = plan["repo"]
    title = "Update " + " and ".join(
        f"{name} from {old} to {new}" for name, old, new in plan["updates"]
    )
    browser = (
        "Playwright checks (including session setup)"
        if repo == "guardian"
        else "Browser and HTTP checks"
    )
    summary = [
        "## " + title,
        "",
        f"Guardian tested both sides from `{plan['base']}` on macOS. All recorded outcomes matched. Review the dependency changes and the limits of this coverage before merging.",
        "",
        "| Measurement | Before | After | Change |",
        "|---|---:|---:|---:|",
    ]
    for name, x, y in [
        ("Bun tests passed", a["passed"], b["passed"]),
        (browser, len(a["checks"]), len(b["checks"])),
        ("Package advisory pairs", len(plan["old"]), len(plan["new"])),
    ]:
        summary.append(f"| {name} | {x} | {y} | {y - x:+} |")
    for key, name in [
        ("build", "Build"),
        ("tests", "Test suite"),
        ("browser", "Playwright with server startup"),
    ]:
        summary.append(
            f"| {name} | {a[key]:.2f}s | {b[key]:.2f}s | {b[key] - a[key]:+.2f}s |"
        )
    scope = (
        "S10 ran production Next.js builds against a local mock query service with test sessions. Coverage includes login, Guardian feed authorization, tenant boundaries on Machines and agent handoff. The videos replay six browser journeys at half speed, excluding session setup and API-only checks. Real Entra sign-in and production infrastructure were outside the test."
        if repo == "guardian"
        else "Jacquard ran production builds against the local Rust service and a GitHub fixture. The videos show both practice reviews, repository import, draft restoration and a checkpoint. Live OAuth and successful human signing were outside the test."
    )
    if plan["package"] == "pg":
        scope += " A separate check on both drivers used a disposable PostgreSQL server to verify parameterized JSONB inserts, reads and rollback. The browser journeys do not exercise the driver directly."
    summary += [
        "",
        "[Before video](EVIDENCE/before.webm) · [After video](EVIDENCE/after.webm) · [Results and lockfile changes](EVIDENCE/metrics.json)",
        "",
        scope,
        "",
        "These are single observations including setup and recording overhead. Cache state and background load can dominate timings. No latency guarantee is implied.",
        "",
        f"Changed lockfile entries: {len(plan['changes'])}. Audit counts are distinct package and advisory ID pairs across the workspace, including development dependencies. No new advisory pairs were detected.",
    ]
    if plan["new"]:
        summary += [
            "",
            "Remaining findings by package: "
            + ", ".join(
                f"`{k}` ({v})"
                for k, v in collections.Counter(
                    x.split()[0] for x in plan["new"]
                ).items()
            )
            + ".",
        ]
    changed = fixes.listed(root / "fix")
    if changed:
        summary += [
            "",
            "### Code changed for this update, including edits written by Claude"
            if (root / "ai-fix").exists()
            else "### Files regenerated for this update",
            "",
            *[f"- `{path}`" for path in changed],
            "",
            "The update failed without these edits or they refresh a generated file. The same tests ran on both sides and none were changed. Read each edit before merging.",
        ]
    save(root / "metrics.json", dict(plan=plan, before=a, after=b, fixed=changed))
    (root / "body.md").write_text("\n".join(summary))
    return title


def api(repo, route, payload=None):
    args = ["gh", "api", "repos/jdetle/" + repo + "/" + route]
    if payload is not None:
        args += ["--method", "POST", "--input", "-"]
    return json.loads(
        cmd(args, data=None if payload is None else json.dumps(payload).encode())
    )


def current(repo):
    return api(repo, "git/ref/heads/main")["object"]["sha"]


def pending(repo):
    return [
        p
        for p in api(repo, "pulls?state=open&per_page=100")
        if p["head"]["ref"].startswith("codex/proactive-")
    ]


def commit_files(repo, files, title, parent=None):
    import base64

    entries = []
    for name, path in files.items():
        check(
            path.is_file()
            and not path.is_symlink()
            and path.stat().st_size < 25_000_000,
            "invalid attachment",
        )
        blob = api(
            repo,
            "git/blobs",
            dict(
                content=base64.b64encode(path.read_bytes()).decode(), encoding="base64"
            ),
        )
        entries.append(dict(path=name, type="blob", mode="100644", sha=blob["sha"]))
    body = dict(tree=entries)
    if parent:
        body["base_tree"] = api(repo, "git/commits/" + parent)["tree"]["sha"]
    tree = api(repo, "git/trees", body)
    return api(
        repo,
        "git/commits",
        dict(message=title, tree=tree["sha"], parents=[parent] if parent else []),
    )["sha"]


def publish(root, create=True):
    import fixes

    check(not (ROOT / "paused").exists(), "publication paused")
    title = compare(root)
    plan = json.loads((root / "plan.json").read_text())
    repo = plan["repo"]
    check(repo in APPS and plan["package"] in PACKAGES[repo], "unsupported target")
    base = plan["base"]
    check(current(repo) == base and not pending(repo), "base moved or a PR is open")
    key = plan["package"] + "-" + plan["updates"][0][2]
    branch = "codex/proactive-" + key + "-" + base[:10]
    for role, ref in [("evidence", "evidence/" + branch), ("head", branch)]:
        state = root / (role + ".sha")
        if not state.exists():
            if role == "evidence":
                files = {
                    n: root / n for n in ["before.webm", "after.webm", "metrics.json"]
                }
                sha = commit_files(repo, files, "Playwright evidence for " + title)
            else:
                files = {
                    APPS[repo] + "/" + n: root / "resolution" / n
                    for n in ["package.json", "bun.lock"]
                } | {n: root / "fix" / n for n in fixes.listed(root / "fix")}
                sha = commit_files(repo, files, title, base)
            state.write_text(sha)
        sha = state.read_text()
        known = api(repo, "git/matching-refs/heads/" + ref)
        if not known:
            api(repo, "git/refs", dict(ref="refs/heads/" + ref, sha=sha))
        else:
            check(
                any(
                    r["ref"] == "refs/heads/" + ref and r["object"]["sha"] == sha
                    for r in known
                ),
                "ref conflict",
            )
    evidence = (root / "evidence.sha").read_text()
    body = (
        (root / "body.md")
        .read_text()
        .replace("EVIDENCE", f"https://github.com/jdetle/{repo}/blob/{evidence}")
    )
    check(not (ROOT / "paused").exists(), "paused before PR")
    check(
        current(repo) == base and not pending(repo),
        "base moved or another update opened",
    )
    check(
        api(repo, "git/ref/heads/" + branch)["object"]["sha"]
        == (root / "head.sha").read_text(),
        "branch changed",
    )
    request = dict(title=title, body=body, head=branch, base="main", draft=True)
    save(root / "request.json", request)
    if create:
        pr = api(repo, "pulls", request)
        print(pr["html_url"], flush=True)
        save(root / "published.json", dict(url=pr["html_url"], number=pr["number"]))


def montage(folder, target):
    app = folder / APPS["guardian"]
    clips = sorted((app / "test-results").glob("*/video.webm"))
    clips = [p for p in clips if not p.parent.name.startswith("auth.")]
    check(
        len(clips) >= 6 and all(app in p.resolve().parents for p in clips),
        "incomplete console recordings",
    )
    # Slow the short Playwright interactions to half speed, omitting cookie setup.
    params = []
    for path in clips:
        params += ["-i", str(path)]
    output = folder / "results/journeys.webm"
    cmd(
        sandbox(folder)
        + [
            "ffmpeg",
            "-v",
            "error",
            "-y",
            *params,
            "-filter_complex",
            f"concat=n={len(clips)}:v=1:a=0,setpts=2*PTS",
            "-an",
            "-c:v",
            "libvpx-vp9",
            "-threads",
            "2",
            "-deadline",
            "realtime",
            "-cpu-used",
            "6",
            "-crf",
            "28",
            "-b:v",
            "0",
            str(output),
        ],
        folder,
        env_for(folder),
    )
    shutil.copyfile(output, target)


def idle():
    state = json.loads((HOME / ".guardian/state.json").read_text())
    work = state["work"]
    stamp = datetime.datetime.fromisoformat(state["sampled_at"].replace("Z", "+00:00"))
    hid = re.search(
        rb'"HIDIdleTime" = (\d+)', cmd(["ioreg", "-c", "IOHIDSystem", "-d", "1", "-r"])
    )
    return (
        0 <= time.time() - stamp.timestamp() < 30
        and work["agents_working"] == 0
        and not work["running"]
        and hid
        and int(hid[1]) >= 300_000_000_000
        and b"AC Power" in cmd(["pmset", "-g", "batt"])
        and state["cpu_percent"] < 50
        and state["pressure"] in ("clear", "strained")
        and state["resource_budget"]["heavy_limit"] > 0
    )


def services(checkout, sha, root):
    # Cache only the two local fixture services. Invalidate when Rust sources or toolchain move.
    index = cmd(
        [
            "git",
            "ls-tree",
            "-r",
            sha,
            "--",
            "Cargo.lock",
            "Cargo.toml",
            "crates",
            "rust-toolchain.toml",
            ".cargo",
            "xtask",
        ],
        checkout,
    )
    check(index, "missing service sources")
    cache = ROOT / "binaries" / hashlib.sha256(index).hexdigest()
    names = ["jac-serve", "jac-github-fake"]
    if not all((cache / n).is_file() for n in names):
        folder = root / "before"
        env = env_for(folder)
        toolchain = HOME / ".rustup/toolchains/1.92.0-aarch64-apple-darwin/bin"
        env.update(
            PATH=str(toolchain) + ":" + PATH,
            CARGO_INCREMENTAL="0",
            CARGO_PROFILE_DEV_DEBUG="0",
            CARGO_BUILD_JOBS="2",
            CARGO_HOME=str(folder / "home/cargo"),
        )
        registry = folder / "home/cargo/registry"
        registry.mkdir(parents=True)
        for name in ["cache", "index", "src"]:
            (registry / name).symlink_to(HOME / ".cargo/registry" / name)
        run_logged(
            sandbox(folder)
            + [
                "cargo",
                "build",
                "--locked",
                "--offline",
                "--bin",
                names[0],
                "--bin",
                names[1],
            ],
            folder,
            env,
            root / "services.log",
            1200,
        )
        cache.mkdir(parents=True, exist_ok=True)
        for name in names:
            shutil.copy2(folder / "target/debug" / name, cache / name)
    for side in ["before", "after"]:
        dst = root / side / "target/debug"
        dst.mkdir(parents=True, exist_ok=True)
        for name in names:
            shutil.copy2(cache / name, dst / name)


def checkout_main(repo, dest):
    sha = current(repo)
    cmd(["git", "init", "--bare", "-q", str(dest)])
    cmd(
        [
            "git",
            "-c",
            "credential.helper=",
            "-c",
            "credential.helper=!gh auth git-credential",
            "fetch",
            "-q",
            "--depth=1",
            f"https://github.com/jdetle/{repo}.git",
            "refs/heads/main",
        ],
        dest,
    )
    check(
        cmd(["git", "rev-parse", "FETCH_HEAD"], dest).decode().strip() == sha,
        "branch moved",
    )
    return sha


def batch(tasks, directory):
    plan = directory / "jobs.json"
    save(plan, tasks)
    subprocess.run(
        [
            "guardian",
            "work",
            "batch",
            str(plan),
            "--run",
            "--slots",
            "1",
            "--wait-seconds",
            "300",
            "--out",
            str(directory / "queue"),
        ],
        check=True,
    )


def excerpt(root):
    """The end of the failed step, plus the detail above each failed test."""
    logs = [p for p in (root / "after-logs").glob("*") if p.is_file()]
    if not logs:
        return ""
    lines = max(logs, key=lambda p: p.stat().st_mtime).read_text(errors="replace")
    lines = lines.splitlines()
    keep = set(range(max(0, len(lines) - 60), len(lines)))
    for i, line in enumerate(lines):
        if line.startswith("(fail)"):
            keep |= set(range(max(0, i - 60), i + 1))
    return "\n".join(lines[i][:400] for i in sorted(keep))[-12000:]


def attempt(root, dest, tasks):
    """Run one trial and say whose fault a failure is."""
    dest.mkdir(parents=True, exist_ok=True)
    try:
        batch(tasks, dest)
    except subprocess.CalledProcessError:
        report = dest / "queue/status.json"
        if not report.exists():
            raise Deferred("another batch is running") from None
        rows = json.loads(report.read_text())["tasks"]
        if any(r["status"] == "deferred" or r.get("exit") == 75 for r in rows):
            raise Deferred("no capacity") from None
        bad = [r for r in rows if r["status"] in ("failed", "timeout")]
        if [r["id"].rsplit("-", 1)[-1] for r in bad] != ["after"]:
            raise
        raise UpdateFailed(bad[0]["status"]) from None
    try:
        verify(root)
    except (ValueError, OSError) as err:
        raise UpdateFailed(str(err)) from None


def tree_of(repo, checkout, sha):
    ref = sha + ":" + APPS[repo]
    return cmd(["git", "rev-parse", ref], checkout).decode().strip()


def tries(repo):
    path = ROOT / (repo + "-failed.json")
    return json.loads(path.read_text()) if path.exists() else {}


def choose(repo, offers, tree):
    """Untried updates first. A failed one returns when the app's code changes."""
    failed = tries(repo)

    def count(offer):
        row = failed.get(offer_key(offer), {})
        return row.get("count", 0) if row.get("tree") == tree else 0

    return sorted((o for o in offers if count(o) < MAX_TRIES), key=count)


def offer_key(offer):
    return offer["package"] + "-" + offer["updates"][0][2]


def record_failure(repo, offer, tree, reason):
    failed = tries(repo)
    key = offer_key(offer)
    row = failed.get(key, {})
    count = row.get("count", 0) if row.get("tree") == tree else 0
    failed[key] = dict(tree=tree, count=count + 1, reason=reason[:240], at=time.time())
    save(ROOT / (repo + "-failed.json"), failed)


def state_plan(root):
    return json.loads((root / "plan.json").read_text())["updates"]


def remember(repo, event):
    with (ROOT / "history.jsonl").open("a") as stream:
        stream.write(json.dumps(dict(repo=repo, at=time.time(), **event)) + "\n")


def scan(repo, checkout, sha, temp):
    offers = []
    for pkg in PACKAGES[repo]:
        probe = temp / ("probe-" + pkg)
        try:
            if prepare(repo, checkout, sha, pkg, probe):
                info = json.loads((probe / "plan.json").read_text())
                offers.append(
                    dict(
                        package=pkg,
                        updates=info["updates"],
                        removed=len(info["old"]) - len(info["new"]),
                    )
                )
        except Exception as err:
            remember(
                repo,
                dict(status="resolution failed", package=pkg, reason=str(err)[:200]),
            )
        finally:
            if probe.exists():
                shutil.rmtree(probe)
    return sorted(offers, key=lambda o: -o["removed"])


def tick(repo, scan_only=False):
    import fixes

    status = ROOT / (repo + ".json")
    now = time.time()
    previous = json.loads(status.read_text()) if status.exists() else {}
    if not scan_only:
        if not idle():
            return
        if now < previous.get("next", 0):
            # Recheck only the review, not the registry, until the daily scan is due.
            if previous.get("status") != "waiting for review" or pending(repo):
                return
    with tempfile.TemporaryDirectory(
        dir="/private/tmp", prefix="guardian-trial-"
    ) as tmp:
        temp = Path(tmp)
        checkout = temp / "git"
        sha = checkout_main(repo, checkout)
        open_prs = pending(repo)
        offers = scan(repo, checkout, sha, temp)
        state = dict(
            base=sha, checked=now, queue=offers, open=[p["html_url"] for p in open_prs]
        )

        def finish(reason, delay=86400):
            state.update(status=reason, next=now + delay)
            save(status, state)
            remember(repo, state)

        if open_prs:
            return finish("waiting for review")
        if not offers:
            return finish("no eligible candidate")
        if scan_only or not idle():
            return finish("queued", 1800)
        if shutil.disk_usage(temp).free < 8_000_000_000:
            return finish("waiting for disk", 1800)
        # Respect a previous decline. Never open another PR for the same selected version.
        tree = tree_of(repo, checkout, sha)
        ready = choose(repo, offers, tree)
        if not ready:
            return finish("every update failed and needs a person")
        for offer in ready:
            pkg = offer["package"]
            key = offer_key(offer)
            refs = api(repo, "git/matching-refs/heads/codex/proactive-" + key + "-")
            if not refs and not api(
                repo, "git/matching-refs/heads/evidence/codex/proactive-" + key + "-"
            ):
                break
        else:
            return finish("already proposed")
        root = temp / "trial"
        check(prepare(repo, checkout, sha, pkg, root), "candidate changed")
        check(
            json.loads((root / "plan.json").read_text())["updates"] == offer["updates"],
            "registry moved",
        )
        dest = ROOT / "runs" / repo / str(int(now))
        dest.mkdir(parents=True)
        finish("testing", 21600)
        try:
            tasks = [job(repo, root, s) for s in ["before", "after"]]
            tasks[1]["needs"] = [tasks[0]["id"]]
            if repo == "jacquard":
                tasks[0]["needs"] = ["services"]
                tasks.insert(
                    0,
                    dict(
                        id="services",
                        argv=[
                            sys.executable,
                            "-I",
                            str(HERE / "runner.py"),
                            "services",
                            str(checkout),
                            sha,
                            str(root),
                        ],
                        heavy=True,
                        memory_mb=512,
                        timeout=1500,
                    ),
                )
            try:
                try:
                    attempt(root, dest, tasks)
                except UpdateFailed as err:
                    if str(err) == "timeout" or not fixes.enabled(ROOT):
                        raise
                    log = excerpt(root)
                    (dest / "failure.txt").write_text(log)
                    source = root / "source"
                    candidate(repo, checkout, sha, root, source)
                    try:
                        fixes.ask_claude(
                            source, root, APPS[repo], state_plan(root), str(err), log
                        )
                    except (ValueError, OSError, subprocess.SubprocessError) as why:
                        raise UpdateFailed(f"{err}; {why}") from None
                    shutil.rmtree(root / "after")
                    shutil.rmtree(root / "after-logs", ignore_errors=True)
                    candidate(repo, checkout, sha, root, root / "after")
                    attempt(root, dest / "fixed", [job(repo, root, "after")])
            except Deferred:
                return finish("waiting for capacity", 1800)
            except UpdateFailed as err:
                record_failure(repo, offer, tree, str(err))
                state["failed"] = key
                return finish("update failed, trying the next one", 1800)
            for name in ["package.json", "bun.lock"]:
                check(
                    (root / "after" / APPS[repo] / name).read_bytes()
                    == (root / "resolution" / name).read_bytes(),
                    "tested files changed",
                )
                check(
                    (root / "before" / APPS[repo] / name).read_bytes()
                    == cmd(
                        ["git", "show", sha + ":" + APPS[repo] + "/" + name], checkout
                    ),
                    "baseline files changed",
                )
            for side in ["before", "after"]:
                shutil.copyfile(root / (side + ".webm"), dest / (side + ".webm"))
            publish(root)
            state["open"] = [json.loads((root / "published.json").read_text())["url"]]
            finish("waiting for review")
        finally:
            for name in [
                "plan.json",
                "metrics.json",
                "before.json",
                "after.json",
                "published.json",
            ]:
                if (root / name).exists():
                    shutil.copyfile(root / name, dest / name)
            for log in root.glob("*-logs/*"):
                if log.is_file() and not log.is_symlink():
                    (dest / (log.parent.name + "-" + log.name)).write_bytes(
                        log.read_bytes()[-64000:]
                    )


def main():
    ROOT.mkdir(mode=0o700, parents=True, exist_ok=True)
    op = sys.argv[1]
    if op == "tick":
        save(
            ROOT / "last-tick.json",
            {"time": time.time(), "paused": (ROOT / "paused").exists()},
        )
    if op in ("services", "measure"):
        # A build can briefly keep CPU high after it has exited.
        for _ in range(12):
            if (ROOT / "paused").exists():
                sys.exit(75)
            if idle():
                break
            time.sleep(5)
        else:
            sys.exit(75)
        if op == "services":
            services(Path(sys.argv[2]), sys.argv[3], Path(sys.argv[4]))
        else:
            measure(sys.argv[2], Path(sys.argv[3]), sys.argv[4])
        return
    check(op in ("tick", "scan"), "use tick or scan")
    with (ROOT / "schedule.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        failed = False
        for repo in APPS:
            if (ROOT / "paused").exists():
                return
            try:
                tick(repo, op == "scan")
            except Exception as err:
                failed = True
                event = dict(
                    status="held", reason=str(err)[:240], next=time.time() + 21600
                )
                remember(repo, event)
                save(ROOT / (repo + ".json"), event)
                print(repo, err, file=sys.stderr)
        if failed:
            raise SystemExit(1)


if __name__ == "__main__":
    main()
