"""Run against disposable local ingest/query servers with two tenant key pairs."""
import json
import os
from pathlib import Path
from urllib.request import HTTPRedirectHandler, Request, build_opener


class NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, *args, **kwargs):
        return None


urlopen = build_opener(NoRedirect).open

trace = "0af7651916cd43dd8448eb211c80319c"
fixture = Path(__file__).resolve().parents[1] / "services/s10/s10-ingest/tests/trace.json"
for suffix in ("", "_OTHER"):
    payload = fixture.read_text().replace("checkout", "checkout" + suffix)
    for _ in range(2):
        req = Request(os.environ["INGEST_URL"] + "/v1/traces", payload.encode(), {
            "Authorization": "Bearer " + os.environ["INGEST_KEY" + suffix],
            "Content-Type": "application/json",
        })
        with urlopen(req, timeout=10) as response:
            assert json.load(response) == {}
for suffix in ("", "_OTHER"):
    req = Request(os.environ["QUERY_URL"] + "/v1/trace/" + trace, headers={
        "Authorization": "Bearer " + os.environ["QUERY_KEY" + suffix],
    })
    with urlopen(req, timeout=10) as response:
        nodes = json.load(response)["data"]["nodes"]
    assert len(nodes) == 2
    root = next(n for n in nodes if not n["parent_span_id"])
    child = next(n for n in nodes if n["parent_span_id"])
    assert root["service"] == child["service"] == "checkout" + suffix
    assert root["span_id"] == child["parent_span_id"]
    assert child["end_time"] - child["start_time"] == 50
    print("/bug?tenant=" + root["tenant_id"] + "&trace=" + trace)
