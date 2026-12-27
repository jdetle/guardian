/* What the cloud costs, what is wrong with it, and what to fix first. */
import { DataTable, EmptyState } from "@/app/components/charts";
import { PageHead } from "@/app/components/PageHead";
import { StatTile } from "@/app/components/screen-bits";
import { money, readBill, STALE_MS } from "@/lib/cloud";
import { relTime, resolveScope } from "@/lib/enums";
import { CheaperPlan } from "./CheaperPlan";

export const dynamic = "force-dynamic";

const TONE = { critical: "var(--bad)", warning: "var(--warn)", info: "var(--sev-info)" };
const LABEL = { critical: "Fix now", warning: "Look soon", info: "For later" };

export default async function CostPage({ searchParams }: { searchParams: Promise<Record<string, string | string[] | undefined>> }) {
  const sp = await resolveScope(await searchParams);
  const head = (
    <PageHead title="Cloud cost" how={<>Guardian reads Azure once a day with your own sign-in and sends one <code>cloud.snapshot</code> event. The monthly pace is the average of four recent whole days, because Azure is slow to finish a day.</>}>
      What you pay for hosting, and what to fix first.
    </PageHead>
  );
  if (sp.role !== "operator") return <div className="page fade-in">{head}<p role="alert">Only an operator can read the cloud bill.</p></div>;
  const bill = await readBill();
  if (bill.state !== "read") {
    return (
      <div className="page fade-in">
        {head}
        <EmptyState
          glyph="metric"
          title={bill.state === "none" ? "No cloud bill has arrived yet" : "The cloud bill could not be read"}
          hint={bill.state === "none" ? <>On the Mac that runs Guardian: <code>guardian-cloud budget 100</code>, then <code>guardian-cloud collect</code> and <code>guardian-cloud push</code>.</> : "Reload in a minute."}
        />
      </div>
    );
  }
  const { cloud: c } = bill;
  const over = c.budget !== null && c.runRate !== null && c.runRate > c.budget;
  const show = (n: number | null) => money(n, c.currency);
  return (
    <div className="page fade-in">
      {head}
      <div className="grid cost-stats">
        <StatTile label="Monthly pace" value={show(c.runRate)} accent={over ? "var(--bad)" : undefined}
          sub={<span className="muted">{c.paceDays ? `average of ${c.paceDays[0]} to ${c.paceDays[1]}` : ""}{c.complete ? "" : " · some accounts are missing"}</span>} />
        <StatTile label="Ceiling" value={c.budget === null ? "not set" : show(c.budget)}
          sub={<span className="muted">{over ? `${show(c.runRate! - c.budget!)} a month too much` : c.budget === null ? "guardian-cloud budget 100" : "a month"}</span>} />
        <StatTile label="This month so far" value={show(c.monthToDate)}
          sub={<span className={Date.now() - c.at > STALE_MS ? "" : "muted"}>read {relTime(c.at)}</span>} />
      </div>

      <section className="panel" aria-labelledby="fix-title" style={{ marginBottom: 14 }}>
        <div className="panel-head"><h2 className="panel-title" id="fix-title">Fix first</h2></div>
        {c.findings.length ? (
          <ol className="cost-fix">
            {c.findings.map((f) => (
              <li key={f.id}>
                <span className="chip" style={{ ["--chip-c" as string]: TONE[f.severity] }}><span className="chip-dot" />{LABEL[f.severity]}</span>
                <div>
                  <b>{f.title}</b>
                  <p className="muted">{f.fix}</p>
                </div>
                <span className="mono">{f.monthly === null ? "" : `${show(f.monthly)}/mo`}</span>
              </li>
            ))}
          </ol>
        ) : <p className="panel-pad">Nothing found. The checks cover sample images, failing jobs, idle apps, extra copies, sudden rises and missing budgets.</p>}
      </section>

      <CheaperPlan currency={c.currency} budget={c.budget} />

      <section className="panel" aria-labelledby="where-title">
        <div className="panel-head"><h2 className="panel-title" id="where-title">Where the money goes</h2></div>
        <div style={{ overflowX: "auto" }}>
          <DataTable data={{
            cols: ["resource", "account", "a month", "a week earlier"],
            rows: c.resources.slice(0, 25).map((r) => [r.name, r.account, show(r.monthly), show(r.before)]),
          }} />
        </div>
      </section>
    </div>
  );
}
