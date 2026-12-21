"""Exercise only the loopback Compose deployment with synthetic data."""
import os
from pathlib import Path
import subprocess
import sys

root = Path(__file__).resolve().parents[1]
keys = dict(line.split("=", 1) for line in (root / ".env.s10-local").read_text().splitlines())
env = dict(os.environ, TENANT="local", INGEST_URL="http://127.0.0.1:18080",
           QUERY_URL="http://127.0.0.1:18081", INGEST_KEY=keys["LOCAL_WRITE_KEY"],
           QUERY_KEY=keys["LOCAL_ADMIN_KEY"], no_proxy="127.0.0.1")
sys.exit(subprocess.call([sys.executable, "-B", str(root / "scripts/setup-probe.py")], env=env))
