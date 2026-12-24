import { readFile } from "node:fs/promises";
import { join } from "node:path";
import { marked } from "marked";
import { DAY, status } from "@/lib/coverage";
import { PageHead } from "@/app/components/PageHead";
import { PickSite } from "@/app/components/PickSite";
import { resolveScope, tenantName } from "@/lib/enums";
import { signalCoverage } from "@/lib/s10";

export const dynamic = "force-dynamic";

export default async function RoadmapPage({ searchParams }: {
  searchParams: Promise<Record<string, string | string[] | undefined>>;
}) {
  const scope = resolveScope(await searchParams);
  const until = Math.floor(Date.now() / DAY) * DAY;
  const md = await readFile(join(process.cwd(), "content", "roadmap.md"), "utf8");
  const html = await marked.parse(md);
  const rows = scope.tenant === "all" ? [] : await Promise.all(
    ["page", "event", "span", "bug", "eval"].map(async kind => {
      const [current, previous] = await Promise.all([until, until - DAY].map(end =>
        signalCoverage(scope, kind, end).catch(() => undefined)));
      return { kind, current, previous };
    }),
  );
  return <div className="page fade-in">
    <PageHead title="Coverage">
      Which kinds of signal {rows.length ? `${tenantName(scope.tenant)} sent on ${new Date(until - DAY).toISOString().slice(0, 10)} (UTC)` : "each site sends"}, compared with the day before.
    </PageHead>
    {rows.length ? null : <PickSite title="Which site?" hint="Coverage is checked one site at a time." />}
    <article className="prose">
      {!rows.length ? null : <>
        <table><thead><tr><th>Signal</th><th>Previous day</th><th>Last complete day</th></tr></thead>
          <tbody>{rows.map(({ kind, current, previous }) =>
            <tr key={kind}><td>{kind}</td><td>{status(previous)}</td><td>{status(current, previous)}</td></tr>)}</tbody>
        </table>
        <p>Receiving means at least ten signals. Low volume can be normal, particularly for bugs.
          Missing or partial query results appear as unavailable. Signal volume does not measure unique visitors.</p>
      </>}
      <div dangerouslySetInnerHTML={{ __html: html }} />
    </article>
  </div>;
}
