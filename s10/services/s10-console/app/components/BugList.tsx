/* ============================================================================
   s10 Console — Bug List (client). Single-tenant scopes render server-grouped
   issues from /v1/issues (with open/resolved/ignored verdicts + actions);
   the cross-tenant operator view falls back to console-side grouping per
   (tenant, fingerprint) without verdicts — one row per unique issue either
   way, with a tenant chip when rows can mix tenants. Columns sort on click
   (count / users / last seen, newest-first by default). Rows drill into the
   rich BugContext via ?signal=<id>. Viewer / query_key roles hide the
   users-affected column and the verdict actions.
   ============================================================================ */
"use client";

import { useRouter } from "next/navigation";
import { useState, useTransition, type ReactNode } from "react";

import { setIssueStateAction } from "@/app/(console)/bug/actions";
import { Chip, IdPill } from "@/app/components/chips";
import { EmptyState } from "@/app/components/charts";
import { Icon } from "@/app/components/Icon";
import { absTime, nf, relTime, tenantName, type RoleKey } from "@/lib/enums";

export type BugIssue = {
  /** Stable, unique grouping key — (tenant, fingerprint) on the grouped
   *  path, the bare fingerprint on the server path. Used as the React key. */
  groupKey?: string;
  /** Originating tenant — set on the cross-tenant grouped path only. */
  tenant?: string;
  /** signal_id of the newest occurrence — the row drills into this crash. */
  signalId?: string;
  message: string;
  severity: string;
  fingerprint?: string;
  release?: string;
  route?: string;
  /** Number of occurrences in the current window. */
  count: number;
  /** Max users_affected reported across occurrences (undefined if never set). */
  usersAffected?: number;
  /** Newest occurrence time (ms). */
  lastSeen: number;
  /** Verdict from issue_states (absent on the cross-tenant fallback path). */
  status?: "open" | "resolved" | "ignored";
  /** resolved issue seen again after its verdict — surfaced as a chip. */
  regressed?: boolean;
  occurrencesHref?: string;
};

const FILTERS = ["open", "resolved", "ignored", "all"] as const;
type Filter = (typeof FILTERS)[number];

const SORTS = {
  count: (i: BugIssue) => i.count,
  users: (i: BugIssue) => i.usersAffected ?? -1,
  last: (i: BugIssue) => i.lastSeen,
} as const;
type SortKey = keyof typeof SORTS;

export function BugList({
  issues,
  redacted,
  baseQs,
  tenant,
  role,
  canAct,
  start,
}: {
  issues: BugIssue[];
  redacted: boolean;
  baseQs: string;
  /** Scope forwarded to the verdict action (single-tenant view only). */
  tenant?: string;
  role?: RoleKey;
  /** Show Open/Resolve/Ignore actions (single-tenant + non-viewer). */
  canAct?: boolean;
  /** Shown when this window holds no errors at all: how to send some. */
  start?: ReactNode;
}) {
  const router = useRouter();
  const [pending, startTransition] = useTransition();
  const [filter, setFilter] = useState<Filter>("open");
  const [sort, setSort] = useState<SortKey>(redacted?"last":"users");
  const [asc, setAsc] = useState(false);

  const hasVerdicts = issues.some((i) => i.status != null);
  // Show the tenant column only where rows can mix tenants.
  const crossTenant = !tenant || tenant === "all";
  const visible = hasVerdicts
    ? issues.filter((i) => {
        const status = i.status ?? "open";
        if (filter === "all") return true;
        // Regressions surface under "open" — they need attention again.
        if (filter === "open") return status === "open" || i.regressed === true;
        return status === filter;
      })
    : issues;
  const sorted = [...visible].sort((a, b) => {
    if(sort==="users"&&!asc){
      const probes=Number(/canary|startup probe|synthetic/i.test(a.message))-Number(/canary|startup probe|synthetic/i.test(b.message));
      if(probes)return probes;
    }
    const d = SORTS[sort](a) - SORTS[sort](b);
    const cmp = d !== 0 ? d : a.lastSeen - b.lastSeen;
    return asc ? cmp : -cmp;
  });
  const totalOccurrences = visible.reduce((n, i) => n + i.count, 0);

  const sortBy = (k: SortKey) => {
    if (sort === k) setAsc((v) => !v);
    else {
      setSort(k);
      setAsc(false);
    }
  };
  const SortTh = ({ k, label, width }: { k: SortKey; label: string; width: number }) => (
    <th
      style={{ width, cursor: "pointer", userSelect: "none", whiteSpace: "nowrap" }}
      onClick={() => sortBy(k)}
      title={`sort by ${label}`}
    >
      {label}
      {sort === k ? (
        <Icon
          name="chevron"
          size={10}
          style={{
            marginLeft: 3,
            verticalAlign: "middle",
            transform: asc ? "rotate(-90deg)" : "rotate(90deg)",
          }}
        />
      ) : null}
    </th>
  );

  const hrefFor = ({ signalId, occurrencesHref }: BugIssue) => {
    if (occurrencesHref) return occurrencesHref;
    if (!signalId) return null;
    const qs = new URLSearchParams(baseQs);
    qs.set("signal", signalId);
    return `?${qs.toString()}`;
  };

  const act = (fingerprint: string | undefined, status: "open" | "resolved" | "ignored") => {
    if (!fingerprint || !tenant || !role) return;
    startTransition(async () => {
      await setIssueStateAction({ fingerprint, status, tenant, role });
      router.refresh();
    });
  };

  return (
    <div className="page page-wide fade-in" style={{ maxWidth: 1500 }}>
      <div className="row" style={{ gap: 10, marginBottom: 4 }}>
        <div className="eyebrow">Bug context</div>
      </div>
      <h1 className="page-h1">Bugs</h1>
      <div className="row wrap muted" style={{ gap: 10, margin: "8px 0 16px", fontSize: 12 }}>
        <span>
          {nf(visible.length)} {visible.length === 1 ? "issue" : "issues"}
        </span>
        <span>·</span>
        <span>
          {nf(totalOccurrences)} {totalOccurrences === 1 ? "occurrence" : "occurrences"} in window
        </span>
        {hasVerdicts ? (
          <>
            <div style={{ flex: 1 }} />
            {FILTERS.map((f) => (
              <button
                key={f}
                type="button"
                className={`ctl${filter === f ? " primary" : ""}`}
                style={{ fontSize: 11 }}
                onClick={() => setFilter(f)}
              >
                {f}
              </button>
            ))}
          </>
        ) : null}
      </div>

      <div className="panel">
        {visible.length === 0 ? (
          <EmptyState
            title={
              filter === "open" && hasVerdicts
                ? "No open issues in this window"
                : "No bug signals in this window"
            }
            hint={
              issues.length
                ? "Pick another state above to see the rest."
                : "Nothing broke, or nothing reports errors yet. Try a longer window in the top bar."
            }
            action={issues.length ? undefined : start}
            glyph="bug"
          />
        ) : (
          <div style={{ maxHeight: "calc(100vh - 220px)", overflowY: "auto" }}>
            <table className="tbl">
              <thead>
                <tr>
                  <th>issue</th>
                  <th style={{ width: 110 }}>severity</th>
                  <SortTh k="count" label="count" width={90} />
                  {redacted ? null : <SortTh k="users" label="users" width={90} />}
                  <SortTh k="last" label="last seen" width={120} />
                  <th style={{ width: 230 }}>signal_id</th>
                  {canAct ? <th style={{ width: 190 }}>verdict</th> : null}
                </tr>
              </thead>
              <tbody>
                {sorted.map((issue, i) => {
                  const href = hrefFor(issue);
                  const status = issue.status ?? "open";
                  return (
                    <tr
                      key={issue.groupKey ?? issue.fingerprint ?? issue.signalId ?? `${issue.lastSeen}-${i}`}
                      onClick={() => href && router.push(href)}
                      style={{ cursor: href ? "pointer" : "default" }}
                    >
                      <td className="cell-summary">
                        <div className="mono" style={{ fontSize: 12.5 }}>
                          {issue.occurrencesHref ? (
                            <a href={issue.occurrencesHref} onClick={(e) => e.stopPropagation()}>
                              {issue.message}
                            </a>
                          ) : issue.message}
                        </div>
                        <div
                          className="muted mono row"
                          style={{ gap: 6, fontSize: 10.5, marginTop: 2, alignItems: "center" }}
                        >
                          {/canary|startup probe|synthetic/i.test(issue.message)&&<span className="chip sm ghost">Synthetic check</span>}
                          {crossTenant && issue.tenant ? (
                            <span className="chip sm ghost">{tenantName(issue.tenant)}</span>
                          ) : null}
                          {issue.fingerprint ? (
                            <>
                              <Icon name="fingerprint" size={10} />
                              {issue.fingerprint}
                            </>
                          ) : null}
                          {issue.regressed ? (
                            <span className="chip sm" style={{ ["--chip-c" as string]: "var(--c-clay)" }}>
                              <span className="chip-dot" /> regressed
                            </span>
                          ) : issue.status && issue.status !== "open" ? (
                            <span className="chip sm ghost">{issue.status}</span>
                          ) : null}
                        </div>
                      </td>
                      <td>
                        <Chip type="severity" value={issue.severity} size="sm" />
                      </td>
                      <td className="mono" style={{ fontSize: 12 }}>
                        {nf(issue.count)}
                      </td>
                      {redacted ? null : (
                        <td className="mono muted" style={{ fontSize: 12 }}>
                          {typeof issue.usersAffected === "number" ? nf(issue.usersAffected) : "—"}
                        </td>
                      )}
                      <td className="nowrap muted mono" style={{ fontSize: 11 }} title={absTime(issue.lastSeen)}>
                        {relTime(issue.lastSeen)}
                      </td>
                      <td>
                        {issue.signalId ? (
                          <IdPill value={issue.signalId} redacted={redacted} copyable={false} max={180} />
                        ) : (
                          <span className="muted mono" style={{ fontSize: 11 }}>
                            —
                          </span>
                        )}
                      </td>
                      {canAct ? (
                        <td onClick={(e) => e.stopPropagation()}>
                          <div className="row" style={{ gap: 4 }}>
                            {status !== "resolved" ? (
                              <button
                                type="button"
                                className="ctl"
                                style={{ fontSize: 10.5 }}
                                disabled={pending || !issue.fingerprint}
                                onClick={() => act(issue.fingerprint, "resolved")}
                              >
                                resolve
                              </button>
                            ) : null}
                            {status !== "ignored" ? (
                              <button
                                type="button"
                                className="ctl"
                                style={{ fontSize: 10.5 }}
                                disabled={pending || !issue.fingerprint}
                                onClick={() => act(issue.fingerprint, "ignored")}
                              >
                                ignore
                              </button>
                            ) : null}
                            {status !== "open" ? (
                              <button
                                type="button"
                                className="ctl"
                                style={{ fontSize: 10.5 }}
                                disabled={pending || !issue.fingerprint}
                                onClick={() => act(issue.fingerprint, "open")}
                              >
                                reopen
                              </button>
                            ) : null}
                          </div>
                        </td>
                      ) : null}
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        )}
      </div>
    </div>
  );
}
