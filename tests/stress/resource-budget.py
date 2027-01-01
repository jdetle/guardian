"""Exercise shipped hook adapters without touching a live agent or starting real jobs."""
import concurrent.futures
import datetime as dt
import json
import os
from pathlib import Path
import statistics
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[2]
CLI = Path(sys.argv[1] if len(sys.argv) > 1 else ROOT / "target/debug/guardian").resolve()
assert CLI.is_file(), "cargo build --bin guardian first"
with tempfile.TemporaryDirectory() as tmp:
    env = dict(os.environ, HOME=tmp)
    home = Path(tmp) / ".guardian"
    home.mkdir()
    (home / "guardian").symlink_to(CLI)
    marker = home / "blocking_on"
    ledger = home / "reservations.json"
    marker.touch()

    def state(age=0, **updates):
        budget = dict(profile="balanced", heavy_limit=2, subagent_limit=2, active=0,
                      subagents=0, reasons=[], recovering=False, activity=[], seen={},
                      legacy_deny=False, **dict.fromkeys(["cpu", "memory", "disk", "thermal", "paging"], "comfortable"))
        budget.update(updates)
        timestamp = dt.datetime.now(dt.timezone.utc) - dt.timedelta(seconds=age)
        (home / "state.json").write_text(json.dumps(dict(sampled_at=timestamp.isoformat(), resource_budget=budget)))
        ledger.unlink(missing_ok=True)

    def hook(client, cmd="cargo build", call="a", event="pre-tool-use", tool=None):
        script = ROOT / "hooks" / ("" if client == "cursor" else client) / (event + ".sh")
        data = dict(tool_name=tool or ("Shell" if client == "cursor" else "Bash"),
                    tool_input=dict(command=cmd), tool_use_id=call)
        data["conversation_id" if client == "cursor" else "session_id"] = "test"
        if event == "post-tool-use" and client == "claude":
            data["hook_event_name"] = "PostToolUseFailure"
        out = subprocess.check_output(["bash", script], env=env, input=json.dumps(data), text=True, timeout=10)
        result = json.loads(out or "{}")
        decision = result.get("permission") if client == "cursor" else result.get("hookSpecificOutput", {}).get("permissionDecision")
        if client != "cursor":
            assert decision != "allow"
            if result.get("hookSpecificOutput", {}).get("additionalContext"):
                assert result["systemMessage"] == result["hookSpecificOutput"]["additionalContext"]
        return decision == "deny"

    def guidance(prompt):
        script = ROOT / "hooks/codex/user-prompt-submit.sh"
        return subprocess.check_output(["bash", script], env=env, text=True, timeout=10,
                                       input=json.dumps(dict(session_id="p", prompt=prompt)))

    state()
    assert "one worker" not in guidance("Run all tests")
    state(memory="constrained", reasons=["Memory low"], heavy_limit=1, subagent_limit=0)
    assert "one worker" in json.loads(guidance("Run all tests"))["systemMessage"]
    for prompt in ("Run all tests in CI", "How do I build?", "Explain the latest commit"):
        assert "one worker" not in guidance(prompt)
    clients = ["cursor", "claude", "codex"]
    state(disk="critical")
    for c in clients:
        assert hook(c, "docker pull private-image")
        assert not hook(c, "git status")
    assert not hook("codex", "pytest")
    assert "private-image" not in ledger.read_text()
    state(memory="constrained", heavy_limit=1, subagent_limit=0)
    assert hook("codex", tool="spawn_agent")
    assert hook("cursor", "npx playwright test")
    with concurrent.futures.ThreadPoolExecutor(3) as pool:
        results = list(pool.map(lambda c: hook(c, "cargo build -j1"), clients))
    assert sum(results) == 2, results
    winner = clients[results.index(False)]
    hook(winner, event="post-tool-use")
    assert not json.loads(ledger.read_text())["leases"]
    assert not hook("claude", "pytest")
    hook("claude", event="post-tool-use")
    assert "failed" in ledger.read_text()
    assert not hook("codex", "pytest")
    hook("codex", event="stop")
    assert not json.loads(ledger.read_text())["leases"]
    assert not hook("cursor", "pytest", None)
    book = json.loads(ledger.read_text())
    assert book["leases"][0]["until"] <= time.time() + 12
    book["leases"][0]["until"] = 0
    ledger.write_text(json.dumps(book))
    assert not hook("codex", "pytest")
    # A missing post-tool callback holds its slot only for the current boot.
    state(heavy_limit=1, subagent_limit=1)
    assert not hook("codex", "pytest")
    assert hook("claude", "pytest")
    book = json.loads(ledger.read_text())
    assert book["boot"] is not None
    book["boot"] ^= 1
    ledger.write_text(json.dumps(book))
    assert not hook("claude", "pytest")
    assert len(json.loads(ledger.read_text())["leases"]) == 1
    state(cpu="critical", heavy_limit=0, subagent_limit=0)
    assert hook("codex")
    assert not hook("cursor", "custom_script.sh")
    marker.unlink()
    assert not hook("claude")
    marker.touch()
    subprocess.run([CLI, "snooze", "1"], env=env, check=True, stdout=subprocess.DEVNULL)
    assert not hook("cursor")
    assert "one worker" not in guidance("Run all tests")
    (home / "snooze_until").unlink()
    for age in (-60, 60):
        state(age, disk="critical")
        assert not hook("cursor")
    state(profile="advisory", disk="critical")
    assert not hook("codex")
    (home / "state.json").write_text("{")
    assert not hook("claude")
    print("Resource budget scenarios passed")
    for c in clients:
        state(seen={c: int(time.time())})
        times = []
        for _ in range(21):
            start = time.monotonic()
            hook(c, "git status")
            times.append((time.monotonic() - start) * 1000)
        print(f"{c} lightweight hook including process launch: median {statistics.median(times):.1f} ms, p95 {sorted(times)[-2]:.1f} ms")
