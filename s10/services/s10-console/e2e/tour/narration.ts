/* Narration timing for the demo tours. Each tour has a script in
   narration/<tour>.json; say() holds the picture for as long as the sentence
   takes to speak and records when it started, so a voice track synthesized
   later can be laid over the video beat by beat. */
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";

import type { Page, TestInfo } from "@playwright/test";

type Script = { title: string; beats: { id: string; text: string }[] };
type Durations = Record<string, Record<string, number>>;

const DIR = path.join(__dirname, "narration");
const PAUSE_MS = 350;
let tour = "";
let script: Script | null = null;
let zero = 0;
let timeline: { id: string; at_ms: number }[] = [];

/** Call in test.beforeEach, right after the page (and its video) is created. */
export function startNarration(name: string, startedAt = Date.now()) {
  tour = name;
  script = JSON.parse(readFileSync(path.join(DIR, `${name}.json`), "utf8")) as Script;
  zero = startedAt;
  timeline = [];
}

/** Spoken length: measured (narration/durations.json) or 65 ms a character + 400 ms. */
export function spokenMs(name: string, id: string, text: string): number {
  const file = path.join(DIR, "durations.json");
  const measured = existsSync(file) ? (JSON.parse(readFileSync(file, "utf8")) as Durations)[name]?.[id] : undefined;
  return typeof measured === "number" && measured > 0 ? measured : 65 * text.length + 400;
}

/** Start a beat: record its offset, run its actions, then wait out the rest of
    the sentence plus a short pause. Time the actions take counts against the beat. */
export async function say(page: Page, id: string, actions?: () => Promise<unknown>) {
  const beat = script?.beats.find((b) => b.id === id);
  if (!beat) throw new Error(`no beat "${id}" in narration/${tour}.json (call startNarration first)`);
  const began = Date.now();
  timeline.push({ id, at_ms: began - zero });
  await actions?.();
  const rest = spokenMs(tour, id, beat.text) + PAUSE_MS - (Date.now() - began);
  if (rest > 0) await page.waitForTimeout(rest);
}

/** Write tour-results/narration/<tour>.timeline.json. Playwright moves the video to
    <test output folder>/video.webm once the browser context closes, so that is the
    path recorded; the file is complete only after the test ends. */
export function writeTimeline(testInfo: TestInfo) {
  const out = path.join(process.cwd(), "tour-results", "narration", `${tour}.timeline.json`);
  mkdirSync(path.dirname(out), { recursive: true });
  writeFileSync(out, JSON.stringify({
    video: path.relative(process.cwd(), testInfo.outputPath("video.webm")), beats: timeline,
  }, null, 2) + "\n");
  return out;
}
