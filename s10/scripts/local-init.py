"""Provision separate random keys without sending credentials to stdout."""
import os
from pathlib import Path
import secrets

path = Path(__file__).resolve().parents[1] / ".env.s10-local"
try:
    fd = os.open(path, os.O_CREAT | os.O_WRONLY | os.O_EXCL, 0o600)
except FileExistsError:
    raise SystemExit("Local configuration already exists. Keep it to reuse your database.")
with os.fdopen(fd, "w") as config:
    for key in ("DB_PASSWORD", "ADMIN_KEY", "WRITE_KEY", "LOGIN_TOKEN", "SESSION_SECRET"):
        config.write(f"LOCAL_{key}={secrets.token_hex(32)}\n")
print("Local configuration created. Keep .env.s10-local private.")
