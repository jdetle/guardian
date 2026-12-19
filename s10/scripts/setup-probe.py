#!/usr/bin/env python3
"""Emit one synthetic event and verify the same ID, name and tenant via query."""
import datetime
import json
import os
import secrets
import sys
import time
import urllib.error
import urllib.request


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args, **kwargs):
        return None


def request(base, path, key, data=None):
    req = urllib.request.Request(base.rstrip("/") + path, data=data, headers={
        "Authorization": "Bearer " + key, "Content-Type": "application/x-ndjson",
    })
    with urllib.request.build_opener(NoRedirect).open(req, timeout=5) as response:
        return json.load(response)


def main():
    required = ("INGEST_URL", "INGEST_KEY", "QUERY_URL", "QUERY_KEY", "TENANT")
    missing = [name for name in required if not os.getenv(name)]
    if missing:
        sys.exit("Missing settings: " + ", ".join(missing))
    ingest, write_key, query, read_key, tenant = (os.environ[k] for k in required)
    alphabet = "0123456789ABCDEFGHJKMNPQRSTVWXYZ"
    n = (int(time.time() * 1000) << 80) | secrets.randbits(80)
    signal = "".join(alphabet[(n >> shift) & 31] for shift in range(125, -1, -5))
    event = {"schema_version": "s10/2", "signal_id": signal, "kind": "event",
             "occurred_at": datetime.datetime.now(datetime.timezone.utc).isoformat(),
             "name": "s10.setup.probe"}
    polls = int(os.environ.get("PROBE_POLLS", "10"))
    if not 1 <= polls <= 120:
        sys.exit("PROBE_POLLS must be between 1 and 120")
    stage = "ingest"
    try:
        result = request(ingest, "/v2/envelopes", write_key, (json.dumps(event) + "\n").encode())
        if result.get("accepted") != 1 or result.get("rejected"):
            sys.exit("Ingest rejected the synthetic event. Check the ingest rejection log.")
        stage = "query"
        for _ in range(polls):
            try:
                row = request(query, "/v1/admin/envelope/" + signal, read_key)["envelope"]
            except urllib.error.HTTPError as error:
                if error.code != 404:
                    raise
                time.sleep(0.5)
                continue
            if any(row.get(k) != v for k, v in {
                "signal_id": signal, "name": event["name"], "tenant_id": tenant,
            }.items()):
                sys.exit("Read-back mismatch. Check tenant and credentials.")
            print("Verified ingest and query for " + signal)
            return
        sys.exit("Accepted but not queryable. Check tenant scope, storage and indexing lag.")
    except urllib.error.HTTPError as error:
        sys.exit(f"{stage} returned HTTP {error.code}. Check endpoint and key scope.")
    except (OSError, ValueError, KeyError, TypeError, AttributeError):
        sys.exit(f"{stage} unavailable or returned an invalid response.")


if __name__ == "__main__":
    main()
