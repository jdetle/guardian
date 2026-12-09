import { readFile } from "node:fs/promises";
import { join } from "node:path";

import { marked } from "marked";

export const dynamic = "force-dynamic";

export default async function RoadmapPage() {
  const md = await readFile(join(process.cwd(), "content", "roadmap.md"), "utf8");
  const html = await marked.parse(md);

  return (
    <div className="page prose-page fade-in">
      <article className="prose" dangerouslySetInnerHTML={{ __html: html }} />
    </div>
  );
}
