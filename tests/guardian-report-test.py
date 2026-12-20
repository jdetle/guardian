#!/usr/bin/env python3
"""Tests for scripts/guardian-report.py against a scratch ~/.guardian. Standard library only.

    python3 tests/guardian-report-test.py
"""
import datetime as dt
import importlib.util
import io
import json
import sqlite3
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from html.parser import HTMLParser
from pathlib import Path

SPEC = importlib.util.spec_from_file_location(
    "guardian_report", Path(__file__).resolve().parent.parent / "scripts" / "guardian-report.py")
report = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(report)

# Local noon, so "today" is the same day in every time zone the test runs in.
NOW = dt.datetime(2026, 12, 19, 12, 0, 0).timestamp()
SCHEMA = """
CREATE TABLE sessions (conversation_id TEXT PRIMARY KEY, model TEXT NOT NULL DEFAULT '', started_at TEXT,
  ended_at TEXT, tool_call_count INTEGER DEFAULT 0, client TEXT, cwd TEXT, state TEXT, last_activity_at TEXT,
  prompt_count INTEGER DEFAULT 0, turn_count INTEGER DEFAULT 0, subagent_count INTEGER DEFAULT 0);
CREATE TABLE pressure_samples (id INTEGER PRIMARY KEY AUTOINCREMENT, conversation_id TEXT, pressure TEXT NOT NULL,
  sampled_at TEXT NOT NULL);
"""


def utc(days_ago: float) -> str:
    return dt.datetime.fromtimestamp(NOW - days_ago * 86400, dt.timezone.utc).strftime("%Y-%m-%d %H:%M:%S")


def make_home(root: Path) -> None:
    """A scratch Guardian folder with a few days of history, plus rows outside any window."""
    days = {
        "2026-12-17": {"clear_secs": 3600, "strained_secs": 3600, "critical_secs": 0, "critical_entries": 0},
        "2026-12-18": {"clear_secs": 0, "strained_secs": 5400, "critical_secs": 1800, "critical_entries": 3},
        "2026-12-19": {"clear_secs": 1800, "strained_secs": 1800, "critical_secs": 0, "critical_entries": 0},
        "2026-11-01": {"clear_secs": 0, "strained_secs": 0, "critical_secs": 99999, "critical_entries": 50},
    }
    (root / "pressure_stats.json").write_text(json.dumps({"days": days}))
    db = sqlite3.connect(root / "sessions.db")
    db.executescript(SCHEMA)
    rows = [
        ("c1", "claude", "/Users/someone/secret-client/shop-api", 1.0, 3, 40, 2),
        ("c2", "claude", "/Users/someone/secret-client/shop-api", 2.0, 1, 10, 0),
        ("x1", "codex", "/Users/someone/work/console", 1.5, 2, 30, 1),
        ("w1", "claude", "/Users/someone/work/console/.claude/worktrees/brave-otter-1a2b3c", 1.0, 1, 5, 0),
        ("old", "cursor", "/Users/someone/work/ancient", 40.0, 9, 900, 9),
    ]
    for cid, client, cwd, ago, prompts, tools, subagents in rows:
        db.execute("INSERT INTO sessions (conversation_id, client, cwd, started_at, last_activity_at, prompt_count,"
                   " tool_call_count, subagent_count) VALUES (?,?,?,?,?,?,?,?)",
                   (cid, client, cwd, utc(ago), utc(ago), prompts, tools, subagents))
    for cid, pressure, count in [("c1", "critical", 10), ("c1", "strained", 30), ("x1", "strained", 30),
                                 ("old", "critical", 500)]:
        ago = 40.0 if cid == "old" else 1.0
        db.executemany("INSERT INTO pressure_samples (conversation_id, pressure, sampled_at) VALUES (?,?,?)",
                       [(cid, pressure, utc(ago))] * count)
    db.commit()
    db.close()
    events = [
        {"t": NOW - 3600, "client": "claude", "kind": "prompt_held", "pressure": "critical", "reason": "pressure"},
        {"t": NOW - 7200, "client": "claude", "kind": "subagent_denied", "pressure": "critical", "reason": "pressure"},
        {"t": NOW - 7300, "client": "codex", "kind": "subagent_denied", "pressure": "critical", "reason": "pressure"},
        {"t": NOW - 9000, "client": "codex", "kind": "prompt_warned", "pressure": "strained", "reason": "pressure"},
        {"t": NOW - 40 * 86400, "client": "cursor", "kind": "prompt_held", "pressure": "critical", "reason": "pressure"},
        {"t": NOW - 100, "client": "claude", "kind": "something_else", "pressure": "critical", "reason": ""},
    ]
    lines = [json.dumps(e) for e in events] + ['{"t": 1, "kind": "prompt_he', "", "[1, 2]", "not json"]
    (root / "gate_events.jsonl").write_text("\n".join(lines) + "\n")


def run(args):
    out, err = io.StringIO(), io.StringIO()
    with redirect_stdout(out), redirect_stderr(err):
        try:
            code = report.main(args)
        except SystemExit as stop:  # argparse errors
            code = stop.code
    return code, out.getvalue(), err.getvalue()


class Outline(HTMLParser):
    """Checks that tags balance, and collects visible text, scripts and outside references."""
    VOID = {"meta", "br"}

    def __init__(self):
        super().__init__()
        self.stack, self.text, self.scripts, self.external = [], [], 0, []

    def handle_starttag(self, tag, attrs):
        if tag == "script":
            self.scripts += 1
        self.external += [value for name, value in attrs if name in ("src", "href") and value]
        if tag not in self.VOID:
            self.stack.append(tag)

    def handle_startendtag(self, tag, attrs):
        pass  # <line .../> and <rect .../> open and close at once

    def handle_endtag(self, tag):
        assert self.stack and self.stack[-1] == tag, f"</{tag}> closes {self.stack[-1:]}"
        self.stack.pop()

    def handle_data(self, data):
        self.text.append(data)


class ReportTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.home = Path(self.tmp.name)
        make_home(self.home)
        self.base = ["--home", str(self.home), "--diagnostics", str(self.home), "--now", str(NOW)]

    def test_reliability_compares_matching_partial_days_and_ignores_duplicates(self):
        retired = self.home / "Retired"
        retired.mkdir()
        for name in ("panic-full-2026-12-19-085549.0002.panic", "JetsamEvent-2026-12-13-000000.ips",
                     "JetsamEvent-2026-12-12-120001.ips", "Kernel-2026-12-06-000000.panic",
                     "App-2026-12-19-100000.ips", "JetsamEvent-2026-12-19-130000.ips",
                     "panic-full-2026-12-45-000000.panic"):
            (self.home / name).write_text("private")
        (retired / "panic-full-2026-12-19-085549.ips").touch()
        (retired / "JetsamEvent-2026-12-12-120000.ips").touch()
        (retired / "JetsamEvent-2026-12-11-100000.ips").touch()
        data = self.numbers()["incidents"]
        self.assertEqual(data["current"], {"kernel_panics": 1, "jetsam_events": 1})
        self.assertEqual(data["previous"], {"kernel_panics": 1, "jetsam_events": 2})
        self.assertEqual(data["change"], {"kernel_panics": 0, "jetsam_events": -1})
        target = self.home / "report.html"
        _, text, _ = run([*self.base, "--html", str(target)])
        for output in (text, target.read_text()):
            self.assertIn("Jetsam memory events: 1 (previously 2)", output)
            self.assertNotIn("private", output)
            self.assertNotIn("085549", output)

    def test_rotated_reports_merge_with_live_files_without_double_counting(self):
        saved = [["kernel_panics", "2026-12-19T08:55:49"], ["jetsam_events", "2026-12-16T08:55:49"],
                 ["kernel_panics", "invalid"], None, [[], {}]]
        (self.home / "pressure_stats.json").write_text(json.dumps({"incidents": saved}))
        (self.home / "panic-full-2026-12-19-085549.0002.panic").touch()
        data = self.numbers()["incidents"]
        self.assertEqual(data["current"], {"kernel_panics": 1, "jetsam_events": 1})
        partial = self.numbers("--diagnostics", str(self.home / "missing"))["incidents"]
        self.assertFalse(partial["diagnostics_available"])
        self.assertEqual(partial["current"], data["current"])

    def test_missing_diagnostics_is_unknown(self):
        self.assertIsNone(self.numbers("--diagnostics", str(self.home / "missing"))["incidents"])

    def tearDown(self):
        self.tmp.cleanup()

    def numbers(self, *extra):
        code, out, _ = run([*self.base, "--json", *extra])
        self.assertEqual(code, 0)
        return json.loads(out)

    def test_pressure_totals_cover_only_the_window(self):
        data = self.numbers("--days", "3")
        self.assertEqual((data["from"], data["to"]), ("2026-12-17", "2026-12-19"))
        self.assertEqual(data["totals"]["sampled"], 18000)
        self.assertEqual(data["totals"]["critical"], 1800)
        self.assertAlmostEqual(data["share"]["critical"], 10.0)
        self.assertEqual(data["totals"]["critical_entries"], 3)

    def test_days_with_no_samples_are_listed_as_empty_not_dropped(self):
        data = self.numbers("--days", "7")
        self.assertEqual(len(data["pressure"]), 7)
        self.assertEqual(data["pressure"][0], {"date": "2026-12-13", "clear": 0.0, "strained": 0.0, "critical": 0.0,
                                               "critical_entries": 0, "sampled": 0.0})

    def test_agents_are_counted_per_client_and_old_sessions_left_out(self):
        clients = {c["client"]: c for c in self.numbers()["agents"]["clients"]}
        self.assertEqual(set(clients), {"claude", "codex"})
        claude = clients["claude"]
        self.assertEqual((claude["sessions"], claude["prompts"], claude["tool_calls"], claude["subagents"]), (3, 5, 55, 2))
        self.assertEqual((claude["critical_samples"], claude["samples"]), (10, 40))
        self.assertEqual(clients["codex"]["critical_samples"], 0)

    def test_folders_show_only_the_last_part_unless_asked(self):
        code, text, _ = run(self.base)
        self.assertEqual(code, 0)
        self.assertIn("shop-api: 50 tool calls in 2 sessions", text)
        self.assertIn("console: 35 tool calls in 2 sessions", text)  # a worktree counts under its repository
        self.assertNotIn("brave-otter", text)
        self.assertNotIn("secret-client", text)
        self.assertNotIn("/Users/", text)
        _, full, _ = run([*self.base, "--full-paths"])
        self.assertIn("/Users/someone/secret-client/shop-api: 50 tool calls", full)

    def test_gate_events_count_known_kinds_in_the_window_and_survive_bad_lines(self):
        gates = self.numbers()["gates"]
        self.assertTrue(gates["recorded"])
        self.assertEqual(gates["counts"],
                         {"prompt_held": 1, "prompt_warned": 1, "subagent_denied": 2, "subagent_warned": 0})

    def test_findings_state_only_what_the_numbers_show(self):
        found = " ".join(self.numbers("--days", "3")["findings"])
        self.assertIn("Critical for 30m (10.0% of sampled time), above the 5% target.", found)
        self.assertIn("entered critical pressure 3 times", found)
        self.assertIn("Worst day: 2026-12-18, critical for 30m.", found)
        self.assertIn("Claude Code did 25% of its sampled tool calls while the machine was at critical pressure.", found)
        self.assertIn("Agents started 3 subagents.", found)
        self.assertIn("Guardian held 1 prompt and refused 2 subagent starts", found)
        self.assertIn("Guardian issued 1 warning and let the work proceed. Blocking is currently off.", found)

    def test_warning_history_survives_changes_to_blocking(self):
        (self.home / "blocking_on").write_text("")
        self.assertIn("Guardian issued 1 warning and let the work proceed. Blocking is currently on.", " ".join(self.numbers()["findings"]))

    def test_an_empty_home_reports_no_history_without_failing(self):
        with tempfile.TemporaryDirectory() as empty:
            code, text, _ = run(["--home", empty, "--now", str(NOW)])
            self.assertEqual(code, 0)
            self.assertIn("No pressure history for these days yet", text)
            self.assertIn("No session history found", text)
            self.assertIn("Nothing recorded yet", text)

    def test_unreadable_files_and_an_older_database_are_treated_as_no_data(self):
        (self.home / "pressure_stats.json").write_text("{not json")
        (self.home / "sessions.db").unlink()
        old = sqlite3.connect(self.home / "sessions.db")
        old.execute("CREATE TABLE sessions (conversation_id TEXT PRIMARY KEY, model TEXT)")
        old.commit()
        old.close()
        data = self.numbers()
        self.assertEqual(data["totals"]["sampled"], 0)
        self.assertFalse(data["agents"]["available"])

    def test_negative_or_text_durations_do_not_poison_the_totals(self):
        (self.home / "pressure_stats.json").write_text(json.dumps(
            {"days": {"2026-12-19": {"clear_secs": -5, "strained_secs": "many", "critical_secs": 60}}}))
        data = self.numbers("--days", "1")
        self.assertEqual(data["totals"],
                         {"clear": 0.0, "strained": 0.0, "critical": 60.0, "sampled": 60.0, "critical_entries": 0})

    def test_html_is_one_self_contained_well_formed_page(self):
        target = self.home / "report.html"
        code, text, _ = run([*self.base, "--days", "3", "--html", str(target)])
        self.assertEqual(code, 0)
        self.assertIn(f"HTML report: {target}", text)
        page = target.read_text()
        outline = Outline()
        outline.feed(page)
        self.assertEqual(outline.stack, [])
        self.assertEqual(outline.scripts, 0)
        self.assertEqual(outline.external, [])
        visible = " ".join(outline.text)
        for expected in ("Guardian report", "2026-12-17 to 2026-12-19", "10.0%", "Claude Code", "shop-api",
                         "Subagent starts refused", "Nothing left this machine"):
            self.assertIn(expected, visible)
        self.assertNotIn("secret-client", page)
        self.assertEqual(page.count("<rect"), 6)  # two non-empty segments on each of three days

    def test_html_escapes_folder_names(self):
        db = sqlite3.connect(self.home / "sessions.db")
        db.execute("INSERT INTO sessions (conversation_id, client, cwd, started_at, last_activity_at, tool_call_count)"
                   " VALUES ('evil', 'claude', '/tmp/<img src=x onerror=alert(1)>', ?, ?, 9999)", (utc(1), utc(1)))
        db.commit()
        db.close()
        target = self.home / "report.html"
        run([*self.base, "--html", str(target)])
        page = target.read_text()
        self.assertNotIn("<img", page)
        self.assertIn("&lt;img src=x onerror=alert(1)&gt;", page)

    def test_the_database_is_never_written(self):
        before = (self.home / "sessions.db").read_bytes()
        run(self.base)
        self.assertEqual((self.home / "sessions.db").read_bytes(), before)

    def test_bad_arguments_and_a_missing_home_are_refused_plainly(self):
        self.assertEqual(run([*self.base, "--days", "0"])[0], 2)
        self.assertEqual(run([*self.base, "--days", "31"])[0], 2)
        code, _, err = run(["--home", str(self.home / "nope")])
        self.assertEqual(code, 2)
        self.assertIn("does not exist", err)
        code, _, err = run([*self.base, "--html", str(self.home / "no-such-dir" / "r.html")])
        self.assertEqual(code, 1)
        self.assertIn("could not write", err)


if __name__ == "__main__":
    unittest.main(verbosity=1)
