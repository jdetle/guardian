/* ============================================================================
   Deterministic fixture corpus for the mocked s10-query backend.

   Seeded with @snaplet/copycat — every value is derived from a stable string
   seed, so the same envelope set is produced on every run (copycat is Snaplet's
   deterministic fake-data engine; we use it instead of @snaplet/seed because the
   console has no database to introspect). Timestamps are the only non-stable
   axis: they are offset from the `now` passed in at server start so the corpus
   always lands inside the console's 1h / 24h / 7d / 30d windows.
   ============================================================================ */
import { copycat } from "@snaplet/copycat";

export const TENANTS = ["rust-blog", "s10-console", "acme-store", "demo-app"] as const;

const KINDS = ["event", "page", "identify", "alias", "group", "log", "metric", "span", "bug", "raw"] as const;
const CATEGORIES = ["performance", "navigation", "lifecycle", "error", "product", "auth", "system"] as const;
const SOURCES = ["own", "posthog", "ga4", "stripe", "segment", "github", "plausible", "lighthouse", "axe", "meta", "mixpanel"] as const;
const SEVERITIES = ["fatal", "error", "warning", "info", "debug"] as const;

const ROUTE_TEMPLATES = [
  "/",
  "/blog/rust-async",
  "/blog/zero-cost-abstractions",
  "/pricing",
  "/checkout",
  "/users/4823/orders/991",
  "/u/01ARZ3NDEKTSV4RRFFQ69G5FAV",
  "/api/v2/envelopes",
  "/dashboard",
];

// Referrers for page envelopes — "" is direct traffic (no referrer header).
const REFERRERS = [
  "",
  "",
  "https://news.ycombinator.com/item?id=1",
  "https://news.ycombinator.com/",
  "https://www.google.com/search?q=rust+async",
  "https://lobste.rs/",
  "https://t.co/abc",
];

const EVENT_NAMES = [
  "page_view",
  "session_start",
  "checkout_completed",
  "signup",
  "add_to_cart",
  "search",
  "$pageview",
  "feature_flag_called",
  "purchase",
];

const HOUR = 3_600_000;
const DAY = 86_400_000;

export type Envelope = {
  tenant_id: string;
  signal_id: string;
  kind: string;
  ingested_at_ms: number;
  /** denormalized axes the mock aggregates on */
  category: string;
  source: string;
  severity: string;
  name: string;
  distinct_id: string;
  /** full vendor-neutral envelope the console renders */
  envelope: Record<string, unknown>;
};

export type Rejection = {
  tenant_id: string;
  kind: string;
  name: string;
  reason: string;
  signal_id: string;
  distinct_combos: number;
  attribute_keys: string;
  rejected_at_ms: number;
};

export type ScrubEvent = {
  tenant_id: string;
  kind: string;
  signal_id: string;
  rule_label: string;
  hits: number;
  occurred_at_ms: number;
};

export type Corpus = {
  envelopes: Envelope[];
  rejections: Rejection[];
  scrubEvents: ScrubEvent[];
};

function oneEnvelope(i: number, now: number): Envelope {
  const s = `env-${i}`;
  const tenant = copycat.oneOf(`${s}-tenant`, [...TENANTS]);
  // ~40% of signals in the last 24h (so hourly buckets fill), rest over 30d.
  const recent = copycat.int(`${s}-recency`, { min: 0, max: 99 }) < 40;
  const ageMs = recent
    ? copycat.int(`${s}-age24`, { min: 0, max: DAY })
    : copycat.int(`${s}-age30`, { min: DAY, max: 30 * DAY });
  const ingestedAt = now - ageMs;
  const occurredAt = ingestedAt - copycat.int(`${s}-lag`, { min: 0, max: 4000 });

  // Weight 'bug' lower than the rest, and make 'event'/'page' common.
  const kind = copycat.oneOf(`${s}-kind`, [
    "event", "event", "event", "page", "page", "identify", "metric",
    "span", "log", "group", "alias", "raw", "bug", "bug",
  ] as string[]);
  const category =
    kind === "bug"
      ? "error"
      : copycat.oneOf(`${s}-cat`, [...CATEGORIES] as string[]);
  const source = copycat.oneOf(`${s}-src`, [...SOURCES] as string[]);
  const severity =
    kind === "bug"
      ? copycat.oneOf(`${s}-sev`, ["fatal", "error", "error", "warning"])
      : copycat.oneOf(`${s}-sev`, [...SEVERITIES] as string[]);
  const route = copycat.oneOf(`${s}-route`, ROUTE_TEMPLATES);
  const name =
    kind === "page" ? route : copycat.oneOf(`${s}-name`, EVENT_NAMES);
  const distinctId = copycat.uuid(`${s}-distinct`);

  const envelope: Record<string, unknown> = {
    name,
    kind,
    category,
    source,
    severity,
    route,
    occurred_at: occurredAt,
    // The browser SDK identifies anonymous page sessions via anonymous_id; other
    // kinds carry a distinct_id. The uniques measure coalesces the two.
    identity:
      kind === "page"
        ? { anonymous_id: distinctId, session_id: copycat.uuid(`${s}-session`) }
        : { distinct_id: distinctId },
    measurements: {
      duration_ms: copycat.int(`${s}-dur`, { min: 4, max: 2400 }),
      value: copycat.int(`${s}-val`, { min: 1, max: 500 }),
    },
    attributes: {
      message: copycat.sentence(`${s}-msg`),
      received_via: copycat.oneOf(`${s}-via`, ["sdk", "webhook", "pull", "blob_export", "tee_client"]),
      "app.path": route,
    },
    // Page views carry the browser SDK's pathname + referrer under `context`
    // (see packages/s10-web). These drive the Content panel's breakdown.
    ...(kind === "page"
      ? { context: { pathname: route, referrer: copycat.oneOf(`${s}-ref`, REFERRERS) } }
      : {}),
    span: { status: copycat.oneOf(`${s}-span`, ["ok", "ok", "error"]) },
  };

  return {
    tenant_id: tenant,
    signal_id: copycat.uuid(`${s}-sid`),
    kind,
    ingested_at_ms: ingestedAt,
    category,
    source,
    severity,
    name,
    distinct_id: distinctId,
    envelope,
  };
}

/** One http.server.request span per the APM contract: constant name,
   templated http.route attrs, epoch-ms span times, error iff 5xx. Drives
   /perf and the /v1/metrics/aggregate mock. */
function oneHttpSpan(i: number, now: number): Envelope {
  const s = `httpspan-${i}`;
  const route = copycat.oneOf(`${s}-route`, ROUTE_TEMPLATES);
  const ingestedAt = now - copycat.int(`${s}-age`, { min: 0, max: DAY });
  const durationMs = copycat.int(`${s}-dur`, { min: 5, max: 1800 });
  const isErr = copycat.int(`${s}-err`, { min: 0, max: 99 }) < 6;
  const status = isErr ? "500" : "200";
  const distinctId = copycat.uuid(`${s}-distinct`);
  const envelope: Record<string, unknown> = {
    name: "http.server.request",
    kind: "span",
    category: "performance",
    source: "own",
    severity: "info",
    occurred_at: ingestedAt - durationMs,
    identity: { distinct_id: distinctId },
    attributes: {
      "http.method": "GET",
      "http.route": route,
      "http.status_code": status,
    },
    span: {
      start_time: ingestedAt - durationMs,
      end_time: ingestedAt,
      status: isErr ? "error" : "ok",
    },
  };
  return {
    tenant_id: "rust-blog",
    signal_id: copycat.uuid(`${s}-sid`),
    kind: "span",
    ingested_at_ms: ingestedAt,
    category: "performance",
    source: "own",
    severity: "info",
    name: "http.server.request",
    distinct_id: distinctId,
    envelope,
  };
}

/** One web_vitals event per the @s10/web contract: kind=event, one metric per
   envelope in measurements, context.pathname for per-page pivots. Drives the
   /perf "Pageload vitals by page" panel. */
function oneWebVital(i: number, now: number): Envelope {
  const s = `vital-${i}`;
  const PATHS = ["/", "/posts/the-lump-of-labor-is-back", "/posts/what-survives-falsification"];
  const METRICS: [string, number, number][] = [
    ["lcp_ms", 900, 2400],
    ["inp_ms", 40, 320],
    ["cls", 0, 0.2],
    ["fcp_ms", 600, 1800],
    ["ttfb_ms", 120, 850],
  ];
  const pathname = PATHS[i % PATHS.length];
  const [metric, lo, hi] = METRICS[Math.floor(i / PATHS.length) % METRICS.length];
  const value =
    metric === "cls"
      ? copycat.int(`${s}-v`, { min: 0, max: 200 }) / 1000
      : copycat.int(`${s}-v`, { min: lo, max: hi });
  const ingestedAt = now - copycat.int(`${s}-t`, { min: 60_000, max: 3 * 3_600_000 });
  const envelope: Record<string, unknown> = {
    name: "web_vitals",
    kind: "event",
    category: "performance",
    source: "own",
    severity: "info",
    occurred_at: ingestedAt,
    context: { pathname, current_url: `https://jdetle.com${pathname}` },
    attributes: { "web_vitals.metric": metric, "web_vitals.rating": "good" },
    measurements: { [metric]: value },
  };
  return {
    tenant_id: "rust-blog",
    signal_id: copycat.uuid(`${s}-sid`),
    kind: "event",
    ingested_at_ms: ingestedAt,
    category: "performance",
    source: "own",
    severity: "info",
    name: "web_vitals",
    distinct_id: "",
    envelope,
  };
}

/** One uptime.check sample per the synthetics contract — `_platform` tenant,
   measurements.{ok, latency_ms, status_code}. Drives the /alerts UptimePanel
   via the metrics-aggregate mock. */
function oneUptimeCheck(i: number, now: number): Envelope {
  const s = `uptime-${i}`;
  const CHECKS = ["jdetle-com", "s10-ingest", "s10-query"];
  const check = CHECKS[i % CHECKS.length];
  // Samples every ~5 min over the last 3 hours; one deterministic failure.
  const ingestedAt = now - Math.floor(i / CHECKS.length) * 5 * 60_000;
  const ok = !(check === "s10-query" && i === 2);
  const latency = 40 + copycat.int(`${s}-lat`, { min: 0, max: 180 });
  const envelope: Record<string, unknown> = {
    name: "uptime.check",
    kind: "event",
    category: "system",
    source: "own",
    severity: "info",
    occurred_at: ingestedAt,
    attributes: { check, url: `https://${check}.example/health` },
    measurements: {
      ok: ok ? 1 : 0,
      latency_ms: ok ? latency : 0,
      status_code: ok ? 200 : 0,
    },
  };
  return {
    tenant_id: "_platform",
    signal_id: copycat.uuid(`${s}-sid`),
    kind: "event",
    ingested_at_ms: ingestedAt,
    category: "system",
    source: "own",
    severity: "info",
    name: "uptime.check",
    distinct_id: "",
    envelope,
  };
}

export const FLAGSHIP_TRACE_ID = copycat.uuid("flagship-trace");

/** The request that raised the flagship bug, as /v1/trace nodes: the checkout
   page loads the cart, gets no row, and fails computing the total. */
export function flagshipTrace(now: number) {
  const t0 = now - 90_000 - 61;
  const span = (name: string, id: string, parent: string | null, start: number, ms: number, status = "Ok") => ({
    kind: "span", tenant_id: "rust-blog", service: "rust-blog-web", name, span_id: id,
    parent_span_id: parent, start_time: t0 + start, end_time: t0 + start + ms, status, ingested_at_ms: now - 88_000,
  });
  return [
    span("GET /checkout", "checkout-root", null, 0, 61, "Error"),
    span("loadCart", "checkout-cart", "checkout-root", 4, 38),
    span("SELECT carts WHERE session_id = $1", "checkout-sql", "checkout-cart", 9, 21),
    span("computeOrderTotal", "checkout-total", "checkout-root", 44, 2, "Error"),
  ];
}

/** A rich bug envelope guaranteed to be the newest bug (so /bug renders it). */
function flagshipBug(now: number): Envelope {
  const occurredAt = now - 90_000; // 90s ago → newest bug
  const route = "/checkout";
  const envelope: Record<string, unknown> = {
    name: "TypeError: cannot read properties of undefined (reading 'total')",
    kind: "bug",
    resource: { environment: "production" },
    category: "error",
    source: "own",
    severity: "fatal",
    route,
    occurred_at: occurredAt,
    identity: { distinct_id: copycat.uuid("flagship-distinct") },
    context: { release: "rust-blog@2026.05.3", route, browser: "Chrome 142 / macOS" },
    trace_context: { trace_id: FLAGSHIP_TRACE_ID, span_id: copycat.uuid("flagship-span") },
    attributes: {
      message: "cannot read properties of undefined (reading 'total')",
      handled: false,
      fingerprint: "checkout-total-undefined",
      release: "rust-blog@2026.05.3",
      route,
      count_24h: 37,
      users_affected: 12,
      correlated_via: "trace_id",
      exception: {
        type: "TypeError",
        message: "cannot read properties of undefined (reading 'total')",
        stack: [
          {
            fn: "computeOrderTotal",
            file: "app/checkout/total.ts",
            line: 42,
            col: 18,
            app: true,
            ctx: [
              { ln: 40, code: "  const cart = await loadCart(userId);" },
              { ln: 41, code: "  // cart can be null on a cold session" },
              { ln: 42, code: "  return cart.total + cart.shipping;", hot: true },
              { ln: 43, code: "}" },
            ],
          },
          { fn: "CheckoutPage", file: "app/checkout/page.tsx", line: 18, col: 9, app: true },
          { fn: "renderWithHooks", file: "node_modules/react-dom/cjs/react-dom.js", line: 15012, col: 18, app: false },
        ],
      },
      breadcrumbs: [
        { kind: "page", category: "navigation", name: "/cart", rel: "-8s" },
        { kind: "event", category: "product", name: "add_to_cart", rel: "-6s", attrs: { sku: "RUST-TEE-01", qty: 2 } },
        { kind: "page", category: "navigation", name: "/checkout", rel: "-2s" },
        { kind: "bug", category: "error", name: "TypeError", rel: "0s", isBug: true },
      ],
      dom: {
        node_count: 6,
        truncated: false,
        root: {
          tag: "main",
          id: "checkout",
          classes: ["page"],
          children: [
            { tag: "form", id: "pay", classes: ["card"], children: [
              { tag: "button", classes: ["btn", "primary"], crash: true },
            ] },
            { tag: "aside", classes: ["summary"], truncated: true },
          ],
        },
      },
      logs: [
        { t: "-2.1s", lvl: "info", c: "checkout", m: "loading cart for session" },
        { t: "-0.3s", lvl: "warn", c: "checkout", m: "cart total missing, falling back" },
        { t: "0s", lvl: "error", c: "checkout", m: "uncaught TypeError in computeOrderTotal" },
        { t: "0s", lvl: "info", c: "auth", m: "user email <scrubbed>", scrub: true },
      ],
    },
    measurements: { ttfb_ms: 120, lcp_ms: 2400 },
    span: { status: "error" },
  };
  return {
    tenant_id: "rust-blog",
    signal_id: copycat.uuid("flagship-bug-sid"),
    kind: "bug",
    ingested_at_ms: now - 88_000,
    category: "error",
    source: "own",
    severity: "fatal",
    name: envelope.name as string,
    distinct_id: (envelope.identity as { distinct_id: string }).distinct_id,
    envelope,
  };
}

/** One made-up cloud bill, over its ceiling, the way `guardian-cloud push` sends it. */
function cloudSnapshot(now: number): Envelope {
  const at = now - HOUR;
  const app = (name: string, monthly: number, before: number, cpu: number) =>
    ({ name, kind: "microsoft.app/containerapps", account: "shop", monthly, before, size: { cpu, gib: cpu * 2, min: 1, max: 2 } });
  const body = {
    at: new Date(at).toISOString(), paceDays: ["2026-12-20", "2026-12-23"], currency: "USD", complete: true,
    budget: 100, runRate: 312.4, monthToDate: 240.1,
    findings: [
      { id: "over:all", severity: "critical", title: "The bill runs at $312 a month against a ceiling of $100", monthly: 212.4, resource: "all accounts", fix: "Start with the largest finding below." },
      { id: "sample:pull-orders", severity: "critical", title: "job pull-orders runs Microsoft's sample image, not your code", monthly: 22.4, resource: "pull-orders", fix: "Deploy the real image or delete the job." },
      { id: "idle:old-admin", severity: "warning", title: "old-admin is always on and had no requests in 7 days", monthly: 39.4, resource: "old-admin", fix: "az containerapp update -g rg -n old-admin --min-replicas 0" },
    ],
    resources: [app("storefront", 157.8, 78.9, 2), app("old-admin", 39.4, 39.4, 0.5),
      { name: "pull-orders", kind: "microsoft.app/jobs", account: "shop", monthly: 22.4, before: 22.4, size: null }],
  };
  return {
    tenant_id: "rust-blog", signal_id: "01KDCLOUDSNAPSHOT000000000", kind: "event", ingested_at_ms: at,
    category: "system", source: "own", severity: "info", name: "cloud.snapshot", distinct_id: "",
    envelope: { schema_version: "s10/2", kind: "event", name: "cloud.snapshot", body },
  };
}

export function buildCorpus(now: number = Date.now(), count = 260): Corpus {
  const envelopes: Envelope[] = [];
  for (let i = 0; i < count; i++) envelopes.push(oneEnvelope(i, now));
  envelopes.push(flagshipBug(now));
  envelopes.push(cloudSnapshot(now));
  for (let i = 0; i < 60; i++) envelopes.push(oneHttpSpan(i, now));
  for (let i = 0; i < 36; i++) envelopes.push(oneUptimeCheck(i, now));
  for (let i = 0; i < 48; i++) envelopes.push(oneWebVital(i, now));

  // Two minutes of Guardian readings plus one legacy sample without durations.
  for (const [i, machine] of ["studio", "studio", "legacy"].entries()) {
    const name = "guardian.cpu_percent";
    envelopes.push({
      tenant_id: "rust-blog", name, kind: "metric", signal_id: copycat.uuid("guardian-" + i),
      ingested_at_ms: now - (i + 1) * 60_000,
      category: "system", source: "own", severity: "info", distinct_id: "",
      envelope: {
        name, kind: "metric", attributes: { machine },
        measurements: machine === "legacy" ? { value: 50 } : {
          value: i ? 80 : 20, observed_s: 60, idle_s: i ? 0 : 30, critical_s: i ? 12 : 0,
        },
      },
    });
  }

  const REASONS = ["consent_denied", "quota_exceeded", "cardinality_cap"];
  const rejections: Rejection[] = Array.from({ length: 18 }, (_, i) => {
    const s = `rej-${i}`;
    return {
      tenant_id: copycat.oneOf(`${s}-t`, [...TENANTS]),
      kind: copycat.oneOf(`${s}-k`, [...KINDS] as string[]),
      name: copycat.oneOf(`${s}-n`, EVENT_NAMES),
      reason: copycat.oneOf(`${s}-r`, REASONS),
      signal_id: copycat.uuid(`${s}-sid`),
      distinct_combos: copycat.int(`${s}-dc`, { min: 1, max: 12_000 }),
      attribute_keys: copycat.oneOf(`${s}-ak`, ["email,ip", "user_id", "path,referrer", "—"]),
      rejected_at_ms: now - copycat.int(`${s}-age`, { min: HOUR, max: 7 * DAY }),
    };
  });

  const RULES = ["email", "ip_address", "auth_token", "credit_card", "phone"];
  const scrubEvents: ScrubEvent[] = Array.from({ length: 14 }, (_, i) => {
    const s = `scrub-${i}`;
    return {
      tenant_id: copycat.oneOf(`${s}-t`, [...TENANTS]),
      kind: copycat.oneOf(`${s}-k`, ["log", "event", "bug", "page"]),
      signal_id: copycat.uuid(`${s}-sid`),
      rule_label: copycat.oneOf(`${s}-rl`, RULES),
      hits: copycat.int(`${s}-h`, { min: 1, max: 40 }),
      occurred_at_ms: now - copycat.int(`${s}-age`, { min: HOUR, max: 5 * DAY }),
    };
  });

  return { envelopes, rejections, scrubEvents };
}
