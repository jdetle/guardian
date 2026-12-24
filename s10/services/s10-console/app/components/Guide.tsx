/* ============================================================================
   s10 Console — the guide. It uses the space an empty screen leaves to say
   what to do next: which data arrives, what each kind opens up, and one
   command that starts the missing ones.
   ============================================================================ */
import Link from "next/link";

import { CopyCommand } from "@/app/components/CopyCommand";
import { EmptyState } from "@/app/components/charts";
import { nf, tenantName, windowLabel, type ScreenScope } from "@/lib/enums";
import { s10PublicIngestUrl } from "@/lib/env";
import { FEEDS, exampleCommand, feed, type Feed, type FeedId } from "@/lib/firstSignals";
import { aggregateEnvelopes, listTenants } from "@/lib/s10";

function href(s: ScreenScope, path: string, extra: Record<string, string> = {}) {
  const [route, hash] = path.split("#");
  const query = new URLSearchParams({
    role: s.role,
    tenant: s.tenant,
    win: s.win,
    ...(s.includeSelf ? { self: "1" } : {}),
    ...extra,
  });
  return `${route}?${query}${hash ? `#${hash}` : ""}`;
}

/** Signals per feed in this window. `null` means the count failed. */
async function received(s: ScreenScope): Promise<Map<FeedId, number | null>> {
  const range = { fromMs: s.fromMs, toMs: s.toMs };
  const counts = await Promise.all(
    FEEDS.map((f) =>
      aggregateEnvelopes({ ...range, ...f.match, limit: 1 }, "kind", s)
        .then((groups) => groups.reduce((sum, g) => sum + g.count, 0))
        .catch(() => null),
    ),
  );
  return new Map(FEEDS.map((f, i) => [f.id, counts[i]]));
}

function KeyStep() {
  return (
    <div className="guide-key">
      <p>
        <b>First, put your write key in your shell.</b> On a local install it is{" "}
        <code>LOCAL_WRITE_KEY</code>{" "}
        in S10&rsquo;s env file. On a server it is the part after the
        colon in <code>SINGULARITY_INGEST_KEYS</code>. The name before the colon becomes the app&rsquo;s
        name here.
      </p>
      <CopyCommand
        command={
          'export S10_KEY="paste-your-write-key"' +
          (s10PublicIngestUrl() ? "" : '\nexport S10_INGEST_URL="https://your-ingest-address"')
        }
      />
    </div>
  );
}

function FeedCard({ f, count, scope }: { f: Feed; count: number | null; scope: ScreenScope }) {
  const on = !!count;
  return (
    <li className={"panel guide-card" + (on ? " on" : "")} id={`feed-${f.id}`}>
      <div className="guide-head">
        <h3>{f.label}</h3>
        <span className={on ? "guide-on" : "muted"}>
          {count == null ? "Count unavailable" : on ? `${nf(count)} received` : "None yet"}
        </span>
      </div>
      <p>{f.answers}</p>
      {on ? (
        <div className="guide-links">
          {f.screens.map((x) => (
            <Link key={x.href} href={href(scope, x.href)}>
              Open {x.label} →
            </Link>
          ))}
        </div>
      ) : (
        <details>
          <summary>Send an example</summary>
          <CopyCommand command={exampleCommand(f, s10PublicIngestUrl())} />
          <p>
            <b>For your real app:</b> {f.real}
          </p>
        </details>
      )}
    </li>
  );
}

/** What arrives, what is missing, and how to start it. */
export async function FeedGuide({ scope: s, first = false }: { scope: ScreenScope; first?: boolean }) {
  const counts = await received(s);
  const missing = FEEDS.filter((f) => counts.get(f.id) === 0).length;
  const cards = [...FEEDS].sort((a, b) => Number(!!counts.get(b.id)) - Number(!!counts.get(a.id)));
  return (
    <section className="guide" id="guide">
      <h2>
        {first
          ? "Start here: send S10 something to look at"
          : missing
            ? "Get more from S10"
            : "What you can ask S10"}
      </h2>
      <p className="page-lede">
        {missing
          ? `${missing} of ${FEEDS.length} kinds of data have not arrived in the last ${windowLabel(s.win)}. Each one opens up different screens. Start with the question you most want answered.`
          : `All ${FEEDS.length} kinds of data are arriving. Pick the question you want answered.`}
      </p>
      {missing ? <KeyStep /> : null}
      <ul className="guide-grid">
        {cards.map((f) => (
          <FeedCard key={f.id} f={f} count={counts.get(f.id) ?? null} scope={s} />
        ))}
      </ul>
      {missing ? (
        <p className="site-note">
          After you send one, reload this page: it shows here within a few seconds. If it does not,{" "}
          <Link href={href(s, "/admin")}>check what S10 refused and why →</Link>
        </p>
      ) : null}
    </section>
  );
}

/** Some screens read one app at a time. Offer the apps instead of a dead end. */
export async function PickApp({ scope: s, path, title }: { scope: ScreenScope; path: string; title: string }) {
  const tenants = await listTenants(s).catch(() => null);
  const apps = tenants?.filter((t) => !t.tenant_id.startsWith("_")).sort((a, b) => b.count - a.count);
  return (
    <div className="panel panel-pad">
      <EmptyState
        glyph="filter"
        title={title}
        hint={
          apps?.length
            ? "This screen reads one app at a time."
            : apps
              ? "No app has sent anything yet."
              : "Could not list your apps. Choose one in the top bar."
        }
        action={
          apps?.length ? (
            <div className="guide-apps">
              {apps.slice(0, 12).map((t) => (
                <Link key={t.tenant_id} className="ctl" href={href({ ...s, tenant: t.tenant_id }, path)}>
                  {tenantName(t.tenant_id)}
                </Link>
              ))}
              {apps.length > 12 ? <span className="muted">More in the top bar</span> : null}
            </div>
          ) : apps ? (
            <Link href={href({ ...s, tenant: "all" }, "/#guide")}>Connect your first app →</Link>
          ) : undefined
        }
      />
    </div>
  );
}

/** Under an empty screen: what it answers, and how to fill it. */
export function StartFeed({ id }: { id: FeedId }) {
  const f = feed(id);
  return (
    <div className="guide-start">
      <p>
        <b>What this answers:</b> {f.answers}
      </p>
      <p>
        <b>To fill it:</b> {f.real}
      </p>
      <details>
        <summary>Or send an example now</summary>
        <CopyCommand command={exampleCommand(f, s10PublicIngestUrl())} />
        <p>
          Set <code>S10_KEY</code> to your write key first. <Link href="/#guide">Where to find it →</Link>
        </p>
      </details>
    </div>
  );
}
