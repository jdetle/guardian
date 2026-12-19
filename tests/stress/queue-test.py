"""Exercise the installed CLI with concurrent hook-style producers and pops."""
import json
import os
import subprocess
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

if os.environ.get("TEST_MODE") != "containerized":
    raise SystemExit("Run with the guardian-test Docker Compose service")

cli = Path(os.environ["GUARDIAN_DIR"]) / "guardian-queue.sh"


def run(*args, payload="", status=0):
    result = subprocess.run([cli, *args], text=True, input=payload, capture_output=True, timeout=10)
    assert result.returncode == status, result
    return result.stdout.strip()


def race(i):
    if i % 2:
        return run("pop")
    return run("enqueue-blocked-json", payload=json.dumps({"promptText": f"job {i}\n✓"}))


with tempfile.TemporaryDirectory() as scratch:
    path = Path(scratch) / "queue.jsonl"
    os.environ["GUARDIAN_QUEUE_FILE"] = str(path)
    assert run("count") == "0"
    assert run("peek") == run("pop") == "(empty)"
    run("enqueue-blocked-json", payload="{", status=1)
    run("enqueue-blocked-json", payload="{}", status=2)
    assert run("count") == "0"
    # Enough older jobs that every pop must remove a seed, never a new job.
    for i in range(24):
        run("add", str(i), "seed")
    assert json.loads(run("peek"))["title"] == "0"
    with ThreadPoolExecutor(max_workers=6) as pool:
        results = list(pool.map(race, range(48)))
    rows = [json.loads(line) for line in path.read_text().splitlines()]
    assert run("count") == "24"
    assert {row["id"] for row in rows} == set(results[::2])
    assert {row["body"] for row in rows} == {f"job {i}\n✓" for i in range(0, 48, 2)}
    assert path.stat().st_mode & 0o777 == 0o600
