#!/usr/bin/env python3
"""guardian-cloud: know the cloud bill before it grows (Azure; python3 standard library only).

  guardian-cloud                 show the last reading, worst problem first
  guardian-cloud collect         read costs and settings from Azure (uses your `az login`)
  guardian-cloud budget 100      set the monthly ceiling, in the bill's currency
  guardian-cloud pr [BASE]       price the infrastructure this branch adds or changes
  guardian-cloud push            send the last reading to S10
  guardian-cloud banner          one paragraph for an agent's session start
  guardian-cloud gate FORMAT     PreToolUse hook: price a command before it runs

It only reads from Azure. The gate never answers "allow": it stays silent, adds a price, or
asks for a person. A price it cannot work out is "unknown", never zero.
"""
import concurrent.futures
import datetime as dt
import hashlib
import json
import os
import re
import shlex
import subprocess
import sys
import time
import urllib.error
import urllib.parse
import urllib.request

HOME = os.environ.get("GUARDIAN_DIR") or os.path.expanduser("~/.guardian")
SNAPSHOT = os.path.join(HOME, "cloud.json")
POLICY = os.path.join(HOME, "cloud_policy.json")
ARM = "https://management.azure.com"
SECONDS = 730 * 3600
DAYS = 30.4
STALE_HOURS = 24
HELLO = re.compile(r"containerapps-helloworld|aci-helloworld|/hello-world(?::|@|$)|k8se/quickstart", re.I)

# List prices in USD a month, pay as you go, checked 2026-12-25. The container rates match a
# real bill, to within a dollar.
CPU_BUSY, CPU_IDLE, GIB = 0.000024 * SECONDS, 0.000003 * SECONDS, 0.000003 * SECONDS
FLAT = {
    "acr": {"basic": 5, "standard": 20, "premium": 50},
    "public ip": 3.65, "load balancer": 18.25, "nat gateway": 32.85, "private endpoint": 7.3,
    "application gateway": 180, "front door": 35, "firewall": 900, "bastion": 139,
}
POSTGRES = {"standard_b1ms": 12.4, "standard_b2s": 49.6, "standard_b2ms": 99.3}


# ---- small helpers -------------------------------------------------------------------------

def load(path, default=None):
    try:
        with open(path) as f:
            return json.load(f)
    except (OSError, ValueError):
        return default


def save(path, value):
    os.makedirs(HOME, exist_ok=True)
    tmp = "%s.%d" % (path, os.getpid())
    # The bill is private to this user.
    with os.fdopen(os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600), "w") as f:
        json.dump(value, f, indent=1)
    os.replace(tmp, path)


def policy():
    p = {"monthly_budget": None, "ask_above": 10}
    given = load(POLICY, {})
    if isinstance(given, dict):
        for k in p:
            if isinstance(given.get(k), (int, float)) and not isinstance(given.get(k), bool):
                p[k] = given[k]
    return p


def is_number(v):
    return isinstance(v, (int, float)) and not isinstance(v, bool)


def reading():
    """The last reading of the bill, or None when it is missing or not in a shape this can use."""
    snap = load(SNAPSHOT)
    if not isinstance(snap, dict) or not (snap.get("runRate") is None or is_number(snap["runRate"])):
        return None
    for key in ("resources", "findings"):
        rows = snap.get(key)
        snap[key] = [r for r in rows if isinstance(r, dict)] if isinstance(rows, list) else []
    snap["findings"] = [f for f in snap["findings"] if isinstance(f.get("title"), str)]
    return snap


def money(n):
    if n is None:
        return "unknown"
    return "$%.0f" % n if n >= 10 else "$%.2f" % n


def age_hours(snap):
    try:
        at = dt.datetime.fromisoformat(snap["at"].replace("Z", "+00:00"))
        return (dt.datetime.now(dt.timezone.utc) - at).total_seconds() / 3600
    except (KeyError, TypeError, ValueError, AttributeError):
        return None


def number(text):
    m = re.match(r"^\s*([0-9]+(?:\.[0-9]+)?)\s*(?:Gi)?\s*$", str(text))
    return float(m.group(1)) if m else None


# ---- prices --------------------------------------------------------------------------------

def line(what, floor, ceiling, why="", image=None):
    """floor: what it costs if nobody uses it. ceiling: at its upper limit. None: unknown."""
    if image and HELLO.search(image):
        why = "it would run Microsoft's sample image, not your code. " + why
    return {"what": what, "floor": floor, "ceiling": ceiling, "why": why.strip(),
            "placeholder": bool(image and HELLO.search(image))}


def price_app(name, cpu, gib, low, high, image=None, note=""):
    if cpu is None or gib is None or low is None:
        return line("container app " + name, None, None, "the size or the minimum copies are not readable here", image)
    high = max(high if high is not None else 10, low)
    floor = low * (cpu * CPU_IDLE + gib * GIB)
    why = "scales to zero" if low == 0 else "%g always-on cop%s of %g vCPU and %g GiB" % (low, "y" if low == 1 else "ies", cpu, gib)
    return line("container app " + name, floor, high * (cpu * CPU_BUSY + gib * GIB), why + note, image)


def runs_a_month(cron):
    p = (cron or "").split()
    if len(p) != 5:
        return None

    def count(field, size):
        n = 0
        for part in field.split(","):
            m = re.match(r"^(?:\*|(\d+)(?:-(\d+))?)(?:/(\d+))?$", part)
            if not m:
                return None
            lo, hi, step = m.group(1), m.group(2), int(m.group(3) or 1)
            span = size if lo is None else (int(hi) - int(lo) + 1 if hi else 1)
            n += -(-span // max(step, 1))
        return n
    got = [count(f, s) for f, s in zip(p, (60, 24, 31, 12, 7))]
    if None in got:
        return None
    minute, hour, day, month, week = got
    return minute * hour * min(day / 31, 1) * (month / 12) * (week / 7) * DAYS


def price_job(name, cpu, gib, cron, timeout, image=None):
    runs = runs_a_month(cron)
    if None in (cpu, gib, timeout) or runs is None:
        return line("scheduled job " + name, None, None, "the size, schedule or time limit is not readable here", image)
    # A job that hangs is billed until its limit, so the ceiling is every run hanging.
    top = min(runs * timeout, SECONDS) * (cpu * CPU_BUSY + gib * GIB) / SECONDS
    return line("scheduled job " + name, 0.0, top, "%.0f runs a month, each up to %g s" % (runs, timeout), image)


def price_acr(name, sku):
    got = FLAT["acr"].get(str(sku or "").lower())
    return line("container registry " + name, got, got, "%s tier" % (sku or "unknown"))


def price_postgres(name, sku, storage=32.0):
    base = POSTGRES.get(str(sku or "").lower())
    got = None if base is None else base + (storage or 32) * 0.115
    return line("PostgreSQL server " + name, got, got, "billed all day, busy or not (%s)" % (sku or "size unknown"))


# ---- commands ------------------------------------------------------------------------------

WRAPPERS = {"sudo", "env", "time", "nohup", "command", "exec", "do", "then", "else", "{", "(", "!", "if", "while"}
# These run another command after their own flags and numbers.
RUNNERS = WRAPPERS | {"timeout", "gtimeout", "nice", "ionice", "xargs", "caffeinate", "stdbuf", "doas", "watch", "parallel"}
TOOLS = {"az", "azd", "terraform", "tofu", "pulumi", "terragrunt"}
SHELLS = {"bash", "sh", "zsh"}
BILLABLE = re.compile(
    r"\baz\s+(?:containerapp|deployment|stack|postgres|mysql|sql|redis\w*|cosmosdb|acr|aks|vm\w*|webapp|functionapp|"
    r"appservice|network|storage|search|cognitiveservices|openai|monitor|servicebus|eventhubs|signalr)\b"
    r"[^\n;|&]*\b(?:create|update|up|activate|start|scale)\b|\b(?:terraform|tofu)\b[^\n;|&]*\bapply\b|"
    r"\bpulumi\b[^\n;|&]*\bup\b|\bazd\b[^\n;|&]*\b(?:up|provision)\b")


def segments(command):
    """The simple commands in a shell line. Raises ValueError when the line cannot be read."""
    text = command.replace("\\\n", " ")
    # A here-document is data for the command, unless a shell reads it.
    text = re.sub(r"(?m)^(?!.*(?:^|[\s;|&(/])(?:bash|sh|zsh)(?:\s|$))(.*<<-?\s*['\"]?(\w+)['\"]?.*)\n[\s\S]*?^\s*\2\s*$", r"\1", text)
    text = text.replace("`", " ; ").replace("$(", " ; ")
    lexer = shlex.shlex(text.replace("\n", " ; "), posix=True, punctuation_chars=";&|()")
    lexer.whitespace_split = True
    lexer.commenters = ""
    out, now = [], []
    for token in lexer:
        if token and set(token) <= set(";&|()"):
            out.append(now)
            now = []
        else:
            now.append(token)
    out.append(now)
    # A shell that reads its commands from a pipe runs what was printed.
    piped = any(w and os.path.basename(w[0]) in SHELLS and len(w) == 1 for w in out)
    for words in out:
        if words and (words[0] == "eval" or piped and words[0] in ("echo", "printf")):
            for inner in segments(" ".join(words[1:])):
                yield inner
            continue
        if words and os.path.basename(words[0]) in RUNNERS:
            at = next((i for i, w in enumerate(words) if os.path.basename(w) in TOOLS | SHELLS), None)
            words = words[at:] if at is not None else words
        while words and (words[0] in WRAPPERS or re.match(r"^\w+=", words[0])):
            words = words[1:]
        if not words:
            continue
        head = os.path.basename(words[0])
        if head in SHELLS and any(re.match(r"^-\w*c$", w) for w in words[1:]):
            at = next(i for i, w in enumerate(words) if re.match(r"^-\w*c$", w))
            for inner in segments(words[at + 1]) if len(words) > at + 1 else []:
                yield inner
            continue
        yield [head] + words[1:]


def flags(words):
    out, key = {}, None
    for w in words:
        if w.startswith("-") and not re.match(r"^-\d", w):
            key, eq, value = w.partition("=")
            out[key] = value if eq else ""
        elif key:
            out[key] = (out[key] + " " + w).strip()
    return out


def known_app(snap, name):
    return next((r for r in (snap or {}).get("resources") or [] if r.get("name") == name and r.get("size")), None)


# Flags that every az command takes, before or after its group.
GLOBAL_VALUE = {"-o", "--output", "--subscription", "--query"}
GLOBAL_BARE = {"--debug", "--verbose", "--only-show-errors"}
GROWS = {"create", "up", "start", "scale", "resize", "update", "add", "copy", "restart", "put"}
# A change to one of these can change the bill, and this file has no price for it.
UNPRICED = {"vm", "vmss", "aks", "mysql", "mariadb", "sql", "search", "signalr", "eventhubs", "servicebus", "webapp", "functionapp",
            "appservice", "cognitiveservices", "ml", "databricks", "afd", "resource", "redis", "redisenterprise", "disk", "batch", "synapse",
            "hdinsight", "kusto", "netappfiles", "vmware", "openai", "apim", "cdn", "grafana", "container"}
# Parts of those that do not bill by themselves.
FREE = {"firewall-rule", "tag", "identity", "config", "auth", "extension", "run-command", "secret", "log", "user", "lock", "diagnostic-settings"}


def without_globals(words):
    out, skip = [], False
    for w in words:
        if skip:
            skip = False
        elif w in GLOBAL_VALUE:
            skip = True
        elif w.partition("=")[0] not in GLOBAL_VALUE and w not in GLOBAL_BARE:
            out.append(w)
    return out


def price_words(words, snap=None):
    """The price of one simple command, or None when it adds no cost that is known of."""
    head = words[0]
    if head in ("terraform", "tofu", "terragrunt") and "apply" in words and "-destroy" not in words or head == "pulumi" and "up" in words or \
            head == "azd" and ({"up", "provision"} & set(words)):
        return line(head + " change", None, None, "the command does not say what it creates")
    if head != "az":
        return None
    words = without_globals(words)
    verbs = []
    for w in words[1:]:
        if w.startswith("-"):
            break
        verbs.append(w)
    f = flags(words[1 + len(verbs):])
    group, action = (verbs or [""])[0], (verbs or [""])[-1]
    name = f.get("--name") or f.get("-n") or "(unnamed)"
    if "--help" in f or "-h" in f:
        return None
    if "--what-if" in f:
        return None
    if group == "rest":
        method = (f.get("--method") or f.get("-m") or "get").lower()
        return line("direct Azure change", None, None, "the request body sets the cost") if method in ("put", "patch") else None
    if group in ("deployment", "stack") or verbs[:2] == ["group", "deployment"]:
        return line("deployment " + name, None, None, "the template sets the cost") if action == "create" else None
    if group == "containerapp":
        image = f.get("--image")
        profile = f.get("--workload-profile-name")
        if action in ("create", "update", "copy") and ("--yaml" in f or profile and profile.lower() != "consumption"):
            return line("container app " + name, None, None, "a file or a workload profile sets the size", image)
        cpu, gib = number(f.get("--cpu")) if "--cpu" in f else None, number(f.get("--memory")) if "--memory" in f else None
        low = number(f["--min-replicas"]) if "--min-replicas" in f else None
        if "job" in verbs:
            if action not in ("create", "update"):
                return None
            if "--cron-expression" not in f:
                if (number(f.get("--min-executions")) or 0) > 0:
                    return line("job " + name, None, None, "it always keeps some runs going", image)
                return line("job " + name, 0.0, None, "it bills only while it runs", image) if image and HELLO.search(image) else None
            wait = number(f["--replica-timeout"]) if "--replica-timeout" in f else 1800.0
            return price_job(name, cpu if "--cpu" in f else 0.5, gib if "--memory" in f else 1.0, f["--cron-expression"], wait, image)
        if verbs[1:] == ["up"]:
            return line("container app " + name, 0.0, 10 * (0.5 * CPU_BUSY + GIB), "scales to zero by default", image)
        if verbs[1:] in (["revision", "activate"], ["revision", "copy"]):
            return line("another live copy of " + name, None, None, "two active revisions both bill")
        if verbs[1:] not in (["create"], ["update"]):
            return None
        sized = {"--cpu", "--memory", "--min-replicas", "--max-replicas"} & set(f)
        if action == "update" and not sized:
            return line("container app " + name, 0.0, None, "", image) if image and HELLO.search(image) else None
        now = known_app(snap, name) if action == "update" else None
        size, note = (now or {}).get("size") or {}, ""
        if "--cpu" not in f:
            cpu = size.get("cpu", 0.5)
        if "--memory" not in f:
            gib = size.get("gib", 1.0)
        if "--min-replicas" not in f:
            low = size.get("min", 0 if action == "create" else None)
        if action == "update" and not size and not {"--cpu", "--memory"} <= set(f):
            note = " (size assumed)"
        high = number(f["--max-replicas"]) if "--max-replicas" in f else size.get("max")
        got = price_app(name, cpu, gib, low, high, image, note)
        if size and got["floor"] is not None and None not in (size.get("cpu"), size.get("gib"), size.get("min")):
            was = price_app(name, size["cpu"], size["gib"], size["min"], size.get("max"))
            if got["floor"] <= was["floor"] and got["ceiling"] <= was["ceiling"] and not got["placeholder"]:
                return None  # A cut, or no change.
        return got
    if group == "postgres" and "server" in " ".join(verbs) and (action in ("start", "restore", "geo-restore") or
            action == "update" and {"--sku-name", "--tier", "--storage-size", "--high-availability", "--zonal-resiliency"} & set(f)):
        return price_postgres(name, f.get("--sku-name"), number(f["--storage-size"]) if "--storage-size" in f else 32.0)
    if group == "cosmosdb" and ("throughput" in verbs or {"--throughput", "--max-throughput"} & set(f)) and action in GROWS | {"migrate"}:
        return line("Cosmos DB throughput " + name, None, None, "reserved speed bills all day, used or not")
    if group in UNPRICED and action in GROWS and not FREE & set(verbs):
        return line("%s %s" % (group, name), None, None, "this kind usually bills all day; look up the size first")
    if action not in ("create", "up", "scale"):
        if group == "acr" and action == "update" and f.get("--sku"):
            return price_acr(name, f["--sku"])
        return None
    if group == "acr":
        return price_acr(name, f.get("--sku")) if verbs[1:] == ["create"] else None
    if group == "postgres" and "server" in " ".join(verbs) and "db" not in verbs and "firewall-rule" not in verbs:
        return price_postgres(name, f.get("--sku-name"), number(f["--storage-size"]) if "--storage-size" in f else 32.0)
    if group == "network":
        for label in ("public-ip", "nat", "application-gateway", "private-endpoint", "firewall", "bastion", "lb"):
            if len(verbs) > 1 and verbs[1] == label and verbs[-2] in (label, "gateway"):
                key = {"lb": "load balancer", "nat": "nat gateway"}.get(label, label.replace("-", " "))
                return line(key + " " + name, FLAT[key], FLAT[key], "billed all day")
        return None
    if verbs == ["cosmosdb", "create"]:
        return line("cosmosdb " + name, None, None, "this kind usually bills all day; look up the size first")
    return None


def price_command(command, snap=None):
    try:
        return [p for p in (price_words(w, snap) for w in segments(command)) if p]
    except ValueError:
        # A line this cannot read must not slip past because of it.
        m = BILLABLE.search(command)
        return [line("cloud change", None, None, "the command could not be read")] if m else []


# ---- a pull request ------------------------------------------------------------------------

BICEP = re.compile(r"^resource\s+(\w+)\s+'([^'@]+)@[^']*'", re.M)
TERRAFORM = re.compile(r'^resource\s+"(\w+)"\s+"([^"]+)"', re.M)


def infra_file(path):
    return bool(re.search(r"\.(bicep|tf)$", path) or re.search(r"(^|/)(\.github/workflows/|infra/|deploy/|scripts/).*\.(ya?ml|sh)$", path))


def price_file(path, text):
    """Every priced thing in one infrastructure file."""
    if not re.search(r"\.(bicep|tf)$", path):
        found = []
        for m in re.finditer(r"(?m)^[^#\n]*\baz\s+(?:[^\n\\]|\\\n|\\.)*", text):
            # Shell variables and template expressions are not numbers, so they read as unknown.
            at = m.group(0).index("az ") if "az " in m.group(0) else 0
            found += price_command(m.group(0)[at:])
        return found
    default = dict(re.findall(r"(?m)^param\s+(\w+)\s+\w+\s*=\s*'?([^'\n]+?)'?\s*$", text))
    default.update(re.findall(r'(?s)variable\s+"(\w+)"\s*\{[^}]*?default\s*=\s*"?([^"\n]+)', text))

    def value(block, *names):
        for n in names:
            m = re.search(r"(?m)\b%s\s*[:=]\s*(?:json\()?\s*['\"]?([^'\"\n),}\s]+)" % n, block)
            if m:
                raw = re.sub(r"^var\.", "", m.group(1).strip())
                return default.get(raw, raw)
        return None
    found, marks = [], list((BICEP if path.endswith(".bicep") else TERRAFORM).finditer(text))
    for i, m in enumerate(marks):
        block = text[m.start():marks[i + 1].start() if i + 1 < len(marks) else len(text)]
        kind, name = (m.group(2), m.group(1)) if path.endswith(".bicep") else (m.group(1), m.group(2))
        k, image = kind.lower(), value(block, "image")
        cpu, gib = number(value(block, "cpu")), number(value(block, "memory"))
        if k in ("microsoft.app/containerapps", "azurerm_container_app"):
            low = value(block, "minReplicas", "min_replicas")
            found.append(price_app(name, cpu, gib, 0.0 if low is None else number(low), number(value(block, "maxReplicas", "max_replicas")), image))
        elif k in ("microsoft.app/jobs", "azurerm_container_app_job"):
            found.append(price_job(name, cpu, gib, value(block, "cronExpression", "cron_expression"),
                                   number(value(block, "replicaTimeout", "replica_timeout_in_seconds")), image))
        elif k.endswith("/flexibleservers") or k == "azurerm_postgresql_flexible_server":
            sku = value(block, "sku_name") or (re.search(r"sku\s*:\s*\{[^}]*?name\s*:\s*'([^']+)", block) or [None, None])[1]
            found.append(price_postgres(name, re.sub(r"^(B|GP|MO)_", "", sku or "")))
        elif k in ("microsoft.containerregistry/registries", "azurerm_container_registry"):
            sku = value(block, "sku") if k.startswith("azurerm") else (re.search(r"sku\s*:\s*\{\s*name\s*:\s*'?(\w+)", block) or [None, None])[1]
            found.append(price_acr(name, default.get(sku or "", sku)))
        elif re.search(r"redis|managedclusters$|virtualmachines$|databaseaccounts$|kubernetes_cluster|virtual_machine|cosmosdb_account|"
                       r"applicationgateways$|natgateways$|privateendpoints$|private_endpoint|nat_gateway$|search", k):
            found.append(line("%s %s" % (kind.split("/")[-1], name), None, None, "price not in the table"))
    # A placeholder can also arrive as a default that no resource line shows.
    if not any(p["placeholder"] for p in found) and any(HELLO.search(v) for v in default.values()):
        found.append(line("default image in " + os.path.basename(path), 0.0, None, "", next(v for v in default.values() if HELLO.search(v))))
    return found


def git(cwd, *args):
    r = subprocess.run(["git", "-C", cwd] + list(args), capture_output=True, text=True, timeout=20)
    return r.stdout if r.returncode == 0 else None


def price_pull(cwd, base=None):
    """What this branch changes: [{path, before, after, items}]. None when git cannot say."""
    if not base:
        head = (git(cwd, "symbolic-ref", "--short", "refs/remotes/origin/HEAD") or "").strip()
        base = head or "origin/main"
    root = (git(cwd, "merge-base", base, "HEAD") or "").strip()
    top = (git(cwd, "rev-parse", "--show-toplevel") or "").strip()
    if not root or not top:
        return None
    out = []
    for row in (git(top, "diff", "--name-status", "--no-renames", root, "HEAD") or "").splitlines():
        status, _, path = row.partition("\t")
        if not infra_file(path):
            continue
        old = price_file(path, git(top, "show", root + ":" + path) or "") if status != "A" else []
        new = price_file(path, git(top, "show", "HEAD:" + path) or "") if status != "D" else []
        same = [json.dumps(p, sort_keys=True) for p in old]
        items = [p for p in new if json.dumps(p, sort_keys=True) not in same]
        gone = [p for p in old if json.dumps(p, sort_keys=True) not in [json.dumps(n, sort_keys=True) for n in new]]
        if items or gone:
            out.append({"path": path, "items": items, "gone": gone})
    return out


def pull_lines(files):
    out = []
    for f in files:
        for p in f["items"]:
            out.append("%s (%s): %s" % (p["what"], f["path"], price_text(p)))
        for p in f["gone"]:
            out.append("replaces or removes %s, %s before" % (p["what"], month(p["floor"])))
    return out


def month(n):
    return "price unknown" if n is None else money(n) + " a month"


def price_text(p):
    if p["floor"] is None:
        text = "price unknown"
    elif p["ceiling"] is None or p["ceiling"] - p["floor"] < 0.5:
        text = "about %s" % month(p["floor"])
    else:
        text = "at least %s idle, up to %s at its limit" % (month(p["floor"]), money(p["ceiling"]))
    return text + (" (%s)" % p["why"] if p["why"] else "")


# ---- the hook ------------------------------------------------------------------------------

def standing(snap, budget):
    if not snap or snap.get("runRate") is None:
        return "The current bill is unknown: run guardian-cloud collect."
    text = "The bill runs at %s a month" % money(snap["runRate"])
    if budget:
        text += ", %s its %s ceiling" % ("over" if snap["runRate"] > budget else "under", money(budget))
    old = age_hours(snap)
    return text + (" (read %.0f days ago)." % (old / 24) if old and old > 48 else ".")


def gate(fmt, event):
    tool, given = event.get("tool_name"), event.get("tool_input")
    command = given.get("command") if isinstance(given, dict) else None
    if isinstance(command, list):
        command = " ".join(shlex.quote(str(c)) for c in command)
    if tool not in ("Bash", "shell", "local_shell", "exec_command") or not isinstance(command, str):
        return None
    rules, snap = policy(), reading()
    budget = rules["monthly_budget"]
    found, title = price_command(command, snap), "Guardian cloud cost"
    if not found and re.search(r"\bgh\s+pr\s+create\b", command):
        files = price_pull(event.get("cwd") or os.getcwd())
        if not files:
            return None
        found = [p for f in files for p in f["items"]]
        text = "Guardian: this pull request changes what you pay. %s. Put these figures in the pull request. %s" % (
            "; ".join(pull_lines(files)[:6]), standing(snap, budget))
        if not any(p["placeholder"] for p in found):
            return answer("context", text)
        return answer("ask", text) if fmt == "claude" else answer("deny", text)
    if not found:
        return None
    over = bool(budget and snap and (snap.get("runRate") or 0) > budget)
    text = "%s: %s. %s" % (title, "; ".join("%s: %s" % (p["what"], price_text(p)) for p in found[:4]), standing(snap, budget))
    high = max(1000, 5 * (budget or 0))
    stop = any(p["placeholder"] or p["floor"] is None or p["floor"] >= rules["ask_above"] or over and p["floor"] > 0 or
               # Nobody watches a schedule, so a job that hangs reaches its ceiling.
               p["what"].startswith("scheduled job") and (p["ceiling"] or 0) >= rules["ask_above"] or
               (p["ceiling"] or 0) >= high for p in found)
    if not stop:
        return answer("context", text)
    if fmt == "claude":
        return answer("ask", text + " Approve only if you want to pay this.")
    # Codex has no "ask" for this hook, so the person runs the command.
    return answer("deny", text + " A person must run this command in their own terminal, or raise the ceiling with guardian-cloud budget.")


def answer(kind, text):
    body = {"hookEventName": "PreToolUse"}
    if kind == "context":
        body["additionalContext"] = text
    else:
        body.update(permissionDecision=kind, permissionDecisionReason=text)
    return {"hookSpecificOutput": body}


def banner():
    snap, rules = reading(), policy()
    old = age_hours(snap) if snap else None
    if old is None or old > STALE_HOURS:
        refresh()
    if not snap:
        if not rules["monthly_budget"]:
            return ""
        return "CLOUD BILL NOT READ: a ceiling is set, but there is no reading, so nobody is watching the bill. Tell the user to run az login and then ~/.guardian/guardian-cloud collect"
    bad = [f for f in snap.get("findings") or [] if f.get("severity") != "info" and not f.get("id", "").startswith("over:")]
    budget = rules["monthly_budget"]
    over = budget and (snap.get("runRate") or 0) > budget
    late = old is None or old > 3 * STALE_HOURS
    if not bad and not over and not late:
        return "CLOUD BILL: %s%s" % (standing(snap, budget), "" if snap.get("complete", True) else " At least one account did not answer, so the real bill is higher.")
    text = "%s: %s" % ("CLOUD BILL OVER BUDGET" if over else "CLOUD BILL NEEDS YOU" if bad else "CLOUD BILL READING IS OLD", standing(snap, budget))
    for i, f in enumerate(bad[:3], 1):
        text += " %d) %s%s" % (i, f["title"], " (%s a month)." % money(f["monthly"]) if f.get("monthly") else ".")
    if late:
        text += " The reading is old: run az login, then guardian-cloud collect."
    return text + " Tell the user this before other work. Details: ~/.guardian/guardian-cloud"


def refresh():
    """Read Azure again in the background, at most once an hour."""
    mark = os.path.join(HOME, "cloud.refresh")
    try:
        if time.time() - os.path.getmtime(mark) < 3600:
            return
    except OSError:
        pass
    if os.environ.get("GUARDIAN_CLOUD_NO_REFRESH") or not load(POLICY):
        return  # Off until a person sets a ceiling.
    try:
        with open(mark, "w"):
            pass
        subprocess.Popen([sys.executable, os.path.abspath(__file__), "collect", "--quiet"], stdin=subprocess.DEVNULL,
                         stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
    except OSError:
        pass


# ---- reading Azure -------------------------------------------------------------------------

class Azure:
    def __init__(self):
        r = subprocess.run(["az", "account", "get-access-token", "--resource", ARM, "--query", "accessToken", "-o", "tsv"],
                           capture_output=True, text=True, timeout=60)
        if r.returncode:
            raise RuntimeError("Azure sign-in needed: run az login")
        self.token = r.stdout.strip()

    def call(self, path, body=None, tries=4):
        url = path if path.startswith(ARM + "/") else ARM + path
        for left in range(tries, 0, -1):
            req = urllib.request.Request(url, data=json.dumps(body).encode() if body else None, headers={
                "Authorization": "Bearer " + self.token, "Content-Type": "application/json", "ClientType": "guardian-cloud"})
            try:
                with urllib.request.urlopen(req, timeout=40) as r:
                    return json.load(r)
            except urllib.error.HTTPError as e:
                if e.code != 429 or left == 1:
                    raise RuntimeError("Azure answered %d for %s" % (e.code, urllib.parse.urlsplit(url).path[-90:]))
                waits = [int(v) for k, v in e.headers.items() if k.lower().endswith("retry-after") and v.isdigit()]
                time.sleep(min(max(waits or [12]), 60))
            except (urllib.error.URLError, OSError) as e:
                raise RuntimeError("Azure did not answer: %s" % e)

    def all(self, path):
        out = []
        while path:
            got = self.call(path)
            out += got.get("value") or []
            path = got.get("nextLink")
        return out


def read_costs(az, sub, today):
    """{resource id: {date: cost}} for the last 16 days and this month, and the currency."""
    start = min(today - dt.timedelta(days=16), today.replace(day=1))
    path = "/subscriptions/%s/providers/Microsoft.CostManagement/query?api-version=2023-11-01" % sub
    body = {"type": "ActualCost", "timeframe": "Custom",
            "timePeriod": {"from": start.isoformat() + "T00:00:00Z", "to": today.isoformat() + "T23:59:59Z"},
            "dataset": {"granularity": "Daily", "aggregation": {"totalCost": {"name": "Cost", "function": "Sum"}},
                        "grouping": [{"type": "Dimension", "name": "ResourceId"}]}}
    out, currency = {}, None
    while path:
        got = az.call(path, body)["properties"]
        at = {c["name"]: i for i, c in enumerate(got["columns"])}
        for row in got["rows"]:
            day = str(row[at["UsageDate"]])
            out.setdefault(row[at["ResourceId"]].lower(), {})["%s-%s-%s" % (day[:4], day[4:6], day[6:8])] = row[at["Cost"]]
            currency = row[at["Currency"]]
        path = got.get("nextLink")
    return out, currency


def mean(days, start, count):
    """The monthly cost at the pace of `count` days from `start`."""
    return sum(days.get((start + dt.timedelta(days=i)).isoformat(), 0) for i in range(count)) / count * DAYS


def finding(kind, severity, title, monthly, resource, fix):
    return {"id": kind + ":" + resource, "severity": severity, "title": title, "monthly": monthly, "resource": resource, "fix": fix}


def read_account(az, sub, today):
    """One subscription. A part that fails becomes a named problem, never a zero."""
    sid, name = sub["subscriptionId"], sub["label"]
    out = {"name": name, "runRate": None, "monthToDate": None, "budget": None, "resources": [], "findings": [], "problems": [], "currency": None}

    def attempt(what, fn, default=None):
        try:
            return fn()
        except (RuntimeError, KeyError, TypeError, ValueError) as e:
            out["problems"].append("%s: could not read %s (%s)" % (name, what, e))
            return default
    root = "/subscriptions/" + sid
    app_api = "?api-version=2024-03-01"
    costs = attempt("costs", lambda: read_costs(az, sid, today))
    apps = attempt("container apps", lambda: az.all(root + "/providers/Microsoft.App/containerApps" + app_api), [])
    jobs = attempt("jobs", lambda: az.all(root + "/providers/Microsoft.App/jobs" + app_api), [])
    budgets = attempt("budgets", lambda: az.all(root + "/providers/Microsoft.Consumption/budgets?api-version=2023-11-01"))
    bill = {}
    if costs:
        by, out["currency"] = costs
        for rid, days in by.items():
            now, was = mean(days, today - dt.timedelta(days=5), 4), mean(days, today - dt.timedelta(days=13), 8)
            bill[rid] = now
            out["resources"].append({"id": rid, "name": rid.split("/")[-1] or "(no resource)", "kind": "/".join(rid.split("/")[6:8]),
                                     "account": name, "monthly": round(now, 2), "before": round(was, 2)})
            if now - was > 5 and now > 1.5 * was:
                out["findings"].append(finding("jump", "warning", "%s costs %s a month, up from %s" % (rid.split("/")[-1], money(now), money(was)),
                                               round(now - was, 2), rid.split("/")[-1], "Find what changed in the last week."))
        out["runRate"] = round(sum(bill.values()), 2)
        out["monthToDate"] = round(sum(c for d in by.values() for day, c in d.items() if day >= today.replace(day=1).isoformat()), 2)
    rows = {r["id"]: r for r in out["resources"]}
    if budgets == []:
        out["findings"].append(finding("no-budget", "info" if out["runRate"] == 0 else "warning", "%s has no budget alert" % name, None, name,
                                       "Create a monthly budget with email alerts in Azure Cost Management."))
    elif budgets:
        out["budget"] = sum(b["properties"].get("amount") or 0 for b in budgets if b["properties"].get("timeGrain") == "Monthly") or None
    awake = [a for a in apps if (((a["properties"].get("template") or {}).get("scale") or {}).get("minReplicas") or 0) > 0]
    wanted = {}
    since = "%sT00:00:00Z/%sT00:00:00Z" % (today - dt.timedelta(days=7), today)
    query = urllib.parse.urlencode({"api-version": "2023-10-01", "metricnames": "Requests", "timespan": since, "interval": "P1D", "aggregation": "Total"})
    for a in awake:
        wanted[a["id"], "requests"] = ("requests to " + a["name"], lambda i=a["id"]: az.call(i + "/providers/microsoft.insights/metrics?" + query))
        wanted[a["id"], "revisions"] = ("revisions of " + a["name"], lambda i=a["id"]: az.all(i + "/revisions" + app_api))
    for j in jobs:
        wanted[j["id"], "runs"] = ("runs of " + j["name"], lambda i=j["id"]: az.call(i + "/executions" + app_api).get("value") or [])
    with concurrent.futures.ThreadPoolExecutor(6) as pool:
        got_all = dict(zip(wanted, pool.map(lambda w: attempt(*w), wanted.values())))
    for a in apps:
        p, n, cost = a["properties"], a["name"], bill.get(a["id"].lower())
        box, scale = (p.get("template") or {}).get("containers") or [], (p.get("template") or {}).get("scale") or {}
        low = scale.get("minReplicas") or 0
        size = {"cpu": sum((c.get("resources") or {}).get("cpu") or 0 for c in box),
                "gib": sum(number((c.get("resources") or {}).get("memory") or "0") or 0 for c in box), "min": low, "max": scale.get("maxReplicas")}
        if a["id"].lower() in rows:
            rows[a["id"].lower()]["size"] = size
        if p.get("runningStatus") == "Stopped":
            continue
        if any(HELLO.search(c.get("image") or "") for c in box):
            out["findings"].append(finding("sample", "critical", "%s runs Microsoft's sample image, not your code" % n, cost, n, "Deploy the real image or delete the app."))
        if low > 0:
            got = got_all[a["id"], "requests"]
            series = [d for m in (got or {}).get("value") or [] for t in m.get("timeseries") or [] for d in t.get("data") or []]
            if got is not None and sum(d.get("total") or 0 for d in series) == 0 and (p.get("configuration") or {}).get("ingress"):
                out["findings"].append(finding("idle", "warning", "%s is always on and had no requests in 7 days" % n, cost, n,
                                               "If nothing needs it awake (memory, queues, timers): az containerapp update -g %s -n %s --min-replicas 0" % (a["id"].split("/")[4], n)))
            live = got_all[a["id"], "revisions"] or []
            spare = [r for r in live if r["properties"].get("active") and not r["properties"].get("trafficWeight")]
            if spare and len([r for r in live if r["properties"].get("active")]) > 1:
                out["findings"].append(finding("revisions", "warning", "%s keeps %d extra revision%s running" % (n, len(spare), "" if len(spare) == 1 else "s"), None, n,
                                               "az containerapp revision deactivate -g %s -n %s --revision %s" % (a["id"].split("/")[4], n, spare[0]["name"])))
    for j in jobs:
        p, n, cost = j["properties"], j["name"], bill.get(j["id"].lower())
        cron = ((p.get("configuration") or {}).get("scheduleTriggerConfig") or {}).get("cronExpression")
        monthly_runs = runs_a_month(cron) if cron else 0
        if monthly_runs is not None and monthly_runs < 1:
            continue  # Started by hand, or parked.
        if any(HELLO.search(c.get("image") or "") for c in (p.get("template") or {}).get("containers") or []):
            out["findings"].append(finding("sample", "critical", "job %s runs Microsoft's sample image, not your code" % n, cost, n, "Deploy the real image or delete the job."))
            continue
        ran = got_all[j["id"], "runs"]
        done = [r["properties"].get("status") for r in ran or [] if r["properties"].get("status") in ("Succeeded", "Failed")][:20]
        if len(done) >= 5 and done.count("Failed") / len(done) >= 0.8:
            out["findings"].append(finding("failing", "critical", "job %s failed %d of its last %d runs" % (n, done.count("Failed"), len(done)), cost, n,
                                           "Read its logs, then fix it or stop its schedule."))
    return out


def collect():
    az, today = Azure(), dt.datetime.now(dt.timezone.utc).date()
    subs = [s for s in az.all("/subscriptions?api-version=2022-12-01") if s.get("state") == "Enabled"]
    names = [s["displayName"] for s in subs]
    for s in subs:
        twin = names.count(s["displayName"]) > 1
        s["label"] = s["displayName"] + (" (%s)" % s["subscriptionId"][:8] if twin else "")
    with concurrent.futures.ThreadPoolExecutor(4) as pool:
        parts = list(pool.map(lambda s: read_account(az, s, today), subs))
    known = [p for p in parts if p["runRate"] is not None]
    if not known:
        raise RuntimeError("no costs could be read: " + "; ".join(p for x in parts for p in x["problems"])[:400])
    whole = len(known) == len(parts)
    budget = policy()["monthly_budget"]
    rate = round(sum(p["runRate"] for p in known), 2)
    found = [f for p in parts for f in p["findings"]]
    if budget and rate > budget:
        found.append(finding("over", "critical", "The bill runs at %s a month against a ceiling of %s" % (money(rate), money(budget)),
                             round(rate - budget, 2), "all accounts", "Start with the largest finding below."))
    elif not budget:
        found.append(finding("no-ceiling", "warning", "No monthly ceiling is set", None, "guardian", "guardian-cloud budget 100"))
    order = {"critical": 0, "warning": 1, "info": 2}
    found.sort(key=lambda f: (f["id"].split(":")[0] != "over", order[f["severity"]], -(f["monthly"] or 0)))
    snap = {"version": 1, "at": dt.datetime.now(dt.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
            "paceDays": [(today - dt.timedelta(days=5)).isoformat(), (today - dt.timedelta(days=2)).isoformat()],
            "currency": next((p["currency"] for p in known if p["currency"]), "USD"), "complete": whole, "budget": budget,
            "runRate": rate, "monthToDate": round(sum(p["monthToDate"] for p in known), 2),
            "accounts": [{k: p[k] for k in ("name", "runRate", "monthToDate", "budget")} for p in parts],
            "resources": sorted((r for p in parts for r in p["resources"]), key=lambda r: -r["monthly"]),
            "findings": found, "problems": [x for p in parts for x in p["problems"]]}
    save(SNAPSHOT, snap)
    return snap


# ---- S10 -----------------------------------------------------------------------------------

def s10_settings():
    """The same address and key that guardiand uses for [s10]."""
    url = os.environ.get("GUARDIAN_S10_URL", "")
    if not url:
        try:
            text = open(os.path.join(HOME, "config.toml")).read()
        except OSError:
            text = ""
        part = re.search(r"(?ms)^\[s10\]\s*$(.*?)(?=^\[|\Z)", text)
        m = re.search(r'(?m)^\s*url\s*=\s*"([^"]+)"', part.group(1)) if part else None
        url = m.group(1) if m else ""
    key = os.environ.get("GUARDIAN_S10_INGEST_KEY", "")
    path = os.path.join(HOME, "s10_ingest_key")
    if not key and os.path.exists(path):
        if os.stat(path).st_mode & 0o077:
            raise RuntimeError("others can read %s: run chmod 600 on it" % path)
        key = open(path).read().strip()
    if not re.match(r"^https://[^/\s]+|^http://(localhost|127\.0\.0\.1)(:\d+)?(/|$)", url) or not key:
        raise RuntimeError("S10 is not set up: see [s10] in the README")
    return url.rstrip("/"), key


def envelope(snap):
    """One event. Names of accounts and resources go in the body, so no metric label grows."""
    at = int(dt.datetime.fromisoformat(snap["at"].replace("Z", "+00:00")).timestamp() * 1000)
    body = {k: snap.get(k) for k in ("at", "paceDays", "currency", "complete", "budget", "runRate", "monthToDate", "accounts")}
    body["findings"] = (snap.get("findings") or [])[:20]
    body["resources"] = [{k: r.get(k) for k in ("name", "kind", "account", "monthly", "before", "size")} for r in (snap.get("resources") or [])[:200]]
    # A reader can then tell a cost that is zero from one that was cut off.
    body["resourceCount"] = len(snap.get("resources") or [])
    # The time names the reading, so sending it twice keeps one copy.
    bits = (at << 80) | (int(hashlib.sha256(("guardian.cloud" + snap["at"]).encode()).hexdigest(), 16) & ((1 << 80) - 1))
    ulid = "".join("0123456789ABCDEFGHJKMNPQRSTVWXYZ"[(bits >> (i * 5)) & 31] for i in range(25, -1, -1))
    # Readers with a low role can see measurements, so no money goes in them.
    amounts = {"findings": len(snap.get("findings") or [])}
    return {"schema_version": "s10/2", "kind": "event", "signal_id": ulid, "occurred_at": snap["at"], "source": "own", "received_via": "sdk",
            "resource": {"service_name": "guardian"}, "name": "cloud.snapshot", "attributes": {"provider": "azure"},
            "measurements": {k: v for k, v in amounts.items() if v is not None}, "body": body}


def push(snap):
    url, key = s10_settings()

    class Stay(urllib.request.HTTPRedirectHandler):
        def redirect_request(self, *args):
            return None  # The key stays with this address.
    req = urllib.request.Request(url + "/v2/envelopes", data=(json.dumps(envelope(snap)) + "\n").encode(), headers={
        "Authorization": "Bearer " + key, "Content-Type": "application/x-ndjson"})
    try:
        with urllib.request.build_opener(Stay).open(req, timeout=15) as r:
            r.read()
    except urllib.error.HTTPError as e:
        raise RuntimeError("S10 refused the key" if e.code in (401, 403) else "S10 answered %d: %s" % (e.code, e.read(200).decode("utf-8", "replace")))
    except urllib.error.URLError as e:
        raise RuntimeError("S10 did not answer: %s" % e.reason)


def main(argv):
    what, rest = (argv or ["show"])[0], argv[1:]
    if what in ("-h", "--help", "help"):
        print(__doc__.strip())
    elif what == "gate":
        try:
            out = gate(rest[0] if rest else "claude", json.load(sys.stdin))
        except Exception:  # A fault here must not stop the agent's other work.
            out = None
        if out:
            print(json.dumps(out))
    elif what == "banner":
        print(banner())
    elif what == "budget":
        n = number(rest[0]) if rest else None
        if not n:
            sys.exit("guardian-cloud: give a monthly ceiling, such as: guardian-cloud budget 100")
        save(POLICY, dict(policy(), monthly_budget=n))
        print("Monthly ceiling: %s. Guardian now reads the bill once a day." % money(n))
    elif what == "pr":
        files = price_pull(os.getcwd(), rest[0] if rest else None)
        if files is None:
            sys.exit("guardian-cloud: could not compare this branch with its base")
        print("\n".join(pull_lines(files)) if files else "No priced infrastructure changes. Prices cover Azure Bicep, Terraform and az commands.")
        print(standing(reading(), policy()["monthly_budget"]))
    elif what in ("collect", "show"):
        snap = collect() if what == "collect" else reading()
        if not snap:
            sys.exit("guardian-cloud: no reading yet. Run: guardian-cloud collect")
        if "--quiet" in rest:
            try:
                push(snap)
            except RuntimeError:
                pass  # S10 is optional.
            return
        if "--json" in rest:
            print(json.dumps(snap, indent=1))
            return
        print(standing(snap, policy()["monthly_budget"]))
        print("Pace of %s to %s. Changes since then are not in it yet. This month so far: %s." % (snap["paceDays"][0], snap["paceDays"][1], money(snap["monthToDate"])))
        for i, f in enumerate(snap["findings"], 1):
            print("\n%d. [%s] %s%s\n   Fix: %s" % (i, f["severity"], f["title"], "  %s a month" % money(f["monthly"]) if f["monthly"] else "", f["fix"]))
        print("\nLargest costs")
        for r in snap["resources"][:12]:
            print("  %8s  %s (%s)" % (money(r["monthly"]), r["name"], r["account"]))
        for p in snap["problems"]:
            print("Not read: " + p)
    elif what == "push":
        snap = reading()
        if not snap:
            sys.exit("guardian-cloud: no reading yet. Run: guardian-cloud collect")
        push(snap)
        print("Sent to S10.")
    else:
        sys.exit("guardian-cloud: unknown command %s. Try --help." % what)


if __name__ == "__main__":
    try:
        main(sys.argv[1:])
    except (RuntimeError, OSError, subprocess.TimeoutExpired) as e:
        sys.exit("guardian-cloud: %s" % e)
