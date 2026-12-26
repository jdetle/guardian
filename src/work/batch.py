"""Explicit foreground queues for trusted, bounded checks. Embedded in guardian."""
import argparse
import datetime as dt
import fcntl
import hashlib
import json
import math
import os
from pathlib import Path
import re
import signal
import subprocess
import sys
import time


def require(ok, message):
    if not ok:
        raise ValueError(message)


def expand(tasks):
    """Partition independent file arguments and fan in their dependents."""
    groups = {}
    expanded = []
    for original in tasks:
        require(isinstance(original, dict), "expected job object")
        task = original.copy()
        name = task["id"]
        require(name not in groups, "duplicate id")
        if "shards" not in task:
            groups[name] = [name]
            expanded.append(task)
            continue
        count = task.pop("shards")
        items = task.pop("items")
        require(isinstance(items, list) and type(count) is int and 1 <= count <= min(64, len(items))
                and len(set(items)) == len(items), "invalid shard count or duplicate input")
        groups[name] = [f"{name}-{i+1}" for i in range(count)]
        for i, key in enumerate(groups[name]):
            expanded.append(dict(task, id=key, argv=task["argv"] + items[i::count]))
    require(len(expanded) <= 512, "too many expanded tasks")
    for job in expanded:
        parents = job.get("needs", [])
        require(isinstance(parents, list), "invalid needs")
        job["needs"] = [key for group in parents for key in groups.get(group, [group])]
    return expanded


def plan_for(tasks):
    require(isinstance(tasks, list) and 0 < len(tasks) <= 512, "expected 1 to 512 tasks")
    jobs = {}
    for task in expand(tasks):
        require(isinstance(task, dict) and not set(task) - {
            "id", "argv", "needs", "lock", "priority", "memory_mb", "timeout", "heavy"
        }, "unknown job field")
        job = dict(needs=[], priority=0, lock="", timeout=120, heavy=False)
        job.update(task)
        key = job["id"]
        require(re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._-]{0,79}", key)
                and key.lower() not in jobs and key.lower() == key, "duplicate or invalid id")
        for name, low, high in [("timeout", 1, 3600), ("priority", 0, 100),
                                ("memory_mb", 16, 1048576)]:
            require(type(job[name]) is int and low <= job[name] <= high, "invalid " + name)
        require(isinstance(job["heavy"], bool) and isinstance(job["lock"], str), "invalid resource")
        require(isinstance(job["needs"], list) and all(isinstance(x, str) for x in job["needs"]),
                "invalid needs")
        args = job["argv"]
        require(isinstance(args, list) and args and args[0] and
                all(isinstance(a, str) and "\0" not in a for a in args), "invalid argv")
        jobs[key] = job
    order = []
    done = set()
    while len(order) < len(jobs):
        ready = [k for k in jobs if k not in done and set(jobs[k]["needs"]) <= done]
        require(ready, "missing dependency or cycle")
        order.extend(ready)
        done.update(ready)
    return {k: jobs[k] for k in order}


def capacity(sample, slots, now):
    age = now - dt.datetime.fromisoformat(sample["sampled_at"].replace("Z", "+00:00")).timestamp()
    budget = sample["resource_budget"]
    if not -1 <= age <= 30:
        return 0, 0, 0, "stale sample"
    if (sample["pressure"] not in ("clear", "strained") or budget["legacy_deny"]
            or any(budget[k] not in ("comfortable", "constrained")
                   for k in ("cpu", "memory", "thermal", "disk", "paging"))):
        return 0, 0, 0, "resource pressure"
    cores = int(sample["cpu_cores"])
    idle = math.floor(cores * (100 - sample["cpu_percent"]) / 100)
    memory = int(sample["memory_available_gb"] * 1024) - 768
    heavy = budget["heavy_limit"] - budget["active"]
    limit = min(slots, max(1, cores - 1), max(0, idle))
    if sample["pressure"] == "strained" or budget["recovering"]:
        limit = min(limit, 2)
    return limit, memory, heavy, "waiting for headroom"


def measure(directory, slots):
    try:
        return capacity(json.loads((directory / "state.json").read_text()), slots, time.time())
    except (OSError, ValueError, TypeError, KeyError, OverflowError, AttributeError):
        return 0, 0, 0, "no usable Guardian sample"


def kill_group(proc):
    try:
        os.killpg(proc.pid, signal.SIGKILL)
    except ProcessLookupError:
        pass
    proc.wait()


def fingerprint_for(jobs):
    return hashlib.sha256(json.dumps(jobs, sort_keys=True).encode()).hexdigest()


def timings(jobs, report):
    require(report["queue_sha256"] == fingerprint_for(jobs), "history belongs to another queue")
    estimates = {row["id"]: row["seconds"] for row in report["tasks"]
                 if row["status"] == "passed"}
    require(len(report["tasks"]) == len(jobs) and estimates.keys() == jobs.keys() and all(math.isfinite(v) and v >= 0
            for v in estimates.values()), "history must contain one complete successful run")
    return estimates


def execute(jobs, out, slots, wait, sample, estimates=None):
    estimates = estimates or {}
    out.mkdir(mode=0o700)
    start = time.monotonic()
    rows = {k: dict(id=k, status="waiting", needs=j["needs"]) for k, j in jobs.items()}
    running = {}
    history = []
    peak = 0
    idle = start

    fingerprint = fingerprint_for(jobs)

    def save():
        elapsed = time.monotonic() - start
        busy = sum(row.get("seconds", 0) for row in rows.values())
        report = dict(elapsed=elapsed, slots=slots, peak=peak, job_seconds=busy,
                      queue_sha256=fingerprint, history_seconds=estimates,
                      tasks=list(rows.values()), capacity=history)
        temp = out / "status.tmp"
        temp.write_text(json.dumps(report, indent=2))
        temp.replace(out / "status.json")

    try:
        while True:
            previous = (len(history), tuple(row["status"] for row in rows.values()))
            for k, proc in list(running.items()):
                row = rows[k]
                code = proc.poll()
                if code is None and time.monotonic() - start - row["start"] < jobs[k]["timeout"]:
                    continue
                if code is None:
                    kill_group(proc)
                row.update(status="timeout" if code is None else "passed" if code == 0 else "failed",
                           exit=code, seconds=time.monotonic() - start - row["start"])
                del running[k]
                idle = time.monotonic()
            ready = []
            for k, row in rows.items():
                if row["status"] != "waiting":
                    continue
                parents = [rows[p]["status"] for p in jobs[k]["needs"]]
                if any(s in ("failed", "blocked", "timeout") for s in parents):
                    row.update(status="blocked")
                elif all(s == "passed" for s in parents):
                    ready.append(k)
            if not ready and not running:
                break
            limit, memory, heavy, reason = sample()
            snapshot = dict(slots=limit, heavy=heavy, reason=reason if limit == 0 else "")
            if not history or snapshot != history[-1]["budget"]:
                history.append(dict(at=time.monotonic() - start, budget=snapshot))
            for k in running:
                memory -= jobs[k]["memory_mb"]
                heavy -= jobs[k]["heavy"]
            for k in sorted(ready, key=lambda k: (-jobs[k]["priority"], -estimates.get(k, 0))):
                j = jobs[k]
                if len(running) >= limit:
                    break
                if j["memory_mb"] > memory or (j["heavy"] and heavy < 1):
                    continue
                if j["lock"] and any(jobs[r]["lock"] == j["lock"] for r in running):
                    continue
                with (out / (k + ".log")).open("xb") as log:
                    rows[k].update(start=time.monotonic() - start, status="running")
                    try:
                        running[k] = subprocess.Popen(j["argv"], stdin=subprocess.DEVNULL,
                            stdout=log, stderr=subprocess.STDOUT, start_new_session=True)
                    except OSError as error:
                        log.write(str(error).encode())
                        rows[k].update(status="failed", seconds=0)
                        break
                heavy -= j["heavy"]
                memory -= j["memory_mb"]
                peak = max(peak, len(running))
            if not running and all(rows[k]["status"] == "waiting" for k in ready):
                if time.monotonic() - idle >= wait:
                    for row in rows.values():
                        if row["status"] == "waiting":
                            row.update(status="deferred", reason=reason)
                    break
            if previous != (len(history), tuple(row["status"] for row in rows.values())):
                save()
            time.sleep(0.02 if running else 0.25)
    finally:
        for k, proc in running.items():
            kill_group(proc)
            rows[k].update(status="cancelled", seconds=time.monotonic() - start - rows[k]["start"])
        if running or sys.exc_info()[0] is not None:
            for row in rows.values():
                if row["status"] in ("waiting", "running"):
                    row.update(status="cancelled")
        save()
    return all(r["status"] == "passed" for r in rows.values())


def main():
    p = argparse.ArgumentParser()
    p.add_argument("plan", type=Path)
    p.add_argument("--history", type=Path)
    p.add_argument("--run", action="store_true")
    p.add_argument("--out", type=Path)
    p.add_argument("--slots", type=int, default=4)
    p.add_argument("--wait", type=int, default=120)
    a = p.parse_args()
    require(1 <= a.slots <= 32 and 0 <= a.wait <= 86400, "invalid slots or wait")
    jobs = plan_for(json.loads(a.plan.read_text()))
    estimates = timings(jobs, json.loads(a.history.read_text())) if a.history else {}
    if not a.run:
        print(json.dumps(list(jobs.values()), indent=2))
        return True
    require(a.out, "supply --out")
    directory = Path.home() / ".guardian"
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    with (directory / "batch.lock").open("a") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            raise ValueError("another foreground batch is running")
        ok = execute(jobs, a.out, a.slots, a.wait, lambda: measure(directory, a.slots), estimates)
        print(a.out / "status.json")
        return ok


if __name__ == "__main__":
    try:
        sys.exit(0 if main() else 1)
    except (OSError, ValueError, KeyError, TypeError, KeyboardInterrupt) as error:
        sys.exit("Batch stopped: " + str(error))
