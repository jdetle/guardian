import importlib.util
import os
import unittest
import urllib.error
from pathlib import Path
from unittest.mock import patch

spec = importlib.util.spec_from_file_location("probe", Path(__file__).with_name("setup-probe.py"))
probe = importlib.util.module_from_spec(spec)
spec.loader.exec_module(probe)


@patch.dict(os.environ, TENANT="demo", QUERY_KEY="read", INGEST_KEY="write",
            QUERY_URL="http://localhost", INGEST_URL="http://localhost", PROBE_POLLS="2")
class SetupProbeTests(unittest.TestCase):
    def test_rejections_and_mismatches(self):
        for responses in [[{"accepted": 1, "rejected": [{}]}], [None],
                          [{"accepted": 1}, {"envelope": {"tenant_id": "wrong"}}]]:
            with patch.object(probe, "request", side_effect=responses), self.assertRaises(SystemExit):
                probe.main()

    def test_delayed_readback(self):
        missing = urllib.error.HTTPError("local", 404, "pending", {}, None)
        result = {"envelope": {"name": "s10.setup.probe", "tenant_id": "demo", "signal_id": "0"*26}}
        with patch.object(probe, "request", side_effect=[{"accepted": 1}, missing, result]), \
             patch.object(probe.time, "sleep"), patch.object(probe.time, "time", return_value=0), \
             patch.object(probe.secrets, "randbits", return_value=0):
            probe.main()
