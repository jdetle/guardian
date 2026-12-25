import { expect, test } from "bun:test";

import { FEEDS, exampleCommand } from "./firstSignals";

const body = (command: string) => JSON.parse(command.match(/-d '([\s\S]*)'$/)![1]);

test("every example is one valid signal that counts as its own feed", () => {
  for (const f of FEEDS) {
    const signal = body(exampleCommand(f, "http://127.0.0.1:18080"));
    expect(signal.kind).toBe(f.match.kind);
    if (f.match.name) expect(signal.name).toBe(f.match.name);
    expect(signal.signal_id).toMatch(/^[0-7][0-9A-HJKMNP-TV-Z]{25}$/);
    expect(Date.parse(signal.occurred_at)).toBeGreaterThan(0);
  }
});

test("a quote in an example cannot end the shell string", () => {
  const errors = FEEDS.find((f) => f.id === "errors")!;
  const command = exampleCommand(errors);
  expect(command.split("'").length).toBe(3);
  expect(body(command).body).toContain("'total'");
});

test("the command never carries a key, and names the address only when it is public", () => {
  for (const f of FEEDS) {
    expect(exampleCommand(f)).toContain('"$S10_INGEST_URL"/v2/envelopes');
    expect(exampleCommand(f)).toContain("Bearer $S10_KEY");
  }
});
