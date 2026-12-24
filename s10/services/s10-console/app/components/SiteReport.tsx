import type { ReactNode } from "react";
import { PageHead } from "@/app/components/PageHead";
import { TrafficQuality } from "./TrafficQuality";
import { excludedPages } from "@/lib/traffic";
import { trackerCoverage, coveragePct, goalRate, points } from "@/lib/journeys";
import Link from "next/link";
import { FeedGuide } from "@/app/components/Guide";
import { Suspense } from "react";
import { nf, relTime, tenantName, windowLabel, type ScreenScope } from "@/lib/enums";
import { jacquardSites, reviewAdvice, reviewLabels, reviewSteps } from "@/lib/jacquard";
import { funnel, breakdown, fetchMetricsAggregate, listTenants } from "@/lib/s10";
import { change, compare, countOf, isAction, prior, report, type Report, type Row } from "@/lib/sites";
import { goalFor } from "@/lib/siteGoals";
import { saveGoal } from "@/app/actions/siteGoal";

function href(s: ScreenScope, path: string, extra: Record<string, string> = {}) {
  return (
    path +
    "?" +
    new URLSearchParams({
      role: s.role,
      tenant: s.tenant,
      win: s.win,
      ...(s.includeSelf ? { self: "1" } : {}),
      ...extra,
    })
  );
}
const fmt = (n?: number) => (n == null ? "—" : nf(n));
/** `worse` is for a count that is bad when it grows, such as errors. */
function Delta({ n, p, worse }: { n?: number; p?: number; worse?: boolean }) {
  if (n == null || p == null) return null;
  return <small className={n === p ? "" : n < p === !worse ? "fall" : "rise"}>{change(n, p)}</small>;
}
function coverage(r: Report) {
  if (r.navigation) return "Navigation only";
  if (!r.pages && excludedPages(r.traffic)) return "Only excluded traffic";
  if (!r.pages && r.excludedTests) return "Only test traffic";
  if (!r.pages) return r.vitals ? "Vitals without pages" : "No pages recorded";
  if (!r.ids) return "Visitor IDs unavailable";
  if (r.identified != null && r.identified < r.pages)
    return fmt(r.identified) + " of " + fmt(r.pages) + " identified";
  if (!r.paths) return "Paths unavailable";
  if (countOf(r.segments, "Unknown")) return fmt(countOf(r.segments, "Unknown")) + " missing paths";
  return r.last ? "Last page " + relTime(r.last) : "Page data received";
}
async function read(s: ScreenScope, detail: boolean) {
  const goal = await goalFor(s.tenant);
  const [now, before] = await Promise.all(
    [s, prior(s)].map((t) => report(t, goal, detail).catch(() => null)),
  );
  return { s, goal, now, before };
}
async function uptime(s: ScreenScope) {
  if (s.role !== "operator") return null;
  return fetchMetricsAggregate(
    {
      name: "uptime.check",
      kind: "event",
      value: "measurements.ok",
      groupBy: "attributes.check",
      fromMs: s.fromMs,
      toMs: s.toMs,
    },
    { ...s, tenant: "_platform" },
  ).catch(() => null);
}
function Status({ s, checks }: { s: ScreenScope; checks: Awaited<ReturnType<typeof uptime>> }) {
  const check = checks?.find(
    (c) => c.key === s.tenant || c.key === tenantName(s.tenant).replaceAll(".", "-"),
  );
  return (
    <Link href={href(s, "/alerts")}>
      {check ? (100 * check.avg).toFixed(2) + "%" : checks ? "No samples" : "Unavailable"}
      {check && (
        <small>
          {nf(Math.round((1 - check.avg) * check.count))} failed of {nf(check.count)}
        </small>
      )}
    </Link>
  );
}
function heading(s: ScreenScope) {
  return (
    <PageHead
      title={s.tenant === "all" ? "Your sites" : tenantName(s.tenant)}
      how={<>One person can have more than one visitor ID, for example on a second device, and some IDs belong to automation.</>}
    >
      The last {windowLabel(s.win)}, compared with the {windowLabel(s.win)} before.
    </PageHead>
  );
}
export function SiteReport({ scope: s, sort, first, last }: { scope: ScreenScope; sort?: string; first?: ReactNode; last?: ReactNode }) {
  const wait = (text: string) => (
    <div className="panel panel-pad muted" role="status">{text}</div>
  );
  const key = [s.tenant, s.win, s.role, sort].join("/");
  // The report waits inside the boundary of what stands above it. So nothing
  // that a person can already see moves down when either one arrives.
  return (
    <section className="sites">
      {heading(s)}
      <Suspense key={key} fallback={wait(first ? "Looking for what needs you…" : "Comparing with the period before…")}>
        {first}
        <Suspense fallback={wait("Comparing traffic, goals and site health…")}>
          {s.tenant === "all" ? <Portfolio scope={s} sort={sort} /> : <Detail scope={s} />}
          {last}
        </Suspense>
      </Suspense>
    </section>
  );
}
async function Portfolio({ scope: s, sort }: { scope: ScreenScope; sort?: string }) {
  if (s.role !== "operator") return <p>Select one site to view its report.</p>;
  const [tenants, checks] = await Promise.all([listTenants(s).catch(() => null), uptime(s)]);
  if (!tenants) return <p role="alert">Site list unavailable. Retry or select a site.</p>;
  const sites = tenants.filter((t) => !t.tenant_id.startsWith("_") && t.tenant_id !== "s10-console");
  if (!sites.length) return <FeedGuide scope={s} first />;
  const rows: Awaited<ReturnType<typeof read>>[] = [];
  for (let i = 0; i < sites.length; i += 2) {
    rows.push(
      ...(await Promise.all(sites.slice(i, i + 2).map((t) => read({ ...s, tenant: t.tenant_id }, false)))),
    );
  }
  const diff = (r: (typeof rows)[number]) =>
    r.now?.segments &&
    r.before?.segments &&
    !r.now.incomplete &&
    !r.before.incomplete &&
    !!r.now.navigation === !!r.before.navigation
      ? countOf(r.now.segments, "Content") - countOf(r.before.segments, "Content")
      : Infinity;
  rows.sort((a, b) =>
    sort === "declines" ? diff(a) - diff(b) : (b.now?.pages ?? -1) - (a.now?.pages ?? -1),
  );
  const down = rows.filter((r) => diff(r) < 0).sort((a, b) => diff(a) - diff(b))[0];
  const gaps = rows.filter(({ now }) => !now?.sessions || !now.ids || (now.currentIdentified ?? now.identified) !== (now.currentPages ?? now.pages)).length;
  const swing = rows
    .flatMap(({ s, now, before, goal }) => {
      const a = goalRate(now),
        b = goalRate(before);
      return goal && a != null && b != null && a !== b ? [{ s, goal, a, b }] : [];
    })
    .sort((x, y) => Math.abs(y.a - y.b) - Math.abs(x.a - x.b))[0];
  // With no page view anywhere, the three comparisons are all blank. Say what to do instead.
  const quiet = rows.every((r) => r.now && !r.now.pages);
  return (
    <>
      {quiet ? <FeedGuide scope={s} /> : (
      <div className="site-summary">
        <div>
          <small>Sites</small>
          <strong>{rows.length}</strong>
          {gaps} with limited audience data
        </div>
        <div>
          <small>Largest content decline</small>
          {down ? (
            <Link href={href(down.s, "/analytics")}>
              <strong>{tenantName(down.s.tenant)}</strong>
              {nf(-diff(down))} fewer records →
            </Link>
          ) : (
            <strong>None measured</strong>
          )}
        </div>
        <div>
          <small>Largest goal rate change</small>
          {swing ? (
            <Link href={href(swing.s, "/analytics") + "#goal"}>
              <strong>{points(swing.a, swing.b)}</strong>
              {tenantName(swing.s.tenant)} · {swing.goal} →
            </Link>
          ) : (
            <strong>No measurable change</strong>
          )}
        </div>
      </div>
      )}
      <div className="panel">
        <div className="panel-head">
          <span className="panel-title">Site performance</span>
          <div className="spacer" />
          <Link href={href(s, "/", { sort: sort === "declines" ? "volume" : "declines" })}>
            {sort === "declines" ? "Sort by volume" : "Content declines first"} ↓
          </Link>
        </div>
        <div className="site-scroll portfolio">
          <table className="tbl">
            <thead>
              <tr>
                {[
                  "Site",
                  "Pages",
                  "Content",
                  "Automation¹",
                  "Visitor IDs",
                  "ID coverage",
                  "Sessions",
                  "Goal events",
                  "Goal rate",
                ].map((k) => (
                  <th key={k}>{k}</th>
                ))}
              </tr>
            </thead>
            <tbody>
              {rows.map(({ s, now: n, before: b, goal }) => {
                const rate = goal ? goalRate(n) : undefined;
                const comparable = n && b && !!n.navigation === !!b.navigation;
                return (
                  <tr key={s.tenant}>
                    <td>
                      <Link href={href(s, "/analytics")}>
                        <b>{tenantName(s.tenant)} →</b>
                      </Link>
                      <small>{n ? coverage(n) : "Report unavailable"}</small>
                    </td>
                    {n ? (
                      <>
                        <td>
                          {fmt(n.pages)} {n.navigation ? "nav" : ""}
                          <Delta n={n.pages} p={comparable ? b.pages : undefined} />
                        </td>
                        <td>
                          {n.segments ? fmt(countOf(n.segments, "Content")) : "—"}
                          {n.segments && b?.segments && comparable && !n.incomplete && !b.incomplete && (
                            <Delta n={countOf(n.segments, "Content")} p={countOf(b.segments, "Content")} />
                          )}
                        </td>
                        <td>
                          <Link href={href(s, "/analytics") + "#traffic"}>
                            {n.traffic === undefined ? "—" : fmt(excludedPages(n.traffic))}
                            {!!n.traffic?.suspected && <small>{fmt(n.traffic.suspected.pages)} suspected</small>}
                          </Link>
                        </td>
                        <td>
                          {fmt(n.ids)}
                          {n.traffic && <small><Link href={href(s, "/analytics") + "#traffic"}>{fmt(n.traffic.likely?.ids ?? 0)} likely human</Link></small>}
                          <Delta n={n.ids || undefined} p={comparable ? b.ids || undefined : undefined} />
                        </td>
                        <td>{coveragePct(n)}
                          {trackerCoverage(n) && <small>{trackerCoverage(n)}</small>}
                        </td>
                        <td>
                          <Link href={href(s, "/analytics") + "#sessions"}>
                            {fmt(n.sessions)}
                          </Link>
                          <Delta
                            n={n.sessions || undefined}
                            p={comparable ? b.sessions || undefined : undefined}
                          />
                        </td>
                        <td>
                          <Link href={href(s, "/analytics") + "#goal"}>
                            {goal ? fmt(n.goals) : "Choose goal"}
                          </Link>
                          <small>{goal}</small>
                          {goal && <Delta n={n.goals} p={b?.goals} />}
                        </td>
                        <td>
                          {rate == null ? (
                            "—"
                          ) : (
                            <Link href={href(s, "/analytics") + "#sessions"}>
                              {(100 * rate).toFixed(1)}%<small>{points(rate, goalRate(b))}</small>
                            </Link>
                          )}
                        </td>
                      </>
                    ) : (
                      <td colSpan={8}>Couldn’t load this site</td>
                    )}
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      </div>
      <p className="site-note">
        ¹ Excluded bot and automation pages, including suspected activity. Open a count for details.
        Page and visitor totals include likely human and unknown visits. Tests and repeat deliveries are excluded.
        ID coverage is the share of pages with a visitor ID. New views use the current tracker within this window. Goal rate is the share of recorded sessions
        with a later goal. Changes are in percentage points. A dash means unavailable. Content excludes
        recognized verification, crawler, automation and unknown paths.
      </p>
      <details className="panel panel-pad">
        <summary>Site health · errors and uptime</summary>
        <div className="site-scroll">
          <table className="tbl">
            <thead>
              <tr>
                <th>Site</th>
                <th>Errors excluding probes</th>
                <th>Affected IDs</th>
                <th>Uptime</th>
              </tr>
            </thead>
            <tbody>
              {rows.map(({ s, now, before }) => (
                <tr key={s.tenant}>
                  <td>
                    <Link href={href(s, "/analytics")}>{tenantName(s.tenant)}</Link>
                  </td>
                  <td>
                    <Link href={href(s, "/bug")}>{fmt(now?.issues)}</Link>
                    <Delta worse n={now?.issues} p={before?.issues} />
                  </td>
                  <td>{fmt(now?.issues ? now.affected || undefined : now?.affected)}</td>
                  <td>
                    <Status s={s} checks={checks} />
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </details>
      <p className="site-note">
        <Link href={href(s, "/tenants")}>Infrastructure and Console telemetry →</Link>
      </p>
      {quiet ? null : <FeedGuide scope={s} />}
    </>
  );
}
function Breakdown({
  title,
  a,
  b,
  goal,
  id,
  link,
  limited,
}: {
  limited?: boolean;
  link?: (key: string) => string;
  title: string;
  a?: Row[];
  b?: Row[];
  goal?: string;
  id?: string;
}) {
  if (!a?.length && !b?.length) return null;
  const partial = !!limited || (a?.length ?? 0) >= 100 || (b?.length ?? 0) >= 100 || !a || !b;
  const rows = compare(a ?? [], b ?? [], partial);
  return (
    <div className="panel" id={id}>
      <div className="panel-head">
        <span className="panel-title">{title}</span>
      </div>
      <div className="site-scroll">
        <table className="tbl">
          <thead>
            <tr>
              <th>By change</th>
              <th>Now</th>
              <th>Prior</th>
              <th>Change</th>
              {goal && <th>Reached goal</th>}
            </tr>
          </thead>
          <tbody>
            {rows.map((r) => (
              <tr key={r.key}>
                <td>
                  {link && r.key !== "(unknown)" ? (
                    <Link prefetch={false} href={link(r.key)}>
                      {r.key}
                    </Link>
                  ) : (
                    r.key
                  )}
                </td>
                <td>{fmt(r.count)}</td>
                <td>{fmt(r.prior)}</td>
                <td>
                  {r.delta == null ? "—" : (r.delta > 0 ? "+" : "") + nf(r.delta)}
                  <Delta n={r.count} p={r.prior} />
                </td>
                {goal && (
                  <td>
                    {r.goals != null && r.count
                      ? nf(r.goals) + " · " + Math.round((100 * r.goals) / r.count) + "%"
                      : "—"}
                  </td>
                )}
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      {partial && <p className="site-note">Limited comparison. Missing values are unknown.</p>}
    </div>
  );
}
function Trend({ s, n, b }: { s: ScreenScope; n: Report; b: Report | null }) {
  if (!n.trend?.length) return null;
  const minute = s.toMs - s.fromMs <= 3600000;
  const step = minute ? 60000 : s.bucket === "day" ? 86400000 : 3600000;
  const start = s.fromMs;
  const bars = Array.from({ length: Math.ceil((s.toMs - start) / step) }, (_, i) => ({
    t: new Date(start + i * step).toISOString().slice(5, 16).replace("T", " "),
    a: countOf(n.trend, String(i)),
    p: countOf(b?.trend ?? undefined, String(i)),
  }));
  const max = Math.max(1, ...bars.flatMap((x) => [x.a, x.p]));
  return (
    <div className="panel panel-pad">
      <b>
        {n.navigation ? "Navigation" : "Page records"} by {minute ? "minute" : s.bucket}
      </b>
      <small>
        Current in green · prior in gray · UTC · peak {nf(max)}
      </small>
      <div className="traffic-bars">
        {bars.map((x) => (
          <span
            key={x.t}
            tabIndex={0}
            title={x.t + " UTC · " + x.a + " current / " + (b?.trend ? x.p : "—") + " prior"}
          >
            {b?.trend && <i style={{ height: (100 * x.p) / max + "%" }} />}
            <i style={{ height: (100 * x.a) / max + "%" }} />
          </span>
        ))}
      </div>
      <div className="row between">
        <small>{bars[0].t}</small>
        <small>{bars.at(-1)?.t}</small>
      </div>
    </div>
  );
}
async function ReviewJourney({ s }: { s: ScreenScope }) {
  const result = await funnel(
    { steps: reviewSteps, windowHours: 24, fromMs: s.fromMs, toMs: s.toMs },
    { tenant: s.tenant, role: s.role, includeSelf: s.includeSelf },
  ).catch(() => null);
  return (
    <section className="panel panel-pad" aria-label="Jacquard review journey">
      <b>Jacquard · Do readers follow the evidence?</b>
      <p>Linked visitor IDs reaching each step in order within 24 hours. Steps can span PRs. Copying a draft says nothing about approval or understanding.</p>
      {result && <ol>{result.steps.map((step, i) => (
        <li key={step.name}><strong>{nf(step.count)}</strong> {reviewLabels[i]}</li>
      ))}</ol>}
      <p>{reviewAdvice(result)}</p>
      <Link href={href(s, "/funnel", { fsteps: reviewSteps.join(","), fwin: "24" })}>Compare with the previous period →</Link>
    </section>
  );
}

async function Detail({ scope: s }: { scope: ScreenScope }) {
  const [{ now: n, before: b, goal }, checks, names] = await Promise.all([
    read(s, true),
    uptime(s),
    breakdown(
      { kind: "event", dim: "name", measure: "uniques", fromMs: s.fromMs, toMs: s.toMs, limit: 100 },
      s,
    ).catch(() => []),
  ]);
  if (!n) return <p role="alert">Site report unavailable. Try a shorter window or check Query health.</p>;
  const same = b && (!b.pages || !n.pages || !!n.navigation === !!b.navigation) ? b : null;
  const content = countOf(n.segments, "Content");
  const priorContent = countOf(same?.segments, "Content");
  const refChange = compare(n.refs ?? [], same?.refs ?? [], !!n.incomplete || !!same?.incomplete).find(
    (r) => r.delta,
  );
  const verify = countOf(n.segments, "Verification");
  const moves = compare(
    n.paths ?? [],
    b?.paths ?? [],
    !!n.incomplete || !!b?.incomplete || (n.paths?.length ?? 0) >= 100 || (b?.paths?.length ?? 0) >= 100,
  );
  const top =
    same && !n.incomplete && !b?.incomplete && n.paths && b?.paths
      ? moves.find((m) => m.delta && m.key !== "(unknown)")
      : null;
  const actions = names.filter((r) => r.count > 0 && isAction(r.key));
  return (
    <>
      <nav className="site-nav">
        {s.role === "operator" && <Link href={href({ ...s, tenant: "all" }, "/")}>← All sites</Link>}
        {n.traffic && <a href="#traffic">Traffic quality</a>}
        {["perf", "alerts", "bug", "signals", "log-signals", "logs", "funnel", "retention"].map((k, i) => (
          <Link
            key={k}
            href={href(
              s,
              "/" + k,
              k === "signals"
                ? {
                    kind: n.navigation ? "event" : "page",
                    ...(n.navigation ? { name: "navigation.viewed" } : {}),
                  }
                : k === "retention" && goal
                  ? { rcohort: goal, rreturn: goal, rgran: "week" }
                  : {},
            )}
          >
            {
              [
                "Performance",
                "Availability",
                "Issues",
                "Page sample",
                "App logs",
                "Azure logs",
                "Funnel",
                "Returning visitors",
              ][i]
            }
          </Link>
        ))}
      </nav>
      {!b && <p role="alert">Prior window unavailable. Changes cannot be calculated.</p>}
      {b && !same && (
        <p>Tracking changed between page and navigation records. Counts are not comparable.</p>
      )}
      {!n.traffic && !!n.excludedTests && (
        <p className="site-note">
          Excluded {fmt(n.excludedTests)} test page {n.excludedTests === 1 ? "view" : "views"}.{" "}
          <Link href={href(s, "/signals", { kind: "page", original: "1" })}>Inspect original signals →</Link>
        </p>
      )}
      {!!n.legacyPages && (
        <p className="site-note">
          Includes {fmt(n.legacyPages)} earlier page views from screen groups. These have no visitor IDs or
          referrers. /auth/* and /(other) group private or unclassified routes.
        </p>
      )}
      <div className="site-summary">
        <div>
          <small>{n.navigation ? "Navigation events" : "Page records"}</small>
          <strong>{fmt(n.pages)}</strong>
          <Delta n={n.pages} p={same?.pages} />
        </div>
        <div>
          <small>Visitor IDs</small>
          <strong>{fmt(n.ids)}</strong>
          {n.traffic && <a href="#traffic">{fmt(n.traffic.likely?.ids ?? 0)} likely human</a>}
          <Delta n={n.ids || undefined} p={same?.ids || undefined} />
        </div>
        <div>
          <small>Sessions</small>
          <strong>{fmt(n.sessions)}</strong>
          <Delta n={n.sessions || undefined} p={same?.sessions || undefined} />
        </div>
        <div>
          <small>{goal || "Goal events"}</small>
          <strong>{fmt(n.goals)}</strong>
          <a href="#goal">{goal ? "Change goal" : "Choose goal"}</a>
          <Delta n={n.goals} p={b?.goals} />
        </div>
        <div>
          <small>Errors excluding probes</small>
          <strong>{fmt(n.issues)}</strong>
          <Delta worse n={n.issues} p={b?.issues} />
        </div>
        <div>
          <small>Uptime</small>
          <Status s={s} checks={checks} />
        </div>
      </div>
      {jacquardSites.includes(s.tenant) && (
        <Suspense fallback={<p role="status">Checking review activity…</p>}>
          <ReviewJourney s={s} />
        </Suspense>
      )}
      <div className="panel panel-pad">
        <b>What changed</b>
        <p id="sessions">
          ID coverage {coveragePct(n)} overall
          {trackerCoverage(n) && <> · Current tracker {trackerCoverage(n)}</>} · {fmt(n.sessions)} sessions
          {goal &&
            (goalRate(n) == null ? (
              " · Goal rate unavailable without session attribution"
            ) : (
              <>
                {" "}
                · {fmt(n.converted)} sessions reached {goal} ({(100 * goalRate(n)!).toFixed(1)}%,{" "}
                {points(goalRate(n), goalRate(same))} vs prior)
              </>
            ))}
        </p>
        {same?.segments && n.segments && !n.incomplete && !same.incomplete && (
          <p>
            Content records moved from <b>{nf(priorContent)}</b> to <b>{nf(content)}</b> (
            {change(content, priorContent)}).
          </p>
        )}
        {top && (
          <p>
            <strong>{top.key}</strong> had {nf(Math.abs(top.delta!))} {top.delta! > 0 ? "more" : "fewer"}{" "}
            records than the previous window. It had the largest measured path change.
          </p>
        )}
        {refChange && same?.refs && n.refs && !n.incomplete && !same.incomplete && (
          <p>
            Largest referrer change · <a href="#refs">{refChange.key}</a> · {fmt(refChange.prior)} →{" "}
            {fmt(refChange.count)} page records.
          </p>
        )}
        {verify > 0 && (
          <p>
            Verification accounted for {nf(verify)} of {nf(n.pages)} records (
            {Math.round((100 * verify) / n.pages)}%).{" "}
            {n.verifyStarts
              ? nf(n.continued ?? 0) +
                " of " +
                nf(n.verifyStarts) +
                " sessions starting there later reached content."
              : "Check verification outcomes before attributing the change to readers."}
          </p>
        )}
        {goal && !!n.identifiedGoals && !!n.ids ? (
          <p>
            <Link href={href(s, "/funnel")}>Explore a page-to-goal funnel →</Link>
          </p>
        ) : null}
        {goal &&
          actions.some((x) => x.key === "site_access_verified") &&
          goal !== "site_access_verified" && (
            <p>
              <Link href={href(s, "/funnel", { fsteps: "site_access_verified," + goal })}>
                Follow verified visitors to {goal} →
              </Link>
            </p>
          )}
        <p>
          {coverage(n)} · {fmt(n.vitals)} web vitals events
          {n.last ? " · " + new Date(n.last).toUTCString() : ""}.
        </p>
        {(n.sources?.length ?? 0) > 1 && (
          <small>
            Multiple sources recorded pages. Check for overlapping capture before interpreting totals as
            visits.
          </small>
        )}
        {n.incomplete && (
          <small>Only the leading values were available. Unmatched records are unclassified.</small>
        )}
      </div>
      {n.traffic && <TrafficQuality data={n.traffic} prior={b?.traffic}
        original={href(s, "/signals", { kind: "page", original: "1" })} />}
      <Trend s={s} n={n} b={same} />
      <div className="site-grid">
        <Breakdown
          limited={!!n.incomplete || !!b?.incomplete}
          title="Traffic mix"
          a={n.segments}
          b={same?.segments}
        />
        <Breakdown
          title="Navigation labels"
          id="labels"
          a={n.labels}
          b={same?.labels}
          link={(screen) => href(s, "/signals", { kind: "event", name: "navigation.viewed", screen })}
        />
        <Breakdown title="Tracking sources" a={n.sources} b={same?.sources} />
        <Breakdown
          title="Page paths"
          id="paths"
          limited={!!n.incomplete || !!b?.incomplete}
          link={
            s.role === "operator" || s.role === "tenant_admin"
              ? (path) =>
                  href(s, "/signals", {
                    kind: n.navigation ? "event" : "page",
                    ...(n.navigation ? { name: "navigation.viewed" } : {}),
                    path,
                  })
              : undefined
          }
          a={n.labels && countOf(n.segments, "Unknown") === n.pages ? undefined : n.paths}
          b={same?.labels && countOf(same.segments, "Unknown") === same.pages ? undefined : same?.paths}
        />
        <Breakdown
          title="Page referrers"
          id="refs"
          limited={!!n.incomplete || !!b?.incomplete}
          link={
            !n.navigation && (s.role === "operator" || s.role === "tenant_admin")
              ? (domain) =>
                  href(s, "/signals", { kind: "page", domain })
              : undefined
          }
          a={n.refs}
          b={same?.refs}
        />
      </div>
      <p className="site-note">
        Content excludes recognized verification, sitemap, robots and unknown paths. Automated traffic can
        remain. Multiple tracking sources can overlap.
      </p>
      <div className="panel panel-pad" id="goal">
        <b id="landing">Site goal</b>
        <form className="site-nav" action={saveGoal.bind(null, s.tenant)}>
          <select aria-label="Goal event" name="goal" defaultValue={goal}>
            <option value="">Site default</option>
            {goal && !actions.some((x) => x.key === goal) && <option value={goal}>{goal}</option>}
            {actions.map((x) => (
              <option key={x.key} value={x.key}>
                {x.key} · {nf(x.count)} IDs
              </option>
            ))}
          </select>
          <button type="submit">Save on this device</button>
          {goal && (
            <Link href={href(s, "/signals", { kind: "event", name: goal })}>Inspect goal events →</Link>
          )}
        </form>
        <small>
          {n.sessions
            ? nf(n.sessions) +
              " recorded sessions. Attribution uses the first eligible page in this window and a later goal in the same session."
            : "Session attribution unavailable."}
        </small>
      </div>
      <div className="site-grid">
        <Breakdown
          title="Landing pages · sessions"
          a={n.landing}
          b={same?.landing}
          goal={goalRate(n) != null ? goal : ""}
        />
        <Breakdown
          title="First referrer · sessions"
          a={n.acquisition}
          b={same?.acquisition}
          goal={goalRate(n) != null ? goal : ""}
        />
      </div>
    </>
  );
}
