import { AskConsole } from "@/app/components/AskConsole";
import { readCorrelation } from "@/lib/correlation";
import { resolveScope } from "@/lib/enums";

export const dynamic = "force-dynamic";

type SearchParams = Promise<Record<string, string | string[] | undefined>>;

export default async function AskPage({ searchParams }: { searchParams: SearchParams }) {
  const raw = await searchParams;
  const sp = await resolveScope(raw);
  const { traceId } = readCorrelation(raw);
  return (
    <AskConsole scope={{ role: sp.role, tenant: sp.tenant }} win={sp.win} traceId={traceId} />
  );
}
