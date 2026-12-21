import { readFile } from "node:fs/promises";
import { join } from "node:path";
import { marked } from "marked";
import { DAY, status } from "@/lib/coverage";
import { resolveScope } from "@/lib/enums";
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
  return <div className="page prose-page fade-in">
    <article className="prose">
      <h1>Signal coverage</h1>
      {!rows.length ? <p>Select one tenant to inspect delivery.</p> : <>
        <p>{scope.tenant} · {new Date(until - DAY).toISOString().slice(0, 10)} UTC compared with the preceding day.</p>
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
