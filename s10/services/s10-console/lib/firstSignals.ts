// The kinds of data S10 can receive, what each one opens up, and one command
// that sends an example. The Overview guide and the empty screens share this.
import { newSignalId } from "@/lib/ingest";

export type FeedId = "pages" | "actions" | "errors" | "requests" | "logs" | "ai";

export interface Feed {
  id: FeedId;
  label: string;
  /** The question a person can answer once this data arrives. */
  answers: string;
  /** Screens that stay empty without it. */
  screens: { label: string; href: string }[];
  /** How a real app sends it, after the example worked. */
  real: string;
  /** Which stored signals count as this feed. */
  match: { kind: string; name?: string };
  example: () => Record<string, unknown>;
}

export const FEEDS: Feed[] = [
  {
    id: "pages",
    label: "Page views",
    answers: "How many people visit, where they come from, and which pages they read.",
    screens: [{ label: "Analytics", href: "/analytics" }],
    real: "Add the @s10/web browser SDK. It records page views and page speed by itself.",
    match: { kind: "page" },
    example: () => ({
      kind: "page",
      name: "/pricing",
      identity: { distinct_id: "example-visitor", session_id: "example-session" },
      context: { pathname: "/pricing" },
    }),
  },
  {
    id: "actions",
    label: "Actions",
    answers: "Where people drop out before they sign up or pay, and who comes back.",
    screens: [
      { label: "Funnel", href: "/funnel" },
      { label: "Retention", href: "/retention" },
    ],
    real: "Call s10.event(\"signup.completed\") at the moments you care about.",
    match: { kind: "event" },
    example: () => ({
      kind: "event",
      name: "signup.completed",
      identity: { distinct_id: "example-visitor", session_id: "example-session" },
    }),
  },
  {
    id: "errors",
    label: "Errors",
    answers: "What is broken, how many people it hits, and whether a fix held.",
    screens: [{ label: "Bug context", href: "/bug" }],
    real: "Already use a Sentry SDK? Point its DSN at S10. The @s10 SDKs also report crashes.",
    match: { kind: "bug" },
    example: () => ({
      kind: "bug",
      name: "TypeError",
      severity: "error",
      body: "Cannot read properties of undefined (reading 'total')",
      bug: {
        fingerprint: "example-checkout-total",
        stack: "TypeError: Cannot read properties of undefined (reading 'total')\n    at checkout (checkout.ts:42:11)",
      },
    }),
  },
  {
    id: "requests",
    label: "Request timings",
    answers: "Which routes are slow or failing, and when that started.",
    screens: [{ label: "Performance", href: "/perf" }],
    real: "Send one span named http.server.request per request. The Rust HTTP layer does this for you.",
    match: { kind: "span", name: "http.server.request" },
    example: () => ({
      kind: "span",
      name: "http.server.request",
      attributes: { "http.route": "/api/checkout", "http.method": "POST" },
      span: { start_time: Date.now() - 180, end_time: Date.now(), status: "ok" },
    }),
  },
  {
    id: "logs",
    label: "Logs",
    answers: "What your app said just before something went wrong.",
    screens: [{ label: "Signal logs", href: "/log-signals" }],
    real: "Send one signal with kind \"log\" per line that matters. The example shows the shape.",
    match: { kind: "log" },
    example: () => ({
      kind: "log",
      name: "checkout",
      severity: "warning",
      body: "Payment provider took 4 seconds to answer",
    }),
  },
  {
    id: "ai",
    label: "AI usage",
    answers: "What each AI model costs you, and which calls fail or retry.",
    screens: [{ label: "LLM cost", href: "/llm" }],
    real: "Call generation() from the Node SDK once per model call.",
    match: { kind: "event", name: "ai.usage" },
    example: () => ({
      kind: "event",
      name: "ai.usage",
      attributes: { "ai.provider": "example", "ai.model": "example-model", "ai.operation": "summarize" },
      measurements: { input_tokens: 1200, output_tokens: 300, total_tokens: 1500, cost_usd: 0.0081 },
    }),
  },
];

export const feed = (id: FeedId): Feed => FEEDS.find((f) => f.id === id)!;

/** A command that sends one example. The key stays in the reader's shell. */
export function exampleCommand(f: Feed, ingestUrl?: string | null): string {
  const signal = {
    schema_version: "s10/2",
    signal_id: newSignalId(),
    occurred_at: new Date().toISOString(),
    ...f.example(),
  };
  // Single quotes end a shell string, so write each one as its JSON escape.
  const body = JSON.stringify(signal).replaceAll("'", "\\u0027");
  return [
    `curl ${ingestUrl ?? '"$S10_INGEST_URL"'}/v2/envelopes \\`,
    `  -H "Authorization: Bearer $S10_KEY" \\`,
    `  -H "Content-Type: application/x-ndjson" \\`,
    `  -d '${body}'`,
  ].join("\n");
}
