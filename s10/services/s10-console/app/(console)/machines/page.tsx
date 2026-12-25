import { PageHead } from "@/app/components/PageHead";
import { PickSite } from "@/app/components/PickSite";
import { DataTable, EmptyState } from "@/app/components/charts";
import { resolveScope, tenantName, windowLabel } from "@/lib/enums";
import { fetchMetricsAggregate } from "@/lib/s10";
import { machines } from "@/lib/machines";

type SearchParams = Promise<Record<string, string | string[] | undefined>>;
const percent = (value: number) => (value * 100).toFixed(1) + "%";

export default async function MachinesPage({ searchParams }: { searchParams: SearchParams }) {
  const sp = await resolveScope(await searchParams);
  const selected = sp.tenant && sp.tenant !== "all";
  const read = (field: string) => fetchMetricsAggregate({
    name: "guardian.cpu_percent", kind: "metric", value: "measurements." + field,
    groupBy: "attributes.machine", fromMs: sp.fromMs, toMs: sp.toMs, limit: 1000,
  }, { role: sp.role, tenant: sp.tenant, includeSelf: sp.includeSelf });
  const data = selected ? await Promise.all(["value", "observed_s", "idle_s", "critical_s"].map(read)).catch(() => null) : null;
  const rows = data ? machines(data[0], data[1], data[2], data[3]) : [];
  return <div className="page fade-in">
    <PageHead title="Machines" how={<>Guardian counts idle time when pressure is clear and CPU is below the configured threshold. Critical time uses the local pressure classifier. Percentages use observed seconds only.</>}>
      {selected ? `Guardian on ${tenantName(sp.tenant)}, last ${windowLabel(sp.win)}` : "Find machines with room for work and those under pressure."}
    </PageHead>
    {!selected ? <PickSite title="Choose a site" hint="Machines are grouped by alias within one site." /> :
      !data ? <p role="alert">Machine readings are unavailable. Try again or check your site access.</p> :
      <section className="panel panel-pad">
        {rows.length ? <>
          <h2>Time under pressure</h2>
          <p>Critical time first. Check the observed time before moving work. Missing samples do not count as idle.</p>
          <div style={{overflowX:"auto"}}><DataTable data={{
            cols: ["machine", "critical", "idle", "mean CPU", "observed"],
            rows: rows.map(({ name, cpu, pressure: p }) => [name, p ? percent(p.critical) : "—",
              p ? percent(p.idle) : "—", cpu.toFixed(1) + "%", p ? (p.seconds / 60).toFixed(1) + " min" : "—"]),
          }} /></div>
          {rows.some(r => !r.pressure) && <p>Some samples lack timing data. Check the Guardian version and time range.</p>}
          {rows.length >= 1000 && <p>Showing up to 1,000 machines.</p>}
        </> : <EmptyState title="No Guardian readings in this window" glyph="empty" />}
        <p className="muted">Reporting is off by default. Give each Mac a distinct alias and use this site’s ingest key. <a href="https://github.com/jdetle/guardian#send-usage-to-s10-s10">Set up Guardian</a></p>
      </section>}
  </div>;
}
