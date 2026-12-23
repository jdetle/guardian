export const trafficClasses = [
  ["likely", "Likely human", "At least two different routes in a session spanning 3 seconds to 24 hours."],
  ["unknown", "Unknown", "Too little evidence to classify. Includes single-page and anonymous visits."],
  ["bot", "Bot or crawler", "Crawler signature or a request for robots.txt or a sitemap."],
  ["automation", "Automation", "Headless browser, browser driver, monitoring tool or automation tag."],
  ["suspected", "Suspected automation", "Matching bursts within a minute. Each spans at most two seconds with 5–50 distinct direct visits across at least three routes."],
  ["test", "Test traffic", "Synthetic checks, deployment probes and tagged tests."],
  ["replay", "Repeat deliveries", "PostHog sent the same insert ID more than once. Only the first copy counts."],
] as const;

export type TrafficClass = typeof trafficClasses[number][0];
type Counts = { pages: number; ids: number; sessions: number };
export type Traffic = Partial<Record<TrafficClass, Counts>>;
export function excludedPages(t: Traffic | null | undefined) {
  return (t?.bot?.pages ?? 0) + (t?.automation?.pages ?? 0) + (t?.suspected?.pages ?? 0);
}
