import type { AdminLogRow } from "./s10";

export function logFindings(rows: AdminLogRow[]) {
  const findings = new Map<string, { service: string; title: string; next: string; matches: number }>();
  for (const { service, message } of rows) {
    if (typeof message !== "string" || typeof service !== "string") continue;
    const add = (title: string, next: string) => {
      const key = JSON.stringify([service, title]);
      const matches = (findings.get(key)?.matches ?? 0) + 1;
      findings.set(key, { service, title, next, matches });
    };
    const missing = /migration (\d+) was previously applied but is missing in the resolved migrations/i.exec(message);
    if (missing) {
      add(`Migration ${missing[1]} missing from image`, "Compare the deployed migration bundle with the database history. Restore the original SQL and confirm a successful cycle.");
    } else if (/Failed to find Server Action|Server Reference ID did not match the expected format/i.test(message)) {
      add("Server Action dispatch failed", "Check whether this app exposes actions. Compare client and server releases before retrying.");
    } else if (message.startsWith("s10 ")) {
      try {
        const event = JSON.parse(message.slice(4));
        if (event?.name === "catalogue.growth.stalled") {
          add("Catalogue growth stalled", "Inspect refusal counts and retry eligibility by region. Keep fee and source checks in place.");
        }
      } catch {
        // Truncated output still belongs in the raw table.
      }
    }
  }
  return [...findings.values()];
}
