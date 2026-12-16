/**
 * Growth primitives shared by the browser and server SDKs: the business-vitals
 * taxonomy, marketing attribution, and deterministic experiment assignment.
 *
 * Everything here is pure (no storage, no network, no clock unless passed in)
 * so the browser and the server compute the same answer for the same input.
 *
 * Wire-shape rules these helpers enforce, because ingest depends on them:
 *  - Ingest rejects an event name once it has seen 500 distinct attribute-key
 *    combinations, so every vital carries the SAME attribute keys every time
 *    (empty string when a value is unknown). Do not add optional keys.
 *  - Attribute keys are `[A-Za-z0-9_.]` only, or the query API cannot filter
 *    or group on them.
 *  - Ingest drops context keys it does not know, so attribution that must
 *    survive goes in attributes; only `utm_*` may ride in context.
 */

// ── Vitals taxonomy ───────────────────────────────────────────────────────────

export type VitalStage = "acquisition" | "activation" | "revenue" | "retention" | "referral";

export interface VitalDefinition {
  stage: VitalStage;
  /** Meta Pixel standard event this maps to (ad platforms optimize on these). */
  meta?: string;
  /** GA4 recommended event this maps to. */
  ga4?: string;
}

/**
 * The events a subscription business needs to measure itself. Names are fixed
 * so funnels, retention and dashboards never depend on a call site's spelling.
 */
export const VITALS = {
  // Acquisition: did the campaign bring someone who showed intent?
  "cta.clicked": { stage: "acquisition" },
  "lead.captured": { stage: "acquisition", meta: "Lead", ga4: "generate_lead" },
  // Activation: did they get to the product's first real value?
  "signup.started": { stage: "activation" },
  "signup.completed": { stage: "activation", meta: "CompleteRegistration", ga4: "sign_up" },
  "activation.reached": { stage: "activation" },
  // Revenue
  "checkout.started": { stage: "revenue", meta: "InitiateCheckout", ga4: "begin_checkout" },
  "trial.started": { stage: "revenue", meta: "StartTrial" },
  "subscription.started": { stage: "revenue", meta: "Subscribe" },
  "subscription.changed": { stage: "revenue" },
  "subscription.cancelled": { stage: "revenue" },
  "payment.succeeded": { stage: "revenue", meta: "Purchase", ga4: "purchase" },
  "payment.failed": { stage: "revenue" },
  "refund.issued": { stage: "revenue", ga4: "refund" },
  // Retention: the repeated core action, and what people say.
  "feature.used": { stage: "retention" },
  "feedback.submitted": { stage: "retention" },
  // Referral
  "invite.sent": { stage: "referral" },
  "invite.accepted": { stage: "referral" },
  "share.clicked": { stage: "referral", ga4: "share" },
} as const satisfies Record<string, VitalDefinition>;

export type VitalName = keyof typeof VITALS;

export const EXPERIMENT_EXPOSURE_EVENT = "experiment.exposure";
export const AD_SPEND_METRIC = "ad.spend";

type Scalar = string | number | boolean | null;

export interface VitalProps {
  /** Money in major units (19.99, not 1999). Goes to measurements. */
  value?: number;
  /** ISO 4217 code for `value` and `mrr`. */
  currency?: string;
  /** Monthly recurring revenue this event adds (negative when it removes). */
  mrr?: number;
  quantity?: number;
  /** A rating, e.g. NPS 0-10, for `feedback.submitted`. */
  score?: number;
  plan?: string;
  /** What this instance was: the CTA id, the milestone, the feature, the channel. */
  label?: string;
}

const MEASUREMENT_KEYS = ["value", "mrr", "quantity", "score"] as const;

// ── Attribution ───────────────────────────────────────────────────────────────

/** One marketing touch: how a visit arrived. */
export interface Touch {
  source: string;
  medium: string;
  campaign: string;
  content: string;
  term: string;
  /** Which ad-platform click parameter was present, e.g. "fbclid". */
  click_id_type: string;
  click_id: string;
  landing_path: string;
  referrer_host: string;
  /** Epoch ms of the touch. */
  at: number;
}

export interface Attribution {
  first?: Touch;
  last?: Touch;
}

/** Click parameter → the source/medium to infer when no utm_* says otherwise. */
const CLICK_IDS: Record<string, [source: string, medium: string]> = {
  fbclid: ["facebook", "paid_social"],
  ttclid: ["tiktok", "paid_social"],
  twclid: ["twitter", "paid_social"],
  li_fat_id: ["linkedin", "paid_social"],
  rdt_cid: ["reddit", "paid_social"],
  sccid: ["snapchat", "paid_social"],
  gclid: ["google", "cpc"],
  gbraid: ["google", "cpc"],
  wbraid: ["google", "cpc"],
  msclkid: ["bing", "cpc"],
  igshid: ["instagram", "social"],
};

/** Query parameters that identify one ad click. */
export const CLICK_ID_PARAMS: readonly string[] = Object.keys(CLICK_IDS);

const SEARCH_HOSTS = /(^|\.)(google|bing|duckduckgo|yahoo|ecosia|brave|kagi|baidu|yandex)\./;
const SOCIAL_HOSTS: [RegExp, string][] = [
  [/(^|\.)(facebook\.com|fb\.com|fb\.me)$/, "facebook"],
  [/(^|\.)instagram\.com$/, "instagram"],
  [/(^|\.)(tiktok\.com)$/, "tiktok"],
  [/(^|\.)(twitter\.com|x\.com|t\.co)$/, "twitter"],
  [/(^|\.)(linkedin\.com|lnkd\.in)$/, "linkedin"],
  [/(^|\.)(reddit\.com)$/, "reddit"],
  [/(^|\.)(youtube\.com|youtu\.be)$/, "youtube"],
  [/(^|\.)threads\.(net|com)$/, "threads"],
  [/(^|\.)bsky\.app$/, "bluesky"],
];

const cap = (s: string | null | undefined): string => (s ?? "").trim().slice(0, 200);

function hostOf(url: string): string {
  try {
    return new URL(url).hostname.toLowerCase().replace(/^www\./, "");
  } catch {
    return "";
  }
}

/**
 * Work out the marketing touch for a page load, or `null` for a direct or
 * same-site visit (which must not overwrite an earlier campaign touch).
 *
 * Precedence: explicit `utm_*`, then an ad click id, then an external referrer.
 */
export function parseTouch(input: {
  /** `location.search`, with or without the leading `?`. */
  search: string;
  referrer?: string;
  /** The site's own hostname, so internal navigation is not a referral. */
  host?: string;
  pathname?: string;
  now?: number;
}): Touch | null {
  const params = new URLSearchParams(input.search);
  const utm = (k: string) => cap(params.get(`utm_${k}`));

  let clickType = "";
  let clickId = "";
  for (const key of Object.keys(CLICK_IDS)) {
    const v = cap(params.get(key));
    if (v) {
      clickType = key;
      clickId = v;
      break;
    }
  }

  const ownHost = (input.host ?? "").toLowerCase().replace(/^www\./, "");
  const refHost = hostOf(input.referrer ?? "");
  const external = refHost !== "" && refHost !== ownHost && !refHost.endsWith(`.${ownHost}`);

  let source = utm("source");
  let medium = utm("medium");
  const tagged = Boolean(source || medium || utm("campaign") || clickType);

  if (!tagged && !external) return null;

  if (!source && clickType) source = CLICK_IDS[clickType][0];
  if (!medium && clickType) medium = CLICK_IDS[clickType][1];
  if (!source && external) {
    source = SOCIAL_HOSTS.find(([re]) => re.test(refHost))?.[1] ?? refHost;
  }
  if (!medium && external) {
    medium = SEARCH_HOSTS.test(refHost)
      ? "organic"
      : SOCIAL_HOSTS.some(([re]) => re.test(refHost))
        ? "social"
        : "referral";
  }

  return {
    source: source.toLowerCase(),
    medium: medium.toLowerCase(),
    campaign: utm("campaign"),
    content: utm("content"),
    term: utm("term"),
    click_id_type: clickType,
    click_id: clickId,
    landing_path: cap(input.pathname),
    referrer_host: external ? refHost : "",
    at: input.now ?? Date.now(),
  };
}

/** Fold a new touch into stored attribution: first touch is kept, last is replaced. */
export function recordTouch(stored: Attribution | undefined, touch: Touch | null): Attribution {
  if (!touch) return stored ?? {};
  return { first: stored?.first ?? touch, last: touch };
}

/**
 * The attribution attributes every vital carries. Always the same keys.
 * `includeClickId: false` blanks the ad click id (no marketing consent).
 */
export function attributionAttributes(
  a: Attribution | undefined,
  opts: { includeClickId?: boolean } = {},
): Record<string, string> {
  const first = a?.first;
  const last = a?.last;
  const withClick = opts.includeClickId !== false;
  return {
    ft_source: first?.source ?? "",
    ft_medium: first?.medium ?? "",
    ft_campaign: first?.campaign ?? "",
    lt_source: last?.source ?? "",
    lt_medium: last?.medium ?? "",
    lt_campaign: last?.campaign ?? "",
    lt_content: last?.content ?? "",
    landing_path: first?.landing_path ?? "",
    click_id_type: withClick ? (last?.click_id_type ?? "") : "",
    click_id: withClick ? (last?.click_id ?? "") : "",
  };
}

// ── Experiments ───────────────────────────────────────────────────────────────

/** Variant names, equally weighted, or a map of variant name → relative weight. */
export type Variants = readonly string[] | Readonly<Record<string, number>>;

const KEY_RE = /^[A-Za-z0-9_]{1,64}$/;

/** Is this usable as an experiment key or variant name on the wire? */
export function isExperimentToken(s: string): boolean {
  return KEY_RE.test(s);
}

/** FNV-1a with a murmur3 finalizer: a uniform fraction in [0, 1). */
function unitFraction(text: string): number {
  let h = 0x811c9dc5;
  for (let i = 0; i < text.length; i++) {
    h ^= text.charCodeAt(i);
    h = Math.imul(h, 0x01000193);
  }
  h ^= h >>> 16;
  h = Math.imul(h, 0x85ebca6b);
  h ^= h >>> 13;
  h = Math.imul(h, 0xc2b2ae35);
  h ^= h >>> 16;
  return (h >>> 0) / 0x100000000;
}

function weighted(variants: Variants): [string, number][] {
  const entries: [string, number][] = Array.isArray(variants)
    ? (variants as readonly string[]).map((v) => [v, 1])
    : Object.entries(variants as Record<string, number>);
  return entries.filter(([name, w]) => isExperimentToken(name) && Number.isFinite(w) && w > 0);
}

/**
 * Deterministically pick a variant for a unit (an anonymous id or a user id).
 * The same (experiment, unit, variants) always gives the same variant, in the
 * browser and on the server, with no storage and no network. Each experiment
 * key buckets independently, so two experiments do not correlate.
 *
 * Returns `null` when the key or the variants are unusable; callers should
 * then show their default and record no exposure.
 *
 * Changing the variant list or weights mid-experiment reassigns some units.
 * Start a new experiment key instead.
 */
export function assignVariant(experiment: string, unitId: string, variants: Variants): string | null {
  if (!isExperimentToken(experiment) || !unitId) return null;
  const options = weighted(variants);
  if (options.length === 0) return null;
  const total = options.reduce((sum, [, w]) => sum + w, 0);
  const point = unitFraction(`${experiment}:${unitId}`) * total;
  let acc = 0;
  for (const [name, w] of options) {
    acc += w;
    if (point < acc) return name;
  }
  return options[options.length - 1][0];
}

/**
 * One stable string for "which variants was this unit in", e.g.
 * `"hero=benefit;price=b"` (sorted by key). Vitals carry it as the single
 * `experiments` attribute so conversions can be split by variant without a
 * new attribute key per experiment.
 */
export function experimentsLabel(assignments: Readonly<Record<string, string>>): string {
  return Object.keys(assignments)
    .filter((k) => isExperimentToken(k) && isExperimentToken(assignments[k]))
    .sort()
    .map((k) => `${k}=${assignments[k]}`)
    .join(";")
    .slice(0, 500);
}

/** Parse a forced-variant override: `"hero:benefit,price:b"` → `{hero: "benefit", price: "b"}`. */
export function parseForcedVariants(raw: string | null | undefined): Record<string, string> {
  const out: Record<string, string> = {};
  for (const pair of (raw ?? "").split(",").slice(0, 20)) {
    const [k, v] = pair.split(":");
    if (k && v && isExperimentToken(k) && isExperimentToken(v)) out[k] = v;
  }
  return out;
}

// ── Building the events ───────────────────────────────────────────────────────

export interface VitalEvent {
  name: VitalName;
  category: "product";
  attributes: Record<string, Scalar>;
  measurements?: Record<string, number>;
}

/**
 * Turn a vital and its props into the event to send. Numbers the business
 * sums (`value`, `mrr`, `quantity`, `score`) become measurements; everything
 * else is a fixed set of attributes.
 */
export function buildVital(
  name: VitalName,
  props: VitalProps = {},
  ctx: {
    attribution?: Attribution;
    experiments?: Readonly<Record<string, string>>;
    includeClickId?: boolean;
  } = {},
): VitalEvent {
  const measurements: Record<string, number> = {};
  for (const key of MEASUREMENT_KEYS) {
    const v = props[key];
    if (typeof v === "number" && Number.isFinite(v)) measurements[key] = v;
  }
  return {
    name,
    category: "product",
    attributes: {
      stage: VITALS[name].stage,
      label: cap(props.label),
      plan: cap(props.plan),
      currency: cap(props.currency).toUpperCase(),
      experiments: experimentsLabel(ctx.experiments ?? {}),
      ...attributionAttributes(ctx.attribution, { includeClickId: ctx.includeClickId }),
    },
    ...(Object.keys(measurements).length > 0 ? { measurements } : {}),
  };
}

export interface AdSpend {
  /** Ad platform, matching the `utm_source` your links use (e.g. "facebook"). */
  source: string;
  /** Matching `utm_campaign`. */
  campaign: string;
  /** Matching `utm_content` (the creative), when you report at that grain. */
  content?: string;
  /** The day the spend belongs to, `YYYY-MM-DD`. */
  day: string;
  amount: number;
  currency: string;
  impressions?: number;
  clicks?: number;
}

/**
 * Ad spend as a metric, keyed the same way as the `utm_*` on your links, so
 * cost per lead, CAC and return on ad spend can be computed next to the
 * conversions. Report one row per (source, campaign, content, day).
 */
export function buildAdSpend(s: AdSpend): {
  name: typeof AD_SPEND_METRIC;
  attributes: Record<string, string>;
  measurements: Record<string, number>;
} {
  const measurements: Record<string, number> = {};
  for (const [k, v] of [
    ["amount", s.amount],
    ["impressions", s.impressions],
    ["clicks", s.clicks],
  ] as const) {
    if (typeof v === "number" && Number.isFinite(v)) measurements[k] = v;
  }
  return {
    name: AD_SPEND_METRIC,
    attributes: {
      source: cap(s.source).toLowerCase(),
      campaign: cap(s.campaign),
      content: cap(s.content),
      day: cap(s.day),
      currency: cap(s.currency).toUpperCase(),
    },
    measurements,
  };
}
