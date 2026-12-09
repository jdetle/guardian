#!/usr/bin/env python3
"""Fail if an s10 router route is missing from its OpenAPI spec, or vice versa.

Usage (from s10/): python3 scripts/check-openapi-routes.py
"""
import re, sys, pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent / "services" / "s10"
PAIRS = [
    ("s10-ingest/src/server.rs", "openapi.ingest.yaml", {"query_stub"}),
    ("s10-query/src/lib.rs", "openapi.query.yaml", set()),
]
ROUTE = re.compile(r'\.route\(\s*"([^"]+)",\s*((?:get|post|put|delete|patch)\([^)]*\)(?:\s*\.\s*(?:get|post|put|delete|patch)\([^)]*\))*)', re.S)
VERB = re.compile(r'(get|post|put|delete|patch)\(([^)]*)\)')

def router_ops(path, skip):
    ops = set()
    for p, verbs in ROUTE.findall((ROOT / path).read_text()):
        p = re.sub(r":(\w+)", r"{\1}", p)
        for verb, handler in VERB.findall(verbs):
            if handler.split("::")[-1].strip() not in skip:
                ops.add((verb, p))
    return ops

def spec_ops(path):
    ops, cur = set(), None
    for line in (ROOT / path).read_text().splitlines():
        if m := re.match(r"^  (/\S*):\s*$", line):
            cur = m.group(1)
        elif cur and (m := re.match(r"^    (get|post|put|delete|patch):", line)):
            ops.add((m.group(1), cur))
        elif re.match(r"^\S", line):
            cur = None
    return ops

bad = False
for router, spec, skip in PAIRS:
    r, s = router_ops(router, skip), spec_ops(spec)
    for verb, p in sorted(r - s):
        print(f"✘ {spec}: missing {verb.upper()} {p} (routed in {router})"); bad = True
    for verb, p in sorted(s - r):
        print(f"✘ {spec}: documents {verb.upper()} {p}, which {router} does not route"); bad = True
    if not (r ^ s):
        print(f"✔ {spec}: {len(s)} operations match {router}")
sys.exit(1 if bad else 0)
