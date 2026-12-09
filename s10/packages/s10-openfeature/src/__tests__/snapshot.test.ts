import { SnapshotFlagClient } from "../index.js";

const snapshot = JSON.stringify({
  flags: {
    "test-flag": {
      defaultVariant: "on",
      variants: { on: true, off: false },
    },
  },
});

const client = new SnapshotFlagClient(snapshot);

test("returns true for enabled flag", async () => {
  expect(await client.getBooleanValue("test-flag", false)).toBe(true);
});

test("returns default for missing flag", async () => {
  expect(await client.getBooleanValue("missing-flag", false)).toBe(false);
});

test("returns default for wrong type", async () => {
  expect(await client.getStringValue("test-flag", "default")).toBe("default");
});
