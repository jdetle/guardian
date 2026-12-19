#!/usr/bin/env node
/* Narrated recording of a Guardian weekly report made from this machine's own data.

     prepare  runs scripts/guardian-report.py and writes report.html, report.json and a
              narration script whose numbers are read from report.json, so the voice
              never says a figure the page does not show
     record   opens report.html in Chromium, holds each section for the length of its
              sentence (durations.json, from `narrate.py synth`) and writes the video
              and a timeline for `narrate.py mux`

   Playwright is borrowed from the s10 console, so run it from there:

     cd s10/services/s10-console
     node ../../../demos/guardian-report/record.mjs prepare --out /tmp/guardian-demo
     python3 ../../../demos/narrate/narrate.py synth /tmp/guardian-demo/narration.json \
       --name guardian-report --out /tmp/guardian-demo/clips --durations /tmp/guardian-demo/durations.json
     node ../../../demos/guardian-report/record.mjs record --out /tmp/guardian-demo
     python3 ../../../demos/narrate/narrate.py mux /tmp/guardian-demo/timeline.json \
       --clips /tmp/guardian-demo/clips --root /tmp/guardian-demo --out /tmp/guardian-demo/guardian-report.mp4

   The report shows folder names from this machine. Look at report.html before sharing the video. */
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, readdirSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPORT = path.join(HERE, "..", "..", "scripts", "guardian-report.py");
const NAME = "guardian-report";
const SIZE = { width: 1440, height: 900 };
const PAUSE_MS = 350;

function fail(message) {
  console.error(`record: ${message}`);
  process.exit(1);
}

function option(name, fallback) {
  const at = process.argv.indexOf(`--${name}`);
  return at > 0 && process.argv[at + 1] ? process.argv[at + 1] : fallback;
}

const spokenTime = (secs) => {
  const mins = Math.round(secs / 60);
  const h = Math.floor(mins / 60), m = mins % 60;
  const part = (n, unit) => `${n} ${unit}${n === 1 ? "" : "s"}`;
  if (h && m) return `${part(h, "hour")} and ${part(m, "minute")}`;
  return h ? part(h, "hour") : part(m, "minute");
};
const spokenDay = (iso) =>
  new Date(`${iso}T12:00:00`).toLocaleDateString("en-US", { month: "long", day: "numeric" });
const AGENTS = { claude: "Claude Code", codex: "Codex", cursor: "Cursor" };
const times = (n, thing) => `${n} ${thing}${n === 1 ? "" : "s"}`;

/** Beats for this report. A beat whose section has nothing to show is left out. */
export function narration(report) {
  const { totals, share, agents, gates, pressure } = report;
  const beats = [{
    id: "intro", target: "h1",
    text: `This laptop ran coding agents all week. Guardian watched its memory, swap and C P U the whole time. This is its report for the last ${times(report.days, "day")}.`,
  }];
  if (totals.sampled > 0) {
    const verdict = share.critical > 5 ? "above" : "inside";
    beats.push({
      id: "tiles", target: ".tiles",
      text: `The machine was at critical pressure for ${share.critical.toFixed(1)} percent of the time, ${spokenTime(totals.critical)} in all. That is ${verdict} the five percent target. It was under strain or worse for ${spokenTime(totals.strained + totals.critical)}.`,
    });
    const worst = pressure.reduce((a, b) => (b.critical > a.critical ? b : a));
    beats.push({
      id: "findings", target: "ul.findings",
      text: `The findings are plain sentences, each backed by a number further down. The machine entered critical pressure ${times(totals.critical_entries, "time")}` +
        (worst.critical > 0 ? `, and the worst day was ${spokenDay(worst.date)}.` : "."),
    });
    beats.push({
      id: "chart", target: "figure",
      text: "The chart shows each day's share of time at each level. Green is clear, amber is strained, red is critical.",
    });
  }
  const top = agents.clients[0];
  if (top) {
    const atCritical = top.samples ? Math.round((top.critical_samples / top.samples) * 100) : null;
    beats.push({
      id: "agents", target: "h2:has-text('Agents')",
      text: `Then, what the agents were doing. ${AGENTS[top.client] ?? top.client} ran ${times(top.sessions, "session")} and ${times(top.tool_calls, "tool call")}` +
        (atCritical === null ? "." : `, and ${atCritical} percent of its sampled tool calls happened while the machine was at critical pressure.`),
    });
  }
  if (agents.folders.length) {
    beats.push({
      id: "folders", target: "h2:has-text('Busiest folders')",
      text: "The busiest folders are listed by name only, so the page can be shared without showing where your projects live.",
    });
  }
  const c = gates.counts;
  beats.push({
    id: "gates", target: "h2:has-text('What Guardian did')",
    text: gates.recorded
      ? `And what Guardian did about it. It held ${times(c.prompt_held, "prompt")} and refused ${times(c.subagent_denied, "subagent start")}, and ${times(c.prompt_warned + c.subagent_warned, "time")} it only warned. Only the decision is kept, never the prompt.`
      : "And what Guardian did about it. From this version on, every prompt it holds and every subagent start it refuses is counted here. Only the decision is kept, never the prompt.",
  });
  beats.push({
    id: "close", target: "footer",
    text: "It is one command and one file, with no scripts and no network. Nothing left this machine to make it.",
  });
  return { title: "Guardian weekly report", beats };
}

function prepare(out) {
  const reportScript = option("report-script", existsSync(REPORT) ? REPORT : path.join(process.env.HOME ?? "", ".guardian", "guardian-report"));
  if (!existsSync(reportScript)) fail(`no guardian-report at ${reportScript} (pass --report-script)`);
  mkdirSync(out, { recursive: true });
  const args = [reportScript, "--days", option("days", "7"), "--html", path.join(out, "report.html"), "--json"];
  const home = option("home");
  if (home) args.push("--home", home);
  let json;
  try {
    json = execFileSync("python3", args, { encoding: "utf8" });
  } catch (err) {
    fail(`guardian-report failed: ${err.stderr || err.message}`);
  }
  writeFileSync(path.join(out, "report.json"), json);
  const script = narration(JSON.parse(json));
  writeFileSync(path.join(out, "narration.json"), JSON.stringify(script, null, 2) + "\n");
  console.log(`${out}: report.html, report.json and narration.json (${script.beats.length} beats)`);
}

async function record(out) {
  for (const file of ["report.html", "narration.json", "durations.json"]) {
    if (!existsSync(path.join(out, file))) fail(`${path.join(out, file)} is missing (run prepare, then narrate.py synth)`);
  }
  let chromium;
  try {
    ({ chromium } = createRequire(path.join(process.cwd(), "package.json"))("@playwright/test"));
  } catch {
    fail("@playwright/test was not found from this folder. Run from s10/services/s10-console after `bun install`.");
  }
  const { beats } = JSON.parse(readFileSync(path.join(out, "narration.json"), "utf8"));
  const durations = JSON.parse(readFileSync(path.join(out, "durations.json"), "utf8"))[NAME] ?? {};
  const raw = path.join(out, "raw-video");
  rmSync(raw, { recursive: true, force: true });

  const browser = await chromium.launch();
  const context = await browser.newContext({
    viewport: SIZE, colorScheme: option("scheme", "dark"), recordVideo: { dir: raw, size: SIZE },
  });
  const page = await context.newPage();
  const zero = Date.now();
  await page.goto(pathToFileURL(path.join(out, "report.html")).href);
  const timeline = [];
  for (const beat of beats) {
    const spoken = durations[beat.id];
    if (!(spoken > 0)) fail(`no duration for beat ${beat.id} in durations.json (run narrate.py synth again)`);
    const began = Date.now();
    timeline.push({ id: beat.id, at_ms: began - zero });
    const target = page.locator(beat.target).first();
    await target.evaluate((el) => {
      const top = el.getBoundingClientRect().top + window.scrollY - 28;
      window.scrollTo({ top: Math.max(0, top), behavior: "smooth" });
    });
    await page.waitForTimeout(Math.max(0, spoken + PAUSE_MS - (Date.now() - began)));
  }
  await context.close(); // the video is complete only now
  await browser.close();
  const made = readdirSync(raw).find((f) => f.endsWith(".webm"));
  if (!made) fail("Playwright wrote no video");
  renameSync(path.join(raw, made), path.join(out, "video.webm"));
  rmSync(raw, { recursive: true, force: true });
  writeFileSync(path.join(out, "timeline.json"), JSON.stringify({ video: "video.webm", beats: timeline }, null, 2) + "\n");
  console.log(`${out}: video.webm and timeline.json (${timeline.length} beats)`);
}

const command = process.argv[2];
const out = path.resolve(option("out", "guardian-demo"));
if (command === "prepare") prepare(out);
else if (command === "record") await record(out);
else fail("usage: record.mjs prepare|record --out DIR [--days N] [--home DIR] [--scheme dark|light] [--report-script FILE]");
