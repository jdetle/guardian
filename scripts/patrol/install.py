"""Install only the reviewed, local worker. No shell startup files or agent settings change."""

import os
import plistlib
import shutil
import subprocess
import sys
from pathlib import Path

home = Path.home()
here = Path(__file__).resolve().parent
root = home / ".guardian/dependency-trials"
label = "com.guardian.dependency-trials"
domain = f"gui/{os.getuid()}"
plist = home / f"Library/LaunchAgents/{label}.plist"
os.umask(0o077)
if sys.argv[1:] == ["remove"]:
    subprocess.run(["launchctl", "bootout", domain + "/" + label])
    plist.unlink(missing_ok=True)
    sys.exit(0)
if sys.argv[1:] != ["install"]:
    sys.exit("Use install or remove")
subprocess.run(
    ["guardian", "work", "batch", "--help"], check=True, stdout=subprocess.DEVNULL
)
dest = root / "worker"
dest.mkdir(parents=True, exist_ok=True)
for name in (
    "runner.py",
    "fixes.py",
    "validate.mjs",
    "postgres.cjs",
    "trial.config.ts",
    "trial.sb",
):
    shutil.copyfile(here / name, dest / (name + ".tmp"))
    (dest / (name + ".tmp")).replace(dest / name)
cfg = dict(
    Label=label,
    ProgramArguments=[sys.executable, "-I", str(dest / "runner.py"), "tick"],
    RunAtLoad=True,
    StartInterval=1800,
    ProcessType="Background",
    Nice=10,
    StandardOutPath=str(root / "scheduler.log"),
    StandardErrorPath=str(root / "scheduler.log"),
)
if plist.exists():
    subprocess.run(["launchctl", "bootout", domain + "/" + label])
plist.parent.mkdir(parents=True, exist_ok=True)
plist.write_bytes(plistlib.dumps(cfg))
subprocess.run(["launchctl", "bootstrap", domain, str(plist)], check=True)
