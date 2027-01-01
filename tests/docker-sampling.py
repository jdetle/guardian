"""Run guardiand against a private, deliberately stalled Docker socket on macOS."""
from datetime import datetime
import json
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import time


def respond(conn, data):
    body = json.dumps(data).encode()
    conn.sendall(b"HTTP/1.0 200 OK\r\nContent-Type: application/json\r\n\r\n" + body)
    conn.close()


def exercise(home, server, proc):
    state = home / ".guardian/state.json"
    updates = home / "updates"
    times = []
    held = []
    lists = 0
    start = time.monotonic()
    deadline = start + 54
    recovered = False
    while time.monotonic() < deadline:
        assert proc.poll() is None, "daemon exited early"
        if state.exists():
            sample = json.loads(state.read_text())
            stamp = datetime.fromisoformat(sample["sampled_at"].replace("Z", "+00:00")).timestamp()
            if not times or stamp != times[-1]:
                times.append(stamp)
                if len(times) == 1:
                    assert time.monotonic() - start < 3.8, "startup blocked on docker version"
                if len(times) > 1:
                    assert 1.3 < times[-1] - times[-2] < 3.2, times
                docker = sample["docker"]
                if docker["available"]:
                    assert docker["running_containers"] == 2 and docker["total_memory_mb"] == 6
                    recovered = True
                elif recovered and "idle VM" in docker.get("warning", ""):
                    # Failed reads invalidate the preceding success. No queued
                    # throttle decisions should run during the second outage.
                    break
        try:
            conn, _ = server.accept()
        except socket.timeout:
            continue
        conn.settimeout(2)
        request = b""
        while b"\r\n\r\n" not in request:
            chunk = conn.recv(4096)
            assert chunk
            request += chunk
        method, path, _ = request.split(b"\r\n")[0].split()
        assert method == b"GET", request
        if lists < 3:
            assert not updates.exists(), "unexpected action on incomplete data"
        if path == b"/containers/json":
            lists += 1
            if lists in (2, 3):
                respond(conn, [{"Names": ["/db-1"], "Id": "db", "State": "running"},
                               {"Names": ["/worker"], "Id": "job", "State": "running"}])
            else:
                held.append(conn)  # first list and all lists after recovery hang
        else:
            assert path.startswith((b"/containers/db/stats?", b"/containers/job/stats?"))
            if lists == 2:
                held.append(conn)  # also stall an individual container
            else:
                respond(conn, {"memory_stats": {"usage": 3 * 1024 * 1024}})
    else:
        raise AssertionError(("no recovery and second outage", lists, times))
    assert len(times) >= 9 and lists == 7, times
    assert abs((times[-1] - times[0]) / (len(times) - 1) - 2) < 0.1, times
    commands = updates.read_text().splitlines()
    assert len(commands) == 1 and commands[0].endswith(" -- job"), commands
    assert commands[0].startswith(f"--host unix://{home}/engine.sock update --cpus "), commands
    print("Host sample intervals (seconds):", [round(b-a, 3) for a, b in zip(times, times[1:])])
    print("List stall, stats stall, recovery, hung CLI and unsafe recovery warning passed")
    # Keep the socket stalled while checking that shutdown doesn't wait on it.
    proc.terminate()
    assert proc.wait(timeout=3.5) == 0
    for conn in held:
        conn.close()


with tempfile.TemporaryDirectory(dir="/tmp") as tmp, socket.socket(socket.AF_UNIX) as server:
    home = Path(tmp)
    server.bind(str(home / "engine.sock"))
    server.listen()
    server.settimeout(0.05)
    (home / ".guardian").mkdir()
    (home / ".guardian/config.toml").write_text(f"""
sample_interval_secs = 2
[docker]
socket_path = "{home}/engine.sock"
enabled = true
auto_throttle = true
auto_recover = true
essential_containers = ["db"]
[disk]
enabled = false
[fork_guard]
enabled = false
[thresholds]
strained_memory_gb = 10000.0
critical_memory_gb = 9000.0
""")
    fake = home / "docker"
    fake.write_text('#!/bin/sh\nif [ "$1" = version ]; then exec /bin/sleep 30; fi\necho "$*" >> "$HOME/updates"\nexec /bin/sleep 30\n')
    fake.chmod(0o700)
    env = {"HOME": tmp, "PATH": f"{tmp}:/usr/bin:/bin", "TMPDIR": tmp}
    daemon = Path(sys.argv[1]).resolve()
    process = subprocess.Popen([daemon], cwd=tmp, env=env)
    try:
        exercise(home, server, process)
    finally:
        if process.poll() is None:
            process.kill()
            process.wait()
