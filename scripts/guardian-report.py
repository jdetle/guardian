#!/usr/bin/env python3
"""guardian-report: what your machine and your agents did this week, and what Guardian did about it.

Reads local macOS diagnostic filenames and these files in ~/.guardian:
  pressure_stats.json  seconds at each pressure level per local day (guardiand)
  sessions.db          agent sessions, tool calls and pressure samples (hooks); opened read-only
  gate_events.jsonl    prompts held or warned, subagents denied or warned (hooks)

Prints a plain-text summary. `--html FILE` also writes one self-contained page (no scripts, no
network) that can be opened, printed or sent to someone. `--json` prints the numbers instead.

Folder names are shortened to their last component unless `--full-paths` is given, so a report
can be shared without showing where your projects live. No prompt text is read or shown.

Python standard library only, like the other helpers in hooks/.
"""

from __future__ import annotations

import argparse
import datetime as dt
import html
import json
import os
import re
import sqlite3
import sys
import time
from pathlib import Path

LEVELS = ("clear", "strained", "critical")
CRITICAL_TARGET_PERCENT = 5.0  # same target as `guardian stats` (src/stats.rs)
GATE_KINDS = ("prompt_held", "prompt_warned", "subagent_denied", "subagent_warned")
GATE_LABELS = {
    "prompt_held": "Prompts held until pressure dropped",
    "prompt_warned": "Prompts sent with a pressure warning",
    "subagent_denied": "Subagent starts refused",
    "subagent_warned": "Subagent starts allowed with a warning",
}
CLIENT_NAMES = {"claude": "Claude Code", "codex": "Codex", "cursor": "Cursor"}


def percent(part: float, whole: float) -> float:
    return part / whole * 100.0 if whole > 0 else 0.0


def hours(secs: float) -> str:
    """1h 05m / 12m / under a minute: short enough for a table cell."""
    mins = int(round(secs / 60.0))
    if secs > 0 and mins == 0:
        return "<1m"
    return f"{mins // 60}h {mins % 60:02d}m" if mins >= 60 else f"{mins}m"


def load_json(path: Path, default):
    try:
        with open(path, encoding="utf-8") as fh:
            return json.load(fh)
    except (OSError, ValueError):
        return default


def window_days(today: dt.date, days: int) -> list[str]:
    return [(today - dt.timedelta(days=i)).isoformat() for i in range(days - 1, -1, -1)]


def read_pressure(raw: dict, keys: list[str]) -> list[dict]:
    stored = raw.get("days", {}) if isinstance(raw, dict) else {}
    out = []
    for key in keys:
        day = stored.get(key) if isinstance(stored, dict) else None
        day = day if isinstance(day, dict) else {}
        row = {"date": key}
        for level in LEVELS:
            value = day.get(f"{level}_secs", 0)
            row[level] = float(value) if isinstance(value, (int, float)) and value > 0 else 0.0
        entries = day.get("critical_entries", 0)
        row["critical_entries"] = int(entries) if isinstance(entries, (int, float)) else 0
        row["sampled"] = sum(row[level] for level in LEVELS)
        out.append(row)
    return out


def short_folder(cwd: str) -> str:
    """Last part of a path. An agent worktree (<repo>/.claude/worktrees/<name>) is named after
    its repository, since the worktree's own name says nothing to a reader."""
    parts = [p for p in cwd.split("/") if p]
    for i in range(len(parts) - 2):
        if parts[i + 1] == ".claude" and parts[i + 2] == "worktrees":
            return parts[i]
    return parts[-1] if parts else cwd


def read_sessions(home: Path, since_utc: str, full_paths: bool) -> dict:
    """Per-agent and per-folder activity since `since_utc` ('YYYY-MM-DD HH:MM:SS', UTC)."""
    empty = {"available": False, "clients": [], "folders": []}
    db = home / "sessions.db"
    if not db.is_file():
        return empty
    try:
        conn = sqlite3.connect(f"file:{db}?mode=ro", uri=True, timeout=2)
    except sqlite3.Error:
        return empty
    try:
        columns = {row[1] for row in conn.execute("PRAGMA table_info(sessions)")}
        if "client" not in columns:
            return empty  # a database from before sessions knew their agent
        clients: dict[str, dict] = {}
        for client, count, prompts, tools, subagents in conn.execute(
            "SELECT COALESCE(NULLIF(client, ''), 'unknown'), COUNT(*), COALESCE(SUM(prompt_count), 0),"
            " COALESCE(SUM(tool_call_count), 0), COALESCE(SUM(subagent_count), 0)"
            " FROM sessions WHERE COALESCE(last_activity_at, started_at) >= ? GROUP BY 1",
            (since_utc,),
        ):
            clients[client] = {
                "client": client, "sessions": count, "prompts": prompts, "tool_calls": tools,
                "subagents": subagents, "samples": 0, **{f"{level}_samples": 0 for level in LEVELS},
            }
        for client, pressure, count in conn.execute(
            "SELECT COALESCE(NULLIF(s.client, ''), 'unknown'), p.pressure, COUNT(*)"
            " FROM pressure_samples p JOIN sessions s ON s.conversation_id = p.conversation_id"
            " WHERE p.sampled_at >= ? GROUP BY 1, 2",
            (since_utc,),
        ):
            if client in clients and pressure in LEVELS:
                clients[client][f"{pressure}_samples"] += count
                clients[client]["samples"] += count
        folders = []
        for cwd, count, tools in conn.execute(
            "SELECT COALESCE(NULLIF(cwd, ''), ''), COUNT(*), COALESCE(SUM(tool_call_count), 0)"
            " FROM sessions WHERE COALESCE(last_activity_at, started_at) >= ? GROUP BY 1"
            " ORDER BY 3 DESC, 2 DESC LIMIT 50",
            (since_utc,),
        ):
            if not cwd:
                continue
            name = cwd if full_paths else short_folder(cwd)
            merged = next((f for f in folders if f["folder"] == name), None)
            if merged:
                merged["sessions"] += count
                merged["tool_calls"] += tools
            else:
                folders.append({"folder": name, "sessions": count, "tool_calls": tools})
        folders.sort(key=lambda f: (-f["tool_calls"], -f["sessions"], f["folder"]))
        del folders[5:]
        ordered = sorted(clients.values(), key=lambda c: (-c["tool_calls"], -c["sessions"], c["client"]))
        return {"available": True, "clients": ordered, "folders": folders}
    except sqlite3.Error:
        return empty
    finally:
        conn.close()


def read_gate_events(home: Path, since_epoch: float) -> dict:
    counts = {kind: 0 for kind in GATE_KINDS}
    path = home / "gate_events.jsonl"
    recorded = path.is_file()
    if recorded:
        try:
            with open(path, encoding="utf-8", errors="replace") as fh:
                for line in fh:
                    try:
                        event = json.loads(line)
                    except ValueError:
                        continue  # a torn or trimmed line
                    if not isinstance(event, dict):
                        continue
                    when, kind = event.get("t"), event.get("kind")
                    if isinstance(when, (int, float)) and when >= since_epoch and kind in counts:
                        counts[kind] += 1
        except OSError:
            recorded = False
    return {"recorded": recorded, "counts": counts}


DIAGNOSTICS = Path("/Library/Logs/DiagnosticReports")
INCIDENT = re.compile(
    r"(panic-full|Kernel|JetsamEvent)-(\d{4}-\d{2}-\d{2}-\d{6})(?:\.\d+)?\.(panic|ips)"
)


def read_incidents(root: Path, start: dt.datetime, now: dt.datetime, saved: list) -> dict | None:
    """Use local report timestamps only. Never open a diagnostic or infer a crash from downtime."""
    period = dt.timedelta(days=(now.date() - start.date()).days + 1)
    previous = start - period
    result = {"previous_from": previous.date().isoformat(),
              "previous_until": (now - period).isoformat(timespec="seconds"),
              "current": {"kernel_panics": 0, "jetsam_events": 0},
              "previous": {"kernel_panics": 0, "jetsam_events": 0}}
    seen = set()
    for item in saved if isinstance(saved, list) else []:
        if not isinstance(item, list) or len(item) != 2 or not all(isinstance(x, str) for x in item):
            continue
        key, stamp = item
        if key in result["current"]:
            try:
                seen.add((key, dt.datetime.strptime(stamp, "%Y-%m-%dT%H:%M:%S")))
            except ValueError:
                continue
    result["diagnostics_available"] = True
    try:
        for folder in (root, root / "Retired"):
            if folder != root and (folder.is_symlink() or not folder.exists()):
                continue
            with os.scandir(folder) as files:
                for entry in files:
                    match = INCIDENT.fullmatch(entry.name)
                    if not match or not entry.is_file(follow_symlinks=False):
                        continue
                    kind, stamp, ext = match.groups()
                    if kind == "JetsamEvent" and ext != "ips":
                        continue
                    try:
                        when = dt.datetime.strptime(stamp, "%Y-%m-%d-%H%M%S")
                    except ValueError:
                        continue
                    key = "jetsam_events" if kind == "JetsamEvent" else "kernel_panics"
                    seen.add((key, when))
    except OSError:
        if not seen:
            return None
        result["diagnostics_available"] = False
    for key, when in seen:
        if start <= when <= now:
            result["current"][key] += 1
        elif previous <= when <= now - period:
            result["previous"][key] += 1
    result["change"] = {k: count - result["previous"][k] for k, count in result["current"].items()}
    return result


def reliability(incidents: dict | None) -> str:
    if incidents is None:
        return "Laptop reliability unavailable. Could not read the diagnostic directory."
    current, previous = incidents["current"], incidents["previous"]
    notice = "" if incidents["diagnostics_available"] else "Partial counts. Diagnostic directory unavailable. "
    return (notice + f"Kernel panics: {current['kernel_panics']} (previously {previous['kernel_panics']}). "
            f"Jetsam memory events: {current['jetsam_events']} (previously {previous['jetsam_events']}). "
            "Fewer is better. Counts compare retained reports through the same time of day. "
            "Older reports may have expired. Jetsam includes app memory limits and is only a proxy for OOM incidents.")


def build(home: Path, days: int, now: float, full_paths: bool = False,
          diagnostics: Path = DIAGNOSTICS) -> dict:
    today = dt.datetime.fromtimestamp(now).date()  # local day, like pressure_stats.json
    keys = window_days(today, days)
    start_local = dt.datetime.combine(dt.date.fromisoformat(keys[0]), dt.time.min)
    since_epoch = start_local.timestamp()
    since_utc = dt.datetime.fromtimestamp(since_epoch, dt.timezone.utc).strftime("%Y-%m-%d %H:%M:%S")

    stats = load_json(home / "pressure_stats.json", {})
    pressure = read_pressure(stats, keys)
    saved = stats.get("incidents", []) if isinstance(stats, dict) else []
    totals = {level: sum(day[level] for day in pressure) for level in LEVELS}
    sampled = sum(totals.values())
    report = {
        "incidents": read_incidents(diagnostics, start_local, dt.datetime.fromtimestamp(now), saved),
        "days": days,
        "from": keys[0],
        "to": keys[-1],
        "pressure": pressure,
        "totals": {**totals, "sampled": sampled,
                   "critical_entries": sum(day["critical_entries"] for day in pressure)},
        "share": {level: percent(totals[level], sampled) for level in LEVELS},
        "agents": read_sessions(home, since_utc, full_paths),
        "gates": read_gate_events(home, since_epoch),
        "blocking_on": (home / "blocking_on").exists(),
    }
    report["findings"] = findings(report)
    return report


def findings(report: dict) -> list[str]:
    """Short sentences, each one backed by a number in the report. Nothing is guessed."""
    out = []
    totals, share = report["totals"], report["share"]
    if totals["sampled"] <= 0:
        return ["No pressure history for these days yet. guardiand records it while it runs."]

    critical = share["critical"]
    verdict = "above" if critical > CRITICAL_TARGET_PERCENT else "within"
    out.append(
        f"Critical for {hours(totals['critical'])} ({critical:.1f}% of sampled time), "
        f"{verdict} the {CRITICAL_TARGET_PERCENT:.0f}% target. "
        f"The machine entered critical pressure {totals['critical_entries']} time"
        f"{'' if totals['critical_entries'] == 1 else 's'}."
    )
    strained_or_worse = share["strained"] + share["critical"]
    if strained_or_worse >= 50:
        out.append(
            f"Under strain or worse for {strained_or_worse:.0f}% of sampled time. "
            "Try one build or test run at a time while pressure stays high."
        )
    worst = max(report["pressure"], key=lambda day: day["critical"])
    if worst["critical"] > 0 and report["days"] > 1:
        out.append(f"Worst day: {worst['date']}, critical for {hours(worst['critical'])}.")

    clients = [c for c in report["agents"]["clients"] if c["samples"] >= 20]
    if clients:
        top = max(clients, key=lambda c: percent(c["critical_samples"], c["samples"]))
        pct = percent(top["critical_samples"], top["samples"])
        if pct > 0:
            out.append(
                f"{CLIENT_NAMES.get(top['client'], top['client'])} did {pct:.0f}% of its sampled tool calls "
                "while the machine was at critical pressure."
            )
    subagents = sum(c["subagents"] for c in report["agents"]["clients"])
    if subagents:
        out.append(f"Agents started {subagents} subagent{'' if subagents == 1 else 's'}.")

    gates = report["gates"]
    counts = gates["counts"]
    acted = counts["prompt_held"] + counts["subagent_denied"]
    warned = counts["prompt_warned"] + counts["subagent_warned"]
    if acted:
        out.append(
            f"Guardian held {counts['prompt_held']} prompt{'' if counts['prompt_held'] == 1 else 's'} and refused "
            f"{counts['subagent_denied']} subagent start{'' if counts['subagent_denied'] == 1 else 's'} "
            "while the machine was overloaded."
        )
    if warned:
        out.append(
            f"Guardian issued {warned} warning{'' if warned == 1 else 's'} and let the work proceed. "
            + ("Blocking is currently on." if report["blocking_on"] else "Blocking is currently off.")
        )
    if not gates["recorded"]:
        out.append("Gate decisions are recorded from this version on; none are on file for these days.")
    return out


# ---------------------------------------------------------------- text


def render_text(report: dict) -> str:
    lines = [f"Guardian report: {report['from']} to {report['to']} ({report['days']} days)", ""]
    lines += [f"- {sentence}" for sentence in report["findings"]]
    lines += ["", "Laptop reliability", reliability(report["incidents"])]
    lines += ["", "Time at each pressure level", "date          clear  strained  critical   sampled"]
    for day in report["pressure"]:
        lines.append(
            f"{day['date']}  {percent(day['clear'], day['sampled']):5.1f}%  {percent(day['strained'], day['sampled']):7.1f}%"
            f"  {percent(day['critical'], day['sampled']):7.1f}%  {hours(day['sampled']):>8}"
        )
    agents = report["agents"]
    lines += ["", "Agents"]
    if not agents["available"]:
        lines.append("No session history found (the agent hooks write it: `guardian hooks install`).")
    elif not agents["clients"]:
        lines.append("No agent sessions in these days.")
    else:
        lines.append("agent         sessions  prompts  tool calls  subagents  tool calls at critical")
        for c in agents["clients"]:
            at_critical = f"{percent(c['critical_samples'], c['samples']):.0f}%" if c["samples"] else "n/a"
            lines.append(
                f"{CLIENT_NAMES.get(c['client'], c['client']):<12}  {c['sessions']:>8}  {c['prompts']:>7}"
                f"  {c['tool_calls']:>10}  {c['subagents']:>9}  {at_critical:>22}"
            )
        if agents["folders"]:
            lines += ["", "Busiest folders (by tool calls)"]
            lines += [f"{f['folder']}: {f['tool_calls']} tool calls in {f['sessions']} session{'' if f['sessions'] == 1 else 's'}" for f in agents["folders"]]
    lines += ["", "What Guardian did"]
    if report["gates"]["recorded"]:
        lines += [f"{GATE_LABELS[kind]}: {report['gates']['counts'][kind]}" for kind in GATE_KINDS]
    else:
        lines.append("Nothing recorded yet for these days.")
    return "\n".join(lines) + "\n"


# ---------------------------------------------------------------- html

CSS = """
:root{color-scheme:light dark;--bg:#fbfaf7;--ink:#1d1c1a;--muted:#6b6862;--line:#dedad2;--card:#fff;
--clear:#3f8f5f;--strained:#c9861a;--critical:#c2413a}
@media (prefers-color-scheme:dark){:root{--bg:#161513;--ink:#eeeae2;--muted:#a19c92;--line:#33302b;--card:#1f1d1a;
--clear:#5fb682;--strained:#e0a542;--critical:#e8695f}}
*{box-sizing:border-box}body{margin:0;background:var(--bg);color:var(--ink);
font:16px/1.5 ui-sans-serif,system-ui,-apple-system,"Segoe UI",sans-serif}
main{max-width:920px;margin:0 auto;padding:40px 24px 64px}
h1{font-size:30px;line-height:1.2;margin:0 0 4px}h2{font-size:19px;margin:36px 0 12px}
.sub{color:var(--muted);margin:0 0 28px}
.tiles{display:grid;grid-template-columns:repeat(auto-fit,minmax(190px,1fr));gap:12px}
.tile{background:var(--card);border:1px solid var(--line);border-radius:12px;padding:16px}
.tile b{display:block;font-size:28px;line-height:1.15;font-variant-numeric:tabular-nums}
.tile span{color:var(--muted);font-size:14px}
ul.findings{margin:0;padding-left:20px}ul.findings li{margin:6px 0}
figure{margin:0;background:var(--card);border:1px solid var(--line);border-radius:12px;padding:16px}
svg{display:block;width:100%;height:auto}svg text{fill:var(--muted);font-size:12px}
.legend{display:flex;gap:18px;flex-wrap:wrap;margin:10px 0 0;padding:0;list-style:none;color:var(--muted);font-size:14px}
.legend i{display:inline-block;width:11px;height:11px;border-radius:3px;margin-right:6px;vertical-align:-1px}
.wrap{overflow-x:auto}table{border-collapse:collapse;width:100%;font-variant-numeric:tabular-nums}
th,td{text-align:right;padding:8px 10px;border-bottom:1px solid var(--line);white-space:nowrap}
th:first-child,td:first-child{text-align:left}th{color:var(--muted);font-weight:600;font-size:13px}
code{font:13px ui-monospace,SFMono-Regular,Menlo,monospace;background:var(--card);border:1px solid var(--line);border-radius:5px;padding:1px 5px}
footer{margin-top:40px;color:var(--muted);font-size:13px}
@media print{body{background:#fff}.tile,figure{break-inside:avoid}}
"""


def esc(value) -> str:
    return html.escape(str(value), quote=True)


def chart(pressure: list[dict]) -> str:
    """Stacked bars, one per day: share of sampled time at each level. Plain SVG, no script."""
    width, height, left, bottom, top = 880, 240, 44, 28, 8
    plot_h = height - bottom - top
    slot = (width - left) / max(len(pressure), 1)
    bar = min(slot * 0.62, 64)
    parts = [f'<svg viewBox="0 0 {width} {height}" role="img" aria-labelledby="chart-title">',
             '<title id="chart-title">Share of sampled time at each pressure level, per day</title>']
    for tick in (0, 50, 100):
        y = top + plot_h * (1 - tick / 100)
        parts.append(f'<line x1="{left}" x2="{width}" y1="{y:.1f}" y2="{y:.1f}" stroke="var(--line)"/>')
        parts.append(f'<text x="{left - 8}" y="{y + 4:.1f}" text-anchor="end">{tick}%</text>')
    for i, day in enumerate(pressure):
        x = left + slot * i + (slot - bar) / 2
        y = top + plot_h
        for level in LEVELS:
            h = plot_h * percent(day[level], day["sampled"]) / 100
            if h > 0:
                y -= h
                parts.append(f'<rect x="{x:.1f}" y="{y:.1f}" width="{bar:.1f}" height="{h:.1f}" fill="var(--{level})">'
                             f'<title>{esc(day["date"])}: {level} {percent(day[level], day["sampled"]):.1f}%</title></rect>')
        label = day["date"][5:] if day["sampled"] > 0 else f'{day["date"][5:]} (none)'
        parts.append(f'<text x="{x + bar / 2:.1f}" y="{height - 8}" text-anchor="middle">{esc(label)}</text>')
    parts.append("</svg>")
    return "".join(parts)


def render_html(report: dict, generated: str) -> str:
    totals, share, agents, gates = report["totals"], report["share"], report["agents"], report["gates"]
    sessions = sum(c["sessions"] for c in agents["clients"])
    tool_calls = sum(c["tool_calls"] for c in agents["clients"])
    acted = gates["counts"]["prompt_held"] + gates["counts"]["subagent_denied"]
    tiles = [
        (f"{share['critical']:.1f}%", f"of sampled time at critical (target {CRITICAL_TARGET_PERCENT:.0f}%)"),
        (hours(totals["strained"] + totals["critical"]), "under strain or worse"),
        (f"{sessions}", f"agent sessions, {tool_calls} tool calls"),
        (f"{acted}", "prompts held or subagents refused"),
    ]
    out = ["<!doctype html>", '<html lang="en"><head><meta charset="utf-8">',
           '<meta name="viewport" content="width=device-width,initial-scale=1">',
           f"<title>Guardian report, {esc(report['from'])} to {esc(report['to'])}</title>",
           f"<style>{CSS}</style></head><body><main>",
           "<h1>Guardian report</h1>",
           f'<p class="sub">{esc(report["from"])} to {esc(report["to"])} · {report["days"]} days · this Mac</p>',
           '<section class="tiles" aria-label="Summary">']
    out += [f'<div class="tile"><b>{esc(value)}</b><span>{esc(label)}</span></div>' for value, label in tiles]
    out.append("</section>")

    out.append('<h2>What happened</h2><ul class="findings">')
    for sentence in report["findings"]:
        out.append(f"<li>{esc(sentence)}</li>")
    out.append("</ul>")

    out.append("<h2>Laptop reliability</h2><p>" + esc(reliability(report["incidents"])) + "</p>")
    out.append("<h2>Time at each pressure level</h2><figure>")
    out.append(chart(report["pressure"]))
    out.append('<ul class="legend">' + "".join(
        f'<li><i style="background:var(--{level})"></i>{level} {share[level]:.1f}%</li>' for level in LEVELS) + "</ul></figure>")
    out.append('<div class="wrap"><table><thead><tr><th scope="col">Day</th><th scope="col">Clear</th>'
               '<th scope="col">Strained</th><th scope="col">Critical</th><th scope="col">Sampled</th>'
               '<th scope="col">Times critical</th></tr></thead><tbody>')
    for day in report["pressure"]:
        out.append(f"<tr><td>{esc(day['date'])}</td>" + "".join(
            f"<td>{percent(day[level], day['sampled']):.1f}%</td>" for level in LEVELS)
            + f"<td>{esc(hours(day['sampled']))}</td><td>{day['critical_entries']}</td></tr>")
    out.append("</tbody></table></div>")

    out.append("<h2>Agents</h2>")
    if not agents["available"]:
        out.append("<p>No session history found. The agent hooks write it: <code>guardian hooks install</code>.</p>")
    elif not agents["clients"]:
        out.append("<p>No agent sessions in these days.</p>")
    else:
        out.append('<div class="wrap"><table><thead><tr><th scope="col">Agent</th><th scope="col">Sessions</th>'
                   '<th scope="col">Prompts</th><th scope="col">Tool calls</th><th scope="col">Subagents</th>'
                   '<th scope="col">Tool calls at critical</th></tr></thead><tbody>')
        for c in agents["clients"]:
            at_critical = f"{percent(c['critical_samples'], c['samples']):.0f}%" if c["samples"] else "n/a"
            out.append(f"<tr><td>{esc(CLIENT_NAMES.get(c['client'], c['client']))}</td><td>{c['sessions']}</td>"
                       f"<td>{c['prompts']}</td><td>{c['tool_calls']}</td><td>{c['subagents']}</td><td>{at_critical}</td></tr>")
        out.append("</tbody></table></div>")
        if agents["folders"]:
            out.append('<h2>Busiest folders</h2><div class="wrap"><table><thead><tr><th scope="col">Folder</th>'
                       '<th scope="col">Sessions</th><th scope="col">Tool calls</th></tr></thead><tbody>')
            out += [f"<tr><td>{esc(f['folder'])}</td><td>{f['sessions']}</td><td>{f['tool_calls']}</td></tr>"
                    for f in agents["folders"]]
            out.append("</tbody></table></div>")

    out.append("<h2>What Guardian did</h2>")
    if gates["recorded"]:
        out.append('<div class="wrap"><table><thead><tr><th scope="col">Action</th><th scope="col">Times</th></tr></thead><tbody>')
        out += [f"<tr><td>{esc(GATE_LABELS[kind])}</td><td>{gates['counts'][kind]}</td></tr>" for kind in GATE_KINDS]
        out.append("</tbody></table></div>")
    else:
        out.append("<p>Nothing recorded yet for these days. Gate decisions are recorded from this version on.</p>")

    out.append(f"<footer>Made by <code>guardian-report</code> on {esc(generated)} from files in ~/.guardian. "
               "Nothing left this machine to make it. No prompt text is read.</footer>")
    out.append("</main></body></html>")
    return "\n".join(out) + "\n"


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="guardian-report", description=__doc__.split("\n\n")[0])
    parser.add_argument("--days", type=int, default=7, help="how many days back, including today (1 to 30; default 7)")
    parser.add_argument("--html", metavar="FILE", help="also write a self-contained HTML page to FILE")
    parser.add_argument("--json", action="store_true", help="print the numbers as JSON instead of text")
    parser.add_argument("--full-paths", action="store_true", help="show whole folder paths, not just the last part")
    parser.add_argument("--home", default=os.environ.get("GUARDIAN_DIR") or str(Path.home() / ".guardian"),
                        help="Guardian's data folder (default ~/.guardian)")
    parser.add_argument("--diagnostics", type=Path, default=DIAGNOSTICS, help="macOS diagnostic reports folder")
    parser.add_argument("--now", type=float, default=None, help=argparse.SUPPRESS)  # tests pin the clock
    args = parser.parse_args(argv)
    if not 1 <= args.days <= 30:
        parser.error("--days must be between 1 and 30")
    home = Path(args.home).expanduser()
    if not home.is_dir():
        print(f"guardian-report: {home} does not exist. Install Guardian first (scripts/install.sh).", file=sys.stderr)
        return 2
    now = args.now if args.now is not None else time.time()
    report = build(home, args.days, now, args.full_paths, args.diagnostics)
    if args.html:
        generated = dt.datetime.fromtimestamp(now).strftime("%Y-%m-%d %H:%M")
        target = Path(args.html).expanduser()
        try:
            target.write_text(render_html(report, generated), encoding="utf-8")
        except OSError as err:
            print(f"guardian-report: could not write {target}: {err}", file=sys.stderr)
            return 1
    sys.stdout.write(json.dumps(report, indent=2) + "\n" if args.json else render_text(report))
    if args.html and not args.json:
        print(f"\nHTML report: {target}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
