"use server";

/* ============================================================================
   Ask — server actions. SECURITY: the console authenticates with a single
   Operator admin key, so user-authored free text must NEVER be turned into an
   arbitrary admin query. This action only accepts a fixed whitelist of
   pre-baked query templates; every field sent to s10-query is derived
   server-side from the template id + an enumerated window. The caller-supplied
   role/tenant can only *downgrade* privilege (act-as is downgrade-only), so it
   is safe to trust them here.
   ============================================================================ */

import { CATEGORY, KIND, ROLES, windowBucket, windowRange, type RoleKey } from "@/lib/enums";
import { aggregateEnvelopes, queryEnvelopes, fetchTimeseries, type Scope } from "@/lib/s10";
import { ASK_TEMPLATES, type AskResult, type AskTemplateId } from "./templates";

export async function runAsk(input: {
  templateId: AskTemplateId;
  win: string;
  tenant: string;
  role: RoleKey;
  traceId?: string;
}): Promise<AskResult> {
  const tpl = ASK_TEMPLATES.find((t) => t.id === input.templateId);
  if (!tpl) throw new Error("unknown_template");

  // Re-validate the role; never let an unknown value through. Operator → no
  // act-as headers; any lower role only narrows what the API returns.
  const role: RoleKey = ROLES[input.role as RoleKey] ? input.role : "operator";
  const scope: Scope = { role, tenant: input.tenant || "all" };
  const { fromMs, toMs } = windowRange(input.win);
  const bucket = windowBucket(input.win);

  switch (input.templateId) {
    case "pages": {
      const points = await fetchTimeseries({ fromMs, toMs, bucket, kind: "page" }, scope);
      return { chart: "area", points, bucket, label: "page records" };
    }
    case "reads": {
      const points = await fetchTimeseries(
        { ...windowRange("7d"), bucket: "day", kind: "event", name: "post_read" },
        scope,
      );
      return { chart: "area", points, bucket: "day", label: "post_read events" };
    }
    case "site_changes": {
      const get = (end: number) =>
        aggregateEnvelopes(
          { fromMs: end - (toMs - fromMs), toMs: end, kind: "page", limit: 1000 },
          "tenant",
          scope,
        );
      const [now, before] = await Promise.all([get(toMs), get(fromMs)]);
      const keys = new Set([...now, ...before].map((x) => x.key));
      const bars = [...keys]
        .filter((k) => !k.startsWith("_") && k !== "s10-console")
        .map((k) => {
          const diff =
            (now.find((x) => x.key === k)?.count ?? 0) - (before.find((x) => x.key === k)?.count ?? 0);
          return {
            key: k + (diff < 0 ? " ↓" : diff > 0 ? " ↑" : " flat"),
            count: Math.abs(diff),
            c: diff < 0 ? "var(--terracotta)" : "var(--olive)",
          };
        })
        .sort((a, b) => b.count - a.count);
      return { chart: "bar", bars };
    }
    case "volume": {
      const points = await fetchTimeseries({ fromMs, toMs, bucket }, scope);
      return { chart: "area", points, bucket, label: "signals" };
    }
    case "bugs_over_time": {
      const points = await fetchTimeseries({ fromMs, toMs, bucket, kind: "bug" }, scope);
      return { chart: "line", points, bucket, label: "bugs" };
    }
    case "by_kind": {
      const g = await aggregateEnvelopes({ fromMs, toMs, limit: 50 }, "kind", scope);
      return {
        chart: "bar",
        bars: g.map((d) => ({ key: KIND[d.key]?.label ?? d.key, count: d.count, c: KIND[d.key]?.c })),
      };
    }
    case "by_category": {
      const g = await aggregateEnvelopes({ fromMs, toMs, limit: 50 }, "category", scope);
      return {
        chart: "bar",
        bars: g.map((d) => ({
          key: CATEGORY[d.key]?.label ?? d.key,
          count: d.count,
          c: CATEGORY[d.key]?.c,
        })),
      };
    }
    case "by_tenant": {
      const g = await aggregateEnvelopes({ fromMs, toMs, limit: 50 }, "tenant", scope);
      return { chart: "bar", bars: g.map((d) => ({ key: d.key, count: d.count, c: "var(--c-terracotta)" })) };
    }
    case "top_names": {
      const g = await aggregateEnvelopes({ fromMs, toMs, limit: 15 }, "name", scope);
      return { chart: "bar", bars: g.map((d) => ({ key: d.key, count: d.count, c: "var(--c-slate)" })) };
    }
    case "total": {
      const g = await aggregateEnvelopes({ fromMs, toMs, limit: 50 }, "kind", scope);
      return { chart: "stat", value: g.reduce((a, x) => a + x.count, 0) };
    }
    case "by_trace": {
      const tid = input.traceId?.trim();
      if (!tid) throw new Error("trace_required");
      const rows = await queryEnvelopes(
        {
          fromMs,
          toMs,
          limit: 500,
          attributeFilters: { "trace_context.trace_id": tid },
        },
        scope,
      );
      const byKind: Record<string, number> = {};
      for (const r of rows) {
        byKind[r.kind] = (byKind[r.kind] ?? 0) + 1;
      }
      const bars = Object.entries(byKind)
        .map(([key, count]) => ({
          key: KIND[key]?.label ?? key,
          count,
          c: KIND[key]?.c,
        }))
        .sort((a, b) => b.count - a.count);
      return { chart: "bar", bars };
    }
    default:
      throw new Error("unknown_template");
  }
}
