/**
 * Session replay privacy: what the sanitizer removes before a chunk is sent.
 * The recorder itself needs a real DOM and is exercised in the browser.
 */
import { describe, expect, test } from "bun:test";

import { maskText, ReplaySanitizer, startReplay, stripUrl } from "../replay.js";

const el = (id: number, tagName: string, attributes: Record<string, unknown> = {}, childNodes: any[] = []) => ({
  type: 2, id, tagName, attributes, childNodes,
});
const snapshot = (node: any) => ({ type: 2, timestamp: 1, data: { node } });

describe("masking helpers", () => {
  test("text keeps its shape and loses its content", () => {
    expect(maskText("Ada Lovelace\n ada@example.com")).toBe("*** ********\n ***************");
    expect(maskText("")).toBe("");
  });
  test("URLs lose their query string and fragment", () => {
    expect(stripUrl("https://x.test/a/b?token=abc#frag")).toBe("https://x.test/a/b");
    expect(stripUrl("/reset#access_token=abc")).toBe("/reset");
    expect(stripUrl("/plain")).toBe("/plain");
  });
});

describe("ReplaySanitizer", () => {
  test("a snapshot's prose attributes are masked and its links stripped, assets untouched", () => {
    const s = new ReplaySanitizer({ maskAllText: true });
    const e = snapshot(el(1, "body", {}, [
      el(2, "a", { href: "/invite/abc?email=ada@example.com", title: "Invite Ada", ping: "https://t.test/p" }),
      el(3, "input", { placeholder: "Ada's phone", "aria-label": "Phone for Ada" }),
      el(4, "link", { rel: "stylesheet", href: "/_next/static/app.css?v=3" }),
      el(5, "meta", { name: "description", content: "Ada's band" }),
      el(6, "form", { action: "/api/save?next=/secret" }),
    ]));
    const [a, input, link, meta, form] = s.event(e).data.node.childNodes;
    expect(a.attributes).toEqual({ href: "/invite/abc", title: "****** ***", ping: "" });
    expect(input.attributes).toEqual({ placeholder: "***** *****", "aria-label": "***** *** ***" });
    expect(link.attributes.href).toBe("/_next/static/app.css?v=3");
    expect(meta.attributes.content).toBe("***** ****");
    expect(form.attributes.action).toBe("/api/save");
  });

  test("a scrubber redacts tokens in paths, and a throwing one leaks nothing", () => {
    const redact = new ReplaySanitizer({ maskAllText: true, scrubUrl: (u) => u.replace(/\/i\/[^/]+/, "/i/[token]") });
    expect(redact.event({ type: 4, timestamp: 1, data: { href: "https://x.test/i/SECRET?x=1" } }).data.href).toBe("https://x.test/i/[token]");
    const broken = new ReplaySanitizer({ maskAllText: true, scrubUrl: () => { throw new Error("x"); } });
    expect(broken.event({ type: 4, timestamp: 1, data: { href: "https://x.test/i/SECRET" } }).data.href).toBe("");
  });

  test("an unmasked subtree stays readable, including nodes added to it later", () => {
    const s = new ReplaySanitizer({ maskAllText: true });
    const e = s.event(snapshot(el(1, "body", {}, [
      el(2, "nav", { "data-s10-unmask": "" }, [el(3, "button", { "aria-label": "Open menu" })]),
      el(4, "button", { "aria-label": "Remove Ada" }),
    ])));
    expect(e.data.node.childNodes[0].childNodes[0].attributes["aria-label"]).toBe("Open menu");
    expect(e.data.node.childNodes[1].attributes["aria-label"]).toBe("****** ***");

    const mutation = s.event({
      type: 3, timestamp: 2,
      data: {
        source: 0,
        adds: [
          { parentId: 3, node: el(10, "span", { title: "Pricing" }) },
          { parentId: 4, node: el(11, "span", { title: "Ada Lovelace" }) },
        ],
        attributes: [
          { id: 3, attributes: { "aria-label": "Close menu" } },
          { id: 4, attributes: { "aria-label": "Remove Bo", href: "/u/bo?k=1", style: { color: "red" } } },
        ],
      },
    });
    expect(mutation.data.adds[0].node.attributes.title).toBe("Pricing");
    expect(mutation.data.adds[1].node.attributes.title).toBe("*** ********");
    expect(mutation.data.attributes[0].attributes["aria-label"]).toBe("Close menu");
    expect(mutation.data.attributes[1].attributes).toEqual({ "aria-label": "****** **", href: "/u/bo", style: { color: "red" } });
  });

  test("a new snapshot forgets which nodes were unmasked", () => {
    const s = new ReplaySanitizer({ maskAllText: true });
    s.event(snapshot(el(1, "body", { "data-s10-unmask": "" })));
    s.event(snapshot(el(1, "body", {})));
    const m = s.event({ type: 3, timestamp: 3, data: { source: 0, adds: [{ parentId: 1, node: el(2, "p", { title: "Ada" }) }] } });
    expect(m.data.adds[0].node.attributes.title).toBe("***");
  });

  test("with maskAllText off, attributes are left but links are still stripped", () => {
    const s = new ReplaySanitizer({ maskAllText: false });
    const e = s.event(snapshot(el(1, "a", { href: "/x?t=1", title: "Docs" })));
    expect(e.data.node.attributes).toEqual({ href: "/x", title: "Docs" });
  });

  test("events it does not understand pass through unchanged", () => {
    const s = new ReplaySanitizer({ maskAllText: true });
    const move = { type: 3, timestamp: 1, data: { source: 1, positions: [{ x: 1, y: 2, id: 3, timeOffset: 0 }] } };
    expect(s.event(structuredClone(move))).toEqual(move);
    expect(s.event({ type: 5, timestamp: 1, data: null as any })).toEqual({ type: 5, timestamp: 1, data: null });
  });
});

test("radio values, form actions on buttons and inlined images do not leave the page", () => {
  const s = new ReplaySanitizer({ maskAllText: false });
  const snap = s.event(snapshot(el(1, "body", {}, [
    el(2, "input", { type: "radio", value: "diabetes" }),
    el(3, "button", { formaction: "/pay?token=abc" }),
    el(4, "div", { style: "background-image: url(\"data:image/png;base64,AAAA\")" }),
  ])));
  const [radio, button, div] = snap.data.node.childNodes;
  expect(radio.attributes.value).toBe("********");
  expect(button.attributes.formaction).toBe("/pay");
  expect(div.attributes.style).toBe("background-image: url()");
  const input = s.event({ type: 3, timestamp: 2, data: { source: 5, id: 2, text: "diabetes", isChecked: true } });
  expect(input.data.text).toBe("********");
});

test("removing the unmask marker masks later changes again", () => {
  const s = new ReplaySanitizer({ maskAllText: true });
  s.event(snapshot(el(1, "nav", { "data-s10-unmask": "" }, [el(2, "button")])));
  const m = s.event({ type: 3, timestamp: 2, data: { source: 0, attributes: [
    { id: 1, attributes: { "data-s10-unmask": null } },
    { id: 2, attributes: { "aria-label": "Ada" } },
  ] } });
  expect(m.data.attributes[1].attributes["aria-label"]).toBe("***");
});

test("script-set CSS, value mutations and a marker removed with a new child are cleaned", () => {
  const s = new ReplaySanitizer({ maskAllText: false });
  const rule = s.event({ type: 3, timestamp: 1, data: { source: 8, adds: [{ rule: "a{background:url(data:image/png;base64,AAAA)}" }] } });
  expect((rule.data as any).adds[0].rule).toBe("a{background:url()}");
  const value = s.event({ type: 3, timestamp: 2, data: { source: 0, attributes: [{ id: 9, attributes: { value: "diabetes" } }] } });
  expect((value.data as any).attributes[0].attributes.value).toBe("********");

  const masked = new ReplaySanitizer({ maskAllText: true });
  masked.event(snapshot(el(1, "nav", { "data-s10-unmask": "" })));
  const batch = masked.event({ type: 3, timestamp: 3, data: { source: 0,
    attributes: [{ id: 1, attributes: { "data-s10-unmask": null } }],
    adds: [{ parentId: 1, node: el(2, "p", { title: "Ada" }) }] } });
  expect((batch.data as any).adds[0].node.attributes.title).toBe("***");
});

test("file names, role descriptions and cited addresses are cleaned", () => {
  const s = new ReplaySanitizer({ maskAllText: true });
  const snap = s.event(snapshot(el(1, "body", {}, [
    el(2, "a", { download: "ada.pdf" }),
    el(3, "div", { "aria-roledescription": "Ada" }),
    el(4, "blockquote", { cite: "/notes/1?token=abc" }),
    el(5, "a", { href: "data:text/csv;base64,QWRh" }),
    el(6, "link", { rel: "canonical", href: "/i?token=abc" }),
    el(7, "input", { type: "hidden", value: "abc" }),
    el(8, "div", { style: "background:url(/p.png?sig=abc)" }),
  ])));
  const [a, div, quote, csv, canonical, hidden, signed] = (snap.data as any).node.childNodes;
  expect(csv.attributes.href).toBe("data:");
  expect(canonical.attributes.href).toBe("/i");
  expect(hidden.attributes.value).toBe("***");
  expect(signed.attributes.style).toBe("background:url(/p.png)");
  expect(a.attributes.download).toBe("*******");
  expect(div.attributes["aria-roledescription"]).toBe("***");
  expect(quote.attributes.cite).toBe("/notes/1");
});

test("outside a browser, replay does not start and does not throw", async () => {
  const g = globalThis as Record<string, any>;
  const saved = { window: g.window, document: g.document };
  g.window = undefined;
  g.document = undefined;
  try {
    const handle = await startReplay({ sendRaw: async () => true, event: () => {} });
    expect(handle).toMatchObject({ recording: false, replayId: null });
    handle.stop();
  } finally {
    g.window = saved.window;
    g.document = saved.document;
  }
});
