/** Pausing on an excluded path, with rrweb faked: what is kept is what matters here. */
import { expect, mock, test } from "bun:test";

let emit: (e: unknown) => void = () => {};
const record = Object.assign(
  (opts: { emit: (e: unknown) => void }) => {
    emit = opts.emit;
    return () => {};
  },
  { takeFullSnapshot: () => emit({ type: 2, timestamp: 3, data: { node: { type: 0, id: 1, childNodes: [] } } }) },
);
mock.module("rrweb", () => ({ record }));

const { startReplay } = await import("../replay.js");

test("an excluded path pauses recording until resume(), however long ago it was left", async () => {
  const g = globalThis as Record<string, any>;
  const saved = { window: g.window, document: g.document };
  const location = { pathname: "/home" };
  g.window = { location, addEventListener() {} };
  g.document = { addEventListener() {} };
  const chunks: any[] = [];
  const events: unknown[][] = [];
  try {
    const handle = await startReplay(
      {
        sendRaw: async (_n, body) => (chunks.push(...(body as any).events), true),
        event: (...args: unknown[]) => void events.push(args),
      },
      { excludePaths: ["/account"] },
    );
    const move = (timestamp: number) => emit({ type: 3, timestamp, data: { source: 1, positions: [] } });

    expect(handle.resume()).toBe(false);
    location.pathname = "/account/security";
    move(1);
    expect(handle.resume()).toBe(false);
    location.pathname = "/home";
    move(2); // the excluded screen may still be up
    expect(handle.resume()).toBe(true);
    move(4);
    handle.stop();

    expect(chunks.map((e) => [e.type, e.timestamp])).toEqual([[2, 3], [3, 4]]);
    expect(events[0]).toEqual(["replay.started", { replay_id: handle.replayId }, { withoutPageAddress: true }]);
  } finally {
    g.window = saved.window;
    g.document = saved.document;
  }
});
