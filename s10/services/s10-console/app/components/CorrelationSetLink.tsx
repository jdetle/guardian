"use client";

import Link from "next/link";
import { useSearchParams } from "next/navigation";

import { correlationHref } from "@/lib/correlation";

/** Preserve scope params and set trace / distinct_id in the URL. */
export function CorrelationSetLink({
  traceId,
  distinctId,
  path = "/signals",
  children,
}: {
  traceId?: string;
  distinctId?: string;
  path?: string;
  children: React.ReactNode;
}) {
  if (!traceId && !distinctId) return null;
  const sp = useSearchParams();
  const base = new URLSearchParams(sp.toString());
  const href = correlationHref(path, base, { traceId, distinctId });
  return (
    <Link href={href} className="corr-set-link">
      {children}
    </Link>
  );
}
