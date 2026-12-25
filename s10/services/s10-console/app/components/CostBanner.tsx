/* The strip above every screen when the cloud bill needs a person. It has no
   close button on purpose: it goes away when the bill is fixed. */
import Link from "next/link";

import type { Notice } from "@/lib/cloud";

export function CostBanner({ notice, href }: { notice: Notice; href: string }) {
  return (
    <Link className="cost-banner" href={href} style={{ ["--tone" as string]: notice.tone === "bad" ? "var(--bad)" : "var(--warn)" }}>
      <b>{notice.title}</b>
      {notice.detail ? <span>{notice.detail}</span> : null}
      <span className="cost-banner-go">See what to fix</span>
    </Link>
  );
}
