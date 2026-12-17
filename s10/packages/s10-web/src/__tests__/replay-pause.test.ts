/** Pausing on an excluded path, with rrweb faked: what is kept is what matters here. */
import { expect, mock, test } from "bun:test";

let emit: (e: unknown) => void = () => {};
const emitters: ((e: unknown) => void)[] = [];
/** Like rrweb, a recorder opens with a full snapshot. */
const record = (opts: { emit: (e: unknown) => void }) => {
  emit = opts.emit;
  emitters.push(emit);
  emit({ type: 2, timestamp: emitters.length, data: { node: { type: 0, id: 1, childNodes: [] } } });
  return () => {};
};
mock.module("rrweb", () => ({ record }));

const { startReplay } = await import("../replay.js");

test("an excluded path pauses recording until resume(), however long ago it was left", async () => {
  const g = globalThis as Record<string, any>;
  const saved = { window: g.window, document: g.document };
  const location = { pathname: "/home" };
  const pushState = (_s: unknown, _t: string, url: string) => void (location.pathname = url);
  const history = { pushState };
  g.window = { location, history, addEventListener() {} };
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
    emitters[0]({ type: 3, timestamp: 3, data: { source: 1, positions: [] } }); // batched before resume
    move(4);
    // In and out again before rrweb reports anything.
    g.window.history.pushState(null, "", "/account");
    g.window.history.pushState(null, "", "/home");
    move(5);
    handle.stop();
    expect(history.pushState).toBe(pushState);

    expect(chunks.map((e) => [e.type, e.timestamp])).toEqual([[2, 1], [2, 2], [3, 4]]);
    expect(events[0]).toEqual(["replay.started", { replay_id: handle.replayId }, { withoutPageAddress: true }]);
  } finally {
    g.window = saved.window;
    g.document = saved.document;
  }
});
