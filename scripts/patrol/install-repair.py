"""Install or remove the current user's S10 repair worker."""

import os
import plistlib
import shutil
import subprocess
import sys
from pathlib import Path

os.umask(0o077)
root = Path.home() / ".guardian/repairs"
dest = root / "worker"
label = "com.guardian.s10-repairs"
plist = Path.home() / "Library/LaunchAgents" / (label + ".plist")
domain = "gui/" + str(os.getuid())
args = sys.argv[1:]
if args != ["remove"] and (len(args) != 3 or args[0] != "install"):
    sys.exit("install SUBSCRIPTION WORKSPACE_ID | remove")
if plist.exists():
    subprocess.run(["launchctl", "bootout", domain + "/" + label], check=False)
    plist.unlink()
if args == ["remove"]:
    sys.exit()
import json

dest.mkdir(mode=0o700, parents=True, exist_ok=True)
(Path.home() / ".guardian/dependency-trials").mkdir(exist_ok=True)
(root / "config.json").write_text(
    json.dumps({"subscription": args[1], "workspace": args[2]})
)
for name in (
    "runner.py",
    "repair.py",
    "postgres.cjs",
    "trial.sb",
    "discovery.kql",
    "stream.kql",
    "behavior.kql",
    "timeline.kql",
):
    tmp = dest / (name + ".new")
    shutil.copyfile(Path(__file__).resolve().parent / name, tmp)
    tmp.replace(dest / name)
cfg = {
    "Label": label,
    "ProgramArguments": [sys.executable, "-I", str(dest / "repair.py"), "tick"],
    "RunAtLoad": True,
    "StartInterval": 900,
    "ProcessType": "Background",
    "Nice": 10,
    "StandardOutPath": str(root / "worker.log"),
    "StandardErrorPath": str(root / "worker.log"),
}
plist.parent.mkdir(parents=True, exist_ok=True)
plist.write_bytes(plistlib.dumps(cfg))
subprocess.run(["launchctl", "bootstrap", domain, str(plist)], check=True)
