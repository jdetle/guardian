#!/bin/bash
# Guardian agent work queue — JSONL at ~/.guardian/agent_queue.jsonl
set -euo pipefail

GUARDIAN_DIR="${GUARDIAN_DIR:-$HOME/.guardian}"
QUEUE_FILE="${GUARDIAN_QUEUE_FILE:-$GUARDIAN_DIR/agent_queue.jsonl}"
MAX_BODY_CHARS="${GUARDIAN_QUEUE_MAX_BODY:-200000}"

# Keep the hook payload on fd 3. The heredoc occupies Python's stdin.
exec python3 - "$QUEUE_FILE" "$MAX_BODY_CHARS" "$@" 3<&0 <<'PY'
import fcntl
import json
import os
import shutil
import sys
import tempfile
import uuid
from datetime import datetime, timezone

path, limit, *args = sys.argv[1:]
cmd = args[0] if args else ""
if cmd not in ("add", "list", "peek", "pop", "count", "enqueue-blocked-json"):
    sys.exit("usage: guardian-queue add <title> <body> | list | peek | pop | count | enqueue-blocked-json <stdin-json>")

def new_record():
    extra = {}
    if cmd == "add":
        if len(args) < 3:
            sys.exit("usage: guardian-queue add <title> <body>")
        title, body = args[1], " ".join(args[2:])[:int(limit)]
        source = "cli"
    else:
        with os.fdopen(3, encoding="utf-8") as payload:
            try:
                data = json.load(payload)
            except ValueError:
                sys.exit(1)
        if not isinstance(data, dict):
            sys.exit(1)
        fields = ("prompt", "promptText", "text", "message", "submission", "contents")
        body = next((data[k] for k in fields if data.get(k)), "")
        body = (json.dumps(body) if isinstance(body, dict) else str(body)).strip()[:int(limit)]
        if not body:
            sys.exit(2)
        title = body.split("\n", 1)[0].strip()
        if len(title) > 120:
            title = title[:117] + "..."
        source = "blocked_submit"
        if data.get("conversation_id"):
            extra["conversation_id"] = data["conversation_id"]
        roots = data.get("workspace_roots")
        if isinstance(roots, list) and roots and isinstance(roots[0], str) and roots[0].strip():
            extra["workspace_path"] = roots[0].strip()
    return {
        "id": str(uuid.uuid4()),
        "enqueued_at": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "title": title,
        "body": body,
        "source": source,
        **extra,
    }


def is_job(line):
    """A job for `guardian work`, which has its own `remove`: not a note to pop."""
    try:
        record = json.loads(line)
    except ValueError:
        return False
    return isinstance(record, dict) and record.get("run") is True


def pop_first(queue):
    jobs = []
    while (line := queue.readline()) and is_job(line):
        jobs.append(line)
    if not line:
        print("(empty)")
        return
    tmp = tempfile.NamedTemporaryFile(dir=directory, delete=False)
    try:
        with tmp:
            tmp.writelines(jobs)
            shutil.copyfileobj(queue, tmp)
        os.replace(tmp.name, path)
    except BaseException:
        os.unlink(tmp.name)
        raise
    print("Removed first entry.")


# Read input before locking so a stalled pipe cannot block other clients.
record = new_record() if cmd in ("add", "enqueue-blocked-json") else None
directory = os.path.dirname(os.path.abspath(path))
os.umask(0o077)
os.makedirs(directory, exist_ok=True)
# Pop replaces the queue inode. All clients must lock a stable sibling.
with open(path + ".lock", "a") as lock:
    fcntl.flock(lock, fcntl.LOCK_EX)
    with open(path, "ab") as queue:
        os.fchmod(queue.fileno(), 0o600)
        if record:
            queue.write((json.dumps(record, ensure_ascii=False) + "\n").encode("utf-8"))
    if record:
        print("Queued." if cmd == "add" else record["id"])
    else:
        with open(path, "rb") as queue:
            if cmd == "count":
                print(sum(line.startswith(b"{") for line in queue))
            elif cmd == "pop":
                pop_first(queue)
            else:
                # A slow terminal must not hold up a blocked prompt. Pop
                # replaces the file, and later appends start past this offset.
                end = os.fstat(queue.fileno()).st_size
                fcntl.flock(lock, fcntl.LOCK_UN)
                count = 0
                while queue.tell() < end:
                    line = queue.readline()
                    if not line:
                        break
                    if not line.strip():
                        continue
                    count += 1
                    if cmd == "list":
                        print(f"--- #{count} ---")
                    print(json.dumps(json.loads(line), ensure_ascii=False, indent=2))
                    if cmd == "peek":
                        break
                if not count:
                    print("(empty)")
PY
