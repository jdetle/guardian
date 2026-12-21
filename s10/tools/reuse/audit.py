"""Read a local JSONL cache history without exporting keys or answer content."""
import argparse
from collections import Counter, OrderedDict, defaultdict
import json
import re
import sys

LABEL = re.compile(r"[A-Za-z0-9_.-]{1,64}")
DIGEST = re.compile(r"[0-9a-f]{64}")
MAX_INTEGER = (1 << 53) - 1


def integer(value):
    return type(value) is int and 0 <= value <= MAX_INTEGER


def parse(line, scope):
    if len(line) > 16384:
        return "invalid"
    try:
        row = json.loads(line)
    except (ValueError, RecursionError):
        return "invalid"
    if not isinstance(row, dict) or not integer(row.get("at_ms")):
        return "invalid"
    if row.get("scope") != scope or row.get("public") is not True:
        return "restricted"
    if row.get("key_version") != "v1" or not DIGEST.fullmatch(str(row.get("key", ""))):
        return "unverifiable"
    if not isinstance(row.get("key"), str) or any(
        not isinstance(row.get(k), str) or not LABEL.fullmatch(row[k])
        for k in ("operation", "revision")
    ):
        return "invalid"
    kind = row.get("kind")
    if kind == "entry":
        if row.get("approved") is not True or not isinstance(row.get("answer_digest"), str) or not DIGEST.fullmatch(row["answer_digest"]):
            return "unverifiable"
        if not integer(row.get("expires_ms")):
            return "invalid"
        if row["expires_ms"] <= row["at_ms"]:
            return "expired"
    elif kind == "request":
        if "usd_micros" in row and not integer(row["usd_micros"]):
            return "invalid"
        if type(row.get("cacheable_result")) is not bool:
            return "unverifiable"
    elif kind != "invalidate":
        return "invalid"
    keep = ("kind", "operation", "revision", "key", "at_ms", "expires_ms",
            "answer_digest", "usd_micros", "cacheable_result")
    return {k: row[k] for k in keep if k in row}


def audit(lines, scope, capacity=1000, ttl_ms=3600000, max_rows=250000):
    if not LABEL.fullmatch(scope) or min(capacity, ttl_ms, max_rows) <= 0:
        raise ValueError("invalid policy")
    diagnostics = Counter()
    rows = []
    for index, line in enumerate(lines):
        if index >= max_rows:
            raise ValueError("input exceeds row budget")
        row = parse(line, scope)
        if isinstance(row, str):
            diagnostics[row] += 1
        else:
            rows.append(row)

    # Invalidation wins ties. New entries cannot satisfy simultaneous requests.
    order = {"invalidate": 0, "request": 1, "entry": 2}
    rows.sort(key=lambda row: (row["at_ms"], order[row["kind"]]))
    groups = defaultdict(Counter)
    cache = OrderedDict()
    retired = set()
    answers = {}
    conflicts = set()
    for row in rows:
        now = row["at_ms"]
        op = row["operation"]
        key = (op, row["revision"], row["key"])
        kind = row["kind"]
        if kind == "invalidate":
            retired.add(key)
            cache.pop(key, None)
            continue
        if key in retired or key in conflicts:
            diagnostics["retired" if key in retired else "conflicting"] += 1
            continue
        if kind == "entry":
            digest = row["answer_digest"]
            if answers.setdefault(key, digest) != digest:
                conflicts.add(key)
                cache.pop(key, None)
                diagnostics["conflicting"] += 1
                continue
            expiry = min(now + ttl_ms, row["expires_ms"])
            diagnostics["compatible"] += 1
        else:
            stats = groups[op]
            stats["eligible"] += 1
            price = row.get("usd_micros")
            if price is None:
                stats["unpriced"] += 1
            else:
                stats["priced_micros"] += price
            stored, expires = cache.get(key, (-1, -1))
            if stored < now < expires:
                cache.move_to_end(key)
                stats["hits"] += 1
                if price is not None:
                    stats["avoided_micros"] += price
                else:
                    stats["unpriced_hits"] += 1
                continue
            stats["misses"] += 1
            if not row["cacheable_result"] or stored == now:
                continue
            expiry = now + ttl_ms
        cache[key] = (now, expiry)
        cache.move_to_end(key)
        if len(cache) > capacity:
            cache.popitem(last=False)
            diagnostics["evictions"] += 1
    return {"operations": dict(groups), "diagnostics": dict(diagnostics)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--scope", required=True)
    parser.add_argument("--capacity", type=int, default=1000)
    parser.add_argument("--ttl-ms", type=int, default=3600000)
    args = parser.parse_args()
    try:
        result = audit(sys.stdin, args.scope, args.capacity, args.ttl_ms)
    except ValueError:
        parser.error("invalid policy or input exceeds audit limits")
    print(json.dumps(result, sort_keys=True))


if __name__ == "__main__":
    main()
