"use client";

import { usePathname, useRouter, useSearchParams } from "next/navigation";
import { correlationHref, readCorrelation, withCorrelation } from "@/lib/correlation";
import { Icon } from "./Icon";

export function CorrelationBar() {
  const pathname = usePathname();
  const router = useRouter();
  const sp = useSearchParams();
  const raw: Record<string, string | string[] | undefined> = {};
  sp.forEach((v, k) => {
    raw[k] = v;
  });
  const { traceId, distinctId } = readCorrelation(raw);
  if (!traceId && !distinctId) return null;

  const base = new URLSearchParams(sp.toString());

  function clear() {
    const q = withCorrelation(base, {}, { clear: true });
    router.push(q.toString() ? `${pathname}?${q}` : pathname);
  }

  return (
    <div className="corr-bar" role="region" aria-label="Correlation context">
      <Icon name="link" size={13} />
      <span className="corr-label">Correlated</span>
      {traceId ? (
        <span className="corr-chip" title="trace_id">
          trace <code>{short(traceId)}</code>
        </span>
      ) : null}
      {distinctId ? (
        <span className="corr-chip" title="distinct_id">
          user <code>{short(distinctId)}</code>
        </span>
      ) : null}
      <span className="corr-links">
        <a href={correlationHref("/signals", base, { traceId, distinctId })}>Signals</a>
        <a href={correlationHref("/bug", base, { traceId, distinctId })}>Bugs</a>
        <a href={correlationHref("/log-signals", base, { traceId, distinctId })}>Logs</a>
      </span>
      <button type="button" className="corr-clear" onClick={clear} title="Clear correlation">
        <Icon name="close" size={12} />
      </button>
    </div>
  );
}

function short(id: string, n = 12): string {
  return id.length > n ? `${id.slice(0, n)}…` : id;
}
